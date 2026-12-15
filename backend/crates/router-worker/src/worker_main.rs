//! Cloudflare Workers `fetch` entrypoint (wasm32 only).
//!
//! Auth (`ROUTER_API_KEY` fail-closed) and inbound rate limiting live in this
//! layer for `/v1/*`. Cloudflare Access JWT gates `/ui` and `/admin*` only
//! (fail closed when Access vars are unset) — do not fold Access into the
//! `/v1/*` guards below.
//!
//! Per-request usage analytics (`ROUTER_EVENTS`) is fire-and-forget and must
//! never fail or slow the HTTP response.

use worker::*;

use crate::access::gate::{access_denied, require_access_jwt};
use crate::access::requires_access;
use crate::analytics_event::{model_and_stream_from_json_bytes, UsageMeta};
use crate::env::{secret_or_empty, secret_or_var, var_or_empty};
use crate::obs_log::{resolve_request_id, ObsEvent, ObsLevel};
use crate::rate_limit::{
    authenticated_credential, decide, rate_limit_key, RateLimitConfig, RateLimitDecision,
    RateLimitDimension, BINDING_IP, BINDING_KEY, VAR_PERIOD_SECONDS, VAR_PER_IP, VAR_PER_KEY,
};
use crate::route::{RouteBody, WorkerRouting};
use crate::telemetry::{emit_usage_event, schedule_posthog};
use crate::ui::status_page_html;

const SERVICE_NAME: &str = "solum-router";

#[event(fetch)]
async fn fetch(req: Request, env: Env, ctx: Context) -> Result<Response> {
    console_error_panic_hook::set_once();
    crate::observability::init_worker_tracing();

    let started_ms = Date::now().as_millis();
    // Prefer Bearer for the Analytics Engine index; auth still OR-checks x-api-key.
    let tenant_raw = preferred_tenant_key(&req).unwrap_or_default();
    let request_id = request_id_from(&req);

    let method = req.method();
    let path = req.path();

    // Normalize trailing slash (except root).
    let path = if path.len() > 1 && path.ends_with('/') {
        path.trim_end_matches('/').to_string()
    } else {
        path
    };

    let mut meta = UsageMeta {
        route: path.clone(),
        ..UsageMeta::default()
    };

    let outcome = dispatch(method, &path, req, &env, &mut meta, &request_id).await;
    let latency_ms = Date::now().as_millis().saturating_sub(started_ms) as f64;

    match outcome {
        Ok(response) => {
            let status = response.status_code();
            emit_usage_event(&env, &meta, status, latency_ms, &tenant_raw);
            schedule_posthog(&ctx, &env, &tenant_raw, &meta, status, latency_ms as u64);
            crate::observability::log_request(
                &path,
                &meta.model,
                &meta.provider,
                status,
                latency_ms as u64,
                meta.failover,
                meta.stream,
            );
            Ok(response)
        }
        Err(err) => {
            // Still record a 5xx-class point; never let analytics fail the request path.
            emit_usage_event(&env, &meta, 500, latency_ms, &tenant_raw);
            schedule_posthog(&ctx, &env, &tenant_raw, &meta, 500, latency_ms as u64);
            crate::observability::log_request(
                &path,
                &meta.model,
                &meta.provider,
                500,
                latency_ms as u64,
                meta.failover,
                meta.stream,
            );
            Err(err)
        }
    }
}

async fn dispatch(
    method: Method,
    path: &str,
    req: Request,
    env: &Env,
    meta: &mut UsageMeta,
    request_id: &str,
) -> Result<Response> {
    // Human-facing surfaces: Cloudflare Access JWT (fail closed).
    if requires_access(path) {
        if let Err(err) = require_access_jwt(&req, env).await {
            emit_obs(ObsLevel::Warn, "access_reject", request_id, path, 403, None);
            return access_denied(err);
        }
    }

    match (method.clone(), path) {
        (Method::Get, "/healthz") | (Method::Get, "/livez") => healthz(),
        (Method::Get, "/ui") | (Method::Get, "/") => ui_page(env),
        (Method::Post, "/validate") | (Method::Get, "/validate") => validate(&req, env, request_id),
        (Method::Post, "/v1/route") => route_decision(req, env, meta, request_id).await,
        (Method::Post, "/v1/chat/completions") => {
            proxy_openai(req, env, "/v1/chat/completions", meta, request_id).await
        }
        (Method::Post, "/v1/responses") => {
            proxy_openai(req, env, "/v1/responses", meta, request_id).await
        }
        (Method::Post, "/v1/messages") => proxy_anthropic(req, env, meta, request_id).await,
        (_, admin_path) if admin_path == "/admin" || admin_path.starts_with("/admin/") => {
            // Access already enforced above; Worker has no admin API surface yet.
            emit_obs(ObsLevel::Warn, "not_found", request_id, path, 404, None);
            Response::error(format!("not found: {method:?} {path}"), 404)
        }
        _ => {
            emit_obs(ObsLevel::Warn, "not_found", request_id, path, 404, None);
            Response::error(format!("not found: {method:?} {path}"), 404)
        }
    }
}

