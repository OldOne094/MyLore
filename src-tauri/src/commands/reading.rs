//! Reading recap commands (MISSION-083). Thin handler — the recap assembly
//! lives in `application::reading_recap_service`.

use std::sync::Arc;

use sqlx::SqlitePool;
use tauri::command;
use tauri::State;
use tracing::info;

use crate::application::reading_log_service::{LogSyncReport, ReadingHistory, ReadingLogService};
use crate::application::reading_recap_service::{ReadingRecap, ReadingRecapService};
use crate::error::AppError;

/// Resolve the reading recap for one year: pages & chapters consumed per
/// month (bucketed by local time), the year totals, and the all-time mood /
/// pace / format taste distributions.
#[command]
pub async fn reading_recap(
    state: State<'_, SqlitePool>,
    year: u16,
) -> Result<ReadingRecap, AppError> {
    info!("reading_recap invoked");
    let service = ReadingRecapService::new(state.inner().clone());
    service.recap(year).await
}

/// The folder watched for e-reader logs, or null.
#[command]
pub async fn reading_log_folder(
    service: State<'_, Arc<ReadingLogService>>,
) -> Result<Option<String>, AppError> {
    service.folder().await
}

/// Watch another folder for e-reader logs, or stop with null.
#[command]
pub async fn reading_log_set_folder(
    service: State<'_, Arc<ReadingLogService>>,
    path: Option<String>,
) -> Result<(), AppError> {
    info!("reading_log_set_folder invoked");
    service.set_folder(path.as_deref()).await
}

/// Apply every new or changed e-reader log in the watched folder.
#[command]
pub async fn reading_log_sync(
    service: State<'_, Arc<ReadingLogService>>,
) -> Result<LogSyncReport, AppError> {
    service.sync().await
}

/// Link a log's book to a library title, or add it as new with null.
#[command]
pub async fn reading_log_resolve(
    service: State<'_, Arc<ReadingLogService>>,
    source_id: String,
    media_id: Option<String>,
) -> Result<(), AppError> {
    info!(source_id, "reading_log_resolve invoked");
    service.resolve(&source_id, media_id.as_deref()).await
}

/// Reading time per day plus the latest sessions, for one title or (with null)
/// the whole library.
#[command]
pub async fn reading_history(
    service: State<'_, Arc<ReadingLogService>>,
    media_id: Option<String>,
) -> Result<ReadingHistory, AppError> {
    service.history(media_id.as_deref()).await
}
