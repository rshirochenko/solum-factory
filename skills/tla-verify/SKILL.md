---
name: tla-verify
description: >
  Run and maintain TLA+/TLC formal checks for Weave Router concurrency hazards
  (failover commit boundary, sticky session-pin races, SSE disconnect/usage).
  Use when editing covered Rust files, specs/tla/**, scripts/tla_check.sh, or
  when asking whether a routing/streaming change breaks a model-checked property.
---

# TLA+ verify (Solum Weave Router)

Cold-start skill for agents. Model-check concurrency properties with TLC; do
not invent Node/Python runners. Read TLC counterexamples with the pstack
`/statechart` skill (by name only — copy none of its commands here).

## One command

```bash
./scripts/tla_check.sh
```

Downloads a **pinned** `tla2tools.jar` (v1.8.0, SHA256 in the script), caches
it, and runs every config under `specs/tla/`. Expect pass configs to pass and
buggy/finding configs to produce counterexamples. Java required; no Node.

## Sync commit

Specs were last confirmed to match the cited Rust at:

```
SYNC_COMMIT: 5a54b86ff9cf9e1cdfb66ec968091254cef7696e
```

Move `SYNC_COMMIT` forward **only after** you re-read the covered functions,
confirm atomicity still matches each action comment, and `./scripts/tla_check.sh`
is green (including expected failures).

## Coverage table

| Spec dir | Module / configs | Rust files / functions |
|---|---|---|
| `specs/tla/failover/` | `Failover.tla` · `Failover.cfg` (pass) · `Failover_Buggy.cfg` (fail) | `crates/router-serving/src/failover.rs` — `FailoverExecutor::execute`, `FailoverPolicy::is_retryable_error`, `AttemptFailure::{new,committed}`; consumer `crates/router-api/src/responses.rs` (`create_response`) |
| `specs/tla/session_pin/` | `SessionPin.tla` · `SessionPin.cfg` / `_Buggy.cfg` (fail = **current code**) · `SessionPin_Fixed.cfg` (pass = CAS) | `crates/router-serving/src/turn.rs` — `TurnRouter::lookup_sticky_pin`, `maybe_persist_pin`; `crates/router-core/src/session_pin.rs` — `SessionPin::{touch,is_fresh}`; `crates/router-db/src/pins.rs` — `PostgresSessionPinStore::{get,upsert,delete}`, `CachedSessionPinStore::{get,upsert,delete}` |
| `specs/tla/sse_lifecycle/` | `SseLifecycle.tla` · `SseLifecycle.cfg` (pass intended) · `_Buggy.cfg` (fail) · `_NoPersist.cfg` (fail = **passthrough gap**) | `crates/router-sse/src/forward.rs` — `PassthroughForwarder::{observe,finish,note_frame}`, `with_idle_timeout`, `map_upstream_stream`; `crates/router-api/src/proxy.rs` — `passthrough_byte_stream`, `translate_byte_stream`; `crates/router-providers/src/stream.rs` — `ProviderByteStream` Drop |

## Does my change touch covered code?

Treat a change as covered if it edits any path in the table, or renames/splits
those functions, or adds a new writer to the same state (`session_pins` row,
failover commit flag, SSE forwarder/telemetry record). Diff against
`SYNC_COMMIT`. If covered:

1. Run `./scripts/tla_check.sh`.
2. Diff the cited Rust functions against each TLA action comment. A green TLC
   run on a **stale** model is a failure of process, not a proof — if the code
   dropped a guard the model still has, report a bug (or update the model only
   when the promise change is intentional and evidenced).
3. Do not move `SYNC_COMMIT` until step 2 is done.

## Real bug vs modeling error

1. Run `./scripts/tla_check.sh`.
2. Open the counterexample with `/statechart`.
3. Replay each step against the Rust named in the action comment.
4. If a step cannot happen in the code (wrong atomicity, missing guard that
   exists in Rust, invented shared state) → **modeling error**: fix the spec,
   not the product.
5. If every step can happen → **real bug**: do **not** weaken the property.
   File/keep a GitHub issue labeled `tla-finding`, describe the CE in code
   words, and leave the failing current-code config as an expected failure in
   `scripts/tla_check.sh` until the code is fixed.

Known findings (current code models expected to fail):

- `session_pin/SessionPin.cfg` — LWW `get`→`touch`→`upsert` loses `turn_count`
  and can resurrect a deleted pin (`PinConsistentWhenStable`,
  `NoStaleResurrection`).
- `sse_lifecycle/SseLifecycle_NoPersist.cfg` — `passthrough_byte_stream`
  cancels upstream on drop but never `TelemetrySink::record`s observed usage
  (`MustPersistFramed`).

## Updating the spec for an intentional change

1. Cite evidence (doc comment, test, commit message) that the **promise**
   changed.
2. Edit the TLA+ action/invariant to match the new code atomicity and names.
3. Keep a buggy config that removes the new guard and confirm TLC fails it.
4. Run `./scripts/tla_check.sh`.
5. Update this coverage table and set `SYNC_COMMIT` to the confirming commit.

## Related

- Learner-facing prose: `docs/TLA_VERIFICATION.md`
- Factory registration: `factory.yaml` → `x-pstack.formalVerification`
- Drift upkeep: pstack `/maintain-formal-verification-skill`
- Ordinary router verify: `skills/router-verify`
