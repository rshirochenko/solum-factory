//! Serializable turn route (upstream `routingpolicy.TurnRoute`).
//!
//! Runtime probe handles (`cooldown_probe_releases`, `overload_probe`) must never
//! enter JSON used for route handoff / persistence. Mirrors upstream
//! `weave-os/router@b529183` (`json:"-"` on `CooldownProbeReleases` /
//! `OverloadProbe`).

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use router_core::Decision;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Opaque cooldown probe release handle (upstream `func()`).
///
/// Not JSON-serializable; held only for in-process cleanup via
/// [`TurnRoute::release_cooldown_probes`].
#[derive(Default)]
pub struct CooldownProbeRelease {
    release: Option<Box<dyn FnOnce() + Send>>,
}

impl std::fmt::Debug for CooldownProbeRelease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CooldownProbeRelease")
            .field("pending", &self.release.is_some())
            .finish()
    }
}

impl CooldownProbeRelease {
    /// Wrap a one-shot release callback.
    pub fn from_fn<F>(f: F) -> Self
    where
        F: FnOnce() + Send + 'static,
    {
        Self {
            release: Some(Box::new(f)),
        }
    }

    /// True while the release callback has not yet run.
    pub fn is_pending(&self) -> bool {
        self.release.is_some()
    }

    fn run(mut self) {
        if let Some(release) = self.release.take() {
            release();
        }
    }
}

/// Runtime overload / circuit-breaker probe handle (upstream `breaker.Probe`).
///
/// Contains process-local state that must not round-trip through JSON.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OverloadProbe {
    pub model: String,
}

/// Serving-side turn route blob (subset of upstream `TurnRoute`).
///
/// Serializable fields are safe for handoff JWTs / persistence. Probe handles
/// are skipped by serde so minting never fails on live releases.
#[derive(Debug, Serialize, Deserialize)]
pub struct TurnRoute {
    pub decision: Decision,
    pub installation_id: Uuid,
    pub sticky_hit: bool,
    pub cooldown_probes: BTreeMap<String, DateTime<Utc>>,
    /// Runtime-only cooldown probe releases — never serialized (`json:"-"`).
    #[serde(skip)]
    pub cooldown_probe_releases: Vec<CooldownProbeRelease>,
    /// Runtime-only overload probe — never serialized (`json:"-"`).
    #[serde(skip)]
    pub overload_probe: Option<OverloadProbe>,
}

impl Default for TurnRoute {
    fn default() -> Self {
        Self {
            decision: Decision::new("", "", ""),
            installation_id: Uuid::nil(),
            sticky_hit: false,
            cooldown_probes: BTreeMap::new(),
            cooldown_probe_releases: Vec::new(),
            overload_probe: None,
        }
    }
}

impl TurnRoute {
    /// Invoke and clear all cooldown probe release handles.
    pub fn release_cooldown_probes(&mut self) {
        for release in std::mem::take(&mut self.cooldown_probe_releases) {
            release.run();
        }
    }

