//! The provider coordinator (MISSION-053, ARCHITECTURE §4, ADR-004).
//!
//! Owns the *policy* around provider calls; transport never does. For any
//! provider call it applies, in order: cancellation checks → rate limiting →
//! per-attempt timeout → retry with exponential backoff + jitter (honoring the
//! server's Retry-After) → typed `ProviderError` mapping. `search_all` fans out
//! across the enabled, capable providers and aggregates per-provider outcomes
//! so one bad provider never fails the whole search.
//!
//! The coordinator is HTTP-agnostic: it works over the `Provider` trait, so the
//! entire policy layer is unit-testable with fake adapters and paused time.

use std::fmt;
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::Notify;
use tokio::task::JoinSet;

use crate::domain::enums::ContentType;
use crate::domain::provider::capabilities::ProviderCapabilities;
use crate::domain::provider::error::ProviderError;
use crate::domain::provider::types::{ProviderCandidate, ProviderMedia, ProviderNode};
use crate::domain::provider::Provider;

use super::config::ProviderConfig;
use super::rate_limiter::RateLimiter;

/// Overall budget for one `search_all` fan-out. A straggler (for example the
/// interactive webview-bridge provider with no page open) is reported as timed
/// out and the fast providers' hits still come back, instead of the UI waiting
/// through its per-attempt timeout and every retry ("All types" searches).
pub const SEARCH_DEADLINE: Duration = Duration::from_secs(6);

/// Cooperative cancellation: a shared, cloneable flag that downstream calls
/// poll. Any clone can cancel all clones. Implemented with
/// `tokio::sync::Notify` (no `tokio-util`); a missed notify is harmless because
/// callers re-check the atomic flag at every attempt boundary.
#[derive(Clone)]
pub struct CancellationToken {
    inner: Arc<CancellationInner>,
}

struct CancellationInner {
    flag: AtomicBool,
    notify: Notify,
}

impl Default for CancellationToken {
    fn default() -> Self {
        Self {
            inner: Arc::new(CancellationInner {
                flag: AtomicBool::new(false),
                notify: Notify::new(),
            }),
        }
    }
}

impl CancellationToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.inner.flag.store(true, Ordering::Release);
        self.inner.notify.notify_waiters();
    }

    pub fn is_cancelled(&self) -> bool {
        self.inner.flag.load(Ordering::Acquire)
    }

    /// Resolves once the token is canceled. Safe to race with `cancel()`: a
    /// missed notification is caught by the caller's `is_cancelled()` checks.
    pub async fn cancelled(&self) {
        if self.is_cancelled() {
            return;
        }
        self.inner.notify.notified().await;
    }
}

impl fmt::Debug for CancellationToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CancellationToken")
            .field("cancelled", &self.is_cancelled())
            .finish()
    }
}

/// A provider registered with the coordinator, with the policy it runs under.
struct ProviderEntry {
    config: ProviderConfig,
    provider: Arc<dyn Provider>,
    limiter: Arc<RateLimiter>,
}

/// Read-only provider info exposed to the settings UI (REQ-PROV-001).
pub struct ProviderInfo {
    pub id: String,
    pub name: String,
    pub capabilities: ProviderCapabilities,
    pub enabled: bool,
}

/// One provider's contribution to a `search_all`.
pub struct SearchHit {
    pub provider: String,
    pub candidate: ProviderCandidate,
}

/// One provider that failed during `search_all`, without aborting the rest.
pub struct SearchFailure {
    pub provider: String,
    pub error: ProviderError,
}

/// Aggregated result of a multi-provider search: successes and failures are
/// kept separate so the UI can show partial results + per-provider errors.
pub struct SearchOutcome {
    pub hits: Vec<SearchHit>,
    pub failures: Vec<SearchFailure>,
}

pub struct ProviderCoordinator {
    entries: Vec<ProviderEntry>,
}

impl ProviderCoordinator {
    /// Build the coordinator from `(config, adapter)` pairs. Adapters whose id
    /// doesn't match their config are rejected. A coordinator with no entries
    /// is valid — `search_all` just returns no hits.
    pub fn new(
        pairs: impl IntoIterator<Item = (ProviderConfig, Arc<dyn Provider>)>,
    ) -> Result<Self, String> {
        let mut entries = Vec::new();
        for (config, provider) in pairs {
            if provider.id() != config.id {
                return Err(format!(
                    "provider adapter id {:?} does not match config id {:?}",
                    provider.id(),
                    config.id
                ));
            }
            let limiter = Arc::new(RateLimiter::new(config.rate_limit.requests_per_sec));
            entries.push(ProviderEntry {
                config,
                provider,
                limiter,
            });
        }
        Ok(Self { entries })
    }

