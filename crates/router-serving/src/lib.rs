//! Serving-layer turn loop and dispatch orchestration (scaffold).

pub mod error;

pub use error::ServingError;
pub use router_core::{InvalidationBus, NoopInvalidationBus};
