# Workers Analytics Engine — per-request usage

Product / usage analytics for `solum-router` on Cloudflare Workers Free.
One data point is written per completed request from `router-worker`
(`ROUTER_EVENTS` → dataset `router_events`). No extra service; no OpenTelemetry,
Prometheus, or Sentry.

| Artifact | Path |
|---|---|
| Typed event schema | `backend/crates/router-worker/src/analytics_event.rs` |
| Write path | `backend/crates/router-worker/src/worker_main.rs` |
| Wrangler binding | `backend/wrangler.jsonc` + `backend/deploy/cloudflare/wrangler.jsonc` |
| Factory allow-list | `factory/factory.yaml` → `x-pstack.runtimeVerification.telemetry` |

## Schema (fixed order)

| AE column | Field | Notes |
|---|---|---|
| `index1` | hashed tenant / API-key id | SHA-256 hex; empty key → `anonymous` |
| `blob1` | model | Route decision or request body |
| `blob2` | provider | e.g. `openai`, `anthropic` |
| `blob3` | route | Normalized path (`/v1/route`, …) |
| `blob4` | status class | `2xx` / `4xx` / `5xx` / … |
| `blob5` | failover | `yes` / `no` |
| `blob6` | stream | `yes` / `no` |
| `double1` | latency_ms | Worker wall time for the request |
| `double2` | prompt_tokens | `0` when unknown |
| `double3` | completion_tokens | `0` when unknown |
| `double4` | cost_micros | `0` when unknown |

Writes are fire-and-forget (`writeDataPoint` returns immediately). Binding or
write failures are logged with `console_log!` and never fail the HTTP response.

Workers Free allowance: **100k data points / day** and **10k SQL reads / day**
(see [Analytics Engine pricing](https://developers.cloudflare.com/analytics/analytics-engine/pricing/)).

## SQL API

Endpoint:

```text
POST https://api.cloudflare.com/client/v4/accounts/<account_id>/analytics_engine/sql
Authorization: Bearer <Account Analytics Read token>
```

Replace `<account_id>` and the token from the Cloudflare dashboard. Never commit
tokens or account IDs.

Confirm the dataset exists:

```sql
SHOW TABLES
```

### Requests per model (last 24h)

```sql
SELECT
  blob1 AS model,
  SUM(_sample_interval) AS requests
FROM router_events
WHERE timestamp > NOW() - INTERVAL '1' DAY
GROUP BY model
ORDER BY requests DESC
```

### p95 latency (last 24h)

```sql
SELECT
  QUANTILEEXACTWEIGHTED(double1, 0.95, _sample_interval) AS p95_latency_ms
FROM router_events
WHERE timestamp > NOW() - INTERVAL '1' DAY
```

### Cost per day (last 7 days)

```sql
SELECT
  toDate(timestamp) AS day,
  SUM(_sample_interval * double4) AS cost_micros
FROM router_events
WHERE timestamp > NOW() - INTERVAL '7' DAY
GROUP BY day
ORDER BY day
```

### Failover rate (last 24h)

```sql
SELECT
  SUM(_sample_interval) AS requests,
  SUM(if(blob5 = 'yes', _sample_interval, 0)) AS failovers,
  SUM(if(blob5 = 'yes', _sample_interval, 0)) / SUM(_sample_interval) AS failover_rate
FROM router_events
WHERE timestamp > NOW() - INTERVAL '1' DAY
```

## Local verification

```bash
cargo test -p router-worker analytics_event
cargo check -p router-worker --target wasm32-unknown-unknown
```

After deploy, hit `/healthz` or `/v1/route`, wait ~a minute, then run the SQL
API queries above.
