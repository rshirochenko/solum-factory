//! Provider bindings and resolution helpers.

use serde::{Deserialize, Serialize};

use crate::ids::ProviderId;

use super::model::{Catalog, Model};
use super::pricing::Pricing;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProviderBinding {
    pub provider: ProviderId,
    pub upstream_id: Option<String>,
    pub price: Pricing,
    pub context_window: Option<u32>,
    pub max_images_per_request: Option<u32>,
    pub force_model_only: bool,
    pub subscription_overflow_only: bool,
}

impl ProviderBinding {
    pub fn primary(provider: impl Into<ProviderId>, price: Pricing) -> Self {
        Self {
            provider: provider.into(),
            upstream_id: None,
            price,
            context_window: None,
            max_images_per_request: None,
            force_model_only: false,
            subscription_overflow_only: false,
        }
    }

    pub fn with_upstream(mut self, upstream_id: impl Into<String>) -> Self {
        self.upstream_id = Some(upstream_id.into());
        self
    }

    pub fn with_max_images(mut self, max_images: u32) -> Self {
        self.max_images_per_request = Some(max_images);
        self
    }
}

/// Routable (non-force-only, non-overflow) bindings in catalog order.
pub fn routable_bindings(model: &Model) -> impl Iterator<Item = &ProviderBinding> {
    model
        .providers
        .iter()
        .filter(|b| !b.subscription_overflow_only && !b.force_model_only)
}

/// First routable binding whose provider is in `available`.
pub fn resolve_binding<'a>(
    model_id: &str,
    catalog: &'a dyn Catalog,
    available: &std::collections::HashSet<String>,
) -> Option<&'a ProviderBinding> {
    let model = catalog.by_id(model_id)?;
    routable_bindings(model).find(|b| available.contains(b.provider.as_str()))
}

/// Binding for an exact `(model, provider)` pair (includes force-only).
pub fn binding_for<'a>(
    model_id: &str,
    provider: &str,
    catalog: &'a dyn Catalog,
) -> Option<&'a ProviderBinding> {
    let model = catalog.by_id(model_id)?;
    model.providers.iter().find(|b| b.provider == provider)
}
