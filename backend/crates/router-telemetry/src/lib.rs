//! Telemetry ports, in-memory sink, and process-wide tracing initialization.
//!
//! Structured logs use the canonical field names in [`fields`] so native JSON
//! stdout and Cloudflare Workers Observability (`console_log!` JSON lines) stay
//! aligned. Never log secrets, API keys, or prompt / response bodies.
//!
//! Telemetry backends: Cloudflare only (Workers Observability + Analytics
//! Engine) plus optional PostHog. No OpenTelemetry, Prometheus, or Sentry.

mod fields;
mod json_layer;
mod request_log;
mod sink;
mod tracing_init;
mod usage_extractor;

pub use fields::{
    is_forbidden_field, EVENT, EVENT_REQUEST, FAILOVER, LATENCY_MS, LEVEL, MESSAGE, MODEL,
    PROVIDER, REQUEST_FIELD_NAMES, REQUEST_ID, ROUTE, STATUS, STREAM,
};
pub use json_layer::{
    init_json_sink_tracing, join_json_preview, CaptureSink, JsonSink, JsonSinkLayer,
};
pub use request_log::{
    emit_request_completed, level_is_error, level_label, redact_log_object,
    request_log_json_with_extra, resolve_request_id, RequestLog,
};
pub use sink::{
    accumulate_cost_micros, cost_micros_to_usd, cost_usd_abs_parts, format_cost_usd_str,
    InMemoryTelemetrySink, SessionCostSummary, SessionModelCost, TelemetryError, TelemetryRecord,
    TelemetrySink,
};
pub use tracing_init::{init_tracing, init_tracing_with, LogFormat, TracingOptions};
pub use usage_extractor::{UsageExtractor, UsageProvider};
