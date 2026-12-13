# solum-factory

GitHub software factory for Solum — Open Factory Spec + embedded pstack, targeting
the Weave Router Rust port (**pure Rust** Axum workspace: single `router-bin` +
Postgres 16, **zero Node.js**, **zero Python** in the router runtime).

Repository: `https://github.com/rshirochenko/solum-factory`

## Docs

| Doc | Purpose |
|---|---|
| [`docs/SELF_HOSTED.md`](docs/SELF_HOSTED.md) | Operator guide: architecture, Compose/`--seed`, env vars, API curls, verify |
| [`docs/DEPLOYMENT.md`](docs/DEPLOYMENT.md) | Cloudflare Workers Free ($0/mo) + Grok Build cloud staging |
| [`docs/specs/weave-router-rust-port.md`](docs/specs/weave-router-rust-port.md) | Stage 1 port spec (Gate-approved) |
| [`NOTICE`](NOTICE) | Apache-2.0 attribution for upstream [`weave-os/router`](https://github.com/weave-os/router) |
| [`LICENSE`](LICENSE) | Apache License 2.0 |
| [`docs/db/solum-squash.md`](docs/db/solum-squash.md) | Squashed Postgres allowlist (P0–P3) |

## Layout

```text
solum-factory/
├── Cargo.toml                         # Rust workspace root
├── LICENSE / NOTICE                   # Apache-2.0 + upstream attribution
├── crates/                            # router-bin, router-api, router-ui, …
├── db/migrations/                     # sqlx squashed baseline (0001_solum_init)
├── docs/SELF_HOSTED.md                # Self-host operator guide
├── docs/DEPLOYMENT.md                 # Workers Free + Grok Build staging
├── docs/specs/weave-router-rust-port.md
├── docs/db/solum-squash.md
├── db/d1/                             # Optional Cloudflare D1 (SQLite) free-tier schema
├── crates/router-worker/              # Cloudflare Workers Free (wasm) surface
├── deploy/cloudflare/wrangler.jsonc
├── .cursor/environment.json           # Grok Build cloud staging
├── scripts/staging.sh                 # Staging start/stop/status/smoke
├── docker-compose.yml                 # Postgres + Rust router only
├── .env.example
├── Dockerfile
├── factory.yaml
└── scripts/validate_factory.py        # KEEP — Python factory/schema check only
```

**Explicit absences:** no Node/`package.json`, no Python HMM sidecar, no PubSub
emulator. Admin console is pure-Rust `/ui`; classifier + HMM run in-process.

## Run locally

Full walkthrough (env table, API curls, admin `/ui`): **[`docs/SELF_HOSTED.md`](docs/SELF_HOSTED.md)**.

### Docker Compose (Postgres + router)

```bash
docker compose up --build
# curl localhost:8080/startupz   # {"status":"ok","database":"ok"}

export DATABASE_URL='postgresql://router:router@localhost:5433/router?sslmode=disable'
cargo run -p router-bin -- --seed   # prints rk_… once
```

Host Postgres port is `5433` (see `.env.example`).

### Cargo (health-only; DB optional)

```bash
cargo run -p router-bin
# curl localhost:8080/livez
# curl localhost:8080/startupz   # database: not_configured without DATABASE_URL
```

## Test / verify

```bash
python3 scripts/validate_factory.py
cargo test --workspace
cargo clippy --workspace -- -D warnings
```

Canonical agent recipe: `skills/router-verify/SKILL.md`.

## Deploy

- **Cloudflare Workers Free ($0/mo):** see [`docs/DEPLOYMENT.md`](docs/DEPLOYMENT.md) — `wrangler deploy`, optional D1, secrets for provider keys.
- **Grok Build cloud staging:** `.cursor/environment.json` + `./scripts/staging.sh start|smoke|stop`.

## Factory notes

- Spec: [`docs/specs/weave-router-rust-port.md`](docs/specs/weave-router-rust-port.md)
- Self-host: [`docs/SELF_HOSTED.md`](docs/SELF_HOSTED.md)
- Deploy: [`docs/DEPLOYMENT.md`](docs/DEPLOYMENT.md)
- Intake labels: `factory:solum` / `factory:router`
- Runner: `runners/linux-rust.yaml` (Rust + Python3 for validate; **no Node**)
