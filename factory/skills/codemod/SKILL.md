---
name: codemod
description: >
  ast-grep and syn codemods for router domain ids (ProviderId, ModelId on Decision
  and SessionPin). Zero Node — install ast-grep via cargo.
---
# Codemod toolkit

Guards and migrations for **ProviderId** / **ModelId** newtypes on
`router_core::Decision` and `SessionPin`. Paths are relative to `factory/`.

| Artifact | Path |
|---|---|
| ast-grep project | `codemods/sgconfig.yml` |
| Rules | `codemods/rules/*.yml` |
| syn CLI | `tools/router-codemod/` |

## Install ast-grep (pinned)

```bash
cargo install ast-grep --version 0.39.7 --locked
```

## ast-grep scan

From the repo root:

```bash
ast-grep scan --config factory/codemods/sgconfig.yml backend/crates
```

- **Errors**: `forbid-decision-string-ids`, `forbid-session-pin-string-ids`, and
  `decision-string-ids` field rules inside `Decision`.
- **Warnings**: `bare-*-string-field` — remaining `pub provider: String` /
  `pub model: String` in wire/DTO crates (not domain regressions on
  `Decision` / `SessionPin`).

## syn tool (`router-codemod`)

Not a workspace member; invoke via manifest path:

```bash
cargo run --manifest-path factory/tools/router-codemod/Cargo.toml -- check-ids

cargo run --manifest-path factory/tools/router-codemod/Cargo.toml -- wrap-ids --path backend/crates/router-serving/src/failover.rs
cargo run --manifest-path factory/tools/router-codemod/Cargo.toml -- wrap-ids --path PATH --write
```

- **`check-ids`**: exits `1` if any `pub struct Decision` still has
  `provider: String` or `model: String`.
- **`wrap-ids`**: in `Decision { … }` struct literals, adds `.into()` on
  `provider` / `model` assignments when the expression is not already
  `.into()` or a `ProviderId` / `ModelId` constructor. Dry-run by default.

## CI / factory gates

`factory/scripts/check_codebase_shape.sh` runs `check-ids`, ast-grep (when
installed), and focused `router-core` / `router-serving` tests. Wired in
`factory/factory.yaml` → `x-pstack.codebaseShape` and the `codebase-shape`
verification gate.