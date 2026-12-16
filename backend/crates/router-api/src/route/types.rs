//! HTTP types and shared routing services for `/v1/route`.

use std::sync::Arc;

use axum::http::header::HeaderName;
use router_core::{Decision, RouteCtx, RoutingMetadata, StaticCatalog, Strategy};
use router_hmm::{HmmStrategy, StubStrategy, DEFAULT_BASELINE_MODEL};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Response header carrying the selected model id.
pub const X_ROUTER_MODEL: HeaderName = HeaderName::from_static("x-router-model");

/// Optional strategy override header.
pub const X_ROUTER_STRATEGY: HeaderName = HeaderName::from_static("x-router-strategy");

/// Shared routing stack held in [`crate::health::AppState`].
#[derive(Clone)]
pub struct RouteServices {
    pub route_ctx: RouteCtx,
    pub stub: Arc<StubStrategy>,
    pub hmm: Arc<dyn Strategy>,
    pub default_strategy: String,
    pub available_strategies: Vec<String>,
}

impl Default for RouteServices {
    fn default() -> Self {
        Self::with_baseline(DEFAULT_BASELINE_MODEL, "stub")
    }
}

impl RouteServices {
    /// Build in-process stub + HMM(stub-classifier) strategies over [`StaticCatalog`].
    pub fn with_baseline(
        baseline_model: impl Into<String>,
        default_strategy: impl Into<String>,
    ) -> Self {
        let baseline = baseline_model.into();
        let catalog = Arc::new(StaticCatalog);
        let stub = Arc::new(StubStrategy::new(baseline));
        let hmm: Arc<dyn Strategy> = Arc::new(HmmStrategy::with_defaults(Arc::new(
            router_classifier::StubClassifier,
        )));
        Self {
            route_ctx: RouteCtx::new(catalog),
            stub,
            hmm,
            default_strategy: default_strategy.into(),
            available_strategies: vec!["stub".into(), "hmm".into()],
        }
    }
}

impl std::fmt::Debug for RouteServices {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RouteServices")
            .field("default_strategy", &self.default_strategy)
            .field("available_strategies", &self.available_strategies)
            .field("baseline", &self.stub.baseline_model())
            .finish()
    }
}

/// JSON body for `POST /v1/route`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct RouteHttpRequest {
    /// Anthropic/OpenAI-style messages (text content extracted for classify prompt).
    #[serde(default)]
    pub messages: Option<Vec<Value>>,
    /// Free-form prompt when messages are absent.
    #[serde(default)]
    pub prompt: Option<String>,
    /// Optional client session id (preview path does not pin).
    #[serde(default)]
    pub session_id: Option<String>,
    /// Force a specific catalog model id.
    #[serde(default)]
    pub force_model: Option<String>,
    /// Strategy name (`stub` | `hmm`). Falls back to process default / header.
    #[serde(default)]
    pub strategy: Option<String>,
    /// Tool definitions; presence sets `has_tools`.
    #[serde(default)]
    pub tools: Option<Vec<Value>>,
    /// Soft/hard model exclusions applied before strategy selection.
    #[serde(default)]
    pub excluded_models: Option<Vec<String>>,
    /// Preferred upstream provider binding.
    #[serde(default)]
    pub preferred_provider: Option<String>,
    /// Capability hints (`images`, `tools`, …).
    #[serde(default)]
    pub capabilities: Option<Vec<String>>,
    /// Caller-requested model; non-auto values become `force_model` when unset.
    #[serde(default)]
    pub model: Option<String>,
}

/// JSON body returned by `POST /v1/route`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RouteHttpResponse {
    pub provider: String,
    pub model: String,
    pub effort: String,
    pub reason: String,
    pub route_latency_ms: u64,
    pub metadata: Option<RoutingMetadata>,
}

impl From<(Decision, u64)> for RouteHttpResponse {
    fn from((decision, route_latency_ms): (Decision, u64)) -> Self {
        Self {
            provider: decision.provider.into_inner(),
            model: decision.model.into_inner(),
            effort: decision.effort,
            reason: decision.reason,
            route_latency_ms,
            metadata: decision.metadata,
        }
    }
}

/// Strategies listing for `GET /v1/route/strategies`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StrategiesResponse {
    pub default: String,
    pub strategies: Vec<String>,
}
