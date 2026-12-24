//! Image download + disk cache infrastructure (MISSION-062).
//!
//! `ImageClient` is a thin reqwest GET that classifies the outcome so the
//! application service can apply its cache policy: a body with its mime type
//! and etag (`FetchedImage`), a broken URL (`NotFound` — 404/410, permanent),
//! or a transient failure (`Transient` — other HTTP statuses and transport
//! errors, retryable). `ImageCache` maps an asset id to a local file under the
//! app data dir (`images/`) and saves bytes atomically (temp + rename).

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::domain::provider::error::ProviderError;

/// A polite, identifiable User-Agent, consistent with the provider clients.
pub const APP_USER_AGENT: &str = concat!(
    "MyLore/",
    env!("CARGO_PKG_VERSION"),
    " (local-first media tracker)"
);

/// How long a cover/banner download may take before it is abandoned
/// (code-review: image fetch had no timeout).
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
/// Cap on an image body; real cover art is far below this, and an endless or
/// hostile response must never balloon the cache (code-review).
pub const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;

/// A successfully downloaded image body.
#[derive(Debug, Clone)]
pub struct FetchedImage {
    pub bytes: Vec<u8>,
    pub mime_type: String,
    pub etag: Option<String>,
}

/// Why a download did not produce an image. `NotFound` marks a permanently
/// broken URL; `Transient` maps to a retryable failure.
#[derive(Debug, Clone, thiserror::Error)]
pub enum ImageError {
    #[error("remote image not found (broken URL)")]
    NotFound,
    #[error("image download failed: {0}")]
    Transient(String),
}

/// A reqwest-backed image downloader. `Clone` is cheap (one connection pool).
#[derive(Clone)]
pub struct ImageClient {
    http: reqwest::Client,
    max_bytes: usize,
}

impl Default for ImageClient {
    fn default() -> Self {
        Self::new()
    }
}

impl ImageClient {
    pub fn new() -> Self {
        let http = reqwest::Client::builder()
            .user_agent(APP_USER_AGENT)
            .timeout(REQUEST_TIMEOUT)
            .build()
            .expect("reqwest client builds");
        Self {
            http,
            max_bytes: MAX_IMAGE_BYTES,
        }
    }

    /// Test hook: build from an injected client.
    pub fn with_client(http: reqwest::Client) -> Self {
        Self {
            http,
            max_bytes: MAX_IMAGE_BYTES,
        }
    }

    /// Test hook: same as [`with_client`](Self::with_client) with a byte cap.
    pub fn with_max_bytes(http: reqwest::Client, max_bytes: usize) -> Self {
        Self { http, max_bytes }
    }

    /// GET `url`. 200 → the body + content type + etag; 404/410 → `NotFound`
    /// (broken URL, permanent); other HTTP statuses and transport failures →
    /// `Transient` (retryable).
    pub async fn fetch(&self, url: &str) -> Result<FetchedImage, ImageError> {
        let response = self
            .http
            .get(url)
            .send()
            .await
            .map_err(|e| ImageError::Transient(format!("request failed: {e}")))?;

        let status = response.status();
        if status == reqwest::StatusCode::NOT_FOUND || status == reqwest::StatusCode::GONE {
            return Err(ImageError::NotFound);
        }
        if !status.is_success() {
            return Err(ImageError::Transient(format!(
                "server returned HTTP {status}"
            )));
        }

        let etag = response
            .headers()
            .get(reqwest::header::ETAG)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        let mime_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(|value| value.split(';').next().unwrap_or(value).trim().to_string())
            .unwrap_or_else(|| "application/octet-stream".to_string());
        // A login or challenge page served with HTTP 200 must not be cached as
        // the cover for good.
        let kind = mime_type.to_ascii_lowercase();
        if !kind.starts_with("image/") && !kind.ends_with("/octet-stream") {
            return Err(ImageError::Transient(format!("not an image: {mime_type}")));
        }

        if let Some(length) = response.content_length() {
            if length > self.max_bytes as u64 {
                return Err(ImageError::Transient(format!(
                    "image body too large ({length} bytes)"
                )));
            }
        }
        let mut response = response;
        let mut bytes = Vec::new();
        loop {
            let chunk = response
                .chunk()
                .await
                .map_err(|e| ImageError::Transient(format!("body read failed: {e}")))?;
            let Some(chunk) = chunk else { break };
            if bytes.len() + chunk.len() > self.max_bytes {
                return Err(ImageError::Transient(format!(
                    "image body exceeds the {} byte limit",
                    self.max_bytes
                )));
            }
            bytes.extend_from_slice(&chunk);
        }

        if bytes.is_empty() {
            return Err(ImageError::Transient("empty image body".to_string()));
        }

        // Some CDNs answer a missing image with HTTP 200 + a tiny placeholder
        // (OpenLibrary's default blank 1×1 GIF is 43 bytes). Real cover art is
        // never this small, so classify it as a permanent miss rather than
        // caching an invisible "cover".
        if bytes.len() < 64 {
            return Err(ImageError::NotFound);
        }

        Ok(FetchedImage {
            bytes,
            mime_type,
            etag,
        })
    }
}

