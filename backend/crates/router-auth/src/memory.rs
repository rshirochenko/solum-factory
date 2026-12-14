//! In-memory [`AuthStore`] for tests and DB-less local smoke.

use std::collections::HashMap;
use std::sync::RwLock;

use async_trait::async_trait;
use uuid::Uuid;

use crate::error::AuthError;
use crate::extract::{AuthStore, ResolvedApiKey};
use crate::key::{api_token_fingerprint, generate_routing_key};

/// Thread-safe map of key-hash → resolved routing key.
#[derive(Debug, Default)]
pub struct MemoryAuthStore {
    keys: RwLock<HashMap<String, ResolvedApiKey>>,
}

impl MemoryAuthStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Insert a pre-hashed routing key row.
    pub fn insert(&self, resolved: ResolvedApiKey) {
        let mut guard = self.keys.write().unwrap_or_else(|e| e.into_inner());
        guard.insert(resolved.key_hash.clone(), resolved);
    }

    /// Generate a fresh `rk_…` token and register it. Returns the plaintext once.
    pub fn issue_routing_key(
        &self,
        installation_id: Uuid,
        installation_external_id: impl Into<String>,
        installation_name: impl Into<String>,
    ) -> Result<String, AuthError> {
        let raw = generate_routing_key()?;
        let (key_hash, _, _) = api_token_fingerprint(&raw);
        self.insert(ResolvedApiKey {
            installation_id,
            installation_external_id: installation_external_id.into(),
            installation_name: installation_name.into(),
            api_key_id: Uuid::new_v4(),
            api_key_scope: "routing".into(),
            key_hash,
        });
        Ok(raw)
    }
}

#[async_trait]
impl AuthStore for MemoryAuthStore {
    async fn lookup_active_routing_key_by_hash(
        &self,
        key_hash: &str,
    ) -> Result<Option<ResolvedApiKey>, AuthError> {
        let guard = self.keys.read().unwrap_or_else(|e| e.into_inner());
        Ok(guard.get(key_hash).cloned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extract::authenticate_routing_token;

    #[tokio::test]
    async fn issued_key_authenticates() {
        let store = MemoryAuthStore::new();
        let raw = store
            .issue_routing_key(Uuid::nil(), "__test__", "Test")
            .unwrap();
        let ctx = authenticate_routing_token(&store, &raw).await.unwrap();
        assert_eq!(ctx.installation_name, "Test");
        assert_eq!(ctx.api_key_scope, "routing");
    }
}
