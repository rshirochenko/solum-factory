# Ping API

The Rust backend exposes health and ping-pong JSON endpoints used by the UI and factory verification.

## Sub-features

- `healthz-ok` returns service health metadata.
- `ping-get` returns a pong without a body.
- `ping-post` echoes an optional message and client id.
- `ping-reject-oversize` rejects messages over 280 characters.

## How to get to it (user POV)

- Call `GET /healthz`
- Call `GET /api/ping`
- Call `POST /api/ping` with JSON `{ "message", "clientId" }`

## Driving it with verify-solum

Preconditions:

- Backend healthy at `http://127.0.0.1:8080`
- No auth required

- **Health.** Run `curl -sf http://127.0.0.1:8080/healthz`. Response includes `"status":"ok"`.
- **GET ping.** Run `curl -sf http://127.0.0.1:8080/api/ping`. Response includes `"reply":"pong"` and a numeric `requestId`.
- **POST ping.** Run `curl -sf -X POST http://127.0.0.1:8080/api/ping -H 'content-type: application/json' -d '{"message":"hello","clientId":"verify"}'`. Response echoes `message` and `clientId`.
- **Oversize.** Run the same POST with a 281-character message and expect HTTP 400.

## Gotchas

- JSON fields are camelCase (`requestId`, `serverTime`, `clientId`).
- `requestId` is process-local and resets when the server restarts.
