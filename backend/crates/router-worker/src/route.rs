//! Decision-only routing helpers reused by the Worker.

use std::sync::Arc;
use std::time::Duration;

use router_classifier::{ClassifyRequest, StubClassifier};
use router_core::{
    filter_candidates, Candidates, Decision, FilterRequest, Request as RouteRequest, RouteCtx,
    StaticCatalog, Strategy,
};
use router_hmm::{
    ClassifierFailureMode, HmmConfig, HmmStrategy, StubStrategy, DEFAULT_BASELINE_MODEL,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Timing mark for `route_latency_ms`.
///
/// `std::time::Instant::now()` panics on `wasm32-unknown-unknown` (Cloudflare
/// Workers), which surfaces as CF error 1101. Use `worker::Date` on wasm.
#[derive(Clone, Copy, Debug)]
struct RouteClock {
    #[cfg(target_arch = "wasm32")]
    start_ms: u64,
    #[cfg(not(target_arch = "wasm32"))]
    start: std::time::Instant,
}

impl RouteClock {
    fn start() -> Self {
        #[cfg(target_arch = "wasm32")]
        {
            Self {
                start_ms: worker::Date::now().as_millis(),
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            Self {
                start: std::time::Instant::now(),
            }
        }
    }

    fn elapsed_ms(self) -> u64 {
        #[cfg(target_arch = "wasm32")]
        {
            worker::Date::now()
                .as_millis()
                .saturating_sub(self.start_ms)
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.start.elapsed().as_millis() as u64
        }
    }
}

/// JSON body for `POST /v1/route` (Worker + smoke).
#[derive(Debug, Clone, Default, Deserialize)]
pub struct RouteBody {
    #[serde(default)]
    pub messages: Option<Vec<Value>>,
    #[serde(default)]
    pub prompt: Option<String>,
    #[serde(default)]
    pub force_model: Option<String>,
    #[serde(default)]
    pub strategy: Option<String>,
    #[serde(default)]
    pub tools: Option<Vec<Value>>,
    #[serde(default)]
    pub excluded_models: Option<Vec<String>>,
    #[serde(default)]
    pub preferred_provider: Option<String>,
    #[serde(default)]
    pub capabilities: Option<Vec<String>>,
    #[serde(default)]
    pub model: Option<String>,
}

/// JSON decision response.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RouteResponse {
    pub provider: String,
    pub model: String,
    pub effort: String,
    pub reason: String,
    pub route_latency_ms: u64,
    pub metadata: Option<router_core::RoutingMetadata>,
}

/// In-process stub + HMM strategies for the Worker.
#[derive(Clone)]
pub struct WorkerRouting {
    pub route_ctx: RouteCtx,
    pub stub: Arc<StubStrategy>,
    pub hmm: Arc<HmmStrategy<StubClassifier>>,
    pub default_strategy: String,
}

impl Default for WorkerRouting {
    fn default() -> Self {
        Self::new(DEFAULT_BASELINE_MODEL, "stub")
    }
}

impl WorkerRouting {
    pub fn new(baseline: impl Into<String>, default_strategy: impl Into<String>) -> Self {
        let baseline = baseline.into();
        let catalog = Arc::new(StaticCatalog);
        let stub = Arc::new(StubStrategy::new(baseline.clone()));
        // Zero timeout: skip tokio::time::timeout (unavailable / awkward on wasm).
        let hmm = Arc::new(HmmStrategy::new(
            Arc::new(StubClassifier),
            HmmConfig {
                failure_mode: ClassifierFailureMode::PinOrBaseline,
                baseline_model: Some(baseline),
                quality_bias: 0.70,
                classifier_timeout: Duration::ZERO,
            },
        ));
        Self {
            route_ctx: RouteCtx::new(catalog),
            stub,
            hmm,
            default_strategy: default_strategy.into(),
        }
    }

    pub async fn route(
        &self,
        body: &RouteBody,
        strategy_override: Option<&str>,
    ) -> Result<RouteResponse, String> {
        self.route_with_client(body, strategy_override, None, false, false)
            .await
    }

    /// Route with Codex / client passthrough flags (mirrors `router-api` headers).
    pub async fn route_with_client(
        &self,
        body: &RouteBody,
        strategy_override: Option<&str>,
        client_app: Option<&str>,
        model_passthrough: bool,
        catalog_header: bool,
    ) -> Result<RouteResponse, String> {
        let started = RouteClock::start();
        let strategy_name = strategy_override
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_lowercase())
            .or_else(|| {
                body.strategy
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_ascii_lowercase())
            })
            .unwrap_or_else(|| self.default_strategy.to_ascii_lowercase());

        let domain_req = build_domain_request(
            body,
            self.route_ctx.catalog.as_ref(),
            client_app,
            model_passthrough,
            catalog_header,
        );
        let decision = match strategy_name.as_str() {
            "stub" | "baseline" => self
                .stub
                .route(&self.route_ctx, domain_req)
                .await
                .map_err(|e| e.to_string())?,
            "hmm" | "hmm_stub" | "stub_hmm" => {
                let classify = classify_from_body(body);
                self.hmm
                    .route_with_classify(&self.route_ctx, domain_req, classify)
                    .await
                    .map_err(|e| e.to_string())?
            }
            other => return Err(format!("unknown strategy '{other}'; available: stub, hmm")),
        };

        Ok(RouteResponse::from((decision, started.elapsed_ms())))
    }
}

