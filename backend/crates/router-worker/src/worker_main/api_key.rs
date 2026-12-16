use worker::*;

use crate::env::secret_or_empty;

/// Auth for routing / provider proxy surfaces.
///
/// When `ROUTER_API_KEY` is unset, these endpoints fail closed (401). Only
/// `/validate` may stay open for first-boot / live-smoke probes.
pub(super) fn require_router_api_key(req: &Request, env: &Env) -> Result<()> {
    let expected = secret_or_empty(env, "ROUTER_API_KEY");
    if expected.is_empty() {
        return Err(Error::RustError(
            "unauthorized: ROUTER_API_KEY not configured".into(),
        ));
    }
    verify_presented_router_api_key(req, &expected)
}

pub(super) fn check_router_api_key_allow_missing(req: &Request, env: &Env) -> Result<()> {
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
pub(super) fn preferred_tenant_key(req: &Request) -> Result<String> {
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
