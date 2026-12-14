//! Domain types and routing strategy surface for the Weave Router.

pub mod candidates;
pub mod catalog;
pub mod error;
pub mod ids;
pub mod invalidation;
pub mod money;
pub mod pin_state;
pub mod session_pin;
pub mod strategy;
pub mod types;

pub use candidates::{filter_candidates, CandidateViolation, Candidates, FilterRequest};
pub use catalog::{
    add_cost_micros, usd_to_micros, Capabilities, Catalog, Model, Pricing, ProviderBinding, Source,
    StaticCatalog, Tier,
};
pub use error::{CoreError, RouteError};
pub use ids::{ModelId, ProviderId};
pub use invalidation::{InvalidationBus, NoopInvalidationBus};
pub use money::UsdMicros;
pub use pin_state::{classify_pin, ClassifiedPin, Expired, ExpiredPin, Fresh, FreshPin, PinPhase};
pub use session_pin::{
    MemorySessionPinStore, NewSessionPin, SessionPin, SessionPinStore, DEFAULT_PIN_TTL,
    SESSION_KEY_LEN,
};
pub use strategy::{RouteCtx, Strategy};
pub use types::{Decision, Request, RoutingMetadata};
