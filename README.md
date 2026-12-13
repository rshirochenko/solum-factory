# solum-factory

GitHub software factory for Solum — Open Factory Spec + embedded pstack, targeting
the Weave Router Rust port (pure Rust Axum workspace).

Repository: `https://github.com/rshirochenko/solum-factory`

## Layout

```text
solum-factory/
├── Cargo.toml                         # Rust workspace root
├── crates/                            # router-bin, router-api, router-config, router-db, …
├── db/migrations/                     # sqlx squashed baseline (0001_solum_init)
├── docs/db/solum-squash.md            # P0–P3 table allowlist + squash provenance
├── docker-compose.yml                 # Postgres + Rust router only
├── .env.example
├── Dockerfile
├── factory.yaml
├── scripts/validate_factory.py        # KEEP — Python factory/schema check only
└── docs/specs/weave-router-rust-port.md
```

**Explicit absences:** no Node/`package.json`, no Python HMM sidecar, no PubSub emulator.

## Run locally

### Cargo (health-only; DB optional)

```bash
cargo run -p router-bin
# listens on :8080 (override with PORT)
# curl localhost:8080/livez
# curl localhost:8080/startupz   # database: not_configured without DATABASE_URL
```

### Docker Compose (Postgres + router)

```bash
docker compose up --build
# applies exactly one sqlx migration version on boot
# curl localhost:8080/startupz   # {"status":"ok","database":"ok"}
```

Host Postgres port is `5433` (see `.env.example`). Schema allowlist:
`docs/db/solum-squash.md`.

## Test / verify

```bash
python3 scripts/validate_factory.py
cargo test --workspace
cargo clippy --workspace -- -D warnings

# Optional migration round-trip against a live Postgres:
# DATABASE_URL=postgresql://router:router@localhost:5433/router?sslmode=disable \
#   cargo test -p router-db -- --ignored  # (integration runs when DATABASE_URL is set)
```

Canonical agent recipe: `skills/router-verify/SKILL.md`.

## Factory notes

- Spec: [`docs/specs/weave-router-rust-port.md`](docs/specs/weave-router-rust-port.md)
- Intake labels: `factory:solum` / `factory:router`
- Runner: `runners/linux-rust.yaml` (Rust + Python3 for validate; **no Node**)
