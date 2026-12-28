# MyLore — Database Architecture

> Phase 0 · SQLite + FTS5 schema proposal · August 2026
> Companion: `DOMAIN_MODEL.md`, `ARCHITECTURE.md`

---

## 1. Storage Decision

**SQLite via `sqlx` executed in the Rust backend.**

Options evaluated:

| Option | Verdict |
|--------|---------|
| `tauri-plugin-sql` (sqlx wrapper) | Good for simple apps; SQL runs in the webview via IPC, which spreads DB access across the frontend and complicates transactions/repositories and FTS control. **Not chosen as the primary path.** |
| `sqlx` (async, sqlite) directly in Rust with managed state + migrations | Full control: transactions, FTS5, backup via `VACUUM INTO`, WAL, prepared statements, typed rows. **Chosen.** |
| `rusqlite` (sync) | Simpler sync API; we want async on the Tokio runtime. `sqlx` chosen over it. |
| `tauri-plugin-sql` as a *read-only* convenience for the frontend | Rejected: single access path is simpler and safer (one writer). |

Notes (verified 2026): `sqlx` supports SQLite, FTS5 executes as normal SQL, migrations run inside
transactions; Tauri manages the connection pool as app state. Rust >= 1.77.2 toolchain.

Encryption: **shipped as opt-in** (MISSION-112). A `db-encryption` cargo feature swaps the bundled
SQLite for SQLCipher (vendored OpenSSL) and the passphrase is migrated in place via `PRAGMA rekey`
and stored in the shared secret store (`db.encryption`); `MYLORE_DB_KEY` overrides at startup.
Default builds stay plaintext SQLite. See `ARCHITECTURE.md §11` and `README.md`.

---

## 2. Connectivity & PRAGMAs

- `PRAGMA foreign_keys = ON` (enforced per connection).
- `PRAGMA journal_mode = WAL` — concurrent readers, better crash safety.
- `PRAGMA busy_timeout = 5000`.
- `PRAGMA synchronous = NORMAL` (WAL-safe, fast).
- `PRAGMA recursive_triggers = ON` — cascade deletes re-fire child-table triggers, so
  e.g. deleting a `person` refreshes the FTS index even though the `media_person` link is
  removed by the cascade (MISSION-018).
- `PRAGMA integrity_check` at startup (fast) and before/after restore.
- Single writer via a connection pool (sqlx `SqlitePool`, max_connections=1 for writes with
  read replicas via multiple connections — WAL allows many readers).

## 3. Schema (SQL, v1)

Conventions: TEXT UUID PKs, `created_at`/`updated_at` on user-writable aggregates, FK with
`ON DELETE` semantics chosen per aggregate, indexed FK columns, CHECK constraints for enums.

