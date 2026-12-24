//! Reading sessions and the last-seen state of each e-reader log file.

use chrono::{DateTime, Local, Utc};
use sqlx::SqlitePool;

use crate::error::AppError;
use crate::infrastructure::repositories::tracking::{TrackingRecord, UNIT_KINDS};

/// One sitting with a book.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SessionRecord {
    /// RFC3339 in UTC, so text order is time order.
    pub started_at: String,
    pub seconds: i64,
    pub chars: i64,
}

/// What the last applied log file said about a title.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LogState {
    pub chapters_read: i64,
    pub status: String,
    pub synced_at: String,
}

type Tx<'e> = sqlx::Transaction<'e, sqlx::Sqlite>;

/// Add sessions; one that is already stored only ever grows (a file exported
/// mid-sitting carries a shorter version of it). True when any was news.
pub async fn add_sessions(
    tx: &mut Tx<'_>,
    media_id: &str,
    sessions: &[SessionRecord],
) -> Result<bool, AppError> {
    let mut news = false;
    for session in sessions {
        let done = sqlx::query(
            "INSERT INTO reading_session (media_id, started_at, seconds, chars) \
             VALUES (?, ?, ?, ?) \
             ON CONFLICT(media_id, started_at) DO UPDATE SET \
               seconds = MAX(seconds, excluded.seconds), chars = MAX(chars, excluded.chars) \
             WHERE excluded.seconds > seconds OR excluded.chars > chars",
        )
        .bind(media_id)
        .bind(&session.started_at)
        .bind(session.seconds)
        .bind(session.chars)
        .execute(&mut **tx)
        .await?;
        news |= done.rows_affected() > 0;
    }
    Ok(news)
}

/// Sessions of one media, or of the whole library, oldest first.
pub async fn sessions(
    pool: &SqlitePool,
    media_id: Option<&str>,
) -> Result<Vec<SessionRecord>, AppError> {
    let rows: Vec<(String, i64, i64)> = sqlx::query_as(
        "SELECT started_at, seconds, chars FROM reading_session \
         WHERE ?1 IS NULL OR media_id = ?1 ORDER BY started_at",
    )
    .bind(media_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(started_at, seconds, chars)| SessionRecord {
            started_at,
            seconds,
            chars,
        })
        .collect())
}

/// When the chapters of titles without chapter rows were read: every sitting
/// (its start) with its share of the title's chapters, by the text it covered,
/// or by its length when the reader does not count text (comics).
/// shortcut: chapters jumped over count as read, until the log names the ones read.
pub async fn chapters_by_sitting(pool: &SqlitePool) -> Result<Vec<(String, f64)>, AppError> {
    let sql = format!(
        "WITH sat AS ( \
           SELECT s.media_id, s.started_at, l.chapters_read, \
                  1.0 * IIF(SUM(s.chars) OVER (PARTITION BY s.media_id) > 0, s.chars, s.seconds) \
                    AS weight \
           FROM reading_session s JOIN reading_log l ON l.media_id = s.media_id \
           WHERE NOT EXISTS (SELECT 1 FROM content_node cn \
                             WHERE cn.media_id = s.media_id AND cn.kind IN ({UNIT_KINDS})) \
         ) \
         SELECT started_at, COALESCE( \
           chapters_read * weight / SUM(weight) OVER (PARTITION BY media_id), 0.0) FROM sat"
    );
    Ok(sqlx::query_as(&sql).fetch_all(pool).await?)
}

pub async fn state(pool: &SqlitePool, media_id: &str) -> Result<Option<LogState>, AppError> {
    let row: Option<(i64, String, String)> = sqlx::query_as(
        "SELECT chapters_read, status, synced_at FROM reading_log WHERE media_id = ?",
    )
    .bind(media_id)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|(chapters_read, status, synced_at)| LogState {
        chapters_read,
        status,
        synced_at,
    }))
}

pub async fn set_state(tx: &mut Tx<'_>, media_id: &str, state: &LogState) -> Result<(), AppError> {
    sqlx::query(
        "INSERT INTO reading_log (media_id, chapters_read, status, synced_at) \
         VALUES (?, ?, ?, ?) \
         ON CONFLICT(media_id) DO UPDATE SET chapters_read = excluded.chapters_read, \
           status = excluded.status, synced_at = excluded.synced_at",
    )
    .bind(media_id)
    .bind(state.chapters_read)
    .bind(&state.status)
    .bind(&state.synced_at)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// The services stamp everything a sync changes with the moment of the sync.
/// Put back when the reading itself happened; a date set before the sync stays.
/// `before` is the tracking row the sync found and `since` the time it began.
pub async fn date_by_reading(
    tx: &mut Tx<'_>,
    media_id: &str,
    before: Option<&TrackingRecord>,
    since: &str,
    first: DateTime<Utc>,
    last: DateTime<Utc>,
) -> Result<(), AppError> {
    let day = |at: DateTime<Utc>| at.with_timezone(&Local).format("%Y-%m-%d").to_string();
    let started = before.and_then(|row| row.started_at.as_deref());
    let last_at = last.to_rfc3339();
    sqlx::query(
        "UPDATE tracking SET \
           started_at = CASE WHEN started_at IS NULL THEN NULL ELSE COALESCE(?2, ?3) END, \
           finished_at = CASE WHEN finished_at IS NULL THEN NULL ELSE COALESCE(?4, ?5) END, \
           updated_at = MAX(COALESCE(?6, ''), ?7) \
         WHERE media_id = ?1",
    )
    .bind(media_id)
    .bind(started)
    .bind(day(first))
    .bind(before.and_then(|row| row.finished_at.as_deref()))
    .bind(day(last))
    .bind(before.map(|row| row.updated_at.as_str()))
    .bind(&last_at)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "UPDATE activity SET created_at = CASE kind WHEN 'started' THEN ?3 ELSE ?4 END \
         WHERE media_id = ?1 AND created_at >= ?2 AND kind IN ('started','progress','completed')",
    )
    .bind(media_id)
    .bind(since)
    .bind(if started.is_none() {
        first.to_rfc3339()
    } else {
        last_at.clone()
    })
    .bind(&last_at)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "UPDATE node_progress SET read_at = ?3 WHERE read_at >= ?2 \
         AND node_id IN (SELECT id FROM content_node WHERE media_id = ?1)",
    )
    .bind(media_id)
    .bind(since)
    .bind(&last_at)
    .execute(&mut **tx)
    .await?;
    Ok(())
}
