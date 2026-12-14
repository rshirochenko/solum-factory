//! Worker-side structured logging bridge for Workers Observability (#57).
//!
//! Installs a `tracing` JSON sink that prints lines through `console_log!` /
//! `console_error!`. Field names come from `router-telemetry` so they match the
//! native Axum JSON subscriber. Does not configure the Wrangler `observability`
//! block (that is #55) or Analytics Engine writes (that is #56).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use router_telemetry::{emit_request_completed, init_json_sink_tracing, RequestLog};
use uuid::Uuid;

static TRACING_READY: AtomicBool = AtomicBool::new(false);

/// Install the JSON console tracing subscriber once per isolate.
///
/// Safe to call on every fetch; subsequent calls are no-ops.
pub(crate) fn init_worker_tracing() {
    if TRACING_READY.load(Ordering::Relaxed) {
        return;
    }
    let sink = Arc::new(|is_error: bool, line: &str| {
        if is_error {
            worker::console_error!("{}", line);
        } else {
            worker::console_log!("{}", line);
        }
    });
    match init_json_sink_tracing(sink) {
        Ok(()) => {
            TRACING_READY.store(true, Ordering::Relaxed);
        }
        Err(_) => {
            // Another subscriber may already be installed in this isolate.
            TRACING_READY.store(true, Ordering::Relaxed);
        }
    }
}

/// Emit a structured request-completion event (low-cardinality fields only).
#[allow(clippy::too_many_arguments)] // mirrors Workers Observability schema
pub(crate) fn log_request(
    route: &str,
    model: &str,
    provider: &str,
    status: u16,
    latency_ms: u64,
    failover: bool,
    stream: bool,
) {
    let _ = emit_request_completed(&RequestLog::new(
        Uuid::new_v4().to_string(),
        route,
        model,
        provider,
        status,
        latency_ms,
        failover,
        stream,
    ));
}
