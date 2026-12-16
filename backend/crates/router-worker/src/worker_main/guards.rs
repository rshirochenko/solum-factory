use worker::*;

use crate::env::{secret_or_empty, var_or_empty};
use crate::obs_log::{resolve_request_id, ObsEvent, ObsLevel};
use crate::rate_limit::{
    authenticated_credential, decide, rate_limit_key, RateLimitConfig, RateLimitDecision,
    RateLimitDimension, BINDING_IP, BINDING_KEY, VAR_PERIOD_SECONDS, VAR_PER_IP, VAR_PER_KEY,
};

use super::api_key::require_router_api_key;

pub(super) fn request_id_from(req: &Request) -> String {
    let cf_ray = req.headers().get("cf-ray").ok().flatten();
    let x_request_id = req.headers().get("x-request-id").ok().flatten();
    resolve_request_id(cf_ray.as_deref(), x_request_id.as_deref())
}

/// Emit a structured JSON line into Workers Observability (warn → console.warn,
/// error → console.error). Never includes secrets or prompt bodies.
pub(super) fn emit_obs(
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
pub(super) async fn enforce_v1_guards(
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
