//! Tracing layer that emits one JSON line per event into a caller-provided sink.
//!
//! Used by the Cloudflare Worker to feed Workers Observability via
//! `console_log!` / `console_error!` without depending on the `worker` crate
//! from `router-telemetry`. Native processes use [`crate::init_tracing`] instead.

use std::fmt::{self, Write as _};
use std::sync::Arc;

use serde_json::{json, Map, Value};
use tracing::field::{Field, Visit};
use tracing::{Event, Subscriber};
use tracing_subscriber::layer::Context;
use tracing_subscriber::registry::LookupSpan;
use tracing_subscriber::{
    layer::SubscriberExt, util::SubscriberInitExt, EnvFilter, Layer, Registry,
};

use crate::fields::{is_forbidden_field, LEVEL, MESSAGE};
use crate::request_log::{level_is_error, level_label};

/// Callback invoked with `(is_error, json_line)` for each tracing event.
pub type JsonSink = Arc<dyn Fn(bool, &str) + Send + Sync>;

/// Layer that formats events as flat JSON objects (canonical field names preserved).
pub struct JsonSinkLayer {
    sink: JsonSink,
}

impl JsonSinkLayer {
    #[must_use]
    pub fn new(sink: JsonSink) -> Self {
        Self { sink }
    }
}

impl<S> Layer<S> for JsonSinkLayer
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    fn on_event(&self, event: &Event<'_>, _ctx: Context<'_, S>) {
        let mut visitor = JsonVisitor::default();
        event.record(&mut visitor);
        let mut map = visitor.fields;
        let meta = event.metadata();
        let level = *meta.level();
        map.entry(LEVEL.to_string())
            .or_insert_with(|| json!(level_label(level)));
        if !map.contains_key(MESSAGE) {
            map.insert(MESSAGE.to_string(), json!(meta.target()));
        }
        // Drop any forbidden keys that slipped through Visit. Do not invent
        // `event=request` for unrelated tracing events — only keep `event` when
        // the emitter set one (e.g. emit_request_completed).
        map.retain(|k, _| !is_forbidden_field(k));
        let line = Value::Object(map).to_string();
        (self.sink)(level_is_error(level), &line);
    }
}

#[derive(Default)]
struct JsonVisitor {
    fields: Map<String, Value>,
}

impl Visit for JsonVisitor {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        self.record_string(field.name(), format!("{value:?}"));
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        self.record_string(field.name(), value.to_string());
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        self.insert(field.name(), json!(value));
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        self.insert(field.name(), json!(value));
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        self.insert(field.name(), json!(value));
    }

    fn record_f64(&mut self, field: &Field, value: f64) {
        self.insert(field.name(), json!(value));
    }

    fn record_u128(&mut self, field: &Field, value: u128) {
        self.insert(field.name(), json!(value.to_string()));
    }

    fn record_i128(&mut self, field: &Field, value: i128) {
        self.insert(field.name(), json!(value.to_string()));
    }
}

impl JsonVisitor {
    fn record_string(&mut self, name: &str, value: String) {
        if name == "message" {
            self.insert(MESSAGE, json!(value));
            return;
        }
        self.insert(name, json!(value));
    }

    fn insert(&mut self, name: &str, value: Value) {
        if is_forbidden_field(name) {
            return;
        }
        self.fields.insert(name.to_string(), value);
    }
}

/// Install a process-wide JSON sink subscriber (Worker / test use).
///
/// # Errors
/// Returns an error if a global subscriber is already set.
pub fn init_json_sink_tracing(sink: JsonSink) -> anyhow::Result<()> {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let layer = JsonSinkLayer::new(sink);
    Registry::default()
        .with(filter)
        .with(layer)
        .try_init()
        .map_err(|err| anyhow::anyhow!("failed to install json sink tracing subscriber: {err}"))
}

/// Capture sink for tests: appends `(is_error, line)` pairs.
#[derive(Debug, Default, Clone)]
pub struct CaptureSink {
    inner: Arc<std::sync::Mutex<Vec<(bool, String)>>>,
}

impl CaptureSink {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn callback(&self) -> JsonSink {
        let inner = Arc::clone(&self.inner);
        Arc::new(move |is_error, line| {
            if let Ok(mut guard) = inner.lock() {
                guard.push((is_error, line.to_string()));
            }
        })
    }

    /// Snapshot of captured lines.
    pub fn lines(&self) -> Vec<(bool, String)> {
        self.inner.lock().map(|g| g.clone()).unwrap_or_default()
    }

    /// Parse the last captured line as JSON (if any).
    pub fn last_json(&self) -> Option<Value> {
        let lines = self.lines();
        let (_, line) = lines.last()?;
        serde_json::from_str(line).ok()
    }
}

/// Helper kept for coverage of string assembly in tests.
#[must_use]
pub fn join_json_preview(parts: &[&str]) -> String {
    let mut out = String::new();
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            let _ = write!(out, ",");
        }
        let _ = write!(out, "{part}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fields::REQUEST_ID;
    use tracing::Level;

    #[test]
    fn join_json_preview_concatenates() {
        assert_eq!(join_json_preview(&["a", "b"]), "a,b");
        assert_eq!(join_json_preview(&[]), "");
        assert_eq!(join_json_preview(&["only"]), "only");
    }

    #[test]
    fn visitor_redacts_forbidden_fields() {
        let mut visitor = JsonVisitor::default();
        visitor.insert("api_key", json!("sk-test"));
        visitor.insert(REQUEST_ID, json!("r1"));
        visitor.insert("prompt", json!("hello"));
        visitor.insert("Authorization", json!("Bearer x"));
        visitor.record_string("message", "ok".into());
        assert!(!visitor.fields.contains_key("api_key"));
        assert!(!visitor.fields.contains_key("prompt"));
        assert!(!visitor.fields.contains_key("Authorization"));
        assert_eq!(visitor.fields.get(REQUEST_ID), Some(&json!("r1")));
        assert_eq!(visitor.fields.get(MESSAGE), Some(&json!("ok")));
    }

    #[test]
    fn capture_sink_records_lines() {
        let capture = CaptureSink::new();
        let cb = capture.callback();
        cb(false, "{\"status\":200}");
        cb(true, "{\"status\":500}");
        let lines = capture.lines();
        assert_eq!(lines.len(), 2);
        assert!(!lines[0].0);
        assert!(lines[1].0);
        assert_eq!(capture.last_json(), Some(json!({"status": 500})));
    }

    #[test]
    fn level_is_error_matches_warn_and_error() {
        assert!(level_is_error(Level::ERROR));
        assert!(level_is_error(Level::WARN));
        assert!(!level_is_error(Level::INFO));
        assert!(!level_is_error(Level::DEBUG));
    }
}
