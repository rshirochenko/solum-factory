//! Bounded LRU cache for translated tool-schema JSON fragments.
//!
//! Mirrors weave-os/router `internal/translate/translated_tools_cache.go`
//! (`507edac9af42` / #3263): shared 128-entry LRU keyed by target + sha256 of
//! the tools JSON, with singleflight on misses. Fragments larger than 1 MiB
//! are returned but not retained.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

use sha2::{Digest, Sha256};

/// Max retained entries (upstream `translatedToolsCacheSize`).
pub const TRANSLATED_TOOLS_CACHE_SIZE: usize = 128;

/// Skip retaining fragments over this many bytes (upstream `maxCachedToolsFragmentBytes`).
pub const MAX_CACHED_TOOLS_FRAGMENT_BYTES: usize = 1 << 20;

/// Cache target labels (byte-identical to upstream Go keys where applicable).
pub mod targets {
    /// Anthropic Messages tools → OpenAI Chat Completions function tools.
    pub const ANTHROPIC_OPENAI: &str = "anthropic-openai";
    /// Same path with OpenAI strict-mode schema rewriting.
    pub const ANTHROPIC_OPENAI_STRICT: &str = "anthropic-openai-strict";
    /// OpenAI function tools → Anthropic tools.
    pub const OPENAI_ANTHROPIC: &str = "openai-anthropic";
    /// Anthropic → Anthropic schema sanitizer passthrough.
    pub const ANTHROPIC_ANTHROPIC: &str = "anthropic-anthropic";
    /// Anthropic tools → Gemini `functionDeclarations` fragment.
    pub const ANTHROPIC_GEMINI: &str = "anthropic-gemini";
    /// OpenAI tools → Gemini `functionDeclarations` fragment.
    pub const OPENAI_GEMINI: &str = "openai-gemini";
    /// Anthropic tools → OpenAI Responses function tools.
    pub const ANTHROPIC_RESPONSES: &str = "anthropic-responses";
    /// OpenAI Chat tools → OpenAI Responses function tools.
    pub const OPENAI_RESPONSES: &str = "openai-responses";
}

type Fragment = Arc<[u8]>;

#[derive(Clone)]
enum FlightState {
    /// Leader elected; followers wait.
    Building,
    /// Leader finished (Ok fragment or Err message).
    Done(Result<Fragment, String>),
}

struct InflightSlot {
    state: Option<FlightState>,
}

struct CacheInner {
    map: HashMap<String, Fragment>,
    order: VecDeque<String>,
    inflight: HashMap<String, Arc<(Mutex<InflightSlot>, Condvar)>>,
}

impl CacheInner {
    fn new() -> Self {
        Self {
            map: HashMap::with_capacity(TRANSLATED_TOOLS_CACHE_SIZE),
            order: VecDeque::with_capacity(TRANSLATED_TOOLS_CACHE_SIZE),
            inflight: HashMap::new(),
        }
    }

    fn get(&mut self, key: &str) -> Option<Fragment> {
        if !self.map.contains_key(key) {
            return None;
        }
        if let Some(pos) = self.order.iter().position(|k| k == key) {
            self.order.remove(pos);
            self.order.push_back(key.to_string());
        }
        self.map.get(key).cloned()
    }

    fn insert(&mut self, key: String, fragment: Fragment) {
        if self.map.contains_key(&key) {
            if let Some(pos) = self.order.iter().position(|k| k == &key) {
                self.order.remove(pos);
            }
        } else {
            while self.map.len() >= TRANSLATED_TOOLS_CACHE_SIZE {
                if let Some(old) = self.order.pop_front() {
                    self.map.remove(&old);
                } else {
                    break;
                }
            }
        }
        self.order.push_back(key.clone());
        self.map.insert(key, fragment);
    }
}

fn global_cache() -> &'static Mutex<CacheInner> {
    static CACHE: OnceLock<Mutex<CacheInner>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(CacheInner::new()))
}

