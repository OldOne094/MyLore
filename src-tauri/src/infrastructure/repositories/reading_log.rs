//! Reading sessions and the last-seen state of each e-reader log file.

use sqlx::SqlitePool;

use crate::error::AppError;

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
