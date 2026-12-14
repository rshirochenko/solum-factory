//! Cloudflare Workers `fetch` entrypoint (wasm32 only).

use worker::*;

use crate::route::{RouteBody, WorkerRouting};
use crate::ui::status_page_html;

const SERVICE_NAME: &str = "solum-router";

#[event(fetch)]
async fn fetch(req: Request, env: Env, _ctx: Context) -> Result<Response> {
    console_error_panic_hook::set_once();

    let method = req.method();
    let path = req.path();
    let url = req.url()?;

    // Normalize trailing slash (except root).
    let path = if path.len() > 1 && path.ends_with('/') {
        path.trim_end_matches('/').to_string()
    } else {
        path
    };

    match (method.clone(), path.as_str()) {
        (Method::Get, "/healthz") | (Method::Get, "/livez") => healthz(),
        (Method::Get, "/ui") | (Method::Get, "/") => ui_page(),
        (Method::Post, "/validate") | (Method::Get, "/validate") => validate(&req, &env),
        (Method::Post, "/v1/route") => route_decision(req, &env).await,
        (Method::Post, "/v1/chat/completions") => {
            proxy_openai(req, &env, "/v1/chat/completions").await
        }
        (Method::Post, "/v1/responses") => proxy_openai(req, &env, "/v1/responses").await,
        (Method::Post, "/v1/messages") => proxy_anthropic(req, &env).await,
        _ => {
            let _ = url;
            Response::error(format!("not found: {method:?} {path}"), 404)
        }
    }
}

fn healthz() -> Result<Response> {
    Response::from_json(&serde_json::json!({ "status": "ok" }))
}

fn ui_page() -> Result<Response> {
    let html = status_page_html(SERVICE_NAME, "cloudflare-workers-free");
    Response::from_html(html)
}

fn secret_or_empty(env: &Env, name: &str) -> String {
    env.secret(name)
        .ok()
        .map(|s| s.to_string())
        .unwrap_or_default()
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

fn validate(req: &Request, env: &Env) -> Result<Response> {
    match check_router_api_key_allow_missing(req, env) {
        Ok(()) => Response::from_json(&serde_json::json!({
            "valid": true,
            "installation": {
                "id": "cf-workers-free",
                "name": "Cloudflare Workers Free"
            },
            "shared": true
        })),
        Err(_) => Response::error("unauthorized", 401),
    }
}

async fn route_decision(mut req: Request, env: &Env) -> Result<Response> {
    if require_router_api_key(&req, env).is_err() {
        return Response::error("unauthorized", 401);
    }
    let body: RouteBody = req.json().await.unwrap_or_default();
    let strategy_hdr = req
        .headers()
        .get("x-router-strategy")?
        .filter(|s| !s.trim().is_empty());
    let routing = WorkerRouting::default();
    match routing.route(&body, strategy_hdr.as_deref()).await {
        Ok(resp) => {
            let mut response = Response::from_json(&resp)?;
            let _ = response.headers_mut().set("x-router-model", &resp.model);
            Ok(response)
        }
        Err(msg) if msg.starts_with("unknown strategy") => Response::error(msg, 400),
        Err(msg) => Response::error(msg, 503),
    }
}

async fn proxy_openai(mut req: Request, env: &Env, path: &str) -> Result<Response> {
    if require_router_api_key(&req, env).is_err() {
        return Response::error("unauthorized", 401);
    }
    let api_key = secret_or_empty(env, "OPENAI_API_KEY");
    if api_key.is_empty() {
        return Response::error("OPENAI_API_KEY secret is not configured", 503);
    }
    let body = req.bytes().await?;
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
    let upstream_resp = Fetch::Request(upstream_req).send().await?;
    passthrough_response(upstream_resp)
}

async fn proxy_anthropic(mut req: Request, env: &Env) -> Result<Response> {
    if require_router_api_key(&req, env).is_err() {
        return Response::error("unauthorized", 401);
    }
    let api_key = secret_or_empty(env, "ANTHROPIC_API_KEY");
    if api_key.is_empty() {
        return Response::error("ANTHROPIC_API_KEY secret is not configured", 503);
    }
    let body = req.bytes().await?;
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
    let upstream_resp = Fetch::Request(upstream_req).send().await?;
    passthrough_response(upstream_resp)
}

/// Forward status, content-type, and body (including SSE streams) to the client.
fn passthrough_response(mut upstream: Response) -> Result<Response> {
    let status = upstream.status_code();
    let content_type = upstream
        .headers()
        .get("content-type")?
        .unwrap_or_else(|| "application/json".to_string());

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
