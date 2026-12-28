//! AniList OAuth (MISSION-130).
//!
//! Desktop authorization-code flow over a loopback redirect (RFC 8252 §7):
//! MyLore binds `127.0.0.1:24110`, sends the user's browser to AniList's
//! authorize page, captures `?code=` on the way back, exchanges it (with the
//! registered client secret) for a personal access token, and stores it
//! through the existing provider-key pipeline (secret store + coordinator
//! rebuild). The token never touches the frontend or logs.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;
use tauri::{AppHandle, Emitter};
use tauri_plugin_opener::OpenerExt;

use crate::application::providers::settings::ProviderSettingsService;
use crate::error::AppError;

/// The registered AniList API v2 client ("MyLore").
pub const CLIENT_ID: &str = "48606";
/// Registered per AniList's requirement that code-exchange clients carry it;
/// embedded desktop apps treat this as public knowledge (RFC 8252 §8.4 note).
///
/// **The secret itself is NOT stored in source or git.** It is read at
/// startup (see [`init_secret`]) from either
/// `{data_dir}/anilist.client-secret` (a one-line file in the app-data dir,
/// far outside the repository) or the `ANILIST_CLIENT_SECRET` environment
/// variable. Without it, only the manual token-paste path works.
const CLIENT_SECRET_FILE: &str = "anilist.client-secret";
static CLIENT_SECRET: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();

/// Load the OAuth client secret from the app-data dir, falling back to the
/// environment. Called once during app setup.
pub fn init_secret(data_dir: &std::path::Path) {
    let from_file = std::fs::read_to_string(data_dir.join(CLIENT_SECRET_FILE))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let resolved = from_file.or_else(|| std::env::var("ANILIST_CLIENT_SECRET").ok());
    match &resolved {
        Some(_) => tracing::info!("AniList OAuth client secret loaded"),
        None => tracing::warn!(
            "no AniList client secret found ({file} or ANILIST_CLIENT_SECRET); \
             browser sign-in disabled, manual token paste still works",
            file = CLIENT_SECRET_FILE
        ),
    }
    let _ = CLIENT_SECRET.set(resolved);
}

fn client_secret() -> Result<&'static str, AppError> {
    CLIENT_SECRET
        .get()
        .and_then(|s| s.as_deref())
        .ok_or_else(|| {
            AppError::validation(format!(
                "AniList sign-in needs the client secret in {CLIENT_SECRET_FILE} \
                 inside the app data folder"
            ))
        })
}
/// Must match the redirect URL registered on the AniList developer page.
pub const REDIRECT_URI: &str = "http://127.0.0.1:24110/auth/anilist/callback";
/// Authorize entry point (implicit-free; we exchange a code server-side).
pub const AUTHORIZE_URL: &str = "https://anilist.co/api/v2/oauth/authorize";
/// Token exchange endpoint. AniList's token route lives under v2; the v1 path
/// answers 404 (code-review #6).
pub const TOKEN_URL: &str = "https://anilist.co/api/v2/oauth/token";
/// Event emitted to the frontend when the flow finishes either way.
pub const OAUTH_EVENT: &str = "anilist-oauth";
/// How long the browser sign-in may take before the loopback listener gives up
/// and releases port 24110.
const CALLBACK_TIMEOUT: Duration = Duration::from_secs(180);
/// Cap on the request head read from the browser (a body is never needed).
const MAX_REQUEST_HEAD: usize = 16 * 1024;

/// Accept one browser callback, polling until `timeout`. Returns `Ok(None)` when
/// nobody came back (the user closed the tab) so the listener can be dropped
/// instead of holding port 24110 forever (code-review #6).
fn accept_within(listener: &TcpListener, timeout: Duration) -> std::io::Result<Option<TcpStream>> {
    listener.set_nonblocking(true)?;
    let deadline = Instant::now() + timeout;
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                let _ = stream.set_nonblocking(false);
                return Ok(Some(stream));
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    return Ok(None);
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(error) => return Err(error),
        }
    }
}

