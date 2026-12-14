# TLA+ verification (learner notes)

Solum uses [TLA+](https://lamport.azurewebsites.net/tla/tla.html) and the TLC
model checker to explore **every interleaving** of a few small models of the
Weave Router. Unit tests pick scenarios; TLC picks orders you did not think of.

Run everything with:

```bash
./scripts/tla_check.sh
```

Java only (pinned `tla2tools.jar`). No Node. Specs live under `specs/tla/`.
Agent workflow: `skills/tla-verify/SKILL.md`. Read counterexamples with the
pstack `/statechart` skill.

## Why these three areas?

| Area | Why it matters to users |
|---|---|
| **Failover commit** | After the first response byte, switching providers corrupts the stream and can double-charge upstream. |
| **Session pin races** | Concurrent turns on the same session can lose sticky `turn_count` / TTL updates or resurrect an invalidated pin → wrong model next turn. |
| **SSE lifecycle** | Disconnect must cancel upstream; observed usage must be recorded once or session cost / billing lies. |

Budget/circuit-breaker ledgers and HMM selection were skipped: no shared
mutable runtime ledger yet, and HMM routing is per-request pure selection.

## Properties (one sentence each)

### Failover (`specs/tla/failover/`)

| Property | Harm prevented |
|---|---|
| `NoFailoverAfterCommit` | Mid-stream failover after `AttemptFailure.first_byte_committed` (garbled SSE / second upstream). |
| `AttemptsWithinBudget` | Unbounded retries past `FailoverPolicy.max_attempts`. |
| `EventuallyTerminates` | Executor that never settles on ok / exhausted / non-retryable / committed. |

`Failover_Buggy.cfg` sets `BuggyIgnoreCommit = TRUE` so TLC can show
`NoFailoverAfterCommit` fail.

### Session pin (`specs/tla/session_pin/`)

| Property | Harm prevented |
|---|---|
| `PinConsistentWhenStable` | Lost `turn_count` increments when two `lookup_sticky_pin` paths `get`→`touch`→`upsert` with last-write-wins. |
| `NoStaleResurrection` | After `delete` of an ineligible pin, a stale in-flight `upsert` brings the pin back. |
| `WorkersFinish` | Workers never finish their bounded sticky attempts (liveness on the CAS model). |

`SessionPin.cfg` / `_Buggy.cfg` model **today’s** LWW upsert and are
**expected to fail** (see findings). `SessionPin_Fixed.cfg` uses compare-and-swap
and must pass.

### SSE lifecycle (`specs/tla/sse_lifecycle/`)

| Property | Harm prevented |
|---|---|
| `DisconnectImpliesCancelled` | Client disconnect leaves upstream generating tokens (cost + privacy). |
| `AtMostOneRecord` | Duplicate `TelemetrySink::record` for one stream (double count). |
| `MustPersistFramed` | Framed stream ends with zero usage rows (under-charge / empty session cost). |
| `StreamEventuallyEnds` | Stream never reaches EOF, idle, or disconnect handling. |

`SseLifecycle_Buggy.cfg` leaves upstream open on disconnect.
`SseLifecycle_NoPersist.cfg` matches `passthrough_byte_stream` (no persist) and
is **expected to fail** `MustPersistFramed`.

## Bounds and assumptions

- Failover: ≤ 3 candidates, ≤ 3 attempts; outcomes are abstract labels, not full HTTP bodies.
- Session pin: 2 workers, 1 sticky attempt each; one logical `(session_key, role)`; cache is a single optional entry; clock advances at most a few ticks.
- SSE: ≤ 3 frames; usage is a counter, not OpenAI/Anthropic JSON shapes.
- Models omit multi-replica cache buses, Postgres isolation levels beyond LWW upsert, and provider wire protocols.

## What is NOT covered

- Live OpenAI/Anthropic APIs, auth, admin UI, Cloudflare worker.
- Concurrent credit/budget ledgers (not in self-hosted runtime yet).
- HMM arm selection internals (`router-hmm`) — deterministic per request.
- Upstream-sync watermark factory process.
- Full SSE JSON translate correctness (only lifecycle / cancel / record counts).

## Findings

TLC against models of **current** code (not weakened):

1. **Session pin LWW race** — `PinConsistentWhenStable` / `NoStaleResurrection`
   fail on `SessionPin.cfg`. Counterexample shape: two workers both `get` the
   same `turn_count`, both `touch`, both `upsert`; DB keeps a single increment;
   or one `delete`s while the other `upsert`s and the pin returns.
2. **Passthrough usage not persisted** — `MustPersistFramed` fails on
   `SseLifecycle_NoPersist.cfg`. `passthrough_byte_stream` observes frames but
   never records telemetry on disconnect/EOF (translate path finishes the
   translator, not a `TelemetrySink`).

GitHub issues with label `tla-finding` could not be opened from this agent
token (403). Track both findings in the PR that lands TLA verification and
file/label issues once a human or token with `issues: write` is available.
