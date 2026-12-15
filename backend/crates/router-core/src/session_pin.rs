//! Session-sticky routing pins and store port.

use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::CoreError;
use crate::ids::{ModelId, ProviderId};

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
    pub provider: ProviderId,
    pub model: ModelId,
    pub effort: String,
    pub reason: String,
    pub strategy: String,
    pub policy_group: String,
    pub turn_count: i32,
    pub pinned_until: DateTime<Utc>,
    pub first_pinned_at: DateTime<Utc>,
    pub last_seen_at: DateTime<Utc>,
    /// Preserved across escalated pin refresh (upstream `LastInputTokens`).
    pub last_input_tokens: i32,
    pub last_output_tokens: i32,
    pub last_served_model: ModelId,
    pub has_ever_switched: bool,
    pub paired_provider: ProviderId,
    pub paired_model: ModelId,
}

/// Inputs for constructing a fresh [`SessionPin`].
#[derive(Debug, Clone)]
pub struct NewSessionPin {
    pub session_key: [u8; SESSION_KEY_LEN],
    pub installation_id: Uuid,
    pub provider: ProviderId,
    pub model: ModelId,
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
            last_input_tokens: 0,
            last_output_tokens: 0,
            last_served_model: model,
            has_ever_switched: false,
            paired_provider: ProviderId::default(),
            paired_model: ModelId::default(),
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

    /// Insert or replace a pin (used when creating a fresh sticky pin after strategy route).
    ///
    /// Sticky **refresh** must use [`Self::compare_and_swap`] instead: a blind upsert is
    /// last-write-wins and can lose `turn_count` increments or resurrect a deleted pin.
    async fn upsert(&self, pin: SessionPin) -> Result<(), CoreError>;

    /// Conditionally replace an existing pin only when its stored `turn_count` still equals
    /// `expected_turn_count` **and** `first_pinned_at` still equals `pin.first_pinned_at`.
    ///
    /// The `first_pinned_at` match is the pin incarnation: after delete→recreate a new pin
    /// starts at `turn_count = 1` again, so turn_count alone is not an ABA-safe version.
    ///
    /// Returns `true` when the row was updated. Returns `false` when the pin is missing
    /// (deleted), another writer advanced `turn_count`, or a newer incarnation replaced it —
    /// never inserts, so a racing refresh cannot resurrect a deleted pin.
    async fn compare_and_swap(
        &self,
        pin: SessionPin,
        expected_turn_count: i32,
    ) -> Result<bool, CoreError>;

    /// Insert a pin when absent, or replace only an **expired** pin.
    ///
    /// Never overwrites a fresh sticky pin (avoids strategy `upsert` clobbering concurrent
    /// CAS refreshes). Returns `true` when a row was written.
    async fn upsert_absent_or_expired(
        &self,
        pin: SessionPin,
        now: DateTime<Utc>,
    ) -> Result<bool, CoreError>;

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

