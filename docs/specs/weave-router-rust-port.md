# Stage 1 Spec: Port `weave-os/router` to Rust in `solum-factory`

| Field | Value |
|---|---|
| Status | **Stage 1 — Spec (Planning)** — awaiting Gate approval |
| Spec date | 2026-12-13 |
| Source | [`weave-os/router`](https://github.com/weave-os/router) (Apache-2.0), inspected at shallow clone `/tmp/weave-os-router` |
| Target | [`rshirochenko/solum-factory`](https://github.com/rshirochenko/solum-factory) |
| This run | Research + design + this document only. **No application code. No `factory.yaml` edits. No merge.** |
| Next | Human Gate (Roman) in Grok Bot → file GitHub issues → factory pickup |

---

## 0. Executive verdict (for Gate)

Port the **Go serving + router core** of Weave Router into a **Rust Cargo workspace** inside `solum-factory`, replacing the ping-pong starter as the product surface. **Reuse** the upstream Next.js `frontend/` and Python `sidecars/` (HMM + task-domain) over HTTP rather than rewriting them in Rust. **Do not vendor** the 178 upstream golang-migrate files; instead **squash** the upstream head schema into a clean Solum baseline (`db/migrations/0001_solum_init.up.sql` [+ `.down.sql`]) scoped to self-hosted P0–P3 tables, applied with **sqlx migrate**. Ship in **dependency-ordered GitHub issues** that the factory can pick up after Gate.

**Recommended default strategy for Solum MVP:** self-hosted `hmm_embedding` (or stub classifier) + OpenAI/Anthropic-compatible proxy + session pins + admin basics. Defer managed Weave cloud admission, subscription pools, credit billing, and GCP pubsub/GCS until after MVP smoke is green.

---

## 1. Source inventory (`weave-os/router`)

### 1.1 Scale snapshot

| Metric | Approx. |
|---|---|
| Non-test Go files | ~1,317 |
| Test Go files | ~1,494 |
| Largest packages (non-test `.go`) | `internal/proxy` (~186), `internal/translate` (~147), `internal/credentials` / `internal/auth` (~49 each), `internal/postgres` (~48), `internal/dispatch` (~38), `internal/api/admin` (~41) |
| DB migrations (upstream) | **178** `.up.sql` files (prefixes **0001–0180**, gaps at 0085 and 0146); ~4.3k lines of SQL in ups — **inventory only; Solum does not vendor this chain** |
| DB migrations (Solum target) | **Squashed** baseline `db/migrations/0001_solum_init.{up,down}.sql` via **sqlx migrate** (Gate decision) |
| sqlc (upstream) | `db/sqlc.yml` → **45** query files → `internal/sqlc/` (pgx/v5, sqlc v1.30); Solum regenerates queries against the squashed schema |
| Docs | 29+ operator/contributor docs under `docs/` (33 `.md` files total) |
| License | Apache-2.0 (`LICENSE`) |

### 1.2 Entrypoints (`cmd/`)

| Binary | Path | Role |
|---|---|---|
| **router** | `cmd/router/` | Production HTTP server; wires adapters (Postgres, providers, OTEL, pubsub, strategies) |
| initdb / seed | `cmd/initdb`, `cmd/seed` | Schema bootstrap + local `rk_` key |
| validate-roster | `cmd/validate-roster` | Fail-loud roster↔catalog CI check |
| policyctl / gen\* | `cmd/policyctl`, `cmd/genprices`, `cmd/geninferencepolicy`, `cmd/gencandidaterequirements` | Policy/codegen tooling |
| warmup / replay / verify | `cmd/router-warmup`, `cmd/replay-switch-policy`, `cmd/verify-routing-observations` | Ops / offline evaluation |

Wiring rule (from `CLAUDE.md` / `docs/ROUTER_ARCHITECTURE.md`): **only `cmd/router` constructs concrete adapters**; imports flow inward.

### 1.3 Two-layer architecture (must preserve in Rust)

From `docs/ROUTER_ARCHITECTURE.md`:

| Layer | Question | Ownership |
|---|---|---|
| **Serving** | Which models *can* serve? | Ingress, credentials, candidate filtering, overrides, execution/failover, session store, accounting/telemetry |
| **Router** | Which eligible model *should* serve? | Strategy selection, HMM/decision-model/policy strategies, continuity helpers, planner, escalation floor |

Strategy port:

```go
// internal/router/router.go
type Router interface {
    Route(ctx context.Context, req Request) (Decision, error)
}
```

Serving invokes `Route` only with **already-filtered** `Candidates`, then runs every `Decision` through membership enforcement (`internal/router/candidates`). Strategies must not import serving adapters (auth, billing, postgres, dispatch).

**Important package split (do not conflate in Rust crates):**

| Package | Role |
|---|---|
| `internal/router/policy` | HTTP policy **harness** (`SidecarRouter`, `Decider`, v1/v4/v5 contracts) |
| `internal/routingpolicy` | **Serving-side turn orchestration** (pin reuse, force-model, settle, overrides) that calls `router.Router` as a scorer |
| `internal/policyclient` | HTTP client to HMM/policy sidecars (`/route`, `/v5/classify`; default client timeout **4500ms**, attempt floor **~1800ms**) |

Docs mention `internal/router/sessionstrategy`; **that package does not exist** on current `main` — session/turn strategy wiring lives in `routingpolicy` (`pin_strategy.go`, `session_route.go`).

### 1.4 HTTP endpoints (product surface)

Authoritative list: `docs/ENDPOINTS.md`. Registration: `internal/server/server.go` (`Register` / `RegisterWithFeatures`).

**Inference / routing (parity-critical)**

| Method | Path | Format / notes | Handler package |
|---|---|---|---|
| `POST` | `/v1/messages` | Anthropic Messages, routed + streamed | `internal/api/anthropic` → `proxy` |
| `POST` | `/v1/chat/completions` | OpenAI Chat Completions | `internal/api/openai` |
| `POST` | `/v1/responses` | OpenAI Responses | `internal/api/openai` |
| `POST` | `/v1beta/models/:action` | Gemini `generateContent` | `internal/server/gemini_routes.go` |
| `POST` | `/v1/route` | Decision only (no upstream) | anthropic route handlers |
| `POST` | `/v1/route/chat/completions` | Decision for Chat body | |
| `POST` | `/v1/route/responses` | Decision for Responses body | |
| `POST` | `/v1/route/usage` | Compact route usage report (`x-weave-route-token`) | `route_usage_routes.go` |
| `GET` | `/v1/models` | Models listing / passthrough | openai/anthropic APIs |
| `POST` | `/v1/messages/count_tokens` | Anthropic count_tokens (local estimate fallback) | anthropic |

**Health**

| Path | Meaning |
|---|---|
| `GET /livez`, `GET /health` | Process responsive |
| `GET /startupz` | Init complete + Postgres ping (2s) |
| `GET /readyz` | Dependency diagnostics |
| `GET /validate` | Auth + key check |

**Sessions / analytics / events**

| Path | Notes |
|---|---|
| `GET /v1/sessions/:session_id/cost` | Session cost (`docs/SESSION_COST.md`) |
| `GET /v1/analytics/*` | Deprecated NDJSON export |
| `POST /v1/client-events` | Harness lifecycle telemetry |

**Self-hosted admin + UI** (`DeploymentModeSelfHosted`)

- UI static: `/ui` (built Next.js assets)
- Auth: `POST /admin/v1/auth/login|logout`, `GET /admin/v1/auth/me`
- Metrics: `/admin/v1/metrics/*`
- Keys / BYOK: `/admin/v1/keys`, `/admin/v1/provider-keys`, routing prefs, excluded/allowed models

**Internal service** (`/internal/v1/*`, token auth): inference policies, subscription admin, task-domain preview, test plans — mostly managed/cloud; MVP can stub or omit.

### 1.5 Serving / proxy turn loop

Primary docs: `docs/PROXY_TURN_LOOP.md`, `docs/FAILOVER.md`, `docs/INFERENCE_BOUNDARY.md`, `docs/REQUEST_ENVELOPE.md`.

**Ordered turn resolution** (`internal/proxy` turn loop):

1. Honoured `x-weave-policy-pin` (fail-closed) — optional feature flag
2. User force-model (`/force-model`, headers) vs classifier skip
3. Utility hard pins (title/probe) — no pin write
4. Session pin reuse if eligible (`candidates.AutomaticPinEligible`)
5. Usage bypass / HMM stays / tool-result stickiness / planner (`continuity`)
6. Fresh strategy `Route` + escalation floor + cost gate / hysteresis
7. Dispatch + rescue/failover while prelude uncommitted; post-commit → SSE error frames only

**Key packages**

| Concern | Package |
|---|---|
| Turn orchestration | `internal/proxy` (esp. turnloop, dispatch, rescue) |
| Credential binding | `internal/credentials`, `internal/auth` |
| Upstream calls | `internal/dispatch`, `internal/providers/{anthropic,openai,openaicompat,google,cortexagents}` |
| Format translation | `internal/translate` (tool schema strictify, Responses↔Chat, cache breakpoints) |
| SSE relay | `internal/sse` (`chunked_writer`, `keepalive`, `parse`, `scanner`, `relay`) |
| Ingress facts | `internal/ingress` |
| Inference policy boundary | `internal/inference` + `docs/INFERENCE_BOUNDARY.md` |

### 1.6 Router layer — strategies & scoring

**Strategies** (`internal/router/strategy.go`):

| Strategy | Role |
|---|---|
| `hmm` / `hmm_embedding` | Primary self-hosted / managed HMM path |
| `hmm_beta` / `hmm_qwen` | Beta / internal |
| `decision_model` | Alternate decision-model strategy |
| `llm_classifier` | Thread-classifying LLM classifier |

**HMM selection split** (`docs/HMM_GO_SELECTION.md`):

| Concern | Owner |
|---|---|
| Complexity classification (ML) | Python sidecar `policy_router_v5` `/v5/classify` — returns labels/probabilities only |
| Roster validation + within-cluster arm pick | **Go** `internal/router/hmm/selection` (`alpha*WII - (1-alpha)*WPI`) |
| Continuity / planner / cost gate | `internal/router/continuity`, `internal/router/planner`, HMM cost gate |
| Escalation floor | `internal/router/escalation`, `.../floor`, `llmescalation` |
| Session pins | `internal/router/sessionpin` + Postgres |
| Catalog / candidates | `internal/router/catalog`, `internal/router/candidates` |
| Out-of-process strategies | HTTP harness `internal/router/policy` (`docs/POLICY_ROUTER_HARNESS.md`) |

**Domain types** (`internal/router/router.go`): `Request`, `Decision`, `Candidates`, `SessionView`, `SessionPin`, `RoutingMetadata`, `SelectionTrace`, `TranslationRequirements`, `Overrides`.

### 1.7 Storage / DB

**Upstream inventory** (reference only — Solum does not replay this chain):

| Piece | Path |
|---|---|
| Migrations | `db/migrations/0001_init.up.sql` … `0180_*.up.sql` (178 ups; golang-migrate; `0001` is itself a squashed baseline of former 0001–0011) |
| sqlc config | `db/sqlc.yml` → generated `internal/sqlc` (47 Go files) |
| Query sources | `db/queries/*.sql` (45 domains: session pins, telemetry, keys, task-domain, serving, billing, …) |
| Runtime | `internal/postgres` adapters (+ `postgres/serving`, `dbbudget`); thin row→domain ports only |

**Core tables from upstream `0001_init` (schema `router`)** — seed the Solum squash:

- `model_router_installations` — tenants
- API keys (`rk_` / analytics keys) — installation-scoped
- External/BYOK provider keys (encrypted at rest via Tink)
- `session_pins` — sticky routing (session_key + role), ~1h sliding TTL
- `model_router_request_telemetry` — spans with `route_latency_ms`, `upstream_latency_ms`, `ttft_ms`, costs
- `model_router_users` — end-user identities

Later upstream migrations add billing/credits, agreement-shadow, serving admission, task-domain profiles, route-response sessions, preferred providers, etc. **Solum squash includes only columns/tables required for self-hosted P0–P3** (see §2.2 / Issue 03); managed-only objects stay out until a Gate-approved P4 expansion adds a new numbered sqlx migration.

**Local compose DB (upstream):** `docker-compose.yml` services `postgres`, `migrate`, `server`, `hmm-stub` (default), optional `hmm-sidecar`, `pubsub-emulator`, `seed`.

### 1.8 Sidecars

| Sidecar | Path | Language | Contract |
|---|---|---|---|
| **HMM / classifier** | `sidecars/hmm/` | Python (uv) | Frozen PCA/HMM/XGBoost; legacy `/route` + `/v5/classify|preview|capabilities`. Classifier returns facts only — never model/provider. |
| **HMM stub** | `smoke/hmmstub/` | Go | Local-dev single routing group; compose default |
| **Task-domain** | `sidecars/task-domain/` | Python | Optional Qwen auxiliary: 5 bits `ui,logic,data,infra,docs`; adjusts scores; does not pick models |

Router timeout for generic policy: `ROUTER_POLICY_SIDECAR_TIMEOUT_MS` default **3000** (`docs/CONFIGURATION.md`). Deadline fallback is opt-in (`ROUTER_POLICY_DEADLINE_FALLBACK`).

### 1.9 Frontend

| Item | Detail |
|---|---|
| Stack | Next.js 15.5 + React 19 + Tailwind + Radix (`frontend/package.json`, package name `router-ui`) |
| Routes | `(auth)/login`, `(app)/dashboard`, `settings/models`, `settings/providers`, `individuals` |
| `basePath` | `/ui` (`next.config.ts`); production `output: "export"` → static `assets/ui` served by Go |
| API | Browser calls same-origin `/admin/v1/*` with cookies (`frontend/src/lib/api.ts`); dev rewrite → `ROUTER_DEV_TARGET` |
| Tests | Vitest + oxlint/oxfmt |

### 1.10 Config & ops

| Artifact | Role |
|---|---|
| `.env.example` | Large env surface: Postgres, `PORT`, `ROUTER_DEPLOYMENT_MODE`, strategy, session pins, SSE idle timeout, policy sidecar, OTEL, PubSub, provider keys |
| `docker-compose.yml` | Full local stack |
| `Dockerfile` / `docker-bake.smoke.hcl` | Image + smoke bake |
| `Makefile` | `build`, `test`, `smoke`, `up` / `up-hmm`, migrate, arch-ratchet, inference-boundary |
| `docs/CONFIGURATION.md` | Canonical config reference |
| `docs/SELF_HOSTED.md` | Production self-host |

### 1.11 Tests & smoke

| Suite | Path / command | Purpose |
|---|---|---|
| Unit/integration | `go test ./...` / `make test` | Architecture ratchets, golden credentials, proxy semantics |
| Smoke | `make smoke` + `smoke/*.go` | Real router + MITM record/replay (`smoke/mitmproxy/`) — no provider keys in replay-only |
| Bench | `bench/` (Python) | Agent/efficiency harnesses |
| Arch | `make arch-ratchet`, `make inference-boundary` | Size/import/policy guards |

### 1.12 External dependencies (Go → Rust mapping preview)

| Go | Purpose | Rust candidate |
|---|---|---|
| gin | HTTP | **axum** (+ tower middleware) |
| pgx + sqlc | Postgres | **sqlx** (compile-time checked) or sqlx + migrate |
| OTEL libs | Traces/metrics | `opentelemetry` / `tracing-opentelemetry` |
| go-jose / jwt | Auth tokens | `jsonwebtoken` / `jose` |
| tink-go | BYOK encryption | `aes-gcm` + envelope keys (or Tink-rs if needed) |
| leaves (XGBoost) | In-process ML (limited) | Keep ML in Python sidecar; avoid porting |
| Google pubsub/GCS | Managed only | Defer; trait-stub |
| backoff, lru | Resilience/cache | `backon`, `moka` / `lru` |

### 1.13 Latency note (`<50ms` routing)

Upstream does **not** hard-code a public “50ms SLA” in docs; telemetry records `route_latency_ms` separately from `upstream_latency_ms` / `ttft_ms`. Observed budgets in source/docs:

| Budget | Value | Source |
|---|---|---|
| Route-only HTTP middleware | **5s** | `internal/server/server.go` |
| Policy sidecar total | **3000ms** default | `ROUTER_POLICY_SIDECAR_TIMEOUT_MS` |
| `policyclient` default timeout | **4500ms** | `internal/policyclient` |
| Messages/chat handler | **600s** | server constants |
| SSE idle (failover) | **45s** | `ROUTER_SSE_IDLE_TIMEOUT_SECONDS` / `httputil` |
| Output stall | **240s** | `ROUTER_OUTPUT_STALL_TIMEOUT_SECONDS` |

Design intent for Solum:

- **In-process routing pipeline** after classifier facts (candidate filter → pin/continuity → deterministic HMM selection → decision headers) targets **p99 < 50ms** on warm process without remote ML.
- Classifier sidecar RTT is budgeted separately (upstream defaults are seconds; Solum CI should use local stub with a tight budget, e.g. 50–200ms; real HMM configurable).
- Upstream model TTFT is **out of scope** for the routing budget.
- Hot sticky-pin reuse path (no scorer call) should stay well under 50ms including a cached pin lookup.

---

## 2. Scope & parity strategy

### 2.1 What is ported to Rust (in-repo)

Replace / grow `solum-factory/backend/` into a Rust implementation of:

1. HTTP server + middleware (auth, timeouts, strategy default, CORS for UI)
2. Ingress parsers for Anthropic / OpenAI Chat / OpenAI Responses (Gemini optional phase-2)
3. Credential resolution + `rk_` API keys + encrypted BYOK storage
4. Candidate filtering + catalog
5. Router strategies: at minimum **stub** + **HMM client** calling sidecar; port Go deterministic selection (`hmm/selection`)
6. Session pins + telemetry persistence
7. Dispatch to Anthropic / OpenAI / OpenAI-compatible providers with **SSE streaming**
8. Translation layer sufficient for tool calls + streaming deltas (parity with smoke fixtures)
9. Self-hosted admin API subset needed by reused UI
10. Config from env (subset of `.env.example` for MVP)

### 2.2 What is reused / adapted (not rewritten in Rust)

| Asset | Strategy |
|---|---|
| `frontend/` (Next.js dashboard) | **Vendor/adapt**: copy into `solum-factory/frontend-router/` (or replace Vite ping UI). Point API base at Rust server. Adjust auth cookies/paths only if needed. |
| `sidecars/hmm/` | **Run as-is** via Docker Compose; Rust `policyclient` HTTP client |
| `sidecars/task-domain/` | Optional later; feature-flag off for MVP |
| `smoke/hmmstub/` | Port stub to Rust **or** keep Go stub container for compose — prefer small Rust stub for one-language CI |
| `db/migrations` (upstream chain) | **Do not vendor** the 178-file golang-migrate history. **Gate (approved):** dump/derive the upstream **head** schema, then emit a single squashed Solum baseline `db/migrations/0001_solum_init.up.sql` (+ matching `0001_solum_init.down.sql`) managed by **sqlx migrate**, keeping schema name `router` and only tables/columns needed for self-hosted P0–P3 (installations, keys, BYOK, session pins, telemetry, users, routing prefs / excluded models, and other admin/UI surfaces in P2–P3). Exclude managed-only tables (serving admission, subscription pools, credit ledgers, agreement-shadow, Weave-internal experiments, etc.) until a later Gate expands scope. |
| `install/` (npx harness wiring) | Out of MVP; document as follow-up |
| Managed Weave serving / GCS registry | **Out of MVP** — trait stubs returning “unavailable” |
| GCP PubSub installation invalidation | Upstream **requires** PubSub (or emulator) at boot; Solum MVP should **stub a no-op invalidation bus** so self-hosted boots without GCP |
| Credit billing / subscription pools / Entra/WIF | **Out of MVP** unless Gate expands scope |

### 2.3 Parity tiers

| Tier | Name | Includes | Exit criteria |
|---|---|---|---|
| **P0** | MVP proxy | Health, auth keys, `/v1/messages` + `/v1/chat/completions` stream+nonstream, stub classifier, session pin, one provider path, docker-compose | Local smoke: Claude-shaped fixture + OpenAI fixture replay |
| **P1** | Router fidelity | HMM sidecar client, Go-parity selection scoring, `/v1/route*`, continuity/cost gate basics, telemetry rows | Route decision headers + distribution endpoint stable |
| **P2** | Product UI | Admin APIs + Next.js UI served at `/ui`, BYOK upsert, excluded models | Dashboard login + key issue works |
| **P3** | Hardening | Failover/rescue, Responses API, Gemini, rate limits, OTEL | Smoke suite green in CI |
| **P4** | Cloud/managed extras | Serving admission, subscriptions, billing, pubsub | Explicit Gate expansion |

### 2.4 Fate of the ping-pong starter

**Decision (proposed):** treat ping-pong as a **temporary factory calibration app**, not the long-term product.

| Option | Recommendation |
|---|---|
| **A. Replace in place** | `backend/` becomes the router workspace; Vite `frontend/` replaced by Next router UI. Update verify skills from ping-pong → router smoke. **Preferred.** |
| B. Keep ping-pong under `examples/ping-pong/` | Only if Gate wants a forever-minimal factory demo. |
| C. Dual-serve both apps | Rejected — splits verify skills and runner resources. |

Until P0 lands, leave ping-pong on `main`; implementation issues delete/replace it deliberately (Issue 01 / 02 below).

### 2.5 Licensing / attribution

Upstream is Apache-2.0. Solum must:

- Preserve copyright/NOTICE for copied SQL, fixtures, frontend, sidecars
- Not claim Weave managed trademarks as Solum product identity without Gate guidance
- Keep customer/prompt data out of fixtures (same rule as upstream `docs/SMOKE.md`)

---

## 3. Target Rust architecture in `solum-factory`

### 3.1 Repo layout (proposed)

```text
solum-factory/
├── Cargo.toml                 # workspace root
├── crates/
│   ├── router-bin/            # binary (was backend/); axum serve + DI wiring
│   ├── router-core/           # domain: Request, Decision, Candidates, Strategy trait
│   ├── router-serving/        # turn loop, credentials ports, dispatch orchestration
│   ├── router-hmm/            # deterministic selection + HMM HTTP client
│   ├── router-translate/      # Anthropic ↔ OpenAI shapes, tool schema
│   ├── router-sse/            # SSE parse/relay/keepalive
│   ├── router-providers/      # anthropic, openai, openai-compat HTTP clients (reqwest)
│   ├── router-db/             # sqlx models, migrations runner
│   ├── router-auth/           # rk_ keys, admin session, encryptor
│   ├── router-api/            # axum route modules (messages, chat, admin, health)
│   ├── router-config/         # env → typed Config
│   └── router-telemetry/      # tracing + optional OTLP
├── db/migrations/             # sqlx: 0001_solum_init.{up,down}.sql (squashed; not upstream 178)
├── sidecars/hmm/              # vendored Python sidecar (optional submodule/copy)
├── frontend/                  # Next.js UI (replaces Vite ping-pong)
├── smoke/                     # Rust or Go smoke harness + cassettes
├── docker-compose.yml
├── factory.yaml               # updated in a dedicated factory issue (post-Gate)
├── docs/specs/                # this document
└── ... existing factory stages/workers/skills ...
```

Workspace inherits edition 2021/2024, shared `anyhow`/`thiserror` policy, clippy `-D warnings` in CI once green.

### 3.2 Key Rust dependencies

| Crate | Use |
|---|---|
| `axum` `0.8` | HTTP (already in ping-pong) |
| `tokio` | Runtime, IO, intervals |
| `tower` / `tower-http` | Timeouts, CORS, trace, compression |
| `reqwest` | Upstream + sidecar HTTP (rustls) |
| `sqlx` (postgres, migrate, macros) | DB |
| `serde` / `serde_json` | JSON protocols |
| `tracing` / `tracing-subscriber` | Logs |
| `opentelemetry` + OTLP exporter | Optional traces |
| `bytes`, `http-body-util`, `futures` | Streaming bodies |
| `sha2`, `hex`, `uuid`, `chrono` | Session keys, IDs, timestamps |
| `jsonwebtoken` / cookie jar | Admin auth |
| `moka` or `quick_cache` | Catalog / pin hot cache |
| `rust_decimal` or micros `i64` | Cost accounting |
| `tokio-util` | Cancellation / sync helpers |

Avoid: embedding Python; calling out to Go via FFI for MVP.

### 3.3 Core domain types (Rust)

Mirror `internal/router/router.go` closely:

```rust
pub trait Strategy: Send + Sync {
    async fn route(&self, ctx: &RouteCtx, req: Request) -> Result<Decision, RouteError>;
}

pub struct Request { /* candidates, session, force_model, tools, translation_requirements, ... */ }
pub struct Decision { pub provider: String, pub model: String, pub effort: String, pub reason: String, pub metadata: Option<RoutingMetadata> }
pub struct Candidates { /* filtered eligible set + bindings */ }
```

Ports (traits) for: `SessionPinStore`, `TelemetrySink`, `CredentialResolver`, `ProviderClient`, `ClassifierClient`, `Catalog`.

### 3.4 HTTP + SSE streaming proxy design

```text
Client ─► axum handler ─► auth ─► ingress parse ─► build router::Request
              │
              ├─► strategy.route()  (<50ms in-process target)
              │
              ├─► resolve credentials / bindings
              │
              └─► provider stream
                    │
                    ├─ non-stream: buffer → translate → JSON response + x-router-* headers
                    └─ stream: SSE/chunk relay via router-sse
                          • prelude buffer until first committed byte
                          • keepalive frames
                          • idle timeout (parity: ROUTER_SSE_IDLE_TIMEOUT_SECONDS)
                          • post-commit errors as SSE frames only
```

**Headers to preserve:** `x-router-model`, cost headers on non-stream; stream final `weave_cost` on Anthropic `message_delta` (per `docs/ENDPOINTS.md`).

### 3.5 `<50ms` routing pipeline

Instrument spans:

1. `route.candidates` — filter catalog + exclusions
2. `route.pin_lookup` — memory/DB (cache pins aggressively)
3. `route.classifier` — optional; **excluded** from 50ms budget when remote
4. `route.select` — deterministic HMM selection (pure Rust)
5. `route.continuity` — stickiness / planner / cost gate

Emit `route_latency_ms` into telemetry identical in spirit to upstream. CI microbench: synthetic Request → Decision without IO < 1ms; with local pin cache < 5ms.

### 3.6 Observability

- `tracing` JSON logs locally; OTLP optional via env
- Metrics: request count, route latency histogram, upstream TTFT, classifier errors, pin hit rate
- Never log secrets / full bodies (upstream hard rule)

### 3.7 Configuration

Typed `Config` from env (MVP subset):

- `PORT`, `POSTGRES_*`, `ROUTER_DEPLOYMENT_MODE=selfhosted`
- `ROUTER_DEFAULT_STRATEGY`, `ROUTER_SESSION_PIN_ENABLED`
- `ROUTER_POLICY_SIDECAR_URL`, `ROUTER_POLICY_SIDECAR_TIMEOUT_MS`
- Provider keys: `OPENAI_API_KEY`, `ANTHROPIC_API_KEY`, `OPENROUTER_API_KEY`, …
- `ROUTER_ADMIN_PASSWORD`, `ROUTER_SSE_IDLE_TIMEOUT_SECONDS`
- Feature flags for Responses/Gemini/task-domain

Document Solum `.env.example` derived from upstream, trimmed.

---

## 4. Factory pipeline & model config updates (Grok Build Cloud)

> **Constraint:** this Stage 1 PR only *specifies* these changes. A post-Gate issue applies them.

### 4.1 Current state (`solum-factory`)

| Piece | Today |
|---|---|
| Product | Ping-pong Axum + Vite React |
| `factory.yaml` | Open Factory Spec 0.1; flow `frame→…→merge→handoff` |
| Models | Claude family via `x-pstack.roleModels` / worker frontmatter |
| Forge | `codeForges: [origin]`, repo `roman-mkbxt/solum-factory` |
| Intake | Label `factory:solum` → `issue-to-pr` → `frame` |
| Verify | `skills/ping-pong-verify`, `.cursor/skills/verify-solum` |
| Merge | Auto squash when green; `merge-blocked` human gate only on failure |

### 4.2 Target operating flow (Gate → factory)

```text
[Stage 1 Spec — this document]
        │
        ▼
[Gate — Roman approves/rejects in Grok Bot chat]
        │ approve
        ▼
[Breakdown — file ordered GitHub issues from §5]
        │
        ▼
[Pickup — label factory:solum (or factory:router) → frame → …]
        │
        ▼
[Implement → Review → Verify → Learn → Auto-merge]
```

### 4.3 Model mapping (requested)

| Role | Model ID | Workers |
|---|---|---|
| **Planning / judgment** | `gpt-6.3-astra` | foreman, architect, learner (and Spec/Gate helpers if added) |
| **Implementation** | `gpt-6.2-sol` | implementer, swarm-worker, arena-runner default, verifier, merger |
| **Review panel** (proposed) | Keep multi-model if available; else `gpt-6.3-astra` lead + `gpt-6.2-sol` challenger | reviewer |

Exact edits (post-Gate):

1. `factory.yaml` → `workerDefaults.model`, `x-pstack.roleModels`, description
2. `workers/*/worker.md` frontmatter `model:` / `alternateRoles`
3. `.cursor/rules/pstack-models.mdc` mirror
4. README model table

### 4.4 Blueprint additions (proposed)

Add stages **without removing** existing implement/review/verify/learn/merge:

| Stage | Worker | Purpose |
|---|---|---|
| `spec` | architect (`gpt-6.3-astra`) | Produce/refresh `docs/specs/*` for large ports |
| `gate` | foreman | **Human approval** in Grok Bot / chat — outputs `approve` / `revise` / `reject` |
| `breakdown` | architect | Emit GitHub issues from approved spec (§5 template) |
| *(existing)* | … | implement…merge |

`factory.yaml` sketch (illustrative — not applied yet):

```yaml
# under blueprint.stages
spec:
  worker: architect
  to:
    - stage: gate
gate:
  worker: foreman
  gates:
    human-approval:
      when: "Spec is ready for Roman's decision"
      outputs: "approve | revise | reject"
  to:
    - stage: breakdown
      when: "Gate answered approve"
    - stage: spec
      when: "Gate answered revise"
    - stage: handoff
      when: "Gate answered reject"
breakdown:
  worker: architect
  to: handoff   # issues filed; pickup via labels
```

Automations:

| Automation | Change |
|---|---|
| `issue-to-pr` | Also accept label `factory:router`; filter repo → **GitHub** `rshirochenko/solum-factory` once forge config moves |
| `verify-on-push` | Point verify skill at router smoke |
| `pr-review` / `auto-merge` | Same shape; update repo filters |
| **New** `spec-gate` (optional) | Trigger on `docs/specs/**` PR or label `factory:spec` → enter `gate` |

### 4.5 Forge / repository identity — **Gate decision required**

Today YAML targets Origin `roman-mkbxt/solum-factory`. This agent works in GitHub `rshirochenko/solum-factory`. Spec assumes:

**Proposed:** make GitHub `rshirochenko/solum-factory` the implementation forge for router issues; update `codeForges` / `repositories` / automation filters accordingly (or dual-publish). Roman must confirm.

### 4.6 Verify skill migration

| Remove / deprecate | Add |
|---|---|
| `skills/ping-pong-verify` | `skills/router-verify` |
| `.cursor/skills/verify-solum` ping features | Feature maps: health, route decision, messages stream, chat completions, admin login |

Verification commands (canonical):

```bash
python3 scripts/validate_factory.py
cargo test --workspace
cargo clippy --workspace -- -D warnings
cd frontend && npm ci && npm run build   # Next UI
docker compose up -d --build
./smoke/run.sh                          # or cargo test -p smoke -- --ignored
```

### 4.7 Runner updates

`runners/linux-rust-node.yaml` today: Rust + Node. For router CI add:

- Docker / compose capability (or document host Docker)
- Postgres client
- Optional Python/uv for HMM sidecar builds
- Increase memory (propose 16 GB) when compose+HMM runs

---

## 5. Proposed GitHub issue breakdown

File **after Gate approve**, in order. Label each `factory:router` (+ `factory:solum` if that remains the automation trigger). Each issue is one PR-sized unit.

### Issue 01 — Factory rewire for Grok models + Spec/Gate/Breakdown

- **Scope:** Update `factory.yaml`, workers, `pstack-models.mdc`, automations repo filters, README; add `stages/{spec,gate,breakdown}.md`; add `skills/router-verify` stub; do **not** delete ping-pong yet.
- **Deps:** Gate approval of §4.
- **AC:** `python3 scripts/validate_factory.py` passes; models are `gpt-6.3-astra` / `gpt-6.2-sol`; flow docs mention Spec→Gate→Issues→Implement→…→Auto-merge.
- **Verify:** `python3 scripts/validate_factory.py`

### Issue 02 — Cargo workspace scaffold; retire ping-pong binary surface

- **Scope:** Introduce workspace crates (§3.1); move/replace `backend/` with `router-bin` health-only server; archive Vite ping UI or mark deprecated in README.
- **Deps:** 01 (or parallel if factory not blocking).
- **AC:** `cargo test --workspace` green; `/healthz` or `/livez` responds; old ping routes removed or redirected with note.
- **Verify:** `cargo test --workspace`

### Issue 03 — Config + Docker Compose + squashed Postgres baseline

- **Scope:** `router-config`; generate **squashed** `db/migrations/0001_solum_init.up.sql` and `0001_solum_init.down.sql` from the upstream head schema, **scoped to self-hosted P0–P3 tables/columns only** (omit managed-only objects); wire **sqlx migrate**; compose Postgres + migrate + router (+ optional hmm-stub); **no-op installation invalidation bus** (replace GCP PubSub for MVP); Solum `.env.example`. Document how the squash was produced (e.g. apply upstream chain once in a throwaway DB → `pg_dump --schema-only` → edit down → sqlx versioning) and keep a short allowlist of included tables in the issue/PR.
- **Deps:** 02.
- **AC:** Fresh `docker compose up` applies **exactly one** sqlx migration version; schema has installations/keys/pins/telemetry (and other P0–P3 tables) and **no** managed-only tables; boot works without PubSub emulator; `/startupz` pings DB; `down` migration drops the Solum schema cleanly in a throwaway volume.
- **Verify:** `sqlx migrate run` / `sqlx migrate revert` / compose healthchecks; assert table allowlist via `\dt router.*` or equivalent.

### Issue 04 — Auth: installations, `rk_` keys, admin password

- **Scope:** `router-auth` + DB queries for installations/keys; seed command; bearer auth middleware.
- **Deps:** 03.
- **AC:** Seed prints `rk_…`; unauthenticated inference → 401; `/validate` works.
- **Verify:** `cargo test -p router-auth`; curl validate.

### Issue 05 — Domain ports: catalog, candidates, session pins

- **Scope:** Port catalog subset + candidate filter + session pin store (Postgres + in-memory cache).
- **Deps:** 03–04.
- **AC:** Unit tests for pin eligibility / exclusions; pin round-trip.
- **Verify:** `cargo test -p router-core -p router-db`

### Issue 06 — Stub classifier strategy + `/v1/route`

- **Scope:** Strategy trait; stub always picks configured baseline; `POST /v1/route` decision-only.
- **Deps:** 05.
- **AC:** Route returns model/provider/reason JSON; no upstream call.
- **Verify:** curl `/v1/route` + unit tests.

### Issue 07 — Provider clients + non-stream `/v1/chat/completions` & `/v1/messages`

- **Scope:** `reqwest` Anthropic + OpenAI clients; non-stream proxy using stub strategy.
- **Deps:** 06.
- **AC:** Live or wiremock upstream returns 200; `x-router-model` set.
- **Verify:** `cargo test -p router-providers`; integration test with wiremock.

### Issue 08 — SSE streaming parity (chat + messages)

- **Scope:** `router-sse` + streaming dispatch; idle timeout; prelude commit rules (simplified rescue OK).
- **Deps:** 07.
- **AC:** Streaming fixture asserts chunk framing; client disconnect cancels upstream.
- **Verify:** streaming unit tests + manual curl `--no-buffer`.

### Issue 09 — Translation MVP (tools + OpenAI strictify subset)

- **Scope:** Port critical `internal/translate` behaviors needed for smoke tool schemas.
- **Deps:** 07–08.
- **AC:** Golden JSON fixtures match upstream shapes for selected cases.
- **Verify:** `cargo test -p router-translate`

### Issue 10 — HMM sidecar client + deterministic selection port

- **Scope:** HTTP client for `/v5/classify` (and stub); port `hmm/selection` scoring to Rust; compose `hmm-stub`.
- **Deps:** 06, 03.
- **AC:** With stub, selection deterministic; with timeout, fail-closed or pin fallback per config.
- **Verify:** selection unit tests; compose stub classify.

### Issue 11 — Continuity / cost gate / force-model (turn-loop subset)

- **Scope:** Port turn-loop precedence subset from `docs/PROXY_TURN_LOOP.md` (force, pin reuse, basic cost gate).
- **Deps:** 10, 08.
- **AC:** Tests for force-model, pin sticky hit, pin drop on exclusion.
- **Verify:** `cargo test -p router-serving`

### Issue 12 — Telemetry + session cost endpoint

- **Scope:** Write telemetry rows; `GET /v1/sessions/:id/cost`.
- **Deps:** 07, 03.
- **AC:** After a turn, telemetry row has route_latency_ms; cost endpoint scoped to key.
- **Verify:** integration test.

### Issue 13 — Admin API subset + Next.js UI vendor

- **Scope:** Login/keys/provider-keys/metrics summary; copy upstream frontend; serve `/ui`.
- **Deps:** 04, 12.
- **AC:** Browser login → issue key → see dashboard metrics stub/real.
- **Verify:** `npm run build` in frontend; smoke admin curl.

### Issue 14 — Failover / rescue MVP + Responses API (optional P3)

- **Scope:** Sibling rescue pre-commit; `POST /v1/responses` routed.
- **Deps:** 08–11.
- **AC:** Documented failover test with wiremock 529 → second binding.
- **Verify:** rescue unit/integration tests.

### Issue 15 — Smoke suite + CI + router-verify skill complete

- **Scope:** Record/replay or wiremock smoke; GitHub Actions; replace ping-pong verify fully; update scorers paths.
- **Deps:** 08–13 (14 optional).
- **AC:** CI green without live provider keys; `skills/router-verify` documents commands.
- **Verify:** CI workflow + local smoke.

### Issue 16 — Docs: SELF_HOSTED Solum guide + NOTICE/attribution

- **Scope:** Operator docs; Apache NOTICE; architecture codemap for Rust crates.
- **Deps:** 15.
- **AC:** New contributor brings stack up from docs alone.
- **Verify:** doc link check / manual follow-through.

**Dependency graph (summary):**  
`01 → 02 → 03 → 04 → 05 → 06 → 07 → 08 → 09`  
`06 → 10 → 11`  
`07 → 12 → 13 → 15 → 16`  
`08+11 → 14 → 15`

---

## 6. Verification plan, risks & open Gate decisions

### 6.1 Verification plan

| Level | What | Command / artifact |
|---|---|---|
| Factory schema | YAML/workers valid | `python3 scripts/validate_factory.py` |
| Unit | Domain, selection, translate, sse | `cargo test --workspace` |
| Integration | DB + auth + route | compose + sqlx tests |
| Proxy contract | Headers, stream framing | smoke / wiremock |
| UI | Build + login path | `npm run build`; manual or Playwright later |
| Latency | Route span p99 | microbench + telemetry assert in smoke |
| Regression | Pin golden scenarios | Port critical cases from `internal/proxy` goldens selectively |

**Definition of Done for MVP (P0+P1):** compose stack up; `rk_` auth; stub or HMM-stub routing; streaming Anthropic + OpenAI chat; session pin sticky; `/v1/route`; CI without live keys.

### 6.2 Key risks

| Risk | Why it hurts | Mitigation |
|---|---|---|
| **Streaming semantics** | Post-commit failover impossible; prelude buffering bugs break clients | Port SSE invariants early (Issue 08); smoke before admin UI |
| **Provider / translation parity** | Tool schema edge cases only show vs live APIs | Golden fixtures from upstream; optional cassette replay |
| **DB schema drift vs upstream** | Squash can omit a column a later port needs, or accidentally include managed-only tables | Gate-approved squash: generate from upstream **head**, keep an explicit P0–P3 table allowlist in Issue 03, add forward-only sqlx migrations (`0002_…`) when parity needs grow; never re-import the 178-file chain |
| **PubSub boot coupling** | Upstream compose always runs emulator | Provide in-process no-op `InvalidationBus` for Solum MVP (Issue 03) |
| **`routingpolicy` vs `policy` confusion** | Easy to merge crates wrongly | Keep separate crates: harness client vs turn orchestration |
| **Latency budget vs classifier** | Sidecar RTT dominates | Separate budgets; local stub in CI; cache embeddings if applicable |
| **Scope explosion** | Full Go surface is huge | Enforce P0–P2 tiers; defer managed/billing |
| **Frontend coupling** | Admin API drift breaks UI | Vendor UI + contract tests for `/admin/v1/*` used by pages |
| **Forge mismatch** | Origin vs GitHub automations miss issues | Gate decides single source of truth (§4.5) |
| **Model ID availability** | `gpt-6.3-astra` / `gpt-6.2-sol` must resolve on Grok Build Cloud | Confirm IDs before Issue 01 lands |
| **License / trademark** | Apache OK; branding not | NOTICE + Solum naming |

### 6.3 Open Gate decisions (Roman)

**Resolved at Gate:**

| Decision | Outcome |
|---|---|
| **DB migrations** | **Squash** upstream head into `db/migrations/0001_solum_init.{up,down}.sql` for self-hosted P0–P3; manage with sqlx migrate; do **not** vendor the 178-file upstream chain |

Please confirm or amend the remainder:

1. **MVP tier:** Approve P0+P1+P2 as first release bar? Defer P3/P4 as specified?
2. **Ping-pong:** Approve **Option A — replace** with router as product surface?
3. **Frontend/sidecars:** Approve **reuse** (vendor) vs rewrite?
4. **Forge:** GitHub `rshirochenko/solum-factory` as automation target (vs Origin `roman-mkbxt/…`)?
5. **Models:** Confirm `gpt-6.3-astra` = planning, `gpt-6.2-sol` = implementation on Grok Build Cloud (and review panel policy).
6. **Classifier for MVP:** HMM stub only, frozen HMM sidecar, or both in compose?
7. **Gemini + Responses + failover:** In MVP or Issue 14+ only?
8. **Managed Weave features** (serving admission, subscriptions, credits): permanently out of Solum, or later P4?
9. **Spec→Gate stages in factory.yaml:** Add durable `spec`/`gate`/`breakdown` stages, or keep Gate as a human process outside the blueprint for now?
10. **Issue labeling:** Use `factory:router` alone, or keep `factory:solum` as the pickup trigger?

### 6.4 Explicit non-goals (this Stage 1)

- No Rust implementation commits beyond this spec
- No `factory.yaml` / worker model edits in this PR
- No filing of GitHub issues until Gate approve
- No merge to `main` of product code

---

## Appendix A — Upstream docs map (porting reference)

| Doc | Use when |
|---|---|
| `docs/ROUTER_ARCHITECTURE.md` | Layering / strategy port |
| `docs/PROXY_TURN_LOOP.md` | Turn precedence |
| `docs/HMM_GO_SELECTION.md` | Selection ownership |
| `docs/ENDPOINTS.md` | HTTP contract |
| `docs/CONFIGURATION.md` | Env vars |
| `docs/FAILOVER.md` | Rescue / SSE commit |
| `docs/INFERENCE_BOUNDARY.md` | Where inference may run |
| `docs/SMOKE.md` | Smoke design |
| `docs/SELF_HOSTED.md` | Operator UX |
| `docs/POLICY_ROUTER_HARNESS.md` | External strategy HTTP |
| `docs/TRANSLATION_*.md` | Format bridges |
| `CLAUDE.md` | Hard safety rules (credentials, accounting, secrets) |

## Appendix B — solum-factory inspection summary

Inspected tree: `backend/` (Axum ping-pong), `frontend/` (Vite React ping UI), `factory.yaml` (full pstack blueprint + auto-merge), `workers/`, `stages/`, `automations/`, `scorers/`, `skills/pstack/**`, `.cursor/rules/pstack*.mdc`, `runners/linux-rust-node.yaml`, `scripts/validate_factory.py`.

This Spec PR adds only `docs/specs/weave-router-rust-port.md`.

---

*End of Stage 1 Spec. Await Gate.*