    /// Snapshot of registered providers (for the capability/settings UI).
    pub fn providers(&self) -> Vec<ProviderInfo> {
        self.entries
            .iter()
            .map(|e| ProviderInfo {
                id: e.config.id.clone(),
                name: e.provider.name().to_string(),
                capabilities: *e.provider.capabilities(),
                enabled: e.config.enabled,
            })
            .collect()
    }

    fn entry(&self, provider_id: &str) -> Option<&ProviderEntry> {
        self.entries.iter().find(|e| e.config.id == provider_id)
    }

    /// Run one provider call under full policy. `op` is a closure re-invoked
    /// per attempt (so a timed-out/canceled future is dropped and a fresh
    /// request is made on retry).
    pub async fn execute<F, Fut, T>(
        &self,
        provider_id: &str,
        token: &CancellationToken,
        op: F,
    ) -> Result<T, ProviderError>
    where
        F: Fn() -> Fut + Send,
        Fut: Future<Output = Result<T, ProviderError>> + Send,
    {
        let entry = self
            .entry(provider_id)
            .ok_or_else(|| ProviderError::Unsupported {
                provider: provider_id.to_string(),
                operation: "calls".to_string(),
            })?;
        run_with_policy(provider_id, &entry.config, &entry.limiter, token, op).await
    }

    /// Fetch full metadata for one provider id (MISSION-060). Only runs when the
    /// provider is enabled and declares the `details` capability; the call goes
    /// through the same policy (timeout/retry/backoff/rate-limit) as a search.
    pub async fn get_details(
        &self,
        provider_id: &str,
        id: &str,
        token: &CancellationToken,
    ) -> Result<ProviderMedia, ProviderError> {
        let entry = self
            .entry(provider_id)
            .ok_or_else(|| ProviderError::Unsupported {
                provider: provider_id.to_string(),
                operation: "details".to_string(),
            })?;
        if !entry.config.enabled {
            return Err(ProviderError::Unsupported {
                provider: provider_id.to_string(),
                operation: "details".to_string(),
            });
        }
        if !entry.provider.capabilities().details {
            return Err(ProviderError::Unsupported {
                provider: provider_id.to_string(),
                operation: "details".to_string(),
            });
        }
        let provider = entry.provider.clone();
        let id = id.to_string();
        self.execute(provider_id, token, move || {
            let provider = provider.clone();
            let id = id.clone();
            async move { provider.get_details(&id).await }
        })
        .await
    }

    /// Fetch the content node tree (volumes→chapters, seasons→episodes) for one
    /// provider id (MISSION-060). Gated on the `nodes` capability; policy-run.
    pub async fn get_nodes(
        &self,
        provider_id: &str,
        id: &str,
        token: &CancellationToken,
    ) -> Result<Vec<ProviderNode>, ProviderError> {
        let entry = self
            .entry(provider_id)
            .ok_or_else(|| ProviderError::Unsupported {
                provider: provider_id.to_string(),
                operation: "nodes".to_string(),
            })?;
        if !entry.config.enabled {
            return Err(ProviderError::Unsupported {
                provider: provider_id.to_string(),
                operation: "nodes".to_string(),
            });
        }
        if !entry.provider.capabilities().nodes {
            return Err(ProviderError::Unsupported {
                provider: provider_id.to_string(),
                operation: "nodes".to_string(),
            });
        }
        let provider = entry.provider.clone();
        let id = id.to_string();
        self.execute(provider_id, token, move || {
            let provider = provider.clone();
            let id = id.clone();
            async move { provider.get_nodes(&id).await }
        })
        .await
    }

    /// One explicit search on a single provider (MISSION-063). Unlike the
    /// `search_all` fan-out — and unlike `get_details`/`get_nodes` — this does
    /// *not* gate on `enabled`: it is a diagnostic ping for the settings UI so
    /// a provider can be tested before (or without) being enabled. It still
    /// runs under the full policy (timeout, retry/backoff, rate limit) and
    /// requires the `search` capability.
    pub async fn search_provider(
        &self,
        provider_id: &str,
        query: &str,
        content_type: Option<ContentType>,
        token: &CancellationToken,
    ) -> Result<Vec<ProviderCandidate>, ProviderError> {
        let entry = self
            .entry(provider_id)
            .ok_or_else(|| ProviderError::Unsupported {
                provider: provider_id.to_string(),
                operation: "search".to_string(),
            })?;
        if !entry.provider.capabilities().search {
            return Err(ProviderError::Unsupported {
                provider: provider_id.to_string(),
                operation: "search".to_string(),
            });
        }
        let provider = entry.provider.clone();
        let query = query.to_string();
        self.execute(provider_id, token, move || {
            let provider = provider.clone();
            let query = query.clone();
            async move { provider.search(&query, content_type).await }
        })
        .await
    }

