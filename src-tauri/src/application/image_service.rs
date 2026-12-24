//! Cover/banner image pipeline (MISSION-062).
//!
//! `ImageService` resolves an `asset` row to a local, cached file — the
//! download/cache + broken-URL + cache-policy brain. Resolving an asset never
//! fails on a bad URL: it flips the row's status instead (`cached` / `failed`
//! / `missing`) and reports the outcome as an `AssetView` so the UI can pick
//! a cached file or fall back to a placeholder.
//!
//! Cache policy:
//! - `cached` + file on disk → serve local, no network.
//! - `cached` but file gone → treat as `remote` (re-download).
//! - `remote` → download now.
//! - `failed` → retry only after a cooldown (`FAILED_RETRY_COOLDOWN`) measured
//!   from `last_fetched_at`; within the cooldown the failure is served as-is.
//! - `missing` → permanent broken URL; never auto-retried.

use std::time::Duration;

use chrono::{DateTime, Utc};
use sqlx::SqlitePool;
use tracing::{info, warn};

use crate::error::AppError;
use crate::infrastructure::images::{ImageCache, ImageClient, ImageError};
use crate::infrastructure::repositories::asset as asset_repo;
use crate::infrastructure::repositories::asset::AssetRecord;
use crate::infrastructure::repositories::media as media_repo;
use crate::infrastructure::repositories::media::MediaRecord;

/// How long a `failed` asset must wait before a resolve retries it.
pub const FAILED_RETRY_COOLDOWN: Duration = Duration::from_secs(60 * 60);
/// How many cover/banner downloads `resolve_many` keeps in flight at once
/// (code-review: a grid's assets used to download one after another).
const RESOLVE_CONCURRENCY: usize = 6;

/// Cache-policy timestamps older than now trigger a retry of a `failed` asset.
fn now_rfc3339() -> String {
    Utc::now().to_rfc3339()
}

fn parse_timestamp(raw: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|dt| dt.with_timezone(&Utc))
}

/// IPC-facing asset snapshot.
#[derive(Debug, Clone, serde::Serialize)]
pub struct AssetView {
    pub id: String,
    pub kind: String,
    pub status: String,
    pub local_path: Option<String>,
    pub remote_url: Option<String>,
    pub mime_type: Option<String>,
}

impl From<AssetRecord> for AssetView {
    fn from(a: AssetRecord) -> Self {
        AssetView {
            id: a.id,
            kind: a.kind,
            status: a.status,
            local_path: a.local_path,
            remote_url: a.remote_url,
            mime_type: a.mime_type,
        }
    }
}

/// Which of a media's two pictures: the 2:3 cover, or the wide background.
#[derive(Clone, Copy)]
pub enum ArtSlot {
    Cover,
    Banner,
}

/// The image download/cache pipeline.
#[derive(Clone)]
pub struct ImageService {
    pool: SqlitePool,
    client: ImageClient,
    cache: ImageCache,
}

impl ImageService {
    pub fn new(pool: SqlitePool, cache_dir: impl Into<std::path::PathBuf>) -> Self {
        Self {
            pool,
            client: ImageClient::new(),
            cache: ImageCache::new(cache_dir),
        }
    }

    /// Resolve one asset to a view, applying the cache policy (downloads when
    /// needed). Missing rows are an error — callers only resolve known ids.
    pub async fn resolve(&self, asset_id: &str) -> Result<AssetView, AppError> {
        let Some(asset) = asset_repo::get(&self.pool, asset_id).await? else {
            return Err(AppError::validation(format!("asset {asset_id} not found")));
        };
        let view = self.ensure_local(&asset).await?;
        info!(asset_id, status = %view.status, "asset resolved");
        Ok(view)
    }