    async fn compare_and_swap(
        &self,
        pin: SessionPin,
        expected_turn_count: i32,
    ) -> Result<bool, CoreError> {
        let mut guard = self.inner.write().await;
        let key = Self::key(&pin.session_key, &pin.role);
        match guard.get(&key) {
            Some(existing)
                if existing.turn_count == expected_turn_count
                    && existing.first_pinned_at == pin.first_pinned_at =>
            {
                guard.insert(key, pin);
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    async fn upsert_absent_or_expired(
        &self,
        pin: SessionPin,
        now: DateTime<Utc>,
    ) -> Result<bool, CoreError> {
        let mut guard = self.inner.write().await;
        let key = Self::key(&pin.session_key, &pin.role);
        match guard.get(&key) {
            Some(existing) if existing.is_fresh(now) => Ok(false),
            _ => {
                guard.insert(key, pin);
                Ok(true)
            }
        }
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

    #[test]
    fn is_fresh_false_after_pin_expires() {
        let now = Utc::now();
        let pin = sample_pin(
            [3u8; 16],
            "claude-haiku-4-5",
            "anthropic",
            now,
            Duration::seconds(10),
        );
        assert!(!pin.is_fresh(now + Duration::seconds(11)));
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

    #[tokio::test]
    async fn compare_and_swap_rejects_stale_and_missing() {
        let store = MemorySessionPinStore::new();
        let key = [8u8; 16];
        let now = Utc::now();
        let pin = sample_pin(key, "gpt-4.1-mini", "openai", now, DEFAULT_PIN_TTL);
        store.upsert(pin.clone()).await.unwrap();

        let mut refreshed = pin.clone();
        refreshed.touch(now, DEFAULT_PIN_TTL);
        assert!(store.compare_and_swap(refreshed.clone(), 1).await.unwrap());
        assert_eq!(
            store
                .get(&key, SessionPin::DEFAULT_ROLE)
                .await
                .unwrap()
                .unwrap()
                .turn_count,
            2
        );

        // Stale expected turn_count must not overwrite.
        let mut stale = refreshed.clone();
        stale.touch(now, DEFAULT_PIN_TTL);
        assert!(!store.compare_and_swap(stale, 1).await.unwrap());
        assert_eq!(
            store
                .get(&key, SessionPin::DEFAULT_ROLE)
                .await
                .unwrap()
                .unwrap()
                .turn_count,
            2
        );

        store.delete(&key, SessionPin::DEFAULT_ROLE).await.unwrap();
        let mut resurrect = pin.clone();
        resurrect.touch(now, DEFAULT_PIN_TTL);
        assert!(
            !store.compare_and_swap(resurrect, 1).await.unwrap(),
            "CAS must not resurrect a deleted pin"
        );
        assert!(store
            .get(&key, SessionPin::DEFAULT_ROLE)
            .await
            .unwrap()
            .is_none());
    }

    /// Stale sticky refresh must not win CAS against a delete→recreate pin that
    /// reused `turn_count = 1` (ABA via incarnation / first_pinned_at).
    #[tokio::test]
    async fn compare_and_swap_rejects_recreated_incarnation() {
        let store = MemorySessionPinStore::new();
        let key = [14u8; 16];
        let t0 = Utc::now();
        let original = sample_pin(key, "claude-haiku-4-5", "anthropic", t0, DEFAULT_PIN_TTL);
        store.upsert(original.clone()).await.unwrap();

        let mut in_flight = original.clone();
        let seen = in_flight.turn_count;
        in_flight.touch(t0, DEFAULT_PIN_TTL);

        store.delete(&key, SessionPin::DEFAULT_ROLE).await.unwrap();
        let replacement = sample_pin(
            key,
            "gpt-4.1-mini",
            "openai",
            t0 + Duration::seconds(1),
            DEFAULT_PIN_TTL,
        );
        store.upsert(replacement.clone()).await.unwrap();

        assert!(
            !store.compare_and_swap(in_flight, seen).await.unwrap(),
            "stale CAS must not overwrite a recreated pin"
        );
        let loaded = store
            .get(&key, SessionPin::DEFAULT_ROLE)
            .await
            .unwrap()
            .expect("replacement present");
        assert_eq!(loaded.model, "gpt-4.1-mini");
        assert_eq!(loaded.first_pinned_at, replacement.first_pinned_at);
        assert_eq!(loaded.turn_count, 1);
    }

    #[tokio::test]
    async fn upsert_absent_or_expired_preserves_fresh_pin() {
        let store = MemorySessionPinStore::new();
        let key = [15u8; 16];
        let now = Utc::now();
        let fresh = sample_pin(key, "claude-haiku-4-5", "anthropic", now, DEFAULT_PIN_TTL);
        store.upsert(fresh).await.unwrap();

        let challenger = sample_pin(key, "gpt-4.1-mini", "openai", now, DEFAULT_PIN_TTL);
        assert!(!store
            .upsert_absent_or_expired(challenger, now)
            .await
            .unwrap());
        assert_eq!(
            store
                .get(&key, SessionPin::DEFAULT_ROLE)
                .await
                .unwrap()
                .unwrap()
                .model,
            "claude-haiku-4-5"
        );

        let mut expired = store
            .get(&key, SessionPin::DEFAULT_ROLE)
            .await
            .unwrap()
            .unwrap();
        expired.pinned_until = now - Duration::seconds(1);
        store.upsert(expired).await.unwrap();
        let replacement = sample_pin(key, "gpt-5-mini", "openai", now, DEFAULT_PIN_TTL);
        assert!(store
            .upsert_absent_or_expired(replacement, now)
            .await
            .unwrap());
        assert_eq!(
            store
                .get(&key, SessionPin::DEFAULT_ROLE)
                .await
                .unwrap()
                .unwrap()
                .model,
            "gpt-5-mini"
        );
    }

    /// Regression for TLA finding #41: concurrent get→touch→LWW upsert loses increments;
    /// CAS preserves every successful refresh.
    #[tokio::test]
    async fn concurrent_compare_and_swap_preserves_turn_count() {
        let store = std::sync::Arc::new(MemorySessionPinStore::new());
        let key = [9u8; 16];
        let now = Utc::now();
        store
            .upsert(sample_pin(
                key,
                "gpt-4.1-mini",
                "openai",
                now,
                DEFAULT_PIN_TTL,
            ))
            .await
            .unwrap();

        const WORKERS: i32 = 16;
        let mut handles = Vec::with_capacity(WORKERS as usize);
        for _ in 0..WORKERS {
            let store = std::sync::Arc::clone(&store);
            handles.push(tokio::spawn(async move {
                loop {
                    let Some(mut pin) = store.get(&key, SessionPin::DEFAULT_ROLE).await.unwrap()
                    else {
                        return;
                    };
                    let seen = pin.turn_count;
                    pin.touch(now, DEFAULT_PIN_TTL);
                    if store.compare_and_swap(pin, seen).await.unwrap() {
                        return;
                    }
                }
            }));
        }
        for handle in handles {
            handle.await.unwrap();
        }

        let final_count = store
            .get(&key, SessionPin::DEFAULT_ROLE)
            .await
            .unwrap()
            .expect("pin present")
            .turn_count;
        assert_eq!(
            final_count,
            1 + WORKERS,
            "each concurrent sticky refresh must increment turn_count exactly once"
        );
    }
}