    /// Search every enabled provider that can serve `content_type` (empty set =
    /// domain-agnostic) in parallel. Returns partial hits + per-provider
    /// failures; never aborts the whole search because one provider errored, and
    /// stops waiting after [`SEARCH_DEADLINE`] so one hung provider cannot keep
    /// the UI "searching" forever.
    pub async fn search_all(
        &self,
        query: &str,
        content_type: Option<ContentType>,
        token: &CancellationToken,
    ) -> SearchOutcome {
        self.search_all_under(query, content_type, token, SEARCH_DEADLINE)
            .await
    }

    /// [`search_all`](Self::search_all) with an explicit overall deadline (tests
    /// drive it deterministically with paused time).
    async fn search_all_under(
        &self,
        query: &str,
        content_type: Option<ContentType>,
        token: &CancellationToken,
        deadline: Duration,
    ) -> SearchOutcome {
        let targets: Vec<(usize, &ProviderEntry)> = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| e.config.enabled && serves(e, content_type))
            .collect();

        let mut hits = Vec::new();
        let mut failures = Vec::new();
        if targets.is_empty() {
            return SearchOutcome { hits, failures };
        }

        let target_indices: Vec<usize> = targets.iter().map(|(idx, _)| *idx).collect();
        let mut set: JoinSet<(usize, Result<Vec<ProviderCandidate>, ProviderError>)> =
            JoinSet::new();
        for (idx, entry) in targets {
            let provider = entry.provider.clone();
            let id = entry.config.id.clone();
            let config = entry.config.clone();
            let limiter = entry.limiter.clone();
            let q = query.to_string();
            let token = token.clone();
            set.spawn(async move {
                let result = run_with_policy(&id, &config, &limiter, &token, || {
                    let provider = provider.clone();
                    let q = q.clone();
                    async move { provider.search(&q, content_type).await }
                })
                .await;
                (idx, result)
            });
        }

        let mut results: Vec<Option<Result<Vec<ProviderCandidate>, ProviderError>>> =
            vec![None; self.entries.len()];
        let expires = tokio::time::Instant::now() + deadline;
        loop {
            match tokio::time::timeout_at(expires, set.join_next()).await {
                Ok(Some(joined)) => match joined {
                    Ok((idx, result)) => results[idx] = Some(result),
                    Err(join_err) => failures.push(SearchFailure {
                        provider: "unknown".to_string(),
                        error: ProviderError::Transport {
                            provider: "unknown".to_string(),
                            message: format!("task failed: {join_err}"),
                        },
                    }),
                },
                Ok(None) => break,
                Err(_) => {
                    // Budget elapsed: stop waiting on stragglers (dropping the
                    // set aborts them) and report them as timed out below.
                    set.abort_all();
                    break;
                }
            }
        }
        drop(set);

        for idx in target_indices {
            if results[idx].is_none() {
                failures.push(SearchFailure {
                    provider: self.entries[idx].config.id.clone(),
                    error: ProviderError::Timeout {
                        provider: self.entries[idx].config.id.clone(),
                    },
                });
            }
        }

        // Re-emit in registration order for stable UI ordering.
        for (idx, result) in results.iter().enumerate() {
            let pid = &self.entries[idx].config.id;
            match result {
                Some(Ok(found)) => {
                    tracing::debug!(provider = %pid, hits = found.len(), "search ok");
                    for candidate in found {
                        hits.push(SearchHit {
                            provider: self.entries[idx].config.id.clone(),
                            candidate: candidate.clone(),
                        });
                    }
                }
                Some(Err(error)) => {
                    tracing::warn!(provider = %pid, error = %error, "provider search failed");
                    failures.push(SearchFailure {
                        provider: self.entries[idx].config.id.clone(),
                        error: error.clone(),
                    });
                }
                None => {}
            }
        }

        SearchOutcome { hits, failures }
    }

    /// A fresh, never-cancelled token for callers that don't own one yet.
    pub fn token(&self) -> CancellationToken {
        CancellationToken::new()
    }
}

/// Whether a provider entry is eligible to serve a search for `content_type`.
/// Empty `content_types` = domain-agnostic (answers any search).
fn serves(entry: &ProviderEntry, content_type: Option<ContentType>) -> bool {
    match content_type {
        None => true,
        Some(ct) => {
            entry.config.content_types.is_empty() || entry.config.content_types.contains(&ct)
        }
    }
}