    /// Resolve many assets (deduped, downloads bounded-concurrent and kept in
    /// input order). Unlike `resolve`, unknown ids are skipped so the batch
    /// never fails on a stale media reference.
    pub async fn resolve_many(&self, ids: &[String]) -> Result<Vec<AssetView>, AppError> {
        let mut seen = std::collections::HashSet::new();
        let unique: Vec<String> = ids
            .iter()
            .filter(|id| seen.insert(id.to_string()))
            .cloned()
            .collect();
        let mut views = Vec::with_capacity(unique.len());
        for chunk in unique.chunks(RESOLVE_CONCURRENCY) {
            let mut set = tokio::task::JoinSet::new();
            for (index, id) in chunk.iter().enumerate() {
                let service = self.clone();
                let id = id.clone();
                set.spawn(async move { (index, service.resolve(&id).await) });
            }
            let mut ordered: Vec<Option<AssetView>> = vec![None; chunk.len()];
            while let Some(joined) = set.join_next().await {
                if let Ok((index, Ok(view))) = joined {
                    ordered[index] = Some(view);
                }
            }
            views.extend(ordered.into_iter().flatten());
        }
        Ok(views)
    }

    /// Apply the cache policy; returns a view describing what the UI can use.
    async fn ensure_local(&self, asset: &AssetRecord) -> Result<AssetView, AppError> {
        match asset.status.as_str() {
            "cached" => {
                if let Some(path) = &asset.local_path {
                    if std::path::Path::new(path).exists() {
                        return Ok(asset.clone().into());
                    }
                }
                // File vanished → re-download.
                self.download(asset).await
            }
            "missing" => Ok(asset.clone().into()),
            "failed" => {
                let cooled_off = asset
                    .last_fetched_at
                    .as_deref()
                    .and_then(parse_timestamp)
                    .map(|last| {
                        last + chrono::Duration::from_std(FAILED_RETRY_COOLDOWN).expect("cooldown")
                            < Utc::now()
                    })
                    .unwrap_or(true);
                if cooled_off {
                    self.download(asset).await
                } else {
                    Ok(asset.clone().into())
                }
            }
            // "remote" (or any unknown state) → download now.
            _ => self.download(asset).await,
        }
    }

    /// Attempt a download and record the outcome on the asset row.
    async fn download(&self, asset: &AssetRecord) -> Result<AssetView, AppError> {
        let Some(url) = asset.remote_url.as_deref() else {
            // No remote URL → permanently broken; nothing to retry.
            self.mark(&asset.id, "missing", None, None, None).await?;
            return self.reload(&asset.id).await;
        };

        match self.client.fetch(url).await {
            Ok(image) => {
                let path = self.cache.save(&asset.id, &image.mime_type, &image.bytes);
                match path {
                    Ok(path) => {
                        let path_str = path.to_string_lossy().into_owned();
                        self.mark(
                            &asset.id,
                            "cached",
                            Some(&path_str),
                            Some(&image.mime_type),
                            image.etag.as_deref(),
                        )
                        .await?;
                    }
                    Err(error) => {
                        warn!(asset_id = %asset.id, %error, "image cache write failed");
                        self.mark(&asset.id, "failed", None, None, None).await?;
                    }
                }
            }
            Err(ImageError::NotFound) => {
                info!(asset_id = %asset.id, "cover URL is broken; marked missing");
                self.mark(&asset.id, "missing", None, None, None).await?;
            }
            Err(ImageError::Transient(error)) => {
                warn!(asset_id = %asset.id, %error, "cover download failed; will retry after cooldown");
                self.mark(&asset.id, "failed", None, None, None).await?;
            }
        }

        self.reload(&asset.id).await
    }

    /// Persist a fetch outcome (status + optional cached metadata).
    async fn mark(
        &self,
        id: &str,
        status: &str,
        local_path: Option<&str>,
        mime_type: Option<&str>,
        etag: Option<&str>,
    ) -> Result<(), AppError> {
        asset_repo::update_fetch(
            &self.pool,
            id,
            status,
            local_path,
            mime_type,
            etag,
            Some(&now_rfc3339()),
        )
        .await
    }

