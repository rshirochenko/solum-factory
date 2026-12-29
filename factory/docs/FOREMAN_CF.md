# Scheduled maintenance via `foreman-cf` (Cloudflare Workers + Workflows)

`solum-factory` integrates [`rshirochenko/foreman-cf`](https://github.com/rshirochenko/foreman-cf)
as a pinned external Cloudflare Workers + Workflows scheduler for the
repository's recurring maintenance jobs.

## Why a separate v0.2.0 subtree

`factory/factory.yaml` uses Open Factory Spec `v0.1` (`x-pstack`, GitHub
webhook automations, conditional transitions, human gates, `skills/`, and
`scorers/`). `foreman-cf`'s Rust compiler strictly enforces the schedule-first
Open Factory Spec `v0.2.0` subset (`repositories: []`, `provider: schedule` /
`event: cron_fired`, at most 10 enabled schedules, no extra directories).

To keep both intact and satisfy `solum-factory`'s zero-Node and crate-DAG gates,
`factory/foreman-cf/` holds only:

| Artifact | Purpose |
|---|---|
| `factory/foreman-cf/pin.json` | Exact pinned commit SHA of `rshirochenko/foreman-cf` + `wasm-bindgen-cli` version & SHA-256 |
| `factory/foreman-cf/factories/solum-factory/` | Open Factory Spec `v0.2.0` scheduled factory (`factory.yaml`, `workers/dispatcher/`, 9 `automations/`) |
| `factory/foreman-cf/dispatcher.js` | Private Cloudflare service Worker (`solum-foreman-dispatcher`) mapping allowlisted `(automation, schedule)` pairs to GitHub `workflow_dispatch` |
| `factory/foreman-cf/dispatcher.test.mjs` | Zero-dependency offline unit tests (`node --test`) for the dispatcher Worker |
| `factory/foreman-cf/wrangler.dispatcher.jsonc` | Private service Worker Wrangler config (`workers_dev: false`, `preview_urls: false`, Workers Observability enabled) |
| `factory/foreman-cf/wrangler.coordinator.jsonc` | Coordinator + Workflow Wrangler config (`solum-foreman` / `solum-foreman-run`, `EXECUTOR: "service"`) |
| `factory/scripts/foreman_cf_build.sh` | Zero-Node script to fetch the pinned `foreman-cf` SHA into ignored `.build/` and run `plan` or `build` |
| `factory/scripts/test_foreman_cf.py` | Stdlib Python tests validating the pin, v0.2.0 factory tree, cron alignment, allowlist parity, Wrangler hardening, and deploy workflow |
| `.github/workflows/deploy-foreman.yml` | Gated `main` + `workflow_dispatch` deploy workflow (`environment: production`, skips cleanly when secrets are unset) |

## Scheduled maintenance jobs (10 / 10 `MAX_SCHEDULES`)

Every recurring GitHub Actions maintenance schedule in `.github/workflows/` is
mirrored 1:1 (enforced by `factory/scripts/validate_factory.py`):

| Automation | Schedule | Cron (UTC) | Workflow | `workflow_dispatch` inputs |
|---|---|---|---|---|
| `upstream-sync` | `daily` | `0 2 * * *` | `upstream-sync.yml` | `{}` |
| `canary` | `daily` | `30 5 * * *` | `canary.yml` | `{"mode": "daily"}` |
| `canary` | `weekly-e2e` | `0 9 * * 1` | `canary.yml` | `{"mode": "e2e"}` |
| `live-worker-smoke` | `daily` | `15 6 * * *` | `live-worker-smoke.yml` | `{}` |
| `mutants` | `weekly` | `15 6 * * 1` | `mutants.yml` | `{"mode": "full"}` |
| `fuzz` | `nightly` | `17 6 * * *` | `fuzz.yml` | `{"mode": "nightly"}` |
| `security` | `daily` | `20 6 * * *` | `security.yml` | `{"open_issues": "true"}` |
| `refactor-signals` | `weekly` | `0 7 * * 1` | `refactor-signals.yml` | `{}` |
| `agent-evals` | `weekly` | `0 7 * * 1` | `agent-evals.yml` | `{}` |
| `deps-refresh` | `weekly` | `0 8 * * 1` | `deps-refresh.yml` | `{}` |

## Security & idempotency posture

- **Private Workers only**: both `solum-foreman` and `solum-foreman-dispatcher`
  set `workers_dev: false` and `preview_urls: false` (no public HTTP routes).
- **Hard-coded allowlist**: `dispatcher.js` ignores all prompt/message text and
  only dispatches exact `(automation, schedule)` pairs on
  `rshirochenko/solum-factory` ref `main` with frozen inputs.
- **No secrets in `vars`**: `GITHUB_DISPATCH_TOKEN` is stored exclusively as an
  encrypted Cloudflare Worker secret on `solum-foreman-dispatcher`. When unset,
  the dispatcher returns `{"state": "not_configured"}` without making external
  calls.
- **Pre-flight deduplication**: before calling `POST .../dispatches`, the
  dispatcher queries recent `main` runs (`workflow_dispatch` or `schedule`) for
  that workflow. If a run already exists in the scheduled slot window
  (`[-5m, +15m]`) or is actively queued/in progress nearby, it returns
  `{"state": "already_dispatched"}` instead of dispatching a duplicate. This
  protects both Cloudflare Workflow step retries and migration overlap.
- **Dry-run override**: set `DISPATCH_MODE` to `"dry-run"` to exercise the full
  coordinator + Workflow + service-binding loop without calling GitHub.
- **Gated CI deploy**: `.github/workflows/deploy-foreman.yml` runs only on
  `push` to `main` (path-filtered) or `workflow_dispatch`, waits on
  `factory/scripts/deploy_cloudflare_gates.sh`, uses GitHub Environment
  `production`, and skips cleanly when `CLOUDFLARE_API_TOKEN` /
  `CLOUDFLARE_ACCOUNT_ID` are unset.

## Local verification

```bash
# Factory schema + workflow/allowlist parity + wrangler hardening (zero Node)
python3 factory/scripts/validate_factory.py
python3 -m unittest factory/scripts/test_foreman_cf.py -v

# Plan due runs with the real pinned foreman-cf Rust compiler (zero Node)
bash factory/scripts/foreman_cf_build.sh plan 2026-12-28T08:00:00Z

# Full Wasm build (requires wasm32-unknown-unknown target + pinned wasm-bindgen-cli)
bash factory/scripts/foreman_cf_build.sh build

# Optional local dispatcher unit tests (requires Node >= 22, zero npm packages)
node --test factory/foreman-cf/dispatcher.test.mjs
```

## First-deployment checklist (manual)

1. Ensure the `production` GitHub Environment has `CLOUDFLARE_API_TOKEN`
   (scoped with **Workers Scripts: Edit** and **Workflows: Edit**) and
   `CLOUDFLARE_ACCOUNT_ID`.
2. Deploy via **Actions → Deploy Foreman Scheduler → Run workflow** (start with
   `dry_run_only: true` first to validate bundles, then `false`), or manually:

   ```bash
   bash factory/scripts/foreman_cf_build.sh build
   wrangler deploy -c factory/foreman-cf/wrangler.dispatcher.jsonc
   wrangler deploy -c factory/foreman-cf/wrangler.coordinator.jsonc
   ```

3. Create a fine-grained GitHub PAT scoped **only** to
   `rshirochenko/solum-factory` with **Actions: Read and write** (and Metadata:
   Read) and store it on the private dispatcher Worker:

   ```bash
   wrangler secret put GITHUB_DISPATCH_TOKEN -c factory/foreman-cf/wrangler.dispatcher.jsonc
   ```

4. Verify runs in Cloudflare **Workers & Pages → Workflows → solum-foreman-run**
   using instance IDs from `bash factory/scripts/foreman_cf_build.sh plan <UTC>`.
5. **Cutover note**: existing `.github/workflows/*.yml` `on.schedule:` blocks
   remain active until `solum-foreman` is verified live. Pre-flight
   deduplication prevents duplicate runs during overlap; once satisfied, disable
   duplicate schedules cleanly (updating `validate_factory.py` expectations at
   cutover time).
