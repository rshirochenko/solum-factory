# solum-factory

Origin repository that combines three layers:

1. **pstack** — Cursor agent workflows, principles, and poteto-mode playbooks
2. **open-factory-spec** — declarative software-factory definition (`factory.yaml` and friends)
3. **Ping-pong starter app** — Rust (Axum) backend + React/TypeScript/Tailwind frontend

Repository: `https://origin.cursor.com/git/roman-mkbxt/solum-factory.git`

## Layout

```text
solum-factory/
├── AGENTS.md
├── factory.yaml                       # Open Factory Spec root + x-pstack routing
├── stages/                            # pstack-encoded blueprint prompts
├── workers/                           # foreman, architect, implementers, reviewer, verifier, learner
├── runners/linux-rust-node.yaml
├── skills/
│   ├── pstack/                        # embedded pstack skills + principle-* leaves
│   ├── pstack-index/                  # catalog.yaml mapping skills → stages
│   ├── pstack-workflow/               # stage ↔ playbook bridge
│   └── ping-pong-verify/
├── scorers/                           # prove-it-works, blast-radius, behavior-tests, …
├── automations/                       # issue-to-pr, pr-review, verify-on-push
├── schemas/                           # open-factory-spec JSON Schema 0.1 (validation)
├── scripts/validate_factory.py
├── .cursor/
│   ├── rules/pstack*.mdc
│   └── skills/verify-solum/
├── backend/
└── frontend/
```

## How pstack lives inside open-factory-spec

Everything stays inside Open Factory Spec conventions:

| Spec resource | Format | pstack content |
|---|---|---|
| `factory.yaml` | YAML | Blueprint graph + `x-pstack` role→model map and flow metadata |
| `stages/*.md` | Markdown prompts | poteto-mode stage procedures |
| `workers/*/worker.md` | YAML frontmatter + prompt | Roles, models, `x-pstack.skills` |
| `skills/**/SKILL.md` | Agent Skills (YAML frontmatter) | Full skill pack under `skills/pstack/` |
| `skills/pstack-index/catalog.yaml` | YAML companion | Structured inventory of all skills/principles |
| `scorers/*/scorer.md` | YAML frontmatter + rubric | Quality gates from key principles |
| `automations/*/automation.md` | YAML frontmatter + prompt | Event entry into blueprint stages |
| `runners/*.yaml` | YAML | Execution sandbox |

### Blueprint flow

```text
frame ─┬─ handoff
       ├─ recall ─┬─ how → architect ─┬─ implement ────────┐
       ├─ how ────┘                   ├─ implement-swarm ──┤
       ├─ architect ──────────────────├─ implement-arena ──┼─ review → verify → learn → merge → handoff
       └─ implement ──────────────────└─ implement-tdd ────┘
                                                              │
                                                         merge-blocked gate
                                                         (only if blocked)
```

Decision gates are natural-language `to` edges in `factory.yaml` (same mechanism as open-factory-spec blueprints).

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

`factory.yaml` `x-pstack.roleModels` mirrors `.cursor/rules/pstack-models.mdc` (`budget: large` / xhigh):

| Worker | pstack role | Model (single-seat default) |
|---|---|---|
| foreman | judgment and prose | `claude-opus-5-5-xhigh-fast` |
| architect | feature, refactoring | `claude-opus-5-5-xhigh-fast` |
| implementer | feature, refactoring (also bug-fix / perf-issue / hillclimb via `implementerAlternateRoles`) | `claude-opus-5-5-xhigh-fast` |
| swarm-worker | swarm workers | `claude-opus-5-5-high-fast` |
| arena-runner | arena runners (panel in `x-pstack`) | `claude-opus-5-5-high-fast` |
| reviewer | interrogate reviewers (panel) | `claude-opus-5-5-high-fast` |
| verifier | swarm workers (prove-it-works model tier) | `claude-opus-5-5-high-fast` |
| learner | judgment and prose | `claude-opus-5-5-xhigh-fast` |
| merger | swarm workers | `claude-opus-5-5-high-fast` |

Panel roles keep the multi-model list under `x-pstack` because a worker file binds one runtime `model`.

### Skills and principles

- **Embedded pack:** `skills/pstack/` (principles + utilities/playbooks from upstream pstack)
- **Catalog:** `skills/pstack-index/catalog.yaml` lists every skill and maps them to stages
- **Canonical factory verify:** `skills/ping-pong-verify` (`x-pstack.verifySkill`)
- **Cursor-local verify:** `.cursor/skills/verify-solum/` when present (`x-pstack.verifySkillCursor`)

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
| `.cursor/skills/verify-solum/` | Project verification skill |
| `skills/pstack/` | Factory-embedded copies for runners |

Recommended interactive entrypoint: `/poteto-mode`.

## Ping-pong app

### Backend (`backend/`)

- Axum + Tokio HTTP server
- `GET /healthz` → health JSON
- `GET /api/ping` → structured `pong`
- `POST /api/ping` → structured `pong` with optional `message` / `clientId` echo
- CORS enabled for local UI work

### Frontend (`frontend/`)

- Vite + React + TypeScript + Tailwind CSS v4
- Send ping, show latest pong, latency, and recent history
- Dev proxy: `/api` and `/healthz` → `http://127.0.0.1:8080`

## Run locally

### Backend

```bash
cd backend
cargo run
# listens on :8080 (override with PORT)
```

### Frontend

```bash
cd frontend
npm install
npm run dev
# http://127.0.0.1:5173
```

## Test / verify

```bash
# factory tree vs open-factory-spec schemas
python3 scripts/validate_factory.py

# backend unit/integration tests
cd backend && cargo test

# frontend typecheck + production build
cd frontend && npm run build

# end-to-end API smoke (backend must be running)
./.cursor/skills/verify-solum/scripts/smoke.sh
```

Full agent recipe: `.cursor/skills/verify-solum/SKILL.md`.

## Notes

- Keep factory YAML/Markdown schema-valid when editing workers, scorers, or the blueprint (`schemaVersion: "0.1"`).
- Prefer updating embedded `skills/pstack/` leaves together with stages/workers/scorers when workflow changes.
- Upstream references: [pstack](https://github.com/cursor/plugins/tree/main/pstack), [open-factory-spec](https://github.com/warpdotdev/open-factory-spec).
