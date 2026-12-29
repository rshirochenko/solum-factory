# solum-factory

GitHub software factory for Solum — Open Factory Spec + embedded pstack, targeting
the Weave Router Rust port (**pure Rust** Axum workspace: single `router-bin` +
Postgres 16, **zero Node.js**, **zero Python** in the router runtime).

Repository: `https://github.com/rshirochenko/solum-factory`

## Docs

| Doc | Purpose |
|---|---|
| [`backend/docs/SELF_HOSTED.md`](backend/docs/SELF_HOSTED.md) | Operator guide: architecture, Compose/`--seed`, env vars, API curls, verify |
| [`backend/docs/DEPLOYMENT.md`](backend/docs/DEPLOYMENT.md) | Cloudflare Workers Free ($0/mo) + Grok Build cloud staging |
| [`factory/docs/UPSTREAM_SYNC.md`](factory/docs/UPSTREAM_SYNC.md) | Track `weave-os/router` releases; ticket-by-ticket Rust mirror |
| [`factory/docs/SECURITY_SCANNING.md`](factory/docs/SECURITY_SCANNING.md) | cargo-deny + cargo-audit + Dependabot; `security-finding` issues |
| [`factory/docs/DEPS_REFRESH.md`](factory/docs/DEPS_REFRESH.md) | Weekly crates/toolchain/Actions/Wrangler/upstream freshness; `deps-refresh` issues |
| [`factory/docs/PROOF_REPORT.md`](factory/docs/PROOF_REPORT.md) | Per-PR sticky proof report (TLA / Lean / Kani / fuzz / mutants) |
| [`factory/docs/FOREMAN_CF.md`](factory/docs/FOREMAN_CF.md) | Cloudflare Workers + Workflows scheduler for maintenance workflows via pinned `foreman-cf` |
| [`factory/docs/specs/weave-router-rust-port.md`](factory/docs/specs/weave-router-rust-port.md) | Stage 1 port spec (Gate-approved) |
| [`NOTICE`](NOTICE) | Apache-2.0 attribution for upstream [`weave-os/router`](https://github.com/weave-os/router) |
| [`LICENSE`](LICENSE) | Apache License 2.0 |
| [`backend/docs/db/solum-squash.md`](backend/docs/db/solum-squash.md) | Squashed Postgres allowlist (P0–P3) |

## Layout

```text
solum-factory/
├── Cargo.toml / Cargo.lock / rust-toolchain.toml   # workspace root (members under backend/)
├── LICENSE / NOTICE / .env.example
├── .github/ / .cursor/ / .cargo/                   # CI, agent rules, cargo-mutants config
├── backend/
│   ├── crates/                    # router-bin, router-*, router-worker, …
│   ├── db/migrations/             # sqlx squashed baseline (0001_solum_init)
│   ├── db/d1/                     # optional Cloudflare D1 schema
│   ├── deploy/cloudflare/         # wrangler deploy config
│   ├── wrangler.jsonc             # Workers Free entry
│   ├── Dockerfile / docker-compose.yml
│   ├── docs/                      # SELF_HOSTED, DEPLOYMENT, db squash notes
│   └── scripts/staging.sh
├── frontend/                      # plain HTML/CSS for /ui (embedded by router-ui)
└── factory/
    ├── factory.yaml / workers/ / stages/ / skills/ / scorers/ / automations/
    ├── scripts/                   # validate_factory, smoke, tla/lean/kani/fuzz/mutants
    ├── proofs/lean/ / specs/tla/ / fuzz/
    └── docs/                      # verification + upstream-sync + port Spec
```

**Explicit absences:** no Node/`package.json`, no Python HMM sidecar, no PubSub
emulator. Admin console is pure-Rust `/ui` with static assets in `frontend/`;
classifier + HMM run in-process.

## Run locally

Full walkthrough (env table, API curls, admin `/ui`): **[`backend/docs/SELF_HOSTED.md`](backend/docs/SELF_HOSTED.md)**.

### Docker Compose (Postgres + router)

```bash
docker compose -f backend/docker-compose.yml up --build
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
cargo fmt --check
cargo clippy --workspace -- -D warnings
cargo test --workspace
./factory/scripts/smoke.sh
python3 factory/scripts/validate_factory.py
python3 -m unittest factory/scripts/test_upstream_sync.py
bash factory/scripts/check_no_node.sh
```

Canonical agent recipe: `factory/skills/router-verify/SKILL.md`. CI:
`.github/workflows/ci.yml` (Linux Rust; no Node).

## Deploy

- **Cloudflare Workers Free ($0/mo):** see [`backend/docs/DEPLOYMENT.md`](backend/docs/DEPLOYMENT.md) — `wrangler deploy -c backend/wrangler.jsonc`, optional D1, secrets for provider keys.
- **Grok Build cloud staging:** `.cursor/environment.json` + `./backend/scripts/staging.sh start|smoke|stop`.

## Factory notes

- Spec: [`factory/docs/specs/weave-router-rust-port.md`](factory/docs/specs/weave-router-rust-port.md)
- Self-host: [`backend/docs/SELF_HOSTED.md`](backend/docs/SELF_HOSTED.md)
- Deploy: [`backend/docs/DEPLOYMENT.md`](backend/docs/DEPLOYMENT.md)
- Upstream sync: [`factory/docs/UPSTREAM_SYNC.md`](factory/docs/UPSTREAM_SYNC.md) (`factory/skills/upstream-sync`)
- Intake labels: `factory:solum` / `factory:router` / `upstream-sync`
- Runner: `factory/runners/linux-rust.yaml` (Rust + Python3 for validate; **no Node**)

### Upstream release check

```bash
python3 factory/scripts/check_upstream_releases.py --markdown
python3 -m unittest factory/scripts/test_upstream_sync.py
```
