//! SQLite pool as managed application state (MISSION-011/012).
//!
//! `connect` opens (creating if missing) a file-backed database with the
//! runtime pragmas applied per connection; `integrity_check` verifies the
//! database is healthy at startup; `migrate` applies pending versioned
//! migrations (each wrapped in its own transaction by sqlx); `init` runs all
//! three.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use sqlx::migrate::Migrator;
use sqlx::sqlite::{
    SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions, SqliteSynchronous,
};

use crate::error::AppError;

/// Versioned migrations, embedded at compile time from `migrations/`.
static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

/// How long a writer waits for a busy database before failing (ms).
pub const BUSY_TIMEOUT_MS: u64 = 5000;
/// Maximum number of pooled connections.
const MAX_CONNECTIONS: u32 = 5;

/// Open (creating if missing) the SQLite database with FK, WAL,
/// busy-timeout and recursive-trigger pragmas applied on every connection.
pub async fn connect(db_path: &Path) -> Result<SqlitePool, AppError> {
    connect_keyed(db_path, None).await
}

/// Same as [`connect`], but when `key` is Some the database is opened through
/// SQLCipher's key pragma — which must be the FIRST statement on a fresh
/// handle, hence it is registered before every other pragma (MISSION-112).
///
/// With the `db-encryption` cargo feature off this is identical to
/// [`connect`] regardless of the key: the bundled sqlite3 simply ignores the
/// unknown pragma, keeping single-build test suites honest.
pub async fn connect_keyed(db_path: &Path, key: Option<&str>) -> Result<SqlitePool, AppError> {
    let mut options = SqliteConnectOptions::new()
        .filename(db_path)
        .create_if_missing(true)
        .foreign_keys(true)
        .journal_mode(SqliteJournalMode::Wal)
        .busy_timeout(Duration::from_millis(BUSY_TIMEOUT_MS))
        .synchronous(SqliteSynchronous::Normal)
        .pragma("recursive_triggers", "ON");
    if let Some(key) = key {
        // sqlx interpolates pragma values raw, so the passphrase must be a
        // quoted SQL string (doubled single-quotes) - `PRAGMA key = '…'`
        // selects the passphrase form rather than raw key bytes.
        let quoted = format!("'{}'", key.replace('\'', "''"));
        options = options.pragma("key", quoted);
    }

    SqlitePoolOptions::new()
        .max_connections(MAX_CONNECTIONS)
        .connect_with(options)
        .await
        .map_err(|e| AppError::internal(format!("failed to open database: {e}")))
}

/// Outcome of opening the database at startup.
pub struct StartupOpen {
    pub pool: SqlitePool,
    /// True only when the file opened *and* passed `PRAGMA integrity_check`.
    pub healthy: bool,
}

/// Startup open that never aborts setup (MISSION-179, code-review #10): a file
/// SQLite cannot open (garbage bytes, a corrupt header, a wrong encryption
/// key) falls back to an inert in-memory pool with `healthy = false`, so the
/// window still opens on the recovery screen instead of the process dying
/// before any window exists. Recovery commands never query this pool.
pub async fn open_for_startup(db_path: &Path, key: Option<&str>) -> StartupOpen {
    match connect_keyed(db_path, key).await {
        Ok(pool) => match integrity_check(&pool).await {
            Ok(()) => StartupOpen {
                pool,
                healthy: true,
            },
            Err(error) => {
                tracing::error!(
                    %error,
                    "database failed its integrity check; starting in recovery mode"
                );
                StartupOpen {
                    pool,
                    healthy: false,
                }
            }
        },
        Err(error) => {
            tracing::error!(
                %error,
                "database could not be opened; starting in recovery mode"
            );
            StartupOpen {
                pool: inert_pool(),
                healthy: false,
            }
        }
    }
}

/// A lazy, never-used in-memory pool that satisfies the services' `SqlitePool`
/// field while in recovery mode.
fn inert_pool() -> SqlitePool {
    SqlitePoolOptions::new()
        .max_connections(1)
        .connect_lazy_with(SqliteConnectOptions::new().in_memory(true))
}

/// Validate a user-supplied file path for IPC commands. Rejects:
/// - empty paths
/// - paths with null bytes (classic C-string truncation attack)
/// - relative paths (must be absolute to avoid cwd dependence)
///
/// This is defense-in-depth: Tauri's native file dialog produces absolute
/// paths, so anything else is suspicious.
pub fn validate_ipc_path(path: &str) -> Result<PathBuf, AppError> {
    if path.trim().is_empty() {
        return Err(AppError::validation("path cannot be empty"));
    }
    if path.contains('\0') {
        return Err(AppError::validation("path contains null bytes"));
    }
    let buf = PathBuf::from(path);
    if !buf.is_absolute() {
        return Err(AppError::validation("path must be absolute"));
    }
    Ok(buf)
}

/// The at-rest encryption passphrase, read once from the environment.
/// `MYLORE_DB_KEY` present ⇒ the database (and every `.mylore` archive made
/// from it) is SQLCipher-encrypted; absent ⇒ plaintext as before. The value
/// itself is never logged.
pub fn encryption_key_from_env() -> Option<String> {
    std::env::var("MYLORE_DB_KEY")
        .ok()
        .map(|k| k.trim().to_string())
        .filter(|k| !k.is_empty())
}

/// Heuristic: a plaintext SQLite file starts with the magic header; a
/// SQLCipher file's first page is indistinguishable from random bytes.
pub fn detect_encrypted(db_path: &Path) -> bool {
    let Ok(mut file) = std::fs::File::open(db_path) else {
        return false;
    };
    let mut header = [0u8; 16];
    if file.read_exact(&mut header).is_err() {
        return false;
    }
    !header.starts_with(b"SQLite format 3\0")
}