```sql
-- Baseline (migration 0001): app-level metadata.
CREATE TABLE app_meta (
  key        TEXT PRIMARY KEY,
  value      TEXT NOT NULL,
  updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
);

-- Metadata only. User data lives in separate aggregates (P3).
-- cover_asset_id/banner_asset_id are added by migration 0006 (MISSION-017),
-- once `asset` exists, via ALTER TABLE ADD COLUMN ... REFERENCES asset(id).
-- Enum CHECKs match the migrations.
CREATE TABLE media (
  id              TEXT PRIMARY KEY,          -- UUID
  content_type    TEXT NOT NULL CHECK (content_type IN
                    ('book','novel','web_novel','manga','manhwa','manhua','anime','tv','movie','other')),
  format          TEXT,                      -- optional refinement (light_novel, webtoon, ova, ...)
  title_main      TEXT NOT NULL,
  title_original  TEXT,
  synopsis        TEXT,
  pub_status      TEXT NOT NULL DEFAULT 'unknown' CHECK (pub_status IN
                    ('announced','ongoing','completed','hiatus','cancelled','unknown')),
  start_date      TEXT,                      -- ISO date
  end_date        TEXT,
  release_year    INTEGER,
  language        TEXT,
  country         TEXT,
  content_rating  TEXT,
  pages           INTEGER,                   -- optional aggregate
  duration_min    INTEGER,
  ep_count        INTEGER,                   -- estimate/known count
  ch_count        INTEGER,
  -- cover_asset_id  TEXT REFERENCES asset(id) ON DELETE SET NULL,  (added in migration 0006)
  -- banner_asset_id TEXT REFERENCES asset(id) ON DELETE SET NULL,  (added in migration 0006)
  provider        TEXT,                      -- provenance of current metadata
  provider_url    TEXT,
  metadata_refreshed_at TEXT,
  created_at      TEXT NOT NULL,
  updated_at      TEXT NOT NULL
);

CREATE TABLE media_alt_title (
  media_id  TEXT NOT NULL REFERENCES media(id) ON DELETE CASCADE,
  lang      TEXT NOT NULL,
  title     TEXT NOT NULL,
  PRIMARY KEY (media_id, lang, title)
);

CREATE TABLE person (
  id    TEXT PRIMARY KEY,
  name  TEXT NOT NULL,
  role  TEXT NOT NULL CHECK (role IN
           ('author','artist','director','studio','publisher','network')),
  sort_order INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE media_person (
  media_id   TEXT NOT NULL REFERENCES media(id) ON DELETE CASCADE,
  person_id  TEXT NOT NULL REFERENCES person(id) ON DELETE CASCADE,
  PRIMARY KEY (media_id, person_id)
);

CREATE TABLE genre (id TEXT PRIMARY KEY, name TEXT NOT NULL UNIQUE);
CREATE TABLE media_genre (
  media_id TEXT NOT NULL REFERENCES media(id) ON DELETE CASCADE,
  genre_id TEXT NOT NULL REFERENCES genre(id) ON DELETE CASCADE,
  PRIMARY KEY (media_id, genre_id)
);

CREATE TABLE tag (
  id        TEXT PRIMARY KEY,
  name      TEXT NOT NULL,
  scope     TEXT NOT NULL CHECK (scope IN ('domain','personal')),
  source    TEXT
);
CREATE TABLE media_tag (
  media_id TEXT NOT NULL REFERENCES media(id) ON DELETE CASCADE,
  tag_id   TEXT NOT NULL REFERENCES tag(id) ON DELETE CASCADE,
  PRIMARY KEY (media_id, tag_id)
);

-- Generic hierarchy tree (DOMAIN_MODEL §2.2)
CREATE TABLE content_node (
  id           TEXT PRIMARY KEY,
  media_id     TEXT NOT NULL REFERENCES media(id) ON DELETE CASCADE,
  parent_id    TEXT REFERENCES content_node(id) ON DELETE CASCADE,
  kind         TEXT NOT NULL CHECK (kind IN
                 ('season','episode','volume','chapter','page_range','track','issue','node')),
  position     INTEGER NOT NULL,
  number       TEXT,             -- display number (e.g. "12.5")
  title        TEXT,
  release_date TEXT,
  duration_min INTEGER,
  page_count   INTEGER,
  synopsis     TEXT,
  external_id  TEXT,             -- provider node id (per media, single provider of nodes)
  is_special   INTEGER NOT NULL DEFAULT 0,
  created_at   TEXT NOT NULL
);
CREATE INDEX idx_node_media ON content_node(media_id, kind, position);
CREATE INDEX idx_node_parent ON content_node(parent_id, position);

-- External identity / deduplication (REQ-MEDIA-005)
CREATE TABLE media_external_id (
  media_id  TEXT NOT NULL REFERENCES media(id) ON DELETE CASCADE,
  provider  TEXT NOT NULL,
  ext_id    TEXT NOT NULL,
  url       TEXT,
  PRIMARY KEY (provider, ext_id),
  UNIQUE (media_id, provider)
);

-- Media relationships (sequel/prequel/adaptation/...)
CREATE TABLE media_relation (
  from_id   TEXT NOT NULL REFERENCES media(id) ON DELETE CASCADE,
  to_id     TEXT NOT NULL REFERENCES media(id) ON DELETE CASCADE,
  relation  TEXT NOT NULL CHECK (relation IN
              ('sequel','prequel','adaptation','same_universe','spin_off','other')),
  PRIMARY KEY (from_id, to_id, relation),
  CHECK (from_id <> to_id)
);

-- User-owned aggregates (P3 separation)
CREATE TABLE tracking (
  media_id     TEXT PRIMARY KEY REFERENCES media(id) ON DELETE CASCADE,
  core_status  TEXT NOT NULL CHECK (core_status IN
                 ('planned','in_progress','completed','on_hold','dropped','repeat','wishlist')),
  custom_status_id TEXT REFERENCES status(id) ON DELETE SET NULL,
  started_at   TEXT,
  finished_at  TEXT,
  repeat_count INTEGER NOT NULL DEFAULT 0 CHECK (repeat_count >= 0),
  current_node_id TEXT REFERENCES content_node(id) ON DELETE SET NULL,
  current_position INTEGER,      -- fast "chapter 12" / "ep 5" without node rows
  updated_at   TEXT NOT NULL
);
CREATE INDEX idx_tracking_core_status ON tracking(core_status);
CREATE INDEX idx_tracking_updated_at ON tracking(updated_at);

CREATE TABLE status (
  id       TEXT PRIMARY KEY,
  name     TEXT NOT NULL,
  bucket   TEXT NOT NULL CHECK (bucket IN
             ('planned','in_progress','completed','on_hold','dropped','repeat','wishlist')),
  is_system INTEGER NOT NULL DEFAULT 0,
  sort_order INTEGER NOT NULL DEFAULT 0
);
-- Seeded core statuses (is_system=1): planned, in_progress, completed,
-- on_hold, dropped, repeat, wishlist (MISSION-016).

CREATE TABLE node_progress (
  node_id    TEXT NOT NULL REFERENCES content_node(id) ON DELETE CASCADE,
  state      TEXT NOT NULL CHECK (state IN ('unread','read','watched','skipped','partial')),
  read_at    TEXT,
  note       TEXT,
  rating     INTEGER CHECK (rating BETWEEN 1 AND 10),
  updated_at TEXT NOT NULL,
  PRIMARY KEY (node_id)
);

CREATE TABLE review (
  media_id     TEXT PRIMARY KEY REFERENCES media(id) ON DELETE CASCADE,
  rating       INTEGER CHECK (rating BETWEEN 1 AND 10),
  review       TEXT,
  short_review TEXT,
  notes        TEXT,
  favorite     INTEGER NOT NULL DEFAULT 0 CHECK (favorite IN (0, 1)),
  is_spoiler   INTEGER NOT NULL DEFAULT 0 CHECK (is_spoiler IN (0, 1)),
  created_at   TEXT NOT NULL,
  updated_at   TEXT NOT NULL
);

CREATE TABLE collection (
  id         TEXT PRIMARY KEY,
  name       TEXT NOT NULL,
  is_smart   INTEGER NOT NULL DEFAULT 0 CHECK (is_smart IN (0, 1)),
  filter_def TEXT,               -- JSON filter definition for smart collections
  sort_order INTEGER NOT NULL DEFAULT 0,
  created_at TEXT NOT NULL
);
CREATE TABLE collection_member (
  collection_id TEXT NOT NULL REFERENCES collection(id) ON DELETE CASCADE,
  media_id      TEXT NOT NULL REFERENCES media(id) ON DELETE CASCADE,
  position      INTEGER NOT NULL DEFAULT 0,
  added_at      TEXT NOT NULL,
  PRIMARY KEY (collection_id, media_id)
);

CREATE TABLE asset (
  id            TEXT PRIMARY KEY,
  kind          TEXT NOT NULL CHECK (kind IN ('cover','banner','avatar','node_image')),
  remote_url    TEXT,
  local_path    TEXT,
  status        TEXT NOT NULL DEFAULT 'remote' CHECK (status IN ('remote','cached','failed','missing')),
  mime_type     TEXT,
  width         INTEGER,
  height        INTEGER,
  etag          TEXT,
  last_fetched_at TEXT,
  created_at    TEXT NOT NULL
);

-- provider_setting: NOT created. MISSION-063 shipped provider configuration as
-- `providers.json` (enabled flags) in the app data dir + the shared secret store
-- (`api_keys.json`, MISSION-139) for API keys — never in the DB, never in the
-- webview. The table below is kept only as a record of the original proposal.

CREATE TABLE settings (
  key   TEXT PRIMARY KEY,
  value TEXT NOT NULL
);

-- Activity log for statistics, calendar, undo (append-only)
CREATE TABLE activity (
  id         TEXT PRIMARY KEY,
  media_id   TEXT REFERENCES media(id) ON DELETE CASCADE,
  node_id    TEXT REFERENCES content_node(id) ON DELETE CASCADE,
  kind       TEXT NOT NULL CHECK (kind IN
               ('added','started','progress','completed','repeat','reviewed','deleted','merged','imported')),
  meta       TEXT,               -- JSON
  created_at TEXT NOT NULL
);
CREATE INDEX idx_activity_media ON activity(media_id, created_at);

-- Trash / recovery (REQ-MEDIA-007)
CREATE TABLE trash (
  id           TEXT PRIMARY KEY,
  kind         TEXT NOT NULL CHECK (kind IN ('media','merge','bulk')),
  payload      TEXT NOT NULL,    -- full JSON before-image
  deleted_at   TEXT NOT NULL,
  restored     INTEGER NOT NULL DEFAULT 0 CHECK (restored IN (0, 1))
);
```

