# Upstream sync Spec — `main@da61f08503d9`

| Field | Value |
|---|---|
| Status | Gate approved; single-ticket mirror + watermark in this PR |
| Upstream | [`weave-os/router`](https://github.com/weave-os/router) |
| Range | `bc8dc817f277` → `da61f08503d9` |
| Nearest formal tag | `router-v0.2.46` (tag SHA is npm-only; Solum watermark advances to head SHA) |
| Tracking | GitHub issue #212 |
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

Checker listed **1** update; Gate classification `mirror`.

### Mirror

| NN | Upstream SHA | Summary | Solum crates | Notes |
|---|---|---|---|---|
| 01 | `da61f08503d9` | Preserve completed conversation turns before retry (#3252) | `router-serving`, `router-translate`, `router-sse` | Native Responses empty-terminal exception when a conversation ref is present; honor `response.completed` (incl. missing nested status) and effective HTTP status. Skip billing / debit ledger assertions from upstream wire tests. |
| 02 | (watermark) | Advance `factory/.factory/upstream-sync.json` | — | Same PR (only one mirror ticket); then close #212 |

### Excluded (non-goals)

None in this range. Prior Gate exclusions remain:

- Node.js / Next.js frontend
- Python HMM / task-domain sidecars
- GCP / hosted-only SaaS (PubSub, GCS, managed billing, subscription pools, credit ledger)
- Upstream 178-file golang-migrate chain
- npm install / Node CI / pnpm tooling

## Behavior to mirror

Upstream bug: empty `output: []` Responses that nevertheless complete a **conversation** turn were treated as `upstream_empty_completion`, triggering failover retry and double-appending input into the conversation ledger.

Solum subset (pure helpers + settlement gate; no full Go `ResponsesWriter` HTTP stack):

1. Detect a conversation ref on the Responses body: non-empty string `conversation`, or object with non-empty `conversation.id` (null / missing / empty → no preserve).
2. When a ref is present, set `preserve_native_conversation_completion` on notice / writer state (`router-sse` prelude path + `router-translate` writer state).
3. Native empty-terminal validation:
   - **SSE:** `response.completed` with absent or `"completed"` nested status is allowed when preserve is on (even with empty usable output). Incomplete / contradictory status still reject.
   - **Buffered JSON:** preserve only when status is explicitly `"completed"`, HTTP status is success-class (2xx), body is valid JSON, and preserve is on. Upstream HTTP error status overrides a 200 WriteHeader before preserve.
4. `router-serving` maps reject → retryable empty-completion `AttemptFailure`; preserve → settle without retry.

## Crate map

| Area | Crates |
|---|---|
| Native empty-terminal + preserve helpers / writer flag | `router-translate` |
| Conversation-ref detection on Responses prelude / notice caps | `router-sse` |
| Settlement gate + conversation replay decision tests | `router-serving` |

## Acceptance

- Pure Rust only; no Node / Python runtime / excluded SaaS paths
- `cargo fmt --check`
- `cargo clippy --workspace --locked -- -D warnings`
- `cargo test --workspace --locked` (or `cargo nextest run --workspace --locked`)
- sqlx migrations remain the single squashed baseline
- Verify with `factory/skills/router-verify` before merge
- Watermark advanced; tracking issue #212 closed via `Fixes #212`

## Watermark target

| Field | Value |
|---|---|
| `last_synced_tag` | `router-v0.2.46` (nearest formal tag) |
| `last_synced_sha` | `da61f08503d9257e0d4ac1338c36e0b7e952ffb1` |
| `last_synced_date` | `2026-12-15T22:24:25Z` |