/// Serve loopback requests until the real callback arrives. Browsers also ask
/// for a favicon or open an empty connection ahead of time, and any page can
/// call this port: those get a 404 and the wait goes on.
fn wait_for_code(
    listener: &TcpListener,
    expected_state: &str,
    timeout: Duration,
) -> Result<Option<String>, String> {
    let deadline = Instant::now() + timeout;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let Some(mut stream) =
            accept_within(listener, left).map_err(|e| format!("loopback accept failed: {e}"))?
        else {
            return Ok(None);
        };
        let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
        let head = read_request_head(&mut stream, MAX_REQUEST_HEAD).unwrap_or_default();
        let head = String::from_utf8_lossy(&head);
        let line = head.lines().next().unwrap_or_default();
        let refused = line.contains("error=access_denied");
        let code = extract_code_state(line)
            .filter(|(_, state)| state == expected_state)
            .map(|(code, _)| code);
        let (status, text) = match (&code, refused) {
            (Some(_), _) => (
                "200 OK",
                "MyLore connected to AniList. You can close this tab.",
            ),
            (None, true) => ("200 OK", "Sign-in was cancelled. You can close this tab."),
            (None, false) => ("404 Not Found", "Nothing here."),
        };
        let body = format!(
            "<html><body style=\"font-family:sans-serif;padding:2rem\">{text}</body></html>"
        );
        let _ = write!(
            stream,
            "HTTP/1.1 {status}\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len(),
        );
        if refused {
            return Err("sign-in was cancelled in the browser".into());
        }
        if code.is_some() {
            return Ok(code);
        }
    }
}

fn head_complete(buffer: &[u8]) -> bool {
    buffer.windows(4).any(|window| window == b"\r\n\r\n")
}

/// Read a browser request only up to the end of its headers. Browsers keep the
/// connection open, so waiting for EOF (`read_to_string`) stalls until timeout
/// and can throw away the request line — the old fallback cleared its buffer
/// (code-review #6). Whatever arrived before an error is kept.
fn read_request_head<R: Read>(reader: &mut R, max: usize) -> std::io::Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut chunk = [0u8; 1024];
    while out.len() < max && !head_complete(&out) {
        match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => out.extend_from_slice(&chunk[..n]),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break, // a read timeout with a partial head: use what arrived
        }
    }
    match out.windows(4).position(|window| window == b"\r\n\r\n") {
        Some(end) => out.truncate(end + 4),
        None => out.truncate(max),
    }
    Ok(out)
}

/// Extract `code` and `state` from a callback request target (`/path?query`).
/// Accepts a full request line ("GET /path?q HTTP/1.1") too — the HTTP version
/// must not leak into the state and break the state check (code-review #6).
fn extract_code_state(target: &str) -> Option<(String, String)> {
    let target = target
        .split_whitespace()
        .nth(1)
        .filter(|piece| piece.starts_with('/'))
        .unwrap_or(target);
    let query = target.split('?').nth(1)?;
    let mut code = None;
    let mut state = None;
    for pair in query.split('&') {
        let mut kv = pair.splitn(2, '=');
        match (kv.next(), kv.next()) {
            (Some("code"), Some(v)) => code = Some(v.to_string()),
            (Some("state"), Some(v)) => state = Some(v.to_string()),
            _ => {}
        }
    }
    Some((code?, state?))
}

