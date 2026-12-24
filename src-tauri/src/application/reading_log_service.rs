//! Reading-log sync: the user's e-reader (NovelReader) writes one JSON file per
//! book into a folder, and the library updates itself from it.
//!
//! Unlike the importers, this never asks which rows to add: a file carries a
//! stable book id, so the second and every later read of it updates the same
//! title. Applying a file twice changes nothing, and a file never undoes what
//! the user changed by hand here — only news in the file is applied.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::Mutex;
use std::time::SystemTime;

use base64::Engine as _;
use chrono::{DateTime, Local, SecondsFormat, TimeDelta, Utc};
use sqlx::SqlitePool;

use crate::application::image_service::ImageService;
use crate::application::media_service::{AddMediaInput, MediaService};
use crate::application::progress_service::ProgressService;
use crate::application::tracking_service::TrackingService;
use crate::domain::enums::{ContentType, CoreStatus, MediaStatus};
use crate::domain::identity::{self, IdentityKind};
use crate::domain::value_objects::Title;
use crate::error::AppError;
use crate::infrastructure::db::validate_ipc_path;
use crate::infrastructure::repositories::reading_log::{self, LogState, SessionRecord};
use crate::infrastructure::repositories::{media, tracking};

/// The external-id provider a book's stable reader id is stored under.
pub const PROVIDER: &str = "novelreader";
const FORMAT: &str = "mylore-reading-log";
const VERSION: u32 = 1;
const FOLDER_KEY: &str = "reading_log.folder";
/// Years of sessions plus an embedded cover stay far below this.
const MAX_FILE_BYTES: u64 = 20 * 1024 * 1024;

/// One exported book.
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct LogFile {
    format: String,
    version: u32,
    id: String,
    title: String,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    work_kind: Option<String>,
    #[serde(default)]
    source_url: Option<String>,
    /// Whether the work itself goes on, in the words of [`MediaStatus`].
    #[serde(default)]
    work_status: Option<String>,
    #[serde(default)]
    genres: Vec<String>,
    chapters_read: u32,
    #[serde(default)]
    chapter_count: Option<u32>,
    /// `reading` | `later` | `finished` | `stopped`.
    status: String,
    /// JPEG/PNG/WebP bytes, base64.
    #[serde(default)]
    cover: Option<String>,
    #[serde(default)]
    sessions: Vec<LogSession>,
}

#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct LogSession {
    started_at: DateTime<Utc>,
    seconds: u32,
    #[serde(default)]
    chars: u32,
}

impl LogFile {
    /// The work's own status; a word unknown here is no reason to refuse the file.
    fn pub_status(&self) -> Option<MediaStatus> {
        MediaStatus::from_str(self.work_status.as_deref()?).ok()
    }

    /// When the first sitting began and the last one ended.
    fn span(&self) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
        let end = |s: &LogSession| s.started_at + TimeDelta::seconds(s.seconds.into());
        let first = self.sessions.iter().map(|s| s.started_at).min()?;
        Some((first, self.sessions.iter().map(end).max()?))
    }
}

/// A library title a book might be.
#[derive(Debug, Clone, serde::Serialize)]
pub struct LogCandidate {
    pub media_id: String,
    pub title: String,
}

/// A book whose title resembles a library title: the user decides.
#[derive(Debug, Clone, serde::Serialize)]
pub struct LogQuestion {
    pub source_id: String,
    pub title: String,
    pub candidate: LogCandidate,
}

/// A file that could not be applied.
#[derive(Debug, Clone, serde::Serialize)]
pub struct LogFailure {
    pub file: String,
    pub reason: String,
}

/// What one sync did.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct LogSyncReport {
    pub added: Vec<String>,
    pub updated: Vec<String>,
    pub questions: Vec<LogQuestion>,
    pub failed: Vec<LogFailure>,
}

/// Reading on one local calendar day.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ReadingDay {
    pub date: String,
    pub seconds: i64,
    pub chars: i64,
}

/// Reading time of one title, or of the whole library.
#[derive(Debug, Clone, serde::Serialize)]
pub struct ReadingHistory {
    pub total_seconds: i64,
    pub total_chars: i64,
    /// Days with any reading, oldest first.
    pub days: Vec<ReadingDay>,
    /// Newest first, at most [`MAX_LISTED_SESSIONS`].
    pub sessions: Vec<SessionRecord>,
    pub session_count: usize,
    pub synced_at: Option<String>,
}

const MAX_LISTED_SESSIONS: usize = 200;

