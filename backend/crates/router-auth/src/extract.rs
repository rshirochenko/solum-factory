//! Axum `AuthContext` extractor / bearer auth.

use std::future::Future;

use async_trait::async_trait;
use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use uuid::Uuid;

use crate::error::AuthError;
use crate::key::{hash_api_key_sha256, is_routing_key, verify_api_key_hash};
use crate::token::routing_token_from_headers;

/// Authenticated installation + API key resolved from a bearer `rk_` token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthContext {
    pub installation_id: Uuid,
    pub installation_external_id: String,
    pub installation_name: String,
    pub api_key_id: Uuid,
    pub api_key_scope: String,
}

/// Row returned by the auth store for an active routing key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedApiKey {
    pub installation_id: Uuid,
    pub installation_external_id: String,
    pub installation_name: String,
    pub api_key_id: Uuid,
    pub api_key_scope: String,
    pub key_hash: String,
}

/// Persistence port used by the bearer auth extractor.
#[async_trait]
pub trait AuthStore: Send + Sync {
    async fn lookup_active_routing_key_by_hash(
        &self,
        key_hash: &str,
    ) -> Result<Option<ResolvedApiKey>, AuthError>;
}

/// State that can supply an [`AuthStore`] for bearer auth.
pub trait HasAuthStore: Send + Sync {
    fn auth_store(&self) -> Option<&dyn AuthStore>;
}

/// Resolve a routing bearer token against an [`AuthStore`].
pub async fn authenticate_routing_token<S: AuthStore + ?Sized>(
    store: &S,
    raw_token: &str,
) -> Result<AuthContext, AuthError> {
    if !is_routing_key(raw_token) {
        return Err(AuthError::Unauthorized);
    }

    let key_hash = hash_api_key_sha256(raw_token);
    let Some(resolved) = store.lookup_active_routing_key_by_hash(&key_hash).await? else {
        return Err(AuthError::Unauthorized);
    };

    // Defense in depth: constant-time compare even after hash-indexed lookup.
    if !verify_api_key_hash(raw_token, &resolved.key_hash) {
        return Err(AuthError::Unauthorized);
    }

    if resolved.api_key_scope != "routing" && !resolved.api_key_scope.is_empty() {
        return Err(AuthError::Unauthorized);
    }

    Ok(AuthContext {
        installation_id: resolved.installation_id,
        installation_external_id: resolved.installation_external_id,
        installation_name: resolved.installation_name,
        api_key_id: resolved.api_key_id,
        api_key_scope: if resolved.api_key_scope.is_empty() {
            "routing".to_string()
        } else {
            resolved.api_key_scope
        },
    })
}

impl<S> FromRequestParts<S> for AuthContext
where
    S: HasAuthStore,
{
    type Rejection = AuthError;

    fn from_request_parts(
        parts: &mut Parts,
        state: &S,
    ) -> impl Future<Output = Result<Self, Self::Rejection>> + Send {
        let token = routing_token_from_headers(&parts.headers);
        let store = state.auth_store();

        async move {
            // Missing credentials are always 401; a missing store only matters
            // once a token is present (maps to auth_unavailable / 503).
            let token = token.ok_or(AuthError::Unauthorized)?;
            let store = store.ok_or(AuthError::StoreUnavailable)?;
            authenticate_routing_token(store, &token).await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::key::{api_token_fingerprint, generate_routing_key};
    use std::sync::Arc;

    struct MapStore {
        rows: Vec<(String, ResolvedApiKey)>,
    }

    #[async_trait]
    impl AuthStore for MapStore {
        async fn lookup_active_routing_key_by_hash(
            &self,
            key_hash: &str,
        ) -> Result<Option<ResolvedApiKey>, AuthError> {
            Ok(self
                .rows
                .iter()
                .find(|(h, _)| h == key_hash)
                .map(|(_, row)| row.clone()))
        }
    }

    #[tokio::test]
    async fn authenticates_known_routing_key() {
        let raw = generate_routing_key().unwrap();
        let (hash, _, _) = api_token_fingerprint(&raw);
        let store = MapStore {
            rows: vec![(
                hash.clone(),
                ResolvedApiKey {
                    installation_id: Uuid::nil(),
                    installation_external_id: "__router_admin__".into(),
                    installation_name: "Dashboard".into(),
                    api_key_id: Uuid::from_u128(1),
                    api_key_scope: "routing".into(),
                    key_hash: hash,
                },
            )],
        };
        let ctx = authenticate_routing_token(&store, &raw).await.unwrap();
        assert_eq!(ctx.installation_name, "Dashboard");
        assert_eq!(ctx.api_key_id, Uuid::from_u128(1));
    }

    #[tokio::test]
    async fn rejects_unknown_and_non_routing() {
        let store = MapStore { rows: vec![] };
        assert!(matches!(
            authenticate_routing_token(&store, "rk_nope_xxxxxxxxxxxxxxxx").await,
            Err(AuthError::Unauthorized)
        ));
        assert!(matches!(
            authenticate_routing_token(&store, "sk-ant-not-a-router-key").await,
            Err(AuthError::Unauthorized)
        ));

        let _arc = Arc::new(store);
    }

    #[tokio::test]
    async fn empty_scope_defaults_to_routing_non_routing_scope_rejected() {
        let raw = generate_routing_key().unwrap();
        let (hash, _, _) = api_token_fingerprint(&raw);

        let empty_scope = MapStore {
            rows: vec![(
                hash.clone(),
                ResolvedApiKey {
                    installation_id: Uuid::nil(),
                    installation_external_id: "inst".into(),
                    installation_name: "n".into(),
                    api_key_id: Uuid::from_u128(2),
                    api_key_scope: String::new(),
                    key_hash: hash.clone(),
                },
            )],
        };
        let ctx = authenticate_routing_token(&empty_scope, &raw)
            .await
            .unwrap();
        assert_eq!(ctx.api_key_scope, "routing");

        let analytics = MapStore {
            rows: vec![(
                hash.clone(),
                ResolvedApiKey {
                    installation_id: Uuid::nil(),
                    installation_external_id: "inst".into(),
                    installation_name: "n".into(),
                    api_key_id: Uuid::from_u128(3),
                    api_key_scope: "analytics".into(),
                    key_hash: hash,
                },
            )],
        };
        assert!(matches!(
            authenticate_routing_token(&analytics, &raw).await,
            Err(AuthError::Unauthorized)
        ));
    }
}
