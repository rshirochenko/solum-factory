//! Domain types and routing strategy surface for the Weave Router.

pub mod error;
pub mod invalidation;
pub mod types;

pub use error::CoreError;
pub use invalidation::{InvalidationBus, NoopInvalidationBus};
pub use types::{Candidates, Decision, Request, RoutingMetadata};
