//! Postgres + moka-cached [`SessionPinStore`] adapters.

use std::sync::Arc;
use std::time::Duration as StdDuration;

use async_trait::async_trait;
use chrono::{DateTime, NaiveDateTime, Utc};
use moka::future::Cache;
use router_core::{CoreError, SessionPin, SessionPinStore, SESSION_KEY_LEN};
use sqlx::types::Uuid as SqlxUuid;
use uuid::Uuid;

use crate::error::DbError;
use crate::DbPool;

type PinCacheKey = (Vec<u8>, String);

/// Direct Postgres-backed session pin store.
#[derive(Debug, Clone)]
pub struct PostgresSessionPinStore {
    pool: DbPool,
}

impl PostgresSessionPinStore {
    pub fn new(pool: DbPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl SessionPinStore for PostgresSessionPinStore {
    async fn get(
        &self,
        session_key: &[u8; SESSION_KEY_LEN],
        role: &str,
    ) -> Result<Option<SessionPin>, CoreError> {
        let row = sqlx::query_as::<_, SessionPinRow>(
            r#"
            SELECT
              session_key,
              role,
              installation_id,
              pinned_provider,
              pinned_model,
              pinned_effort,
              decision_reason,
              routing_strategy,
              policy_group,
              turn_count,
              pinned_until,
              first_pinned_at,
              last_seen_at,
              last_input_tokens,
              last_output_tokens,
              last_served_model,
              has_ever_switched,
              paired_provider,
              paired_model
            FROM router.session_pins
            WHERE session_key = $1 AND role = $2
            "#,
        )
        .bind(session_key.as_slice())
        .bind(role)
        .fetch_optional(&self.pool)
        .await
        .map_err(map_db)?;

        Ok(row.map(SessionPinRow::into_pin))
    }

    async fn upsert(&self, pin: SessionPin) -> Result<(), CoreError> {
        let installation_id = SqlxUuid::from_bytes(*pin.installation_id.as_bytes());
        sqlx::query(
            r#"
            INSERT INTO router.session_pins (
              session_key,
              role,
              installation_id,
              pinned_provider,
              pinned_model,
              pinned_effort,
              decision_reason,
              routing_strategy,
              policy_group,
              turn_count,
              pinned_until,
              first_pinned_at,
              last_seen_at,
              last_input_tokens,
              last_output_tokens,
              last_served_model,
              has_ever_switched,
              paired_provider,
              paired_model
            ) VALUES (
              $1, $2, $3, $4, $5, $6, $7, $8, $9, $10,
              $11, $12, $13, $14, $15, $16, $17, $18, $19
            )
            ON CONFLICT (session_key, role) DO UPDATE SET
              installation_id = EXCLUDED.installation_id,
              pinned_provider = EXCLUDED.pinned_provider,
              pinned_model = EXCLUDED.pinned_model,
              pinned_effort = EXCLUDED.pinned_effort,
              decision_reason = EXCLUDED.decision_reason,
              routing_strategy = EXCLUDED.routing_strategy,
              policy_group = EXCLUDED.policy_group,
              turn_count = EXCLUDED.turn_count,
              pinned_until = EXCLUDED.pinned_until,
              last_seen_at = EXCLUDED.last_seen_at,
              last_input_tokens = EXCLUDED.last_input_tokens,
              last_output_tokens = EXCLUDED.last_output_tokens,
              last_served_model = EXCLUDED.last_served_model,
              has_ever_switched = EXCLUDED.has_ever_switched,
              paired_provider = EXCLUDED.paired_provider,
              paired_model = EXCLUDED.paired_model
            "#,
        )
        .bind(pin.session_key.as_slice())
        .bind(&pin.role)
        .bind(installation_id)
        .bind(pin.provider.as_str())
        .bind(pin.model.as_str())
        .bind(&pin.effort)
        .bind(&pin.reason)
        .bind(&pin.strategy)
        .bind(&pin.policy_group)
        .bind(pin.turn_count)
        .bind(utc_to_naive(pin.pinned_until))
        .bind(utc_to_naive(pin.first_pinned_at))
        .bind(utc_to_naive(pin.last_seen_at))
        .bind(pin.last_input_tokens)
        .bind(pin.last_output_tokens)
        .bind(pin.last_served_model.as_str())
        .bind(pin.has_ever_switched)
        .bind(pin.paired_provider.as_str())
        .bind(pin.paired_model.as_str())
        .execute(&self.pool)
        .await
        .map_err(map_db)?;
        Ok(())
    }

    async fn compare_and_swap(
        &self,
        pin: SessionPin,
        expected_turn_count: i32,
    ) -> Result<bool, CoreError> {
        // UPDATE-only: never INSERT, so a racing refresh cannot resurrect a deleted pin.
        // first_pinned_at is the incarnation guard against delete→recreate ABA on turn_count.
        let result = sqlx::query(
            r#"
            UPDATE router.session_pins SET
              installation_id = $3,
              pinned_provider = $4,
              pinned_model = $5,
              pinned_effort = $6,
              decision_reason = $7,
              routing_strategy = $8,
              policy_group = $9,
              turn_count = $10,
              pinned_until = $11,
              last_seen_at = $12,
              last_input_tokens = $13,
              last_output_tokens = $14,
              last_served_model = $15,
              has_ever_switched = $16,
              paired_provider = $17,
              paired_model = $18
            WHERE session_key = $1
              AND role = $2
              AND turn_count = $19
              AND first_pinned_at = $20
            "#,
        )
        .bind(pin.session_key.as_slice())
        .bind(&pin.role)
        .bind(SqlxUuid::from_bytes(*pin.installation_id.as_bytes()))
        .bind(pin.provider.as_str())
        .bind(pin.model.as_str())
        .bind(&pin.effort)
        .bind(&pin.reason)
        .bind(&pin.strategy)
        .bind(&pin.policy_group)
        .bind(pin.turn_count)
        .bind(utc_to_naive(pin.pinned_until))
        .bind(utc_to_naive(pin.last_seen_at))
        .bind(pin.last_input_tokens)
        .bind(pin.last_output_tokens)
        .bind(pin.last_served_model.as_str())
        .bind(pin.has_ever_switched)
        .bind(pin.paired_provider.as_str())
        .bind(pin.paired_model.as_str())
        .bind(expected_turn_count)
        .bind(utc_to_naive(pin.first_pinned_at))
        .execute(&self.pool)
        .await
        .map_err(map_db)?;
        Ok(result.rows_affected() == 1)
    }

    async fn upsert_absent_or_expired(
        &self,
        pin: SessionPin,
        now: DateTime<Utc>,
    ) -> Result<bool, CoreError> {
        let installation_id = SqlxUuid::from_bytes(*pin.installation_id.as_bytes());
        let result = sqlx::query(
            r#"
            INSERT INTO router.session_pins (
              session_key,
              role,
              installation_id,
              pinned_provider,
              pinned_model,
              pinned_effort,
              decision_reason,
              routing_strategy,
              policy_group,
              turn_count,
              pinned_until,
              first_pinned_at,
              last_seen_at,
              last_input_tokens,
              last_output_tokens,
              last_served_model,
              has_ever_switched,
              paired_provider,
              paired_model
            ) VALUES (
              $1, $2, $3, $4, $5, $6, $7, $8, $9, $10,
              $11, $12, $13, $14, $15, $16, $17, $18, $19
            )
            ON CONFLICT (session_key, role) DO UPDATE SET
              installation_id = EXCLUDED.installation_id,
              pinned_provider = EXCLUDED.pinned_provider,
              pinned_model = EXCLUDED.pinned_model,
              pinned_effort = EXCLUDED.pinned_effort,
              decision_reason = EXCLUDED.decision_reason,
              routing_strategy = EXCLUDED.routing_strategy,
              policy_group = EXCLUDED.policy_group,
              turn_count = EXCLUDED.turn_count,
              pinned_until = EXCLUDED.pinned_until,
              first_pinned_at = EXCLUDED.first_pinned_at,
              last_seen_at = EXCLUDED.last_seen_at,
              last_input_tokens = EXCLUDED.last_input_tokens,
              last_output_tokens = EXCLUDED.last_output_tokens,
              last_served_model = EXCLUDED.last_served_model,
              has_ever_switched = EXCLUDED.has_ever_switched,
              paired_provider = EXCLUDED.paired_provider,
              paired_model = EXCLUDED.paired_model
            WHERE router.session_pins.pinned_until <= $20
            "#,
        )
        .bind(pin.session_key.as_slice())
        .bind(&pin.role)
        .bind(installation_id)
        .bind(pin.provider.as_str())
        .bind(pin.model.as_str())
        .bind(&pin.effort)
        .bind(&pin.reason)
        .bind(&pin.strategy)
        .bind(&pin.policy_group)
        .bind(pin.turn_count)
        .bind(utc_to_naive(pin.pinned_until))
        .bind(utc_to_naive(pin.first_pinned_at))
        .bind(utc_to_naive(pin.last_seen_at))
        .bind(pin.last_input_tokens)
        .bind(pin.last_output_tokens)
        .bind(pin.last_served_model.as_str())
        .bind(pin.has_ever_switched)
        .bind(pin.paired_provider.as_str())
        .bind(pin.paired_model.as_str())
        .bind(utc_to_naive(now))
        .execute(&self.pool)
        .await
        .map_err(map_db)?;
        Ok(result.rows_affected() == 1)
    }

    async fn delete(
        &self,
        session_key: &[u8; SESSION_KEY_LEN],
        role: &str,
    ) -> Result<(), CoreError> {
        sqlx::query("DELETE FROM router.session_pins WHERE session_key = $1 AND role = $2")
            .bind(session_key.as_slice())
            .bind(role)
            .execute(&self.pool)
            .await
            .map_err(map_db)?;
        Ok(())
    }
}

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

#[derive(Debug, sqlx::FromRow)]
struct SessionPinRow {
    session_key: Vec<u8>,
    role: String,
    installation_id: SqlxUuid,
    pinned_provider: String,
    pinned_model: String,
    pinned_effort: String,
    decision_reason: String,
    routing_strategy: String,
    policy_group: String,
    turn_count: i32,
    pinned_until: NaiveDateTime,
    first_pinned_at: NaiveDateTime,
    last_seen_at: NaiveDateTime,
    last_input_tokens: i32,
    last_output_tokens: i32,
    last_served_model: String,
    has_ever_switched: bool,
    paired_provider: String,
    paired_model: String,
}

impl SessionPinRow {
    fn into_pin(self) -> SessionPin {
        let mut session_key = [0u8; SESSION_KEY_LEN];
        let len = self.session_key.len().min(SESSION_KEY_LEN);
        session_key[..len].copy_from_slice(&self.session_key[..len]);
        SessionPin {
            session_key,
            role: self.role,
            installation_id: Uuid::from_bytes(*self.installation_id.as_bytes()),
            provider: self.pinned_provider.into(),
            model: self.pinned_model.into(),
            effort: self.pinned_effort,
            reason: self.decision_reason,
            strategy: self.routing_strategy,
            policy_group: self.policy_group,
            turn_count: self.turn_count,
            pinned_until: naive_to_utc(self.pinned_until),
            first_pinned_at: naive_to_utc(self.first_pinned_at),
            last_seen_at: naive_to_utc(self.last_seen_at),
            last_input_tokens: self.last_input_tokens,
            last_output_tokens: self.last_output_tokens,
            last_served_model: self.last_served_model.into(),
            has_ever_switched: self.has_ever_switched,
            paired_provider: self.paired_provider.into(),
            paired_model: self.paired_model.into(),
        }
    }
}

fn utc_to_naive(ts: DateTime<Utc>) -> NaiveDateTime {
    ts.naive_utc()
}

fn naive_to_utc(ts: NaiveDateTime) -> DateTime<Utc> {
    DateTime::<Utc>::from_naive_utc_and_offset(ts, Utc)
}

fn map_db(err: impl Into<DbError>) -> CoreError {
    CoreError::SessionPin(err.into().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;
    use router_core::{MemorySessionPinStore, NewSessionPin, DEFAULT_PIN_TTL};

    #[tokio::test]
    async fn cached_store_round_trip_and_invalidation() {
        let inner = MemorySessionPinStore::new();
        let store = CachedSessionPinStore::with_capacity(inner, 64);
        let key = [3u8; 16];
        let pin = SessionPin::new(NewSessionPin {
            session_key: key,
            installation_id: Uuid::nil(),
            provider: "anthropic".into(),
            model: "claude-sonnet-4-5".into(),
            reason: "cached".into(),
            strategy: "stub".into(),
            now: Utc::now(),
            ttl: DEFAULT_PIN_TTL,
        });

        store.upsert(pin.clone()).await.unwrap();
        assert!(store.cache_contains(&key, SessionPin::DEFAULT_ROLE));

        let loaded = store
            .get(&key, SessionPin::DEFAULT_ROLE)
            .await
            .unwrap()
            .expect("pin");
        assert_eq!(loaded.model, "claude-sonnet-4-5");
        assert!(loaded.is_fresh(Utc::now()));

        // Stale TTL is caller's responsibility; store still returns the row.
        let mut expired = loaded.clone();
        expired.pinned_until = Utc::now() - Duration::seconds(1);
        store.upsert(expired).await.unwrap();
        let again = store
            .get(&key, SessionPin::DEFAULT_ROLE)
            .await
            .unwrap()
            .unwrap();
        assert!(again.is_expired(Utc::now()));

        store.delete(&key, SessionPin::DEFAULT_ROLE).await.unwrap();
        assert!(!store.cache_contains(&key, SessionPin::DEFAULT_ROLE));
        assert!(store
            .get(&key, SessionPin::DEFAULT_ROLE)
            .await
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    async fn cache_miss_loads_from_inner_then_hits() {
        let inner = MemorySessionPinStore::new();
        let key = [4u8; 16];
        let pin = SessionPin::new(NewSessionPin {
            session_key: key,
            installation_id: Uuid::nil(),
            provider: "openai".into(),
            model: "gpt-5-mini".into(),
            reason: "seed".into(),
            strategy: "stub".into(),
            now: Utc::now(),
            ttl: DEFAULT_PIN_TTL,
        });
        inner.upsert(pin).await.unwrap();

        let store = CachedSessionPinStore::with_capacity(inner, 64);
        assert!(!store.cache_contains(&key, SessionPin::DEFAULT_ROLE));
        let _ = store.get(&key, SessionPin::DEFAULT_ROLE).await.unwrap();
        assert!(store.cache_contains(&key, SessionPin::DEFAULT_ROLE));
    }

    #[tokio::test]
    async fn postgres_pin_round_trip_when_available() {
        let Ok(url) = std::env::var("DATABASE_URL") else {
            eprintln!("skipping postgres pin round-trip: DATABASE_URL unset");
            return;
        };

        let pool = crate::connect_and_migrate(&url).await.expect("migrate");
        let installation_id = SqlxUuid::new_v4();
        sqlx::query(
            r#"
            INSERT INTO router.model_router_installations (id, external_id, name)
            VALUES ($1, $2, $3)
            "#,
        )
        .bind(installation_id)
        .bind("pin-test")
        .bind("pin-test")
        .execute(&pool)
        .await
        .expect("seed installation");

        let store = CachedSessionPinStore::new(PostgresSessionPinStore::new(pool.clone()));
        let key = [11u8; 16];
        let pin = SessionPin::new(NewSessionPin {
            session_key: key,
            installation_id: Uuid::from_bytes(*installation_id.as_bytes()),
            provider: "anthropic".into(),
            model: "claude-haiku-4-5".into(),
            reason: "pg-round-trip".into(),
            strategy: "stub".into(),
            now: Utc::now(),
            ttl: DEFAULT_PIN_TTL,
        });
        store.upsert(pin.clone()).await.expect("upsert");
        let loaded = store
            .get(&key, SessionPin::DEFAULT_ROLE)
            .await
            .expect("get")
            .expect("present");
        assert_eq!(loaded.model, pin.model);
        assert_eq!(loaded.provider, pin.provider);
        assert!(loaded.is_fresh(Utc::now()));

        store
            .delete(&key, SessionPin::DEFAULT_ROLE)
            .await
            .expect("delete");
        assert!(store
            .get(&key, SessionPin::DEFAULT_ROLE)
            .await
            .expect("get after delete")
            .is_none());

        let _ = sqlx::query("DELETE FROM router.model_router_installations WHERE id = $1")
            .bind(installation_id)
            .execute(&pool)
            .await;
    }

    /// Regression for TLA finding #41 against real Postgres CAS UPDATE semantics.
    #[tokio::test]
    async fn postgres_concurrent_cas_preserves_turn_count_when_available() {
        let Ok(url) = std::env::var("DATABASE_URL") else {
            eprintln!("skipping postgres pin CAS concurrency: DATABASE_URL unset");
            return;
        };

        let pool = crate::connect_and_migrate(&url).await.expect("migrate");
        let installation_id = SqlxUuid::new_v4();
        sqlx::query(
            r#"
            INSERT INTO router.model_router_installations (id, external_id, name)
            VALUES ($1, $2, $3)
            "#,
        )
        .bind(installation_id)
        .bind(format!("pin-cas-{}", installation_id))
        .bind("pin-cas")
        .execute(&pool)
        .await
        .expect("seed installation");

        let store = Arc::new(PostgresSessionPinStore::new(pool.clone()));
        let key = [12u8; 16];
        let now = Utc::now();
        let pin = SessionPin::new(NewSessionPin {
            session_key: key,
            installation_id: Uuid::from_bytes(*installation_id.as_bytes()),
            provider: "anthropic".into(),
            model: "claude-haiku-4-5".into(),
            reason: "pg-cas".into(),
            strategy: "stub".into(),
            now,
            ttl: DEFAULT_PIN_TTL,
        });
        store.upsert(pin).await.expect("seed pin");

        const WORKERS: i32 = 12;
        let mut handles = Vec::with_capacity(WORKERS as usize);
        for _ in 0..WORKERS {
            let store = Arc::clone(&store);
            handles.push(tokio::spawn(async move {
                loop {
                    let Some(mut current) = store
                        .get(&key, SessionPin::DEFAULT_ROLE)
                        .await
                        .expect("get")
                    else {
                        return;
                    };
                    let seen = current.turn_count;
                    current.touch(now, DEFAULT_PIN_TTL);
                    if store.compare_and_swap(current, seen).await.expect("cas") {
                        return;
                    }
                }
            }));
        }
        for handle in handles {
            handle.await.expect("join");
        }

        let final_count = store
            .get(&key, SessionPin::DEFAULT_ROLE)
            .await
            .expect("get")
            .expect("present")
            .turn_count;
        assert_eq!(final_count, 1 + WORKERS);

        // Deleted pin must not be resurrected by a stale CAS.
        store
            .delete(&key, SessionPin::DEFAULT_ROLE)
            .await
            .expect("delete");
        let mut stale = SessionPin::new(NewSessionPin {
            session_key: key,
            installation_id: Uuid::from_bytes(*installation_id.as_bytes()),
            provider: "anthropic".into(),
            model: "claude-haiku-4-5".into(),
            reason: "stale".into(),
            strategy: "stub".into(),
            now,
            ttl: DEFAULT_PIN_TTL,
        });
        stale.touch(now, DEFAULT_PIN_TTL);
        assert!(!store
            .compare_and_swap(stale, final_count)
            .await
            .expect("cas after delete"));
        assert!(store
            .get(&key, SessionPin::DEFAULT_ROLE)
            .await
            .expect("get")
            .is_none());

        let _ = sqlx::query("DELETE FROM router.model_router_installations WHERE id = $1")
            .bind(installation_id)
            .execute(&pool)
            .await;
    }

    #[tokio::test]
    async fn cached_compare_and_swap_invalidates_on_loss() {
        let inner = MemorySessionPinStore::new();
        let store = CachedSessionPinStore::with_capacity(inner, 64);
        let key = [13u8; 16];
        let now = Utc::now();
        let pin = SessionPin::new(NewSessionPin {
            session_key: key,
            installation_id: Uuid::nil(),
            provider: "openai".into(),
            model: "gpt-5-mini".into(),
            reason: "cache-cas".into(),
            strategy: "stub".into(),
            now,
            ttl: DEFAULT_PIN_TTL,
        });
        store.upsert(pin.clone()).await.unwrap();
        let _ = store.get(&key, SessionPin::DEFAULT_ROLE).await.unwrap();
        assert!(store.cache_contains(&key, SessionPin::DEFAULT_ROLE));

        let mut stale = pin.clone();
        stale.touch(now, DEFAULT_PIN_TTL);
        // Wrong expected count → lose CAS and invalidate cache.
        assert!(!store.compare_and_swap(stale, 99).await.unwrap());
        assert!(!store.cache_contains(&key, SessionPin::DEFAULT_ROLE));
    }
}
