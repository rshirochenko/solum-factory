# solum-factory

GitHub software factory for Solum — Open Factory Spec + embedded pstack, targeting
the Weave Router Rust port (**pure Rust** Axum workspace: single `router-bin` +
Postgres 16, **zero Node.js**, **zero Python** in the router runtime).

Repository: `https://github.com/rshirochenko/solum-factory`

## Docs

| Doc | Purpose |
|---|---|
| [`docs/SELF_HOSTED.md`](docs/SELF_HOSTED.md) | Operator guide: architecture, Compose/`--seed`, env vars, API curls, verify |
| [`docs/UPSTREAM_SYNC.md`](docs/UPSTREAM_SYNC.md) | Track `weave-os/router` releases; ticket-by-ticket Rust mirror |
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
├── docs/specs/weave-router-rust-port.md
├── docs/db/solum-squash.md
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
cargo fmt --check
cargo clippy --workspace -- -D warnings
cargo test --workspace
./scripts/smoke.sh
python3 scripts/validate_factory.py
python3 -m unittest scripts/test_upstream_sync.py
```

Canonical agent recipe: `skills/router-verify/SKILL.md`. CI:
`.github/workflows/ci.yml` (Linux Rust; no Node).

## Factory notes

- Spec: [`docs/specs/weave-router-rust-port.md`](docs/specs/weave-router-rust-port.md)
- Self-host: [`docs/SELF_HOSTED.md`](docs/SELF_HOSTED.md)
- Upstream sync: [`docs/UPSTREAM_SYNC.md`](docs/UPSTREAM_SYNC.md) (`skills/upstream-sync`)
- Intake labels: `factory:solum` / `factory:router` / `upstream-sync`
- Runner: `runners/linux-rust.yaml` (Rust + Python3 for validate; **no Node**)

### Upstream release check

```bash
python3 scripts/check_upstream_releases.py --markdown
python3 -m unittest scripts/test_upstream_sync.py
```
