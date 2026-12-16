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
