# solum-factory

GitHub software factory for Solum — Open Factory Spec + embedded pstack, targeting
the Weave Router Rust port. The ping-pong Axum + Vite starter remains on `main`
until a later issue retires it.

Repository: `https://github.com/rshirochenko/solum-factory`

## Layout

```text
solum-factory/
├── AGENTS.md
├── factory.yaml                       # Open Factory Spec root + x-pstack routing
├── stages/                            # Spec/Gate/Breakdown + pstack blueprint prompts
├── workers/                           # foreman, architect, implementers, reviewer, verifier, learner, merger
├── runners/linux-rust.yaml            # Rust + Python3 (validate) + Docker; no Node
├── skills/
│   ├── pstack/                        # embedded pstack skills + principle-* leaves
│   ├── pstack-index/                  # catalog.yaml mapping skills → stages
│   ├── pstack-workflow/               # stage ↔ playbook bridge
│   ├── router-verify/                 # canonical factory verify stub
│   └── ping-pong-verify/              # transitional starter HTTP recipe
├── scorers/                           # prove-it-works, blast-radius, behavior-tests, …
├── automations/                       # issue-to-pr, pr-review, verify-on-push, auto-merge
├── schemas/                           # open-factory-spec JSON Schema 0.1 (validation)
├── scripts/validate_factory.py        # KEEP — Python factory/schema check only
├── .cursor/
│   ├── rules/pstack*.mdc
│   └── skills/verify-solum/
├── docs/specs/
├── backend/                           # transitional ping-pong
└── frontend/                          # transitional (Gate: product UI becomes Rust /ui)
```

## How pstack lives inside open-factory-spec

Everything stays inside Open Factory Spec conventions:

| Spec resource | Format | pstack content |
|---|---|---|
| `factory.yaml` | YAML | Blueprint graph + `x-pstack` role→model map and flow metadata |
| `stages/*.md` | Markdown prompts | Spec/Gate/Breakdown + poteto-mode stage procedures |
| `workers/*/worker.md` | YAML frontmatter + prompt | Roles, models, `x-pstack.skills` |
| `skills/**/SKILL.md` | Agent Skills (YAML frontmatter) | Full skill pack under `skills/pstack/` |
| `skills/pstack-index/catalog.yaml` | YAML companion | Structured inventory of all skills/principles |
| `scorers/*/scorer.md` | YAML frontmatter + rubric | Quality gates from key principles |
| `automations/*/automation.md` | YAML frontmatter + prompt | Event entry into blueprint stages |
| `runners/*.yaml` | YAML | Execution sandbox |

### Operating flow

```text
Spec → Gate → Breakdown → Issues (factory:router / factory:solum)
        │
        ▼
frame ─┬─ handoff
       ├─ recall ─┬─ how → architect ─┬─ implement ────────┐
       ├─ how ────┘                   ├─ implement-swarm ──┤  (parallelism ≤ 3)
       ├─ architect ──────────────────├─ implement-arena ──┼─ review → verify → learn → merge → handoff
       └─ implement ──────────────────└─ implement-tdd ────┘
                                                              │
                                                         merge-blocked gate
                                                         (only if blocked)
```

Decision gates are natural-language `to` edges in `factory.yaml` (same mechanism as open-factory-spec blueprints). The Spec/`gate` human-approval gate pauses for Roman in Grok Bot before Breakdown files issues.

### Auto-merge

Green PRs merge without a human in chat. Policy lives at `factory.yaml` → `x-pstack.mergePolicy`:

| Field | Value |
|---|---|
| `strategy` | `squash` |
| `requireCleanChecks` | `true` |
| `requireScorersPass` | `true` |
| `requiredScorers` | `prove-it-works`, `pstack-procedure`, `pr-quality`, `merge-readiness` |
| `deleteBranch` | `true` |
| `escalateOnBlock` | `true` |

Flow: after `learn`, the `merger` worker runs `stages/merge.md`. If review + verify + scorers + checks pass, it squash-merges and continues to `handoff`. The `merge-blocked` human gate opens **only** when a precondition fails or the forge rejects the merge (`retry` / `override-merge` / `abandon`). Label `factory:automerge` (automation `auto-merge`) can re-enter at `merge` when checks complete.

### Workers and model routing

`factory.yaml` `x-pstack.roleModels` mirrors `.cursor/rules/pstack-models.mdc` (`budget: large` / xhigh; `defaults` / `implementParallelism`: **3**):

