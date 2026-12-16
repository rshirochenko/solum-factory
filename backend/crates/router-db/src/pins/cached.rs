use std::sync::Arc;
use std::time::Duration as StdDuration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use moka::future::Cache;
use router_core::{CoreError, SessionPin, SessionPinStore, SESSION_KEY_LEN};

type PinCacheKey = (Vec<u8>, String);

/// moka-cached wrapper over any [`SessionPinStore`] (typically Postgres).
#[derive(Clone)]
pub struct CachedSessionPinStore<S> {
    inner: Arc<S>,
    cache: Cache<PinCacheKey, Option<SessionPin>>,
}

impl<S> std::fmt::Debug for CachedSessionPinStore<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CachedSessionPinStore")
            .field("cache_entries", &self.cache.entry_count())
            .finish_non_exhaustive()
    }
}

impl<S> CachedSessionPinStore<S>
where
    S: SessionPinStore + 'static,
{
    pub fn new(inner: S) -> Self {
        Self::with_capacity(inner, 4_096)
    }

    pub fn with_capacity(inner: S, max_capacity: u64) -> Self {
        let cache = Cache::builder()
            .max_capacity(max_capacity)
            .time_to_live(StdDuration::from_secs(60))
            .build();
        Self {
            inner: Arc::new(inner),
            cache,
        }
    }

    fn cache_key(session_key: &[u8; SESSION_KEY_LEN], role: &str) -> PinCacheKey {
        (session_key.to_vec(), role.to_string())
    }

    /// Test helper: whether the cache currently holds a key.
    pub fn cache_contains(&self, session_key: &[u8; SESSION_KEY_LEN], role: &str) -> bool {
        self.cache.contains_key(&Self::cache_key(session_key, role))
    }
}

#[async_trait]
impl<S> SessionPinStore for CachedSessionPinStore<S>
where
    S: SessionPinStore + 'static,
{
    async fn get(
        &self,
        session_key: &[u8; SESSION_KEY_LEN],
        role: &str,
    ) -> Result<Option<SessionPin>, CoreError> {
        let key = Self::cache_key(session_key, role);
        if let Some(hit) = self.cache.get(&key).await {
            return Ok(hit);
        }
        let loaded = self.inner.get(session_key, role).await?;
        self.cache.insert(key, loaded.clone()).await;
        Ok(loaded)
    }

    async fn upsert(&self, pin: SessionPin) -> Result<(), CoreError> {
        let key = Self::cache_key(&pin.session_key, &pin.role);
        self.inner.upsert(pin.clone()).await?;
        self.cache.insert(key, Some(pin)).await;
        Ok(())
    }

    async fn compare_and_swap(
        &self,
        pin: SessionPin,
        expected_turn_count: i32,
    ) -> Result<bool, CoreError> {
        let key = Self::cache_key(&pin.session_key, &pin.role);
        let applied = self
            .inner
            .compare_and_swap(pin.clone(), expected_turn_count)
            .await?;
        if applied {
            self.cache.insert(key, Some(pin)).await;
        } else {
            // Drop stale positive cache so the next get reloads after a lost race / delete.
            self.cache.invalidate(&key).await;
        }
        Ok(applied)
    }

    async fn upsert_absent_or_expired(
        &self,
        pin: SessionPin,
        now: DateTime<Utc>,
    ) -> Result<bool, CoreError> {
        let key = Self::cache_key(&pin.session_key, &pin.role);
        let applied = self
            .inner
            .upsert_absent_or_expired(pin.clone(), now)
            .await?;
        if applied {
            self.cache.insert(key, Some(pin)).await;
        } else {
            self.cache.invalidate(&key).await;
        }
        Ok(applied)
    }

    async fn delete(
        &self,
        session_key: &[u8; SESSION_KEY_LEN],
        role: &str,
    ) -> Result<(), CoreError> {
        let key = Self::cache_key(session_key, role);
        self.inner.delete(session_key, role).await?;
        self.cache.invalidate(&key).await;
        Ok(())
    }
}