### 3.1 Reference-data seeds (migration 0002)

- **genres** (broad categories): action, adventure, comedy, crime, drama, fantasy, historical,
  horror, mystery, psychological, romance, science_fiction, slice_of_life, sports, supernatural,
  thriller, tragedy, war.
- **tags** (domain/community, `scope='domain'`): isekai, reincarnation, time_travel, otome,
  slow_burn, smut, wuxia, xianxia, xuanhuan, cultivation, harem, reverse_harem, shoujo_ai,
  shounen_ai, yuri, yaoi, system, dungeon, academy, game_elements, litrpg.
- Personal tags (`scope='personal'`) are user-created; no seeds.

## 4. Full-Text Search (FTS5)

- **Index (migration 0007, MISSION-018):** two FTS5 virtual tables sharing one assembled
  document per media, `rowid = media rowid`, built from the `v_media_fts_source` view:

```sql
CREATE VIRTUAL TABLE media_fts USING fts5(
  title, alt_titles, synopsis, people, genres, tags, notes, review, external_ids
);
CREATE VIRTUAL TABLE media_fts_cjk USING fts5(
  cjk,
  tokenize = 'trigram'
);
```

- **Stored content, not contentless.** FTS5's special `'delete'` command on a contentless table
  either requires the deleted values (which refresh triggers cannot know) or silently leaves
  orphaned index terms, so a refresh would keep stale matches. Stored content lets triggers use
  plain `DELETE ... WHERE rowid = ?`, which removes the terms correctly (verified 2026).
