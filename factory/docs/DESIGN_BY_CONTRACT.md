# Design-by-contract, SMT routing check, and statecharts

Solum states contracts and state machines of core router logic explicitly:
named pre/post/invariants checked in debug builds and tests (reused as Kani
function contracts), an SMT (Z3) satisfiability check over the routing
catalog, and TLA-aligned state machines with committed Mermaid diagrams.

| Artifact | Path |
|---|---|
| Contract helpers | `backend/crates/router-core/src/contract.rs` |
| SMT encoding + Rust check | `backend/crates/router-core/src/routing_smt.rs` |
| SMT CLI | `backend/crates/router-core/src/bin/smt_routing_check.rs` |
| Checker script | `factory/scripts/smt_routing_check.sh` |
| Failover machine | `backend/crates/router-serving/src/failover_machine.rs` |
| Session-pin machine | `backend/crates/router-core/src/session_pin_machine.rs` |
| SSE lifecycle machine | `backend/crates/router-sse/src/sse_machine.rs` |
| Mermaid (from TLA) | `factory/docs/statecharts/*.mmd` |
| Factory | `factory/factory.yaml` → `x-pstack.designByContract` |
| Skill | `factory/skills/contract-verify/SKILL.md` |

## One command

```bash
./factory/scripts/smt_routing_check.sh
```

Runs the pure-Rust catalog satisfiability check, emits SMT-LIB2 for
`StaticCatalog`, asks Z3 for `sat`, and proves the gate rejects a planted
`unsat` fixture. No Node. No Python runtime.

## Contracts

| Helper | Pre | Post | Enforced by |
|---|---|---|---|
| `usd_to_micros` | — | result ≥ 0 | debug `contract::ensures` + Kani `ensures` |
| `add_cost_micros` | a,b ≥ 0 | result ≥ 0 | debug `requires`/`ensures` + Kani contracts |
| `normalize_max_attempts` | — | result ≥ 1 | same |
| `attempt_budget` | — | ≤ plan ∧ ≤ normalized max | same |
| Failover / SSE machines | step legality | TLA safety invariants | `contract::invariant` / `debug_assert!` |

Kani harnesses use `#[kani::proof_for_contract(...)]` with `-Z function-contracts`
(`./factory/scripts/kani.sh`). Do not weaken predicates to make proofs pass —
fix the code or file a `kani-finding` issue.

## SMT routing-config check

**Property:** every standard request class
`(tier ∈ {Low,Mid,High}) × require_images × require_tools` has at least one
eligible catalog model with a routable provider binding after
`filter_candidates`.

| Mode | What runs |
|---|---|
| Rust | `check_catalog_satisfiable(&StaticCatalog, …)` |
| Z3 | SMT-LIB2 ground encoding (`emit_routing_smtlib`) → `sat` |
| Negative | planted `emit_unsat_fixture_smtlib` → must be `unsat` |

CI installs a pinned Z3 binary (see script / `x-pstack.designByContract.tool`).

## Statecharts

| TLA model | Rust machine | Mermaid |
|---|---|---|
| `Failover.tla` | `FailoverMachine` | `factory/docs/statecharts/failover.mmd` |
| `SessionPin.tla` | `SessionPinMachine` | `factory/docs/statecharts/session_pin.mmd` |
| `SseLifecycle.tla` | `SseLifecycleMachine` | `factory/docs/statecharts/sse_lifecycle.mmd` |

Diagrams are **committed** artifacts generated from the TLA models (regenerate
with pstack `/statechart` locally if needed — CI does not run Node). Code
machines must stay aligned with the TLA variables/actions; TLC +
`tla-trace` remain the concurrency oracle.

## What is *not* here

- Full async `FailoverExecutor` proofs inside Z3 (use TLA+ / Kani helpers).
- Regenerating Mermaid inside CI (would require Node; forbidden).
- Weakening any existing verification gate.

## Fixing findings

1. Unsat routing config → fix the catalog / filters so every class is covered.
2. Contract / Kani failure → fix the helper (saturating math, clamps), add a
   regression test; do not delete the harness.
3. State machine drift from TLA → update Rust transitions or the TLA model
   together; re-run `./factory/scripts/tla_check.sh`.
