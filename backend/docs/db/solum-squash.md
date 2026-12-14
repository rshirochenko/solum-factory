# Solum Postgres squash provenance

## Source

Squashed from [`weave-os/router`](https://github.com/weave-os/router) **head schema** (178 golang-migrate ups under `backend/db/migrations/`, prefixes 0001–0180 with gaps). Inspected via shallow clone at `/tmp/weave-os-router` and by applying the upstream chain to a throwaway Postgres 16, then selecting only self-hosted P0–P3 objects.

Solum does **not** vendor the 178-file chain. Future schema growth lands as forward-only sqlx migrations (`0002_…`, …).

## Allowlist (schema `router`)

| Table | Why (P0–P3) |
|---|---|
| `model_router_installations` | Tenants; routing prefs / excluded & allowed models / preferred provider |
| `model_router_api_keys` | `rk_` / `ra_` / session-issuer keys |
| `model_router_external_api_keys` | Encrypted BYOK provider keys |
| `session_pins` | Sticky routing pins + failover counters |
| `session_strategy_preferences` | Per-session strategy overrides |
| `model_router_request_telemetry` | Route/upstream latency, costs (micros), planner/pin fields |
| `model_router_users` | End-user identities for admin/analytics |
| `global_automatic_routing_exclusions` | Deployment-wide soft model exclusions |
| `router_feedback` | Operator/user routing feedback |
| `request_feedback` | Per-request feedback |

### Usage dashboard views (same baseline)

| View | Why |
|---|---|
| `usage_by_day` | Requests + cost (USD micros) + failover counts per UTC day |
| `usage_by_model` | Requests + cost grouped by decision/requested model |
| `usage_by_provider` | Requests + cost grouped by decision provider |
| `usage_failover_rate` | Overall failover rate across request spans |

### Explicit non-tables (admin auth)

Upstream self-hosted admin login uses `ROUTER_ADMIN_PASSWORD` + signed HTTP cookies (HMAC). There is **no** `admin_users` / `admin_sessions` table at head; Solum mirrors that (Issue 04 wires auth).

## Managed-only objects omitted

Examples deliberately **not** in `0001_solum_init`:

- Serving admission / registry: `serving_request_attribution`, `session_release_bindings`, `installation_profile_assignments`, `installation_channel_permissions`, …
- Subscription pools: `model_router_subscription_accounts`, `subscriber_*`, …
- Credit / billing ledgers: `organization_credit_*`, `subscriber_credit_*`, spend-limit tables, …
- Agreement-shadow / blind experiments: `agreement_shadow_states`, `blind_router_experiment_*`, …
- Managed credential subjects / WIF federation tables: `credential_subjects`, `credential_subject_*`, …
- Cloud-only telemetry columns (serving_target, subscription_*, cohort_*, worker_image_digest, …) — stripped from the telemetry table in the squash

Managed-only **columns** on otherwise-allowlisted tables (e.g. `pool_subject_id`, `credential_subject_id`, subscription allowlists on installations) are also omitted so the squash stays FK-closed without managed tables.

## Files

- `backend/db/migrations/0001_solum_init.up.sql` — create schema + allowlisted tables
- `backend/db/migrations/0001_solum_init.down.sql` — drop those tables + schema
- Runner: `router-db` via `sqlx::migrate!`

## sqlx bookkeeping note

`router-db` forces `search_path=public` on connect so `_sqlx_migrations` stays in `public` when the DB role is also named `router` (Postgres default `"$user", public` would otherwise shadow bookkeeping once schema `router` exists).
