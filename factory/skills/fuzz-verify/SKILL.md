---
name: fuzz-verify
description: >
  Run and extend property-based (proptest) and fuzz (cargo-fuzz) coverage for the
  Weave Router Rust port. Use when changing parsers, scoring/HMM selection,
  cost/budget math, auth crypto/headers, config parsing, schema strictify, SSE,
  or Worker JSON helpers — or when a fuzz-finding issue needs reproduce/minimize.
---

# Fuzz + property verify

Pure Rust only. **No Node.** Python is allowed only for `validate_factory.py`.

Sync commit (coverage table last refreshed): `8c1cf8694101e563452e708291b0ae663de2f8df` (update after substantive coverage edits).

## When to use

- Diff touches a **Covered path** below
- Adding a new parser / invariant-critical surface
- Triaging a `fuzz-finding` GitHub issue
- After deliberate harness changes (before merge)

## How to tell if a change is covered

1. Match edited files against the **Coverage table**.
2. Or: `git diff --name-only origin/main...HEAD` and intersect with paths in this skill.
3. If covered → run the matching `cargo test -p <crate> --test properties` and, for parser crates, `./factory/scripts/fuzz.sh <target> 60`.

## How to run

```bash
# Property tests (part of normal CI / router-verify)
cargo test --workspace
# Focus one crate; raise cases:
PROPTEST_CASES=1024 cargo test -p router-sse --test properties

# Fuzz smoke (~60s × each target; needs nightly + cargo-fuzz)
./factory/scripts/fuzz.sh smoke
./factory/scripts/fuzz.sh sse_parser 300
./factory/scripts/fuzz.sh list
```

## Reproduce / minimize a crash

```bash
# Re-run the crashing input (path printed by libFuzzer / uploaded artifact)
cargo +nightly fuzz run sse_parser fuzz/artifacts/sse_parser/crash-<hash>

# Minimize
cargo +nightly fuzz tmin sse_parser fuzz/artifacts/sse_parser/crash-<hash>

# Prefer committing a minimized seed under fuzz/corpus/<target>/ and a
# regression under backend/crates/<crate>/proptest-regressions/ when a property failed.
```

## Add a target

1. Prefer a **property** in `backend/crates/<crate>/tests/properties.rs` (runs on stable CI).
2. For untrusted bytes/JSON, add `fuzz/fuzz_targets/<name>.rs`, register `[[bin]]` in `fuzz/Cargo.toml`, seed `fuzz/corpus/<name>/`, optional `fuzz/dictionaries/`.
3. Append the target to `TARGETS` in `scripts/fuzz.sh` and the matrix in `.github/workflows/fuzz.yml`.
4. Update this coverage table + `factory/docs/FUZZ_AND_PROPERTY_TESTING.md`.
5. Prove the harness can fail: temporarily break the invariant, show red, revert.

## Real bug vs bad generator

| Signal | Likely |
|---|---|
| Minimal input is realistic production shape; invariant is documented | **Real bug** — fix or open `fuzz-finding` |
| Failure needs NaN-only floats, multi-GB strings, or contradicts the API contract | **Bad generator** — tighten strategy / filter |
| Flaky under same seed | Check non-determinism (time, RNG); make oracle pure |
| Property asserts implementation detail, not behavior | Rewrite property |

Never weaken a property to silence a real finding.

## Coverage table

| Area | Property / fuzz | Files / functions |
|---|---|---|
| SSE parse/encode | `router-sse` properties: encode↔parse round-trip, chunk-split equivalence, no-panic push; fuzz `sse_parser` | `backend/crates/router-sse/src/parse.rs` — `SseParser::push/finish`, `encode_frame`, `encode_comment`, `encode_done` |
| HMM selection | `router-hmm` properties: `effective_alpha` clamp, score axes ∈[0,1], deterministic `select_arm`, exclusions | `backend/crates/router-hmm/src/selection.rs` |
| Classifier | `router-classifier` properties: domain/sensitivity/confidence bounds, idempotence, token monotonicity; fuzz `classify_prompt` | `backend/crates/router-classifier/src/heuristic.rs`, `client.rs` |
| Pricing / filter | `router-core` properties: `usd_to_micros`, non-neg costs, filter exclusions, Pricing serde round-trip | `backend/crates/router-core/src/catalog/pricing.rs`, `candidates.rs` |
| Cost gate / failover | `router-serving` properties: budget ≤ cap, escalation floor, attempt budget state machine, status oracle | `backend/crates/router-serving/src/cost_gate.rs`, `failover/` |
| Auth | `router-auth` properties: hash/verify, fingerprint lengths, AES-GCM round-trip, header precedence, bearer parse; fuzz `aes_gcm_decrypt`, `bearer_token` | `backend/crates/router-auth/src/{key,encrypt,token}.rs` |
| Telemetry costs | `router-telemetry` properties: saturating session sum model, USD string shape | `backend/crates/router-telemetry/src/sink.rs` |
| Config | `router-config` properties: invalid port/bool Err, mode aliases, DATABASE_URL wins | `backend/crates/router-config/src/lib.rs` |
| Schema strictify | `router-translate` properties: no-panic, bail ⇒ None; fuzz `strictify_schema` | `backend/crates/router-translate/src/strictify.rs` |
| Worker | `router-worker` properties: SSE content-type oracle, parse no-panic; fuzz `worker_openai_chat` | `backend/crates/router-worker/src/{sse_util,translate_util}.rs` |

## Factory registration

`factory/factory.yaml` → `x-pstack.fuzzVerifySkill` + `x-pstack.verificationGates` (`cargo-test-proptest`, `fuzz-smoke`).
