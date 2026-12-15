# Lean 4 verification (learner notes)

Solum uses [Lean 4](https://lean-lang.org/) to prove properties that must hold
for **all sizes** and **all finite operation sequences** — the unbounded
companion to bounded TLA+/TLC under `factory/specs/tla/`.

Run everything with:

```bash
./factory/scripts/lean_check.sh
```

That installs/pins the toolchain from `factory/proofs/lean/lean-toolchain` via
[elan](https://github.com/leanprover/elan), runs `lake build`, rejects any
`sorry`/`admit`, and audits `#print axioms`. Allowed: Lean's standard axioms
(`propext`, `Quot.sound`, `Classical.choice`), none, or the `native_decide`
trust base (`Lean.ofReduceBool`, `Lean.trustCompiler`). No Node. No Mathlib
(keeps CI fast). Agent workflow: `factory/skills/lean-verify/SKILL.md`.

## Approach (and why not Aeneas/Charon)

We evaluated [Charon](https://github.com/AeneasVerif/charon) →
[Aeneas](https://github.com/AeneasVerif/aeneas) (Rust → LLBC → Lean). It is the
right long-term path when extracting **the real MIR**, but for this router it
does not yet pay off in CI:

- The load-bearing cores use `f64`, `async` dispatch, `dyn Catalog`, and
  HashMap-heavy selection — outside the subset Aeneas functionalizes cleanly.
- Charon needs a pinned nightly/compiler setup separate from our stable Rust
  toolchain; Aeneas also tends to pull Mathlib, which blows CI cache time.
- The properties we care about live in **small pure helpers** already.

So this tree uses **faithful Lean models** of those helpers. Each definition
cites the Rust file/function. **Differential tests** in Rust assert the same
numeric / classification tables the Lean `#eval`-style theorems fix
(`diff_*` constants). If Rust drifts, the table test fails; if the model is
wrong, the Lean theorem or the table disagrees — fix the model, never weaken
the property.

## Why these targets?

| Area | Why unbounded Lean (not only TLC) |
|---|---|
| **Cost / budget ledger** | Pricing micros and debit/refund sequences for *any* length — TLC bounds explode. |
| **Failover executor** | Attempt budgets and “no switch after first byte” for *any* candidate list length (TLA+ checks ≤3). |
| **HMM alpha / scores** | Normalized components stay in range for all inputs. |
| **Classifier confidence** | Probabilities / sensitivities stay in `[0,1]`-scaled bounds. |
| **Routing maps** | `target_tier` / `effort_for` / escalation floor are total and deterministic. |

## Properties (one sentence each)

### Cost (`factory/proofs/lean/Router/Cost.lean`)

| Theorem | Harm prevented |
|---|---|
| `usdToMicros_nonneg` / `usdToMicros_zero_of_nonpos` | Negative micros from bad USD paths (underflow billing). |
| `tokenCostMicros_mono_tokens` | More tokens somehow cheaper than fewer (ranking lies). |
| `withinBudget_excludes_overspend` | Cost gate keeping arms that exceed `budget_micros`. |
| `debit_preserves` / `applyOps_preserves` | Any debit/refund sequence pushing spent above limit or “negative”. |

`Buggy.debit` / `Buggy.usdToMicros` / `Buggy.withinBudget` show the properties
are false when the model is broken (counterexample theorems).

> There is **no** shared mutable debit/refund ledger in the self-hosted Rust
> runtime yet. The Lean `Ledger` is the **policy** any future ledger must obey.
> Live pricing clamps are covered by the `usdToMicros` / `tokenCostMicros` models
> of `backend/crates/router-core/src/catalog/pricing.rs`.

### Failover (`factory/proofs/lean/Router/Failover.lean`)

| Theorem | Harm prevented |
|---|---|
| `normalizeMaxAttempts_ge_one` | Zero-attempt policy that never dispatches. |
| `classifyStatus_total` + table | Unclassified HTTP statuses falling through oddly. |
| `execute_attempts_bounded` | Unbounded retries past `min(max_attempts, candidates)`. |
| `execute_terminates` | Non-terminating failover for some list length. |
| `no_switch_after_commit` | Mid-stream provider switch after first byte (garbled SSE / double upstream). |

`Buggy.run` ignores commit and is proved to switch (`switches_after_commit`);
the correct `run` stops on the same trace.

### HMM (`factory/proofs/lean/Router/Hmm.lean`)

| Theorem | Harm prevented |
|---|---|
| `effectiveAlpha_bounds` | Alpha outside `[0.05, 0.95]` → wild quality/price tradeoffs. |
| `qualityScore_le_100` / `ge_15` | Quality component leaving the discrete unit interval. |
| `priceNorm_le_100` | Price norm &gt; 1 scrambling selection. |

### Classifier (`factory/proofs/lean/Router/Classifier.lean`)

| Theorem | Harm prevented |
|---|---|
| `confidenceScore_le_95` / `ge_55` | Confidence outside the documented `[0.55, 0.95]` band. |
| `latencySensitivity_le_100` | Latency weight &gt; 1 after short/image adjustments. |
| `complexityFromScore_total` | Score arms that match no complexity tier. |

### Routing (`factory/proofs/lean/Router/Routing.lean`)

| Theorem | Harm prevented |
|---|---|
| `targetTier_total` / `effortFor_total` | Partial maps that panic or default wrongly. |
| `*_deterministic` | Same facts routing to different arms nondeterministically. |
| `meetsEscalationFloor_*` | Downgrading below the escalation floor under cost pressure. |

## What is NOT covered

- Async I/O, Postgres, Axum handlers, Cloudflare worker.
- Concurrent session-pin races and SSE disconnect (see TLA+).
- Full `select_arm` over the live catalog (f64 + trait objects) — only the
  pure score components / alpha clamps.
- Float rounding edge cases beyond the integer-rate differential tables.
- Aeneas-extracted MIR of the whole workspace.

## How this complements TLA+

| | TLA+/TLC | Lean 4 |
|---|---|---|
| Strength | Every **interleaving** of a small state machine | Every **size** / sequence for pure functions |
| Bounds | Explicit (≤3 candidates, 2 workers, …) | Unbounded `Nat` / lists |
| Code link | NDJSON trace validation (`tla-trace`) | Differential tables + file/function citations |
| Findings | `#41` pin LWW (fixed), `#42` passthrough SSE (fixed) | Open `lean-finding` issues if a theorem is false for current Rust |

Do not weaken a Lean theorem to match buggy Rust — file a `lean-finding` with a
concrete counterexample (same discipline as `tla-finding`).
