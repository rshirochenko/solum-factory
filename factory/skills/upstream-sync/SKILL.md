---
name: upstream-sync
description: >
  Follow weave-os/router ("os-weave") release updates and mirror new upstream
  functionality ticket-by-ticket into the Solum pure-Rust workspace. Use when
  an upstream-sync tracking issue opens, when running scheduled release checks,
  or when asked to sync/port a new router release.
---
# Upstream sync (weave-os/router → Solum)

Mirror **self-hosted router** behavior from [`weave-os/router`](https://github.com/weave-os/router)
into this Cargo workspace under locked Gate rules. Never reintroduce Node.js,
Python runtime sidecars, or hosted-only SaaS paths.

**State file:** `factory/.factory/upstream-sync.json`  
**Checker:** `python3 factory/scripts/check_upstream_releases.py`  
**Models:** planning/judgment/review/breakdown → `gpt-6.3-astra`; implement/verify/merge → `gpt-6.2-sol`  
**Parallelism:** max **11** independent tickets (`factory/factory.yaml` → `x-pstack.implementParallelism`)

## Locked Gate (must preserve)

- Pure Rust router runtime (`axum` 0.8 + `tokio` + `sqlx`)
- Zero Node.js in product or CI for the router surface
- Zero Python in router runtime/sidecars (factory `validate_factory.py` / sync scripts OK)
- Squashed/clean forward-only sqlx migrations (no 178-file golang-migrate chain)

## End-to-end workflow

### 1. Detect

```bash
python3 factory/scripts/check_upstream_releases.py --markdown
# offline / CI:
python3 factory/scripts/check_upstream_releases.py --dry-run --fixture factory/scripts/fixtures/upstream_ahead.json --markdown
python3 factory/scripts/check_upstream_releases.py --check-only   # exit 2 if updates
```

Or receive a scheduled GitHub issue labeled `upstream-sync` (see
`.github/workflows/upstream-sync.yml`).

### 2. Spec

Draft `factory/docs/specs/upstream-<version>.md` that:

- Names the upstream tag/SHA range since `factory/.factory/upstream-sync.json`
- Maps each change to Solum crate(s): `router-core`, `router-api`,
  `router-providers`, `router-sse`, `router-translate`, `router-classifier`,
  `router-hmm`, `router-serving`, `router-telemetry`, `router-ui`, `router-db`
- Lists Gate-excluded items (Node UI, Python sidecars, GCP/billing/PubSub) as
  **non-goals** for this sync

Enter factory blueprint at **spec** (architect worker / `gpt-6.3-astra`).

### 3. Gate

Review against locked Gate decisions above. Approve only if the Spec keeps pure
Rust boundaries and migration discipline. Use stage **gate** (foreman).

### 4. Breakdown

Create ordered, small, independent GitHub issues:

- Title: `[Upstream <version> NN] <short title>`
- Labels: `factory:solum`, `factory:router`, `upstream-sync`
- Body: primary crate ownership, depends-on, acceptance criteria from the
  checker ticket template
- Final issue: advance watermark in `factory/.factory/upstream-sync.json` and close the
  parent tracking issue

### 5. Mirror implement (parallelism ≤ 11)

For independent tickets (no unmet depends-on):

1. Dispatch up to **11** arms with `gpt-6.2-sol` (`implement` / `implement-swarm`)
2. Verify each with `factory/skills/router-verify`:
   - `cargo fmt --check`
   - `cargo clippy --workspace -- -D warnings`
   - `cargo test --workspace`
3. Review with `gpt-6.3-astra` (`interrogate` / review stage)
4. Auto-merge when green (`x-pstack.mergePolicy` squash)

Do not weaken tests or clippy to force green.

### 6. Advance watermark

The final ticket updates `factory/.factory/upstream-sync.json`:

- `last_synced_tag` — mirrored release tag (or nearest `router-*` tag)
- `last_synced_sha` — upstream commit SHA fully mirrored
- `last_synced_date` — ISO-8601 timestamp

Then close the parent `upstream-sync` release-tracking issue.

## Crate ownership cheat-sheet

| Upstream area | Solum crate |
|---|---|
| `internal/router`, candidates/strategies | `router-core` |
| `internal/api`, `internal/server` | `router-api` |
| providers / credentials / dispatch | `router-providers` |
| SSE / streaming framing | `router-sse` |
| Anthropic ↔ OpenAI shapes | `router-translate` |
| classifier contracts | `router-classifier` |
| HMM scoring (in-process Rust only) | `router-hmm` |
| proxy turn loop / failover | `router-serving` |
| telemetry / OTEL | `router-telemetry` |
| admin API + Rust `/ui` | `router-ui` |
| Postgres / sqlx migrations | `router-db` |

## References

- `factory/docs/UPSTREAM_SYNC.md`
- `factory/docs/specs/weave-router-rust-port.md`
- `factory/factory.yaml` → `x-pstack.upstreamSync`
