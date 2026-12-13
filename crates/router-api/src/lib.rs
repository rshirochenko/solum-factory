//! Axum HTTP route modules for the Weave Router.

pub mod health;
pub mod router;

pub use health::{HealthResponse, LiveResponse};
pub use router::app_router;
