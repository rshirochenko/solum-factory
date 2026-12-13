---
name: router-verify
description: >
  Stub factory skill for proving the Solum Weave Router surface (Issue 01).
  Commands grow with Issues 02–15; keep validate_factory.py and cargo-only checks.
---
# Router verify (stub)

Canonical factory recipe while the ping-pong starter still exists on `main`.
Prefer these commands over Node/`npm`. Full feature maps land in Issue 15.

## Factory / schema

```bash
python3 scripts/validate_factory.py
```

Keep this Python check — factory YAML/schema only, not part of the router runtime.

## Rust workspace (when Cargo workspace exists)

```bash
cargo test --workspace
cargo clippy --workspace -- -D warnings
```

Until the workspace lands (Issue 02), fall back to the transitional ping-pong
backend:

```bash
cd backend && cargo test
```

## Integration (when Compose exists)

```bash
docker compose up -d --build
cargo test -p smoke -- --ignored
```

No `npm` / `pnpm` / `node` steps. No Python HMM/task-domain sidecars.

## Transitional ping-pong proof

While `backend/` + `frontend/` ping-pong remain, HTTP smoke via
`.cursor/skills/verify-solum/scripts/smoke.sh` (or `skills/ping-pong-verify`)
still counts as evidence for starter-path changes. Router feature maps
(health, route decision, messages stream, chat completions, admin login)
replace that path once the product surface moves.
