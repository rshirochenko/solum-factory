//! Cloudflare Workers Free entrypoint for Solum Weave Router.
//!
//! Pure routing logic is shared with the Axum binary via `router-core`,
//! `router-classifier`, `router-hmm`, `router-translate`, and `router-sse`.
//! The Worker HTTP surface lives behind `cfg(target_arch = "wasm32")` so
//! native `cargo test --workspace` / `cargo clippy --workspace` stay green.

pub mod access;
pub mod analytics_event;
pub mod d1_store;
pub mod obs_log;
pub mod posthog;
pub mod rate_limit;
pub mod route;
pub mod sse_util;
pub mod translate_util;
pub mod ui;

pub use access::{
    requires_access, AccessConfig, AccessError, AccessIdentity, Jwks, ACCESS_JWT_HEADER, VAR_AUD,
    VAR_TEAM_DOMAIN,
};
pub use analytics_event::{
    AnalyticsEngineFields, RouterUsageEvent, UsageMeta, ANALYTICS_BINDING, ANALYTICS_DATASET,
};
pub use sse_util::{done_frame, keepalive_comment, looks_like_sse};
pub use translate_util::{parse_anthropic_messages, parse_openai_chat};

#[cfg(target_arch = "wasm32")]
mod env;
#[cfg(target_arch = "wasm32")]
mod observability;
#[cfg(target_arch = "wasm32")]
mod telemetry;
#[cfg(target_arch = "wasm32")]
mod worker_main;
