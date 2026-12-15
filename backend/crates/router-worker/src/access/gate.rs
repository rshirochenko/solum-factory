//! Cloudflare Access JWT gate bound to Worker `Env` / `Fetch` (wasm32).
//!
//! Pure RS256 / JWKS logic stays in the parent `access` module; this file owns
//! config loading, JWKS fetch+cache, and the HTTP 403 denial response.

use std::cell::RefCell;

use worker::*;

use super::{
    AccessConfig, AccessError, AccessIdentity, Jwks, ACCESS_JWT_HEADER, VAR_AUD, VAR_TEAM_DOMAIN,
};
use crate::env::{secret_or_empty, var_or_empty};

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

pub fn access_denied(err: AccessError) -> Result<Response> {
    Response::error(err.as_str(), 403)
}

pub fn access_config(env: &Env) -> Result<AccessConfig, AccessError> {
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

pub async fn require_access_jwt(req: &Request, env: &Env) -> Result<AccessIdentity, AccessError> {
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
