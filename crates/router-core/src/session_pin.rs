//! Session-sticky routing pins and store port.

use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::CoreError;

/// Truncated sha256 session key length (matches upstream).
pub const SESSION_KEY_LEN: usize = 16;

/// Default pin TTL (~Anthropic prompt-cache window).
pub const DEFAULT_PIN_TTL: Duration = Duration::hours(1);

/// Sticky routing pin persisted per `(session_key, role)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionPin {
    pub session_key: [u8; SESSION_KEY_LEN],
    pub role: String,
    pub installation_id: Uuid,
    pub provider: String,
    pub model: String,
    pub effort: String,
    pub reason: String,
    pub strategy: String,
    pub policy_group: String,
    pub turn_count: i32,
    pub pinned_until: DateTime<Utc>,
    pub first_pinned_at: DateTime<Utc>,
    pub last_seen_at: DateTime<Utc>,
    pub last_output_tokens: i32,
    pub last_served_model: String,
    pub has_ever_switched: bool,
    pub paired_provider: String,
    pub paired_model: String,
}

/// Inputs for constructing a fresh [`SessionPin`].
#[derive(Debug, Clone)]
pub struct NewSessionPin {
    pub session_key: [u8; SESSION_KEY_LEN],
    pub installation_id: Uuid,
    pub provider: String,
    pub model: String,
    pub reason: String,
    pub strategy: String,
    pub now: DateTime<Utc>,
    pub ttl: Duration,
}

impl SessionPin {
    pub const DEFAULT_ROLE: &'static str = "default";

    /// Build a fresh pin from a routing decision.
    pub fn new(input: NewSessionPin) -> Self {
        let model = input.model;
        Self {
            session_key: input.session_key,
            role: Self::DEFAULT_ROLE.to_string(),
            installation_id: input.installation_id,
            provider: input.provider,
            model: model.clone(),
            effort: String::new(),
            reason: input.reason,
            strategy: input.strategy,
            policy_group: String::new(),
            turn_count: 1,
            pinned_until: input.now + input.ttl,
            first_pinned_at: input.now,
            last_seen_at: input.now,
            last_output_tokens: 0,
            last_served_model: model,
            has_ever_switched: false,
            paired_provider: String::new(),
            paired_model: String::new(),
        }
    }

    /// True when `pinned_until` is at or before `now`.
    pub fn is_expired(&self, now: DateTime<Utc>) -> bool {
        self.pinned_until <= now
    }

    /// True when the pin is still within its sliding TTL.
    pub fn is_fresh(&self, now: DateTime<Utc>) -> bool {
        !self.is_expired(now)
    }

    /// Slide `pinned_until` forward from `now` by `ttl` and bump `last_seen_at`.
    pub fn touch(&mut self, now: DateTime<Utc>, ttl: Duration) {
        self.last_seen_at = now;
        self.pinned_until = now + ttl;
        self.turn_count = self.turn_count.saturating_add(1);
    }
}

/// Persistence port for session pins (Postgres + cache adapters live in `router-db`).
#[async_trait]
pub trait SessionPinStore: Send + Sync {
    /// Load a pin row. Does **not** filter by TTL — callers use [`SessionPin::is_fresh`].
    async fn get(
        &self,
        session_key: &[u8; SESSION_KEY_LEN],
        role: &str,
    ) -> Result<Option<SessionPin>, CoreError>;

    /// Insert or refresh sticky fields for a pin.
    async fn upsert(&self, pin: SessionPin) -> Result<(), CoreError>;

    /// Delete a pin row if present.
    async fn delete(
        &self,
        session_key: &[u8; SESSION_KEY_LEN],
        role: &str,
    ) -> Result<(), CoreError>;
}

/// In-memory store for unit tests and DB-less smoke paths.
#[derive(Debug, Default)]
pub struct MemorySessionPinStore {
    inner: tokio::sync::RwLock<std::collections::HashMap<(Vec<u8>, String), SessionPin>>,
}

impl MemorySessionPinStore {
    pub fn new() -> Self {
        Self::default()
    }

    fn key(session_key: &[u8; SESSION_KEY_LEN], role: &str) -> (Vec<u8>, String) {
        (session_key.to_vec(), role.to_string())
    }
}

#[async_trait]
impl SessionPinStore for MemorySessionPinStore {
    async fn get(
        &self,
        session_key: &[u8; SESSION_KEY_LEN],
        role: &str,
    ) -> Result<Option<SessionPin>, CoreError> {
        let guard = self.inner.read().await;
        Ok(guard.get(&Self::key(session_key, role)).cloned())
    }

    async fn upsert(&self, pin: SessionPin) -> Result<(), CoreError> {
        let mut guard = self.inner.write().await;
        guard.insert(Self::key(&pin.session_key, &pin.role), pin);
        Ok(())
    }

    async fn delete(
        &self,
        session_key: &[u8; SESSION_KEY_LEN],
        role: &str,
    ) -> Result<(), CoreError> {
        let mut guard = self.inner.write().await;
        guard.remove(&Self::key(session_key, role));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_pin(
        session_key: [u8; 16],
        model: &str,
        provider: &str,
        now: DateTime<Utc>,
        ttl: Duration,
    ) -> SessionPin {
        SessionPin::new(NewSessionPin {
            session_key,
            installation_id: Uuid::nil(),
            provider: provider.into(),
            model: model.into(),
            reason: "test".into(),
            strategy: "stub".into(),
            now,
            ttl,
        })
    }

    #[test]
    fn ttl_staleness_check() {
        let now = Utc::now();
        let mut pin = sample_pin(
            [9u8; 16],
            "claude-haiku-4-5",
            "anthropic",
            now,
            Duration::seconds(30),
        );
        assert!(pin.is_fresh(now));
        assert!(pin.is_expired(now + Duration::seconds(31)));
        pin.touch(now + Duration::seconds(20), Duration::seconds(30));
        assert!(pin.is_fresh(now + Duration::seconds(40)));
    }

    #[tokio::test]
    async fn memory_store_round_trip() {
        let store = MemorySessionPinStore::new();
        let key = [7u8; 16];
        let pin = sample_pin(key, "gpt-4.1-mini", "openai", Utc::now(), DEFAULT_PIN_TTL);
        store.upsert(pin.clone()).await.unwrap();
        let loaded = store.get(&key, SessionPin::DEFAULT_ROLE).await.unwrap();
        assert_eq!(
            loaded.as_ref().map(|p| p.model.as_str()),
            Some("gpt-4.1-mini")
        );
        store.delete(&key, SessionPin::DEFAULT_ROLE).await.unwrap();
        assert!(store
            .get(&key, SessionPin::DEFAULT_ROLE)
            .await
            .unwrap()
            .is_none());
    }
}
