//! PostHog product analytics for the Weave Router.
//!
//! Off by default (`POSTHOG_API_KEY` unset or `POSTHOG_DISABLED=true`).
//! Never logs prompts, completions, or raw API keys. Capture failures are
//! warn-logged only — they must not fail or slow requests.
//!
//! Event schema lives in [`events`] so names/properties cannot drift.

#![forbid(unsafe_code)]

pub mod batch;
pub mod config;
pub mod events;
pub mod identity;
pub mod ui_snippet;

#[cfg(not(target_arch = "wasm32"))]
pub mod client;

pub use batch::{build_batch_body, build_capture_body, BatchEvent, CAPTURE_PATH};
pub use config::{PostHogConfig, DEFAULT_POSTHOG_HOST};
pub use events::{
    status_class, AnalyticsEvent, ApiKeyCreatedProps, BudgetExceededProps, EventName,
    FailoverTriggeredProps, RequestCompletedProps,
};
pub use identity::{hash_distinct_id, redact_secrets, ANONYMOUS_DISTINCT_ID};
pub use ui_snippet::{inject_posthog_snippet, posthog_snippet, PostHogUiConfig};

#[cfg(not(target_arch = "wasm32"))]
pub use client::{
    emitter_from_config, AnalyticsEmitter, NoopEmitter, PostHogClient, QueuedEmitter,
};
