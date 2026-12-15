//! Model catalog: metadata, provider bindings, costs, and capability flags.

mod binding;
mod model;
mod pricing;
mod roster;

#[cfg(kani)]
mod kani_proofs;
#[cfg(test)]
mod tests;

pub use binding::{binding_for, resolve_binding, routable_bindings, ProviderBinding};
pub use model::{
    check_eligibility, permitted_by, Capabilities, Catalog, Model, Source, StaticCatalog, Tier,
};
pub use pricing::{add_cost_micros, usd_to_micros, LongContextPricing, Pricing};

// Re-import for `catalog::tests` (`use super::*`) so `append_models` stays in scope
// after the split without changing test bodies.
#[cfg(test)]
#[allow(unused_imports)]
use roster::append_models;
