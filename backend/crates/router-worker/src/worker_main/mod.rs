//! Cloudflare Workers `fetch` entrypoint (wasm32 only).
//!
//! Auth (`ROUTER_API_KEY` fail-closed) and inbound rate limiting live in this
//! layer for `/v1/*`. Cloudflare Access JWT gates `/ui` and `/admin*` only
//! (fail closed when Access vars are unset) — do not fold Access into the
//! `/v1/*` guards below.
//!
//! Per-request usage analytics (`ROUTER_EVENTS`) is fire-and-forget and must
//! never fail or slow the HTTP response.

mod api_key;
mod guards;
mod handlers;

use worker::*;

use crate::access::gate::{access_denied, require_access_jwt};
use crate::access::requires_access;
use crate::analytics_event::UsageMeta;
use crate::env::{secret_or_empty, secret_or_var};
use crate::obs_log::ObsLevel;
use crate::telemetry::{emit_usage_event, schedule_posthog};
use crate::ui::status_page_html;

use api_key::preferred_tenant_key;
use guards::{emit_obs, request_id_from};
use handlers::{proxy_anthropic, proxy_openai, route_decision, validate};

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
