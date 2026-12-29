//! Domain types and routing strategy surface for the Weave Router.

pub mod candidates;
pub mod catalog;
pub mod catalog_force_only;
pub mod catalog_open_roster;
pub mod catalog_qwen;
pub mod concentrate_bindings;
pub mod contract;
pub mod distribution;
pub mod effort;
pub mod eligibility;
pub mod error;
pub mod force_model_aliases;
pub mod ids;
pub mod invalidation;
pub mod model_passthrough;
pub mod model_spec;
pub mod money;
pub mod pin_state;
pub mod provider_policy;
pub mod routing_smt;
pub mod session_pin;
pub mod session_pin_machine;
pub mod strategy;
pub mod types;

pub use candidates::{filter_candidates, CandidateViolation, Candidates, FilterRequest};
pub use catalog::{
    add_cost_micros, binding_for, check_eligibility, permitted_by, resolve_binding,
    routable_bindings, usd_to_micros, Capabilities, Catalog, LongContextPricing, Model, Pricing,
    ProviderBinding, Source, StaticCatalog, Tier,
};
pub use concentrate_bindings::{
    with_concentrate_bindings, MODEL_MIMO_V26_PRO, PROVIDER_CONCENTRATE,
};
pub use distribution::{DistributionPoint, ModelShare};
pub use effort::{canonicalize_effort, effort_rank, higher_effort, is_valid_effort};
pub use eligibility::{Boundary, ModelIneligible, Product, PRODUCT_MAX_SUBSCRIPTION};
pub use error::{CoreError, RouteError};
pub use force_model_aliases::resolve_force_model_alias;
pub use ids::{ModelId, ProviderId};
pub use invalidation::{InvalidationBus, NoopInvalidationBus};
pub use model_passthrough::{is_automatic_routing_model, resolve_force_model_id};
pub use model_spec::{
    lookup as lookup_model_spec, strip_date_suffix, ModelCapability, ModelSpec,
    ReasoningCapabilities,
};
pub use money::UsdMicros;
pub use pin_state::{classify_pin, ClassifiedPin, Expired, ExpiredPin, Fresh, FreshPin, PinPhase};
pub use provider_policy::ProviderPolicy;
pub use routing_smt::{
    check_catalog_satisfiable, emit_routing_smtlib, emit_unsat_fixture_smtlib, model_covers_class,
    routable_providers, RequestClass, SatResult, UnsatClass,
};
pub use session_pin::{
    MemorySessionPinStore, NewSessionPin, SessionPin, SessionPinStore, DEFAULT_PIN_TTL,
    SESSION_KEY_LEN,
};
pub use session_pin_machine::{SessionPinMachine, SessionPinPc, SessionPinStep};
pub use strategy::{RouteCtx, Strategy};
pub use types::{Decision, EscalationDecision, Request, RoutingMetadata};
