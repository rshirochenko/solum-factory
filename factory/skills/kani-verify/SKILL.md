---
name: kani-verify
description: >
  Run and maintain Kani bounded model checks on real Solum Rust helpers
  (cost micros, auth UTF-8 affixes, SSE field strip, failover attempt budget,
  HMM/classifier numeric clamps). Use when editing covered crates, scripts/kani.sh,
  factory/skills/kani-verify, factory/docs/KANI_VERIFICATION.md, or factory.yaml kaniVerification.
---

# Kani verify (Solum Weave Router)

Cold-start skill for agents. Bit-precise model checking of **real Rust** with
[Kani](https://model-checking.github.io/kani/) (CBMC). Complements TLA+
(concurrency models), Lean (unbounded faithful models), and proptest/cargo-fuzz
(random testing). No Node / Python runners.

## One command

```bash
./factory/scripts/kani.sh
```

Pins `kani-verifier` **0.68.0** (`cargo install --locked` + `cargo kani setup`),
then runs every covered package with `-Z function-contracts` and
`--default-unwind 32`. Individual harnesses set `#[kani::unwind(N)]`.

## Sync commit

Harnesses + covered helpers last confirmed at:

```
SYNC_COMMIT: 3e64fa275be042008949bef7b5e69b6aa6660429
```

Move `SYNC_COMMIT` forward **only after** covered functions and harnesses still
match, and `./factory/scripts/kani.sh` is green.

## Coverage table

| Rust file / function | Harness | Bound / notes |
|---|---|---|
| `backend/crates/router-core/src/catalog/pricing.rs` · `usd_to_micros` | `usd_to_micros_never_negative`, `check_usd_to_micros_contract` | Full `f64` bit-patterns; **f64 mul/round partially modeled** — property is sign clamp only |
| `backend/crates/router-core/src/catalog/pricing.rs` · `add_cost_micros` | `add_cost_micros_nonneg_when_inputs_nonneg`, contract | `kani::assume(a,b >= 0)`; saturating sum |
| `backend/crates/router-auth/src/key.rs` · affix indices / `api_token_display_affixes` | `api_token_affix_indices_are_char_boundaries` | Fixed multi-byte token + symbolic `idx`; `#[kani::unwind(16)]` |
| `backend/crates/router-sse/src/parse/json_body.rs` · `sse_field_value` | `sse_field_value_strips_at_most_one_space` | 3 field shapes; `#[kani::unwind(8)]` |
| `backend/crates/router-serving/src/failover/` · `normalize_max_attempts`, `attempt_budget`, `classify_status` | matching proofs + contracts | Pure `usize` / `u16`; no unwind stress |
| `backend/crates/router-hmm/src/selection.rs` · `effective_alpha`, `quality_score` | `effective_alpha_finite_in_band`, `quality_score_discrete_range` | **f64:** `assume(is_finite)`; tiers enumerated |
| `backend/crates/router-classifier/src/heuristic.rs` · `confidence_score_parts` | `confidence_score_parts_bounded` | Bool/u32 inputs; no prompt strings |
| `backend/crates/router-telemetry/src/sink.rs` · micros decomposition | `cost_usd_parts_are_well_formed`, `saturating_session_add_stays_nonneg` | Integer-only (avoids `format!` in CBMC) |

`unsafe` is **forbidden** workspace-wide (`forbid(unsafe_code)`); no unsafe harnesses.

## Does my change touch covered code?

If you edit any path in the table, `scripts/kani.sh`, `factory/skills/kani-verify/**`,
`factory/docs/KANI_VERIFICATION.md`, or `factory/factory.yaml` → `kaniVerification`, run
`./factory/scripts/kani.sh`. CI job `kani` runs on main and on PRs that touch those paths.

## How to run / read a counterexample

```bash
./factory/scripts/kani.sh
# or one harness:
cargo kani -p router-core -Z function-contracts --harness add_cost_micros_nonneg_when_inputs_nonneg
```

On failure, CBMC prints `Failed Checks` with a file:line. Replay as a unit test:

```bash
cargo kani -p <crate> -Z function-contracts --harness <name> \
  --concrete-playback=print
# or --concrete-playback=inplace to insert a #[test] next to the harness
```

## Real bug vs bad harness / assumption

1. **Real bug** — counterexample is a concrete input the production function
   accepts; fix the Rust (prefer saturating / char-boundary / one-space strip)
   and add a regression `#[test]`. Optionally regenerate via `--concrete-playback`.
2. **Bad harness** — assertion stronger than the documented contract, or missing
   `kani::assume` for intentional precondition (e.g. non-negative micros).
   Fix the harness; do **not** weaken a true safety property.
3. **f64 modeling gap** — spurious fail on `sin`/`sqrt`/over-approx; stub or
   narrow the property (we avoid those ops). Document in the coverage table.
4. **Unwind failure** — raise `#[kani::unwind]` or shrink the input bound; do
   not silently `--no-unwinding-checks` in CI.

## Related

- `factory/docs/KANI_VERIFICATION.md` (learner)
- `factory/factory.yaml` → `x-pstack.kaniVerification`
- `factory/skills/tla-verify`, `factory/skills/lean-verify` (and fuzz-verify when merged)
- `factory/skills/router-verify`
