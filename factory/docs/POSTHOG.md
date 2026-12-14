# PostHog product analytics

PostHog (hosted free tier) is the **only** third-party analytics service allowed
for the Weave Router. Cloudflare Workers Observability + Analytics Engine cover
ops telemetry; PostHog covers product analytics.

| Surface | Crate / path |
|---|---|
| Typed events + native batch client | `backend/crates/router-analytics` |
| Worker capture (`fetch` + `wait_until`) | `backend/crates/router-worker/src/posthog.rs` |
| `/ui` snippet injection | `router-ui` + `router-analytics::ui_snippet` |
| Config | `POSTHOG_API_KEY`, `POSTHOG_HOST`, `POSTHOG_DISABLED` |

## Defaults

- **Off** unless `POSTHOG_API_KEY` is set.
- `POSTHOG_DISABLED=true` forces a no-op even when a key is present.
- `POSTHOG_HOST` defaults to `https://us.i.posthog.com` (EU: `https://eu.i.posthog.com`).
- Capture failures are warn-logged only — they never fail or block a request.
- Bounded in-memory queue (drop on overflow). Native client batches via `/batch/`.

## Identity and privacy

- `distinct_id` = SHA-256 hex of the API key id / presented key / tenant id.
- Never send raw API keys, prompts, completions, or Authorization headers.
- Property structs live in `router_analytics::events` so names cannot drift.

## Event schema

| Event | Properties |
|---|---|
| `request_completed` | `model`, `provider`, `status_class`, `stream`, `failover`, `latency_ms`, `input_tokens`, `output_tokens`, `cost_micros`, optional `route` |
| `failover_triggered` | `from_provider`, `from_model`, `to_provider`, `to_model`, `attempts` |
| `budget_exceeded` | `budget_micros`, optional `estimated_micros`, optional `model` |
| `api_key_created` | `scope`, optional `key_id` (never the raw key) |

`/ui` also tracks console actions via the browser snippet when configured:
`console_login`, `console_key_created`, `console_byok_saved`, `console_logout`, …

## Operator setup (Roman)

Never commit the PostHog project key. Set it as a secret:

```bash
# Cloudflare Worker
npx wrangler@4 secret put POSTHOG_API_KEY -c backend/wrangler.jsonc
# optional:
# npx wrangler@4 secret put POSTHOG_HOST -c backend/wrangler.jsonc   # or vars: POSTHOG_HOST
# npx wrangler@4 secret put POSTHOG_DISABLED -c backend/wrangler.jsonc

# Native / staging VM
export POSTHOG_API_KEY=phc_…
export POSTHOG_HOST=https://us.i.posthog.com   # optional
```

After deploy, send a test `/v1/route` or `/v1/chat/completions` request and
confirm `request_completed` appears in the PostHog project.

## Explicit non-goals

- No OpenTelemetry exporters, Prometheus `/metrics`, or Sentry.
- No Node SDK and no Python runtime sidecars.
- No CSP change required today (the `/ui` pages do not ship a CSP header).
  If a CSP is added later, allow `https://*.i.posthog.com` / `https://*-assets.i.posthog.com`.