/// The retry loop. Not public API — shared by `execute` and `search_all`.
async fn run_with_policy<F, Fut, T>(
    provider: &str,
    config: &ProviderConfig,
    limiter: &RateLimiter,
    token: &CancellationToken,
    op: F,
) -> Result<T, ProviderError>
where
    F: Fn() -> Fut + Send,
    Fut: Future<Output = Result<T, ProviderError>> + Send,
{
    let mut attempt: u32 = 0;
    loop {
        if token.is_cancelled() {
            return Err(ProviderError::Canceled {
                provider: provider.to_string(),
            });
        }
        limiter.acquire().await;

        let result = tokio::select! {
            biased;
            _ = token.cancelled() => {
                return Err(ProviderError::Canceled { provider: provider.to_string() });
            }
            r = tokio::time::timeout(config.timeout, op()) => r,
        };

        match result {
            Ok(Ok(value)) => return Ok(value),
            Ok(Err(err)) if err.is_retryable() && attempt < config.max_retries => {
                attempt += 1;
                wait_for_retry(config, attempt, err.retry_after(), token, provider).await?;
            }
            Ok(Err(err)) => return Err(err),
            Err(_elapsed) if attempt < config.max_retries => {
                attempt += 1;
                wait_for_retry(config, attempt, None, token, provider).await?;
            }
            Err(_elapsed) => {
                return Err(ProviderError::Timeout {
                    provider: provider.to_string(),
                });
            }
        }
    }
}

/// Sleep the backoff (exponential + jitter, capped, honoring Retry-After),
/// cancellable at any moment.
async fn wait_for_retry(
    config: &ProviderConfig,
    attempt: u32,
    retry_after: Option<Duration>,
    token: &CancellationToken,
    provider: &str,
) -> Result<(), ProviderError> {
    let delay = backoff_delay(config, attempt, retry_after);
    tokio::select! {
        biased;
        _ = token.cancelled() => Err(ProviderError::Canceled {
            provider: provider.to_string(),
        }),
        _ = tokio::time::sleep(delay) => Ok(()),
    }
}

/// Exponential backoff with jitter: `backoff_base * 2^(attempt-1)`, capped at
/// `backoff_max`, plus up to 25% jitter. A server `Retry-After` overrides the
/// computed value (still capped at `backoff_max`).
///
/// Deterministic per `attempt` so tests can compute the exact delay.
fn backoff_delay(config: &ProviderConfig, attempt: u32, retry_after: Option<Duration>) -> Duration {
    let base_ms = config.backoff_base.as_millis() as u64;
    let exponent = attempt.saturating_sub(1).min(8);
    let exp_ms = base_ms.saturating_mul(1u64 << exponent);
    let capped_ms = exp_ms.min(config.backoff_max.as_millis() as u64);

    let ms = match retry_after {
        Some(server) => server.as_millis().min(config.backoff_max.as_millis()) as u64,
        None => capped_ms,
    };

    let jitter = xorshift64(attempt as u64 + 0x9e37_79b9) % (ms / 4 + 1);
    Duration::from_millis(ms + jitter)
}

