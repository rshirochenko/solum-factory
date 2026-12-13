# Proxy ping

The Vite dev server proxies `/api` and `/healthz` to the Rust backend so the browser can call same-origin paths.

## Sub-features

- `proxy-health` reaches `/healthz` through `:5173`
- `proxy-post-ping` reaches `/api/ping` through `:5173`

## How to get to it (user POV)

- With the frontend running, call paths on the Vite origin rather than `:8080`

## Driving it with verify-solum

Preconditions:

- Backend on `:8080`
- Frontend dev server on `:5173`

- **Proxy health.** Run `curl -sf http://127.0.0.1:5173/healthz`. Expect `"status":"ok"`.
- **Proxy ping.** Run `curl -sf -X POST http://127.0.0.1:5173/api/ping -H 'content-type: application/json' -d '{"message":"proxy","clientId":"verify"}'`. Expect `"reply":"pong"` and echoed fields.

## Gotchas

- A connection refused on `:5173` means the frontend was not launched; it is not a backend failure.
- Production builds do not include the Vite proxy; only the dev server does.
