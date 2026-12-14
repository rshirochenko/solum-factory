//! Cloudflare Workers `fetch` entrypoint (wasm32 only).
//!
//! Auth (`ROUTER_API_KEY` fail-closed) and inbound rate limiting live in this
//! layer for `/v1/*`. Cloudflare Access JWT gates `/ui` and `/admin*` only
//! (fail closed when Access vars are unset) — do not fold Access into the
//! `/v1/*` guards below.
//!
//! Per-request usage analytics (`ROUTER_EVENTS`) is fire-and-forget and must
//! never fail or slow the HTTP response.

use std::cell::RefCell;

use worker::*;

use crate::access::{
    requires_access, AccessConfig, AccessError, AccessIdentity, Jwks, ACCESS_JWT_HEADER, VAR_AUD,
    VAR_TEAM_DOMAIN,
};
use crate::analytics_event::{
    model_and_stream_from_json_bytes, RouterUsageEvent, UsageMeta, ANALYTICS_BINDING,
};
use crate::obs_log::{resolve_request_id, ObsEvent, ObsLevel};
use crate::rate_limit::{
    authenticated_credential, decide, rate_limit_key, RateLimitConfig, RateLimitDecision,
    RateLimitDimension, BINDING_IP, BINDING_KEY, VAR_PERIOD_SECONDS, VAR_PER_IP, VAR_PER_KEY,
};
use crate::route::{RouteBody, WorkerRouting};
use crate::ui::status_page_html;

const SERVICE_NAME: &str = "solum-router";

/// JWKS cache entry (per isolate). Refresh after TTL.
struct JwksCache {
    issuer: String,
    fetched_ms: u64,
    jwks: Jwks,
}

thread_local! {
    static JWKS_CACHE: RefCell<Option<JwksCache>> = const { RefCell::new(None) };
}

const JWKS_TTL_MS: u64 = 60 * 60 * 1000; // 1 hour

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

/// Fire-and-forget Analytics Engine write. Errors are logged only.
fn emit_usage_event(env: &Env, meta: &UsageMeta, status: u16, latency_ms: f64, tenant_raw: &str) {
    let event = meta.to_event(status, latency_ms, tenant_raw);
    write_usage_event(env, &event);
}