/// Small deterministic PRNG so jitter needs no external crate and tests are
/// reproducible.
fn xorshift64(mut state: u64) -> u64 {
    state ^= state << 13;
    state ^= state >> 7;
    state ^= state << 17;
    state
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering as AOrdering};
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::domain::provider::types::ProviderNode;
    use crate::domain::provider::{AuthKind, ProviderMedia};

    #[derive(Clone)]
    enum Behavior {
        Ok(Vec<ProviderCandidate>),
        Fail(ProviderError),
        FailTimes {
            remaining: u32,
            error: ProviderError,
            then: Vec<ProviderCandidate>,
        },
        Hang,
        Details(Box<ProviderMedia>),
        Nodes(Vec<ProviderNode>),
    }

    struct FakeProvider {
        id: String,
        name: String,
        caps: ProviderCapabilities,
        behavior: Mutex<Behavior>,
    }

    impl FakeProvider {
        fn make(id: &str, caps: ProviderCapabilities, behavior: Behavior) -> Arc<dyn Provider> {
            Arc::new(FakeProvider {
                id: id.to_string(),
                name: format!("Fake {id}"),
                caps,
                behavior: Mutex::new(behavior),
            })
        }
    }

    #[async_trait::async_trait]
    impl Provider for FakeProvider {
        fn id(&self) -> String {
            self.id.clone()
        }
        fn name(&self) -> &str {
            &self.name
        }
        fn capabilities(&self) -> &ProviderCapabilities {
            &self.caps
        }
        async fn search(
            &self,
            _query: &str,
            _content_type: Option<ContentType>,
        ) -> Result<Vec<ProviderCandidate>, ProviderError> {
            let behavior = self.behavior.lock().unwrap().clone();
            match behavior {
                Behavior::Ok(hits) => Ok(hits),
                Behavior::Fail(error) => Err(error),
                Behavior::FailTimes {
                    remaining,
                    error,
                    then,
                } => {
                    if remaining > 0 {
                        *self.behavior.lock().unwrap() = Behavior::FailTimes {
                            remaining: remaining - 1,
                            error: error.clone(),
                            then: then.clone(),
                        };
                        Err(error)
                    } else {
                        Ok(then)
                    }
                }
                Behavior::Hang => std::future::pending().await,
                Behavior::Details(_) | Behavior::Nodes(_) => Err(ProviderError::Unsupported {
                    provider: self.id.clone(),
                    operation: "search".into(),
                }),
            }
        }
        async fn get_details(&self, _provider_id: &str) -> Result<ProviderMedia, ProviderError> {
            match self.behavior.lock().unwrap().clone() {
                Behavior::Details(details) => Ok(*details),
                _ => Err(ProviderError::Unsupported {
                    provider: self.id.clone(),
                    operation: "details".into(),
                }),
            }
        }
        async fn get_nodes(&self, _provider_id: &str) -> Result<Vec<ProviderNode>, ProviderError> {
            match self.behavior.lock().unwrap().clone() {
                Behavior::Nodes(nodes) => Ok(nodes),
                _ => Err(ProviderError::Unsupported {
                    provider: self.id.clone(),
                    operation: "nodes".into(),
                }),
            }
        }
    }

    fn hits(n: usize) -> Vec<ProviderCandidate> {
        (0..n)
            .map(|i| ProviderCandidate {
                provider: String::new(),
                provider_id: format!("hit-{i}"),
                title: format!("Title {i}"),
                content_type: ContentType::Book,
                release_year: None,
                cover_url: None,
                synopsis: None,
                external_ids: Vec::new(),
                url: None,
            })
            .collect()
    }

    fn base_config(id: &str) -> ProviderConfig {
        ProviderConfig::new(id).with_requests_per_sec(0.0)
    }

    fn coord(pairs: Vec<(ProviderConfig, Arc<dyn Provider>)>) -> ProviderCoordinator {
        ProviderCoordinator::new(pairs).unwrap()
    }

    #[test]
    fn rejects_mismatched_adapter_config() {
        let provider =
            FakeProvider::make("a", ProviderCapabilities::default(), Behavior::Ok(vec![]));
        assert!(ProviderCoordinator::new(vec![(ProviderConfig::new("b"), provider)]).is_err());
    }

    #[test]
    fn providers_snapshot_reports_capabilities_and_enabled() {
        let caps = ProviderCapabilities {
            search: true,
            auth: AuthKind::Key,
            ..Default::default()
        };
        let provider = FakeProvider::make("anilist", caps, Behavior::Ok(vec![]));
        let c = coord(vec![(base_config("anilist"), provider)]);
        let info = c.providers();
        assert_eq!(info.len(), 1);
        assert_eq!(info[0].id, "anilist");
        assert!(info[0].capabilities.supports_search());
        assert!(info[0].enabled);
    }

    #[tokio::test(start_paused = true)]
    async fn execute_retries_retryable_errors_then_succeeds() {
        let provider = FakeProvider::make(
            "fake",
            ProviderCapabilities {
                search: true,
                ..Default::default()
            },
            Behavior::FailTimes {
                remaining: 2,
                error: ProviderError::RateLimited {
                    provider: "fake".into(),
                    retry_after: None,
                },
                then: hits(1),
            },
        );
        let c = coord(vec![(base_config("fake"), provider.clone())]);
        let token = c.token();
        let calls = Arc::new(AtomicU32::new(0));
        let calls1 = calls.clone();
        let result = c
            .execute("fake", &token, move || {
                calls1.fetch_add(1, AOrdering::SeqCst);
                let provider = provider.clone();
                async move { provider.search("x", None).await }
            })
            .await;
        assert!(result.is_ok());
        assert_eq!(calls.load(AOrdering::SeqCst), 3, "1 initial + 2 retries");
    }

    #[tokio::test(start_paused = true)]
    async fn get_details_runs_when_enabled_and_capable() {
        let details = ProviderMedia {
            provider: "fake".to_string(),
            provider_id: "x1".to_string(),
            title_main: "Sword of the Dawn".to_string(),
            title_original: None,
            alt_titles: Vec::new(),
            content_type: ContentType::Novel,
            format: None,
            pub_status: crate::domain::enums::MediaStatus::Ongoing,
            synopsis: None,
            start_date: None,
            end_date: None,
            release_year: None,
            language: None,
            country: None,
            content_rating: None,
            pages: None,
            duration_min: None,
            ep_count: None,
            ch_count: None,
            cover_url: None,
            banner_url: None,
            url: None,
            people: Vec::new(),
            genres: Vec::new(),
            tags: Vec::new(),
            external_ids: Vec::new(),
        };
        let provider = FakeProvider::make(
            "fake",
            ProviderCapabilities {
                details: true,
                ..Default::default()
            },
            Behavior::Details(Box::new(details.clone())),
        );
        let c = coord(vec![(base_config("fake"), provider)]);
        let token = c.token();
        let got = c.get_details("fake", "x1", &token).await.expect("details");
        assert_eq!(got.title_main, "Sword of the Dawn");
    }

    #[tokio::test(start_paused = true)]
    async fn get_details_requires_the_details_capability() {
        let provider = FakeProvider::make(
            "fake",
            ProviderCapabilities::default(),
            Behavior::Details(Box::new(ProviderMedia {
                provider: "fake".to_string(),
                provider_id: "x1".to_string(),
                title_main: "Sword".to_string(),
                title_original: None,
                alt_titles: Vec::new(),
                content_type: ContentType::Novel,
                format: None,
                pub_status: crate::domain::enums::MediaStatus::Unknown,
                synopsis: None,
                start_date: None,
                end_date: None,
                release_year: None,
                language: None,
                country: None,
                content_rating: None,
                pages: None,
                duration_min: None,
                ep_count: None,
                ch_count: None,
                cover_url: None,
                banner_url: None,
                url: None,
                people: Vec::new(),
                genres: Vec::new(),
                tags: Vec::new(),
                external_ids: Vec::new(),
            })),
        );
        let c = coord(vec![(base_config("fake"), provider)]);
        let token = c.token();
        let err = c.get_details("fake", "x1", &token).await.unwrap_err();
        assert!(matches!(err, ProviderError::Unsupported { .. }));
    }

    #[tokio::test(start_paused = true)]
    async fn get_details_rejects_disabled_providers() {
        let details = ProviderMedia {
            provider: "fake".to_string(),
            provider_id: "x1".to_string(),
            title_main: "Sword".to_string(),
            title_original: None,
            alt_titles: Vec::new(),
            content_type: ContentType::Novel,
            format: None,
            pub_status: crate::domain::enums::MediaStatus::Unknown,
            synopsis: None,
            start_date: None,
            end_date: None,
            release_year: None,
            language: None,
            country: None,
            content_rating: None,
            pages: None,
            duration_min: None,
            ep_count: None,
            ch_count: None,
            cover_url: None,
            banner_url: None,
            url: None,
            people: Vec::new(),
            genres: Vec::new(),
            tags: Vec::new(),
            external_ids: Vec::new(),
        };
        let provider = FakeProvider::make(
            "fake",
            ProviderCapabilities {
                details: true,
                ..Default::default()
            },
            Behavior::Details(Box::new(details)),
        );
        let mut config = base_config("fake");
        config.enabled = false;
        let c = coord(vec![(config, provider)]);
        let token = c.token();
        let err = c.get_details("fake", "x1", &token).await.unwrap_err();
        assert!(matches!(err, ProviderError::Unsupported { .. }));
    }

    #[tokio::test(start_paused = true)]
    async fn get_nodes_runs_when_enabled_and_capable() {
        let nodes = vec![ProviderNode {
            id: "vol-1".to_string(),
            kind: crate::domain::enums::NodeKind::Volume,
            position: 1,
            number: Some("1".to_string()),
            title: Some("Volume 1".to_string()),
            release_date: None,
            duration_min: None,
            page_count: None,
            synopsis: None,
            is_special: false,
            children: Vec::new(),
        }];
        let provider = FakeProvider::make(
            "fake",
            ProviderCapabilities {
                nodes: true,
                ..Default::default()
            },
            Behavior::Nodes(nodes.clone()),
        );
        let c = coord(vec![(base_config("fake"), provider)]);
        let token = c.token();
        let got = c.get_nodes("fake", "x1", &token).await.expect("nodes");
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].id, "vol-1");
    }

    #[tokio::test(start_paused = true)]
    async fn search_provider_runs_an_explicit_provider_search() {
        let provider = FakeProvider::make(
            "fake",
            ProviderCapabilities {
                search: true,
                ..Default::default()
            },
            Behavior::Ok(hits(2)),
        );
        let mut config = base_config("fake");
        config.enabled = false; // diagnostic call ignores the enabled flag
        let c = coord(vec![(config, provider)]);
        let token = c.token();
        let found = c
            .search_provider("fake", "ping", None, &token)
            .await
            .expect("search");
        assert_eq!(found.len(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn search_provider_requires_the_search_capability() {
        let provider = FakeProvider::make(
            "fake",
            ProviderCapabilities::default(),
            Behavior::Ok(hits(1)),
        );
        let c = coord(vec![(base_config("fake"), provider)]);
        let token = c.token();
        let err = c
            .search_provider("fake", "ping", None, &token)
            .await
            .unwrap_err();
        assert!(matches!(err, ProviderError::Unsupported { .. }));
    }

    #[tokio::test(start_paused = true)]
    async fn get_nodes_requires_the_nodes_capability() {
        let provider = FakeProvider::make(
            "fake",
            ProviderCapabilities {
                search: true,
                ..Default::default()
            },
            Behavior::Nodes(Vec::new()),
        );
        let c = coord(vec![(base_config("fake"), provider)]);
        let token = c.token();
        let err = c.get_nodes("fake", "x1", &token).await.unwrap_err();
        assert!(matches!(err, ProviderError::Unsupported { .. }));
    }

    #[tokio::test(start_paused = true)]
    async fn non_retryable_errors_are_not_retried() {
        let provider = FakeProvider::make(
            "fake",
            ProviderCapabilities {
                search: true,
                ..Default::default()
            },
            Behavior::Fail(ProviderError::NotFound {
                provider: "fake".into(),
            }),
        );
        let c = coord(vec![(base_config("fake"), provider.clone())]);
        let token = c.token();
        let calls = Arc::new(AtomicU32::new(0));
        let calls1 = calls.clone();
        let result = c
            .execute("fake", &token, move || {
                calls1.fetch_add(1, AOrdering::SeqCst);
                let provider = provider.clone();
                async move { provider.search("x", None).await }
            })
            .await;
        assert!(matches!(result, Err(ProviderError::NotFound { .. })));
        assert_eq!(calls.load(AOrdering::SeqCst), 1, "no retry on 404");
    }

    #[tokio::test(start_paused = true)]
    async fn timeouts_after_the_configured_limit() {
        let provider = FakeProvider::make(
            "fake",
            ProviderCapabilities {
                search: true,
                ..Default::default()
            },
            Behavior::Hang,
        );
        let mut config = base_config("fake");
        config.timeout = Duration::from_millis(100);
        config.max_retries = 0;
        let config = Arc::new(config);
        let limiter = Arc::new(RateLimiter::new(0.0));
        let token = CancellationToken::new();
        let handle = tokio::spawn({
            let config = config.clone();
            let limiter = limiter.clone();
            let token = token.clone();
            let provider = provider.clone();
            async move {
                run_with_policy("fake", &config, &limiter, &token, || {
                    let provider = provider.clone();
                    async move { provider.search("x", None).await }
                })
                .await
            }
        });
        tokio::time::advance(Duration::from_millis(101)).await;
        let result = handle.await.unwrap();
        assert!(matches!(result, Err(ProviderError::Timeout { .. })));
    }

    #[tokio::test(start_paused = true)]
    async fn cancel_wakes_the_backoff_sleep() {
        let provider = FakeProvider::make(
            "fake",
            ProviderCapabilities {
                search: true,
                ..Default::default()
            },
            Behavior::Fail(ProviderError::RateLimited {
                provider: "fake".into(),
                retry_after: None,
            }),
        );
        let mut config = base_config("fake");
        config.backoff_base = Duration::from_secs(10);
        config.backoff_max = Duration::from_secs(10);
        config.max_retries = 3;
        let config = Arc::new(config);
        let limiter = Arc::new(RateLimiter::new(0.0));
        let token = CancellationToken::new();
        let handle = tokio::spawn({
            let config = config.clone();
            let limiter = limiter.clone();
            let token = token.clone();
            let provider = provider.clone();
            async move {
                run_with_policy("fake", &config, &limiter, &token, || {
                    let provider = provider.clone();
                    async move { provider.search("x", None).await }
                })
                .await
            }
        });
        tokio::task::yield_now().await;
        tokio::task::yield_now().await;
        token.cancel();
        tokio::time::advance(Duration::from_millis(1)).await;
        let result = handle.await.unwrap();
        assert!(matches!(result, Err(ProviderError::Canceled { .. })));
    }

    #[tokio::test(start_paused = true)]
    async fn search_all_aggregates_successes_and_failures() {
        let ok_provider = FakeProvider::make(
            "anilist",
            ProviderCapabilities {
                search: true,
                ..Default::default()
            },
            Behavior::Ok(hits(2)),
        );
        let failing_provider = FakeProvider::make(
            "tmdb",
            ProviderCapabilities {
                search: true,
                ..Default::default()
            },
            Behavior::Fail(ProviderError::NotFound {
                provider: "tmdb".into(),
            }),
        );
        let c = coord(vec![
            (base_config("anilist"), ok_provider),
            (base_config("tmdb"), failing_provider),
        ]);
        let token = c.token();
        let outcome = c.search_all("naruto", None, &token).await;
        assert_eq!(outcome.hits.len(), 2);
        assert!(outcome.hits.iter().all(|h| h.provider == "anilist"));
        assert_eq!(outcome.failures.len(), 1);
        assert_eq!(outcome.failures[0].provider, "tmdb");
        assert!(matches!(
            outcome.failures[0].error,
            ProviderError::NotFound { .. }
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn search_all_skips_disabled_and_unsupported_providers() {
        let mut disabled = base_config("disabled");
        disabled.enabled = false;
        let mut wrong_domain = base_config("anilist");
        wrong_domain.content_types = vec![ContentType::Manga];
        let agnostic = base_config("openlibrary");

        let c = coord(vec![
            (
                disabled,
                FakeProvider::make(
                    "disabled",
                    ProviderCapabilities {
                        search: true,
                        ..Default::default()
                    },
                    Behavior::Ok(hits(1)),
                ),
            ),
            (
                wrong_domain,
                FakeProvider::make(
                    "anilist",
                    ProviderCapabilities {
                        search: true,
                        ..Default::default()
                    },
                    Behavior::Ok(hits(1)),
                ),
            ),
            (
                agnostic,
                FakeProvider::make(
                    "openlibrary",
                    ProviderCapabilities {
                        search: true,
                        ..Default::default()
                    },
                    Behavior::Ok(hits(1)),
                ),
            ),
        ]);
        let token = c.token();
        let outcome = c.search_all("x", Some(ContentType::Book), &token).await;
        assert_eq!(outcome.hits.len(), 1);
        assert_eq!(outcome.hits[0].provider, "openlibrary");
        assert!(outcome.failures.is_empty());
    }

    /// A straggler must not hold the fan-out hostage: when the overall search
    /// budget elapses, answering providers' hits are returned and the silent
    /// ones are reported as timed out ("All types" used to wait through the
    /// slowest provider's per-attempt timeout and every retry).
    #[tokio::test(start_paused = true)]
    async fn search_all_returns_partial_results_when_the_deadline_expires() {
        let fast = FakeProvider::make(
            "anilist",
            ProviderCapabilities {
                search: true,
                ..Default::default()
            },
            Behavior::Ok(hits(1)),
        );
        let slow = FakeProvider::make(
            "novelupdates",
            ProviderCapabilities {
                search: true,
                ..Default::default()
            },
            Behavior::Hang,
        );
        let c = coord(vec![
            (base_config("anilist"), fast),
            (base_config("novelupdates"), slow),
        ]);
        let token = c.token();
        let outcome = c
            .search_all_under("x", None, &token, Duration::from_millis(250))
            .await;
        assert_eq!(
            outcome.hits.len(),
            1,
            "the answering provider keeps its hit"
        );
        assert_eq!(outcome.hits[0].provider, "anilist");
        assert_eq!(outcome.failures.len(), 1, "the straggler is not awaited");
        assert_eq!(outcome.failures[0].provider, "novelupdates");
        assert!(matches!(
            outcome.failures[0].error,
            ProviderError::Timeout { .. }
        ));
    }

    #[test]
    fn backoff_delay_grows_exponentially_and_is_capped() {
        // MISSION-126: verify that all ten real provider configs declare at
        // least one content type (a config with zero content types never
        // serves any query).
        for config in crate::infrastructure::providers::default_provider_configs() {
            assert!(
                !config.content_types.is_empty(),
                "{} has no content types",
                config.id
            );
        }

        let mut config = base_config("x");
        config.backoff_base = Duration::from_millis(100);
        config.backoff_max = Duration::from_millis(1000);
        let d1 = backoff_delay(&config, 1, None);
        let d2 = backoff_delay(&config, 2, None);
        let d3 = backoff_delay(&config, 3, None);
        assert!(d1 < d2, "exponential growth");
        assert!(d2 < d3, "exponential growth");
        assert!(d3 <= Duration::from_millis(1250), "capped + jitter");
        let capped = backoff_delay(&config, 1, Some(Duration::from_secs(30)));
        assert!(capped >= Duration::from_millis(1000), "Retry-After wins");
        assert!(capped <= Duration::from_millis(1250), "Retry-After capped");
    }

    #[test]
    fn jitter_is_deterministic_per_attempt() {
        let mut config = base_config("x");
        config.backoff_base = Duration::from_millis(100);
        let a = backoff_delay(&config, 2, None);
        let b = backoff_delay(&config, 2, None);
        assert_eq!(a, b);
    }

    #[tokio::test(start_paused = true)]
    async fn rate_limiter_spaces_parallel_execute_calls() {
        let provider = FakeProvider::make(
            "fake",
            ProviderCapabilities {
                search: true,
                ..Default::default()
            },
            Behavior::Ok(hits(1)),
        );
        let mut config = base_config("fake");
        config.rate_limit.requests_per_sec = 2.0; // 500ms spacing
        let c = Arc::new(coord(vec![(config, provider)]));
        let token = c.token();
        let op = || async { Ok(()) };
        let one = tokio::spawn({
            let c = c.clone();
            let token = token.clone();
            async move { c.execute("fake", &token, op).await }
        });
        let two = tokio::spawn({
            let c = c.clone();
            let token = token.clone();
            async move { c.execute("fake", &token, op).await }
        });
        let three = tokio::spawn({
            let c = c.clone();
            let token = token.clone();
            async move { c.execute("fake", &token, op).await }
        });
        tokio::task::yield_now().await;
        // The three calls share one limiter; the 2nd/3rd acquires sleep until
        // virtual 500ms / 1000ms. Nothing resolves until we advance the clock.
        tokio::time::advance(Duration::from_millis(1100)).await;
        let (r1, r2, r3) = tokio::join!(one, two, three);
        assert!(r1.unwrap().is_ok() && r2.unwrap().is_ok() && r3.unwrap().is_ok());
    }
}