impl From<(Decision, u64)> for RouteResponse {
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

fn classify_from_body(body: &RouteBody) -> ClassifyRequest {
    let prompt = body
        .prompt
        .clone()
        .or_else(|| extract_prompt(body.messages.as_deref()))
        .unwrap_or_default();
    let message_count = body
        .messages
        .as_ref()
        .map(|m| m.len() as u32)
        .unwrap_or(1)
        .max(1);
    let tool_count = body.tools.as_ref().map(|t| t.len() as u32).unwrap_or(0);
    let has_images = body
        .capabilities
        .as_ref()
        .is_some_and(|caps| caps.iter().any(|c| c.eq_ignore_ascii_case("images")))
        || messages_have_images(body.messages.as_deref());
    ClassifyRequest {
        prompt,
        message_count,
        tool_count,
        has_images,
    }
}

fn extract_prompt(messages: Option<&[Value]>) -> Option<String> {
    let messages = messages?;
    let mut parts = Vec::new();
    for msg in messages {
        match msg.get("content") {
            Some(Value::String(s)) => parts.push(s.clone()),
            Some(Value::Array(arr)) => {
                for part in arr {
                    if let Some(text) = part.get("text").and_then(|t| t.as_str()) {
                        parts.push(text.to_string());
                    }
                }
            }
            _ => {}
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("\n"))
    }
}

fn build_domain_request(
    body: &RouteBody,
    catalog: &dyn router_core::Catalog,
    client_app: Option<&str>,
    model_passthrough: bool,
    catalog_header: bool,
) -> RouteRequest {
    let require_tools = body.tools.as_ref().is_some_and(|tools| !tools.is_empty())
        || body
            .capabilities
            .as_ref()
            .is_some_and(|caps| caps.iter().any(|c| c.eq_ignore_ascii_case("tools")));
    let require_images = body
        .capabilities
        .as_ref()
        .is_some_and(|caps| caps.iter().any(|c| c.eq_ignore_ascii_case("images")))
        || messages_have_images(body.messages.as_deref());

    let excluded = body.excluded_models.clone().unwrap_or_default();
    let mut candidates = filter_candidates(
        catalog,
        &FilterRequest {
            installation_excluded_models: excluded,
            preferred_provider: body.preferred_provider.clone(),
            require_images,
            require_tools,
            ..FilterRequest::default()
        },
    );

    if candidates.models.is_empty() {
        candidates = Candidates {
            models: catalog.model_ids(),
            ..Candidates::default()
        };
    }

    let force_model = router_core::resolve_force_model_id(
        body.force_model.as_deref(),
        body.model.as_deref(),
        client_app,
        model_passthrough,
        catalog_header,
    );

    RouteRequest {
        candidates,
        force_model: force_model.map(Into::into),
        has_tools: require_tools,
        has_images: require_images,
        skip_session_pin: true,
        preferred_provider: body.preferred_provider.clone().map(Into::into),
        session_pin: None,
    }
}

fn messages_have_images(messages: Option<&[Value]>) -> bool {
    let Some(messages) = messages else {
        return false;
    };
    messages.iter().any(|msg| match msg.get("content") {
        Some(Value::Array(parts)) => parts.iter().any(|part| {
            part.get("type")
                .and_then(|t| t.as_str())
                .is_some_and(|t| t.contains("image"))
        }),
        _ => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn stub_route_returns_baseline() {
        let routing = WorkerRouting::default();
        let body = RouteBody {
            prompt: Some("hello".into()),
            ..Default::default()
        };
        let resp = routing.route(&body, Some("stub")).await.expect("route");
        assert!(!resp.model.is_empty());
        assert!(
            resp.reason.contains("baseline") || resp.reason.contains("stub"),
            "unexpected reason: {}",
            resp.reason
        );
    }

    #[tokio::test]
    async fn hmm_route_with_zero_timeout_works() {
        let routing = WorkerRouting::default();
        let body = RouteBody {
            prompt: Some("write a rust function".into()),
            strategy: Some("hmm".into()),
            ..Default::default()
        };
        let resp = routing.route(&body, None).await.expect("route");
        assert!(!resp.model.is_empty());
    }

    #[tokio::test]
    async fn unknown_strategy_is_rejected() {
        let routing = WorkerRouting::default();
        let body = RouteBody {
            prompt: Some("x".into()),
            ..Default::default()
        };
        let err = routing
            .route(&body, Some("not-a-real-strategy"))
            .await
            .expect_err("unknown strategy");
        assert!(err.starts_with("unknown strategy"), "unexpected err: {err}");
    }
}
