# Empty-queue seed (`queueSeed`)

The factory must not sit idle because the issue auto-resolver found **0 eligible
issues**. When a sweep's eligible set is empty, run a **seed** step instead of
exiting. The resolver itself may live in a Cursor routine prompt; this repo
holds the policy, offline planner, and validation gate.

| Artifact | Path |
|---|---|
| Factory wiring | `factory/factory.yaml` → `x-pstack.queueSeed` |
| Planner (stdlib) | `factory/scripts/queue_seed.py` |
| Offline tests | `factory/scripts/test_queue_seed.py` |
| Fixtures | `factory/scripts/fixtures/queue_seed_*.json` |
| Upstream check | `factory/docs/UPSTREAM_SYNC.md` / `scripts/check_upstream_releases.py` |
| Foreman refactor | `factory/docs/refactoring.md` / `workers/foreman/worker.md` |

## Fallback path (ordered, non-empty)

Cap every seed sweep at `x-pstack.implementParallelism` (**5**). Steps are an
**otherwise** chain — earlier success skips later steps in the same sweep:

1. **`upstream-sync`** — run the weave-os/router upstream check; if there is an
   unported delta and no open `upstream-sync` issue, file the next unported
   feature ticket(s) (labels include `factory:solum` / `upstream-sync` as usual).
2. **`foreman-refactor`** — otherwise, if there is **no** open `refactor` issue,
   the foreman files **one** self-directed refactor/hardening issue. Empty-queue
   seeding may do this **outside** the once-a-day cadence, but still respects
   `maxOpenIssues: 1` (never two open refactors).
3. **`promote-log-error`** — otherwise, promote the oldest closed/open
   `log-error` issue with severity **`error`** (not `warning`) after fingerprint
   dedupe. Drop `no-auto` and ensure pickup labels (`factory:solum`) so the
   issue loop can take it. Fill remaining slots up to the cap.

Log the decision (planner markdown) in the seeded issue body or the sweep log.

`validate_factory.py` fails if `fallbackPath` is missing, empty, or diverges
from the planner's `FALLBACK_PATH`.

## Expected log noise — never re-promote

Issues labeled `no-auto` for these reasons **stay closed / stay `no-auto`**.
The planner's `is_expected_noise` filter encodes the same denylist:

| Pattern | Why it is noise |
|---|---|
| `401` + `auth_reject` | Missing/invalid API key probes |
| `403` + Cloudflare Access / `access_reject` on `/` or `/ui` | Access gate working as designed |
| `404` on `/v1/models`, `/models`, `/api/v1/models`, `/health`, `/v1/health`, `/favicon.ico` | Unknown / scanner probe routes |
| `404` on **GET** / **OPTIONS** (or HEAD) of the chat route (`/v1/chat/completions`) | Method probes on POST-only chat |
| `503` + `provider_misconfigured` with no provider key | Deploy without that provider configured |

Warnings (`warning` label / severity) are never promoted by the seed step —
only severity **`error`**.

## Local commands

```bash
# Offline planner + unit tests (no network)
python3 -m unittest factory/scripts/test_queue_seed.py -v
python3 factory/scripts/queue_seed.py --print-fallback-path
python3 factory/scripts/queue_seed.py \
  --fixture factory/scripts/fixtures/queue_seed_promote_errors.json --json

# Factory gate (includes queueSeed + unittest)
python3 factory/scripts/validate_factory.py
```

## Related

- Upstream mirror: `factory/docs/UPSTREAM_SYNC.md`
- Refactor policy: `factory/docs/refactoring.md`
- Parallelism: `x-pstack.implementParallelism` (5)
