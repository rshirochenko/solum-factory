# Upstream sync Spec — `main@f4b82ebb751f`

| Field | Value |
|---|---|
| Status | Watermark advanced (Solum subset; #166) |
| Upstream | [`weave-os/router`](https://github.com/weave-os/router) |
| Range | `0dd89b915363` → `f4b82ebb751f` |
| Nearest formal tag | `router-v0.2.46` (tag SHA is npm-only; Solum watermark advances to head SHA) |
| Tracking | GitHub issue #141 |
| Spec date | 2026-12-15 |

## Gate (confirmed)

Preserve locked Solum boundaries:

- Pure Rust router runtime (axum 0.8 + tokio + sqlx)
- Zero Node.js in product or CI for the router surface
- Zero Python in router runtime/sidecars (`validate_factory.py` / sync scripts OK)
- Single squashed sqlx baseline (`backend/db/migrations/0001_solum_init.{up,down}.sql`); forward-only sqlx if schema grows
- Telemetry: Cloudflare + PostHog only (no OpenTelemetry / Prometheus product surface)
- No managed Weave SaaS: subscription pools, credit ledger, GCP PubSub/GCS

## Commit disposition

Checker listed 30 updates; several “mirror” classifications are **re-gated excluded** after inspecting paths.

### Excluded (non-goals)

| Upstream SHA | Summary | Why |
|---|---|---|
| `1e0f187a948f` | bump minimatch in `/install/pi-router` | npm / pnpm tooling |
| `1fe648e7bf86` | bump filelock in `/sidecars/task-domain` | Python sidecar |
| `3919fb7b43ed` | npm package → 0.2.45 | npm installer |
| `f983f423ad25` | install case-insensitive git tracking | `install/` shell |
| `7856285c8466` | install tracked-file prefix checks | `install/` shell |
| `2678960427f5` | pi-router comma-delimited tools | `install/pi-router` TypeScript |
| `3533af513d0b` | Claude refresh-token enrollment | subscription pools / managed SaaS |
| `5ca045169001` | install npm endpoint trust / helper | npm installer |
| `b14d2f72ac1e` | npm package → 0.2.46 | npm installer |
| `f4b82ebb751f` | bump filelock in `/bench` | Python bench deps (not router runtime) |
| `1bf1e3123489` | Weave Checks release-tag CI | weave-hosted CI + Python pin script |

### Mirror (ticket-by-ticket)

Ordered oldest → newest for implementation. Titles use `[Upstream router-v0.2.46 NN]`.

| NN | Upstream SHA | Summary | Solum crates | Notes |
|---|---|---|---|---|
| 01 | `d634538ac6c6` | Preserve Gemini `functionResponse` under model role | `router-translate`, `router-classifier` | |
| 02 | `507edac9af42` | Cache translated tool schemas for all targets | `router-translate`, `router-sse` | |
| 03 | `78f35082a801` | Single-pass byte splicing for Responses input cleanup | `router-translate` | |
| 04 | `c2df470627c6` | Single-pass byte splicing for message / Gemini cleanup | `router-translate` | |
| 05 | `0e270e15cec5` | Stop sending sampling params Claude models reject | `router-translate`, `router-core`, `router-serving` | |
| 06 | `b529183ff45b` | Exclude runtime probe handles from TurnRoute JSON | `router-serving` | |
| 07 | `7c5cbf644207` | Multiline SSE usage events in telemetry | `router-telemetry`, `router-sse` | Cloudflare/PostHog only |
| 08 | `5f3da0c59f8c` | Keep policy 403s out of Codex recovery | `router-providers`, `router-serving` | Codex path only; no subscription OAuth SaaS |
| 09 | `ce358a2fe59d` | Clip legacy raw session ids on UTF-8 boundary | `router-sse` / request-context helpers | |
| 10 | `cdb78948788c` | Reject null custom tool input | `router-translate` | |
| 11 | `85d0be03e074` | Reject empty buffered Responses before settlement | `router-serving`, `router-translate` | Skip credit/debit ledger paths |
| 12 | `dbea689221d4` | Keep user text trailing a leading client wrapper | `router-translate` | |
| 13 | `eb256eef3267` | Concentrate bindings + roster eligibility for open models | `router-core`, `router-serving` | Skip OTEL pricing tests / exporters |
| 14 | `77477db329ac` | Clear stale Responses markers; persist escalated session pins | `router-serving`, `router-translate`, `router-sse` | Self-hosted pins; no subscription-pool reroute |
| 15 | `29fd54c2815a` | Assemble Models with nested append for catalog parsers | `router-core` | |
| 16 | `1f9373563d2f` | Weight routing distribution by production bucket mix + eligibility | `router-core`, `router-hmm`, `router-ui` | In-process selection only |
| 17 | `3d6859ba211a` | Admin cross-origin protection, login body cap, atomic IP lockout | `router-ui`, `router-api` | Rust `/ui` + `/admin/v1/*` |
| 18 | `b276f80ffd14` | Enforce provider/gateway policy on `count_tokens`; validate `:model` | `router-api`, `router-providers`, `router-serving` | |
| 19 | `91ca3231ecfd` | Harden JSON nesting depth, `$ref` budget, duplicate top-level keys | `router-translate`, `router-api`, `router-providers`, `router-serving`, `router-classifier` | |
| 20 | (watermark) | Advance `factory/.factory/upstream-sync.json` | — | Depends on 01–19; then close #141 |

## Crate map (summary)

| Area | Crates |
|---|---|
| Translate hardening / perf / Gemini / Claude sampling | `router-translate` (+ callers as needed) |
| Catalog / Concentrate / selection distribution | `router-core`, `router-hmm`, `router-serving` |
| Proxy Responses settlement / markers / TurnRoute | `router-serving`, `router-sse` |
| Codex recovery policy | `router-providers` |
| Admin auth hardening | `router-ui`, `router-api` |
| Anthropic count_tokens / model path | `router-api`, `router-providers`, `router-serving` |
| SSE usage telemetry | `router-telemetry`, `router-sse` |

## Non-goals

- Vendoring `install/` shell, npm, or `install/pi-router`
- Python `/bench` or `/sidecars/**` dependency bumps
- Claude subscription refresh-token enrollment / subscription pools
- Weave Checks pin workflow / weave-hosted CI
- OpenTelemetry / Prometheus exporters
- Credit ledger / debit settlement SaaS
- Expanding sqlx beyond the single squashed baseline unless a mirror truly needs a forward `0002_…` (none expected in this range)

## Acceptance (every mirror ticket)

- Pure Rust only; no Node / Python runtime / excluded SaaS paths
- `cargo fmt --check`
- `cargo clippy --workspace --locked -- -D warnings`
- `cargo test --workspace --locked` (or `cargo nextest run --workspace --locked`)
- sqlx migrations remain the single squashed baseline unless an explicit forward migration is Gate-justified
- Verify with `factory/skills/router-verify` before merge

## Watermark target

After NN 01–19 land (completed via #166):

| Field | Value |
|---|---|
| `last_synced_tag` | `router-v0.2.46` (nearest formal tag) |
| `last_synced_sha` | `f4b82ebb751fe3c35bceb72f1dc3b1bd6f7e4dba` |
| `last_synced_date` | `2026-12-15T00:27:46Z` |

Then close parent tracking issue #141.