/// On-disk cache of downloaded assets under `{data_dir}/images`.
#[derive(Debug, Clone)]
pub struct ImageCache {
    dir: PathBuf,
}

impl ImageCache {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The local file for an asset id with the given mime type.
    pub fn path_for(&self, asset_id: &str, mime_type: &str) -> PathBuf {
        self.dir
            .join(format!("{asset_id}.{}", ext_for_mime(mime_type)))
    }

    /// Save bytes to the cache atomically (temp file + rename), resolving with
    /// the final path. Creates the cache dir when missing.
    pub fn save(&self, asset_id: &str, mime_type: &str, bytes: &[u8]) -> std::io::Result<PathBuf> {
        std::fs::create_dir_all(&self.dir)?;
        let target = self.path_for(asset_id, mime_type);
        let temp = self.dir.join(format!("{asset_id}.tmp"));
        std::fs::write(&temp, bytes)?;
        let _ = std::fs::remove_file(&target);
        std::fs::rename(&temp, &target)?;
        Ok(target)
    }
}

/// File extension for an image mime type (best-effort; non-image mimes fall
/// back to `img` so the asset protocol can still serve them).
pub fn ext_for_mime(mime_type: &str) -> &'static str {
    match mime_type.to_ascii_lowercase().as_str() {
        "image/jpeg" => "jpg",
        "image/png" => "png",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "image/svg+xml" => "svg",
        "image/avif" => "avif",
        "image/bmp" => "bmp",
        _ => "img",
    }
}

impl From<ImageError> for ProviderError {
    fn from(error: ImageError) -> Self {
        match error {
            ImageError::NotFound => ProviderError::NotFound {
                provider: "images".to_string(),
            },
            ImageError::Transient(message) => ProviderError::Transport {
                provider: "images".to_string(),
                message,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    fn client_with(_server: &MockServer) -> ImageClient {
        ImageClient::with_client(
            reqwest::Client::builder()
                .user_agent(APP_USER_AGENT)
                .build()
                .expect("client builds"),
        )
    }

    #[tokio::test]
    async fn fetch_returns_body_content_type_and_etag() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/cover.jpg"))
            .and(header("user-agent", APP_USER_AGENT))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "image/jpeg; charset=utf-8")
                    .insert_header("etag", "\"abc123\"")
                    .set_body_bytes(
                        b"fake-jpeg-bytes-padded-far-beyond-the-tiny-placeholder-body-size-guard",
                    ),
            )
            .mount(&server)
            .await;

        let image = client_with(&server)
            .fetch(&format!("{}/cover.jpg", server.uri()))
            .await
            .expect("fetch");
        assert_eq!(
            image.bytes,
            b"fake-jpeg-bytes-padded-far-beyond-the-tiny-placeholder-body-size-guard"
        );
        assert_eq!(image.mime_type, "image/jpeg", "params after ; are stripped");
        assert_eq!(image.etag.as_deref(), Some("\"abc123\""));
    }

    #[tokio::test]
    async fn fetch_maps_404_and_410_to_not_found() {
        for status in [404u16, 410] {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .respond_with(ResponseTemplate::new(status))
                .mount(&server)
                .await;
            let result = client_with(&server)
                .fetch(&format!("{}/gone", server.uri()))
                .await;
            assert!(
                matches!(result, Err(ImageError::NotFound)),
                "HTTP {status} must be a broken URL"
            );
        }
    }

