------------------------------ MODULE Failover ------------------------------
(***************************************************************************
 * Model of FailoverExecutor::execute (backend/crates/router-serving/src/failover.rs)
 *
 * Atomicity mirrors the Rust loop: each `dispatch(...).await` plus the
 * immediate Ok/Err branch that records FailoverAttempt and decides whether
 * to continue is one atomic step (execute ~411–464). Classification uses
 * FailoverPolicy::is_retryable_error / AttemptFailure.first_byte_committed.
 *
 * Constants:
 *   MaxAttempts       — FailoverPolicy.max_attempts
 *   NumCandidates     — len(FailoverPlan::ordered_candidates())
 *   BuggyIgnoreCommit — when TRUE, omit the first_byte_committed stop
 *                       (broken variant for TLC; not production)
 ***************************************************************************)

EXTENDS Naturals, TLC

CONSTANTS MaxAttempts, NumCandidates, BuggyIgnoreCommit

ASSUME MaxAttempts \in Nat /\ MaxAttempts >= 1
ASSUME NumCandidates \in Nat /\ NumCandidates >= 1
ASSUME BuggyIgnoreCommit \in BOOLEAN

Outcomes == {"success", "retryable", "non_retryable", "committed_fail"}

VARIABLES
  attemptIdx,            \* next candidate index (0-based)
  attemptsDone,          \* FailoverAttempt records pushed
  firstByteCommitted,    \* AttemptFailure.first_byte_committed observed
  switchedAfterCommit,   \* dispatched again after commit (illegal)
  terminal,              \* "" | "ok" | "exhausted" | "non_retryable" | "committed"
  lastOutcome

vars == <<attemptIdx, attemptsDone, firstByteCommitted,
          switchedAfterCommit, terminal, lastOutcome>>

MaxDispatch ==
  IF MaxAttempts <= NumCandidates THEN MaxAttempts ELSE NumCandidates

TypeOK ==
  /\ attemptIdx \in 0..NumCandidates
  /\ attemptsDone \in 0..MaxDispatch
  /\ firstByteCommitted \in BOOLEAN
  /\ switchedAfterCommit \in BOOLEAN
  /\ terminal \in {"", "ok", "exhausted", "non_retryable", "committed"}
  /\ lastOutcome \in Outcomes \cup {""}

Init ==
  /\ attemptIdx = 0
  /\ attemptsDone = 0
  /\ firstByteCommitted = FALSE
  /\ switchedAfterCommit = FALSE
  /\ terminal = ""
  /\ lastOutcome = ""

\* FailoverExecutor::execute — one dispatch attempt + branch (failover.rs).
Dispatch(outcome) ==
  /\ terminal = ""
  /\ attemptIdx < MaxDispatch
  /\ attemptsDone' = attemptsDone + 1
  /\ lastOutcome' = outcome
  /\ switchedAfterCommit' =
       IF firstByteCommitted THEN TRUE ELSE switchedAfterCommit
  /\ \/ /\ outcome = "success"
        /\ firstByteCommitted' = TRUE
        /\ terminal' = "ok"
        /\ attemptIdx' = attemptIdx
     \/ /\ outcome = "committed_fail"
        \* AttemptFailure::committed / AttemptError::Committed
        /\ firstByteCommitted' = TRUE
        /\ IF BuggyIgnoreCommit
              THEN /\ attemptIdx' = attemptIdx + 1
                   /\ terminal' =
                        IF (attemptIdx + 1) >= MaxDispatch
                          THEN "exhausted"
                          ELSE ""
              ELSE /\ attemptIdx' = attemptIdx
                   /\ terminal' = "committed"
     \/ /\ outcome = "non_retryable"
        \* !FailoverPolicy::is_retryable_error → FailoverError::NonRetryable
        /\ firstByteCommitted' = firstByteCommitted
        /\ attemptIdx' = attemptIdx
        /\ terminal' =
             IF firstByteCommitted /\ ~BuggyIgnoreCommit
               THEN "committed"
               ELSE "non_retryable"
     \/ /\ outcome = "retryable"
        \* continue / Exhausted (failover.rs ~463–472)
        /\ firstByteCommitted' = firstByteCommitted
        /\ IF firstByteCommitted /\ ~BuggyIgnoreCommit
              THEN /\ attemptIdx' = attemptIdx
                   /\ terminal' = "committed"
              ELSE /\ attemptIdx' = attemptIdx + 1
                   /\ terminal' =
                        IF (attemptIdx + 1) >= MaxDispatch
                          THEN "exhausted"
                          ELSE ""

DoneStutter ==
  /\ terminal # ""
  /\ UNCHANGED vars

Next == (\E o \in Outcomes: Dispatch(o)) \/ DoneStutter

FairSpec == Init /\ [][Next]_vars /\ WF_vars((terminal = "") /\ Next)
Spec == FairSpec

\* ---- Safety -------------------------------------------------------------

\* Harm prevented: mid-stream candidate switch (garbled SSE / double upstream).
NoFailoverAfterCommit == ~switchedAfterCommit

\* Harm prevented: unbounded retries burning provider quota.
AttemptsWithinBudget == attemptsDone <= MaxDispatch

TerminalConsistent ==
  terminal \in {"", "ok", "exhausted", "non_retryable", "committed"}

\* ---- Liveness -----------------------------------------------------------

EventuallyTerminates == <>(terminal # "")

====