fn healthz() -> Result<Response> {
    Response::from_json(&serde_json::json!({ "status": "ok" }))
}

fn ui_page(env: &Env) -> Result<Response> {
    // Prefer var (non-secret site token); fall back to secret if operators store it encrypted.
    let token = env
        .var("CF_WEB_ANALYTICS_TOKEN")
        .ok()
        .map(|v| v.to_string())
        .filter(|v| !v.is_empty())
        .or_else(|| {
            env.secret("CF_WEB_ANALYTICS_TOKEN")
                .ok()
                .map(|s| s.to_string())
                .filter(|v| !v.is_empty())
        });
    let posthog_disabled = matches!(
        secret_or_var(env, "POSTHOG_DISABLED")
            .trim()
            .to_ascii_lowercase()
            .as_str(),
        "1" | "true" | "yes" | "on"
    );
    let posthog_snippet = if posthog_disabled {
        String::new()
    } else {
        crate::posthog::ui_snippet(
            &secret_or_empty(env, "POSTHOG_API_KEY"),
            &secret_or_var(env, "POSTHOG_HOST"),
        )
    };
    let html = status_page_html(
        SERVICE_NAME,
        "cloudflare-workers-free",
        token.as_deref(),
        &posthog_snippet,
    );
    Response::from_html(html)
}

/// Auth for routing / provider proxy surfaces.
///
/// When `ROUTER_API_KEY` is unset, these endpoints fail closed (401). Only
/// `/validate` may stay open for first-boot / live-smoke probes.
fn require_router_api_key(req: &Request, env: &Env) -> Result<()> {
    let expected = secret_or_empty(env, "ROUTER_API_KEY");
    if expected.is_empty() {
        return Err(Error::RustError(
            "unauthorized: ROUTER_API_KEY not configured".into(),
        ));
    }
    verify_presented_router_api_key(req, &expected)
}

fn check_router_api_key_allow_missing(req: &Request, env: &Env) -> Result<()> {
    let expected = secret_or_empty(env, "ROUTER_API_KEY");
    if expected.is_empty() {
        // No key configured → open validate only (local / first-boot / smoke).
        return Ok(());
    }
    verify_presented_router_api_key(req, &expected)
}

fn verify_presented_router_api_key(req: &Request, expected: &str) -> Result<()> {
    let auth = req.headers().get("Authorization")?.unwrap_or_default();
    let bearer = auth
        .strip_prefix("Bearer ")
        .or_else(|| auth.strip_prefix("bearer "))
        .unwrap_or("")
        .trim();
    if bearer == expected {
        return Ok(());
    }
    // Also accept x-api-key for Anthropic-style clients.
    let x_api_key = req.headers().get("x-api-key")?.unwrap_or_default();
    if x_api_key == expected {
        return Ok(());
    }
    Err(Error::RustError(
        "unauthorized: invalid ROUTER_API_KEY".into(),
    ))
}

/// Tenant sampling key for Analytics Engine (Bearer preferred, else x-api-key).
fn preferred_tenant_key(req: &Request) -> Result<String> {
    let auth = req.headers().get("Authorization")?.unwrap_or_default();
    let bearer = auth
        .strip_prefix("Bearer ")
        .or_else(|| auth.strip_prefix("bearer "))
        .unwrap_or("")
        .trim();
    if !bearer.is_empty() {
        return Ok(bearer.to_string());
    }
    Ok(req.headers().get("x-api-key")?.unwrap_or_default())
}

fn request_id_from(req: &Request) -> String {
    let cf_ray = req.headers().get("cf-ray").ok().flatten();
    let x_request_id = req.headers().get("x-request-id").ok().flatten();
    resolve_request_id(cf_ray.as_deref(), x_request_id.as_deref())
}