- **Refresh triggers:** 21 triggers (insert/delete/update on `media`, `media_alt_title`,
  `media_person`, `media_genre`, `media_tag`, `review`, `media_external_id`) delete + reinsert
  the media's document. Cascade deletes re-fire them because connections run with
  `PRAGMA recursive_triggers = ON`.
- **`infrastructure::fts::rebuild`** wipes both tables and repopulates them from the view in one
  transaction — the repair/migration path (bulk import may call it instead of per-row triggers).
- **Tokenization for multilingual titles** (REQ-SEARCH-003):
  - `unicode61` handles Latin + Arabic reasonably (Arabic is space-delimited; we normalize
    diacritics/Alef/Ya/Ta-marbuta before indexing & querying).
  - CJK (ja/zh/ko) needs **`trigram` tokenizer** for substring matching; the `cjk` column is the
    full assembled document, indexed as 3-grams.
  - Arabic folding happens in SQL at index time (view); the **query side must apply the same
    fold** (case-fold, diacritic-fold, script folding) before `MATCH`.
  - Query pipeline: normalize user input the same way, then build FTS5 MATCH (prefix + phrase)
    with `rank` ordering (BM25).

## 5. Indexes & Query Support

- `idx_node_media (media_id, kind, position)` — tree walks, per-type listings (MISSION-014).
- `idx_node_parent (parent_id, position)` — children listings (MISSION-014).
- `tracking(core_status)`, `tracking(updated_at)` — dashboards, "continue" queries.
- `media(content_type)`, `media(title_main)` — library filtering; `title_main` used for the
  non-FTS fast path (startsWith).
- `node_progress` PK on node_id — fast per-node status; aggregate progress is
  `SELECT COUNT(*) FROM node_progress WHERE node_id IN (…chapters…) AND state='read'`.

Cross-row invariants that SQLite cannot express are enforced by Rust validators
(`infrastructure::content_node`, MISSION-014): a node's parent must belong to the same
`media_id`, and the parent chain must stay acyclic.

### 5.1 Repositories (MISSION-019)

Typed persistence layer under `infrastructure::repositories`, one module per aggregate, each
operating on the shared `SqlitePool`:

- **media** — full-aggregate create/get/update (row + alt titles, person/genre/tag links,
  external ids, relations in one tx), delete (FK cascade + FTS triggers), `find_by_external_id`
  (dedup), `list` (filter: content_type/pub_status/genre/tag/favorite; sort: title/created/updated/
  release_year; paginate) + `count`, and `search` (FTS5 unicode61 + trigram, Arabic-fold applied
  to the query via `fts::normalize_query`).
- **node** — create/reparent/update/delete/children/list with the `content_node` validators
  enforced before writes (rejects cross-media parents and cycles).
- **tracking** — `tracking` row upsert/get/delete plus `node_progress` upsert/read and
  `count_nodes_in_state` aggregates.
