//! Worker env / secret lookups (wasm32).
//!
//! Semantics are intentionally simple and shared:
//! - [`secret_or_empty`]: secret only → empty when missing
//! - [`var_or_empty`]: var only → empty when missing
//! - [`secret_or_var`]: non-empty secret first, else var, else empty

use worker::Env;

/// Read a Worker secret; missing or empty → `""`.
#[must_use]
pub(crate) fn secret_or_empty(env: &Env, name: &str) -> String {
    env.secret(name)
        .ok()
        .map(|s| s.to_string())
        .unwrap_or_default()
}

/// Read a Worker var; missing → `""`.
#[must_use]
pub(crate) fn var_or_empty(env: &Env, name: &str) -> String {
    env.var(name)
        .ok()
        .map(|v| v.to_string())
        .unwrap_or_default()
}

/// Prefer a non-empty secret, then fall back to var (may be empty).
#[must_use]
pub(crate) fn secret_or_var(env: &Env, name: &str) -> String {
    let secret = secret_or_empty(env, name);
    if !secret.is_empty() {
        return secret;
    }
    var_or_empty(env, name)
}