/// Emit a structured JSON line into Workers Observability (warn → console.warn,
/// error → console.error). Never includes secrets or prompt bodies.
fn emit_obs(
    level: ObsLevel,
    event: &str,
    request_id: &str,
    route: &str,
    status: u16,
    provider: Option<&str>,
) {
    let line = ObsEvent::new(level, event, request_id, route, status, provider).to_json_line();
    match level {
        ObsLevel::Warn => console_warn!("{}", line),
        ObsLevel::Error => console_error!("{}", line),
    }
}

fn rate_limit_config(env: &Env) -> RateLimitConfig {
    let period = var_or_empty(env, VAR_PERIOD_SECONDS);
    let per_key = var_or_empty(env, VAR_PER_KEY);
    let per_ip = var_or_empty(env, VAR_PER_IP);
    RateLimitConfig::from_vars(
        (!period.is_empty()).then_some(period.as_str()),
        (!per_key.is_empty()).then_some(per_key.as_str()),
        (!per_ip.is_empty()).then_some(per_ip.as_str()),
    )
}

fn too_many_requests(retry_after_seconds: u64) -> Result<Response> {
    let mut response = Response::error("rate limit exceeded", 429)?;
    let _ = response
        .headers_mut()
        .set("Retry-After", &retry_after_seconds.to_string());
    Ok(response)
}

/// Per-key + per-IP Workers Rate Limiting after successful API-key auth.
///
/// Both limiter calls always run (defense in depth). Missing bindings fail closed
/// with 503. Per-key buckets use the verified `ROUTER_API_KEY` (not a raw
/// Authorization value) so dual-header tricks cannot rotate the key dimension.
async fn enforce_rate_limits(
    req: &Request,
    env: &Env,
    route: &str,
    request_id: &str,
) -> Result<Option<Response>> {
    let cfg = rate_limit_config(env);
    let expected = secret_or_empty(env, "ROUTER_API_KEY");
    let auth = req.headers().get("Authorization")?;
    let x_api_key = req.headers().get("x-api-key")?;
    let credential = authenticated_credential(auth.as_deref(), x_api_key.as_deref(), &expected)
        .unwrap_or_else(|| expected.clone());
    let client_ip = req
        .headers()
        .get("cf-connecting-ip")?
        .unwrap_or_else(|| "unknown".into());

    let key_limiter = match env.get_binding::<RateLimiter>(BINDING_KEY) {
        Ok(limiter) => limiter,
        Err(_) => {
            emit_obs(
                ObsLevel::Error,
                "rate_limit_misconfigured",
                request_id,
                route,
                503,
                None,
            );
            return Ok(Some(Response::error("rate limiter not configured", 503)?));
        }
    };
    let ip_limiter = match env.get_binding::<RateLimiter>(BINDING_IP) {
        Ok(limiter) => limiter,
        Err(_) => {
            emit_obs(
                ObsLevel::Error,
                "rate_limit_misconfigured",
                request_id,
                route,
                503,
                None,
            );
            return Ok(Some(Response::error("rate limiter not configured", 503)?));
        }
    };

    let key_outcome = key_limiter
        .limit(rate_limit_key(RateLimitDimension::ApiKey, &credential))
        .await?;
    let ip_outcome = ip_limiter
        .limit(rate_limit_key(RateLimitDimension::ClientIp, &client_ip))
        .await?;

    match decide(key_outcome.success, ip_outcome.success, cfg.period_seconds) {
        RateLimitDecision::Allow => Ok(None),
        RateLimitDecision::Reject {
            dimension: _,
            retry_after_seconds,
        } => {
            emit_obs(
                ObsLevel::Warn,
                "rate_limit_reject",
                request_id,
                route,
                429,
                None,
            );
            Ok(Some(too_many_requests(retry_after_seconds)?))
        }
    }
}

/// Fail-closed auth + rate limit for `/v1/*` provider-calling surfaces.
async fn enforce_v1_guards(
    req: &Request,
    env: &Env,
    route: &str,
    request_id: &str,
) -> Result<Option<Response>> {
    if require_router_api_key(req, env).is_err() {
        emit_obs(ObsLevel::Warn, "auth_reject", request_id, route, 401, None);
        return Ok(Some(Response::error("unauthorized", 401)?));
    }
    enforce_rate_limits(req, env, route, request_id).await
}

fn validate(req: &Request, env: &Env, request_id: &str) -> Result<Response> {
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

async fn route_decision(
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

async fn proxy_openai(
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

async fn proxy_anthropic(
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
