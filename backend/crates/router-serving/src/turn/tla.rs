//! TLA+ session-pin conformance hooks and turn decision flags.

pub(super) struct TurnFlags {
    pub(super) sticky_hit: bool,
    pub(super) pin_dropped: bool,
    pub(super) force_honoured: bool,
    pub(super) cost_gate_applied: bool,
}

#[inline(always)]
pub(super) fn tla_pin_event(event: &str, turn_count: i64, pin_present: bool) {
    #[cfg(feature = "tla-trace")]
    {
        use serde_json::json;
        router_tla_trace::emit(
            event,
            "session_pin",
            router_tla_trace::fields_from(&[
                ("turnCount", json!(turn_count)),
                ("pinPresent", json!(pin_present)),
                ("worker", json!(router_tla_trace::worker())),
            ]),
        );
    }
    #[cfg(not(feature = "tla-trace"))]
    {
        let _ = (event, turn_count, pin_present);
    }
}