/// Exchange an authorization code for an access token string.
async fn exchange_code(code: &str) -> Result<String, AppError> {
    #[derive(serde::Deserialize)]
    struct TokenResponse {
        access_token: String,
    }
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| AppError::internal(format!("anilist token client failed: {e}")))?;
    let response = http
        .post(TOKEN_URL)
        .json(&json!({
            "grant_type": "authorization_code",
            "client_id": CLIENT_ID,
            "client_secret": client_secret()?,
            "redirect_uri": REDIRECT_URI,
            "code": code,
        }))
        .send()
        .await
        .map_err(|e| AppError::internal(format!("anilist token exchange failed: {e}")))?;
    if !response.status().is_success() {
        return Err(AppError::internal(format!(
            "anilist token exchange returned HTTP {}",
            response.status()
        )));
    }
    let payload: TokenResponse = response
        .json()
        .await
        .map_err(|e| AppError::internal(format!("anilist token envelope unreadable: {e}")))?;
    Ok(payload.access_token)
}

/// Kick off the browser flow. Binds the loopback listener synchronously so a
/// port conflict fails loudly, opens the system browser, then finishes the
/// capture/exchange/store on a background task.
pub fn start(app: AppHandle, settings: Arc<ProviderSettingsService>) -> Result<(), AppError> {
    let expected_state = uuid::Uuid::new_v4().to_string();
    let authorize = format!(
        "{AUTHORIZE_URL}?client_id={CLIENT_ID}&redirect_uri={REDIRECT_URI}&response_type=code&state={expected_state}"
    );

    // Bind before opening the browser: the redirect must have somewhere to go.
    let listener = TcpListener::bind(("127.0.0.1", 24110))
        .map_err(|e| AppError::internal(format!("loopback port 24110 unavailable: {e}")))?;

    app.opener()
        .open_url(authorize, None::<&str>)
        .map_err(|e| AppError::internal(format!("browser launch failed: {e}")))?;

    let app_for_task = app.clone();
    std::thread::spawn(move || {
        let finish = |result: Result<(), String>| {
            let payload = match &result {
                Ok(()) => json!({ "ok": true }),
                Err(message) => json!({ "ok": false, "message": message }),
            };
            let _ = app_for_task.emit(OAUTH_EVENT, payload);
        };

        let code = match wait_for_code(&listener, &expected_state, CALLBACK_TIMEOUT) {
            Ok(Some(code)) => code,
            Ok(None) => return finish(Err("timed out waiting for the browser sign-in".into())),
            Err(e) => return finish(Err(e)),
        };

        let token = match futures_block_on(exchange_code(&code)) {
            Ok(Ok(token)) => token,
            Ok(Err(error)) => return finish(Err(error.to_string())),
            Err(error) => return finish(Err(error)),
        };
        if let Err(error) = settings.set_key("anilist", &token) {
            return finish(Err(error.to_string()));
        }
        tracing::info!(provider = "anilist", "OAuth token stored");
        finish(Ok(()));
    });

    Ok(())
}

