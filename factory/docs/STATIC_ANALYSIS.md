# Static analysis gates

Solum fails the build on structural problems before they reach review: stricter
Clippy, ast-grep project rules, a crate dependency DAG / import-boundary check,
and unused-dependency detection.

| Artifact | Path |
|---|---|
| Workspace lints | `Cargo.toml` → `[workspace.lints]` |
| Clippy policy | `clippy.toml` (repo root) |
| ast-grep config | `sgconfig.yml` + `factory/ast-grep/rules/` |
| Orchestrator | `factory/scripts/static_analysis.sh` |
| DAG checker | `factory/scripts/check_crate_dag.sh` |
| Factory | `factory/factory.yaml` → `x-pstack.staticAnalysis` |
| Workflow | `.github/workflows/ci.yml` (`static-analysis` job) |

## Gates

| Gate | What it checks | Local command |
|---|---|---|
| **Clippy (strict)** | `unwrap_used` / `expect_used` / `panic` / `todo` / `unimplemented` / `dbg_macro` / `exit` / `mem_forget` / `wildcard_imports`, plus rustc `unreachable_pub` + `dead_code`. Tests may unwrap via `clippy.toml`. | `./factory/scripts/static_analysis.sh clippy` |
| **ast-grep** | Forbidden runtime patterns (process spawn, python/node shell-outs, `todo!`/`unimplemented!`, `std::fs` in core crates). **Rust binary only** — never `npm i @ast-grep/cli`. | `./factory/scripts/static_analysis.sh ast-grep` |
| **Crate DAG** | `backend/` must not depend on `factory/`; core crates (`router-core`, `router-classifier`, `router-hmm`, `router-config`, `router-translate`) must not take IO crates (`reqwest`, `sqlx`, `axum`, `hyper`, …) or tokio `net`/`fs`/`process`/`signal`. | `./factory/scripts/static_analysis.sh dag` |
| **cargo-machete** | Unused crate dependencies in the workspace + `factory/fuzz`. | `./factory/scripts/static_analysis.sh machete` |

Run everything:

```bash
./factory/scripts/static_analysis.sh
```

Pinned tool versions live in the script env defaults and in
`x-pstack.staticAnalysis.tools`. Bump them deliberately with this doc.

## What is *not* here

- **cargo-deny / cargo-audit** — security advisories, licenses, bans, sources.
  Owned by `x-pstack.securityScan` / `.github/workflows/security.yml`. Do not
  duplicate those checks in this flow.
- **Node / npm** — forbidden in product and CI (`factory/scripts/check_no_node.sh`).

## Fixing findings

1. Prefer fixing the code (typed errors instead of `unwrap`/`expect`, `pub(crate)`
   instead of unused `pub`, delete unused deps).
2. Do **not** suppress Clippy/ast-grep wholesale (`#![allow(clippy::unwrap_used)]`
   on a crate, empty rule dirs, or `--allow` in CI).
3. Targeted `#[allow(...)]` with a one-line justification is allowed only when the
   API is truly infallible and a typed alternative does not exist — prefer
   redesign.
4. Never weaken specs, theorems, harnesses, tests, or other gates to go green.

## Core crate IO boundary

| Core crate | Allowed | Forbidden |
|---|---|---|
| `router-core` | serde, chrono, uuid, tokio `sync` | reqwest, sqlx, axum, hyper, tokio `net`/`fs`/`process` |
| `router-classifier` | pure scoring | same |
| `router-hmm` | selection over core types; tokio `sync`/`time`/`macros` | same |
| `router-config` | env → typed config | same |
| `router-translate` | JSON shape transforms | same |

HTTP, Postgres, and process IO belong in `router-api` / `router-db` /
`router-providers` / `router-bin`, not in the domain core.
