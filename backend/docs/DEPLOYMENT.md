# Deployment guide — Cloudflare Workers Free + Grok Build staging

Two zero-friction deploy surfaces for the Solum Weave Router:

| Environment | Cost | Runtime | Persistence |
|---|---|---|---|
| **Cloudflare Workers Free** | **$0/month** | `backend/crates/router-worker` (Rust → `wasm32-unknown-unknown` via `workers-rs`) | Optional free D1 SQLite (5 GB) |
| **Grok Build cloud staging** | Included with Cursor Cloud Agent VM | Native `router-bin` on `0.0.0.0:8080` | Optional local Postgres / docker compose; boots without DB |

Related: [`backend/docs/SELF_HOSTED.md`](SELF_HOSTED.md) (Compose / seed / operator curls).

---

## Part 1 — Cloudflare Workers Free (`$0/month`)

Cloudflare **Containers** require Workers Paid ($5/mo). This deploy uses **Workers Free** only:

- 100k requests/day
- Free `*.workers.dev` subdomain → **https://solum-router.rshirochenko.workers.dev**
- Free D1 SQLite (5 GB) — optional (**not bound** on the first live deploy; Worker no-ops unbound `ROUTER_DB`)
- Free KV — unused here
- Rust via [`worker`](https://crates.io/crates/worker) / `worker-build` → Wasm
- Compressed upload on first deploy: ~251 KiB gzip (well under the Free 3 MiB limit)

**Workers Observability:** both `backend/wrangler.jsonc` and `backend/deploy/cloudflare/wrangler.jsonc` enable Cloudflare Workers Observability (`observability.enabled` + logs + traces, `head_sampling_rate: 1`). Warn/error paths in the Worker emit structured JSON via `console_warn!` / `console_error!` (`request_id`, `route`, `provider`, `status`) so dashboard queries and the log-errors-to-issues routine have data. No OpenTelemetry / Prometheus / Sentry.

**Wasm timing:** do not call `std::time::Instant::now()` in Worker request paths — it panics on `wasm32-unknown-unknown` and Cloudflare returns error `1101`. Use `worker::Date::now().as_millis()` (see `backend/crates/router-worker/src/route.rs`).

### Layout

```text
backend/crates/router-worker/          # workers-rs crate (workspace member; wasm-gated entry)
backend/deploy/cloudflare/backend/wrangler.jsonc
backend/wrangler.jsonc                 # root alias
db/d1/0001_init.sql            # optional D1 schema
.github/workflows/deploy-cloudflare.yml
```

Endpoints exposed by the Worker:

| Method | Path | Notes |
|---|---|---|
| `GET` | `/healthz` | JSON `{ "status": "ok" }` |
| `POST`/`GET` | `/validate` | Checks `ROUTER_API_KEY` secret (open if unset) |
| `POST` | `/v1/route` | In-process stub / HMM (pure Rust); API key + rate limit |
| `POST` | `/v1/chat/completions` | Proxies to OpenAI via Workers `Fetch` (SSE passthrough); API key + rate limit |
| `POST` | `/v1/messages` | Proxies to Anthropic via Workers `Fetch` (SSE passthrough); API key + rate limit |
| `POST` | `/v1/responses` | Proxies to OpenAI Responses; API key + rate limit |
| `GET` | `/ui` | Embedded pure-Rust HTML status page (**Cloudflare Access JWT** — fail closed; see [`CLOUDFLARE_ACCESS.md`](CLOUDFLARE_ACCESS.md)) |
| `*` | `/admin*` | No admin API on the Worker yet; **Access-gated** (403 without JWT, else 404) |

**Inbound rate limits (Workers Free Rate Limiting binding):** `/v1/route` and provider proxies enforce per-API-key **and** per-IP limits. Defaults are 60 req/min per key and 120 req/min per IP (`backend/wrangler.jsonc` `ratelimits` + mirrored `vars.RATE_LIMIT_*`). Exceeded calls return **429** with `Retry-After`. Rejected auth (**401**) and rate-limit (**429**) requests emit structured JSON warn/error lines (`event`, `request_id`, `route`, `status`) via `console_warn!` / `console_error!` for Workers Observability. `preview_urls` is **false** (version/preview URLs off); `workers_dev` stays **true** until a custom domain exists.

### One-time setup

```bash
# 1. Login (interactive) OR set a *scoped* token (Workers Scripts:Edit on this
#    account only, with expiry). Never use the Global API Key. See
#    CLOUDFLARE_PRODUCTION.md for the GitHub Environment `production` checklist.
npx wrangler@4 login
# export CLOUDFLARE_API_TOKEN=…   # scoped token from dashboard (never commit)
# export CLOUDFLARE_ACCOUNT_ID=…  # from dashboard (never commit)
# npx wrangler@4 secret put ROUTER_API_KEY   # required for /v1/route + provider proxy

# 2. (Optional) free D1 database
npx wrangler@4 d1 create solum-router
# paste database_id into backend/deploy/cloudflare/backend/wrangler.jsonc (uncomment d1_databases)
npx wrangler@4 d1 execute solum-router --file=db/d1/0001_init.sql

# 3. Secrets (Workers Free — encrypted at rest)
npx wrangler@4 secret put OPENAI_API_KEY
npx wrangler@4 secret put ANTHROPIC_API_KEY
npx wrangler@4 secret put ROUTER_API_KEY
npx wrangler@4 secret put ADMIN_PASSWORD
# Optional: Cloudflare Web Analytics beacon on /ui (see CLOUDFLARE_WEB_ANALYTICS.md)
# npx wrangler@4 secret put CF_WEB_ANALYTICS_TOKEN
# Optional PostHog product analytics (off unless set — never commit the key):
# npx wrangler@4 secret put POSTHOG_API_KEY
# optional POSTHOG_HOST / POSTHOG_DISABLED — see factory/docs/POSTHOG.md

# 3b. Cloudflare Access (required for /ui + /admin* — fail closed until set)
#    See backend/docs/CLOUDFLARE_ACCESS.md (Zero Trust free checklist).
#    Never commit team domain or AUD — set only as Worker secrets/vars:
# npx wrangler@4 secret put CF_ACCESS_TEAM_DOMAIN
# npx wrangler@4 secret put CF_ACCESS_AUD

# 4. Deploy
rustup target add wasm32-unknown-unknown
cargo install worker-build
npx wrangler@4 deploy
```

### Local wasm check (no Cloudflare account)

```bash
rustup target add wasm32-unknown-unknown
cargo check -p router-worker --target wasm32-unknown-unknown
cargo test -p router-worker
```

### GitHub Actions

`.github/workflows/deploy-cloudflare.yml` runs on `workflow_dispatch` and on pushes to `main` that touch the Worker (never on `pull_request` / `pull_request_target`). The deploy job uses GitHub Environment **`production`** and waits for Rust tests, TLA+/Lean/Kani, the Proof report, and cargo-audit/deny before deploying.

If `CLOUDFLARE_API_TOKEN` / `CLOUDFLARE_ACCOUNT_ID` are **unset** in the `production` environment, the job **skips cleanly** (exit 0 + notice). Product CI (`.github/workflows/ci.yml`) is untouched and stays Node-free.

**Owner setup (scoped token + environment secrets):** see [`CLOUDFLARE_PRODUCTION.md`](CLOUDFLARE_PRODUCTION.md).

The deploy job pins `wranglerVersion: "4"` on `cloudflare/wrangler-action@v4` and runs a **gradual** rollout (Workers Free):

1. `wrangler versions upload` — create a version without cutting over 100% traffic
2. `wrangler versions deploy NEW@GRADUAL_PERCENT% OLD@…%` — default **10%** (`GRADUAL_PERCENT`)
3. `factory/scripts/cf_health_gate.sh` — curl `/healthz` until `status=ok`
4. On success → promote `NEW@100%`; on failure → **auto-rollback** `OLD@100%`

Orchestrator: `factory/scripts/cf_gradual_deploy.sh` (see `factory/docs/RUNTIME_VERIFICATION.md`). Older Wrangler defaults fail to load this repo’s `backend/wrangler.jsonc` `main` field (`Missing entry-point`). D1 is **not** bound by default — leave `d1_databases` commented unless the token has D1 Edit. Worker secrets (`ROUTER_API_KEY`, provider keys, …) must be Cloudflare encrypted secrets — never `vars` in `wrangler.jsonc`.

`workflow_dispatch` inputs: `gradual_percent` (default `10`), `skip_promote` (`true` leaves the percentage split after a healthy soak).

### Cost breakdown (Free tier)

| Resource | Free allowance | This deploy |
|---|---|---|
| Workers requests | 100k / day | Used |
| `workers.dev` hostname | Included | Used |
| CPU time | 10 ms / req (Free) | In-process classify + proxy |
| Analytics Engine | 100k data points / day, 10k SQL reads / day | `ROUTER_EVENTS` binding (see [`factory/docs/ANALYTICS_ENGINE.md`](../../factory/docs/ANALYTICS_ENGINE.md)) |
| D1 | 5 GB storage / 5M rows read/day | Optional |
| Containers / R2 / Queues Paid | N/A | **Not used** |

---

## Part 2 — Grok Build cloud staging

Turnkey staging that boots inside a Cursor / Grok Build cloud VM.

### Config

[`.cursor/environment.json`](../.cursor/environment.json):

- `install` — `cargo fetch` + `cargo build -p router-bin --release`
- `start` — sets staging defaults and runs `./backend/scripts/staging.sh start`
- `terminals` — named `staging-router` status/smoke session
- `ports` — exposes `8080`

Staging defaults (also set by `backend/scripts/staging.sh`):

```bash
ROUTER_ENV=staging
ROUTER_STAGING_MODE=true
ROUTER_BIND_ADDR=0.0.0.0:8080
PORT=8080
# Prefer cloud / shell secrets. If unset, staging.sh mints ephemeral values
# (openssl rand) for ROUTER_ADMIN_PASSWORD, ROUTER_ENCRYPTION_KEY, ROUTER_API_KEY.
```

When `ROUTER_STAGING_MODE=true` and `DATABASE_URL` is unset, `router-bin` registers an in-memory `rk_` auth store so `/v1/route` works without Postgres.

### Script

```bash
./backend/scripts/staging.sh start   # postgres if available, else DB-less; bind :8080
./backend/scripts/staging.sh status
./backend/scripts/staging.sh smoke   # /healthz, /ui, /v1/route
./backend/scripts/staging.sh stop
```

Postgres discovery order:

1. Existing `DATABASE_URL`
2. `docker compose up -d postgres` (host port `5433`)
3. Local `pg_isready` on `:5432`
4. Fall back: boot without DB (always succeeds in Grok Build cloud)

### Verify on this VM

```bash
./backend/scripts/staging.sh start
./backend/scripts/staging.sh smoke
curl -fsS http://127.0.0.1:8080/healthz
./backend/scripts/staging.sh stop
```

---

## Verification checklist (before merge)

```bash
cargo fmt --all -- --check
cargo clippy --workspace -- -D warnings
cargo test --workspace
cargo check -p router-worker --target wasm32-unknown-unknown
./backend/scripts/staging.sh start && ./backend/scripts/staging.sh smoke && ./backend/scripts/staging.sh stop
```
