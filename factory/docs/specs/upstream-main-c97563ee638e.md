# Upstream sync Spec — `main@c97563ee638e`

| Field | Value |
|---|---|
| Status | Gate approved; single-PR mirror of 7 in-scope commits + watermark |
| Upstream | [`weave-os/router`](https://github.com/weave-os/router) |
| Range | `eae5583bad42` → `c97563ee638e` |
| Nearest formal tag | `router-v0.2.46` (tag SHA is npm-only; Solum watermark advances to head SHA) |
| Tracking | GitHub issue #230 |
| Spec date | 2026-12-29 |

## Gate (confirmed)

Preserve locked Solum boundaries:

- Pure Rust router runtime (axum 0.8 + tokio + sqlx)
- Zero Node.js in product or CI for the router surface (deploy `wrangler-action` only)
- Zero Python in router runtime/sidecars (`validate_factory.py` / sync scripts OK)
- Single squashed sqlx baseline (`backend/db/migrations/0001_solum_init.{up,down}.sql`); forward-only sqlx if schema grows
- Telemetry: Cloudflare + PostHog only (no OpenTelemetry / Prometheus product surface)
- No managed Weave SaaS: subscription pools, credit ledger, GCP PubSub/GCS, debit recovery

## Commit disposition

Checker listed **7** updates, all `mirror`. Implement all seven in this PR (no sub-issues). Skip install/bench/export/golden SaaS fixtures from mixed catalog commit; port only pure-Rust catalog / aliases / tests.

### Mirror

| NN | Upstream SHA | Summary | Solum crates | Gate | Notes |
|---|---|---|---|---|---|
| 01 | `6c8b797c17b2` | Seven tool-capable catalog models (#3319) | `router-core` | `mirror` | Add 7 models (3 HMM roster + 4 force-only) + aliases + price tests. Skip Node install/pricing generated TS, bench JSON, proxy goldens. |
| 02 | `bf02c7d13abb` | Fail Anthropic stream on in-band upstream error (#3119) | `router-translate`, `router-sse` | `mirror` | OpenAI `error` frame / `finish_reason: "error"` → upstream failure with mapped status; Anthropic error type for 4xx. |
| 03 | `3ab7c5327c9e` | Per-provider request prep / usage on failover (#3140) | `router-serving` | `mirror` | Port `dispatch_by_provider` attempt cache: prepare once per provider, restore cross-format flag, reject ineligible translation targets. Skip SaaS usage_bypass / golden ladder. |
| 04 | `806339bcca43` | Keep full history when handover summary truncated (#3317) | `router-serving` | `mirror` | Anthropic summary `stop_reason` in `{max_tokens, model_context_window_exceeded}` → fallback to full history (no rewrite). |
| 05 | `0f5c3cff9324` | Keep SSE metadata out of usage accounting (#3318) | `router-telemetry`, `router-sse` | `mirror` | Ignore `: `/`id: `/`event: ` metadata JSON; pending incomplete SSE is read-only until framed; JSON after keepalive. |
| 06 | `7115d1912a20` | Same-binding retry deadline (#3209) | `router-serving` / `router-providers` | `mirror` | 10s retry-start budget begins before Prepare; delay must leave time to start; expired retry fails with prior attempt error. |
| 07 | `c97563ee638e` | Preserve filtered Responses terminals (#3249) | `router-translate`, `router-api` | `mirror` | Chat `content_filter` → Responses `incomplete` / `incomplete_details.reason: content_filter` (with length → `max_output_tokens`). |
| 08 | (watermark) | Advance `factory/.factory/upstream-sync.json` | — | — | Same PR; close #230 via `Fixes #230` |

### Excluded (non-goals)

- Node install scripts / `pricing.generated.ts` / bench prices JSON / `export/model_catalog.json`
- Proxy golden fixtures for subscription pools / usage_bypass / SaaS ladders
- Managed billing / credit ledger / GCP / PubSub / GCS
- Upstream 178-file golang-migrate chain
- Full Go `NoticeDelivery` / keepalive injector SaaS writers
- npm / Node CI / pnpm tooling
- Python HMM sidecars

## Behavior to mirror

### 01 — Seven tool-capable models (`6c8b797c17b2`)

| Model | Mode | Primary provider | Input/Output $/1M | Cache read $ |
|---|---|---|---|---|
| `deepseek/deepseek-v4.1-flash-1214` | HMM roster | fireworks | 0.15 / 0.60 | 0.003 |
| `qwen/qwen4-35b-a3b` | HMM roster | deepinfra | 0.06 / 0.36 | 0.003 |
| `stepfun/step-5` | HMM roster | together | 1.00 / 2.70 | 0.10 |
| `meta/muse-ember-1.1` | force-only | openrouter | 0.07 / 0.35 | 0.002 |
| `inclusionai/ling-3.2-air` | force-only | openrouter | 0.50 / 1.00 | 0.05 |
| `z-ai/glm-5.4` | force-only | openrouter | 1.40 / 4.40 | 0.26 |
| `qwen/qwen3.8-flash-next` | force-only | openrouter | 0.15 / 0.50 | 0.03 |

Aliases: short ids → canonical catalog ids. All `supports_tools: true`.

### 02 — Anthropic stream in-band error (`bf02c7d13abb`)

1. Detect OpenAI stream payload with `error` object or `choices[0].finish_reason == "error"`
2. Map status from numeric `error.code` (400–599) or known code/type → 400/401/403/404/429 else 502
3. Before output: return as upstream error (failover-eligible); after output: emit Anthropic `error` event
4. 4xx Anthropic error type → `invalid_request_error` (not only 400)

### 03 — Per-provider prep cache (`3ab7c5327c9e`)

1. `dispatch_by_provider`: build attempt once per exact provider id; restore `cross_format` on switch
2. Reject providers outside translation allowlist without building
3. Failed lazy fallback build restores prior `cross_format`
4. Rescue / primary start resets cross-format to fresh

### 04 — Handover truncation (`806339bcca43`)

`summary_truncated_stop_reason(stop_reason)` true for `max_tokens` / `model_context_window_exceeded` → do not rewrite history; `FallbackToFullHistory`.

### 05 — SSE metadata out of usage (`0f5c3cff9324`)

1. Comment / `id:` / `event:` lines carrying usage-looking JSON must not change tokens
2. Incomplete trailing SSE `data:` may be peeked for tokens/finish signals without committing
3. JSON body after keepalive comment still accounts
4. Incomplete JSON before delimiter must not replace prior usage

### 06 — Same-binding retry deadline (`7115d1912a20`)

1. `sameBindingRetryBudget` (10s) starts before first Prepare
2. After Prepare, if retry index > 0 and now ≥ deadline → fail with prior attempt error
3. Retry delay accepted only when `delay < remaining`; wait must finish before deadline

### 07 — Filtered Responses terminals (`c97563ee638e`)

`apply_responses_completion_status`: `content_filter` → incomplete/`content_filter`; `length` without tool calls → incomplete/`max_output_tokens`; else completed. Incomplete must not enter escalation as completed answer.

## Crate map

| Area | Crates |
|---|---|
| Catalog models + aliases | `router-core` |
| OpenAI stream → Anthropic error | `router-translate`, `router-sse` |
| Provider attempt cache | `router-serving` |
| Handover truncation | `router-serving` |
| UsageExtractor framing | `router-telemetry` (+ `router-sse` parse helpers if needed) |
| Same-binding retry budget | `router-serving` |
| Responses filter/length terminals | `router-translate`, `router-api` |

## Acceptance

- Pure Rust only; no Node / Python runtime / excluded SaaS paths
- `cargo fmt --check`
- `cargo clippy --workspace --locked -- -D warnings`
- `cargo test --workspace --locked` (or `cargo nextest run --workspace --locked`)
- sqlx migrations remain the single squashed baseline
- Verify with `factory/skills/router-verify` before merge
- Watermark advanced; tracking issue #230 closed via `Fixes #230`

## Watermark target

| Field | Value |
|---|---|
| `last_synced_tag` | `router-v0.2.46` (nearest formal tag) |
| `last_synced_sha` | `c97563ee638e12d6f3611822f8e6d8040b9ae952` |
| `last_synced_date` | `2026-12-17T06:23:28Z` |