- **review**, **collection** (CRUD + member add/remove/replace), **asset**, **activity**
  (append-only log).

Repositories are clock-free (timestamps are supplied by callers) and never write to the FTS
tables — triggers keep the index fresh.

### 5.2 Benchmarks (MISSION-021)

Baselines measured on a Windows 11 dev machine, `cargo bench --bench database` (release).
Each insert sample runs against a fresh in-memory migrated database (full schema + seeds), so
numbers are independent of prior samples. Full results in `src-tauri/benches/database.rs`.

| Scenario | 1k | 10k | Notes |
|----------|-----|-----|-------|
| Insert — repo path (`media::create`, per-row tx) | ~349 ms (~0.35 ms/row) | ~3.66 s | manual-add path; includes FTS triggers |
| Insert — bulk raw, one transaction | ~184 ms | ~1.90 s | ~2× faster than repo path |
| Search — FTS5 `media::search` | — | **~110 µs** at 10k/50k/100k rows | flat with row count; selective (~1% hit) and no-match both ≈ 100–115 µs |

- **Search is index-bound, not data-bound:** latency is ~110 µs at 10k and unchanged at 100k
  rows — FTS5 `rank` queries cost O(log n); there is no scan penalty at library scale.
- **Bulk import (MISSION-067) should batch in one transaction:** raw one-tx inserts are ~2×
  faster than a per-row repository loop (1.90 s vs 3.76 s for 10k), in addition to providing
  atomicity + a per-item savepoint report.
- The repo path is the floor for single adds (~0.35 ms/row); a single `media::create` round-trip
  is far under the interaction budget even with 100k-row indexes present.

## 6. Migrations

- Versioned `.sql` files (`migrations/0001_init.sql` … latest) run through `sqlx::migrate!` at
  startup, each **inside a transaction** (verified 2026: sqlx-sqlite wraps migration SQL +
  bookkeeping in a single transaction; see `migrate.rs`). Wired as `db::migrate` in MISSION-012.
- Migration 0006 adds `media.cover_asset_id`/`banner_asset_id` via `ALTER TABLE ADD COLUMN`
  after `asset` exists (SQLite rejects writes through an FK pointing at a missing parent, so the
  columns had to wait for the `asset` table).
- Policy:
  - Never edit an applied migration. sqlx stores each file's SHA-384 in `_sqlx_migrations` and
    **refuses to open a database whose recorded checksum differs** — an edit in place does not
    "update" the schema, it makes every existing install fail to start. `0013` was rewritten after
    it had been applied (`b962ead`) and the app died on startup for anyone with an older database;
    the file was restored to the applied bytes and `applied_migrations_are_never_edited`
    (`infrastructure/db.rs`) now pins every embedded checksum so the drift fails `cargo test`
    instead of a user's launch.
  - Backward-compatible only (additive) for app updates; destructive changes happen in the next
    major version behind a backup + explicit confirm.
  - Before any migration run: automatic DB backup to the backup dir (crash/migration-failure
    recovery, REQ-BACKUP-002).
  - After migration: `PRAGMA integrity_check`; on failure, restore the pre-migration backup.
- `schema_version` tracked by sqlx `_sqlx_migrations`; backups record it and `BackupService`
  refuses a snapshot whose schema is newer than the running build (MISSION-142).

### 6.1 Migrations beyond the v1 schema (0008–0018)

The v1 DDL above is the baseline (0001–0007). Later migrations are recorded here (MISSION-148):

