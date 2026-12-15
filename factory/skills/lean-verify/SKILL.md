---
name: lean-verify
description: >
  Lean 4 unbounded proofs for Solum pure routing/cost/failover helpers
  (proofs/lean). Use when editing covered Rust, factory/proofs/lean/**, lean_check,
  or factory/docs/LEAN_VERIFICATION.md. Complements factory/skills/tla-verify (bounded TLC).
---
# Lean verify

Prove properties that must hold for **all sizes / all finite sequences**, where
TLA+'s bounded model checking is not enough. Learner notes:
`factory/docs/LEAN_VERIFICATION.md`. Factory: `factory/factory.yaml` → `x-pstack.leanVerification`.

## Run

```bash
./factory/scripts/lean_check.sh
```

Installs/pins elan toolchain from `factory/proofs/lean/lean-toolchain`, `lake build`,
fails on `sorry`/`admit`, audits `#print axioms` (Lean standard axioms +
`native_decide` trust: `Lean.ofReduceBool`, `Lean.trustCompiler`). No Node.
No Mathlib.

Also run differential Rust tables when covered helpers change:

```bash
cargo test -p router-core --test lean_diff_cost
cargo test -p router-serving --test lean_diff_failover
cargo test -p router-hmm --test lean_diff_selection
cargo test -p router-classifier --test lean_diff_heuristic
```

## Approach

**Faithful Lean models** (not Aeneas/Charon extraction). Charon→Aeneas was
evaluated and deferred: target helpers use `f64` / `async` / `dyn Catalog`,
and CI would need a second Rust toolchain + Mathlib-sized deps. Models cite
Rust file/function; differential tables keep them honest.

## Coverage table

| Rust | Function(s) | Lean module / theorems | Diff test |
|---|---|---|---|
| `backend/crates/router-core/src/catalog/pricing.rs` | `usd_to_micros`, `input_cost_micros`, `output_cost_micros` | `Router.Cost` (`usdToMicros_*`, `tokenCostMicros_*`, `Ledger`/`applyOps_preserves`) | `router-core/tests/lean_diff_cost.rs` |
| `backend/crates/router-serving/src/cost_gate.rs` | budget filter / escalation floor | `Router.Cost.withinBudget_*`, `Router.Routing.meetsEscalationFloor_*` | (cost + routing diffs) |
| `backend/crates/router-serving/src/failover/` | `FailoverPolicy::{new,classify_status}`, executor loop shape | `Router.Failover` (`execute_attempts_bounded`, `no_switch_after_commit`, …) | `router-serving/tests/lean_diff_failover.rs` |
| `backend/crates/router-hmm/src/selection.rs` | `effective_alpha`, `quality_score` | `Router.Hmm` (`effectiveAlpha_bounds`, …) | `router-hmm/tests/lean_diff_selection.rs` |
| `backend/crates/router-classifier/src/heuristic.rs` | `confidence_score`, `sensitivities` | `Router.Classifier` (`confidenceScore_*`, `latencySensitivity_le_100`) | `router-classifier/tests/lean_diff_heuristic.rs` |
| `backend/crates/router-hmm/src/selection.rs` | `target_tier`, `effort_for` | `Router.Routing` | (routing theorems + hmm/classifier diffs) |

**Sync commit SHA** (models + diff tables last aligned):
`d148efb339b1485aea78e6b97fc116b927511a9d` (Lean intro merge). Agents updating
models must refresh this section in the same change.

## Does my change touch covered code?

If you edit any path in the table, `factory/proofs/lean/**`, `scripts/lean_check.sh`,
`factory/skills/lean-verify/**`, `factory/docs/LEAN_VERIFICATION.md`, or `factory/factory.yaml`
`leanVerification`, run `./factory/scripts/lean_check.sh` and the matching
`lean_diff_*` tests. CI job `lean` runs on main and on PRs that touch those
paths.

## Real bug vs modeling error

1. **Rust fails a differential table** while Lean still proves the model —
   code drifted; fix Rust or intentionally update both model + table together.
2. **Lean theorem false for a faithful model of current Rust** — that is a
   **finding**: open a GitHub issue labeled `lean-finding` with a concrete
   counterexample. Do **not** weaken the theorem.
3. **Buggy.*** namespaces** are deliberate broken variants; their
   “property is FALSE” theorems must stay.

## How to update

1. Change the Rust helper (or discover a bug).
2. Adjust the Lean `def` to stay faithful; keep citations in the module header.
3. Update `diff_*` theorems and the Rust `lean_diff_*.rs` tables together.
4. Add/adjust `Buggy` counterexamples if the property's failure mode changes.
5. `./factory/scripts/lean_check.sh` + `cargo test … lean_diff_*`.
6. Refresh the sync SHA note in this skill.

## Buggy variants (proofs must fail for them)

Each module has a `Buggy` namespace with a theorem exhibiting a counterexample
(`usdToMicros_can_be_negative`, `switches_after_commit`,
`effectiveAlpha_can_be_below_floor`, `confidence_can_exceed_95`, …).
