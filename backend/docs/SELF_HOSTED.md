# Self-hosting Solum Weave Router

Operator guide for the **pure-Rust** Weave Router in
[`rshirochenko/solum-factory`](https://github.com/rshirochenko/solum-factory).

Related:

- Port spec: [`factory/docs/specs/weave-router-rust-port.md`](specs/weave-router-rust-port.md)
- License: [`LICENSE`](../LICENSE) (Apache-2.0)
- Attribution: [`NOTICE`](../NOTICE)
- Schema allowlist: [`backend/docs/db/solum-squash.md`](db/solum-squash.md)

---

## Architecture overview

Solum runs a **single Rust binary** (`router-bin`, image entrypoint `router`) in
front of **Postgres 16**. There is **no Node.js** and **no Python** in the
router runtime.

| Piece | Role |
|---|---|
| `router-bin` | Axum HTTP server; wires config, DB, strategies, providers, admin `/ui` |
| Postgres 16 | Installations, `rk_` keys, BYOK ciphertext, session pins, telemetry |
| `router-classifier` + `router-hmm` | In-process complexity facts + arm selection (no HMM / task-domain sidecars) |
| `router-ui` | Embedded HTML/CSS admin console at `/ui` + `/admin/v1/*` |
| `factory/scripts/validate_factory.py` | Factory YAML/schema CI only — **not** a router sidecar |

**Explicit absences vs upstream `weave-os/router`:** no Next.js/Vite admin, no
Python classifier container, no GCP Pub/Sub emulator, no Node in product or CI
runners.

High-level request path:

1. Client presents `Authorization: Bearer rk_…`
2. Serving layer authenticates, builds candidates, runs the turn loop
3. Router strategy (`stub` or `hmm`) returns a `Decision` (provider + model)
4. Providers crate calls OpenAI / Anthropic (env keys or BYOK); SSE relay when streaming

---

## Quickstart

### 1. Docker Compose (recommended)

```bash
cp .env.example .env   # optional local overrides
docker compose up --build
```

Compose starts Postgres on host port **5433** and the router on **8080**, applies
the squashed sqlx migration on boot, then serves traffic.

```bash
curl -s http://localhost:8080/livez
curl -s http://localhost:8080/startupz
# {"status":"ok","database":"ok"}
curl -s http://localhost:8080/healthz
```

### 2. Seed an `rk_` API key

With Postgres reachable (Compose up, or your own `DATABASE_URL`):

```bash
export DATABASE_URL='postgresql://router:router@localhost:5433/router?sslmode=disable'
cargo run -p router-bin -- --seed
```

The command prints a one-time `rk_…` token. Store it; soft-deleted prior keys for
the seed installation are replaced.

### 3. Cargo-only (health without DB)

```bash
cargo run -p router-bin
# curl localhost:8080/livez
# curl localhost:8080/startupz   # database: not_configured without DATABASE_URL
```

Inference, `/validate`, and seed require Postgres + a key.

---

## Environment variables

Canonical names match [`backend/crates/router-config`](../crates/router-config) and
[`.env.example`](../.env.example). Copy `.env.example` → `.env` for local
overrides; Compose embeds safe defaults for Postgres + router.

| Variable | Required | Default / notes |
|---|---|---|
| `DATABASE_URL` | For DB / seed / auth | Prefer full URL. Else set all of `POSTGRES_USER`, `POSTGRES_PASSWORD`, `POSTGRES_DB`, `POSTGRES_HOST` (+ optional `POSTGRES_PORT`, `POSTGRES_SSLMODE`). Host Compose Postgres: `postgresql://router:router@localhost:5433/router?sslmode=disable` |
| `PORT` | No | `8080` |
| `ROUTER_DEPLOYMENT_MODE` | No | `selfhosted` (mounts `/ui` + `/admin/v1/*`) or `managed` |
| `ROUTER_DEFAULT_STRATEGY` | No | `stub`. Use `hmm` for in-process HMM selection. (Issue text sometimes says `ROUTER_STRATEGY` — **Solum reads `ROUTER_DEFAULT_STRATEGY`**.) |
| `ROUTER_BASELINE_MODEL` | No | `claude-haiku-4-5` — catalog id used by the stub strategy |
| `ROUTER_SESSION_PIN_ENABLED` | No | `true` |
| `ROUTER_SSE_IDLE_TIMEOUT_SECONDS` | No | `45` |
| `ROUTER_ADMIN_PASSWORD` | For `/ui` login | Admin dashboard password (HMAC session cookies). Not a bare `ADMIN_PASSWORD`. |
| `ROUTER_COOKIE_INSECURE` | Local HTTP | `true` in Compose so cookies work without TLS |
| `ROUTER_ENCRYPTION_KEY` | For BYOK at rest | 32-byte AES-256-GCM key as **64 hex chars** (or 44-char base64). Conceptually the BYOK encryption key (`BYOK_ENCRYPTION_KEY` / upstream `EXTERNAL_KEY_ENCRYPTION_KEY`). |
| `OPENAI_API_KEY` | Inference (OpenAI) | Optional; set at least one provider key or configure BYOK |
| `OPENAI_BASE_URL` | No | Override OpenAI-compatible base URL |
| `ANTHROPIC_API_KEY` | Inference (Anthropic) | Optional |
| `ANTHROPIC_BASE_URL` | No | Override Anthropic base URL |
| `OPENROUTER_API_KEY` / `OPENROUTER_BASE_URL` | No | OpenRouter-compatible path when wired |
| `GOOGLE_API_KEY` / `XAI_API_KEY` | No | Reserved provider slots |
| `ROUTER_FEATURE_RESPONSES_API` | No | `false` (MVP off) |
| `ROUTER_FEATURE_GEMINI_API` | No | `false` |
| `ROUTER_FEATURE_TASK_DOMAIN` | No | `false` |
| `ROUTER_LOG_FORMAT` | No | `json` (default) or `text` — structured fields match Workers Observability (`request_id`, `route`, `model`, `provider`, `status`, `latency_ms`, `failover`, `stream`). No OTLP / OpenTelemetry. |
| `CF_WEB_ANALYTICS_TOKEN` | No | Cloudflare Web Analytics token for the `/ui` beacon (alias `ROUTER_CF_WEB_ANALYTICS_TOKEN`). Omit to disable. See [`CLOUDFLARE_WEB_ANALYTICS.md`](CLOUDFLARE_WEB_ANALYTICS.md). |
| `RUST_LOG` | No | `tracing` filter, e.g. `info` or `router_bin=debug` |
| `SEED_EXTERNAL_ID` | No | Overrides seed installation external id |

---

## API quickstart

Replace `rk_YOUR_KEY` with the token from `--seed` or `/admin/v1/keys`.

### Health & validate

```bash
curl -s http://localhost:8080/healthz
curl -s http://localhost:8080/livez
curl -s http://localhost:8080/startupz

curl -s -H "Authorization: Bearer rk_YOUR_KEY" \
  http://localhost:8080/validate
```

### Decision only — `POST /v1/route`

```bash
curl -s http://localhost:8080/v1/route \
  -H "Authorization: Bearer rk_YOUR_KEY" \
  -H "content-type: application/json" \
  -d '{"messages":[{"role":"user","content":"hi"}]}'
```

Optional fields: `prompt`, `session_id`, `force_model`, `strategy` (`stub`|`hmm`),
`tools`, `excluded_models`, `preferred_provider`, `capabilities`, `model`.

List strategies:

```bash
curl -s -H "Authorization: Bearer rk_YOUR_KEY" \
  http://localhost:8080/v1/route/strategies
```

### OpenAI Chat Completions — `POST /v1/chat/completions`

Non-stream:

```bash
curl -s http://localhost:8080/v1/chat/completions \
  -H "Authorization: Bearer rk_YOUR_KEY" \
  -H "content-type: application/json" \
  -d '{
    "model": "auto",
    "stream": false,
    "messages": [{"role":"user","content":"Say hello in one sentence."}]
  }'
```

Stream (`stream: true` — SSE via `router-sse`):

```bash
curl -N http://localhost:8080/v1/chat/completions \
  -H "Authorization: Bearer rk_YOUR_KEY" \
  -H "content-type: application/json" \
  -d '{
    "model": "auto",
    "stream": true,
    "messages": [{"role":"user","content":"Count to three."}]
  }'
```

### Anthropic Messages — `POST /v1/messages`

Non-stream:

```bash
curl -s http://localhost:8080/v1/messages \
  -H "Authorization: Bearer rk_YOUR_KEY" \
  -H "content-type: application/json" \
  -d '{
    "model": "auto",
    "max_tokens": 256,
    "stream": false,
    "messages": [{"role":"user","content":"Say hello in one sentence."}]
  }'
```

Stream:

```bash
curl -N http://localhost:8080/v1/messages \
  -H "Authorization: Bearer rk_YOUR_KEY" \
  -H "content-type: application/json" \
  -d '{
    "model": "auto",
    "max_tokens": 256,
    "stream": true,
    "messages": [{"role":"user","content":"Count to three."}]
  }'
```

Optional per-request BYOK override header: `x-router-byok-key: <upstream-api-key>`.

### Session cost — `GET /v1/sessions/{id}/cost`

```bash
curl -s -H "Authorization: Bearer rk_YOUR_KEY" \
  http://localhost:8080/v1/sessions/SESSION_ID/cost
```

### Admin API & `/ui`

Set `ROUTER_ADMIN_PASSWORD` (and for local HTTP, `ROUTER_COOKIE_INSECURE=true`).
Open the dashboard at [http://localhost:8080/ui](http://localhost:8080/ui).

- Login is throttled per immediate TCP peer (not `X-Forwarded-For`), with a
  4 KiB body cap; oversized bodies return `413` / `request_too_large`.
- State-changing `/admin/v1/*` routes that require the admin cookie enforce
  cross-origin protection (`Sec-Fetch-Site` / `Origin` matching `Host`);
  cross-origin mutations return `403` / `admin_cross_origin_rejected`.

Login (stores an HttpOnly session cookie):

```bash
curl -s -c cookies.txt -X POST http://localhost:8080/admin/v1/auth/login \
  -H "content-type: application/json" \
  -d '{"password":"change-me"}'
```

Issue a routing key:

```bash
curl -s -b cookies.txt -X POST http://localhost:8080/admin/v1/keys \
  -H "content-type: application/json" \
  -d '{"name":"local"}'
# response includes "key":"rk_…" once
```

List / revoke keys:

```bash
curl -s -b cookies.txt http://localhost:8080/admin/v1/keys
curl -s -b cookies.txt -X DELETE http://localhost:8080/admin/v1/keys/KEY_ID
```

BYOK provider keys (encrypted with `ROUTER_ENCRYPTION_KEY`):

```bash
curl -s -b cookies.txt http://localhost:8080/admin/v1/byok
curl -s -b cookies.txt -X PUT http://localhost:8080/admin/v1/byok/openai \
  -H "content-type: application/json" \
  -d '{"api_key":"sk-..."}'
```

Logout:

```bash
curl -s -b cookies.txt -c cookies.txt -X POST \
  http://localhost:8080/admin/v1/auth/logout
```

---

## Verification & CI

From the repo root:

```bash
# Factory Open Spec / workers / stages coherence (Python OK for this check only)
python3 factory/scripts/validate_factory.py

# Rust workspace
cargo test --workspace
cargo clippy --workspace -- -D warnings
```

Optional migration round-trip against live Postgres:

```bash
DATABASE_URL='postgresql://router:router@localhost:5433/router?sslmode=disable' \
  cargo test -p router-db -- --ignored
```

Canonical agent recipe: [`factory/skills/router-verify/SKILL.md`](../factory/skills/router-verify/SKILL.md).

CI / runner expectations (`runners/linux-rust.yaml`): **Rust + Python3 for
validate** — **no Node**, no Python HMM sidecars.

---

## Crate map (architecture codemap)

| Crate | Responsibility |
|---|---|
| `router-bin` | Process entry: config, migrate, `--seed`, Axum serve |
| `router-api` | HTTP routes: health, validate, `/v1/route`, chat, messages |
| `router-ui` | `/ui` + `/admin/v1/*` |
| `router-core` | Domain types, catalog, candidates, strategy ports |
| `router-serving` | Turn loop, cost gate, force-model |
| `router-classifier` | In-process classifier (stub / heuristic) |
| `router-hmm` | HMM-style selection / scoring |
| `router-providers` | OpenAI / Anthropic clients + registry |
| `router-translate` | Anthropic ↔ OpenAI request/response shapes |
| `router-sse` | SSE parse / relay / keepalive |
| `router-auth` | `rk_` keys, admin session, BYOK encryptor |
| `router-db` | sqlx pool, migrations, auth/pin stores |
| `router-config` | Env → typed `Config` |
| `router-telemetry` | Structured tracing (JSON stdout / Workers Observability); session cost sink |

---

## License

Apache License 2.0 — see [`LICENSE`](../LICENSE) and [`NOTICE`](../NOTICE) for
upstream `weave-os/router` attribution.