| Migration | Mission | What it adds |
|-----------|---------|--------------|
| `0008_tracking_mode.sql` | MISSION-052 | `tracking.auto_track INTEGER NOT NULL DEFAULT 1` — Normal (auto-status) vs Manual mode. |
| `0009_review_metadata.sql` | MISSION-079 | `review.moods` / `review.content_warnings` (canonical JSON arrays), `review.pace TEXT CHECK (slow\|medium\|fast)`, `review.warnings_acknowledged_at`. |
| `0010_calendar.sql` | MISSION-081 | Index-only: `activity(created_at)`, `content_node(release_date)` for the calendar queries. |
| `0011_recap.sql` | MISSION-082 | Index-only: `activity(kind, created_at)` for the year-in-review recap. |
| `0012_reading.sql` | MISSION-083 | Index-only: `node_progress(read_at)` for the reading recap. |
| `0013_new_content_types.sql` | MISSION-109 | Widens the `media.content_type` CHECK via `PRAGMA writable_schema` (adds `game`, `podcast`, `music`, `comic`) — no table rebuild. |
| `0014_reading_groups.sql` | MISSION-114 | Reading-group aggregate (separate from user data, ADR-007): `reading_group`, `group_member`, `group_shelf`, `group_note`. References works by a stable cross-device work key, never `media.id`. |
| `0015_reading_group_p2p.sql` | MISSION-115 | `group_doc` — one encoded CRDT (yrs) document per (group, work) holding the shared notes, with a `pending_ops`/`compacted_at` compaction policy. Additive; the plain `group_note` table stays the non-p2p source of truth. The reserved `work_key = '~state'` (MISSION-118) holds the group state document instead of a work's notes — self-announced member names and shelf entries — which is projected into `group_member`/`group_shelf`; a work key is `provider:value` or `h:<hex>`, so the sentinel can never collide with one. |
| `0016_reading_group_transport.sql` | MISSION-116 | Relay transport: `group_relay` (a group's relay set), `group_outbox` (outbox-first queue of sealed envelopes, with `sent_at`/`attempts`/`last_error`), `group_event_seen` (message-id dedup gate). Chunking stays in the transport layer, so one row holds one whole envelope. `group_outbox.topic`/`work_key` are local bookkeeping only — MISSION-118 moved the topic inside the sealed payload, so no relay sees it, and a key rotation clears the pending rows (`clear_outbox`). |
| `0017_group_work_origin.sql` | MISSION-160 | `group_work_origin` — the one-way seam a copied work leaves behind: `(group_id, work_key) → media_id`, primary-keyed so pressing "add to my library" twice cannot create a second title, and cascading with the media row so deleting the copy frees the key again. It is the only table that crosses from the group aggregate to `media` (ADR-007), and only in the direction "I took a copy". |
| `0018_media_field_override.sql` | MISSION-161 | `media_field_override` — the provider-owned fields the user pinned by editing them by hand, keyed `(media_id, field)` with the same field names the enrich diff uses. A refresh keeps a pinned field and reports it back as `kept` instead of silently replacing the edit; `unpin` releases it. Cascades with the media row. |
| `0019_reading_log.sql` | — | Reading logs from the user's e-reader: `reading_session` (one sitting, keyed `(media_id, started_at)` so reading a file twice adds nothing), `reading_log` (what the last file said about a title, so only news is applied) and `reading_log_book` (every book ever taken, so a title deleted here is not added again). The first two cascade with the media row. |
| `0020_group_member_revoked.sql` | MISSION-181 | Adds `group_member.removed_at` (+ index): member removal is a soft delete (tombstone) instead of deleting the row, so a stale state-document announcement or a peer that has not seen the removal cannot project the member back into `group_member`. Reads (`list_members`/`get_member`) hide removed rows; a deliberate re-add lifts the tombstone. |

- Migrations 0010–0012 are index-only (no schema/column change), so they are invisible in the v1
  DDL above; 0008/0009 add columns to `tracking`/`review`; 0013 rewrites the `media` CHECK; 0014–0016
  add the reading-group aggregate and its p2p/transport tables, 0017 the copy-origin seam that links
  a group work back to a media row, 0018 the record of which fields a hand edit owns (its own
  section would live in `ARCHITECTURE.md §6`), and 0019 the reading-log tables.
- `sqlx::migrate!` is re-checked at every startup; the pre-migration backup hook (MISSION-087)
  snapshots the database whenever `pending_migrations` is non-zero.

## 7. Backup & Restore

- **Backup format:** a single portable `.mylore` archive = SQLite file (via `VACUUM INTO` for a
  consistent online snapshot) + `assets/` manifest + `meta.json` (app version, schema version,
  createdAt, checksums). Zip container.
- **Restore:** validate archive (checksums, `PRAGMA integrity_check`), move current DB aside to
  a `quarantine/` folder (never overwrite silently), open new DB, verify, then delete quarantine
  on success — fully reversible.
- **Automatic:** schedule in preferences (on startup, interval, before migration); rotation keeps
  N latest + one monthly; old backups pruned.
- Import/export of the archive is a first-class UI flow.

## 8. Integrity & Concurrency Summary

- FK enforced (PRAGMA), CHECK constraints, UNIQUE identities.
- Multi-row operations in transactions; batch import in a single transaction with savepoints for
  per-item rollback and a result report.
- WAL + busy_timeout prevent lock contention; a 5s timeout surfaces a typed error, never a hang.
- `updated_at` maintained on aggregates to support future sync conflict policy.
