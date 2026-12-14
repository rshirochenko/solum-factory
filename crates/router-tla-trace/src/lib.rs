//! NDJSON event sink for TLA+ trace validation.
//!
//! Production builds omit the `enabled` feature: [`emit`] compiles to a no-op.
//! With `--features enabled` (or crate feature `tla-trace` on dependents), set
//! `SOLUM_TLA_TRACE=/path/to/file.ndjson` before the scenario runs.

use serde_json::{Map, Value};
use std::cell::Cell;
use std::sync::{Mutex, OnceLock};

thread_local! {
    static WORKER: Cell<i64> = const { Cell::new(1) };
}

/// Serialize tests that mutate `SOLUM_TLA_TRACE` (process-global sink).
static TEST_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

/// Acquire the process-wide trace test lock (integration tests).
pub fn test_lock() -> std::sync::MutexGuard<'static, ()> {
    TEST_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// Set the Spec worker index (1-based) for session-pin traces.
pub fn set_worker(id: i64) {
    WORKER.with(|w| w.set(id));
}

pub fn worker() -> i64 {
    WORKER.with(|w| w.get())
}

/// Reset sequence counter (tests that share a process).
pub fn reset_seq() {
    #[cfg(feature = "enabled")]
    {
        enabled::reset_seq();
    }
}

/// Open (or reopen) the sink from `SOLUM_TLA_TRACE`. Truncates the file.
pub fn init_from_env() {
    #[cfg(feature = "enabled")]
    {
        enabled::init_from_env();
    }
}

/// Emit one NDJSON line: `{ "event": ..., "seq": N, "node": ..., ...fields }`.
#[inline(always)]
pub fn emit(event: &str, node: &str, fields: Map<String, Value>) {
    #[cfg(feature = "enabled")]
    {
        enabled::emit_enabled(event, node, fields);
    }
    #[cfg(not(feature = "enabled"))]
    {
        let _ = (event, node, fields);
    }
}

/// Helper: build a field map from key/value pairs.
pub fn fields_from(pairs: &[(&str, Value)]) -> Map<String, Value> {
    let mut m = Map::new();
    for (k, v) in pairs {
        m.insert((*k).into(), v.clone());
    }
    m
}

/// True when intentional buggy instrumentation should fire (test-only).
pub fn buggy_enabled() -> bool {
    #[cfg(feature = "enabled")]
    {
        matches!(
            std::env::var("SOLUM_TLA_TRACE_BUGGY").as_deref(),
            Ok("1") | Ok("true") | Ok("TRUE")
        )
    }
    #[cfg(not(feature = "enabled"))]
    {
        false
    }
}

#[cfg(feature = "enabled")]
mod enabled {
    use super::*;
    use std::cell::RefCell;
    use std::fs::OpenOptions;
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);
    static SINK: OnceLock<Mutex<Option<std::fs::File>>> = OnceLock::new();

    thread_local! {
        static NODE: RefCell<String> = const { RefCell::new(String::new()) };
    }

    pub fn reset_seq() {
        SEQ.store(0, Ordering::SeqCst);
    }

    pub fn init_from_env() {
        let path = std::env::var("SOLUM_TLA_TRACE").ok();
        let file = path.and_then(|p| {
            OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&p)
                .ok()
        });
        let slot = SINK.get_or_init(|| Mutex::new(None));
        *slot.lock().unwrap_or_else(|e| e.into_inner()) = file;
        reset_seq();
    }

    fn node_or(fallback: &str) -> String {
        NODE.with(|n| {
            let s = n.borrow();
            if s.is_empty() {
                fallback.to_string()
            } else {
                s.clone()
            }
        })
    }

    pub fn emit_enabled(event: &str, node: &str, mut fields: Map<String, Value>) {
        let seq = SEQ.fetch_add(1, Ordering::SeqCst) + 1;
        let node = node_or(node);
        fields.insert("event".into(), Value::String(event.into()));
        fields.insert("seq".into(), Value::from(seq));
        fields.insert("node".into(), Value::String(node));

        let line = Value::Object(fields).to_string();
        let slot = SINK.get_or_init(|| {
            let path = std::env::var("SOLUM_TLA_TRACE").ok();
            let file = path.and_then(|p| {
                OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&p)
                    .ok()
            });
            Mutex::new(file)
        });
        if let Ok(mut guard) = slot.lock() {
            if let Some(f) = guard.as_mut() {
                let _ = writeln!(f, "{line}");
                let _ = f.flush();
            }
        }
    }
}