enum Applied {
    Added,
    Updated,
    Question(LogQuestion),
}

/// Reading-log use-cases. One instance lives for the whole run: it remembers
/// which files it already read.
pub struct ReadingLogService {
    pool: SqlitePool,
    images: ImageService,
    /// File → (modified, size) as last applied, to skip unchanged files.
    seen: Mutex<HashMap<PathBuf, (SystemTime, u64)>>,
    /// Two overlapping syncs would add the same new book twice.
    running: tokio::sync::Mutex<()>,
}

impl ReadingLogService {
    pub fn new(pool: SqlitePool, images: ImageService) -> Self {
        Self {
            pool,
            images,
            seen: Mutex::default(),
            running: tokio::sync::Mutex::default(),
        }
    }

    pub async fn folder(&self) -> Result<Option<String>, AppError> {
        let row: Option<(String,)> = sqlx::query_as("SELECT value FROM settings WHERE key = ?")
            .bind(FOLDER_KEY)
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.map(|(value,)| value))
    }

    /// Choose the watched folder, or stop syncing with `None`. Choosing a folder
    /// (the same one included) also brings back books deleted here before.
    pub async fn set_folder(&self, folder: Option<&str>) -> Result<(), AppError> {
        self.forget_seen();
        let Some(folder) = folder else {
            sqlx::query("DELETE FROM settings WHERE key = ?")
                .bind(FOLDER_KEY)
                .execute(&self.pool)
                .await?;
            return Ok(());
        };
        if !validate_ipc_path(folder)?.is_dir() {
            return Err(AppError::validation("this folder does not exist"));
        }
        sqlx::query(
            "INSERT INTO settings (key, value) VALUES (?, ?) \
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        )
        .bind(FOLDER_KEY)
        .bind(folder)
        .execute(&self.pool)
        .await?;
        sqlx::query("DELETE FROM reading_log_book")
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    fn forget_seen(&self) {
        self.seen
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
    }

    /// Apply every new or changed file in the folder. With no folder chosen
    /// this does nothing. One bad file never stops the others.
    pub async fn sync(&self) -> Result<LogSyncReport, AppError> {
        let _running = self.running.lock().await;
        let mut report = LogSyncReport::default();
        let Some(folder) = self.folder().await? else {
            return Ok(report);
        };
        let entries = std::fs::read_dir(&folder)
            .map_err(|_| AppError::validation("the reading-log folder cannot be opened"))?;
        let mut files: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
            .collect();
        files.sort();

        for path in files {
            let Ok(meta) = std::fs::metadata(&path) else {
                continue;
            };
            let stamp = (
                meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                meta.len(),
            );
            let unchanged = self
                .seen
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .get(&path)
                == Some(&stamp);
            if unchanged {
                continue;
            }
            match self.apply_file(&path, meta.len()).await {
                Ok(None) => {} // nothing new, or some other app's JSON
                Ok(Some((title, Applied::Added))) => report.added.push(title),
                Ok(Some((title, Applied::Updated))) => report.updated.push(title),
                Ok(Some((_, Applied::Question(question)))) => {
                    report.questions.push(question);
                    continue; // asked again next time until answered
                }
                Err(error) => {
                    report.failed.push(LogFailure {
                        file: file_name(&path),
                        reason: error.to_string(),
                    });
                    continue; // may be half-copied: retry next time
                }
            }
            self.seen
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .insert(path, stamp);
        }
        Ok(report)
    }

    /// Answer a [`LogQuestion`]: link the book to a library title, or add it as
    /// a new one with `None`.
    pub async fn resolve(&self, source_id: &str, media_id: Option<&str>) -> Result<(), AppError> {
        let _running = self.running.lock().await;
        let folder = self
            .folder()
            .await?
            .ok_or_else(|| AppError::validation("no reading-log folder is set"))?;
        for entry in std::fs::read_dir(folder)?.flatten() {
            let path = entry.path();
            if path.extension().is_none_or(|ext| ext != "json") {
                continue;
            }
            let Ok(Some(log)) = read_file(&path, entry.metadata()?.len()) else {
                continue;
            };
            if log.id != source_id {
                continue;
            }
            let id = match media_id {
                Some(id) => {
                    self.link(id, &log).await?;
                    id.to_string()
                }
                None => self.add(&log).await?,
            };
            self.update(&id, &log).await?;
            return Ok(());
        }
        Err(AppError::validation("the log file is no longer there"))
    }

    pub async fn history(&self, media_id: Option<&str>) -> Result<ReadingHistory, AppError> {
        let mut sessions = reading_log::sessions(&self.pool, media_id).await?;
        let mut days: BTreeMap<String, (i64, i64)> = BTreeMap::new();
        for session in &sessions {
            // Our own writes are always RFC3339; the date part is a safe fallback.
            let date = DateTime::parse_from_rfc3339(&session.started_at)
                .map(|at| at.with_timezone(&Local).format("%Y-%m-%d").to_string())
                .unwrap_or_else(|_| session.started_at.chars().take(10).collect());
            let day = days.entry(date).or_default();
            day.0 += session.seconds;
            day.1 += session.chars;
        }
        let session_count = sessions.len();
        let (total_seconds, total_chars) = days
            .values()
            .fold((0, 0), |sum, day| (sum.0 + day.0, sum.1 + day.1));
        sessions.reverse();
        sessions.truncate(MAX_LISTED_SESSIONS);
        let synced_at = match media_id {
            Some(id) => reading_log::state(&self.pool, id)
                .await?
                .map(|state| state.synced_at),
            None => None,
        };
        Ok(ReadingHistory {
            total_seconds,
            total_chars,
            days: days
                .into_iter()
                .map(|(date, (seconds, chars))| ReadingDay {
                    date,
                    seconds,
                    chars,
                })
                .collect(),
            sessions,
            session_count,
            synced_at,
        })
    }

    async fn apply_file(
        &self,
        path: &Path,
        size: u64,
    ) -> Result<Option<(String, Applied)>, AppError> {
        let Some(log) = read_file(path, size)? else {
            return Ok(None);
        };
        let title = log.title.clone();
        if let Some(id) = media::find_by_external_id(&self.pool, PROVIDER, &log.id).await? {
            let news = self.update(&id, &log).await?;
            return Ok(news.then_some((title, Applied::Updated)));
        }

        let (known,): (bool,) =
            sqlx::query_as("SELECT EXISTS (SELECT 1 FROM reading_log_book WHERE source_id = ?)")
                .bind(&log.id)
                .fetch_one(&self.pool)
                .await?;
        if known {
            return Ok(None); // the user deleted this title from the library
        }

        // First sight of this book: is it already in the library by title?
        let candidates = self.readable_candidates().await?;
        let wanted = Title::new(log.title.clone(), None, Vec::new())?;
        let (id, applied) = match identity::best_match(&wanted, &[], &candidates) {
            Some(hit) if hit.kind == IdentityKind::TitleExact => {
                let id = hit.media_id.as_str().to_string();
                self.link(&id, &log).await?;
                (id, Applied::Updated)
            }
            Some(hit) if hit.kind == IdentityKind::Fuzzy => {
                let id = hit.media_id.as_str().to_string();
                let name = candidates
                    .iter()
                    .find(|c| c.media_id == hit.media_id)
                    .map(|c| c.titles.main().to_string())
                    .unwrap_or_default();
                let question = LogQuestion {
                    source_id: log.id,
                    title: title.clone(),
                    candidate: LogCandidate {
                        media_id: id,
                        title: name,
                    },
                };
                return Ok(Some((title, Applied::Question(question))));
            }
            _ => (self.add(&log).await?, Applied::Added),
        };
        self.update(&id, &log).await?;
        Ok(Some((title, applied)))
    }

    /// Library titles a book file could be: things one reads, not yet tied to
    /// another book of the reader.
    async fn readable_candidates(&self) -> Result<Vec<identity::IdentityCandidate>, AppError> {
        let readable: Vec<(String,)> = sqlx::query_as(
            "SELECT id FROM media m WHERE content_type NOT IN \
               ('anime','tv','movie','game','podcast','music') \
             AND NOT EXISTS (SELECT 1 FROM media_external_id e \
                             WHERE e.media_id = m.id AND e.provider = ?)",
        )
        .bind(PROVIDER)
        .fetch_all(&self.pool)
        .await?;
        let readable: std::collections::HashSet<String> =
            readable.into_iter().map(|(id,)| id).collect();
        Ok(media::identity_candidates(&self.pool)
            .await?
            .into_iter()
            .filter(|candidate| readable.contains(candidate.media_id.as_str()))
            .collect())
    }

    /// Remember that this library title is this book.
    async fn link(&self, media_id: &str, log: &LogFile) -> Result<(), AppError> {
        sqlx::query(
            "INSERT INTO media_external_id (media_id, provider, ext_id, url) VALUES (?, ?, ?, ?)",
        )
        .bind(media_id)
        .bind(PROVIDER)
        .bind(&log.id)
        .bind(&log.source_url)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn add(&self, log: &LogFile) -> Result<String, AppError> {
        let content_type = match log.work_kind.as_deref() {
            Some(kind @ ("manga" | "manhwa" | "manhua" | "comic" | "book" | "web_novel")) => kind,
            _ if log.source_url.is_some() => "web_novel",
            _ => "novel",
        };
        let id = MediaService::new(self.pool.clone())
            .add_media(AddMediaInput {
                title: log.title.clone(),
                content_type: content_type.to_string(),
                format: None,
                pub_status: log.pub_status().map(|status| status.as_str().to_string()),
                synopsis: None,
                release_year: None,
                language: None,
                country: None,
                pages: None,
                duration_min: None,
                ep_count: None,
                ch_count: log.chapter_count.map(Into::into),
                genres: log.genres.clone(),
            })
            .await?;
        let id = id.as_str().to_string();
        self.link(&id, log).await?;
        if let Some(author) = log
            .author
            .as_deref()
            .map(str::trim)
            .filter(|a| !a.is_empty())
        {
            let person = media::ensure_person(&self.pool, author, "author").await?;
            sqlx::query("INSERT INTO media_person (media_id, person_id) VALUES (?, ?)")
                .bind(&id)
                .bind(person)
                .execute(&self.pool)
                .await?;
        }
        Ok(id)
    }

    /// Apply what is new in the file to a linked title; false when nothing was.
    async fn update(&self, media_id: &str, log: &LogFile) -> Result<bool, AppError> {
        let record = media::get(&self.pool, media_id)
            .await?
            .ok_or_else(|| AppError::validation(format!("media not found: {media_id}")))?;
        let last = reading_log::state(&self.pool, media_id).await?;
        let before = tracking::get_tracking(&self.pool, media_id).await?;
        let since = Utc::now().to_rfc3339();
        let progress = ProgressService::new(self.pool.clone());
        let read = i64::from(log.chapters_read);
        // Going over a completed title again changes nothing; only chapters past
        // the ones counted here open it again.
        let again = match &before {
            Some(row) if row.core_status == CoreStatus::Completed.as_str() => {
                let done = progress.summary_for(media_id).await?.completed;
                done == 0 || read <= done
            }
            _ => false,
        };

        if record.cover_asset_id.is_none() {
            if let Some(bytes) = log.cover.as_deref().and_then(decode_cover) {
                self.images.set_cover_bytes(media_id, &bytes).await?;
            }
        }
        // The reader's copy knows its own length; a provider's count wins.
        if let (Some(count), None) = (log.chapter_count, &record.provider) {
            if ContentType::from_str(&record.content_type)?.has_serial_units() {
                sqlx::query(
                    "UPDATE media SET ch_count = ?1 WHERE id = ?2 AND COALESCE(ch_count, 0) < ?1",
                )
                .bind(count)
                .bind(media_id)
                .execute(&self.pool)
                .await?;
            }
        }
        // Likewise its status, unless the user chose one or the work is over.
        if let (Some(status), None) = (log.pub_status(), &record.provider) {
            sqlx::query(
                "UPDATE media SET pub_status = ?1 \
                 WHERE id = ?2 AND pub_status NOT IN (?1, 'completed', 'cancelled') \
                   AND NOT EXISTS (SELECT 1 FROM media_field_override \
                                   WHERE media_id = ?2 AND field = 'pub_status')",
            )
            .bind(status.as_str())
            .bind(media_id)
            .execute(&self.pool)
            .await?;
        }

        let further = read > 0 && last.as_ref().is_none_or(|last| read > last.chapters_read);
        let told = last.as_ref().is_none_or(|last| last.status != log.status);
        let auto = before.as_ref().is_none_or(|row| row.auto_track != 0);
        if further && !again {
            progress.advance_to(media_id, read).await?;
        }
        if (told || further && auto) && !again {
            self.apply_status(media_id, log, told && last.is_some())
                .await?;
        }

        let sessions: Vec<SessionRecord> = log
            .sessions
            .iter()
            .map(|session| SessionRecord {
                started_at: session
                    .started_at
                    .to_rfc3339_opts(SecondsFormat::Secs, true),
                seconds: session.seconds.into(),
                chars: session.chars.into(),
            })
            .collect();
        // Written last, together: a failure above is retried in full.
        let mut tx = self.pool.begin().await?;
        let sat = reading_log::add_sessions(&mut tx, media_id, &sessions).await?;
        let news =
            sat || last.is_none_or(|last| last.chapters_read != read || last.status != log.status);
        let state = LogState {
            chapters_read: read,
            status: log.status.clone(),
            synced_at: Utc::now().to_rfc3339(),
        };
        reading_log::set_state(&mut tx, media_id, &state).await?;
        if let Some((first, end)) = log.span() {
            reading_log::date_by_reading(&mut tx, media_id, before.as_ref(), &since, first, end)
                .await?;
        }
        sqlx::query("INSERT OR IGNORE INTO reading_log_book (source_id) VALUES (?)")
            .bind(&log.id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(news)
    }

    /// Move the title to the status the reader shows. A choice made here (on
    /// hold, dropped, repeat) only gives way when the reader's status `changed`
    /// since the last sync.
    async fn apply_status(
        &self,
        media_id: &str,
        log: &LogFile,
        changed: bool,
    ) -> Result<(), AppError> {
        let row = tracking::get_tracking(&self.pool, media_id).await?;
        let mut current = match &row {
            Some(row) => CoreStatus::from_str(&row.core_status)?,
            None => CoreStatus::Planned,
        };
        let chosen = matches!(
            current,
            CoreStatus::OnHold | CoreStatus::Dropped | CoreStatus::Repeat
        );
        if chosen && !changed {
            return Ok(());
        }
        // Whatever it is now, it was begun: that step stamps the start date.
        if log.chapters_read > 0 && matches!(current, CoreStatus::Planned | CoreStatus::Wishlist) {
            current = CoreStatus::InProgress;
            self.set_status(media_id, current).await?;
        }
        let target = match log.status.as_str() {
            "finished" => CoreStatus::Completed,
            "reading" if current != CoreStatus::Repeat => CoreStatus::InProgress,
            "stopped" if current != CoreStatus::Dropped => CoreStatus::OnHold,
            // Put off after it was begun.
            "later" if current == CoreStatus::InProgress => CoreStatus::OnHold,
            "later" if row.is_none() => return self.set_status(media_id, current).await,
            _ => return Ok(()),
        };
        if target != current {
            self.set_status(media_id, target).await?;
        }
        Ok(())
    }

    async fn set_status(&self, media_id: &str, target: CoreStatus) -> Result<(), AppError> {
        TrackingService::new(self.pool.clone())
            .set_status(media_id, target.as_str())
            .await?;
        Ok(())
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_default()
}

/// Parse a log file; `None` when the JSON is not one of ours.
fn read_file(path: &Path, size: u64) -> Result<Option<LogFile>, AppError> {
    if size > MAX_FILE_BYTES {
        return Err(AppError::validation("the file is too large"));
    }
    let raw = std::fs::read(path)?;
    let value: serde_json::Value = serde_json::from_slice(&raw)
        .map_err(|_| AppError::validation("the file is damaged or still being copied"))?;
    if value.get("format").and_then(|f| f.as_str()) != Some(FORMAT) {
        return Ok(None);
    }
    let log: LogFile = serde_json::from_value(value)
        .map_err(|error| AppError::validation(format!("unexpected content: {error}")))?;
    debug_assert_eq!(log.format, FORMAT);
    if log.version > VERSION {
        return Err(AppError::validation(
            "the file was made by a newer reader; update MyLore",
        ));
    }
    if log.id.trim().is_empty() || log.title.trim().is_empty() {
        return Err(AppError::validation("the file has no book id or title"));
    }
    Ok(Some(log))
}

fn decode_cover(encoded: &str) -> Option<Vec<u8>> {
    base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infrastructure::test_support::migrated_pool;

    struct Fixture {
        pool: SqlitePool,
        service: ReadingLogService,
        folder: PathBuf,
    }

    async fn fixture(name: &str) -> Fixture {
        let (pool, _path) = migrated_pool(&format!("{name}.db")).await;
        let folder = std::env::temp_dir().join(format!("mylore-log-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&folder).unwrap();
        let images = ImageService::new(pool.clone(), folder.join("images"));
        let service = ReadingLogService::new(pool.clone(), images);
        service
            .set_folder(Some(&folder.to_string_lossy()))
            .await
            .unwrap();
        Fixture {
            pool,
            service,
            folder,
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.folder);
        }
    }

    impl Fixture {
        fn write(&self, id: &str, title: &str, read: u32, status: &str, sessions: &str) {
            let body = format!(
                r#"{{"format":"{FORMAT}","version":1,"id":"{id}","title":"{title}",
                "author":"كاتب","chaptersRead":{read},"chapterCount":100,"status":"{status}",
                "genres":["Fantasy"],"cover":"/9j/4AAQSkZJRg==","sessions":[{sessions}]}}"#
            );
            // A rewrite in the same clock tick still differs in size or is forced.
            std::fs::write(self.folder.join(format!("{id}.json")), body).unwrap();
            self.service.forget_seen();
        }

        async fn media(&self, id: &str) -> media::MediaRecord {
            let media_id = media::find_by_external_id(&self.pool, PROVIDER, id)
                .await
                .unwrap()
                .expect("linked");
            media::get(&self.pool, &media_id).await.unwrap().unwrap()
        }

        async fn set_status(&self, media_id: &str, status: &str) {
            TrackingService::new(self.pool.clone())
                .set_status(media_id, status)
                .await
                .unwrap();
        }

        async fn tracking(&self, media_id: &str) -> (String, Option<i64>) {
            let row = tracking::get_tracking(&self.pool, media_id)
                .await
                .unwrap()
                .unwrap();
            (row.core_status, row.current_position)
        }
    }

    const FIRST: &str = r#"{"startedAt":"2026-01-01T10:00:00Z","seconds":600,"chars":9000}"#;

    #[tokio::test]
    async fn a_new_book_is_added_once_and_then_only_updated() {
        let f = fixture("reading_log_add").await;
        f.write("b1", "رواية السيف", 10, "reading", FIRST);
        let report = f.service.sync().await.unwrap();
        assert_eq!(report.added, ["رواية السيف"]);

        let record = f.media("b1").await;
        assert_eq!(record.ch_count, Some(100));
        assert!(record.cover_asset_id.is_some());
        assert_eq!(record.people.len(), 1);
        assert_eq!(
            f.tracking(&record.id).await,
            ("in_progress".to_string(), Some(10))
        );

        // Same sitting grew, a second one was added.
        let more = r#"{"startedAt":"2026-01-01T10:00:00Z","seconds":900,"chars":12000},
                      {"startedAt":"2026-01-02T10:00:00Z","seconds":300,"chars":4000}"#;
        f.write("b1", "رواية السيف", 12, "reading", more);
        let report = f.service.sync().await.unwrap();
        assert_eq!((report.added.len(), report.updated.len()), (0, 1));
        let history = f.service.history(Some(&record.id)).await.unwrap();
        assert_eq!((history.total_seconds, history.session_count), (1200, 2));
        assert_eq!(history.days.len(), 2);
        assert_eq!(f.tracking(&record.id).await.1, Some(12));

        // Nothing changed on disk: nothing is read again.
        assert!(f.service.sync().await.unwrap().updated.is_empty());
        // After a relaunch every file is read again, and none of it is news.
        f.service.forget_seen();
        assert!(f.service.sync().await.unwrap().updated.is_empty());
    }

    /// The file is one the reader app wrote itself, not one made to fit.
    #[tokio::test]
    async fn a_file_written_by_the_reader_is_understood() {
        let f = fixture("reading_log_real").await;
        let real = include_str!("../../tests/fixtures/import/novelreader-log.json");
        std::fs::write(f.folder.join("real.json"), real).unwrap();
        f.service.sync().await.unwrap();

        let media = f.media("5527bf4e-64d8-424f-ab2c-3303f267bf1c").await;
        assert_eq!(media.title_main, "رواية: الظل");
        assert_eq!(f.tracking(&media.id).await, ("in_progress".into(), Some(2)));
        let history = f.service.history(Some(&media.id)).await.unwrap();
        assert_eq!(history.total_seconds, 60);
    }

    #[tokio::test]
    async fn old_news_never_undoes_a_change_made_here() {
        let f = fixture("reading_log_manual").await;
        f.write("b1", "Book", 10, "stopped", "");
        f.service.sync().await.unwrap();
        let id = f.media("b1").await.id;
        assert_eq!(f.tracking(&id).await.0, "on_hold");

        f.set_status(&id, "dropped").await;
        ProgressService::new(f.pool.clone())
            .set_position(&id, 7)
            .await
            .unwrap();
        f.service.forget_seen();
        f.service.sync().await.unwrap();
        assert_eq!(f.tracking(&id).await, ("dropped".to_string(), Some(7)));

        // More of it was read, yet only a new status there undoes the choice here.
        f.write("b1", "Book", 11, "stopped", "");
        f.service.sync().await.unwrap();
        assert_eq!(f.tracking(&id).await, ("dropped".to_string(), Some(11)));
        f.write("b1", "Book", 11, "reading", "");
        f.service.sync().await.unwrap();
        assert_eq!(f.tracking(&id).await.0, "in_progress");
        f.write("b1", "Book", 11, "later", "");
        f.service.sync().await.unwrap();
        assert_eq!(f.tracking(&id).await.0, "on_hold");
    }

    #[tokio::test]
    async fn a_completed_title_is_only_reopened_by_new_chapters() {
        let f = fixture("reading_log_again").await;
        f.write("b1", "Book", 100, "finished", "");
        f.service.sync().await.unwrap();
        let id = f.media("b1").await.id;
        f.write("b1", "Book", 3, "reading", "");
        f.service.sync().await.unwrap();
        assert_eq!(f.tracking(&id).await, ("completed".into(), Some(100)));
        f.write("b1", "Book", 101, "reading", "");
        f.service.sync().await.unwrap();
        assert_eq!(f.tracking(&id).await, ("in_progress".into(), Some(101)));

        // Completed here by hand, with no position noted.
        f.write("b2", "Other", 0, "later", "");
        f.service.sync().await.unwrap();
        let id = f.media("b2").await.id;
        assert_eq!(f.tracking(&id).await, ("planned".into(), None));
        f.set_status(&id, "completed").await;
        f.write("b2", "Other", 5, "reading", "");
        f.service.sync().await.unwrap();
        assert_eq!(f.tracking(&id).await, ("completed".into(), None));
    }

    #[tokio::test]
    async fn everything_is_dated_by_the_sittings_not_by_the_sync() {
        let f = fixture("reading_log_dates").await;
        let local = |at: &str| {
            let at = DateTime::parse_from_rfc3339(at).unwrap();
            at.with_timezone(&Local).format("%Y-%m-%d").to_string()
        };
        let first = r#"{"startedAt":"2026-01-01T10:00:00Z","seconds":600,"chars":9000}"#;
        f.write("b1", "Book", 100, "finished", first);
        f.service.sync().await.unwrap();
        let id = f.media("b1").await.id;
        let row = tracking::get_tracking(&f.pool, &id).await.unwrap().unwrap();
        assert_eq!(row.started_at, Some(local("2026-01-01T10:00:00Z")));
        assert_eq!(row.finished_at, Some(local("2026-01-01T10:10:00Z")));
        assert_eq!(row.updated_at, "2026-01-01T10:10:00+00:00");
        let events: Vec<(String, String)> = sqlx::query_as(
            "SELECT kind, substr(created_at, 1, 16) FROM activity \
             WHERE media_id = ? AND kind != 'added' ORDER BY created_at, kind DESC",
        )
        .bind(&id)
        .fetch_all(&f.pool)
        .await
        .unwrap();
        let at = |kind: &str, time: &str| (kind.to_string(), format!("2026-01-01T{time}"));
        assert_eq!(
            events,
            [
                at("started", "10:00"),
                at("progress", "10:10"),
                at("completed", "10:10")
            ]
        );

        // Dates that were already here are the user's.
        f.write("b2", "Other", 1, "reading", "");
        f.service.sync().await.unwrap();
        let id = f.media("b2").await.id;
        let before = tracking::get_tracking(&f.pool, &id).await.unwrap().unwrap();
        assert_eq!(before.started_at, Some(local(&Utc::now().to_rfc3339())));
        f.write("b2", "Other", 100, "finished", first);
        f.service.sync().await.unwrap();
        let row = tracking::get_tracking(&f.pool, &id).await.unwrap().unwrap();
        assert_eq!(row.started_at, before.started_at);
        assert_eq!(row.updated_at, before.updated_at);
    }

    #[tokio::test]
    async fn the_work_going_on_or_ending_is_taken_from_the_reader() {
        let f = fixture("reading_log_work").await;
        let write = |work: &str| {
            let body = format!(
                r#"{{"format":"{FORMAT}","version":1,"id":"b1","title":"Book","chaptersRead":0,
                "status":"reading","sessions":[],"workStatus":{work}}}"#
            );
            std::fs::write(f.folder.join("b1.json"), body).unwrap();
            f.service.forget_seen();
        };
        // A word this version does not know says nothing, and "ongoing" is no
        // news about a work that has ended.
        for (work, expected) in [
            ("null", "unknown"),
            ("\"ongoing\"", "ongoing"),
            ("\"paused?\"", "ongoing"),
            ("\"completed\"", "completed"),
            ("\"ongoing\"", "completed"),
        ] {
            write(work);
            assert!(f.service.sync().await.unwrap().failed.is_empty());
            assert_eq!(f.media("b1").await.pub_status, expected, "{work}");
        }
    }

    #[tokio::test]
    async fn finishing_in_the_reader_completes_the_title() {
        let f = fixture("reading_log_finish").await;
        f.write("b1", "Book", 99, "reading", "");
        f.service.sync().await.unwrap();
        f.write("b1", "Book", 100, "finished", "");
        f.service.sync().await.unwrap();
        let id = f.media("b1").await.id;
        assert_eq!(f.tracking(&id).await.0, "completed");
    }

    #[tokio::test]
    async fn same_title_links_and_a_similar_one_asks() {
        let f = fixture("reading_log_match").await;
        let media_service = MediaService::new(f.pool.clone());
        let mut ids = Vec::new();
        for title in ["Lord of Mysteries", "The Beginning After the End"] {
            sqlx::query(
                "INSERT INTO media (id, content_type, title_main, created_at, updated_at) \
                 VALUES (?1, 'web_novel', ?1, 'x', 'x')",
            )
            .bind(title)
            .execute(&f.pool)
            .await
            .unwrap();
            ids.push(title);
        }
        f.write("b1", "lord of mysteries", 3, "reading", "");
        f.write("b2", "The Beginning After the End 2", 5, "reading", "");
        let report = f.service.sync().await.unwrap();
        assert_eq!(report.updated, ["lord of mysteries"]);
        assert_eq!(f.media("b1").await.id, ids[0]);
        assert_eq!(report.questions.len(), 1);
        assert_eq!(report.questions[0].candidate.media_id, ids[1]);

        f.service.resolve("b2", Some(ids[1])).await.unwrap();
        assert_eq!(f.media("b2").await.id, ids[1]);
        assert!(f.service.sync().await.unwrap().questions.is_empty());
        assert!(media_service.get_media(ids[1]).await.unwrap().is_some());
    }

    #[tokio::test]
    async fn a_deleted_title_stays_deleted_and_undo_brings_its_history_back() {
        use crate::application::trash_service::TrashService;
        let f = fixture("reading_log_deleted").await;
        f.write("b1", "Book", 10, "reading", FIRST);
        f.service.sync().await.unwrap();
        let id = f.media("b1").await.id;

        let trash = TrashService::new(f.pool.clone());
        let trash_id = trash.delete_media(&id).await.unwrap();
        f.service.forget_seen();
        let report = f.service.sync().await.unwrap();
        assert!(report.added.is_empty(), "not added back behind the user");

        trash.restore_media(&trash_id).await.unwrap();
        let history = f.service.history(Some(&id)).await.unwrap();
        assert_eq!(history.total_seconds, 600);
        assert_eq!(f.media("b1").await.id, id);
    }

    #[tokio::test]
    async fn one_bad_file_does_not_stop_the_others() {
        let f = fixture("reading_log_bad").await;
        std::fs::write(f.folder.join("a-half.json"), "{\"format\":").unwrap();
        std::fs::write(f.folder.join("b-foreign.json"), "{\"name\":\"x\"}").unwrap();
        f.write("c1", "Good", 1, "reading", "");
        let report = f.service.sync().await.unwrap();
        assert_eq!(report.added, ["Good"]);
        assert_eq!(report.failed.len(), 1);
        assert_eq!(report.failed[0].file, "a-half.json");
    }

    #[tokio::test]
    async fn chapters_are_marked_for_a_title_that_has_them() {
        let f = fixture("reading_log_nodes").await;
        sqlx::query(
            "INSERT INTO media (id, content_type, title_main, created_at, updated_at) \
             VALUES ('m-1', 'web_novel', 'Book', 'x', 'x')",
        )
        .execute(&f.pool)
        .await
        .unwrap();
        for n in 1..=5 {
            sqlx::query(
                "INSERT INTO content_node (id, media_id, kind, position, created_at) \
                 VALUES (?, 'm-1', 'chapter', ?, 'x')",
            )
            .bind(format!("c{n}"))
            .bind(n)
            .execute(&f.pool)
            .await
            .unwrap();
        }
        f.write("b1", "Book", 3, "reading", "");
        f.service.sync().await.unwrap();
        let summary = ProgressService::new(f.pool.clone())
            .summary_for("m-1")
            .await
            .unwrap();
        assert_eq!((summary.completed, summary.total), (3, 5));
    }
}
