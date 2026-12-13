//! Process-wide `tracing` subscriber helpers.
//!
//! Hard rule: never attach fields that contain secrets, API keys, or prompt /
//! completion bodies. Prefer identifiers (`request_id`, `installation_id`) and
//! numeric metrics (`route_latency_ms`, token counts).

use std::env;

use tracing_subscriber::{fmt, EnvFilter};

/// Log encoding for the local subscriber.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogFormat {
    /// Structured JSON lines (default; matches §3.6).
    Json,
    /// Human-readable text for local debugging.
    Text,
}

impl LogFormat {
    fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "text" | "pretty" => Self::Text,
            _ => Self::Json,
        }
    }
}

/// Options controlling [`init_tracing_with`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TracingOptions {
    pub format: LogFormat,
    /// When set, OTLP export is requested (see [`otlp_endpoint_from_env`]).
    pub otlp_endpoint: Option<String>,
}

impl TracingOptions {
    /// Load format + optional OTLP endpoint from the environment.
    ///
    /// - `ROUTER_LOG_FORMAT` / `RUST_LOG_FORMAT`: `json` (default) or `text`
    /// - `ROUTER_OTLP_ENDPOINT` or `OTEL_EXPORTER_OTLP_ENDPOINT`: enable OTLP toggle
    #[must_use]
    pub fn from_env() -> Self {
        let format = env::var("ROUTER_LOG_FORMAT")
            .or_else(|_| env::var("RUST_LOG_FORMAT"))
            .map(|v| LogFormat::parse(&v))
            .unwrap_or(LogFormat::Json);
        Self {
            format,
            otlp_endpoint: otlp_endpoint_from_env(),
        }
    }
}

/// Read the optional OTLP collector endpoint from the environment.
#[must_use]
pub fn otlp_endpoint_from_env() -> Option<String> {
    env::var("ROUTER_OTLP_ENDPOINT")
        .or_else(|_| env::var("OTEL_EXPORTER_OTLP_ENDPOINT"))
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// Install a default tracing subscriber from env (`RUST_LOG`, log format, OTLP toggle).
///
/// # Errors
/// Returns an error if the global subscriber has already been set.
pub fn init_tracing() -> anyhow::Result<()> {
    init_tracing_with(TracingOptions::from_env())
}

/// Install a tracing subscriber with explicit options.
///
/// When [`TracingOptions::otlp_endpoint`] is set, the subscriber still installs
/// local JSON/text logs and records that OTLP export was requested. A full OTLP
/// pipeline can be layered by `router-bin` without changing call sites; this
/// helper never logs secrets or prompt bodies.
///
/// # Errors
/// Returns an error if the global subscriber has already been set.
pub fn init_tracing_with(options: TracingOptions) -> anyhow::Result<()> {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));

    match options.format {
        LogFormat::Json => {
            fmt()
                .json()
                .with_env_filter(filter)
                .with_target(false)
                .with_current_span(true)
                .with_span_list(false)
                .try_init()
                .map_err(|err| anyhow::anyhow!("failed to install tracing subscriber: {err}"))?;
        }
        LogFormat::Text => {
            fmt()
                .with_env_filter(filter)
                .with_target(false)
                .try_init()
                .map_err(|err| anyhow::anyhow!("failed to install tracing subscriber: {err}"))?;
        }
    }

    if let Some(endpoint) = options.otlp_endpoint.as_deref() {
        // Endpoint value is an operator-configured URL, not a secret — safe to log.
        // Full OTLP exporter wiring remains optional; the env toggle is honored here.
        tracing::info!(
            otlp.endpoint = %endpoint,
            otlp.enabled = true,
            "OTLP export requested via env (local logs active; attach exporter when configured)"
        );
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_format_defaults_to_json() {
        assert_eq!(LogFormat::parse("json"), LogFormat::Json);
        assert_eq!(LogFormat::parse("JSON"), LogFormat::Json);
        assert_eq!(LogFormat::parse("text"), LogFormat::Text);
        assert_eq!(LogFormat::parse("pretty"), LogFormat::Text);
        assert_eq!(LogFormat::parse("nope"), LogFormat::Json);
    }

    #[test]
    fn tracing_options_struct_holds_otlp_toggle() {
        let opts = TracingOptions {
            format: LogFormat::Text,
            otlp_endpoint: Some("http://localhost:4317".into()),
        };
        assert_eq!(opts.format, LogFormat::Text);
        assert_eq!(opts.otlp_endpoint.as_deref(), Some("http://localhost:4317"));
    }
}