fn cache_key(target: &str, tools_raw: &[u8]) -> String {
    let sum = Sha256::digest(tools_raw);
    let mut out = String::with_capacity(target.len() + 1 + 64);
    out.push_str(target);
    out.push(':');
    for byte in sum {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// Look up or build a translated tools JSON fragment for `target`.
///
/// `build` receives the same `tools_raw` bytes used for the cache key and must
/// return the fragment that would be spliced into an upstream request body.
/// Output on a warm hit is byte-identical to the value produced on the miss.
pub fn cached_tools_fragment<F, E>(target: &str, tools_raw: &[u8], build: F) -> Result<Fragment, E>
where
    F: FnOnce(&[u8]) -> Result<Vec<u8>, E>,
    E: std::fmt::Display,
{
    let key = cache_key(target, tools_raw);

    if let Ok(mut guard) = global_cache().lock() {
        if let Some(hit) = guard.get(&key) {
            return Ok(hit);
        }
    }

    let cell = {
        let Ok(mut guard) = global_cache().lock() else {
            let bytes = build(tools_raw)?;
            return Ok(Fragment::from(bytes));
        };
        if let Some(hit) = guard.get(&key) {
            return Ok(hit);
        }
        guard
            .inflight
            .entry(key.clone())
            .or_insert_with(|| Arc::new((Mutex::new(InflightSlot { state: None }), Condvar::new())))
            .clone()
    };

    let (slot_mutex, cv) = &*cell;
    let mut slot = match slot_mutex.lock() {
        Ok(g) => g,
        Err(_) => {
            let bytes = build(tools_raw)?;
            return Ok(Fragment::from(bytes));
        }
    };

    let lead = match &slot.state {
        None => {
            slot.state = Some(FlightState::Building);
            true
        }
        Some(FlightState::Done(Ok(frag))) => {
            return Ok(frag.clone());
        }
        Some(FlightState::Done(Err(_))) => {
            // Prior failure is not retained; this caller becomes the new leader.
            slot.state = Some(FlightState::Building);
            true
        }
        Some(FlightState::Building) => false,
    };

    if lead {
        drop(slot);
        let built = build(tools_raw);
        let notify = match &built {
            Ok(bytes) => {
                let frag = Fragment::from(bytes.as_slice());
                maybe_store(&key, frag.clone());
                Ok(frag)
            }
            Err(err) => Err(err.to_string()),
        };
        if let Ok(mut slot) = slot_mutex.lock() {
            slot.state = Some(FlightState::Done(notify));
            cv.notify_all();
        }
        remove_inflight(&key);
        return match built {
            Ok(bytes) => Ok(Fragment::from(bytes)),
            Err(err) => Err(err),
        };
    }

    while !matches!(slot.state, Some(FlightState::Done(_))) {
        slot = match cv.wait(slot) {
            Ok(g) => g,
            Err(_) => {
                let bytes = build(tools_raw)?;
                return Ok(Fragment::from(bytes));
            }
        };
    }
    match &slot.state {
        Some(FlightState::Done(Ok(frag))) => Ok(frag.clone()),
        Some(FlightState::Done(Err(_))) | Some(FlightState::Building) | None => {
            drop(slot);
            let bytes = build(tools_raw)?;
            Ok(Fragment::from(bytes))
        }
    }
}

fn maybe_store(key: &str, fragment: Fragment) {
    if fragment.len() > MAX_CACHED_TOOLS_FRAGMENT_BYTES {
        return;
    }
    if let Ok(mut guard) = global_cache().lock() {
        guard.insert(key.to_string(), fragment);
    }
}

fn remove_inflight(key: &str) {
    if let Ok(mut guard) = global_cache().lock() {
        guard.inflight.remove(key);
    }
}

/// Test / diagnostics: number of retained cache entries.
#[cfg(test)]
pub fn translated_tools_cache_len() -> usize {
    global_cache().lock().map(|g| g.map.len()).unwrap_or(0)
}

/// Test helper: drop all retained fragments and inflight waiters.
#[cfg(test)]
pub fn clear_translated_tools_cache() {
    if let Ok(mut guard) = global_cache().lock() {
        guard.map.clear();
        guard.order.clear();
        guard.inflight.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    // Use `##` delimiters so JSON `"$ref":"#/$defs/..."` does not terminate the raw string.
    const SAMPLE: &[u8] = br##"[
	{"name":"read_file","description":"Read a file.","input_schema":{"type":"object","properties":{"path":{"type":"string","pattern":"^[a-z]"},"options":{"type":"object","properties":{"depth":{"type":"integer","minimum":1,"maximum":10},"encoding":{"type":"string","enum":["utf-8","base64"]}},"required":["depth"]}},"required":["path"],"$defs":{"id":{"type":"string"}}}},
	{"name":"search tree","description":"Search the tree.","input_schema":{"type":"object","properties":{"targets":{"type":"array","items":{"type":"object","properties":{"id":{"$ref":"#/$defs/id"}},"required":["id"]}},"comment":{"anyOf":[{"type":"string"},{"type":"null"}]}},"required":["targets"],"$defs":{"id":{"type":"string"}}}},
	{"type":"web_search_20250305","name":"web_search","allowed_domains":[]}
]"##;

    fn echo_build(raw: &[u8]) -> Result<Vec<u8>, String> {
        Ok(raw.to_vec())
    }

    #[test]
    fn cache_matches_uncached_build_and_skips_rebuild_on_warm_hit() {
        clear_translated_tools_cache();
        let fresh = echo_build(SAMPLE).expect("fresh");
        let cached = cached_tools_fragment("test-echo", SAMPLE, echo_build).expect("initial");
        assert_eq!(cached.as_ref(), fresh.as_slice());

        let warm = cached_tools_fragment("test-echo", SAMPLE, |_| -> Result<Vec<u8>, String> {
            panic!("warm lookup rebuilt the fragment");
        })
        .expect("warm");
        assert_eq!(warm.as_ref(), fresh.as_slice());
    }

    #[test]
    fn cache_separates_targets() {
        clear_translated_tools_cache();
        let a = cached_tools_fragment("anthropic-openai", SAMPLE, |raw| {
            Ok::<Vec<u8>, String>([b"openai:", raw].concat())
        })
        .expect("openai");
        let b = cached_tools_fragment("anthropic-gemini", SAMPLE, |raw| {
            Ok::<Vec<u8>, String>([b"gemini:", raw].concat())
        })
        .expect("gemini");
        assert_ne!(a.as_ref(), b.as_ref());
    }

    #[test]
    fn builds_once_per_tool_set() {
        clear_translated_tools_cache();
        let tools_raw = br#"[{"name":"builds_once","input_schema":{"type":"object"}}]"#;
        let builds = AtomicUsize::new(0);
        for _ in 0..3 {
            let _ = cached_tools_fragment("test-builds-once", tools_raw, |_| {
                builds.fetch_add(1, Ordering::SeqCst);
                Ok::<Vec<u8>, String>(br#"[{"name":"builds_once"}]"#.to_vec())
            })
            .expect("build");
        }
        assert_eq!(builds.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn skips_oversized_fragments() {
        clear_translated_tools_cache();
        let tools_raw = br#"[{"name":"oversized","input_schema":{"type":"object"}}]"#;
        let builds = AtomicUsize::new(0);
        for _ in 0..2 {
            let fragment = cached_tools_fragment("test-oversized", tools_raw, |_| {
                builds.fetch_add(1, Ordering::SeqCst);
                Ok::<Vec<u8>, String>(vec![b'x'; MAX_CACHED_TOOLS_FRAGMENT_BYTES + 1])
            })
            .expect("build");
            assert_eq!(fragment.len(), MAX_CACHED_TOOLS_FRAGMENT_BYTES + 1);
        }
        assert_eq!(
            builds.load(Ordering::SeqCst),
            2,
            "oversized fragment must not be retained"
        );
    }
}
