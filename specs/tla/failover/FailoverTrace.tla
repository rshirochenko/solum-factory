--------------------------- MODULE FailoverTrace ---------------------------
(***************************************************************************
 * Trace validation (Calinescu / Kuppe / Merz): constrain Failover so TLC
 * checks an NDJSON execution log is a finite behavior of the Spec.
 *
 * Env: TRACE_PATH → absolute path to NDJSON (via IOEnv.TRACE_PATH).
 * Each line: { "event":"Dispatch", "outcome":..., "attemptIdx":..., ... }
 ***************************************************************************)

EXTENDS Failover, Sequences, TLC, Json, IOUtils

VARIABLE l

Trace == ndJsonDeserialize(IOEnv.TRACE_PATH)

TraceVars == <<vars, l>>

TraceTypeOK == TypeOK /\ l \in 1..(Len(Trace) + 1)

TraceInit ==
  /\ Init
  /\ l = 1

\* Optional post-state fields from the log must agree with Dispatch.
LogAgrees ==
  /\ ("attemptIdx" \in DOMAIN Trace[l] => attemptIdx' = Trace[l].attemptIdx)
  /\ ("attemptsDone" \in DOMAIN Trace[l] => attemptsDone' = Trace[l].attemptsDone)
  /\ ("firstByteCommitted" \in DOMAIN Trace[l] =>
        firstByteCommitted' = Trace[l].firstByteCommitted)
  /\ ("switchedAfterCommit" \in DOMAIN Trace[l] =>
        switchedAfterCommit' = Trace[l].switchedAfterCommit)
  /\ ("terminal" \in DOMAIN Trace[l] => terminal' = Trace[l].terminal)
  /\ ("lastOutcome" \in DOMAIN Trace[l] => lastOutcome' = Trace[l].lastOutcome)

IsDispatch ==
  /\ l \in 1..Len(Trace)
  /\ Trace[l].event = "Dispatch"
  /\ "outcome" \in DOMAIN Trace[l]
  /\ Dispatch(Trace[l].outcome)
  /\ LogAgrees
  /\ l' = l + 1

TraceDone ==
  /\ l = Len(Trace) + 1
  /\ UNCHANGED TraceVars

TraceNext == IsDispatch \/ TraceDone

TraceSpec == TraceInit /\ [][TraceNext]_TraceVars

\* Accepted iff some behavior consumes every log line (paper §4.2).
TraceAccepted == TLCGet("stats").diameter - 1 = Len(Trace)

====
