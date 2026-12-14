---
name: runtime-verify
description: >
  Runtime verification and safe rollout for the Weave Router: production
  invariant checks, turmoil/deterministic simulation, TLA NDJSON record/replay,
  feature flags, and Cloudflare Workers Free gradual deployments with health
  gate + auto-rollback. No OpenTelemetry or Prometheus.
---

# Runtime verify

Pure Rust + bash. **No Node** in product/CI verify. Wrangler appears only in the
optional Cloudflare deploy workflow via `wrangler-action`.

## When to use

- Changing failover, cost gate, session pin, or SSE commit boundaries
- Adding or adjusting `ROUTER_FEATURE_*` flags
- Touching Cloudflare deploy / gradual rollout
- After an invariant violation shows up in Workers Observability

## How to run

```bash
./factory/scripts/runtime_verify.sh
cargo test -p router-serving --test simulation
cargo test -p router-serving --test replay
./factory/scripts/cf_health_gate.sh
```

Gradual deploy (requires Cloudflare secrets + `wrangler` on PATH):

```bash
GRADUAL_PERCENT=10 ./factory/scripts/cf_gradual_deploy.sh
```

## Coverage

| Concern | Location |
|---|---|
| Invariants | `router-serving/src/invariants.rs` |
| Simulation | `router-serving/tests/simulation.rs` |
| Replay | `factory/fixtures/replay/` + `tests/replay.rs` |
| Flags | `router-config` `FeatureFlags` |
| Gradual deploy | `cf_gradual_deploy.sh` + `deploy-cloudflare.yml` |

See `factory/docs/RUNTIME_VERIFICATION.md`.
