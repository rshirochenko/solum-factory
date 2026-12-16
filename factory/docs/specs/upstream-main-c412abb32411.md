# Upstream sync Spec — `main@c412abb32411`

| Field | Value |
|---|---|
| Status | Gate approved; single-PR mirror of 3 commits + watermark |
| Upstream | [`weave-os/router`](https://github.com/weave-os/router) |
| Range | `da61f08503d9` → `c412abb32411` |
| Nearest formal tag | `router-v0.2.46` (tag SHA is npm-only; Solum watermark advances to head SHA) |
| Tracking | GitHub issue #218 |
| Spec date | 2026-12-16 |

## Gate (confirmed)

Preserve locked Solum boundaries:

- Pure Rust router runtime (axum 0.8 + tokio + sqlx)
- Zero Node.js in product or CI for the router surface
- Zero Python in router runtime/sidecars (`validate_factory.py` / sync scripts OK)
- Single squashed sqlx baseline (`backend/db/migrations/0001_solum_init.{up,down}.sql`); forward-only sqlx if schema grows
- Telemetry: Cloudflare + PostHog only (no OpenTelemetry / Prometheus product surface)
- No managed Weave SaaS: subscription pools, credit ledger, GCP PubSub/GCS

## Commit disposition

Checker listed **3** updates. Implement all three in this PR (no sub-issues).

### Mirror

| NN | Upstream SHA | Summary | Solum crates | Gate | Notes |
|---|---|---|---|---|---|
| 01 | `2da9e18bb5c6` | Share buffered Responses classification across settlement and rendering (#3295) | `router-translate` | `mirror` | Checker also listed `router-classifier`; no classifier crate change — "classification" is the translate-local `bufferedChatCompletion` cache. |
| 02 | `3e321701970d` | Join provider `data:` fields across stream consumers and rewrites (#3296) | `router-sse`, `router-telemetry`, `router-translate`, `router-providers`, `router-serving` | `mixed` | Port `ParseJSONEvent` / `ReplaceJSONData` / `EncodeDataValue` + bare `data` field join. Skip billing / weave_cost / credit-ledger golden assertions. |
| 03 | `c412abb32411` | Prove native Responses retry and cut behavior (#3297) | `router-sse`, `router-serving` | `mirror` | Upstream is Docker/Python smoke + mitmproxy; Solum ports the proof as pure-Rust tests (no Node/Python tooling). |
| 04 | (watermark) | Advance `factory/.factory/upstream-sync.json` | — | — | Same PR; then close #218 |

### Excluded (non-goals)

From this range / Gate:

- Upstream `scripts/smoke/*.py`, `scripts/agent_checks.py` prove path, Docker mitmproxy (`smoke/mitmproxy/*`)
- Billing / debit ledger / `weave_cost` golden fixtures from #3296
- Node.js / Next.js frontend
- Python HMM / task-domain sidecars
- GCP / hosted-only SaaS (PubSub, GCS, managed billing, subscription pools, credit ledger)
- Upstream 178-file golang-migrate chain
- npm install / Node CI / pnpm tooling

## Behavior to mirror

### 01 — Buffered Responses classification (`2da9e18`)

Upstream caches one `bufferedChatCompletion` parse/empty classification on `ResponsesWriter`, invalidated on `Write` / `ResetAttempt`. Settlement validate returns only `emptyErr` (invalid JSON skips); finalize fails on `parseErr` or `emptyErr`. `chatMessageHasUsableOutput` takes the message JSON node.

Solum subset:

1. `classify_buffered_chat_completion` + cached classification on `BufferedTranslatedCompletion`
2. `chat_message_has_usable_output` for a message `Value`
3. `validate` ↔ empty only; `finalize_check` ↔ parse or empty
4. `reset_attempt` clears buffer + cache
5. Tests: invalid JSON fails only at finalize; classification tracks writes and reset

### 02 — Join provider data fields (`3e32170`)

Upstream replaces first-line-only `ParseEvent` for JSON consumers with `ParseJSONEvent` (join all `data:` / bare `data` fields, then TrimSpace), and adds `EncodeDataValue` / `ReplaceJSONData` for rewrites that must preserve multiline framing.

Solum subset:

1. `parse_json_event` (= multiline join + ASCII TrimSpace on payload)
2. Update multiline join to accept bare `data` lines (empty field)
3. `encode_data_value` / `replace_json_data`
4. Switch `UsageExtractor` to `parse_json_event`
5. Unit tests matching upstream parse/replace cases
6. Skip cost-writer billing / golden ledger fixtures

### 03 — Responses retry / cut proof (`c412abb`)

Upstream Docker smoke proves:

| Case | Upstream attempts | Terminal | Invariants |
|---|---|---|---|
| `empty-then-success` | 2 × `POST …/v1/responses` | `response.completed` | starts with single `response.created`; has `partial` delta; no mid-stream terminal |
| `partial-then-cut` | 1 × `POST …/v1/responses` | `response.failed` | same prefix invariants; cut after partial commit (no failover retry) |

Solum ports the validator + sequence proof as pure Rust (SSE join via `parse_json_event`), plus serving-gate coverage that empty uncommitted streams retry while partial-committed streams refuse failover.

## Crate map

| Area | Crates |
|---|---|
| Buffered classification cache / usable-output helpers | `router-translate` |
| `parse_json_event`, `encode_data_value`, `replace_json_data`, bare `data` join | `router-sse` |
| Usage extractor JSON SSE consumer | `router-telemetry` |
| Responses cut / retry proof tests | `router-sse`, `router-serving` |

## Acceptance

- Pure Rust only; no Node / Python runtime / excluded SaaS paths
- `cargo fmt --check`
- `cargo clippy --workspace --locked -- -D warnings`
- `cargo test --workspace --locked` (or `cargo nextest run --workspace --locked`)
- sqlx migrations remain the single squashed baseline
- Verify with `factory/skills/router-verify` before merge
- Watermark advanced; tracking issue #218 closed via `Fixes #218`

## Watermark target

| Field | Value |
|---|---|
| `last_synced_tag` | `router-v0.2.46` (nearest formal tag) |
| `last_synced_sha` | `c412abb32411cc54357aaf74aa1b9ac5feb53d73` |
| `last_synced_date` | `2026-12-16T00:42:09Z` |
