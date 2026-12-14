# Upstream sync — `weave-os/router` → Solum

Solum mirrors self-hosted router functionality from
[`weave-os/router`](https://github.com/weave-os/router) ("os-weave") into this
pure-Rust Cargo workspace **ticket-by-ticket**, under locked Gate rules.

## What is tracked

| Artifact | Path |
|---|---|
| Watermark / mirror rules | `factory/.factory/upstream-sync.json` |
| Release checker | `factory/scripts/check_upstream_releases.py` |
| Offline fixtures + tests | `factory/scripts/fixtures/`, `factory/scripts/test_upstream_sync.py` |
| Agent skill | `factory/skills/upstream-sync/SKILL.md` |
| Factory wiring | `factory/factory.yaml` → `x-pstack.upstreamSync` |
| Scheduled workflow | `.github/workflows/upstream-sync.yml` |

Watermark fields: `last_synced_tag`, `last_synced_sha`, `last_synced_date`.
`mirror_rules` lists include/exclude paths and the upstream→crate map.

## Gate boundaries

**Mirror:** router core, API, providers, SSE, translation, in-process
classifier/HMM, continuity, telemetry, Rust admin UI, failover, P0–P3 schema
deltas (forward sqlx only).

**Exclude:** Node/Next.js UI, Python sidecars, GCP/hosted billing/PubSub, the
upstream 178-file migration chain.

## Manual check

```bash
# Human-readable delta + ticket template
python3 factory/scripts/check_upstream_releases.py --markdown

# Machine-readable
python3 factory/scripts/check_upstream_releases.py --json

# CI-style exit codes: 0 up to date, 2 updates found
python3 factory/scripts/check_upstream_releases.py --check-only

# Offline (no network)
python3 factory/scripts/check_upstream_releases.py \
  --dry-run --fixture factory/scripts/fixtures/upstream_ahead.json --markdown

python3 -m unittest factory/scripts/test_upstream_sync.py
```

`GITHUB_TOKEN` / `GH_TOKEN` is used when set; unauthenticated GitHub API also works
with lower rate limits.

## Scheduled + manual workflow

`.github/workflows/upstream-sync.yml` runs daily at `02:00 UTC` and on
`workflow_dispatch`. It:

1. Runs offline unit tests
2. Runs the checker against live `weave-os/router`
3. If updates exist and no open `upstream-sync` issue is present, opens a
   tracking issue labeled `upstream-sync`, `factory:router`, `factory:solum`
   with the markdown report and skill instructions

Trigger manually: **Actions → upstream-sync → Run workflow**.

## Ticket-by-ticket mirror flow

1. **Detect** — checker report or scheduled issue
2. **Spec** — `factory/docs/specs/upstream-<version>.md` (crate mapping + exclusions)
3. **Gate** — human approve against locked Gate
4. **Breakdown** — issues titled `[Upstream <version> NN] …`
5. **Implement** — up to 11 parallel arms (`gpt-6.2-sol`), `router-verify`,
   review (`gpt-6.3-astra`), auto-merge when green
6. **Advance watermark** — final ticket updates `factory/.factory/upstream-sync.json`

Full agent procedure: `factory/skills/upstream-sync/SKILL.md`.

## Related

- Stage 1 Spec: [`factory/docs/specs/weave-router-rust-port.md`](specs/weave-router-rust-port.md)
- Verify recipe: `factory/skills/router-verify/SKILL.md`