    #[tokio::test]
    async fn fetch_maps_5xx_and_empty_body_to_transient() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&server)
            .await;
        let result = client_with(&server)
            .fetch(&format!("{}/down", server.uri()))
            .await;
        assert!(
            matches!(result, Err(ImageError::Transient(_))),
            "5xx must be transient"
        );

        let empty = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b""))
            .mount(&empty)
            .await;
        let result = client_with(&empty)
            .fetch(&format!("{}/empty", empty.uri()))
            .await;
        assert!(
            matches!(result, Err(ImageError::Transient(_))),
            "empty body must be transient"
        );
    }

    #[tokio::test]
    async fn fetch_maps_tiny_placeholder_bodies_to_not_found() {
        let server = MockServer::start().await;
        Mock::given(method("GET")).respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "image/gif")
                .set_body_bytes(
                    b"GIF89a\x01\x00\x01\x00\x80\x00\x00\x00\x00\x00\xff\xff\xff!\xf9\x04\x01\x00\x00\x00\x00,\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02D\x01\x00;",
                ),
        ).mount(&server).await;
        let result = client_with(&server)
            .fetch(&format!("{}/blank.gif", server.uri()))
            .await;
        assert!(
            matches!(result, Err(ImageError::NotFound)),
            "a 1×1 GIF placeholder must be a permanent miss"
        );
    }

    #[tokio::test]
    async fn an_html_page_is_never_taken_for_a_cover() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_raw("x".repeat(500), "text/html"))
            .mount(&server)
            .await;
        let result = client_with(&server).fetch(&server.uri()).await;
        assert!(matches!(result, Err(ImageError::Transient(_))));
    }

    #[tokio::test]
    async fn fetch_maps_transport_failure_to_transient() {
        let client = ImageClient::new();
        let result = client.fetch("http://127.0.0.1:1/never-reachable").await;
        assert!(
            matches!(result, Err(ImageError::Transient(_))),
            "connection failure must be transient"
        );
    }

    /// code-review: an image request must not hang forever.
    #[tokio::test]
    async fn fetch_times_out_a_stalled_response() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_delay(Duration::from_millis(400))
                    .set_body_bytes(
                        b"slow-image-body-000000000000000000000000000000000000000000000000000",
                    ),
            )
            .mount(&server)
            .await;
        let http = reqwest::Client::builder()
            .user_agent(APP_USER_AGENT)
            .timeout(Duration::from_millis(60))
            .build()
            .expect("client builds");
        let result = ImageClient::with_client(http)
            .fetch(&format!("{}/slow.jpg", server.uri()))
            .await;
        assert!(
            matches!(result, Err(ImageError::Transient(_))),
            "a stalled response must fail as transient instead of hanging"
        );
    }

    /// code-review: a body beyond the cap must be refused, not buffered.
    #[tokio::test]
    async fn fetch_refuses_a_body_over_the_size_cap() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "image/png")
                    .set_body_bytes(vec![7u8; 512]),
            )
            .mount(&server)
            .await;
        let client = ImageClient::with_max_bytes(
            reqwest::Client::builder()
                .user_agent(APP_USER_AGENT)
                .build()
                .expect("client builds"),
            128,
        );
        let result = client.fetch(&format!("{}/big.png", server.uri())).await;
        assert!(
            matches!(result, Err(ImageError::Transient(_))),
            "a too-large body must be refused"
        );
    }

    #[tokio::test]
    async fn fetch_accepts_a_body_under_the_size_cap() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(
                b"small-image-body-0000000000000000000000000000000000000000000000000000000000",
            ))
            .mount(&server)
            .await;
        let client = ImageClient::with_max_bytes(
            reqwest::Client::builder()
                .user_agent(APP_USER_AGENT)
                .build()
                .expect("client builds"),
            128,
        );
        let image = client
            .fetch(&format!("{}/small.png", server.uri()))
            .await
            .expect("under the cap");
        assert!(!image.bytes.is_empty());
    }

    #[test]
    fn ext_for_mime_maps_known_types() {
        assert_eq!(ext_for_mime("image/jpeg"), "jpg");
        assert_eq!(ext_for_mime("image/JPEG"), "jpg", "case-insensitive");
        assert_eq!(ext_for_mime("image/png"), "png");
        assert_eq!(ext_for_mime("image/webp"), "webp");
        assert_eq!(ext_for_mime("image/gif"), "gif");
        assert_eq!(ext_for_mime("image/svg+xml"), "svg");
        assert_eq!(ext_for_mime("image/avif"), "avif");
        assert_eq!(ext_for_mime("image/bmp"), "bmp");
        assert_eq!(ext_for_mime("application/octet-stream"), "img");
    }

    #[test]
    fn cache_saves_and_paths_files() {
        let dir = std::env::temp_dir().join(format!("mylore-img-test-{}", std::process::id()));
        let cache = ImageCache::new(&dir);
        let _ = std::fs::remove_dir_all(&dir);

        let path = cache.save("a-1", "image/jpeg", b"jpeg").expect("save");
        assert_eq!(path.file_name().unwrap(), "a-1.jpg");
        assert_eq!(std::fs::read(&path).unwrap(), b"jpeg");

        assert_eq!(
            cache.path_for("a-2", "image/png").file_name().unwrap(),
            "a-2.png"
        );
        assert!(
            cache.path_for("a-1", "image/jpeg").exists(),
            "saved file is on disk"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
