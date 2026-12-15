//! Turn decision finishing helpers.

use std::time::Instant;

use router_core::{Catalog, Decision};
use tracing::debug;

use crate::ordinal_tail_shadow::{tier_to_ordinal_group, OrdinalTailShadow};
use crate::types::{TurnDecision, TurnSource};

use super::tla::TurnFlags;

/// Resolve the ordinal pin group for a stay decision: prefer a non-empty
/// `policy_group`, else catalog tier. Empty `Some("")` must fall through so
/// `delete !` in the emptiness filter cannot pin an invalid blank group.
pub(super) fn resolve_shadow_pin_group(stay: &Decision, catalog: &dyn Catalog) -> Option<String> {
    stay.metadata
        .as_ref()
        .and_then(|m| m.policy_group.as_deref())
        .filter(|g| !g.is_empty())
        .map(str::to_string)
        .or_else(|| {
            catalog
                .by_id(&stay.model)
                .and_then(|m| tier_to_ordinal_group(m.tier).map(str::to_string))
        })
}

pub(super) fn finish(
    decision: Decision,
    source: TurnSource,
    started: Instant,
    flags: TurnFlags,
    ordinal_tail_shadow: Option<OrdinalTailShadow>,
) -> TurnDecision {
    let route_latency_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    debug!(
        model = %decision.model,
        provider = %decision.provider,
        ?source,
        route_latency_ms,
        sticky_hit = flags.sticky_hit,
        "turn decision"
    );
    TurnDecision {
        decision,
        source,
        sticky_hit: flags.sticky_hit,
        pin_dropped: flags.pin_dropped,
        force_honoured: flags.force_honoured,
        cost_gate_applied: flags.cost_gate_applied,
        route_latency_ms,
        ordinal_tail_shadow,
    }
}
