//! Admin persistence port for API keys and BYOK provider keys.

use std::collections::HashMap;
use std::sync::RwLock;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use router_auth::{
    api_token_fingerprint, generate_id, generate_routing_key, ADMIN_INSTALLATION_EXTERNAL_ID,
};
use serde::{Deserialize, Serialize};

use crate::error::UiError;

/// Dashboard-visible API key row (never includes plaintext).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ApiKeyView {
    pub id: String,
    pub name: Option<String>,
    pub key_prefix: String,
    pub key_suffix: String,
    pub scope: String,
    pub created_at: DateTime<Utc>,
}

/// Result of creating a routing key — plaintext returned once.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CreatedApiKey {
    pub id: String,
    pub name: Option<String>,
    pub key: String,
    pub key_prefix: String,
    pub key_suffix: String,
    pub scope: String,
    pub created_at: DateTime<Utc>,
}

/// Stored BYOK metadata (ciphertext retained in store; API never returns plaintext).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ByokView {
    pub provider: String,
    pub key_prefix: String,
    pub key_suffix: String,
    pub key_fingerprint: String,
    pub updated_at: DateTime<Utc>,
}

/// Internal BYOK row including ciphertext for later decrypt use by serving.
#[derive(Debug, Clone)]
pub struct ByokRecord {
    pub provider: String,
    pub key_ciphertext: Vec<u8>,
    pub key_prefix: String,
    pub key_suffix: String,
    pub key_fingerprint: String,
    pub updated_at: DateTime<Utc>,
}

impl ByokRecord {
    pub fn view(&self) -> ByokView {
        ByokView {
            provider: self.provider.clone(),
            key_prefix: self.key_prefix.clone(),
            key_suffix: self.key_suffix.clone(),
            key_fingerprint: self.key_fingerprint.clone(),
            updated_at: self.updated_at,
        }
    }
}

/// Persistence port used by `/admin/v1/keys` and `/admin/v1/byok`.
#[async_trait]
pub trait AdminStore: Send + Sync {
    async fn list_keys(&self) -> Result<Vec<ApiKeyView>, UiError>;
    async fn create_key(&self, name: Option<String>) -> Result<CreatedApiKey, UiError>;
    async fn revoke_key(&self, id: &str) -> Result<(), UiError>;

    async fn list_byok(&self) -> Result<Vec<ByokView>, UiError>;
    async fn upsert_byok(&self, record: ByokRecord) -> Result<ByokView, UiError>;
    async fn delete_byok(&self, provider: &str) -> Result<(), UiError>;
}

#[derive(Debug, Clone)]
struct StoredKey {
    id: String,
    name: Option<String>,
    /// SHA-256 hex of the issued `rk_` token (retained for future auth-store wiring).
    #[allow(dead_code)]
    key_hash: String,
    key_prefix: String,
    key_suffix: String,
    scope: String,
    created_at: DateTime<Utc>,
    revoked: bool,
}

impl StoredKey {
    fn view(&self) -> ApiKeyView {
        ApiKeyView {
            id: self.id.clone(),
            name: self.name.clone(),
            key_prefix: self.key_prefix.clone(),
            key_suffix: self.key_suffix.clone(),
            scope: self.scope.clone(),
            created_at: self.created_at,
        }
    }
}

/// In-memory [`AdminStore`] for tests and DB-less local smoke.
#[derive(Debug, Default)]
pub struct MemoryAdminStore {
    keys: RwLock<Vec<StoredKey>>,
    byok: RwLock<HashMap<String, ByokRecord>>,
}

impl MemoryAdminStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Installation external id used as BYOK AAD (matches seed admin installation).
    pub fn installation_external_id(&self) -> &'static str {
        ADMIN_INSTALLATION_EXTERNAL_ID
    }

    /// Test/helper access to the stored ciphertext for a provider.
    pub fn byok_ciphertext(&self, provider: &str) -> Option<Vec<u8>> {
        let guard = self.byok.read().ok()?;
        guard.get(provider).map(|r| r.key_ciphertext.clone())
    }
}

#[async_trait]
impl AdminStore for MemoryAdminStore {
    async fn list_keys(&self) -> Result<Vec<ApiKeyView>, UiError> {
        let guard = self
            .keys
            .read()
            .map_err(|_| UiError::Store("lock".into()))?;
        Ok(guard
            .iter()
            .filter(|k| !k.revoked)
            .map(StoredKey::view)
            .collect())
    }

    async fn create_key(&self, name: Option<String>) -> Result<CreatedApiKey, UiError> {
        let raw = generate_routing_key().map_err(|e| UiError::Store(e.to_string()))?;
        let (key_hash, key_prefix, key_suffix) = api_token_fingerprint(&raw);
        let id = generate_id("key").map_err(|e| UiError::Store(e.to_string()))?;
        let created_at = Utc::now();
        let stored = StoredKey {
            id: id.clone(),
            name: name.clone(),
            key_hash,
            key_prefix: key_prefix.clone(),
            key_suffix: key_suffix.clone(),
            scope: "routing".into(),
            created_at,
            revoked: false,
        };
        let mut guard = self
            .keys
            .write()
            .map_err(|_| UiError::Store("lock".into()))?;
        guard.push(stored);
        Ok(CreatedApiKey {
            id,
            name,
            key: raw,
            key_prefix,
            key_suffix,
            scope: "routing".into(),
            created_at,
        })
    }

    async fn revoke_key(&self, id: &str) -> Result<(), UiError> {
        let mut guard = self
            .keys
            .write()
            .map_err(|_| UiError::Store("lock".into()))?;
        let Some(key) = guard.iter_mut().find(|k| k.id == id && !k.revoked) else {
            return Err(UiError::NotFound);
        };
        key.revoked = true;
        Ok(())
    }

    async fn list_byok(&self) -> Result<Vec<ByokView>, UiError> {
        let guard = self
            .byok
            .read()
            .map_err(|_| UiError::Store("lock".into()))?;
        let mut rows: Vec<_> = guard.values().map(ByokRecord::view).collect();
        rows.sort_by(|a, b| a.provider.cmp(&b.provider));
        Ok(rows)
    }

    async fn upsert_byok(&self, record: ByokRecord) -> Result<ByokView, UiError> {
        let view = record.view();
        let mut guard = self
            .byok
            .write()
            .map_err(|_| UiError::Store("lock".into()))?;
        guard.insert(record.provider.clone(), record);
        Ok(view)
    }

    async fn delete_byok(&self, provider: &str) -> Result<(), UiError> {
        let mut guard = self
            .byok
            .write()
            .map_err(|_| UiError::Store("lock".into()))?;
        if guard.remove(provider).is_none() {
            return Err(UiError::NotFound);
        }
        Ok(())
    }
}
