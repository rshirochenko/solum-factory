//! Process-wide `tracing` subscriber helpers for the native Axum router.
//!
//! Emits JSON (default) or text logs to stdout with the same field names as the
//! Worker console layer ([`crate::fields`]). Cloudflare Workers Observability
//! is the log backend — no OpenTelemetry / OTLP / Prometheus exporters.
//!
//! Hard rule: never attach fields that contain secrets, API keys, or prompt /
//! completion bodies. Prefer identifiers (`request_id`) and numeric metrics
//! (`latency_ms`).

use std::env;

use tracing_subscriber::{fmt, EnvFilter};

/// Log encoding for the local subscriber.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogFormat {
    /// Structured JSON lines (default; Workers Observability-compatible fields).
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
}

impl TracingOptions {
    /// Load log format from the environment.
    ///
    /// - `ROUTER_LOG_FORMAT` / `RUST_LOG_FORMAT`: `json` (default) or `text`
    #[must_use]
    pub fn from_env() -> Self {
        let format = env::var("ROUTER_LOG_FORMAT")
            .or_else(|_| env::var("RUST_LOG_FORMAT"))
            .map(|v| LogFormat::parse(&v))
            .unwrap_or(LogFormat::Json);
        Self { format }
    }
}

/// Install a default tracing subscriber from env (`RUST_LOG`, log format).
///
/// # Errors
/// Returns an error if the global subscriber has already been set.
pub fn init_tracing() -> anyhow::Result<()> {
    init_tracing_with(TracingOptions::from_env())
}

/// Install a tracing subscriber with explicit options (JSON or text to stdout).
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
    fn tracing_options_hold_format_only() {
        let opts = TracingOptions {
            format: LogFormat::Text,
        };
        assert_eq!(opts.format, LogFormat::Text);
    }
}
