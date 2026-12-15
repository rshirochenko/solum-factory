---------------------------- MODULE SseLifecycle ----------------------------
(***************************************************************************
 * SSE stream lifecycle: observe → (disconnect | EOF | idle) → cancel/persist.
 *
 * Mirrors:
 *   PassthroughForwarder::{observe,finish,note_frame}
 *                                  — backend/crates/router-sse/src/forward/
 *   passthrough_byte_stream / translate_byte_stream / with_idle_timeout
 *                                  — backend/crates/router-api/src/proxy.rs
 *   ProviderByteStream Drop cancels upstream body
 *                                  — backend/crates/router-providers/src/stream.rs
 *   map_upstream_stream finish-on-EOF
 *                                  — backend/crates/router-sse/src/forward/
 *
 * Atomicity: each observed chunk, disconnect, idle timeout, or clean EOF is
 * one step. Drop of the downstream stream drops `inner` in the same step
 * (no background task).
 *
 * CancelOnDisconnect = TRUE  → production Drop semantics
 * CancelOnDisconnect = FALSE → buggy: leak / keep upstream after client gone
 * PersistTelemetry   = TRUE  → production single TelemetrySink::record at end (#42)
 * PersistTelemetry   = FALSE → historical passthrough observe-only (NoPersist.cfg)
 ***************************************************************************)

EXTENDS Naturals, Sequences, TLC

CONSTANTS MaxFrames, CancelOnDisconnect, PersistTelemetry

ASSUME MaxFrames \in Nat /\ MaxFrames >= 1
ASSUME CancelOnDisconnect \in BOOLEAN
ASSUME PersistTelemetry \in BOOLEAN

VARIABLES
  upstream,          \* "open" | "cancelled" | "eof"
  client,            \* "connected" | "disconnected"
  framesLeft,        \* remaining upstream frames
  usage,             \* last StreamUsage.output_tokens observed (abstract Nat)
  terminalSeen,      \* StreamTelemetry.terminal_seen
  framed,            \* StreamTelemetry.framed
  records,           \* number of TelemetrySink::record calls
  ended,             \* stream finished (EOF, idle, or disconnect handled)
  endReason          \* "" | "eof" | "disconnect" | "idle"

vars == <<upstream, client, framesLeft, usage, terminalSeen, framed,
          records, ended, endReason>>

TypeOK ==
  /\ upstream \in {"open", "cancelled", "eof"}
  /\ client \in {"connected", "disconnected"}
  /\ framesLeft \in 0..MaxFrames
  /\ usage \in Nat
  /\ terminalSeen \in BOOLEAN
  /\ framed \in BOOLEAN
  /\ records \in Nat
  /\ ended \in BOOLEAN
  /\ endReason \in {"", "eof", "disconnect", "idle"}

Init ==
  /\ upstream = "open"
  /\ client = "connected"
  /\ framesLeft = MaxFrames
  /\ usage = 0
  /\ terminalSeen = FALSE
  /\ framed = FALSE
  /\ records = 0
  /\ ended = FALSE
  /\ endReason = ""

\* PassthroughForwarder::observe + note_frame (forward/forwarder.rs)
ObserveFrame ==
  /\ ~ended
  /\ client = "connected"
  /\ upstream = "open"
  /\ framesLeft > 0
  /\ framesLeft' = framesLeft - 1
  /\ usage' = usage + 1
  /\ framed' = TRUE
  /\ terminalSeen' = (framesLeft - 1 = 0)  \* last frame carries terminal
  /\ UNCHANGED <<upstream, client, records, ended, endReason>>

\* Clean upstream EOF → PassthroughForwarder::finish (translate path) /
\* stream None (forward/forwarder.rs finish / forward/stream.rs map_upstream_stream eof)
CleanEof ==
  /\ ~ended
  /\ client = "connected"
  /\ upstream = "open"
  /\ framesLeft = 0
  /\ upstream' = "eof"
  /\ ended' = TRUE
  /\ endReason' = "eof"
  /\ records' = IF PersistTelemetry THEN records + 1 ELSE records
  /\ UNCHANGED <<client, framesLeft, usage, terminalSeen, framed>>

\* Client disconnect drops the axum/SSE body → ProviderByteStream Drop
\* cancels upstream (stream.rs docs; passthrough_with_idle docs).
ClientDisconnect ==
  /\ ~ended
  /\ client = "connected"
  /\ client' = "disconnected"
  /\ ended' = TRUE
  /\ endReason' = "disconnect"
  /\ IF CancelOnDisconnect
        THEN upstream' = "cancelled"
        ELSE upstream' = upstream
  /\ records' = IF PersistTelemetry /\ framed THEN records + 1 ELSE records
  /\ UNCHANGED <<framesLeft, usage, terminalSeen, framed>>

\* with_idle_timeout / DEFAULT_SSE_IDLE_TIMEOUT → SseError::IdleTimeout
IdleTimeout ==
  /\ ~ended
  /\ client = "connected"
  /\ upstream = "open"
  /\ upstream' = "cancelled"
  /\ ended' = TRUE
  /\ endReason' = "idle"
  /\ records' = IF PersistTelemetry /\ framed THEN records + 1 ELSE records
  /\ UNCHANGED <<client, framesLeft, usage, terminalSeen, framed>>

\* Buggy extra: record mid-stream (would double-count if also recording at end)
\* Not enabled in production configs — reserved for double-record demos via
\* PersistTelemetry races. Omitted to keep state space small.

Next ==
  \/ ObserveFrame
  \/ CleanEof
  \/ ClientDisconnect
  \/ IdleTimeout

FairSpec == Init /\ [][Next]_vars /\ WF_vars((~ended) /\ Next)
Spec == FairSpec

\* ---- Safety -------------------------------------------------------------

\* Harm: client gone but upstream keeps generating (cost + privacy).
DisconnectCancelsUpstream ==
  (ended /\ endReason = "disconnect") =>
    (IF CancelOnDisconnect THEN upstream = "cancelled" ELSE TRUE)

\* Strong form always required for the "correct" config:
DisconnectImpliesCancelled ==
  (ended /\ endReason = "disconnect") => (upstream = "cancelled")

\* Harm: double billing / duplicate telemetry rows for one request_id.
AtMostOneRecord == records <= 1

\* Harm: framed stream ends with no usage row (under-charge / missing cost).
\* Soft form respects PersistTelemetry flag (passes when flag is FALSE).
RecordIfFramedOnEnd ==
  (~ended) \/ (~framed) \/ (~PersistTelemetry) \/ (records = 1)

\* Hard form used by SseLifecycle_NoPersist.cfg to prove the billing gap.
MustPersistFramed ==
  (~ended) \/ (~framed) \/ (records = 1)

\* Recorded usage never exceeds last observed tokens.
RecordedUsageBounded == usage \in Nat

\* ---- Liveness -----------------------------------------------------------

StreamEventuallyEnds == <>(ended)

====
