-------------------------- MODULE SessionPinTrace --------------------------
(***************************************************************************
 * Trace validation for sticky-pin Load/Decide/Upsert/DeletePin events.
 * Uses the current-code CAS model (UseCompareAndSwap must be TRUE in the cfg).
 * Worker id comes from the NDJSON "worker" field.
 ***************************************************************************)

EXTENDS SessionPin, Sequences, TLC, Json, IOUtils

VARIABLE l

Trace == ndJsonDeserialize(IOEnv.TRACE_PATH)

TraceVars == <<vars, l>>

TraceTypeOK == TypeOK /\ l \in 1..(Len(Trace) + 1)

TraceInit ==
  /\ Init
  /\ l = 1

WorkerOf ==
  IF "worker" \in DOMAIN Trace[l] THEN Trace[l].worker ELSE 1

LogPinAgrees ==
  /\ ("turnCount" \in DOMAIN Trace[l] =>
        IF Trace[l].event \in {"Upsert", "DeletePin"}
          THEN turnCount' = Trace[l].turnCount
          ELSE TRUE)
  /\ ("pinPresent" \in DOMAIN Trace[l] =>
        IF Trace[l].event \in {"Upsert", "DeletePin"}
          THEN pinPresent' = Trace[l].pinPresent
          ELSE TRUE)

IsLoad ==
  /\ l \in 1..Len(Trace)
  /\ Trace[l].event = "Load"
  /\ WorkerOf \in Workers
  /\ Load(WorkerOf)
  /\ LogPinAgrees
  /\ l' = l + 1

IsDecide ==
  /\ l \in 1..Len(Trace)
  /\ Trace[l].event = "Decide"
  /\ WorkerOf \in Workers
  /\ Decide(WorkerOf)
  /\ LogPinAgrees
  /\ l' = l + 1

IsUpsert ==
  /\ l \in 1..Len(Trace)
  /\ Trace[l].event = "Upsert"
  /\ WorkerOf \in Workers
  /\ Upsert(WorkerOf)
  /\ LogPinAgrees
  /\ l' = l + 1

IsDeletePin ==
  /\ l \in 1..Len(Trace)
  /\ Trace[l].event = "DeletePin"
  /\ WorkerOf \in Workers
  /\ DeletePin(WorkerOf)
  /\ LogPinAgrees
  /\ l' = l + 1

\* Environment actions may appear between worker steps (clock / ineligible).
IsAdvanceClock ==
  /\ l \in 1..Len(Trace)
  /\ Trace[l].event = "AdvanceClock"
  /\ AdvanceClock
  /\ l' = l + 1

IsMarkIneligible ==
  /\ l \in 1..Len(Trace)
  /\ Trace[l].event = "MarkIneligible"
  /\ MarkIneligible
  /\ l' = l + 1

TraceDone ==
  /\ l = Len(Trace) + 1
  /\ UNCHANGED TraceVars

TraceNext ==
  \/ IsLoad
  \/ IsDecide
  \/ IsUpsert
  \/ IsDeletePin
  \/ IsAdvanceClock
  \/ IsMarkIneligible
  \/ TraceDone

TraceSpec == TraceInit /\ [][TraceNext]_TraceVars

TraceAccepted == TLCGet("stats").diameter - 1 = Len(Trace)

====
