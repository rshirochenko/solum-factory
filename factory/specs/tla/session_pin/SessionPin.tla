----------------------------- MODULE SessionPin -----------------------------
(***************************************************************************
 * Concurrent sticky session-pin refresh for one (session_key, role).
 *
 * Mirrors:
 *   TurnRouter::lookup_sticky_pin     — backend/crates/router-serving/src/turn/pin.rs
 *   SessionPin::touch / is_fresh      — backend/crates/router-core/src/session_pin.rs
 *   PostgresSessionPinStore::{get,upsert,delete}
 *   CachedSessionPinStore::{get,upsert,delete}
 *                                     — backend/crates/router-db/src/pins.rs
 *
 * Atomicity matches the code: get, local touch, and CAS refresh are separate
 * steps. Sticky refresh uses UPDATE … WHERE turn_count = expected AND
 * first_pinned_at = incarnation (no INSERT), so a lost race retries, a deleted
 * pin cannot be resurrected, and delete→recreate ABA on turn_count is rejected
 * in Rust (incarnation not modeled here; pinPresent stays false after DeletePin).
 *
 * UseCompareAndSwap = TRUE  → current code (CAS sticky refresh, issue #41 fix)
 * UseCompareAndSwap = FALSE → historical LWW upsert (SessionPin_Buggy.cfg)
 ***************************************************************************)

EXTENDS Integers, FiniteSets, TLC

CONSTANTS NumWorkers, MaxTurnsEach, UseCompareAndSwap

ASSUME NumWorkers \in Nat /\ NumWorkers >= 1
ASSUME MaxTurnsEach \in Nat /\ MaxTurnsEach >= 1
ASSUME UseCompareAndSwap \in BOOLEAN

Workers == 1..NumWorkers

VARIABLES
  pinPresent,
  turnCount,
  pinnedUntil,
  cacheValid,
  cacheCount,
  cacheUntil,
  pc,
  localCount,
  localUntil,
  localSeen,
  hitsLeft,
  completedHits,
  nowClock,
  wantDelete,
  deletedOnce

vars == <<pinPresent, turnCount, pinnedUntil, cacheValid, cacheCount,
          cacheUntil, pc, localCount, localUntil, localSeen, hitsLeft,
          completedHits, nowClock, wantDelete, deletedOnce>>

TypeOK ==
  /\ pinPresent \in BOOLEAN
  /\ turnCount \in Nat
  /\ pinnedUntil \in Nat
  /\ cacheValid \in BOOLEAN
  /\ cacheCount \in Nat \cup {-1}
  /\ cacheUntil \in Nat
  /\ pc \in [Workers -> {"idle", "loaded", "touched", "deleting", "done"}]
  /\ localCount \in [Workers -> Nat]
  /\ localUntil \in [Workers -> Nat]
  /\ localSeen \in [Workers -> Nat]
  /\ hitsLeft \in [Workers -> Nat]
  /\ completedHits \in Nat
  /\ nowClock \in Nat
  /\ wantDelete \in BOOLEAN
  /\ deletedOnce \in BOOLEAN

Init ==
  /\ pinPresent = TRUE
  /\ turnCount = 1
  /\ pinnedUntil = 100
  /\ cacheValid = FALSE
  /\ cacheCount = 0
  /\ cacheUntil = 0
  /\ pc = [w \in Workers |-> "idle"]
  /\ localCount = [w \in Workers |-> 0]
  /\ localUntil = [w \in Workers |-> 0]
  /\ localSeen = [w \in Workers |-> 0]
  /\ hitsLeft = [w \in Workers |-> MaxTurnsEach]
  /\ completedHits = 0
  /\ nowClock = 0
  /\ wantDelete = FALSE
  /\ deletedOnce = FALSE

\* CachedSessionPinStore::get / PostgresSessionPinStore::get
\* (TurnRouter::lookup_sticky_pin in turn/pin.rs)
Load(w) ==
  /\ pc[w] = "idle"
  /\ hitsLeft[w] > 0
  /\ IF cacheValid
        THEN /\ localCount' = [localCount EXCEPT ![w] =
                  IF cacheCount >= 0 THEN cacheCount ELSE 0]
             /\ localUntil' = [localUntil EXCEPT ![w] =
                  IF cacheCount >= 0 THEN cacheUntil ELSE 0]
             /\ localSeen' = [localSeen EXCEPT ![w] =
                  IF cacheCount >= 0 THEN cacheCount ELSE 0]
             /\ UNCHANGED <<cacheValid, cacheCount, cacheUntil,
                            pinPresent, turnCount, pinnedUntil>>
        ELSE /\ IF pinPresent
                   THEN /\ localCount' = [localCount EXCEPT ![w] = turnCount]
                        /\ localUntil' = [localUntil EXCEPT ![w] = pinnedUntil]
                        /\ localSeen' = [localSeen EXCEPT ![w] = turnCount]
                        /\ cacheValid' = TRUE
                        /\ cacheCount' = turnCount
                        /\ cacheUntil' = pinnedUntil
                   ELSE /\ localCount' = [localCount EXCEPT ![w] = 0]
                        /\ localUntil' = [localUntil EXCEPT ![w] = 0]
                        /\ localSeen' = [localSeen EXCEPT ![w] = 0]
                        /\ cacheValid' = TRUE
                        /\ cacheCount' = -1
                        /\ cacheUntil' = 0
             /\ UNCHANGED <<pinPresent, turnCount, pinnedUntil>>
  /\ pc' = [pc EXCEPT ![w] = "loaded"]
  /\ UNCHANGED <<hitsLeft, completedHits, nowClock, wantDelete, deletedOnce>>