/// Run `PRAGMA integrity_check`; returns `Ok(())` when the database is healthy.
pub async fn integrity_check(pool: &SqlitePool) -> Result<(), AppError> {
    let (result,): (String,) = sqlx::query_as("PRAGMA integrity_check")
        .fetch_one(pool)
        .await?;
    if result == "ok" {
        Ok(())
    } else {
        Err(AppError::internal(format!(
            "database integrity check failed: {result}"
        )))
    }
}

/// Apply pending migrations. sqlx runs each migration SQL and its bookkeeping
/// in a single transaction (sqlx-sqlite 0.8.6 `migrate.rs`), so an applied
/// migration can never be half-executed or re-run.
pub async fn migrate(pool: &SqlitePool) -> Result<(), AppError> {
    MIGRATOR.run(pool).await?;
    Ok(())
}

/// How many embedded migrations have not been applied to the database at
/// `db_path` yet (MISSION-087 pre-migration backup hook). A missing database
/// file or a fresh schema without `_sqlx_migrations` counts as zero pending —
/// there is no old data to protect on a first run.
pub async fn pending_migrations(db_path: &Path) -> Result<u32, AppError> {
    pending_migrations_with(db_path, None).await
}

/// [`pending_migrations`] with an optional SQLCipher key (MISSION-112).
pub async fn pending_migrations_with(db_path: &Path, key: Option<&str>) -> Result<u32, AppError> {
    if !db_path.exists() {
        return Ok(0);
    }
    let pool = connect_keyed(db_path, key).await?;
    let result = async {
        let (has_bookkeeping,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = '_sqlx_migrations'",
        )
        .fetch_one(&pool)
        .await?;
        if has_bookkeeping == 0 {
            return Ok(0);
        }
        let applied: Vec<(i64,)> = sqlx::query_as("SELECT version FROM _sqlx_migrations")
            .fetch_all(&pool)
            .await?;
        let pending = MIGRATOR
            .iter()
            .filter(|migration| !applied.contains(&(migration.version,)))
            .count();
        Ok(pending as u32)
    }
    .await;
    pool.close().await;
    result
}

/// The highest migration version this build embeds (`0` for an empty set —
/// never the case here, but total for a helper). Callers compare it against a
/// snapshot's applied level to refuse newer-schema archives (MISSION-142).
pub fn latest_migration_version() -> i64 {
    MIGRATOR
        .iter()
        .map(|migration| migration.version)
        .max()
        .unwrap_or(0)
}

/// The highest migration version recorded as applied in the database at
/// `pool`. A fresh database or one without the sqlx bookkeeping table counts
/// as `0` (nothing applied yet).
pub async fn applied_migration_version(pool: &SqlitePool) -> Result<i64, AppError> {
    let (has_bookkeeping,): (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = '_sqlx_migrations'",
    )
    .fetch_one(pool)
    .await?;
    if has_bookkeeping == 0 {
        return Ok(0);
    }
    let (max_version,): (Option<i64>,) =
        sqlx::query_as("SELECT MAX(version) FROM _sqlx_migrations")
            .fetch_one(pool)
            .await?;
    Ok(max_version.unwrap_or(0))
}

/// Open the database, verify integrity and apply migrations — the startup
/// entry point.
pub async fn init(db_path: &Path) -> Result<SqlitePool, AppError> {
    init_with(db_path, None).await
}