    /// Serialize for handoff / persistence. Probe handles are omitted.
    pub fn to_json_value(&self) -> Result<serde_json::Value, serde_json::Error> {
        serde_json::to_value(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };

    fn sample_decision() -> Decision {
        Decision::new("anthropic", "claude-opus-5-5", "hmm_policy")
    }

    #[test]
    fn turn_route_json_omits_runtime_probe_handles() {
        let now = DateTime::parse_from_rfc3339("2026-12-10T12:00:00Z")
            .expect("fixture time")
            .with_timezone(&Utc);
        let installation_id = Uuid::parse_str("11111111-1111-1111-1111-111111111111").unwrap();
        let route = TurnRoute {
            decision: sample_decision(),
            installation_id,
            sticky_hit: true,
            cooldown_probes: BTreeMap::from([(
                "claude-opus-5-5".to_string(),
                now + chrono::Duration::minutes(1),
            )]),
            cooldown_probe_releases: vec![CooldownProbeRelease::from_fn(|| {})],
            overload_probe: Some(OverloadProbe {
                model: "claude-opus-5-5".to_string(),
            }),
        };

        assert!(
            route.cooldown_probe_releases[0].is_pending(),
            "live release handles must remain pending until release_cooldown_probes"
        );

        let value = route
            .to_json_value()
            .expect("minting with live probe releases must not fail JSON marshaling");
        let obj = value.as_object().expect("route object");

        assert!(
            !obj.contains_key("cooldown_probe_releases"),
            "CooldownProbeReleases must not appear in JSON"
        );
        assert!(
            !obj.contains_key("overload_probe"),
            "OverloadProbe must not appear in JSON"
        );
        assert!(obj.contains_key("cooldown_probes"));
        assert_eq!(
            obj.get("decision")
                .and_then(|d| d.get("model"))
                .and_then(|m| m.as_str()),
            Some("claude-opus-5-5")
        );
        // Serialization must not clear runtime handles.
        assert!(route.cooldown_probe_releases[0].is_pending());
    }

    #[test]
    fn turn_route_json_omits_overload_probe_without_cooldown_releases() {
        let route = TurnRoute {
            decision: sample_decision(),
            installation_id: Uuid::nil(),
            overload_probe: Some(OverloadProbe {
                model: "claude-opus-5-5".to_string(),
            }),
            ..TurnRoute::default()
        };

        let value = route.to_json_value().expect("serialize");
        let obj = value.as_object().expect("route object");
        assert!(!obj.contains_key("overload_probe"));
        assert!(!obj.contains_key("cooldown_probe_releases"));
    }

    #[test]
    fn turn_route_deserialize_ignores_legacy_probe_fields() {
        let installation_id = Uuid::parse_str("22222222-2222-2222-2222-222222222222").unwrap();
        let legacy = serde_json::json!({
            "decision": {
                "provider": "anthropic",
                "model": "claude-opus-5-5",
                "effort": "",
                "reason": "hmm_policy",
                "metadata": null
            },
            "installation_id": installation_id,
            "sticky_hit": false,
            "cooldown_probes": {},
            "cooldown_probe_releases": null,
            "overload_probe": { "model": "claude-opus-5-5" }
        });

        let decoded: TurnRoute =
            serde_json::from_value(legacy).expect("legacy probe keys must be ignored");
        assert_eq!(decoded.decision.model, "claude-opus-5-5");
        assert!(decoded.cooldown_probe_releases.is_empty());
        assert!(decoded.overload_probe.is_none());
        assert_eq!(decoded.installation_id, installation_id);
    }

    #[test]
    fn from_fn_is_pending_unlike_default() {
        assert!(CooldownProbeRelease::from_fn(|| {}).is_pending());
        assert!(!CooldownProbeRelease::default().is_pending());
    }

    #[test]
    fn release_cooldown_probes_runs_handles() {
        let fired = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&fired);
        let mut route = TurnRoute {
            decision: sample_decision(),
            cooldown_probe_releases: vec![CooldownProbeRelease::from_fn(move || {
                flag.store(true, Ordering::SeqCst);
            })],
            ..TurnRoute::default()
        };

        assert!(route.cooldown_probe_releases[0].is_pending());
        route.release_cooldown_probes();
        assert!(fired.load(Ordering::SeqCst));
        assert!(route.cooldown_probe_releases.is_empty());
    }

    #[test]
    fn round_trip_preserves_serializable_fields_only() {
        let now = Utc::now();
        let route = TurnRoute {
            decision: sample_decision(),
            installation_id: Uuid::new_v4(),
            sticky_hit: true,
            cooldown_probes: BTreeMap::from([("m".to_string(), now)]),
            cooldown_probe_releases: vec![CooldownProbeRelease::from_fn(|| {})],
            overload_probe: Some(OverloadProbe {
                model: "m".to_string(),
            }),
        };

        let encoded = serde_json::to_string(&route).expect("encode");
        let decoded: TurnRoute = serde_json::from_str(&encoded).expect("decode");
        assert_eq!(decoded.decision, route.decision);
        assert_eq!(decoded.installation_id, route.installation_id);
        assert_eq!(decoded.sticky_hit, route.sticky_hit);
        assert_eq!(decoded.cooldown_probes, route.cooldown_probes);
        assert!(decoded.cooldown_probe_releases.is_empty());
        assert!(decoded.overload_probe.is_none());
    }
}
