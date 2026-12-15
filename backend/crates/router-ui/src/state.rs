//! Shared state for the admin API + `/ui` router.

use std::sync::Arc;

use router_analytics::{AnalyticsEmitter, NoopEmitter, PostHogUiConfig};
use router_auth::{AdminAuth, Encryptor};
use router_core::{Catalog, StaticCatalog};
use router_hmm::{roster_from_catalog, Roster};
use serde::{Deserialize, Serialize};

use crate::store::AdminStore;
use crate::usage::{EmptyUsageStore, UsageStore};

/// Snapshot returned by `GET /admin/v1/status`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StatusResponse {
    pub healthy: bool,
    pub strategy: String,
    pub providers: Vec<String>,
    pub catalog: CatalogSummary,
}

/// Compact catalog summary for the dashboard.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CatalogSummary {
    pub model_count: usize,
    pub model_ids: Vec<String>,
    pub providers: Vec<String>,
}

impl CatalogSummary {
    pub fn from_catalog(catalog: &dyn Catalog) -> Self {
        let models = catalog.models();
        let mut providers: Vec<String> = models
            .iter()
            .flat_map(|m| m.providers.iter().map(|b| b.provider.clone().into_inner()))
            .collect();
        providers.sort();
        providers.dedup();
        Self {
            model_count: models.len(),
            model_ids: catalog.model_ids(),
            providers,
        }
    }
}

/// Process state shared by `/admin/v1/*` and `/ui`.
#[derive(Clone)]
pub struct AdminUiState {
    pub admin_auth: AdminAuth,
    pub encryptor: Arc<dyn Encryptor>,
    pub store: Arc<dyn AdminStore>,
    pub usage: Arc<dyn UsageStore>,
    /// When true, session cookies include the `Secure` attribute.
    pub cookie_secure: bool,
    pub active_strategy: String,
    pub configured_providers: Vec<String>,
    pub catalog_summary: CatalogSummary,
    /// Live catalog used by routing-distribution projection.
    pub catalog: Arc<dyn Catalog>,
    /// In-process HMM roster for distribution preview.
    pub distribution_roster: Arc<Roster>,
    /// Installation external id used as BYOK encryption AAD.
    pub installation_external_id: String,
    /// Cloudflare Web Analytics token; beacon omitted when `None`.
    pub cf_web_analytics_token: Option<String>,
    /// Browser PostHog snippet config (None → no script tag).
    pub posthog: Option<PostHogUiConfig>,
    /// Server-side analytics emitter for admin actions.
    pub analytics: Arc<dyn AnalyticsEmitter>,
}

impl AdminUiState {
    /// Build a self-contained in-memory state for tests / local smoke.
    pub fn for_tests(
        password: &str,
        encryptor: Arc<dyn Encryptor>,
    ) -> Result<Self, router_auth::AuthError> {
        use crate::store::MemoryAdminStore;
        use router_auth::ADMIN_INSTALLATION_EXTERNAL_ID;

        let catalog = StaticCatalog;
        let roster = roster_from_catalog(&catalog);
        Ok(Self {
            admin_auth: AdminAuth::new(password)?,
            encryptor,
            store: Arc::new(MemoryAdminStore::new()),
            usage: Arc::new(EmptyUsageStore),
            cookie_secure: false,
            active_strategy: "stub".into(),
            configured_providers: vec!["openai".into(), "anthropic".into()],
            catalog_summary: CatalogSummary::from_catalog(&catalog),
            catalog: Arc::new(catalog),
            distribution_roster: Arc::new(roster),
            installation_external_id: ADMIN_INSTALLATION_EXTERNAL_ID.into(),
            cf_web_analytics_token: None,
            posthog: None,
            analytics: Arc::new(NoopEmitter),
        })
    }

    pub fn status(&self) -> StatusResponse {
        StatusResponse {
            healthy: true,
            strategy: self.active_strategy.clone(),
            providers: self.configured_providers.clone(),
            catalog: self.catalog_summary.clone(),
        }
    }
}