/// [`init`] with an optional SQLCipher key (MISSION-112).
pub async fn init_with(db_path: &Path, key: Option<&str>) -> Result<SqlitePool, AppError> {
    let pool = connect_keyed(db_path, key).await?;
    integrity_check(&pool).await?;
    migrate(&pool).await?;
    Ok(pool)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infrastructure::test_support::{cleanup_files, migrated_pool, temp_db_path};

    /// SHA-384 of every migration as sqlx has it embedded, computed from the file
    /// bytes. sqlx refuses to open a database whose recorded checksum for an
    /// applied migration differs, so editing an applied migration **bricks every
    /// existing install** — the MISSION-118 hotfix was exactly this: `0013` was
    /// rewritten after it had been applied, and the app died on startup for
    /// anyone with an older database.
    ///
    /// This table is **append-only**: add the row for a new migration, never
    /// touch an existing one. Check with `cargo test` — this test recomputes the
    /// embedded checksums, so drift is caught here instead of on a user's disk.
    const MIGRATION_CHECKSUMS: &[(i64, &str)] = &[
        (1, "6695afa9286a5794c997d4bc34ebeffdcfc95b76b69ff8bff9be3f4f1c361e27389c98182d8c038f5d8fb0d92673ecd2"),
        (2, "43ea04412325894e8d33183b633be2c1080c562735e6755522b42910027cd07f1d691354caa01749197260483a1df2ba"),
        (3, "7184be87c7627879925006d639102800f5d7f7a45a45255cb59953e1a088e803904f46b431641171dbb9f52f4103d9ec"),
        (4, "ee2557afb61332e605114116682e3c041cf27ca6eeabb715418ed90d11b798078c13fc685a9a939a0f19c3e737a19e07"),
        (5, "76454590a91dda718b9a9781ae9cebb1a435ec323d1d37b3e9aa230e8fa1ab8e85ea46014bd67030e3bb4d9b622a55bb"),
        (6, "7a0a11ea3e8f3c2903bb64f85c5610be6d3a0a32ee7cf7e908aa554b680d25c9c12212f9023d5d33c66276864238637a"),
        (7, "fa979705421bed39061135d211e786e01f6b83d384e1b77bbc867ec812a1e33fd3ee527458d7024f84fdf28144fefd86"),
        (8, "dc77f69ca6db5c47c7e910d050049c79a6434e2b2a268c945f4c0cac84ab6f2b72532fd195255f5450f7cc619388426c"),
        (9, "080ec417de5789d725d0aed04a89ac273df599b75f0ae132df06f42775fbd6045befbfdf4bc436ddf297664283191e88"),
        (10, "1556f1adb728e8aeb23b90173511e112a743c0893722304120042805839ef2cb393933f5439949b8c4af7db84abdc24b"),
        (11, "8de5b3d24be8d5eb0d1c085fa305e254c228144735f08840b86e02fb8164314fdb32d8dd74f850b8ef620bdd3ff7056b"),
        (12, "26ba59450102607c4a9717094b00edab7150905a6c65acd3c137ce95dbd09ee32ade2135a1c4da6bcc5b0d828e076bed"),
        (13, "c6bed76ec1a498483c4cfc079328a0ce96bb76c0bc9bf5802f0175a495d99e67a316c424e7b908ad21c725853af8802b"),
        (14, "e7d06e1fa594cdb4c19af94f6d818a4e04a8e87fe3c681ab0e674b7f078d1e11d012eaa2ea5c74aee8500b4a050da9b0"),
        (15, "f9c3c7b7bfdea6820f981cbb655a3d57370931f076c3fed89b8121c39d53778a6921d797b8448aae0a28c346dc69989c"),
        (16, "bb6109fc92eece82166e7d5138cc46dc86f064ed0d09578ce651766391c1fcf1ce61bb48c95f90da105040ed6590de29"),
        (17, "4e6cbaa2fa0262d1d5a4369da2eb216ad478123eb9863ab2cd3af273c03703d1efc1aba53ed5eae70ff76932114b2c3b"),
        (18, "1a8c81999ef2ecb8e282986efa5c4b609fd34142c0c433029191a74223db025bc16e4480bcaa34fc2e96987784f0acbd"),
        (19, "065ef646fb9f8f55e47507bf19e7bd190244bc390bdecbb0b90dc5c1d2ac6a414686ce3fdc6e97f87322ca8abbabc3d7"),
        (20, "656d2b322dd1e3586cdd97df3ca1a57824a44eb6d1c8ba97334b4bfa6055e47282187d1d0900066ef860f0aac0ee223f"),
    ];

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    #[test]
    fn applied_migrations_are_never_edited() {
        let embedded: Vec<(i64, String)> = MIGRATOR
            .iter()
            .map(|migration| (migration.version, hex(&migration.checksum)))
            .collect();
        let pinned: Vec<(i64, String)> = MIGRATION_CHECKSUMS
            .iter()
            .map(|(version, checksum)| (*version, (*checksum).to_string()))
            .collect();

        assert_eq!(
            embedded, pinned,
            "a migration file changed. Never edit an applied migration — add a new \
             one (DATABASE.md §6). If you just added a migration, append its \
             checksum to MIGRATION_CHECKSUMS."
        );
    }

    #[tokio::test]
    async fn connect_creates_database_and_applies_pragmas() {
        let path = temp_db_path("pragma.db");
        let pool = connect(&path).await.expect("connect");

        let (foreign_keys,): (i64,) = sqlx::query_as("PRAGMA foreign_keys")
            .fetch_one(&pool)
            .await
            .expect("foreign_keys pragma");
        assert_eq!(foreign_keys, 1, "foreign keys must be enforced");

        let (busy_timeout,): (i64,) = sqlx::query_as("PRAGMA busy_timeout")
            .fetch_one(&pool)
            .await
            .expect("busy_timeout pragma");
        assert!(
            busy_timeout >= BUSY_TIMEOUT_MS as i64,
            "busy_timeout should be at least {BUSY_TIMEOUT_MS}ms, got {busy_timeout}"
        );

        let (journal_mode,): (String,) = sqlx::query_as("PRAGMA journal_mode")
            .fetch_one(&pool)
            .await
            .expect("journal_mode pragma");
        assert_eq!(journal_mode, "wal", "journal mode should be WAL");

        assert!(path.exists(), "database file should be created");
        pool.close().await;
        cleanup_files(&path);
    }

    #[tokio::test]
    async fn integrity_check_passes_on_fresh_database() {
        let path = temp_db_path("fresh.db");
        let pool = init(&path).await.expect("init");
        assert!(path.exists());
        pool.close().await;
        cleanup_files(&path);
    }

    #[tokio::test]
    async fn startup_rejects_corrupt_database() {
        // A file that was never a valid SQLite database must be rejected at
        // startup. Using a fresh path avoids WAL/SHM sidecar files, which on
        // Windows can still be held open briefly after `pool.close()` and
        // would let SQLite recover a schema from the WAL.
        let path = temp_db_path("corrupt.db");
        std::fs::write(&path, b"garbage".repeat(1024)).expect("write corrupt db file");

        let result = init(&path).await;
        assert!(result.is_err(), "startup must reject a corrupt database");
        cleanup_files(&path);
    }

    /// MISSION-179 (code-review #10): a file SQLite cannot open must not abort
    /// startup — it yields `healthy = false` with an inert pool so the window
    /// opens straight onto the recovery screen.
    #[tokio::test]
    async fn startup_open_of_a_corrupt_file_falls_into_recovery_mode() {
        let path = temp_db_path("corrupt_recovery.db");
        std::fs::write(&path, b"garbage".repeat(1024)).expect("write corrupt db file");

        let opened = open_for_startup(&path, Some("not-the-key")).await;
        assert!(!opened.healthy, "an unopenable file is not healthy");
        let (one,): (i64,) = sqlx::query_as("SELECT 1")
            .fetch_one(&opened.pool)
            .await
            .expect("the inert pool is usable for state wiring");
        assert_eq!(one, 1);
        assert!(
            sqlx::query("SELECT COUNT(*) FROM media")
                .fetch_one(&opened.pool)
                .await
                .is_err(),
            "no schema lives in the inert pool"
        );
        opened.pool.close().await;
        cleanup_files(&path);
    }

    #[tokio::test]
    async fn startup_open_reports_a_healthy_database() {
        let path = temp_db_path("healthy_startup.db");
        {
            let pool = init(&path).await.expect("init");
            pool.close().await;
        }
        let opened = open_for_startup(&path, None).await;
        assert!(opened.healthy, "a migrated database opens healthy");
        opened.pool.close().await;
        cleanup_files(&path);
    }

    #[tokio::test]
    async fn migrate_applies_pending_migrations() {
        let path = temp_db_path("migrate.db");
        let pool = init(&path).await.expect("init");

        let (applied,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM _sqlx_migrations WHERE success = TRUE")
                .fetch_one(&pool)
                .await
                .expect("count applied migrations");
        let (version,): (i64,) = sqlx::query_as("SELECT MAX(version) FROM _sqlx_migrations")
            .fetch_one(&pool)
            .await
            .expect("max version");
        assert_eq!(
            applied, version,
            "every migration must have applied cleanly"
        );
        assert!(version >= 3, "expected at least the 3 known migrations");

        let (has_app_meta,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'app_meta'",
        )
        .fetch_one(&pool)
        .await
        .expect("check app_meta table");
        assert_eq!(
            has_app_meta, 1,
            "app_meta table should exist after migration"
        );

        pool.close().await;
        cleanup_files(&path);
    }

    #[tokio::test]
    async fn migrate_is_idempotent() {
        let path = temp_db_path("idempotent.db");
        let version_after_first = {
            let pool = init(&path).await.expect("first init");
            let (version,): (i64,) = sqlx::query_as("SELECT MAX(version) FROM _sqlx_migrations")
                .fetch_one(&pool)
                .await
                .expect("max version");
            pool.close().await;
            version
        };
        {
            let pool = init(&path).await.expect("second init");
            let (version,): (i64,) = sqlx::query_as("SELECT MAX(version) FROM _sqlx_migrations")
                .fetch_one(&pool)
                .await
                .expect("max version");
            assert_eq!(
                version, version_after_first,
                "second init must not re-apply migrations"
            );
            pool.close().await;
        }
        cleanup_files(&path);
    }

    /// MISSION-165: a database file that predates the migration bookkeeping (an
    /// old install) must migrate forward when opened — not be refused, and not
    /// be mistaken for a fresh schema that needs nothing.
    #[tokio::test]
    async fn init_migrates_an_older_database_file_without_bookkeeping() {
        let path = temp_db_path("older_on_disk.db");
        {
            // `connect` creates the file and applies the pragmas but runs no
            // migrations: the oldest on-disk shape we can construct honestly.
            let pool = connect(&path).await.expect("create the old file");
            let (bookkeeping,): (i64,) = sqlx::query_as(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = '_sqlx_migrations'",
            )
            .fetch_one(&pool)
            .await
            .expect("inspect schema");
            assert_eq!(bookkeeping, 0, "the file predates migration bookkeeping");
            pool.close().await;
        }
        assert!(path.exists(), "the old file is on disk before init");

        let pool = init(&path).await.expect("migrate the older file");
        assert_eq!(
            applied_migration_version(&pool).await.expect("version"),
            latest_migration_version(),
            "opening the older file must apply every embedded migration"
        );
        let (table,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'media_field_override'",
        )
        .fetch_one(&pool)
        .await
        .expect("check a late-migration table");
        assert_eq!(table, 1, "a late migration ran against the older file");
        pool.close().await;
        cleanup_files(&path);
    }

    #[tokio::test]
    async fn pending_migrations_tracks_applied_state() {
        // A missing file and a fresh schema count as zero pending.
        assert_eq!(
            pending_migrations(&temp_db_path("missing-pending.db"))
                .await
                .expect("missing file"),
            0
        );

        // Fully migrated: nothing pending.
        let path = temp_db_path("pending.db");
        {
            let pool = init(&path).await.expect("init");
            pool.close().await;
        }
        assert_eq!(pending_migrations(&path).await.expect("applied all"), 0);

        // Simulate an older database by forgetting the newest migration.
        {
            let pool = connect(&path).await.expect("connect");
            sqlx::query("DELETE FROM _sqlx_migrations WHERE version = (SELECT MAX(version) FROM _sqlx_migrations)")
                .execute(&pool)
                .await
                .expect("forget latest migration");
            pool.close().await;
        }
        assert_eq!(
            pending_migrations(&path).await.expect("one pending"),
            1,
            "the forgotten migration is pending again"
        );
        cleanup_files(&path);
    }

    /// Insert a minimal media row for FK/cascade tests.
    async fn insert_media(pool: &SqlitePool, id: &str) {
        sqlx::query(
            "INSERT INTO media (id, content_type, title_main, created_at, updated_at)
             VALUES (?, 'novel', 'Test Title', '2026-01-01', '2026-01-01')",
        )
        .bind(id)
        .execute(pool)
        .await
        .expect("insert media");
    }

    #[tokio::test]
    async fn media_schema_tables_and_seeds_created() {
        let path = temp_db_path("media_schema.db");
        let pool = init(&path).await.expect("init");

        for table in [
            "media",
            "media_alt_title",
            "person",
            "media_person",
            "genre",
            "media_genre",
            "tag",
            "media_tag",
        ] {
            let (found,): (i64,) = sqlx::query_as(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?",
            )
            .bind(table)
            .fetch_one(&pool)
            .await
            .expect("check table exists");
            assert_eq!(found, 1, "{table} table should exist after migration");
        }

        let (genres,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM genre")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert!(genres >= 18, "core genres should be seeded, got {genres}");

        let (tags,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM tag")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert!(tags >= 20, "domain tags should be seeded, got {tags}");

        let (has_isekai,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM tag WHERE id = 'isekai' AND scope = 'domain'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(has_isekai, 1, "seed tag 'isekai' should be a domain tag");

        pool.close().await;
        cleanup_files(&path);
    }

    #[tokio::test]
    async fn media_aggregate_cascades_on_media_delete() {
        let path = temp_db_path("media_cascade.db");
        let pool = init(&path).await.expect("init");

        insert_media(&pool, "m-1").await;
        sqlx::query("INSERT INTO media_alt_title (media_id, lang, title) VALUES ('m-1', 'ja', '元タイトル')")
            .execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO person (id, name, role) VALUES ('p-1', 'Author Name', 'author')")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO media_person (media_id, person_id) VALUES ('m-1', 'p-1')")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO media_genre (media_id, genre_id) VALUES ('m-1', 'fantasy')")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO media_tag (media_id, tag_id) VALUES ('m-1', 'isekai')")
            .execute(&pool)
            .await
            .unwrap();

        sqlx::query("DELETE FROM media WHERE id = 'm-1'")
            .execute(&pool)
            .await
            .unwrap();

        for (sql, what) in [
            (
                "SELECT COUNT(*) FROM media_alt_title WHERE media_id = 'm-1'",
                "alt titles",
            ),
            (
                "SELECT COUNT(*) FROM media_person WHERE media_id = 'm-1'",
                "media_person links",
            ),
            (
                "SELECT COUNT(*) FROM media_genre WHERE media_id = 'm-1'",
                "media_genre links",
            ),
            (
                "SELECT COUNT(*) FROM media_tag WHERE media_id = 'm-1'",
                "media_tag links",
            ),
        ] {
            let (n,): (i64,) = sqlx::query_as(sql).fetch_one(&pool).await.unwrap();
            assert_eq!(n, 0, "{what} should cascade-delete with media");
        }

        for (sql, what) in [
            ("SELECT COUNT(*) FROM person WHERE id = 'p-1'", "person"),
            ("SELECT COUNT(*) FROM genre WHERE id = 'fantasy'", "genre"),
            ("SELECT COUNT(*) FROM tag WHERE id = 'isekai'", "tag"),
        ] {
            let (n,): (i64,) = sqlx::query_as(sql).fetch_one(&pool).await.unwrap();
            assert_eq!(n, 1, "{what} should survive media deletion");
        }

        pool.close().await;
        cleanup_files(&path);
    }

    #[tokio::test]
    async fn media_person_cascade_removes_link_on_person_delete() {
        let path = temp_db_path("person_cascade.db");
        let pool = init(&path).await.expect("init");

        insert_media(&pool, "m-1").await;
        sqlx::query("INSERT INTO person (id, name, role) VALUES ('p-1', 'Artist Name', 'artist')")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO media_person (media_id, person_id) VALUES ('m-1', 'p-1')")
            .execute(&pool)
            .await
            .unwrap();

        sqlx::query("DELETE FROM person WHERE id = 'p-1'")
            .execute(&pool)
            .await
            .unwrap();

        let (links,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM media_person WHERE media_id = 'm-1'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            links, 0,
            "media_person link should cascade-delete with person"
        );

        let (media,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM media WHERE id = 'm-1'")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(media, 1, "media should survive person deletion");

        pool.close().await;
        cleanup_files(&path);
    }

    #[tokio::test]
    async fn media_foreign_keys_are_enforced() {
        let path = temp_db_path("media_fk.db");
        let pool = init(&path).await.expect("init");

        let cases = [
            "INSERT INTO media_alt_title (media_id, lang, title) VALUES ('missing', 'en', 'X')",
            "INSERT INTO media_person (media_id, person_id) VALUES ('missing', 'p-1')",
            "INSERT INTO media_genre (media_id, genre_id) VALUES ('missing', 'fantasy')",
            "INSERT INTO media_tag (media_id, tag_id) VALUES ('missing', 'isekai')",
        ];
        for sql in cases {
            let result = sqlx::query(sql).execute(&pool).await;
            assert!(result.is_err(), "FK must reject {sql}");
        }

        pool.close().await;
        cleanup_files(&path);
    }

    #[tokio::test]
    async fn external_id_and_relation_tables_created() {
        let (pool, path) = migrated_pool("identity_schema.db").await;

        for table in ["media_external_id", "media_relation"] {
            let (found,): (i64,) = sqlx::query_as(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?",
            )
            .bind(table)
            .fetch_one(&pool)
            .await
            .expect("check table exists");
            assert_eq!(found, 1, "{table} table should exist after migration");
        }

        pool.close().await;
        cleanup_files(&path);
    }

    #[tokio::test]
    async fn external_id_unique_constraints_enforced() {
        let (pool, path) = migrated_pool("ext_id_unique.db").await;
        insert_media(&pool, "m-1").await;
        insert_media(&pool, "m-2").await;

        sqlx::query(
            "INSERT INTO media_external_id (media_id, provider, ext_id) VALUES ('m-1', 'anilist', '123')",
        )
        .execute(&pool)
        .await
        .expect("insert external id");

        let dup_provider = sqlx::query(
            "INSERT INTO media_external_id (media_id, provider, ext_id) VALUES ('m-1', 'anilist', '456')",
        )
        .execute(&pool)
        .await;
        assert!(
            dup_provider.is_err(),
            "UNIQUE(media_id, provider) must reject a second id for the same provider"
        );

        let dup_identity = sqlx::query(
            "INSERT INTO media_external_id (media_id, provider, ext_id) VALUES ('m-2', 'anilist', '123')",
        )
        .execute(&pool)
        .await;
        assert!(
            dup_identity.is_err(),
            "PK(provider, ext_id) must reject the same provider identity for two media"
        );

        sqlx::query(
            "INSERT INTO media_external_id (media_id, provider, ext_id) VALUES ('m-1', 'tmdb', '789')",
        )
        .execute(&pool)
        .await
        .expect("a different provider for the same media is allowed");

        pool.close().await;
        cleanup_files(&path);
    }

    #[tokio::test]
    async fn external_id_cascades_with_media() {
        let (pool, path) = migrated_pool("ext_id_cascade.db").await;
        insert_media(&pool, "m-1").await;
        sqlx::query(
            "INSERT INTO media_external_id (media_id, provider, ext_id) VALUES ('m-1', 'anilist', '123')",
        )
        .execute(&pool)
        .await
        .unwrap();

        sqlx::query("DELETE FROM media WHERE id = 'm-1'")
            .execute(&pool)
            .await
            .unwrap();

        let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM media_external_id")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(
            count, 0,
            "media_external_id should cascade-delete with media"
        );

        pool.close().await;
        cleanup_files(&path);
    }

    #[tokio::test]
    async fn media_relation_checks_and_fks_enforced() {
        let (pool, path) = migrated_pool("relation.db").await;
        insert_media(&pool, "m-1").await;
        insert_media(&pool, "m-2").await;

        sqlx::query(
            "INSERT INTO media_relation (from_id, to_id, relation) VALUES ('m-1', 'm-2', 'sequel')",
        )
        .execute(&pool)
        .await
        .expect("a valid relation should be accepted");

        let self_relation = sqlx::query(
            "INSERT INTO media_relation (from_id, to_id, relation) VALUES ('m-1', 'm-1', 'sequel')",
        )
        .execute(&pool)
        .await;
        assert!(
            self_relation.is_err(),
            "CHECK(from_id <> to_id) must reject self-relations"
        );

        let bad_relation = sqlx::query(
            "INSERT INTO media_relation (from_id, to_id, relation) VALUES ('m-1', 'm-2', 'friends')",
        )
        .execute(&pool)
        .await;
        assert!(
            bad_relation.is_err(),
            "relation CHECK must reject unknown values"
        );

        let missing_target = sqlx::query(
            "INSERT INTO media_relation (from_id, to_id, relation) VALUES ('m-1', 'nope', 'other')",
        )
        .execute(&pool)
        .await;
        assert!(
            missing_target.is_err(),
            "FK must reject a relation to a missing media"
        );

        sqlx::query("DELETE FROM media WHERE id = 'm-2'")
            .execute(&pool)
            .await
            .unwrap();
        let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM media_relation")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(
            count, 0,
            "media_relation should cascade-delete with either endpoint"
        );

        pool.close().await;
        cleanup_files(&path);
    }

    #[tokio::test]
    async fn tracking_status_node_progress_tables_created() {
        let (pool, path) = migrated_pool("tracking_schema.db").await;

        for table in ["tracking", "status", "node_progress"] {
            let (found,): (i64,) = sqlx::query_as(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?",
            )
            .bind(table)
            .fetch_one(&pool)
            .await
            .expect("check table exists");
            assert_eq!(found, 1, "{table} table should exist after migration");
        }

        for index in ["idx_tracking_core_status", "idx_tracking_updated_at"] {
            let (found,): (i64,) = sqlx::query_as(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = ?",
            )
            .bind(index)
            .fetch_one(&pool)
            .await
            .expect("check index");
            assert_eq!(found, 1, "{index} should exist after migration");
        }

        pool.close().await;
        cleanup_files(&path);
    }

    #[tokio::test]
    async fn core_statuses_are_seeded() {
        let (pool, path) = migrated_pool("status_seeds.db").await;

        let (system_count,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM status WHERE is_system = 1")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(system_count, 7, "all seven core statuses should be seeded");

        for (id, bucket) in [
            ("planned", "planned"),
            ("in_progress", "in_progress"),
            ("completed", "completed"),
            ("on_hold", "on_hold"),
            ("dropped", "dropped"),
            ("repeat", "repeat"),
            ("wishlist", "wishlist"),
        ] {
            let (matches,): (i64,) = sqlx::query_as(
                "SELECT COUNT(*) FROM status WHERE id = ? AND bucket = ? AND is_system = 1",
            )
            .bind(id)
            .bind(bucket)
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(matches, 1, "core status {id} should be seeded");
        }

        pool.close().await;
        cleanup_files(&path);
    }

    #[tokio::test]
    async fn tracking_checks_and_cascade_enforced() {
        let (pool, path) = migrated_pool("tracking_checks.db").await;
        insert_media(&pool, "m-1").await;

        sqlx::query(
            "INSERT INTO tracking (media_id, core_status, updated_at)
             VALUES ('m-1', 'in_progress', '2026-01-01')",
        )
        .execute(&pool)
        .await
        .expect("valid core_status");

        let bad_status = sqlx::query(
            "INSERT INTO tracking (media_id, core_status, updated_at)
             VALUES ('m-1', 'watching', '2026-01-01')",
        )
        .execute(&pool)
        .await;
        assert!(
            bad_status.is_err(),
            "CHECK must reject an unknown core_status"
        );

        insert_media(&pool, "m-2").await;
        let negative_repeat = sqlx::query(
            "INSERT INTO tracking (media_id, core_status, repeat_count, updated_at)
             VALUES ('m-2', 'planned', -1, '2026-01-01')",
        )
        .execute(&pool)
        .await;
        assert!(
            negative_repeat.is_err(),
            "CHECK(repeat_count >= 0) must reject negative repeat count"
        );

        sqlx::query(
            "INSERT INTO tracking (media_id, core_status, repeat_count, updated_at)
             VALUES ('m-2', 'planned', 2, '2026-01-01')",
        )
        .execute(&pool)
        .await
        .expect("insert valid tracking row for m-2");

        let missing_media = sqlx::query(
            "INSERT INTO tracking (media_id, core_status, updated_at)
             VALUES ('nope', 'planned', '2026-01-01')",
        )
        .execute(&pool)
        .await;
        assert!(missing_media.is_err(), "FK must reject unknown media");

        sqlx::query("DELETE FROM media WHERE id = 'm-1'")
            .execute(&pool)
            .await
            .unwrap();
        let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM tracking")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(count, 1, "tracking should cascade-delete with media");

        pool.close().await;
        cleanup_files(&path);
    }

    #[tokio::test]
    async fn tracking_custom_status_fk_sets_null_on_delete() {
        let (pool, path) = migrated_pool("tracking_custom.db").await;
        insert_media(&pool, "m-1").await;
        sqlx::query(
            "INSERT INTO status (id, name, bucket) VALUES ('re-reading', 'Re-reading', 'repeat')",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO tracking (media_id, core_status, custom_status_id, updated_at)
             VALUES ('m-1', 'repeat', 're-reading', '2026-01-01')",
        )
        .execute(&pool)
        .await
        .unwrap();

        sqlx::query("DELETE FROM status WHERE id = 're-reading'")
            .execute(&pool)
            .await
            .unwrap();

        let (custom,): (Option<String>,) =
            sqlx::query_as("SELECT custom_status_id FROM tracking WHERE media_id = 'm-1'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            custom, None,
            "deleting a custom status must SET NULL on tracking"
        );

        pool.close().await;
        cleanup_files(&path);
    }

    #[tokio::test]
    async fn node_progress_checks_and_cascade_enforced() {
        let (pool, path) = migrated_pool("node_progress.db").await;
        insert_media(&pool, "m-1").await;
        sqlx::query(
            "INSERT INTO content_node (id, media_id, kind, position, created_at)
             VALUES ('n-1', 'm-1', 'chapter', 1, '2026-01-01')",
        )
        .execute(&pool)
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO node_progress (node_id, state, rating, updated_at)
             VALUES ('n-1', 'read', 8, '2026-01-01')",
        )
        .execute(&pool)
        .await
        .expect("valid node progress");

        let bad_state = sqlx::query(
            "INSERT INTO node_progress (node_id, state, updated_at)
             VALUES ('n-1', 'finished', '2026-01-01')",
        )
        .execute(&pool)
        .await;
        assert!(bad_state.is_err(), "CHECK must reject an unknown state");

        insert_media(&pool, "m-2").await;
        sqlx::query(
            "INSERT INTO content_node (id, media_id, kind, position, created_at)
             VALUES ('n-2', 'm-2', 'chapter', 1, '2026-01-01')",
        )
        .execute(&pool)
        .await
        .unwrap();
        for rating in [0i64, 11] {
            let out_of_range = sqlx::query(
                "INSERT INTO node_progress (node_id, state, rating, updated_at)
                 VALUES ('n-2', 'read', ?, '2026-01-01')",
            )
            .bind(rating)
            .execute(&pool)
            .await;
            assert!(out_of_range.is_err(), "rating CHECK must reject {rating}");
        }

        let dup = sqlx::query(
            "INSERT INTO node_progress (node_id, state, updated_at)
             VALUES ('n-1', 'partial', '2026-01-01')",
        )
        .execute(&pool)
        .await;
        assert!(dup.is_err(), "node_progress PK is per node");

        sqlx::query("DELETE FROM content_node WHERE id = 'n-2'")
            .execute(&pool)
            .await
            .unwrap();
        let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM node_progress")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(
            count, 1,
            "node_progress should cascade-delete with its node"
        );

        pool.close().await;
        cleanup_files(&path);
    }

    #[tokio::test]
    async fn user_aggregate_tables_created() {
        let (pool, path) = migrated_pool("user_agg_schema.db").await;

        for table in [
            "review",
            "collection",
            "collection_member",
            "asset",
            "activity",
            "trash",
            "settings",
        ] {
            let (found,): (i64,) = sqlx::query_as(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?",
            )
            .bind(table)
            .fetch_one(&pool)
            .await
            .expect("check table exists");
            assert_eq!(found, 1, "{table} table should exist after migration");
        }

        let (asset_columns,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM pragma_table_info('media') WHERE name IN ('cover_asset_id', 'banner_asset_id')",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            asset_columns, 2,
            "media should have the deferred asset columns"
        );

        pool.close().await;
        cleanup_files(&path);
    }

    #[tokio::test]
    async fn media_cover_asset_fk_sets_null_on_delete() {
        let (pool, path) = migrated_pool("media_asset_fk.db").await;
        insert_media(&pool, "m-1").await;
        sqlx::query(
            "INSERT INTO asset (id, kind, created_at) VALUES ('a-1', 'cover', '2026-01-01')",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("UPDATE media SET cover_asset_id = 'a-1' WHERE id = 'm-1'")
            .execute(&pool)
            .await
            .unwrap();

        sqlx::query("DELETE FROM asset WHERE id = 'a-1'")
            .execute(&pool)
            .await
            .unwrap();

        let (cover,): (Option<String>,) =
            sqlx::query_as("SELECT cover_asset_id FROM media WHERE id = 'm-1'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            cover, None,
            "deleting an asset must SET NULL on media.cover_asset_id"
        );

        pool.close().await;
        cleanup_files(&path);
    }

    #[tokio::test]
    async fn review_checks_and_cascade() {
        let (pool, path) = migrated_pool("review.db").await;
        insert_media(&pool, "m-1").await;
        insert_media(&pool, "m-2").await;

        sqlx::query(
            "INSERT INTO review (media_id, rating, favorite, created_at, updated_at)
             VALUES ('m-1', 8, 1, '2026-01-01', '2026-01-01')",
        )
        .execute(&pool)
        .await
        .expect("valid review");

        for rating in [0i64, 11] {
            let out_of_range = sqlx::query(
                "INSERT INTO review (media_id, rating, created_at, updated_at)
                 VALUES ('m-2', ?, '2026-01-01', '2026-01-01')",
            )
            .bind(rating)
            .execute(&pool)
            .await;
            assert!(out_of_range.is_err(), "rating CHECK must reject {rating}");
        }

        let bad_favorite = sqlx::query(
            "INSERT INTO review (media_id, favorite, created_at, updated_at)
             VALUES ('m-2', -1, '2026-01-01', '2026-01-01')",
        )
        .execute(&pool)
        .await;
        assert!(bad_favorite.is_err(), "favorite CHECK must reject -1");

        sqlx::query("DELETE FROM media WHERE id = 'm-1'")
            .execute(&pool)
            .await
            .unwrap();
        let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM review")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(count, 0, "review should cascade-delete with media");

        pool.close().await;
        cleanup_files(&path);
    }

    #[tokio::test]
    async fn collection_members_cascade_both_ways() {
        let (pool, path) = migrated_pool("collection.db").await;
        insert_media(&pool, "m-1").await;
        insert_media(&pool, "m-2").await;
        sqlx::query(
            "INSERT INTO collection (id, name, created_at) VALUES ('c-1', 'Reading', '2026-01-01')",
        )
        .execute(&pool)
        .await
        .unwrap();
        for media_id in ["m-1", "m-2"] {
            sqlx::query(
                "INSERT INTO collection_member (collection_id, media_id, added_at) VALUES ('c-1', ?, '2026-01-01')",
            )
            .bind(media_id)
            .execute(&pool)
            .await
            .unwrap();
        }

        sqlx::query("DELETE FROM media WHERE id = 'm-2'")
            .execute(&pool)
            .await
            .unwrap();
        let (after_media_delete,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM collection_member WHERE collection_id = 'c-1'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            after_media_delete, 1,
            "collection_member should cascade-delete with media"
        );

        sqlx::query("DELETE FROM collection WHERE id = 'c-1'")
            .execute(&pool)
            .await
            .unwrap();
        let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM collection_member")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(
            count, 0,
            "collection_member should cascade-delete with collection"
        );

        pool.close().await;
        cleanup_files(&path);
    }

    #[tokio::test]
    async fn activity_checks_and_cascade() {
        let (pool, path) = migrated_pool("activity.db").await;
        insert_media(&pool, "m-1").await;

        sqlx::query("INSERT INTO activity (id, media_id, kind, created_at) VALUES ('a-1', 'm-1', 'added', '2026-01-01')")
            .execute(&pool)
            .await
            .expect("valid activity kind");

        let bad_kind = sqlx::query(
            "INSERT INTO activity (id, kind, created_at) VALUES ('a-2', 'watched', '2026-01-01')",
        )
        .execute(&pool)
        .await;
        assert!(
            bad_kind.is_err(),
            "activity kind CHECK must reject unknown values"
        );

        sqlx::query("DELETE FROM media WHERE id = 'm-1'")
            .execute(&pool)
            .await
            .unwrap();
        let (count,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM activity")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(count, 0, "activity should cascade-delete with media");

        pool.close().await;
        cleanup_files(&path);
    }

    #[tokio::test]
    async fn trash_kind_check_and_settings_roundtrip() {
        let (pool, path) = migrated_pool("trash_settings.db").await;

        let bad_kind = sqlx::query(
            "INSERT INTO trash (id, kind, payload, deleted_at) VALUES ('t-1', 'file', '{}', '2026-01-01')",
        )
        .execute(&pool)
        .await;
        assert!(
            bad_kind.is_err(),
            "trash kind CHECK must reject unknown values"
        );

        sqlx::query(
            "INSERT INTO trash (id, kind, payload, deleted_at) VALUES ('t-2', 'media', '{}', '2026-01-01')",
        )
        .execute(&pool)
        .await
        .expect("valid trash row");

        sqlx::query("INSERT INTO settings (key, value) VALUES ('ui.language', 'ar')")
            .execute(&pool)
            .await
            .unwrap();
        let (value,): (String,) =
            sqlx::query_as("SELECT value FROM settings WHERE key = 'ui.language'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(value, "ar", "settings should roundtrip values");

        pool.close().await;
        cleanup_files(&path);
    }
}

/// MISSION-112 - only meaningful when the binary is built with SQLCipher
/// (`--features db-encryption`); without it the key pragma is ignored and the
/// plain path runs, so these stay skipped in ordinary CI.
#[cfg(all(test, feature = "db-encryption"))]
mod encryption_tests {
    use super::*;
    use crate::infrastructure::test_support::{cleanup_files, temp_db_path};

    async fn insert_media(pool: &SqlitePool, id: &str) {
        sqlx::query(
            "INSERT INTO media (id, content_type, title_main, created_at, updated_at)
             VALUES (?, 'novel', 'Encrypted Title', '2026-01-01', '2026-01-01')",
        )
        .bind(id)
        .execute(pool)
        .await
        .expect("insert media");
    }

    #[tokio::test]
    async fn encrypted_roundtrip_with_the_same_key() {
        let path = temp_db_path("encrypted.db");
        let pool = init_with(&path, Some("correct-horse")).await.expect("init");
        insert_media(&pool, "m-1").await;
        pool.close().await;

        let pool = init_with(&path, Some("correct-horse"))
            .await
            .expect("reopen with the same key");
        let (title,): (String,) = sqlx::query_as("SELECT title_main FROM media WHERE id = 'm-1'")
            .fetch_one(&pool)
            .await
            .expect("read row");
        assert_eq!(title, "Encrypted Title");
        pool.close().await;
        cleanup_files(&path);
    }

    #[tokio::test]
    async fn wrong_key_is_rejected_at_startup() {
        let path = temp_db_path("wrong-key.db");
        {
            let pool = init_with(&path, Some("correct-horse")).await.expect("init");
            pool.close().await;
        }
        // A mismatched key decrypts garbage: either the open itself fails or
        // integrity_check/migrations do - both must surface as an error.
        let result = init_with(&path, Some("wrong-battery")).await;
        assert!(
            result.is_err(),
            "a wrong passphrase must not yield a usable database"
        );
        cleanup_files(&path);
    }

    #[tokio::test]
    async fn no_key_on_an_encrypted_database_fails() {
        let path = temp_db_path("no-key.db");
        {
            let pool = init_with(&path, Some("correct-horse")).await.expect("init");
            pool.close().await;
        }
        assert!(
            init_with(&path, None).await.is_err(),
            "opening an encrypted database without a key must fail"
        );
        cleanup_files(&path);
    }
}
