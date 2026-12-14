# Codebase shape (domain types + enforced rules)

Solum’s router port uses **newtypes** and **typestate** at domain boundaries so
illegal states are hard to represent. Factory codemods and CI gates keep
`Decision` / `SessionPin` on `ProviderId` / `ModelId` after migration.

## Newtypes

| Type | Crate | Role |
|---|---|---|
| `ProviderId` | `router-core` (`ids.rs`) | Upstream provider name; serde-transparent string on the wire |
| `ModelId` | `router-core` (`ids.rs`) | Model identifier; distinct from provider |
| `UsdMicros` | `router-core` (`money.rs`) | Non-negative USD in micros; not a bare `i64` at boundaries |

## Typestate

| Pattern | Location | Intent |
|---|---|---|
| `FreshPin` / `ExpiredPin` (`PinPhase<Fresh\|Expired>`) | `router-core/pin_state.rs` | Sticky session pins cannot be served as fresh after TTL |
| `PreCommit` / `Committed` + `FailoverGate` | `router-serving/failover.rs` | Failover only before first client-visible byte |

## Codemod toolkit

| Piece | Path |
|---|---|
| ast-grep config | `factory/codemods/sgconfig.yml` |
| Rules | `factory/codemods/rules/` |
| syn CLI | `factory/tools/router-codemod/` |
| Skill | `factory/skills/codemod/SKILL.md` |

Install: `cargo install ast-grep --version 0.39.7 --locked`.

### Migration performed (#64)

1. **Decision / SessionPin / ProviderBinding** — `provider` / `model` fields
   moved to `ProviderId` / `ModelId` (call sites adapted; `router-codemod
   check-ids` + ast-grep forbid rules keep them from regressing).
2. **Cost gate budget** — `CostGatePolicy.budget_micros` is `Option<UsdMicros>`.
3. **Codemod dry-run fixture** — `factory/codemods/fixtures/decision_literal.rs`
   exercises `wrap-ids` (adds `.into()` on Decision literal fields).

```bash
cargo run --manifest-path factory/tools/router-codemod/Cargo.toml -- \
  wrap-ids --path factory/codemods/fixtures/decision_literal.rs
```

Checks in CI (see `factory/factory.yaml` → `x-pstack.codebaseShape`):

- `factory/scripts/check_codebase_shape.sh`
- `factory/scripts/check_prose_rules.sh`
- `factory/scripts/check_no_python_runtime.sh`

## Rule audit (prose → enforcement)

| Rule | Source | Check / gate | Notes |
|---|---|---|---|
| Embed pstack in factory YAML/stages/skills | `pstack.mdc` | `python3 factory/scripts/validate_factory.py` | Schema + path coherence |
| Large ports: Spec → … → Auto-merge | `pstack.mdc` | non-enforceable | Process / blueprint in `factory/factory.yaml` |
| Issue pickup: frame → … → handoff | `pstack.mdc` | non-enforceable | Agent workflow |
| Auto-merge green PRs (squash) | `pstack.mdc` | `factory/scorers/merge-readiness` + automations | Judgment on “green”; policy in YAML |
| Prefer `router-verify` after behavior changes | `pstack.mdc` | non-enforceable | Documented expectation |
| Keep workers/stages/skills aligned with catalog | `pstack.mdc` | `validate_factory.py` (catalog vs blueprint) | Partially automated |
| Model routing per role | `pstack.mdc`, `pstack-models.mdc` | `validate_factory.py` + `.cursor/rules/pstack-models.mdc` | Factory `x-pstack.roleModels` mirror |
| Do not weaken tests/typechecks/verify | `pstack.mdc` | non-enforceable | Culture; reviewers/scorers |
| Planning roles: gpt-6.3-astra | `pstack-models.mdc` | non-enforceable | Cursor / factory worker defaults |
| Implementation roles: gpt-6.2-sol | `pstack-models.mdc` | non-enforceable | Same |
| Arena / swarm model lists | `pstack-models.mdc` | non-enforceable | Panel fan-out config |
| Retired verify → `router-verify` | `verify-solum/SKILL.md` | non-enforceable | Redirect doc only |
| `cargo fmt --check` | `router-verify`, `AGENTS.md` | `.github/workflows/ci.yml` rust job | |
| `cargo clippy -D warnings` | `router-verify`, `AGENTS.md` | CI rust job | |
| `cargo test --workspace` | `router-verify`, `AGENTS.md` | CI rust job | Includes proptest |
| `./factory/scripts/smoke.sh` | `router-verify`, `AGENTS.md` | CI rust job | wiremock E2E |
| `validate_factory.py` | `router-verify`, `AGENTS.md` | CI rust job | Factory YAML only |
| No Node in product / workflows | `AGENTS.md`, `router-verify` | `factory/scripts/check_no_node.sh` + CI | |
| No Python in router runtime | `AGENTS.md`, `router-verify` | `factory/scripts/check_no_python_runtime.sh` + prose gate | `factory/` scripts OK |
| `cargo deny` / `cargo audit` | `AGENTS.md` | `.github/workflows/security.yml` | |
| TLA / Lean / Kani when paths change | `router-verify`, `factory.yaml` | `ci.yml` jobs + `proof_report` | Path-filtered PRs |
| ProviderId/ModelId on `Decision` | Issue #64 / this doc | `check_codebase_shape.sh`, ast-grep forbid rules, `router-codemod check-ids` | |
| SessionPin provider/model ids | Issue #64 | ast-grep `forbid-session-pin-string-ids` | |
| Newtype/typestate unit tests | Issue #64 | `check_codebase_shape.sh` `cargo test` filters | `ids`, `money`, `pin_state`, `failover` |

Utilities skill index: `factory/skills/pstack-index/catalog.yaml` lists `codemod` under utilities.