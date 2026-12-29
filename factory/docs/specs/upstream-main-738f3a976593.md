# Upstream sync Spec — `main@738f3a976593`

| Field | Value |
|---|---|
| Status | Gate-approved mirror (Solum subset; Spec/Breakdown only) |
| Upstream | [`weave-os/router`](https://github.com/weave-os/router) |
| Range | `c97563ee638e` (`router-v0.2.46`) → `738f3a976593` |
| Nearest formal tag | `router-v0.2.46` (no newer formal tag in range; Solum watermark advances to head SHA) |
| Tracking | GitHub issue #248 |
| Spec date | 2026-12-29 |

## Gate (confirmed)

Preserve locked Solum boundaries:

- Pure Rust router runtime (axum 0.8 + tokio + tower/tower-http + reqwest + sqlx)
- Zero Node.js in product or CI for the router surface (deploy workflow `wrangler-action` only)
- Zero Python in router runtime/sidecars (`factory/scripts/validate_factory.py` / sync scripts OK; stdlib-only)
- Single squashed sqlx baseline (`backend/db/migrations/0001_solum_init.{up,down}.sql`); forward-only sqlx if schema grows
- Telemetry: Cloudflare + PostHog only (no OpenTelemetry / Prometheus product surface)
- No managed Weave SaaS: subscription pools, credit ledger, GCP PubSub/GCS
- Do **not** weaken specs, theorems, harnesses, tests, or gates; port equivalent upstream tests unchanged
- New crates (e.g. `sonic-rs`) must pass `cargo deny` licenses/advisories before merge

## Commit disposition

Checker listed **30** updates between `c97563ee638e` and `738f3a976593`. Re-gated below after path inspection.

### Excluded (non-goals)

| Upstream SHA | Summary | Why |
|---|---|---|
| `226171fd80b3` | bump vite in `/frontend` (#3327) | Node / frontend Vite |
| `2fef72c63308` | GCS registry download once (#3402) | GCP / `internal/gcsregistry` SaaS |
| `6b53fa74a042` | HMM classifier resolution in budget (#3383) | Python `sidecars/hmm/**` only |
| `320323c0cdd5` | nightly cassette refresh (#3377) | CI smoke / mitmproxy cassette fixtures only |
| `be78c3e775aa` | OTEL keyed managed-report retry (#3382) | OpenTelemetry managed reporting (Solum: CF + PostHog only) |

### Mixed → mirror pure-Rust subset only

| Upstream SHA | Summary | Solum subset | Skip |
|---|---|---|---|
| `f5f265f215dc` | HMM Gemini embedding refill (#3373) | Rust admission / classifier / in-process HMM contracts (`router-api`, `router-hmm`, `router-classifier`) | Python `sidecars/hmm/**` |
| `aa9ce1142629` | `/list-models` unavailable reasons (#3336) | Force-model / list-models refusal causes in `router-serving` + `router-core` | Credit-ledger / install skill docs |
| `c292dbb153a9` | customer-funded siblings after subscription exhaustion (#3367) | Self-hosted sibling / rescue failover eligibility in `router-providers` + `router-serving` | Subscription-pool goldens / managed billing |

### Mirror (grouped tickets)

Ordered oldest → newest for implementation. Titles use `[Upstream main@738f3a976593 NN]`. Labels: `factory:solum`, `factory:router`, `upstream-sync`, `queue:N`.

| NN | Issue | Queue | Upstream SHAs | Summary | Solum crates |
|---|---|---|---|---|---|
| 01 | #249 | `queue:1` | `1b23b700648b` (#3379), `a9da74b7454e` (#3378), `61b37691f2ac` (#3385) | Translate: minimal reasoning effort, compact nested Anthropic tool text, fit inline screenshots | `router-translate`, `router-api` |
| 02 | #250 | `queue:2` | `2a3e1b2520e9` (#3386), `1faebf284e16` (#3388), `1de3c36921c9` (#3391), `aa9ce1142629` (#3336 subset), `077cb850cf80` (#3394), `3cd9af838270` (#3398) | Serving UX: Devin Desktop history/force-model, model-switch headers, list-models reasons, Codex/Claude subagent pickers, honor client model past context estimate | `router-serving`, `router-translate`, `router-classifier`, `router-providers`, `router-api`, `router-core` |
| 03 | #251 | `queue:3` | `f5f265f215dc` (#3373 subset), `aece3ec1e6c5` (#3381), `9c19ee787ceb` (#3401), `c292dbb153a9` (#3367 subset) | Admission / classifier: Gemini-embedding refill (Rust), ID-token expiry, stop re-reading held release, sibling failover after exhaustion (self-hosted) | `router-api`, `router-classifier`, `router-hmm`, `router-providers`, `router-serving` |
| 04 | #252 | `queue:4` | `c25669378d2e` (#3404), `a4bbc963418e` (#3405), `7fd228132b14` (#3406), `d343204de81f` (#3407), `7483df801a04` (#3408), `c816d027948d` (#3409), `77b7e32101e9` (#3412) | Pre-sonic perf: one-pass tool history/hash/image skip, skip unused request scans, share middleware body, exact JSON member edits + empty arg names | `router-translate`, `router-sse`, `router-telemetry`, `router-serving`, `router-classifier`, `router-api` |
| 05 | #253 | `queue:5` | `fb13e4ea9fd9` (#3414) **alone** | Scan/edit JSON with `sonic-rs` instead of gjson/sjson across path helpers (pure Rust; must pass `cargo deny`) | `router-api`, `router-providers`, `router-serving`, `router-core`, `router-telemetry`, `router-translate`, `router-sse` |
| 06 | #254 | `queue:6` | `884a4f6f2c98` (#3417), `d8dd223ad515` (#3415), `07c6b1831787` (#3418), `738f3a976593` (#3416) | Post-sonic: reuse Responses SSE scanning, Gemini inline image buffer sizing/bounds, keep prompt suggestions out of session history | `router-providers`, `router-sse`, `router-translate`, `router-serving`, `router-core` |
| 07 | #255 | `queue:7` | (watermark) | Advance `factory/.factory/upstream-sync.json` to `738f3a976593`; implementing PR body must say **Fixes #248** | — |

**Dependency order:** 01 → 02 → 03 → 04 → 05 → 06 → 07. Parallelism ≤ 5 only for tickets with no unmet depends-on (issue loop uses `queue:N`). NN 05 (`#3414` sonic) stays on its own — do not fold into neighboring perf tickets. NN 04 should land before sonic so pre-sonic edit/scan behavior is mirrored first; NN 06 depends on sonic APIs.

## Crate map (summary)

| Area | Crates |
|---|---|
| Translate Anthropic/Gemini request shaping | `router-translate`, `router-api` |
| Devin Desktop / force-model / list-models / subagent pickers | `router-serving`, `router-translate`, `router-classifier`, `router-core` |
| Model-switch / continuation headers | `router-providers`, `router-serving`, `router-api` |
| Admission / classifier / in-process HMM | `router-api`, `router-classifier`, `router-hmm` |
| Sibling / rescue failover (self-hosted) | `router-providers`, `router-serving` |
| Request-path + SSE telemetry perf | `router-api`, `router-sse`, `router-telemetry`, `router-serving`, `router-classifier` |
| JSON path scan/edit (`sonic-rs`) | `router-translate` (+ callers in api/providers/serving/core/telemetry/sse) |
| Prompt-suggestion session history | `router-serving`, `router-core` |

## Non-goals

- Node / Next.js `/frontend` (including Vite bumps)
- Python `sidecars/**` and mitmproxy / Docker smoke cassette tooling
- GCP GCS registry / PubSub / hosted billing / subscription pools / credit ledger
- OpenTelemetry / Prometheus exporters or managed OTEL reporting
- Upstream 178-file golang-migrate chain (keep squashed sqlx baseline)
- Advancing the watermark outside NN 07
- Weakening mutation / proof / clippy / test gates to absorb moved code

## Acceptance (every mirror ticket)

- Pure Rust only; no Node / Python runtime / excluded SaaS paths
- Equivalent upstream tests ported (or Solum-native equivalents that preserve behavior); do not delete or soften failing coverage
- `cargo fmt --check`
- `cargo clippy --workspace --locked -- -D warnings`
- `cargo test --workspace --locked` (or `cargo nextest run --workspace --locked`)
- sqlx migrations remain the single squashed baseline unless an explicit forward migration is Gate-justified (none expected in this range)
- Verify with `factory/skills/router-verify` before merge
- If cargo-mutants reports new survivors in moved code, add real tests — never lower thresholds

### Extra for NN 05 (`sonic-rs`)

- `sonic-rs` is pure Rust and allowed **only if** `cargo deny check advisories bans licenses sources` stays green
- Behavior parity with prior gjson/sjson path helpers (lookup / edit / iterate / validate)
- No new Node or CGO bindings

### Extra for NN 07 (watermark)

- Update `factory/.factory/upstream-sync.json` `last_synced_tag` / `last_synced_sha` / `last_synced_date` / `notes`
- Align offline fixtures + `factory/scripts/test_upstream_sync.py` expectations if needed
- PR body: **Fixes #248** (closes parent tracker after mirrors land)
- Do not re-implement mirror tickets in the watermark PR

## Watermark target

After NN 01–06 land, NN 07 sets:

| Field | Value |
|---|---|
| `last_synced_tag` | `router-v0.2.46` (nearest formal tag) |
| `last_synced_sha` | `738f3a976593dff32c41d93436b8592716bb5ba8` |
| `last_synced_date` | `2026-12-28T19:40:49Z` |

Then close parent tracking issue #248.
