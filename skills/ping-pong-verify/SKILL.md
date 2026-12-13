---
name: ping-pong-verify
description: Shared factory skill for proving the Solum ping-pong HTTP contract.
---
# Ping-pong verify

## Backend

```bash
cd backend
cargo test
PORT=8080 cargo run
curl -s http://127.0.0.1:8080/healthz
curl -s http://127.0.0.1:8080/api/ping
curl -s -X POST http://127.0.0.1:8080/api/ping \
  -H 'content-type: application/json' \
  -d '{"message":"factory-check","clientId":"skill"}'
```

Expect JSON with `reply: "pong"`, `requestId`, `serverTime`, `service`, and `version`.

## Frontend proxy path

With the backend on `:8080` and `npm run dev` in `frontend/`:

```bash
curl -s -X POST http://127.0.0.1:5173/api/ping \
  -H 'content-type: application/json' \
  -d '{"message":"proxy-check","clientId":"skill"}'
```

A successful proxied response proves Vite → Axum wiring.