    /// Re-read an asset after a state change.
    async fn reload(&self, id: &str) -> Result<AssetView, AppError> {
        let asset = asset_repo::get(&self.pool, id)
            .await?
            .ok_or_else(|| AppError::validation(format!("asset {id} not found")))?;
        Ok(asset.into())
    }

    /// Replace, or clear, a media's cover (MISSION-167) or its background.
    ///
    /// The new picture enters as an asset in the `remote` state, so the existing
    /// cache policy downloads it once and serves it from disk afterwards — that
    /// is what keeps a cover working offline, and why this goes through the
    /// image pipeline instead of writing a URL onto the row. The previous asset
    /// is disposed of (row and cached file) unless something still references
    /// it. Clearing detaches the picture and touches nothing else.
    pub async fn set_art(
        &self,
        media_id: &str,
        slot: ArtSlot,
        url: Option<&str>,
    ) -> Result<Option<AssetView>, AppError> {
        let media = media_repo::get(&self.pool, media_id)
            .await?
            .ok_or_else(|| AppError::validation("media not found"))?;
        let (kind, previous) = match slot {
            ArtSlot::Cover => ("cover", media.cover_asset_id.clone()),
            ArtSlot::Banner => ("banner", media.banner_asset_id.clone()),
        };

        let next = match url.map(str::trim).filter(|url| !url.is_empty()) {
            Some(url) => {
                let asset = AssetRecord {
                    id: format!("a-{}", uuid::Uuid::new_v4()),
                    kind: kind.to_string(),
                    remote_url: Some(url.to_string()),
                    local_path: None,
                    status: "remote".to_string(),
                    mime_type: None,
                    width: None,
                    height: None,
                    etag: None,
                    last_fetched_at: None,
                    created_at: now_rfc3339(),
                };
                asset_repo::insert(&self.pool, &asset).await?;
                self.point_art_at(&media, slot, Some(&asset.id)).await?;
                Some(asset.id)
            }
            None => {
                self.point_art_at(&media, slot, None).await?;
                None
            }
        };

        if let Some(previous) = previous {
            if next.as_deref() != Some(previous.as_str()) {
                self.dispose_asset(&previous).await?;
            }
        }

        match next {
            Some(id) => self.resolve(&id).await.map(Some),
            None => Ok(None),
        }
    }

