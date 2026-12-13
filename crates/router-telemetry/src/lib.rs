//! Process-wide tracing initialization.

use tracing_subscriber::{fmt, EnvFilter};

/// Install a default tracing subscriber from `RUST_LOG` (fallback: `info`).
///
/// # Errors
/// Returns an error if the global subscriber has already been set.
pub fn init_tracing() -> anyhow::Result<()> {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));

    fmt()
        .with_env_filter(filter)
        .with_target(false)
        .try_init()
        .map_err(|err| anyhow::anyhow!("failed to install tracing subscriber: {err}"))?;

    Ok(())
}
