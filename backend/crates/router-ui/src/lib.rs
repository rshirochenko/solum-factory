//! Self-hosted Admin API subset + pure-Rust `/ui` dashboard.
//!
//! Serves `/admin/v1/*` JSON handlers and Askama-free embedded HTML/CSS under
//! `/ui` with **zero Node.js / npm / Vite**. Compose into the process router via
//! [`admin_ui_router`].

pub mod api;
pub mod beacon;
pub mod error;
pub mod session;
pub mod state;
pub mod store;
pub mod ui;
pub mod usage;

pub use beacon::inject_web_analytics_beacon;
pub use error::UiError;
pub use state::{AdminUiState, CatalogSummary, StatusResponse};
pub use store::{AdminStore, ApiKeyView, ByokRecord, ByokView, CreatedApiKey, MemoryAdminStore};
pub use usage::{EmptyUsageStore, PostgresUsageStore, UsageStore};

use axum::Router;

/// Composable Axum router mounting `/admin/v1/*` and `/ui`.
pub fn admin_ui_router(state: AdminUiState) -> Router {
    Router::new()
        .merge(api::admin_api_router())
        .merge(ui::ui_router())
        .with_state(state)
}

#[cfg(test)]
mod tests;