    /// Give a media without a cover one from raw image bytes (an e-reader's
    /// own copy; there is no URL to download it from again).
    pub async fn set_cover_bytes(&self, media_id: &str, bytes: &[u8]) -> Result<(), AppError> {
        let mime = match bytes {
            [0xFF, 0xD8, 0xFF, ..] => "image/jpeg",
            [0x89, b'P', b'N', b'G', ..] => "image/png",
            [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => "image/webp",
            _ => return Ok(()), // unknown data: a title without a cover is fine
        };
        let media = media_repo::get(&self.pool, media_id)
            .await?
            .ok_or_else(|| AppError::validation("media not found"))?;
        let id = format!("a-{}", uuid::Uuid::new_v4());
        let path = self.cache.save(&id, mime, bytes)?;
        let asset = AssetRecord {
            id: id.clone(),
            kind: "cover".to_string(),
            remote_url: None,
            local_path: Some(path.to_string_lossy().into_owned()),
            status: "cached".to_string(),
            mime_type: Some(mime.to_string()),
            width: None,
            height: None,
            etag: None,
            last_fetched_at: Some(now_rfc3339()),
            created_at: now_rfc3339(),
        };
        asset_repo::insert(&self.pool, &asset).await?;
        self.point_art_at(&media, ArtSlot::Cover, Some(&id)).await
    }

    /// Point (or un-point) one of the media's pictures, leaving every other
    /// column — `metadata_refreshed_at` included — exactly as it was.
    async fn point_art_at(
        &self,
        media: &MediaRecord,
        slot: ArtSlot,
        asset_id: Option<&str>,
    ) -> Result<(), AppError> {
        let mut next = MediaRecord {
            updated_at: now_rfc3339(),
            ..media.clone()
        };
        let column = match slot {
            ArtSlot::Cover => &mut next.cover_asset_id,
            ArtSlot::Banner => &mut next.banner_asset_id,
        };
        *column = asset_id.map(str::to_string);
        media_repo::update(&self.pool, &next).await
    }

    /// Forget an asset nothing references any more: its row first, then the
    /// file the cache wrote for it. An asset that is still a banner is left
    /// alone, and a file that is already gone is not an error.
    async fn dispose_asset(&self, asset_id: &str) -> Result<(), AppError> {
        let (referenced,): (i64,) = sqlx::query_as(
            "SELECT COUNT(*) FROM media WHERE cover_asset_id = ? OR banner_asset_id = ?",
        )
        .bind(asset_id)
        .bind(asset_id)
        .fetch_one(&self.pool)
        .await?;
        if referenced > 0 {
            return Ok(());
        }

        let cached = asset_repo::get(&self.pool, asset_id)
            .await?
            .and_then(|asset| asset.local_path);
        asset_repo::delete(&self.pool, asset_id).await?;
        if let Some(path) = cached {
            match std::fs::remove_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => warn!(%error, path, "could not remove a replaced cover file"),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::infrastructure::repositories::asset as asset_repo;
    use crate::infrastructure::test_support::{cleanup_files, migrated_pool};

    const CACHE_SUBDIR: &str = "mylore-img-service";

    struct Harness {
        pool: sqlx::SqlitePool,
        db_path: std::path::PathBuf,
        cache_dir: std::path::PathBuf,
        service: ImageService,
    }

    impl Harness {
        async fn new(name: &str) -> Self {
            let (pool, db_path) = migrated_pool(name).await;
            let cache_dir = std::env::temp_dir().join(CACHE_SUBDIR).join(name);
            let _ = std::fs::remove_dir_all(&cache_dir);
            let service = ImageService::new(pool.clone(), &cache_dir);
            Harness {
                pool,
                db_path,
                cache_dir,
                service,
            }
        }

        async fn insert(&self, id: &str, status: &str, remote_url: Option<&str>) {
            asset_repo::insert(
                &self.pool,
                &AssetRecord {
                    id: id.to_string(),
                    kind: "cover".to_string(),
                    remote_url: remote_url.map(str::to_string),
                    local_path: None,
                    status: status.to_string(),
                    mime_type: None,
                    width: None,
                    height: None,
                    etag: None,
                    last_fetched_at: None,
                    created_at: "2026-01-01".to_string(),
                },
            )
            .await
            .expect("insert asset");
        }

        async fn resolve_ok(&self, id: &str) -> AssetView {
            self.service.resolve(id).await.expect("resolve")
        }
    }

    impl Drop for Harness {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.cache_dir);
        }
    }

    #[tokio::test]
    async fn remote_asset_downloads_and_caches() {
        let h = Harness::new("download.db").await;
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/cover.jpg"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "image/jpeg")
                    .insert_header("etag", "\"etag-1\"")
                    .set_body_bytes(
                        b"fake-jpeg-image-body-0000000000000000000000000000000000000000000000",
                    ),
            )
            .mount(&server)
            .await;
        h.insert(
            "a-1",
            "remote",
            Some(&format!("{}/cover.jpg", server.uri())),
        )
        .await;

        let view = h.resolve_ok("a-1").await;
        assert_eq!(view.status, "cached");
        assert_eq!(view.mime_type.as_deref(), Some("image/jpeg"));
        assert!(
            view.local_path
                .as_deref()
                .is_some_and(|p| std::path::Path::new(p).exists()),
            "cached file must exist on disk"
        );

        let stored = asset_repo::get(&h.pool, "a-1").await.expect("get").unwrap();
        assert_eq!(stored.status, "cached");
        assert_eq!(stored.etag.as_deref(), Some("\"etag-1\""));
        assert!(stored.last_fetched_at.is_some());
        h.pool.close().await;
        cleanup_files(&h.db_path);
    }