fn write_usage_event(env: &Env, event: &RouterUsageEvent) {
    let dataset = match env.analytics_engine(ANALYTICS_BINDING) {
        Ok(ds) => ds,
        Err(err) => {
            // Unbound in local/miniflare without AE — do not fail the request.
            console_log!(
                "analytics_engine: binding {} unavailable: {:?}",
                ANALYTICS_BINDING,
                err
            );
            return;
        }
    };

    let fields = event.to_engine_fields();
    let index = fields.index.as_str();
    let result = AnalyticsEngineDataPointBuilder::new()
        .indexes([index])
        .blobs([
            fields.blobs[0].as_str(),
            fields.blobs[1].as_str(),
            fields.blobs[2].as_str(),
            fields.blobs[3].as_str(),
            fields.blobs[4].as_str(),
            fields.blobs[5].as_str(),
        ])
        .doubles(fields.doubles)
        .write_to(&dataset);

    if let Err(err) = result {
        console_log!("analytics_engine: writeDataPoint failed: {:?}", err);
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

fn secret_or_var(env: &Env, name: &str) -> String {
    if let Ok(secret) = env.secret(name) {
        let value = secret.to_string();
        if !value.is_empty() {
            return value;
        }
    }
    env.var(name)
        .ok()
        .map(|v| v.to_string())
        .unwrap_or_default()
}

/// Fire-and-forget PostHog `/capture/` via `wait_until` (never blocks the response).
fn schedule_posthog(
    ctx: &Context,
    env: &Env,
    distinct_raw: &str,
    meta: &UsageMeta,
    status: u16,
    latency_ms: u64,
) {
    if !meta.route.starts_with("/v1/") {
        return;
    }
    let disabled = secret_or_var(env, "POSTHOG_DISABLED");
    if matches!(
        disabled.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    ) {
        return;
    }
    let api_key = secret_or_empty(env, "POSTHOG_API_KEY");
    let host = secret_or_var(env, "POSTHOG_HOST");
    let event = crate::posthog::RequestCompleted {
        model: meta.model.clone(),
        provider: meta.provider.clone(),
        status,
        stream: meta.stream,
        failover: meta.failover,
        latency_ms,
        input_tokens: meta.prompt_tokens as u64,
        output_tokens: meta.completion_tokens as u64,
        cost_micros: meta.cost_micros as i64,
        route: meta.route.clone(),
    };
    let Some(body) = crate::posthog::build_request_completed_body(&api_key, distinct_raw, &event)
    else {
        return;
    };
    let budget_body = if status == 402 {
        Some(serde_json::json!({
            "api_key": api_key,
            "event": "budget_exceeded",
            "distinct_id": crate::posthog::hash_distinct_id(distinct_raw),
            "properties": {
                "budget_micros": 0,
                "model": event.model,
            }
        }))
    } else {
        None
    };
    let url = crate::posthog::capture_url(&host);
    ctx.wait_until(async move {
        let _ = posthog_post_json(&url, &body).await;
        if let Some(budget) = budget_body {
            let _ = posthog_post_json(&url, &budget).await;
        }
    });
}

async fn posthog_post_json(url: &str, body: &serde_json::Value) -> Result<()> {
    let mut init = RequestInit::new();
    init.with_method(Method::Post);
    init.with_body(Some(serde_json::to_string(body)?.into()));
    let mut req = Request::new_with_init(url, &init)?;
    req.headers_mut()?.set("content-type", "application/json")?;
    let _ = Fetch::Request(req).send().await;
    Ok(())
}

fn secret_or_empty(env: &Env, name: &str) -> String {
    env.secret(name)
        .ok()
        .map(|s| s.to_string())
        .unwrap_or_default()
}

fn var_or_empty(env: &Env, name: &str) -> String {
    env.var(name)
        .ok()
        .map(|v| v.to_string())
        .unwrap_or_default()
}

fn access_denied(err: AccessError) -> Result<Response> {
    Response::error(err.as_str(), 403)
}

fn access_config(env: &Env) -> Result<AccessConfig, AccessError> {
    let team = var_or_empty(env, VAR_TEAM_DOMAIN);
    let aud = var_or_empty(env, VAR_AUD);
    // Also accept secrets if the operator stored them encrypted instead of vars.
    let team = if team.is_empty() {
        secret_or_empty(env, VAR_TEAM_DOMAIN)
    } else {
        team
    };
    let aud = if aud.is_empty() {
        secret_or_empty(env, VAR_AUD)
    } else {
        aud
    };
    AccessConfig::from_parts(&team, &aud)
}

async fn require_access_jwt(req: &Request, env: &Env) -> Result<AccessIdentity, AccessError> {
    let config = access_config(env)?;
    let token = req
        .headers()
        .get(ACCESS_JWT_HEADER)
        .map_err(|_| AccessError::MissingToken)?
        .unwrap_or_default();
    if token.trim().is_empty() {
        return Err(AccessError::MissingToken);
    }
    let jwks = load_jwks(&config).await?;
    let now = (Date::now().as_millis() / 1000) as u64;
    jwks.verify(&token, &config, now)
}

async fn load_jwks(config: &AccessConfig) -> Result<Jwks, AccessError> {
    let now_ms = Date::now().as_millis();
    let cached = JWKS_CACHE.with(|c| {
        c.borrow().as_ref().and_then(|entry| {
            if entry.issuer == config.issuer
                && now_ms.saturating_sub(entry.fetched_ms) < JWKS_TTL_MS
            {
                Some(entry.jwks.clone())
            } else {
                None
            }
        })
    });
    if let Some(jwks) = cached {
        return Ok(jwks);
    }

    let url = config.certs_url();
    let mut resp =
        Fetch::Url(Url::parse(&url).map_err(|e| AccessError::Jwks(format!("bad certs url: {e}")))?)
            .send()
            .await
            .map_err(|e| AccessError::Jwks(format!("jwks fetch failed: {e}")))?;
    if resp.status_code() < 200 || resp.status_code() >= 300 {
        return Err(AccessError::Jwks(format!(
            "jwks http {}",
            resp.status_code()
        )));
    }
    let body = resp
        .text()
        .await
        .map_err(|e| AccessError::Jwks(format!("jwks body: {e}")))?;
    let jwks = Jwks::parse(&body)?;
    JWKS_CACHE.with(|c| {
        *c.borrow_mut() = Some(JwksCache {
            issuer: config.issuer.clone(),
            fetched_ms: now_ms,
            jwks: jwks.clone(),
        });
    });
    Ok(jwks)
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