/// Run an async future to completion on this dedicated OS thread (the
/// loopback handler runs off the async runtime by design). Runtime-creation
/// failure is reported to the caller (which routes it to the OAuth event)
/// instead of panicking the worker thread (MISSION-141).
fn futures_block_on<F: std::future::Future>(future: F) -> Result<F::Output, String> {
    let mut pinned = std::pin::pin!(future);
    match tokio::runtime::Handle::try_current() {
        Ok(handle) => Ok(handle.block_on(pinned.as_mut())),
        Err(_) => {
            let runtime = tokio::runtime::Runtime::new()
                .map_err(|e| format!("failed to start the OAuth runtime: {e}"))?;
            Ok(runtime.block_on(pinned.as_mut()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Regression guard (open-source hygiene): the client secret must never
    /// be embedded in this file again. It loads from the app-data dir or the
    /// environment at runtime; anything resembling an embedded literal here
    /// fails the build.
    #[test]
    fn no_client_secret_literal_in_source() {
        const SOURCE: &str = include_str!("oauth.rs");
        for line in SOURCE.lines() {
            let trimmed = line.trim_start();
            if trimmed.starts_with("//") {
                continue;
            }
            let declares_secret = (trimmed.starts_with("const CLIENT_SECRET:")
                && trimmed.contains("&str"))
                || trimmed.contains("\"client_secret\": \"");
            assert!(!declares_secret, "embedded client secret detected: {line}");
        }
    }

    #[test]
    fn extracts_code_and_state_from_callback() {
        let (code, state) =
            extract_code_state("/auth/anilist/callback?code=abc123&state=st-1").unwrap();
        assert_eq!(code, "abc123");
        assert_eq!(state, "st-1");
        assert!(extract_code_state("/auth/anilist/callback?state=only").is_none());
    }

    /// code-review #6: the token exchange lived on `/api/v1/`, which AniList
    /// answers 404; the authorize route and the token route are both v2.
    #[test]
    fn token_endpoint_is_the_v2_route() {
        assert_eq!(TOKEN_URL, "https://anilist.co/api/v2/oauth/token");
        assert!(TOKEN_URL.contains("/api/v2/"));
        assert!(AUTHORIZE_URL.contains("/api/v2/"));
    }

    /// code-review #6: stop reading at the end of the request headers so a
    /// keep-alive browser cannot stall the flow, and keep the request line.
    #[test]
    fn read_request_head_stops_at_the_end_of_the_headers() {
        let mut input = std::io::Cursor::new(
            b"GET /auth/anilist/callback?code=abc&state=st HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\nBODY"
                .to_vec(),
        );
        let head = read_request_head(&mut input, MAX_REQUEST_HEAD).unwrap();
        let text = String::from_utf8_lossy(&head);
        assert!(text.ends_with("\r\n\r\n"));
        assert!(!text.contains("BODY"), "the body is never read");
        let (code, state) = extract_code_state(text.lines().next().unwrap()).unwrap();
        assert_eq!((code.as_str(), state.as_str()), ("abc", "st"));
    }

    #[test]
    fn read_request_head_keeps_what_arrived_before_a_read_timeout() {
        struct PartialThenTimeout(Vec<u8>);
        impl Read for PartialThenTimeout {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                if self.0.is_empty() {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "would block",
                    ));
                }
                let n = self.0.len().min(buf.len());
                buf[..n].copy_from_slice(&self.0[..n]);
                self.0.drain(..n);
                Ok(n)
            }
        }
        let mut reader =
            PartialThenTimeout(b"GET /cb?code=c1&state=s1 HTTP/1.1\r\nHost: x\r\n".to_vec());
        let head = read_request_head(&mut reader, MAX_REQUEST_HEAD).unwrap();
        assert!(
            String::from_utf8_lossy(&head).contains("code=c1"),
            "a partial head must not be discarded"
        );
    }

    #[test]
    fn stray_requests_do_not_end_the_sign_in() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind ephemeral");
        let addr = listener.local_addr().expect("addr");
        let client = std::thread::spawn(move || {
            for path in [
                "/favicon.ico",
                "/?code=evil&state=wrong",
                "/?code=good&state=mine",
            ] {
                let mut stream = TcpStream::connect(addr).unwrap();
                write!(stream, "GET {path} HTTP/1.1\r\n\r\n").unwrap();
                let _ = stream.read_to_end(&mut Vec::new());
            }
        });
        let code = wait_for_code(&listener, "mine", Duration::from_secs(5)).unwrap();
        assert_eq!(code.as_deref(), Some("good"));
        client.join().unwrap();
    }

    #[test]
    fn accept_within_gives_up_when_nobody_connects() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind ephemeral");
        assert!(accept_within(&listener, Duration::from_millis(60))
            .unwrap()
            .is_none());
    }

    #[test]
    fn accept_within_returns_the_callback_connection() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind ephemeral");
        let addr = listener.local_addr().expect("addr");
        let client = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(30));
            let _ = TcpStream::connect(addr);
        });
        let stream = accept_within(&listener, Duration::from_secs(2)).unwrap();
        assert!(stream.is_some(), "the connected browser is accepted");
        client.join().unwrap();
    }
}
