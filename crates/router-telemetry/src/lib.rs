//! Telemetry ports, in-memory sink, and process-wide tracing initialization.
//!
//! Never log secrets, API keys, or prompt / response bodies.

mod sink;
mod tracing_init;

pub use sink::{
    accumulate_cost_micros, cost_micros_to_usd, cost_usd_abs_parts, format_cost_usd_str,
    InMemoryTelemetrySink, SessionCostSummary, SessionModelCost, TelemetryError, TelemetryRecord,
    TelemetrySink,
};
pub use tracing_init::{
    init_tracing, init_tracing_with, otlp_endpoint_from_env, LogFormat, TracingOptions,
};