    #[tokio::test]
    async fn cached_asset_serves_without_network() {
        let h = Harness::new("served.db").await;
        let server = MockServer::start().await;
        let mount = Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(500))
            .expect(0) // must never hit the wire again
            .mount_as_scoped(&server)
            .await;

        // Seed a cached asset whose file already exists.
        let cache_path = h
            .service
            .cache
            .save(
                "a-1",
                "image/jpeg",
                b"fake-jpeg-image-body-0000000000000000000000000000000000000000000000",
            )
            .expect("seed cache file");
        asset_repo::insert(
            &h.pool,
            &AssetRecord {
                id: "a-1".to_string(),
                kind: "cover".to_string(),
                remote_url: Some(format!("{}/gone", server.uri())),
                local_path: Some(cache_path.to_string_lossy().into_owned()),
                status: "cached".to_string(),
                mime_type: Some("image/jpeg".into()),
                width: None,
                height: None,
                etag: Some("\"etag-1\"".into()),
                last_fetched_at: Some("2026-01-01".into()),
                created_at: "2026-01-01".to_string(),
            },
        )
        .await
        .expect("seed asset");

        let view = h.resolve_ok("a-1").await;
        assert_eq!(view.status, "cached");
        assert!(view.local_path.is_some());
        drop(mount); // verifies `.expect(0)`
        h.pool.close().await;
        cleanup_files(&h.db_path);
    }

    #[tokio::test]
    async fn missing_file_on_cached_asset_re_downloads() {
        let h = Harness::new("re-download.db").await;
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "image/png")
                    .set_body_bytes(
                        b"fake-png-image-body-00000000000000000000000000000000000000000000",
                    ),
            )
            .mount(&server)
            .await;
        asset_repo::insert(
            &h.pool,
            &AssetRecord {
                id: "a-1".to_string(),
                kind: "cover".to_string(),
                remote_url: Some(format!("{}/cover.png", server.uri())),
                local_path: Some("C:/definitely/missing/file.jpg".to_string()),
                status: "cached".to_string(),
                mime_type: Some("image/jpeg".into()),
                width: None,
                height: None,
                etag: None,
                last_fetched_at: None,
                created_at: "2026-01-01".to_string(),
            },
        )
        .await
        .expect("seed asset");

        let view = h.resolve_ok("a-1").await;
        assert_eq!(view.status, "cached");
        assert_eq!(view.mime_type.as_deref(), Some("image/png"), "re-fetched");
        h.pool.close().await;
        cleanup_files(&h.db_path);
    }

    #[tokio::test]
    async fn broken_url_marks_missing_and_is_not_retried() {
        let h = Harness::new("broken.db").await;
        let server = MockServer::start().await;
        let mount = Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount_as_scoped(&server)
            .await;
        h.insert("a-1", "remote", Some(&format!("{}/gone", server.uri())))
            .await;

        let first = h.resolve_ok("a-1").await;
        assert_eq!(first.status, "missing");

        // A second resolve must not hit the wire: missing is permanent.
        let second = h.resolve_ok("a-1").await;
        assert_eq!(second.status, "missing");
        drop(mount); // verifies `.expect(1)`
        h.pool.close().await;
        cleanup_files(&h.db_path);
    }

    #[tokio::test]
    async fn transient_failure_is_retried_after_cooldown() {
        let h = Harness::new("cooldown.db").await;
        let server = MockServer::start().await;
        let mount = Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(503))
            .expect(1)
            .mount_as_scoped(&server)
            .await;
        h.insert("a-1", "remote", Some(&format!("{}/down", server.uri())))
            .await;

        let first = h.resolve_ok("a-1").await;
        assert_eq!(first.status, "failed");

        // Within the cooldown, resolves serve the failure without another fetch.
        let within = h.resolve_ok("a-1").await;
        assert_eq!(within.status, "failed");
        drop(mount); // verifies `.expect(1)`: cooldown held back the second fetch

        // Once the cooldown passes, a resolve retries.
        let old = (Utc::now()
            - chrono::Duration::from_std(FAILED_RETRY_COOLDOWN).unwrap()
            - chrono::Duration::hours(1))
        .to_rfc3339();
        asset_repo::update_fetch(&h.pool, "a-1", "failed", None, None, None, Some(&old))
            .await
            .expect("age the failure");
        let mount2 = Mock::given(method("GET"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "image/webp")
                    .set_body_bytes(
                        b"fake-webp-image-body-000000000000000000000000000000000000000000000",
                    ),
            )
            .expect(1)
            .mount_as_scoped(&server)
            .await;
        let retried = h.resolve_ok("a-1").await;
        assert_eq!(retried.status, "cached");
        assert_eq!(retried.mime_type.as_deref(), Some("image/webp"));
        drop(mount2); // verifies `.expect(1)`
        h.pool.close().await;
        cleanup_files(&h.db_path);
    }

    #[tokio::test]
    async fn asset_without_remote_url_is_missing() {
        let h = Harness::new("no-url.db").await;
        h.insert("a-1", "remote", None).await;
        let view = h.resolve_ok("a-1").await;
        assert_eq!(view.status, "missing");
        h.pool.close().await;
        cleanup_files(&h.db_path);
    }

    #[tokio::test]
    async fn resolve_many_skips_unknown_and_dedupes() {
        let h = Harness::new("batch.db").await;
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/cover.jpg"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "image/jpeg")
                    .set_body_bytes(
                        b"fake-jpeg-image-body-0000000000000000000000000000000000000000000000",
                    ),
            )
            .mount(&server)
            .await;
        h.insert(
            "a-1",
            "remote",
            Some(&format!("{}/cover.jpg", server.uri())),
        )
        .await;

        let views = h
            .service
            .resolve_many(&["a-1".into(), "missing-id".into(), "a-1".into()])
            .await
            .expect("batch");
        assert_eq!(views.len(), 1, "deduped and skipped unknown");
        assert_eq!(views[0].status, "cached");
        h.pool.close().await;
        cleanup_files(&h.db_path);
    }

    /// code-review: a batch downloads assets concurrently (bounded) instead of
    /// one full round-trip after another, while keeping input order.
    #[tokio::test]
    async fn resolve_many_downloads_concurrently_and_keeps_order() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let h = Harness::new("concurrent.db").await;
        // Answers nobody until both have asked: one after another never ends.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let mut waiting = Vec::new();
            for _ in 0..2 {
                let (mut socket, _) = listener.accept().await.unwrap();
                let _ = socket.read(&mut [0; 4096]).await.unwrap();
                waiting.push(socket);
            }
            let body = "fake-jpeg-image-body-".repeat(4);
            let answer = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: image/jpeg\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            for mut socket in waiting {
                socket.write_all(answer.as_bytes()).await.unwrap();
            }
        });
        for id in ["a-1", "a-2"] {
            h.insert(id, "remote", Some(&format!("http://{address}/{id}.jpg")))
                .await;
        }

        let ids = ["a-2".to_string(), "a-1".to_string()];
        let views = tokio::time::timeout(
            std::time::Duration::from_secs(20),
            h.service.resolve_many(&ids),
        )
        .await
        .expect("both downloads must be under way at once")
        .expect("batch");
        assert!(views.iter().all(|view| view.status == "cached"));
        assert_eq!(views.len(), 2);
        assert_eq!(views[0].id, "a-2", "input order kept");
        assert_eq!(views[1].id, "a-1", "input order kept");
        h.pool.close().await;
        cleanup_files(&h.db_path);
    }

    #[tokio::test]
    async fn resolve_unknown_asset_is_an_error() {
        let h = Harness::new("unknown.db").await;
        let result = h.service.resolve("nope").await;
        assert!(result.is_err());
        h.pool.close().await;
        cleanup_files(&h.db_path);
    }

    // ------------------------------------------------- MISSION-167: covers

    /// A media row with a cover asset, without building the whole aggregate.
    async fn seed_media_with_cover(pool: &sqlx::SqlitePool, media_id: &str, cover_id: &str) {
        sqlx::query(
            "INSERT INTO media (id, content_type, title_main, pub_status, created_at, updated_at)
             VALUES (?, 'novel', 'Sword', 'unknown', '2026-01-01', '2026-01-01')",
        )
        .bind(media_id)
        .execute(pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO asset (id, kind, status, created_at)
             VALUES (?, 'cover', 'remote', '2026-01-01')",
        )
        .bind(cover_id)
        .execute(pool)
        .await
        .unwrap();
        sqlx::query("UPDATE media SET cover_asset_id = ? WHERE id = ?")
            .bind(cover_id)
            .bind(media_id)
            .execute(pool)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn setting_a_cover_replaces_the_asset_and_disposes_the_previous_one() {
        let h = Harness::new("cover_swap.db").await;
        seed_media_with_cover(&h.pool, "m-1", "a-old").await;

        // A refused connection is enough: the asset is created and attached
        // before the fetch is attempted, which is what this test is about.
        let view = h
            .service
            .set_art("m-1", ArtSlot::Cover, Some("http://127.0.0.1:1/cover.jpg"))
            .await
            .expect("set cover")
            .expect("a cover to show");

        let stored = media_repo::get(&h.pool, "m-1").await.unwrap().unwrap();
        assert_eq!(stored.cover_asset_id.as_deref(), Some(view.id.as_str()));
        assert!(
            asset_repo::get(&h.pool, "a-old").await.unwrap().is_none(),
            "the replaced cover's row is gone"
        );
        h.pool.close().await;
        cleanup_files(&h.db_path);
    }

    #[tokio::test]
    async fn clearing_a_cover_detaches_it_and_disposes_the_asset() {
        let h = Harness::new("cover_clear.db").await;
        seed_media_with_cover(&h.pool, "m-1", "a-old").await;

        let cleared = h
            .service
            .set_art("m-1", ArtSlot::Cover, None)
            .await
            .expect("clear");
        assert!(cleared.is_none(), "nothing to show");
        assert!(h
            .service
            .set_art("m-1", ArtSlot::Cover, Some("   "))
            .await
            .is_ok());

        let stored = media_repo::get(&h.pool, "m-1").await.unwrap().unwrap();
        assert!(stored.cover_asset_id.is_none(), "detached");
        assert!(asset_repo::get(&h.pool, "a-old").await.unwrap().is_none());
        h.pool.close().await;
        cleanup_files(&h.db_path);
    }

    #[tokio::test]
    async fn setting_a_background_leaves_the_cover_alone() {
        let h = Harness::new("banner_set.db").await;
        seed_media_with_cover(&h.pool, "m-1", "a-cover").await;

        let view = h
            .service
            .set_art("m-1", ArtSlot::Banner, Some("http://127.0.0.1:1/wide.jpg"))
            .await
            .expect("set background")
            .expect("a background to show");

        let stored = media_repo::get(&h.pool, "m-1").await.unwrap().unwrap();
        assert_eq!(stored.banner_asset_id.as_deref(), Some(view.id.as_str()));
        assert_eq!(stored.cover_asset_id.as_deref(), Some("a-cover"));
        h.pool.close().await;
        cleanup_files(&h.db_path);
    }

    #[tokio::test]
    async fn an_asset_still_used_as_a_banner_is_not_disposed() {
        let h = Harness::new("cover_banner.db").await;
        seed_media_with_cover(&h.pool, "m-1", "a-old").await;
        sqlx::query("UPDATE media SET banner_asset_id = 'a-old' WHERE id = 'm-1'")
            .execute(&h.pool)
            .await
            .unwrap();

        h.service
            .set_art("m-1", ArtSlot::Cover, Some("http://127.0.0.1:1/cover.jpg"))
            .await
            .expect("set cover");

        assert!(
            asset_repo::get(&h.pool, "a-old").await.unwrap().is_some(),
            "still referenced as the banner"
        );
        h.pool.close().await;
        cleanup_files(&h.db_path);
    }
}
