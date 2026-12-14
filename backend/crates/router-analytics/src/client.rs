//! Native (non-wasm) PostHog client: bounded queue, background batch flush.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::Utc;
use tokio::sync::Mutex;
use tracing::warn;

use crate::batch::{batch_url, build_batch_body};
use crate::config::PostHogConfig;
use crate::events::AnalyticsEvent;

/// Max events held in memory before drop-on-overflow.
pub const DEFAULT_QUEUE_CAPACITY: usize = 256;

/// Max events per `/batch/` POST.
pub const DEFAULT_BATCH_SIZE: usize = 20;

/// Flush interval when the queue is non-empty but under batch size.
pub const DEFAULT_FLUSH_INTERVAL: Duration = Duration::from_secs(2);

/// Fire-and-forget analytics port.
#[async_trait]
pub trait AnalyticsEmitter: Send + Sync {
    /// Enqueue one event. Must not await network I/O on the request path.
    fn emit(&self, event: AnalyticsEvent);

    /// Best-effort flush (tests / shutdown). Errors are swallowed / warn-logged.
    async fn flush(&self) {}
}

/// No-op emitter used when PostHog is unset / disabled.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopEmitter;

#[async_trait]
impl AnalyticsEmitter for NoopEmitter {
    fn emit(&self, _event: AnalyticsEvent) {}
}

/// Build the process emitter from config (no-op when disabled).
#[must_use]
pub fn emitter_from_config(config: &PostHogConfig) -> Arc<dyn AnalyticsEmitter> {
    match PostHogClient::try_new(config.clone()) {
        Some(client) => Arc::new(client),
        None => Arc::new(NoopEmitter),
    }
}

/// Batched PostHog HTTP client (reqwest).
pub struct PostHogClient {
    inner: Arc<ClientInner>,
    flush_task: Option<tokio::task::JoinHandle<()>>,
}

struct ClientInner {
    queue: Mutex<Vec<AnalyticsEvent>>,
    capacity: usize,
    api_key: String,
    host: String,
    http: reqwest::Client,
    /// Flusher exits when this flips to true (Drop / tests).
    stop: std::sync::atomic::AtomicBool,
}

impl PostHogClient {
    /// Create a live client, or `None` when config is disabled / missing key.
    #[must_use]
    pub fn try_new(config: PostHogConfig) -> Option<Self> {
        Self::try_new_with_capacity(config, DEFAULT_QUEUE_CAPACITY)
    }

    #[must_use]
    pub fn try_new_with_capacity(config: PostHogConfig, capacity: usize) -> Option<Self> {
        let api_key = config.api_key()?.to_string();
        let host = config.host.clone();
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .ok()?;

        let inner = Arc::new(ClientInner {
            queue: Mutex::new(Vec::new()),
            capacity: capacity.max(1),
            api_key,
            host,
            http,
            stop: std::sync::atomic::AtomicBool::new(false),
        });
        let flush_task = Some(spawn_flusher(Arc::clone(&inner)));
        Some(Self { inner, flush_task })
    }
}

impl Drop for PostHogClient {
    fn drop(&mut self) {
        self.inner
            .stop
            .store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(handle) = self.flush_task.take() {
            handle.abort();
        }
    }
}

#[async_trait]
impl AnalyticsEmitter for PostHogClient {
    fn emit(&self, event: AnalyticsEvent) {
        // Never block the request path: drop on lock contention or overflow.
        match self.inner.queue.try_lock() {
            Ok(mut guard) => push_bounded(&mut guard, self.inner.capacity, event),
            Err(_) => warn!("posthog queue busy; dropping event"),
        }
    }

    async fn flush(&self) {
        flush_once(&self.inner).await;
    }
}

fn push_bounded(queue: &mut Vec<AnalyticsEvent>, capacity: usize, event: AnalyticsEvent) {
    if queue.len() >= capacity {
        warn!(capacity, "posthog queue full; dropping event");
        return;
    }
    queue.push(event);
}

fn spawn_flusher(inner: Arc<ClientInner>) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(DEFAULT_FLUSH_INTERVAL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticker.tick().await;
            if inner.stop.load(std::sync::atomic::Ordering::Relaxed) {
                break;
            }
            flush_once(&inner).await;
        }
    })
}

async fn flush_once(inner: &ClientInner) {
    let batch = {
        let mut guard = inner.queue.lock().await;
        if guard.is_empty() {
            return;
        }
        let take = guard.len().min(DEFAULT_BATCH_SIZE.max(1));
        guard.drain(..take).collect::<Vec<_>>()
    };
    send_batch(inner, &batch).await;
}

async fn send_batch(inner: &ClientInner, events: &[AnalyticsEvent]) {
    let body = match build_batch_body(&inner.api_key, events, Utc::now()) {
        Ok(body) => body,
        Err(err) => {
            warn!(error = %err, "posthog batch rejected before send");
            return;
        }
    };
    let url = batch_url(&inner.host);
    match inner.http.post(&url).json(&body).send().await {
        Ok(resp) if resp.status().is_success() => {}
        Ok(resp) => {
            warn!(status = %resp.status(), "posthog batch HTTP error");
        }
        Err(err) => {
            warn!(error = %err, "posthog batch transport error");
        }
    }
}

/// Test helper: in-memory queue that records events without HTTP.
#[derive(Debug, Default)]
pub struct QueuedEmitter {
    events: Mutex<Vec<AnalyticsEvent>>,
}

impl QueuedEmitter {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn snapshot(&self) -> Vec<AnalyticsEvent> {
        self.events.lock().await.clone()
    }
}

#[async_trait]
impl AnalyticsEmitter for QueuedEmitter {
    fn emit(&self, event: AnalyticsEvent) {
        if let Ok(mut guard) = self.events.try_lock() {
            guard.push(event);
        }
    }

    async fn flush(&self) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::{AnalyticsEvent, RequestCompletedProps};
    use crate::identity::hash_distinct_id;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn sample_event() -> AnalyticsEvent {
        AnalyticsEvent::request_completed(
            hash_distinct_id("rk_wiremock"),
            RequestCompletedProps {
                model: "gpt-4.1-mini".into(),
                provider: "openai".into(),
                status_class: "2xx".into(),
                stream: false,
                failover: false,
                latency_ms: 5,
                input_tokens: 1,
                output_tokens: 1,
                cost_micros: 10,
                route: Some("/v1/chat/completions".into()),
            },
        )
    }

    #[tokio::test]
    async fn noop_when_key_unset() {
        let cfg = PostHogConfig::default();
        assert!(PostHogClient::try_new(cfg).is_none());
        let emitter = emitter_from_config(&PostHogConfig::default());
        emitter.emit(sample_event());
        emitter.flush().await;
    }

    #[tokio::test]
    async fn wiremock_receives_batch_payload() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/batch/"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"status": 1})),
            )
            .expect(1)
            .mount(&server)
            .await;

        let cfg = PostHogConfig {
            api_key: Some("phc_wiremock".into()),
            host: server.uri(),
            disabled: false,
        };
        let client = PostHogClient::try_new(cfg).expect("client");
        client.emit(sample_event());
        client.flush().await;
    }

    #[tokio::test]
    async fn queued_emitter_records_without_http() {
        let q = QueuedEmitter::new();
        q.emit(sample_event());
        let snap = q.snapshot().await;
        assert_eq!(snap.len(), 1);
        assert_eq!(snap[0].name.as_str(), "request_completed");
        assert!(!snap[0].distinct_id.contains("rk_"));
    }
}
