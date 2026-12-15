//! Generate NDJSON session-pin traces (`--features tla-trace`).

#![cfg(feature = "tla-trace")]

use std::sync::Arc;

use async_trait::async_trait;
use chrono::Utc;
use router_core::{
    filter_candidates, Candidates, Catalog, Decision, FilterRequest, MemorySessionPinStore,
    NewSessionPin, Request, RouteCtx, RouteError, SessionPin, SessionPinStore, StaticCatalog,
    Strategy, DEFAULT_PIN_TTL,
};
use router_serving::{TurnRequest, TurnRouter, TurnSource};
use uuid::Uuid;

struct StickyStrategy;

#[async_trait]
impl Strategy for StickyStrategy {
    async fn route(&self, _ctx: &RouteCtx, _req: Request) -> Result<Decision, RouteError> {
        Ok(Decision::new("openai", "gpt-4.1-mini", "stub"))
    }
}

fn trace_path(name: &str) -> std::path::PathBuf {
    let out_dir =
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../target/tla-traces");
    std::fs::create_dir_all(&out_dir).ok();
    out_dir.join(name)
}

fn all_candidates() -> Candidates {
    filter_candidates(&StaticCatalog, &FilterRequest::default())
}

fn base_turn(session_key: Option<[u8; 16]>) -> TurnRequest {
    let mut turn = TurnRequest::new(Request {
        candidates: all_candidates(),
        ..Request::default()
    });
    turn.session_key = session_key;
    turn.installation_id = Uuid::nil();
    turn.session_pin_enabled = true;
    turn.now = Utc::now();
    turn.pin_ttl = DEFAULT_PIN_TTL;
    turn
}

#[tokio::test]
async fn trace_single_sticky_hit() {
    let _guard = router_tla_trace::test_lock();
    let path = trace_path("session_pin_single.ndjson");
    std::env::set_var("SOLUM_TLA_TRACE", &path);
    router_tla_trace::set_worker(1);
    router_tla_trace::init_from_env();

    let key = [7u8; 16];
    let pins = Arc::new(MemorySessionPinStore::new());
    let pin = SessionPin::new(NewSessionPin {
        session_key: key,
        installation_id: Uuid::nil(),
        provider: "openai".into(),
        model: "gpt-4.1-mini".into(),
        reason: "seed".into(),
        strategy: "stub".into(),
        now: Utc::now(),
        ttl: DEFAULT_PIN_TTL,
    });
    pins.upsert(pin).await.unwrap();

    let catalog: Arc<dyn Catalog> = Arc::new(StaticCatalog);
    let pin_store: Arc<dyn SessionPinStore> = pins.clone();
    let router = TurnRouter::new(Arc::new(StickyStrategy), pin_store, catalog);

    let decision = router.route_turn(base_turn(Some(key))).await.unwrap();
    assert_eq!(decision.source, TurnSource::SessionPin);
    assert!(decision.sticky_hit);

    std::env::remove_var("SOLUM_TLA_TRACE");
    let text = std::fs::read_to_string(&path).expect("read");
    assert!(text.contains("\"event\":\"Load\""));
    assert!(text.contains("\"event\":\"Decide\""));
    assert!(text.contains("\"event\":\"Upsert\""));
    eprintln!("wrote {}", path.display());
}

#[tokio::test]
async fn trace_concurrent_sticky_hits() {
    let _guard = router_tla_trace::test_lock();
    let path = trace_path("session_pin_concurrent.ndjson");
    std::env::set_var("SOLUM_TLA_TRACE", &path);
    router_tla_trace::init_from_env();

    let key = [8u8; 16];
    let pins = Arc::new(MemorySessionPinStore::new());
    let pin = SessionPin::new(NewSessionPin {
        session_key: key,
        installation_id: Uuid::nil(),
        provider: "openai".into(),
        model: "gpt-4.1-mini".into(),
        reason: "seed".into(),
        strategy: "stub".into(),
        now: Utc::now(),
        ttl: DEFAULT_PIN_TTL,
    });
    pins.upsert(pin).await.unwrap();

    let catalog: Arc<dyn Catalog> = Arc::new(StaticCatalog);
    let pin_store: Arc<dyn SessionPinStore> = pins.clone();
    let router = Arc::new(TurnRouter::new(
        Arc::new(StickyStrategy),
        pin_store,
        catalog,
    ));

    // Serialize the two sticky hits so the NDJSON interleaving is a valid
    // SessionPinTrace path for TLC. Concurrent CAS races are covered by
    // turn_loop / MemorySessionPinStore unit tests; this trace only needs
    // multi-worker Load/Decide/Upsert events that TLC can accept.
    let r1 = Arc::clone(&router);
    let t1 = std::thread::spawn(move || {
        router_tla_trace::set_worker(1);
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(r1.route_turn(base_turn(Some(key))))
    });
    assert!(t1.join().unwrap().unwrap().sticky_hit);

    let r2 = Arc::clone(&router);
    let t2 = std::thread::spawn(move || {
        router_tla_trace::set_worker(2);
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(r2.route_turn(base_turn(Some(key))))
    });
    assert!(t2.join().unwrap().unwrap().sticky_hit);

    std::env::remove_var("SOLUM_TLA_TRACE");
    let text = std::fs::read_to_string(&path).expect("read");
    assert!(text.lines().count() >= 6);
    eprintln!("wrote {}", path.display());
}
