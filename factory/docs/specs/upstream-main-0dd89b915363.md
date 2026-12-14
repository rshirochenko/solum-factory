# Upstream sync Spec — `main@0dd89b915363`

| Field | Value |
|---|---|
| Status | Gate-approved mirror (Solum subset) |
| Upstream | [`weave-os/router`](https://github.com/weave-os/router) |
| Range | `193ce0592d40` (`router-v0.2.44`) → `0dd89b915363` |
| Tracking | GitHub issue #54 |
| Spec date | 2026-12-14 |

## Gate

Preserve locked Solum boundaries:

- Pure Rust router runtime (axum 0.8 + tokio + sqlx)
- Zero Node.js in product or CI
- Zero Python in router runtime/sidecars (`validate_factory.py` / sync scripts OK)
- Single squashed sqlx baseline (`backend/db/migrations/0001_solum_init.{up,down}.sql`)
- Telemetry: Cloudflare + PostHog only (no OpenTelemetry / Prometheus product surface)

## Commit disposition

| Upstream SHA | Summary | Disposition |
|---|---|---|
| `b3e4838967c7` | OSS community files, workflow concurrency, merge_group, Smoke gate | **Mirror (adapted)** — `SECURITY.md`, `CODE_OF_CONDUCT.md`, CI `concurrency` + `merge_group`. Skip Go/Node installer workflows and weave-specific issue templates. |
| `e5134dd581b2` | CODEOWNERS → `@weave-os/engineers`, Discussions link | **Non-goal** — weave org CODEOWNERS does not apply to Solum; do not vendor. |
| `35705d9bd74c` | Codex client model passthrough | **Mirror** — `router-api` ingress helpers; named Codex models force only with passthrough/catalog headers; `codex-auto-*` / `gpt-daybreak-*` always route. |
| `730b2bea3f39` | Ordinal tail shadow in Postgres | **Mirror** — squash `ordinal_tail_shadow JSONB` into baseline; `router-serving` compute; `router-telemetry` / `router-db` persist; HMM soft probs for shadow inputs. Shadow-only (no serve change). |
| `0dd89b915363` | Install script Codex / Claude hook timeout | **Excluded** — `install/` shell + npm Windows installer (Gate: no Node installer surface in Solum). |

## Crate map

| Change | Solum crates |
|---|---|
| Codex passthrough | `router-api` (`model_passthrough`), `router-worker` (auto-model prefixes) |
| Ordinal tail shadow | `router-serving`, `router-core` (metadata), `router-hmm` (soft probs), `router-telemetry`, `router-db`, squashed migration |
| OSS / CI hygiene | repo root `SECURITY.md`, `CODE_OF_CONDUCT.md`, `.github/workflows/ci.yml` |

## Non-goals

- Vendoring upstream `install/` / npm installer
- Vendoring `@weave-os/engineers` CODEOWNERS
- Vendoring golang-migrate `0181_*.sql` as a separate migration file
- Promoting ordinal-tail gating into serve (shadow eval only)
- OpenTelemetry / Prometheus exporters

## Acceptance

- `cargo fmt --check`
- `cargo clippy --workspace -- -D warnings`
- `cargo test --workspace`
- `python3 factory/scripts/validate_factory.py`
- Watermark advanced to `0dd89b915363` in `factory/.factory/upstream-sync.json`
