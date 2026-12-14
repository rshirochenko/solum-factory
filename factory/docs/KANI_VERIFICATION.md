# Kani verification (learner notes)

Solum uses [Kani](https://model-checking.github.io/kani/) to prove small
properties on the **real Rust** helpers that price turns, fingerprint keys,
strip SSE fields, budget failover attempts, and clamp classifier/HMM scores.
Unit tests pick examples; Kani asks “for every input in this bound, does it
still hold?”

Run everything with:

```bash
./factory/scripts/kani.sh
```

Pinned `kani-verifier` 0.68.0 + `cargo kani setup`. No Node. Agent workflow:
`factory/skills/kani-verify/SKILL.md`.

## How Kani relates to TLA+ / Lean / proptest| Tool | What it checks | Gap it leaves |
|---|---|---|
| **Kani** (this doc) | Bit-precise properties of real Rust functions (overflow, panic, clamps) | Bounded loops; limited `f64`; not great for async/concurrency |
| **TLA+/TLC** (`factory/docs/TLA_VERIFICATION.md`) | Interleavings of failover / session-pin / SSE lifecycle models | Abstract models, not the Rust text |
| **Lean 4** (`factory/docs/LEAN_VERIFICATION.md`) | Unbounded theorems on faithful models + Rust differential tables | Models can drift; not MIR |
| **proptest / cargo-fuzz** (PR #43) | Random + coverage-guided crashes on parsers and properties | No exhaustive proof inside a bound |

Use them together: Kani for panic/overflow on helpers, fuzz for large
untrusted byte streams, TLA+ for races, Lean for “for all lengths”.

## Why these targets?

| Area | Harm prevented |
|---|---|
| Cost micros (`usd_to_micros`, `add_cost_micros`) | Negative or wrapped billing quantities → under/over charge |
| Auth affixes (`api_token_display_affixes`) | Mid-UTF-8 slice panic on BYOK tokens |
| SSE field strip (`sse_field_value`) | Over-trimming spaces → broken encode↔parse / keepalive |
| Failover budget (`normalize_max_attempts`, `attempt_budget`) | Zero-attempt policy or trying past the plan |
| HMM / classifier clamps | NaN or out-of-range scores steering the wrong arm |
| Telemetry micros math | Wrapping session totals |

## Harnesses (one sentence each)

| Harness | What it says | Harm prevented |
|---|---|---|
| `usd_to_micros_never_negative` | Every `f64` bit-pattern yields `>= 0` micros | Negative ledger entries from NaN/neg USD |
| `add_cost_micros_nonneg_when_inputs_nonneg` | Saturating sum of non-neg micros stays non-neg and ≥ each addend | Debug overflow panics / release wrap to negative budgets |
| `api_token_affix_indices_are_char_boundaries` | `api_token_display_affixes` on a token with `é` at byte 8 never panics and floors mid-codepoint | Process crash fingerprinting non-ASCII BYOK keys |
| `sse_field_value_strips_at_most_one_space` | `sse_field_value` strips at most one leading U+0020 (3 literal shapes) | Values like `"  hello"` collapsing to `"hello"` |
| `normalize_max_attempts_ge_one` | Policy max attempts is always ≥ 1 | Silent zero-dispatch failover |
| `attempt_budget_within_plan` | Tries ≤ plan length and ≤ normalized max | Index past candidates / unbounded retries |
| `classify_status_is_total` | Every `u16` status maps to retryable or not | Fall-through holes in HTTP classification |
| `effective_alpha_finite_in_band` | Finite inputs → alpha in `[0.05, 0.95]` | NaN scores / alpha outside the WII–WPI mix |
| `quality_score_discrete_range` | Tier pairs only produce `{1.0, 0.55, 0.15}` | Impossible quality components |
| `confidence_score_parts_bounded` | `confidence_score_parts` stays in `[0.55, 0.95]` | Confidence > 1 breaking downstream gates |
| `sensitivity_cost_axis_in_unit_interval` | `cost_sensitivity_for_tier` stays in `[0, 1]` | Out-of-range cost axis steering |
| `cost_usd_parts_are_well_formed` | `cost_usd_abs_parts` frac `< 1e6` | Malformed USD string inputs to formatting |
| `saturating_session_add_stays_nonneg` | `accumulate_cost_micros` of ≥0 stays ≥0 | Under-counted session cost |

## Bounds

- Auth: one 16-byte UTF-8 fixture + short-token path via `api_token_display_affixes`; unwind **16**.
- SSE: three literal field strings through `sse_field_value` (not a proof over all `&str`); unwind **8**.
- Cost / failover / telemetry / classifier: full `i64`/`usize`/`u16` or
  `kani::assume` preconditions; contracts via `-Z function-contracts`.
- HMM: finite `f64` assumed; tiers enumerated (not raw floats for quality).
- Default CBMC unwind safety net: **32** (`scripts/kani.sh`).
- Target wall clock for the full script: **under ~10 minutes** (locally ~15s).

## What is NOT covered

- Full SSE stream reassembly across TCP chunks (fuzz/proptest).
- SHA-256 / AES-GCM crypto bodies (too heavy for CBMC here).
- Async `FailoverExecutor::execute` state machine (TLA+ + Lean).
- Catalog DB / sqlx / Axum handlers.
- Exact IEEE-754 `f64` multiply/round precision (`usd_to_micros` only
  asserts non-negativity; see Kani floating-point docs / sqrt caveats).
- Any `unsafe` (workspace `forbid(unsafe_code)`).

## Findings fixed in this pass

1. **UTF-8 fingerprint panic** — `api_token_fingerprint` sliced at fixed byte
   offsets; mid-codepoint BYOK tokens panicked. Fixed with
   `floor_char_boundary` / `ceil_char_boundary` + unit regression.
2. **SSE over-trim** — `event:` / comment lines used `trim_start()`; now
   `sse_field_value` strips one optional U+0020 (same rule as `data:`).
3. **Cost gate sum wrap** — `estimate_turn_cost_micros` used `+` on `i64`;
   now `add_cost_micros` (`saturating_add`) so budgets cannot go negative
   via wrap.

No open `kani-finding` issues from this pass (bugs were small and fixed).
