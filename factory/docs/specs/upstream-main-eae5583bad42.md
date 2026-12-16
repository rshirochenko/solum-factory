# Upstream sync Spec — `main@eae5583bad42`

| Field | Value |
|---|---|
| Status | Gate approved; single-PR mirror of 4 in-scope commits + watermark (billing skipped) |
| Upstream | [`weave-os/router`](https://github.com/weave-os/router) |
| Range | `c412abb32411` → `eae5583bad42` |
| Nearest formal tag | `router-v0.2.46` (tag SHA is npm-only; Solum watermark advances to head SHA) |
| Tracking | GitHub issue #220 |
| Spec date | 2026-12-16 |

## Gate (confirmed)

Preserve locked Solum boundaries:

- Pure Rust router runtime (axum 0.8 + tokio + sqlx)
- Zero Node.js in product or CI for the router surface (deploy `wrangler-action` only)
- Zero Python in router runtime/sidecars (`validate_factory.py` / sync scripts OK)
- Single squashed sqlx baseline (`backend/db/migrations/0001_solum_init.{up,down}.sql`); forward-only sqlx if schema grows
- Telemetry: Cloudflare + PostHog only (no OpenTelemetry / Prometheus product surface)
- No managed Weave SaaS: subscription pools, credit ledger, GCP PubSub/GCS, debit recovery

## Commit disposition

Checker listed **5** updates. Implement the four `mirror` commits (and any Gate-allowed non-billing telemetry from the mixed commit) in this PR. Do **not** file sub-issues.

### Mirror

| NN | Upstream SHA | Summary | Solum crates | Gate | Notes |
|---|---|---|---|---|---|
| 01 | `3b61020826a8` | Keep `previous_response_id` turns on native responses (#3117) | `router-translate`, `router-api`, `router-providers`, `router-serving` | `mirror` | Serving `/v1/responses` with non-empty string `previous_response_id` → native-only OpenAI Responses; reject translated Anthropic. Route-decision projection stays portable. |
| 02 | `1e124eb3e6c7` | Deliver native EOF records and JSON before settlement (#3313) | `router-sse`, `router-telemetry`, `router-providers`, `router-serving`, `router-translate` | `mirror` | Port `StartsJSONBody`, usage early JSON path, EOF tail delimiter delivery / short-write semantics. Skip billing settle, `usage_bypass`, full `NoticeDelivery.FinalizeNativeJSON` SaaS writers. |
| 03 | `3a23b18d05e8` | Preserve parallel tool result order through duplicate coalescing (#3310) | `router-translate`, `router-sse` | `mirror` | Port call-order reordering + coalesce keyed by `(id, call position)` into Anthropic→OpenAI emit. Responses/Gemini emit only where Solum has emitters. |
| 04 | `0e74903178bb` | Settle capped Chat-to-Responses turns before visible output (#3311) | `router-translate`, `router-serving`, `router-api`, `router-sse`, `router-classifier` | `mirror` | `finish_reason == "length"` settles (incomplete / `max_output_tokens`) instead of empty-completion retry. Checker listed classifier; no classifier change expected. |
| 05 | `eae5583bad42` | Recover failed inference debits exactly once (#3312) | — | `mixed` → **skip SaaS** | Managed billing / debit recovery / credit ledger / migration `0182` / subscription allowance — **excluded**. No Solum schema or debit path to mirror. |
| 06 | (watermark) | Advance `factory/.factory/upstream-sync.json` | — | — | Same PR; then close #220 via `Fixes #220` |

### Excluded (non-goals)

From this range / Gate:

- Entire `#3312` debit-recovery / prepaid / subscriber-allowance / billing_boot / sqlc / golang-migrate `0182_*` surfaces
- `AccountingOutcomeAllowanceSettled` and billing-driven telemetry overrides (hosted SaaS)
- Upstream `usage_bypass` credit settle, `streamCostWriter`, billing golden harness assertions from `#3313`
- Full Go `KeepaliveWriter` interval injector / `NoticeDelivery` protocol sink (Solum has encode-only keepalives)
- Node.js / Next.js frontend
- Python HMM / task-domain sidecars
- GCP / hosted-only SaaS (PubSub, GCS, managed billing, subscription pools, credit ledger)
- Upstream 178-file golang-migrate chain
- npm install / Node CI / pnpm tooling

## Behavior to mirror

### 01 — `previous_response_id` native-only (`3b610208`)

Upstream: non-empty string `previous_response_id` on serving conversion → `Requirements.NativeOnly` + report `responses_previous_response_native_only`. Bare route conversion stays portable. Proxy constrains `EnabledProviders` to OpenAI and fails when only a translated provider is available; native body keeps `previous_response_id` on `EndpointResponses`.

Solum subset:

1. `responses_body_has_previous_response_id` / serving helper that marks native-only for non-empty string ids (absent / `""` / null / non-string → portable)
2. `ResponsesRequest.previous_response_id: Option<String>`
3. Serving `/v1/responses`: when set, OpenAI-only failover plan; Anthropic-only → translation-compatible-provider-unavailable
4. OpenAI path with prior id → native `POST /v1/responses` passthrough (not Chat Completions translation)
5. Tests matching upstream portable vs native-only matrix

### 02 — Native EOF / JSON before settlement (`1e124eb3`)

Solum subset:

1. `starts_json_body` (TrimLeft ASCII whitespace; `{` or `[`)
2. `UsageExtractor`: if leftover `starts_json_body`, extract JSON immediately (skip SSE scan)
3. EOF tail: deliver complete trailing SSE records; incomplete tails must not gain a delimiter; Finalize idempotent; propagate short-write / write failures as delivery errors where Solum has a writer
4. Unit tests for JSON-start + tail delivery / short-write
5. Skip: debit settle-even-on-flush-failure, `usage_bypass`, GCP/billing notices

### 03 — Parallel tool result order (`3a23b18d`)

Solum subset:

1. `AnthropicCalls` / `anthropic_messages_in_call_order` (position-stable reorder of `tool_result` blocks)
2. Coalesce duplicates keyed by `(tool_use_id, call position)` when coalescing exists; else order-preserving emit in `anthropic_to_openai_request`
3. Emit tool role messages in call order before deferred non-tool user parts (chat turns)
4. Tests: completion-order results → emit `1,2,3`; split turns / repeated ids; split tool batches

### 04 — Length-capped Chat→Responses settle (`0e749031`)

Solum subset:

1. `responses_has_output_or_cap(has_output, finish_reason)` — true when usable output **or** `finish_reason == "length"`
2. `classify_buffered_chat_completion` uses the helper (no emptyErr on length cap)
3. `reject_empty_openai_chat_completion` / serving settlement honor length cap
4. `/v1/responses` success mapping: length + no visible text → `status: "incomplete"`, `incomplete_details.reason: "max_output_tokens"`, preserve usage / reasoning when present
5. Tests: HiddenReasoningCap buffered; settle-once (no failover retry)

## Crate map

| Area | Crates |
|---|---|
| previous_response_id native-only + report | `router-translate`, `router-api`, `router-providers` |
| `starts_json_body`, EOF tail delivery | `router-sse` |
| Usage JSON early path | `router-telemetry` |
| Tool result call-order / coalesce | `router-translate` |
| Length-cap settlement + incomplete status | `router-translate`, `router-serving`, `router-api` |

## Acceptance

- Pure Rust only; no Node / Python runtime / excluded SaaS paths
- `cargo fmt --check`
- `cargo clippy --workspace --locked -- -D warnings`
- `cargo test --workspace --locked` (or `cargo nextest run --workspace --locked`)
- sqlx migrations remain the single squashed baseline
- Verify with `factory/skills/router-verify` before merge
- Watermark advanced; tracking issue #220 closed via `Fixes #220`

## Watermark target

| Field | Value |
|---|---|
| `last_synced_tag` | `router-v0.2.46` (nearest formal tag) |
| `last_synced_sha` | `eae5583bad4223e46105d4256f29fce365bd7974` |
| `last_synced_date` | `2026-12-16T02:39:07Z` |
