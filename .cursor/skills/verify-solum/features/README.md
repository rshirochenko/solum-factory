# Solum verification map

Maintained recipes for proving Solum's user-visible and HTTP behavior.

## Baseline preconditions

- Backend listening on `http://127.0.0.1:8080`
- For proxy/UI checks, frontend on `http://127.0.0.1:5173` with Vite proxy enabled
- `verify-solum` doctor checks pass
- Drive only instances started by the verification run

## Features

- [Ping API](./ping-api.md) — direct Rust `/api/ping` and `/healthz` contract
- [Proxy ping](./proxy-ping.md) — browser-origin `/api/ping` through Vite
- [Ping console](./ping-console.md) — UI send/history/latency path