\* SessionPin::is_fresh, pin_still_servable, SessionPin::touch
Decide(w) ==
  /\ pc[w] = "loaded"
  /\ IF localCount[w] = 0
        THEN /\ pc' = [pc EXCEPT ![w] = "done"]
             /\ hitsLeft' = [hitsLeft EXCEPT ![w] = hitsLeft[w] - 1]
             /\ UNCHANGED <<localCount, localUntil, localSeen>>
        ELSE IF localUntil[w] <= nowClock
                THEN /\ pc' = [pc EXCEPT ![w] = "done"]
                     /\ hitsLeft' = [hitsLeft EXCEPT ![w] = hitsLeft[w] - 1]
                     /\ UNCHANGED <<localCount, localUntil, localSeen>>
                ELSE IF wantDelete
                        THEN /\ pc' = [pc EXCEPT ![w] = "deleting"]
                             /\ UNCHANGED <<localCount, localUntil,
                                            localSeen, hitsLeft>>
                        ELSE /\ localCount' = [localCount EXCEPT ![w] =
                                  localCount[w] + 1]
                             /\ localUntil' = [localUntil EXCEPT ![w] =
                                  nowClock + 10]
                             /\ UNCHANGED localSeen
                             /\ pc' = [pc EXCEPT ![w] = "touched"]
                             /\ UNCHANGED hitsLeft
  /\ UNCHANGED <<pinPresent, turnCount, pinnedUntil, cacheValid, cacheCount,
                 cacheUntil, completedHits, nowClock, wantDelete, deletedOnce>>

