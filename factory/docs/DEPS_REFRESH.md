# Dependency freshness (`deps-refresh`)

Solum keeps crates, the Rust toolchain channel, GitHub Actions pins, Wrangler,
and the `weave-os/router` upstream watermark under a weekly freshness scan. When
anything is behind, the workflow opens or updates **exactly one** open GitHub
issue labeled `deps-refresh` so the normal issue → PR loop can upgrade and merge.

| Artifact | Path |
|---|---|
| Checker | `factory/scripts/deps_refresh.py` (stdlib Python) |
| Offline tests | `factory/scripts/test_deps_refresh.py` |
| Workflow | `.github/workflows/deps-refresh.yml` |
| Factory | `factory/factory.yaml` → `x-pstack.depsRefresh` |
| Upstream watermark | `factory/.factory/upstream-sync.json` |

## What is checked

| Surface | How |
|---|---|
| **Crates** | `cargo outdated --workspace` (includes major bumps) |
| **Toolchain** | `rust-toolchain.toml` channel vs `rustc --version` and `channel-rust-stable.toml` |
| **GitHub Actions** | `uses:` pins under `.github/workflows/` vs each action’s latest release tag (floating `@main` / `@stable` skipped) |
| **Wrangler** | Pinned `wranglerVersion` / `wrangler@N` (today major **4**) vs npm `wrangler` latest major |
| **Upstream** | `last_synced_tag` in `factory/.factory/upstream-sync.json` vs latest `weave-os/router` tag |

No Node.js tooling (no Dependabot npm ecosystem, no Renovate/`npx`). npm registry
is queried over HTTPS from stdlib `urllib` only to read the Wrangler version
string. Product runtime stays pure Rust.

## Schedule

- **Weekly cron:** Monday `08:00` UTC (`0 8 * * 1`)
- **Manual:** Actions → **deps-refresh** → Run workflow
- **Push:** changes to the checker, fixtures, watermark, toolchain, or workflow

Offline unit tests always run first. The live job installs a pinned
`cargo-outdated` via `cargo-binstall`.

## Issue policy

- If the scan is clean → **file nothing**.
- If upgrades exist → open **or update** the single open `deps-refresh` issue
  (title + body replaced with the latest report; a short comment links the run).
- Labels on the filed issue: `deps-refresh`, `factory:solum`, `factory:router`
  so `factory/automations/issue-to-pr` intake picks it up.
- Never create a second open `deps-refresh` issue.

## How the issue loop resolves it

1. Pickup at `frame` (factory:solum / deps-refresh).
2. Apply safe upgrades (`cargo update`, Action bumps, Wrangler major when ready,
   toolchain bump). Major crate bumps: fix code, do **not** loosen gates.
3. Upstream watermark behind → follow `factory/docs/UPSTREAM_SYNC.md` rather than
   ignoring that section.
4. Verify (`factory/skills/router-verify` + CI). Squash-merge when green.
5. Close via `Fixes #N` on the PR. The next weekly scan should file nothing.

## Local commands

```bash
# Offline fixtures (no network)
python3 -m unittest factory/scripts/test_deps_refresh.py -v
python3 factory/scripts/deps_refresh.py --dry-run \
  --fixture factory/scripts/fixtures/deps_refresh_outdated.json \
  --markdown --check-only

# Live report (needs cargo-outdated + network)
cargo binstall -y cargo-outdated@0.20.0
python3 factory/scripts/deps_refresh.py --markdown --check-only
```

Exit codes: `0` current, `2` updates available, `1` error.

## Related

- Security advisories (separate loop): `factory/docs/SECURITY_SCANNING.md`
- Upstream mirror tickets: `factory/docs/UPSTREAM_SYNC.md`
- Zero Node gate: `factory/scripts/check_no_node.sh`
