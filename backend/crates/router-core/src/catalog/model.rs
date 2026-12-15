//! Catalog model types, trait, eligibility helpers, and StaticCatalog.

use serde::{Deserialize, Serialize};

use super::binding::ProviderBinding;
use super::roster::{self_hosted_index, self_hosted_models};

/// Closed vs open-source catalog provenance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    #[default]
    Unknown,
    ClosedSource,
    OpenSource,
}

/// Soft quality / cost tier used by escalation and HMM.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    #[default]
    Unknown,
    Low,
    Mid,
    High,
}

/// Capability flags used by candidate filtering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Capabilities {
    pub supports_images: bool,
    pub supports_tools: bool,
    pub requires_signed_tool_history: bool,
    pub force_model_only: bool,
}

/// One catalog model entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Model {
    pub id: String,
    pub source: Source,
    pub tier: Tier,
    pub context_window: u32,
    pub max_output_tokens: Option<u32>,
    pub capabilities: Capabilities,
    pub providers: Vec<ProviderBinding>,
}

impl Model {
    /// Bindings usable for automatic routing (skips force-only / overflow-only).
    pub fn routable_bindings(&self) -> impl Iterator<Item = &ProviderBinding> {
        self.providers
            .iter()
            .filter(|b| !b.subscription_overflow_only && !b.force_model_only)
    }

    /// First non-overflow, non-force-only binding (catalog order).
    pub fn primary_binding(&self) -> Option<&ProviderBinding> {
        self.routable_bindings().next()
    }

    /// Binding preferring `preferred_provider` when present and routable.
    pub fn binding_preferring(&self, preferred_provider: Option<&str>) -> Option<&ProviderBinding> {
        let routable: Vec<_> = self
            .providers
            .iter()
            .filter(|b| !b.subscription_overflow_only && !b.force_model_only)
            .collect();
        if routable.is_empty() {
            return None;
        }
        if let Some(preferred) = preferred_provider.filter(|p| !p.is_empty()) {
            if let Some(hit) = routable.iter().find(|b| b.provider == preferred) {
                return Some(*hit);
            }
        }
        routable.into_iter().next()
    }

    pub fn context_window_for(&self, provider: Option<&str>) -> u32 {
        if let Some(provider) = provider {
            if let Some(binding) = self.providers.iter().find(|b| b.provider == provider) {
                if let Some(window) = binding.context_window {
                    return window;
                }
            }
        }
        self.context_window
    }
}

/// Read-only catalog port (static table today; DB/remote later).
pub trait Catalog: Send + Sync {
    fn models(&self) -> &[Model];

    fn by_id(&self, id: &str) -> Option<&Model> {
        self.models().iter().find(|m| m.id == id)
    }

    fn model_ids(&self) -> Vec<String> {
        self.models().iter().map(|m| m.id.clone()).collect()
    }
}

/// Whether `id` is permitted by `boundary` (unrestricted always passes).
pub fn permitted_by(
    catalog: &dyn Catalog,
    boundary: &crate::eligibility::Boundary,
    id: &str,
) -> bool {
    if !boundary.restricts() {
        return true;
    }
    match catalog.by_id(id) {
        Some(model) => boundary.permits_source(model.source),
        None => false,
    }
}

/// Upstream `catalog.CheckEligibility` — error when the boundary refuses `id`.
pub fn check_eligibility(
    catalog: &dyn Catalog,
    boundary: &crate::eligibility::Boundary,
    id: &str,
) -> Result<(), crate::eligibility::ModelIneligible> {
    if permitted_by(catalog, boundary, id) {
        Ok(())
    } else {
        Err(crate::eligibility::ModelIneligible)
    }
}

/// In-process Anthropic + OpenAI self-hosted subset.
#[derive(Debug, Default, Clone, Copy)]
pub struct StaticCatalog;

impl Catalog for StaticCatalog {
    fn models(&self) -> &[Model] {
        self_hosted_models()
    }

    fn by_id(&self, id: &str) -> Option<&Model> {
        self_hosted_index().get(id).copied()
    }
}
