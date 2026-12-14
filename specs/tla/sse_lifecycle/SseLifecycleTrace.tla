------------------------- MODULE SseLifecycleTrace -------------------------
(***************************************************************************
 * Trace validation for SseLifecycle against NDJSON from PassthroughForwarder.
 * Partial variables allowed; only logged fields are constrained.
 ***************************************************************************)

EXTENDS SseLifecycle, Sequences, TLC, Json, IOUtils

VARIABLE l

Trace == ndJsonDeserialize(IOEnv.TRACE_PATH)

TraceVars == <<vars, l>>

TraceTypeOK == TypeOK /\ l \in 1..(Len(Trace) + 1)

TraceInit ==
  /\ Init
  /\ l = 1

\* Partial: observe lines may omit exact token counts; end lines constrain lifecycle.
LogAgrees ==
  /\ ("ended" \in DOMAIN Trace[l] => ended' = Trace[l].ended)
  /\ ("endReason" \in DOMAIN Trace[l] => endReason' = Trace[l].endReason)
  /\ (IF "upstream" \in DOMAIN Trace[l]
        /\ Trace[l].event \in {"ClientDisconnect", "CleanEof", "IdleTimeout"}
      THEN upstream' = Trace[l].upstream
      ELSE TRUE)
  /\ (IF "client" \in DOMAIN Trace[l]
        /\ Trace[l].event \in {"ClientDisconnect", "CleanEof", "IdleTimeout"}
      THEN client' = Trace[l].client
      ELSE TRUE)
  /\ ("framed" \in DOMAIN Trace[l] => framed' = Trace[l].framed)
  /\ ("records" \in DOMAIN Trace[l] => records' = Trace[l].records)

IsObserveFrame ==
  /\ l \in 1..Len(Trace)
  /\ Trace[l].event = "ObserveFrame"
  /\ ObserveFrame
  /\ LogAgrees
  /\ l' = l + 1

IsClientDisconnect ==
  /\ l \in 1..Len(Trace)
  /\ Trace[l].event = "ClientDisconnect"
  /\ ClientDisconnect
  /\ LogAgrees
  /\ l' = l + 1

\* Rust `finish()` may run before the abstract MaxFrames budget is exhausted.
IsCleanEof ==
  /\ l \in 1..Len(Trace)
  /\ Trace[l].event = "CleanEof"
  /\ ~ended
  /\ client = "connected"
  /\ upstream = "open"
  /\ upstream' = "eof"
  /\ ended' = TRUE
  /\ endReason' = "eof"
  /\ records' = IF PersistTelemetry THEN records + 1 ELSE records
  /\ UNCHANGED <<client, framesLeft, usage, terminalSeen, framed>>
  /\ LogAgrees
  /\ l' = l + 1

IsIdleTimeout ==
  /\ l \in 1..Len(Trace)
  /\ Trace[l].event = "IdleTimeout"
  /\ IdleTimeout
  /\ LogAgrees
  /\ l' = l + 1

TraceDone ==
  /\ l = Len(Trace) + 1
  /\ UNCHANGED TraceVars

TraceNext ==
  IsObserveFrame \/ IsClientDisconnect \/ IsCleanEof \/ IsIdleTimeout \/ TraceDone

TraceSpec == TraceInit /\ [][TraceNext]_TraceVars

TraceAccepted == TLCGet("stats").diameter - 1 = Len(Trace)

====
