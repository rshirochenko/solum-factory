use worker::*;

use crate::analytics_event::{model_and_stream_from_json_bytes, UsageMeta};
use crate::env::secret_or_empty;
use crate::obs_log::ObsLevel;
use crate::route::{RouteBody, WorkerRouting};

use super::api_key::check_router_api_key_allow_missing;
use super::guards::{emit_obs, enforce_v1_guards};

pub(super) fn validate(req: &Request, env: &Env, request_id: &str) -> Result<Response> {
    match check_router_api_key_allow_missing(req, env) {
        Ok(()) => Response::from_json(&serde_json::json!({
            "valid": true,
            "installation": {
                "id": "cf-workers-free",
                "name": "Cloudflare Workers Free"
            },
            "shared": true
        })),
        Err(_) => {
            emit_obs(
                ObsLevel::Warn,
                "auth_reject",
                request_id,
                "/validate",
                401,
                None,
            );
            Response::error("unauthorized", 401)
        }
    }
}

pub(super) async fn route_decision(
    mut req: Request,
    env: &Env,
    meta: &mut UsageMeta,
    request_id: &str,
) -> Result<Response> {
    if let Some(rejected) = enforce_v1_guards(&req, env, "/v1/route", request_id).await? {
        return Ok(rejected);
    }
    let client_app = req.headers().get("x-app")?.filter(|s| !s.trim().is_empty());
    let model_passthrough = req
        .headers()
        .get("x-weave-model-passthrough")?
        .as_deref()
        .is_some_and(|v| v.trim() == "1");
    let catalog_header = req
        .headers()
        .get("x-weave-codex-model-catalog")?
        .as_deref()
        .is_some_and(|v| v.trim() == "1");
    let body: RouteBody = req.json().await.unwrap_or_default();
    let strategy_hdr = req
        .headers()
        .get("x-router-strategy")?
        .filter(|s| !s.trim().is_empty());
    let routing = WorkerRouting::default();
    match routing
        .route_with_client(
            &body,
            strategy_hdr.as_deref(),
            client_app.as_deref(),
            model_passthrough,
            catalog_header,
        )
        .await
    {
        Ok(resp) => {
            meta.model = resp.model.clone();
            meta.provider = resp.provider.clone();
            let mut response = Response::from_json(&resp)?;
            let _ = response.headers_mut().set("x-router-model", &resp.model);
            Ok(response)
        }
        Err(msg) if msg.starts_with("unknown strategy") => {
            emit_obs(
                ObsLevel::Warn,
                "bad_request",
                request_id,
                "/v1/route",
                400,
                None,
            );
            Response::error(msg, 400)
        }
        Err(msg) => {
            emit_obs(
                ObsLevel::Error,
                "route_unavailable",
                request_id,
                "/v1/route",
                503,
                None,
            );
            Response::error(msg, 503)
        }
    }
}

pub(super) async fn proxy_openai(
    mut req: Request,
    env: &Env,
    path: &str,
    meta: &mut UsageMeta,
    request_id: &str,
) -> Result<Response> {
    if let Some(rejected) = enforce_v1_guards(&req, env, path, request_id).await? {
        return Ok(rejected);
    }
    let api_key = secret_or_empty(env, "OPENAI_API_KEY");
    if api_key.is_empty() {
        emit_obs(
            ObsLevel::Error,
            "provider_misconfigured",
            request_id,
            path,
            503,
            Some("openai"),
        );
        return Response::error("OPENAI_API_KEY secret is not configured", 503);
    }
    let body = req.bytes().await?;
    meta.provider = "openai".to_string();
    let (model, stream) = model_and_stream_from_json_bytes(&body);
    meta.model = model;
    meta.stream = stream;
    let upstream = format!("https://api.openai.com{path}");
    let mut init = RequestInit::new();
    init.with_method(Method::Post);
    init.with_body(Some(body.into()));
    let mut upstream_req = Request::new_with_init(&upstream, &init)?;
    upstream_req
        .headers_mut()?
        .set("authorization", &format!("Bearer {api_key}"))?;
    upstream_req
        .headers_mut()?
        .set("content-type", "application/json")?;
    // Preserve Accept for SSE clients.
    if let Some(accept) = req.headers().get("accept")? {
        let _ = upstream_req.headers_mut()?.set("accept", &accept);
    }
    match Fetch::Request(upstream_req).send().await {
        Ok(upstream_resp) => passthrough_response(upstream_resp, meta, request_id, path),
        Err(err) => {
            emit_obs(
                ObsLevel::Error,
                "upstream_fetch_failed",
                request_id,
                path,
                502,
                Some("openai"),
            );
            Err(err)
        }
    }
}

