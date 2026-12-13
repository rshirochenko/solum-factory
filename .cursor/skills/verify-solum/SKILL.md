---
name: verify-solum
description: Verify the Solum ping-pong app over real HTTP and the Vite proxy. Use after backend or frontend behavior changes.
---
# Verify Solum

## Launch

Use a disposable shell session and dedicated ports when busy.

```bash
# terminal A
cd backend
PORT=8080 cargo run

# terminal B (for UI/proxy checks)
cd frontend
npm run dev -- --host 127.0.0.1 --port 5173
```

Ready when:

- `curl -sf http://127.0.0.1:8080/healthz` returns JSON `status: "ok"`
- Vite prints a local URL on `5173`

## Doctor

```bash
curl -sf http://127.0.0.1:8080/healthz | tee /tmp/solum-verify-health.json
curl -sf http://127.0.0.1:8080/api/ping | tee /tmp/solum-verify-get-ping.json
```

Require `status=ok`, `reply=pong`, and increasing `requestId` across calls.

## Drive

Prefer the feature map under `features/`.

Minimum API path:

```bash
curl -sf -X POST http://127.0.0.1:8080/api/ping \
  -H 'content-type: application/json' \
  -d '{"message":"verify-solum","clientId":"verify-solum"}' \
  | tee /tmp/solum-verify-post-ping.json
```

Minimum proxy path (frontend must be running):

```bash
curl -sf -X POST http://127.0.0.1:5173/api/ping \
  -H 'content-type: application/json' \
  -d '{"message":"proxy-verify","clientId":"verify-solum"}' \
  | tee /tmp/solum-verify-proxy-ping.json
```

## Evidence

Keep command stdout JSON under `/tmp/solum-verify-*.json` or copy into `/opt/cursor/artifacts/solum-verify/` when uploading proof. Proof must include the action and resulting payload, not only process startup logs.

## Cleanup

Stop only the backend/frontend processes started for this verification run. Keep evidence files.

## Helpers

```bash
./.cursor/skills/verify-solum/scripts/smoke.sh
```

Runs health + GET/POST ping against `SOLUM_API_BASE` (default `http://127.0.0.1:8080`).