| Worker | pstack role | Model (single-seat default) |
|---|---|---|
| foreman | judgment and prose | `gpt-6.3-astra` |
| architect | judgment and prose | `gpt-6.3-astra` |
| implementer | feature, refactoring (also bug-fix / perf-issue / hillclimb via `implementerAlternateRoles`) | `gpt-6.2-sol` |
| swarm-worker | swarm workers | `gpt-6.2-sol` |
| arena-runner | arena runners (panel in `x-pstack`) | `gpt-6.2-sol` |
| reviewer | interrogate reviewers (lead + challenger panel) | `gpt-6.3-astra` |
| verifier | swarm workers | `gpt-6.2-sol` |
| learner | judgment and prose | `gpt-6.3-astra` |
| merger | swarm workers | `gpt-6.2-sol` |

Panel roles keep the multi-model list under `x-pstack` because a worker file binds one runtime `model`. Review lead is `gpt-6.3-astra` with `gpt-6.2-sol` challenger.

### Skills and principles

- **Embedded pack:** `skills/pstack/` (principles + utilities/playbooks from upstream pstack)
- **Catalog:** `skills/pstack-index/catalog.yaml` lists every skill and maps them to stages
- **Canonical factory verify:** `skills/router-verify` (`x-pstack.verifySkill`)
- **Transitional ping-pong verify:** `skills/ping-pong-verify` + `.cursor/skills/verify-solum/` while the starter remains

### Scorers (quality gates)

| Scorer | Encodes |
|---|---|
| `prove-it-works` | Real-artifact verification |
| `blast-radius` | Cross-surface review |
| `no-comments` | Structural encodings over comment debt |
| `behavior-tests` | Test behavior, not implementation |
| `subtract-before-add` | Laziness / subtract-before-you-add |
| `fix-root-causes` | Evidence-backed fixes |
| `boundary-discipline` | Edge validation / pure domain |
| `minimize-reader-load` | Traceable diffs |
| `encode-lessons` | reflect/correct durability |
| `pstack-procedure` | End-to-end blueprint adherence |
| `pr-quality` | Merge/handoff delivery bar |
| `merge-readiness` | Policy-safe squash auto-merge |

## pstack setup (Cursor)

| Piece | Purpose |
|---|---|
| `/add-plugin pstack` | Interactive slash skills |
| `.cursor/rules/pstack.mdc` | Always-on wiring |
| `.cursor/rules/pstack-models.mdc` | Repo-local role → model map |
| `.cursor/skills/verify-solum/` | Project verification skill (ping-pong transitional) |
| `skills/pstack/` | Factory-embedded copies for runners |

Recommended interactive entrypoint: `/poteto-mode`.

## Intake

Automations target GitHub `rshirochenko/solum-factory`:

| Automation | Trigger |
|---|---|
| `issue-to-pr` | Issue labeled `factory:solum` or `factory:router` → enter `frame` |
| `pr-review` | PR opened / synchronized |
| `verify-on-push` | PR labeled `factory:verify` |
| `auto-merge` | PR labeled `factory:automerge` |

## Runner

`runners/linux-rust.yaml`: Rust stable, Python3 **only** for `scripts/validate_factory.py`, Docker/Compose/Postgres for integration. **No Node.js / npm / pnpm.**

## Transitional ping-pong app

### Backend (`backend/`)

- Axum + Tokio HTTP server
- `GET /healthz` → health JSON
- `GET /api/ping` → structured `pong`
- `POST /api/ping` → structured `pong` with optional `message` / `clientId` echo
- CORS enabled for local UI work

### Frontend (`frontend/`)

- Vite + React + TypeScript + Tailwind CSS v4 (to be replaced by embedded Rust `/ui` under Gate no-Node)
- Send ping, show latest pong, latency, and recent history
- Dev proxy: `/api` and `/healthz` → `http://127.0.0.1:8080`

## Run locally

### Backend

```bash
cd backend
cargo run
# listens on :8080 (override with PORT)
```

### Frontend (transitional)

```bash
cd frontend
npm install
npm run dev
# http://127.0.0.1:5173
```

## Test / verify

```bash
# factory tree vs open-factory-spec schemas (required)
python3 scripts/validate_factory.py

# backend unit/integration tests (transitional)
cd backend && cargo test

# frontend typecheck + production build (transitional)
cd frontend && npm run build

# end-to-end API smoke while ping-pong remains (backend must be running)
./.cursor/skills/verify-solum/scripts/smoke.sh
```

Canonical agent recipe: `skills/router-verify/SKILL.md`.

## Notes

- Keep factory YAML/Markdown schema-valid when editing workers, scorers, or the blueprint (`schemaVersion: "0.1"`).
- Prefer updating embedded `skills/pstack/` leaves together with stages/workers/scorers when workflow changes.
- Spec reference: [`docs/specs/weave-router-rust-port.md`](docs/specs/weave-router-rust-port.md).
- Upstream references: [pstack](https://github.com/cursor/plugins/tree/main/pstack), [open-factory-spec](https://github.com/warpdotdev/open-factory-spec).