\* SessionPinStore::compare_and_swap (CAS) when UseCompareAndSwap,
\* else historical LWW SessionPinStore::upsert (ON CONFLICT DO UPDATE).
Upsert(w) ==
  /\ pc[w] = "touched"
  /\ IF UseCompareAndSwap
        THEN IF pinPresent /\ turnCount = localSeen[w]
                THEN /\ turnCount' = localCount[w]
                     /\ pinnedUntil' = localUntil[w]
                     /\ pinPresent' = TRUE
                     /\ cacheValid' = TRUE
                     /\ cacheCount' = localCount[w]
                     /\ cacheUntil' = localUntil[w]
                     /\ completedHits' = completedHits + 1
                     /\ pc' = [pc EXCEPT ![w] = "done"]
                     /\ hitsLeft' = [hitsLeft EXCEPT ![w] = hitsLeft[w] - 1]
                     /\ UNCHANGED deletedOnce
                ELSE /\ pc' = [pc EXCEPT ![w] = "idle"]
                     /\ UNCHANGED <<pinPresent, turnCount, pinnedUntil,
                                    cacheValid, cacheCount, cacheUntil,
                                    completedHits, hitsLeft, deletedOnce>>
        ELSE /\ turnCount' = localCount[w]
             /\ pinnedUntil' = localUntil[w]
             /\ pinPresent' = TRUE
             /\ cacheValid' = TRUE
             /\ cacheCount' = localCount[w]
             /\ cacheUntil' = localUntil[w]
             /\ completedHits' = completedHits + 1
             /\ pc' = [pc EXCEPT ![w] = "done"]
             /\ hitsLeft' = [hitsLeft EXCEPT ![w] = hitsLeft[w] - 1]
             /\ UNCHANGED deletedOnce
  /\ UNCHANGED <<localCount, localUntil, localSeen, nowClock, wantDelete>>

\* PostgresSessionPinStore::delete / CachedSessionPinStore::delete
DeletePin(w) ==
  /\ pc[w] = "deleting"
  /\ pinPresent' = FALSE
  /\ turnCount' = 0
  /\ pinnedUntil' = 0
  /\ cacheValid' = FALSE
  /\ cacheCount' = -1
  /\ cacheUntil' = 0
  /\ deletedOnce' = TRUE
  /\ pc' = [pc EXCEPT ![w] = "done"]
  /\ hitsLeft' = [hitsLeft EXCEPT ![w] = hitsLeft[w] - 1]
  /\ UNCHANGED <<localCount, localUntil, localSeen, completedHits,
                 nowClock, wantDelete>>

ReIdle(w) ==
  /\ pc[w] = "done"
  /\ hitsLeft[w] > 0
  /\ pc' = [pc EXCEPT ![w] = "idle"]
  /\ UNCHANGED <<pinPresent, turnCount, pinnedUntil, cacheValid, cacheCount,
                 cacheUntil, localCount, localUntil, localSeen, hitsLeft,
                 completedHits, nowClock, wantDelete, deletedOnce>>

AdvanceClock ==
  /\ nowClock < 3
  /\ nowClock' = nowClock + 1
  /\ UNCHANGED <<pinPresent, turnCount, pinnedUntil, cacheValid, cacheCount,
                 cacheUntil, pc, localCount, localUntil, localSeen, hitsLeft,
                 completedHits, wantDelete, deletedOnce>>

MarkIneligible ==
  /\ ~wantDelete
  /\ wantDelete' = TRUE
  /\ UNCHANGED <<pinPresent, turnCount, pinnedUntil, cacheValid, cacheCount,
                 cacheUntil, pc, localCount, localUntil, localSeen, hitsLeft,
                 completedHits, nowClock, deletedOnce>>

Next ==
  \/ \E w \in Workers:
       Load(w) \/ Decide(w) \/ Upsert(w) \/ DeletePin(w) \/ ReIdle(w)
  \/ AdvanceClock
  \/ MarkIneligible

FairSpec == Init /\ [][Next]_vars /\ WF_vars(Next)
Spec == FairSpec

Quiescent ==
  /\ \A w \in Workers: pc[w] \in {"idle", "done"}
  /\ \A w \in Workers: hitsLeft[w] = 0

\* Harm: concurrent touch/upsert loses turn_count increments (wrong TTL window
\* analytics / demotion counters that key off turns).
PinConsistentWhenStable ==
  \/ wantDelete
  \/ deletedOnce
  \/ ~Quiescent
  \/ ~pinPresent
  \/ turnCount = 1 + completedHits

\* Harm: ineligible pin deleted, then stale get→touch→upsert resurrects it
\* so the next request sticks to a model that was just invalidated.
NoStaleResurrection ==
  deletedOnce => ~pinPresent

\* ---- Liveness -----------------------------------------------------------

WorkersFinish == <>(\A w \in Workers: hitsLeft[w] = 0)

====
