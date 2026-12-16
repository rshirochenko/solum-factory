//! Strategy resolution and domain-request building for `/v1/route`.

use axum::http::HeaderMap;
use router_core::{
    filter_candidates, Candidates, FilterRequest, Request as RouteRequest, Strategy,
};
use serde_json::Value;

use super::error::RouteApiError;
use super::types::{RouteHttpRequest, RouteServices, X_ROUTER_STRATEGY};

pub(crate) fn resolve_strategy_name(
    body: &RouteHttpRequest,
    headers: &HeaderMap,
    default: &str,
) -> String {
    if let Some(name) = body
        .strategy
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return name.to_ascii_lowercase();
    }
    if let Some(value) = headers.get(&X_ROUTER_STRATEGY) {
        if let Ok(raw) = value.to_str() {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                return trimmed.to_ascii_lowercase();
            }
        }
    }
    default.to_ascii_lowercase()
}

pub(crate) fn select_strategy<'a>(
    routing: &'a RouteServices,
    name: &str,
) -> Result<&'a dyn Strategy, RouteApiError> {
    match name {
        "stub" | "baseline" => Ok(routing.stub.as_ref()),
        "hmm" | "hmm_stub" | "stub_hmm" => Ok(routing.hmm.as_ref()),
        other => Err(RouteApiError::BadRequest(format!(
            "unknown strategy '{other}'; available: {}",
            routing.available_strategies.join(", ")
        ))),
    }
}

pub(crate) fn build_domain_request(
    body: &RouteHttpRequest,
    headers: &HeaderMap,
    catalog: &dyn router_core::Catalog,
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

    // If filtering emptied the pool (e.g. no capability match), fall back to
    // the full catalog so stub baseline can still answer deterministically.
    if candidates.models.is_empty() {
        candidates = Candidates {
            models: catalog.model_ids(),
            ..Candidates::default()
        };
    }

    let force_model = crate::model_passthrough::resolve_force_model(
        body.force_model.as_deref(),
        body.model.as_deref(),
        headers,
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

pub(super) fn messages_have_images(messages: Option<&[Value]>) -> bool {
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
