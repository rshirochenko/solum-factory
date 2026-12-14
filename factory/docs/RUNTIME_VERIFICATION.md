# Runtime verification and safe rollout

Detect invariant violations on production paths and roll out Worker changes
safely. Telemetry is **Cloudflare-only** (Workers Observability + Analytics
Engine) plus PostHog — **no** OpenTelemetry export and **no** Prometheus
`/metrics`.

| Artifact | Path |
|---|---|
| Structured request logs | `backend/crates/router-telemetry` (`fields`, `RequestLog`, Worker JSON sink) |
| Runtime invariants | `backend/crates/router-serving/src/invariants.rs` |
| Simulation tests | `backend/crates/router-serving/tests/simulation.rs` (turmoil + paused clock) |
| Record / replay | `factory/fixtures/replay/*.ndjson` + `tests/replay.rs` |
| Feature flags | `backend/crates/router-config` → `FeatureFlags` (`ROUTER_FEATURE_*`) |
| Analytics Engine usage | `factory/docs/ANALYTICS_ENGINE.md` (`ROUTER_EVENTS`) |
| Gradual deploy | `factory/scripts/cf_gradual_deploy.sh` + health gate |
| Health gate | `factory/scripts/cf_health_gate.sh` |
| Orchestrator | `factory/scripts/runtime_verify.sh` |
| Skill | `factory/skills/runtime-verify` |
| Workflow | `.github/workflows/deploy-cloudflare.yml` |
| Factory | `factory/factory.yaml` → `x-pstack.runtimeVerification` |

## Runtime invariants

Checked on prod paths; violations emit structured `tracing` errors
(`event=invariant_violation`) for Workers Observability and **never panic**.

| Invariant | Where | Meaning |
|---|---|---|
| `budget_non_negative` | cost gate | `budget_micros` must be ≥ 0 when set |
| `attempts_within_plan` | failover | attempt count ≤ plan length and policy budget |
| `pin_consistency` | sticky pin | non-empty provider/model; `last_served_model` matches |

Disable (emergency only): `ROUTER_FEATURE_RUNTIME_INVARIANTS=false`.

## Simulation

`cargo test -p router-serving --test simulation` covers:

- Injected provider **timeouts** and **network** faults across failover
- **Clock skew** via `tokio::time` pause/advance
- **SSE post-commit** boundary (committed → no failover)
- **turmoil** TCP hosts with `hold` / `partition` against a healthy fallback

## Record / replay

Committed NDJSON under `factory/fixtures/replay/` reuses the TLA failover event
shape (`event`, `seq`, `node`, `outcome`, `attemptIdx`, …) plus replay fields
(`provider`, `model`, `expected_outcome`). CI replays them through
`FailoverExecutor` with no live providers.

## Feature flags

| Env | Default | Purpose |
|---|---|---|
| `ROUTER_FEATURE_RESPONSES_API` | off | OpenAI Responses surface |
| `ROUTER_FEATURE_GEMINI_API` | off | Gemini surface |
| `ROUTER_FEATURE_TASK_DOMAIN` | off | Task-domain routing |
| `ROUTER_FEATURE_POLICY_PIN` | off | Honour `x-weave-policy-pin` fail-closed |
| `ROUTER_FEATURE_RUNTIME_INVARIANTS` | **on** | Structured invariant logs |

## Cloudflare gradual deployments (Workers Free)

Workers Free supports percentage rollouts between two versions
([docs](https://developers.cloudflare.com/workers/configuration/versions-and-deployments/gradual-deployments/)).

Flow (also encoded in `deploy-cloudflare.yml` when secrets are set):

1. `wrangler versions upload -c backend/wrangler.jsonc` — create a version **without** sending 100% traffic
2. `wrangler versions deploy NEW@N% OLD@(100-N)% --yes` — start gradual rollout (`GRADUAL_PERCENT`, default **10**)
3. `cf_health_gate.sh` — curl `/healthz` until `status=ok` (or fail)
4. On success → promote `NEW@100%`; on failure → **auto-rollback** `OLD@100%`

Local dry-run (no account required beyond env placeholders):

```bash
CF_GRADUAL_DRY_RUN=1 CLOUDFLARE_API_TOKEN=x CLOUDFLARE_ACCOUNT_ID=y \
  ./factory/scripts/cf_gradual_deploy.sh
```

CI product jobs stay **Node-free**. Wrangler runs only inside
`cloudflare/wrangler-action` on the optional deploy workflow (same as before).

## Explicit non-goals

- OpenTelemetry exporters / collectors
- Prometheus `/metrics` endpoints
- Node.js in product or CI verify paths
- Python in the router runtime

## How to run

```bash
./factory/scripts/runtime_verify.sh
cargo test -p router-serving --test simulation
cargo test -p router-serving --test replay
./factory/scripts/cf_health_gate.sh
```
