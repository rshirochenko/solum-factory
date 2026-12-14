# Security scanning

Solum keeps the Rust dependency graph under continuous advisory, license, ban,
and source policy checks. Findings on the daily schedule open factory-labeled
issues so the issue → PR loop can upgrade and merge.

| Artifact | Path |
|---|---|
| Policy | `deny.toml` (repo root) |
| Workflow | `.github/workflows/security.yml` |
| Dependabot | `.github/dependabot.yml` |
| Factory | `factory/factory.yaml` → `x-pstack.securityScan` |

## Tools

| Tool | What it checks | Local command |
|---|---|---|
| [cargo-deny](https://embarkstudios.github.io/cargo-deny/) **0.22.3** | Advisories, licenses, bans, sources | `cargo deny check advisories bans licenses sources` |
| [cargo-audit](https://github.com/RustSec/rustsec/tree/main/cargo-audit) **0.23.0** | RustSec vulnerabilities in `Cargo.lock` | `cargo audit` |

Pinned versions live in the workflow `env` block. Bump them deliberately with
this doc and `x-pstack.securityScan`.

## CI vs schedule

- **Pull requests / push to `main` / workflow_dispatch:** both jobs must pass
  (hard fail). Main-branch runs also gate Cloudflare deploy
  (see `backend/docs/CLOUDFLARE_PRODUCTION.md`).
- **Daily cron (`20 6 * * *` UTC):** on failure, open or update GitHub issues
  labeled `security-finding` (+ `factory:solum`, `factory:router` for intake).
  **One issue per advisory ID** (title `[security-finding] RUSTSEC-…`);
  re-runs comment on the existing open issue.

Do **not** ignore an advisory in `deny.toml` without a documented `reason`.
Prefer upgrading the crate (or removing the dependency).

## License allowlist

`deny.toml` `[licenses].allow` matches the current permissive tree (MIT,
Apache-2.0, BSD-2/3-Clause, ISC, Unicode-3.0, Zlib, CDLA-Permissive-2.0,
Unlicense, BSL-1.0, Apache-2.0 WITH LLVM-exception). Workspace crates are
`publish = false` and skipped via `[licenses.private] ignore = true`.

## Dependabot

`.github/dependabot.yml` opens weekly PRs for:

- **cargo** (workspace root `/`)
- **github-actions**

Labeled `dependencies` + `factory:solum` so the factory can pick them up.

### Enabling GitHub Dependabot alerts

Vulnerability alerts and automated security updates are repo settings (not
committed files). Attempted via API during this change; the GitHub token received
**403 Resource not accessible by integration**, so enable manually:

**Settings → Code security → Dependabot** → Dependabot alerts + Dependabot
security updates.

If a token with `admin:repo_hook` / security-events admin is available:

```bash
gh api -X PUT "repos/rshirochenko/solum-factory/vulnerability-alerts"
gh api -X PUT "repos/rshirochenko/solum-factory/automated-security-fixes"
```

`.github/dependabot.yml` still schedules version-update PRs regardless.

## Advisories fixed / documented

| ID | Package | Handling |
|---|---|---|
| RUSTSEC-2026-0459 | `libsqlite3-sys` (via sqlx-sqlite lock entry) | Fixed by upgrading workspace `sqlx` **0.8 → 0.9** (pulls `libsqlite3-sys` ≥ 0.39) |
| RUSTSEC-2023-0071 | `rsa` (via sqlx-mysql lock entry) | Fixed by `sqlx` 0.9 (MySQL driver no longer depends on vulnerable `rsa`) |
| RUSTSEC-2026-0543 | `chrono` (unmaintained) | Documented ignore in `deny.toml` — no patched release; still required by sqlx `chrono` + router timestamps; migrate to `time`/`jiff` separately |

## How to triage a `security-finding` issue

1. Reproduce: `cargo audit` and `cargo deny check`.
2. Upgrade the affected crate (or drop the dependency path).
3. Re-run both scanners; ensure `deny.toml` has no new silent ignores.
4. Verify with `factory/skills/router-verify` / CI; squash-merge per merge policy.
5. Close the issue when the advisory no longer appears (or the ignore reason is
   still accurate and reviewed).
