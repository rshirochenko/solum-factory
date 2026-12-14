# Fuzz and property-based testing

This document lists every property and fuzz target in plain language. For how to
run, extend, or triage findings, use `factory/skills/fuzz-verify`.

Property tests use [`proptest`](https://docs.rs/proptest) and run in ordinary
`cargo test` (CI Rust job). Raise the case count with `PROPTEST_CASES`.
Fuzz targets use [`cargo-fuzz`](https://github.com/rust-fuzz/cargo-fuzz)
(libFuzzer, nightly) under `fuzz/`, which is **excluded** from the stable
workspace so `cargo test --workspace` never needs nightly.

## Properties (one sentence each)

### router-sse

- **encode_parse_roundtrip** — Encoding an SSE event/data pair and parsing it back yields the same fields.
- **chunk_split_equivalence** — Splitting a valid SSE byte stream at any offset produces the same frames as a single push.
- **push_never_panics** — Feeding arbitrary byte chunks never panics (errors are fine).
- **comment_roundtrip** — Comment frames round-trip through encode → parse.
- **done_sentinel_is_done** — The `[DONE]` encoder always parses as a done frame.

### router-hmm

- **effective_alpha_clamped** — Quality/cost alpha is always in `[0.05, 0.95]` for finite inputs.
- **score_components_normalized** — Quality/price/latency score axes stay in `[0, 1]` and totals stay finite.
- **select_arm_deterministic_and_eligible** — The same inputs pick the same arm, never a hard/automatic exclusion.
- **target_tier_covers_complexity** — Complexity maps only onto Low/Mid/High catalog tiers.

### router-classifier

- **classify_bounds** — Domain is one of five labels; sensitivities ∈ `[0,1]`; confidence ∈ `[0,0.95]`; tokens ≥ 1.
- **classify_idempotent** — Classifying the same request twice returns equal facts.
- **estimated_tokens_monotonic** — Longer ASCII prompts never estimate fewer tokens.

### router-core

- **usd_to_micros_sign_and_nan** — Non-finite or negative USD becomes `0` micros; otherwise micros are ≥ 0.
- **pricing_costs_non_negative** — Non-negative rates and tokens never produce negative micros.
- **filter_respects_exclusions** — Filtered candidates omit excluded ids and honor image/tool requirements.
- **pricing_serde_roundtrip** — `Pricing` JSON encode/decode preserves bit patterns.

### router-serving

- **cost_gate_respects_budget** — When a budget is set, every kept model’s estimate is ≤ that budget.
- **cost_gate_respects_escalation_floor** — Kept models never sit below the configured tier floor.
- **failover_max_attempts_at_least_one** — Constructing a failover policy never allows zero attempts.
- **failover_status_classification** — HTTP status → retryable/non-retryable matches the documented oracle.
- **failover_attempt_budget_sequence** — A sequence of failures never exceeds `max_attempts`.

### router-auth

- **hash_verify_roundtrip** — SHA-256 hex verify accepts the original token and rejects a different one.
- **fingerprint_lengths** — Fingerprint prefix/suffix lengths match the DB schema.
- **hashes_equal_properties** — Constant-time equality is reflexive and length-safe.
- **aes_gcm_roundtrip** — Encrypt then decrypt restores plaintext; wrong AAD or short CT fails.
- **header_precedence** — `x-weave-router-key` wins over Bearer and `x-api-key`.
- **bearer_token_parser** — Only Bearer schemes (any case) yield a token.

### router-telemetry

- **session_cost_saturating_sum** — Session aggregates equal the saturating sum of record micros (model-based ops).
- **format_cost_usd_str_shape** — USD display strings always have six fractional digits.
- **empty_summary_zero** — Empty ops yield the zero summary.

### router-config

- **invalid_port_errors** — Bad `PORT` values error instead of panicking or silently defaulting.
- **valid_port_parses** — Every `u16` port string parses to itself.
- **invalid_bool_errors** — Unknown boolean tokens error.
- **deployment_mode_aliases** — Known mode aliases map to SelfHosted / Managed.
- **database_url_wins** — `DATABASE_URL` wins over incomplete Postgres pieces.
- **incomplete_database_errors** — Partial Postgres env without `DATABASE_URL` errors.

### router-translate

- **strictify_never_panics** — Strictify/close never panic on arbitrary JSON.
- **bail_keywords_reject** — Root bail keywords force `None` from strictify.
- **simple_object_strictifies** — Simple closed object schemas strictify successfully.

### router-worker

- **looks_like_sse_oracle** — Content-Type detection matches the media-type oracle.
- **sse_helpers_nonempty** — Keepalive/done helpers emit non-empty frames.
- **parse_chat_never_panics** — OpenAI/Anthropic JSON parsers return `Result` without panicking.

## Fuzz targets

| Target | Risk surface |
|---|---|
| `sse_parser` | Chunked SSE bytes → `SseParser` |
| `aes_gcm_decrypt` | Malformed / mutated AES-GCM ciphertext + AAD |
| `strictify_schema` | Arbitrary JSON schemas → strictify/close |
| `bearer_token` | Authorization / router key headers |
| `classify_prompt` | Arbitrary prompts + classifier metadata |
| `worker_openai_chat` | Worker JSON parsers + SSE content-type |

Runner: `./factory/scripts/fuzz.sh smoke` (~60s/target, sequential locally) or
`./factory/scripts/fuzz.sh <target> <secs>`. CI PR smoke sets
`FUZZ_SMOKE_PARALLEL=1` for the same 60s/target coverage with concurrent
targets (wall-clock ≈ slowest target + compile; see
`factory/docs/HERMETIC_BUILDS.md`).

## What is not covered

- Full HTTP handlers in `router-api` / Axum routing (covered by smoke + example tests).
- Live upstream provider I/O (`router-providers` wiremock units only).
- Postgres / sqlx query planning and migration semantics.
- Admin UI HTML beyond trivial Worker helpers.
- Timing side-channels beyond “hashes_equal rejects length mismatch”.
- True probabilistic HMM belief updates (this port’s “HMM” is deterministic scoring; no probability simplex to normalize).
- TLA+ specs under `factory/specs/tla/` (owned by a separate verification track).
- Performance / latency SLOs (classifier has a separate unit budget test).

## CI

- Property tests: existing `.github/workflows/ci.yml` `cargo test --workspace`.
- Fuzz smoke: `.github/workflows/fuzz.yml` on PRs touching covered crates.
- Fuzz nightly: scheduled 10 minutes/target; uploads artifacts; opens `fuzz-finding` issues on crash.