pub(super) async fn proxy_anthropic(
    mut req: Request,
    env: &Env,
    meta: &mut UsageMeta,
    request_id: &str,
) -> Result<Response> {
    let path = "/v1/messages";
    if let Some(rejected) = enforce_v1_guards(&req, env, path, request_id).await? {
        return Ok(rejected);
    }
    let api_key = secret_or_empty(env, "ANTHROPIC_API_KEY");
    if api_key.is_empty() {
        emit_obs(
            ObsLevel::Error,
            "provider_misconfigured",
            request_id,
            path,
            503,
            Some("anthropic"),
        );
        return Response::error("ANTHROPIC_API_KEY secret is not configured", 503);
    }
    let body = req.bytes().await?;
    meta.provider = "anthropic".to_string();
    let (model, stream) = model_and_stream_from_json_bytes(&body);
    meta.model = model;
    meta.stream = stream;
    let upstream = "https://api.anthropic.com/v1/messages";
    let mut init = RequestInit::new();
    init.with_method(Method::Post);
    init.with_body(Some(body.into()));
    let mut upstream_req = Request::new_with_init(upstream, &init)?;
    upstream_req.headers_mut()?.set("x-api-key", &api_key)?;
    upstream_req
        .headers_mut()?
        .set("anthropic-version", "2023-06-01")?;
    upstream_req
        .headers_mut()?
        .set("content-type", "application/json")?;
    if let Some(accept) = req.headers().get("accept")? {
        let _ = upstream_req.headers_mut()?.set("accept", &accept);
    }
    match Fetch::Request(upstream_req).send().await {
        Ok(upstream_resp) => passthrough_response(upstream_resp, meta, request_id, path),
        Err(err) => {
            emit_obs(
                ObsLevel::Error,
                "upstream_fetch_failed",
                request_id,
                path,
                502,
                Some("anthropic"),
            );
            Err(err)
        }
    }
}

/// Forward status, content-type, and body (including SSE streams) to the client.
fn passthrough_response(
    mut upstream: Response,
    meta: &mut UsageMeta,
    request_id: &str,
    route: &str,
) -> Result<Response> {
    let status = upstream.status_code();
    let provider = (!meta.provider.is_empty()).then_some(meta.provider.as_str());
    if status >= 500 {
        emit_obs(
            ObsLevel::Error,
            "upstream_error",
            request_id,
            route,
            status,
            provider,
        );
    } else if status >= 400 {
        emit_obs(
            ObsLevel::Warn,
            "upstream_reject",
            request_id,
            route,
            status,
            provider,
        );
    }

    let content_type = upstream
        .headers()
        .get("content-type")?
        .unwrap_or_else(|| "application/json".to_string());

    if crate::sse_util::looks_like_sse(&content_type) {
        meta.stream = true;
    }

    // Stream body when possible so SSE keepalive frames pass through.
    let stream = upstream.stream()?;
    let mut response = Response::from_stream(stream)?;
    response = response.with_status(status);
    let _ = response.headers_mut().set("content-type", &content_type);
    // Cloudflare / browsers: hint that this may be an event stream.
    if crate::sse_util::looks_like_sse(&content_type) {
        let _ = response.headers_mut().set("cache-control", "no-cache");
        let _ = response.headers_mut().set("x-accel-buffering", "no");
    }
    Ok(response)
}
