/-!
  Unbounded failover / retry model — complements bounded TLC in `specs/tla/failover/`.

  Rust citations:
  * `FailoverPolicy::{new,classify_status,max_attempts}`
  * `FailoverPlan::ordered_candidates`
  * `FailoverExecutor::execute`
    — `crates/router-serving/src/failover.rs`
-/

namespace Router.Failover

inductive Class where
  | retryable
  | nonRetryable
  deriving DecidableEq, Repr

def classifyStatus (status : Nat) : Class :=
  if status = 429 || status = 408 || (500 ≤ status && status ≤ 599) then
    .retryable
  else
    .nonRetryable

def normalizeMaxAttempts (n : Nat) : Nat := max n 1

structure Attempt where
  success : Bool
  firstByteCommitted : Bool
  retryable : Bool
  deriving Repr, DecidableEq

inductive Outcome where
  | success | exhausted | nonRetryable | committed
  deriving DecidableEq, Repr

/-- `some o` = stop with outcome `o`; `none` = retryable failure, continue. -/
def step (a : Attempt) : Option Outcome :=
  if a.success then some .success
  else if a.firstByteCommitted then some .committed
  else if !a.retryable then some .nonRetryable
  else none

/--
  Pure executor: try up to `remaining` candidates left-to-right.
  Stops on success, committed, or non-retryable; counts every dispatch.
-/
def run : Nat → List Attempt → Outcome × Nat
  | 0, _ => (.exhausted, 0)
  | _, [] => (.exhausted, 0)
  | Nat.succ n, a :: rest =>
    match step a with
    | some o => (o, 1)
    | none =>
      let p := run n rest
      (p.1, p.2 + 1)

def execute (maxAttempts : Nat) (candidates : List Attempt) : Outcome × Nat :=
  run (min (normalizeMaxAttempts maxAttempts) candidates.length) candidates

def orderedDedup (keys : List Nat) : List Nat :=
  keys.foldl (fun acc k => if k ∈ acc then acc else acc ++ [k]) []

theorem normalizeMaxAttempts_ge_one (n : Nat) : 1 ≤ normalizeMaxAttempts n := by
  simp [normalizeMaxAttempts]
  exact Nat.le_max_right n 1

theorem classifyStatus_total (status : Nat) :
    classifyStatus status = .retryable ∨ classifyStatus status = .nonRetryable := by
  cases classifyStatus status <;> simp

theorem classifyStatus_429 : classifyStatus 429 = .retryable := by native_decide
theorem classifyStatus_503 : classifyStatus 503 = .retryable := by native_decide
theorem classifyStatus_408 : classifyStatus 408 = .retryable := by native_decide
theorem classifyStatus_400 : classifyStatus 400 = .nonRetryable := by native_decide
theorem classifyStatus_401 : classifyStatus 401 = .nonRetryable := by native_decide
theorem classifyStatus_200 : classifyStatus 200 = .nonRetryable := by native_decide

theorem run_attempts_le_remaining :
    ∀ (n : Nat) (cs : List Attempt), (run n cs).2 ≤ n
  | 0, _ => by simp [run]
  | Nat.succ n, [] => by simp [run]
  | Nat.succ n, a :: rest => by
    simp only [run]
    cases h : step a with
    | some o =>
      simp only
      exact Nat.succ_le_succ (Nat.zero_le _)
    | none =>
      have ih := run_attempts_le_remaining n rest
      simp only
      exact Nat.succ_le_succ ih

theorem execute_attempts_bounded (maxAttempts : Nat) (candidates : List Attempt) :
    (execute maxAttempts candidates).2 ≤
      min (normalizeMaxAttempts maxAttempts) candidates.length := by
  simpa [execute] using run_attempts_le_remaining _ _

theorem execute_terminates (maxAttempts : Nat) (candidates : List Attempt) :
    ∃ o k, execute maxAttempts candidates = (o, k) :=
  ⟨_, _, rfl⟩

theorem step_committed
    {a : Attempt} (hs : a.success = false) (hc : a.firstByteCommitted = true) :
    step a = some .committed := by
  simp [step, hs, hc]

theorem no_switch_after_commit (n : Nat) (a : Attempt) (rest : List Attempt)
    (hs : a.success = false) (hc : a.firstByteCommitted = true) :
    run (n + 1) (a :: rest) = (.committed, 1) := by
  simp [run, step_committed hs hc]

theorem execute_no_switch_after_commit
    (maxAttempts : Nat) (a : Attempt) (rest : List Attempt)
    (hs : a.success = false) (hc : a.firstByteCommitted = true)
    (hmax : 0 < min (normalizeMaxAttempts maxAttempts) (a :: rest).length) :
    execute maxAttempts (a :: rest) = (.committed, 1) := by
  simp only [execute]
  cases hb : min (normalizeMaxAttempts maxAttempts) (List.length (a :: rest)) with
  | zero =>
    rw [hb] at hmax
    exact (Nat.lt_irrefl _ hmax).elim
  | succ n =>
    simpa [hb] using no_switch_after_commit n a rest hs hc

theorem orderedDedup_length_le (keys : List Nat) :
    (orderedDedup keys).length ≤ keys.length := by
  have inv :
      ∀ (ks acc : List Nat),
        (ks.foldl (fun acc k => if k ∈ acc then acc else acc ++ [k]) acc).length ≤
          acc.length + ks.length := by
    intro ks
    induction ks with
    | nil => intro acc; simp
    | cons x xs ih =>
      intro acc
      by_cases hx : x ∈ acc
      · simp [hx]
        have := ih acc
        omega
      · simp [hx]
        have := ih (acc ++ [x])
        simp at this
        omega
  simpa [orderedDedup] using inv keys []

namespace Buggy

def normalizeMaxAttempts (n : Nat) : Nat := n

theorem normalize_can_be_zero : ¬ (1 ≤ Buggy.normalizeMaxAttempts 0) := by decide

/-- Ignores first-byte commit and keeps retrying. -/
def run : Nat → List Attempt → Outcome × Nat
  | 0, _ => (.exhausted, 0)
  | _, [] => (.exhausted, 0)
  | Nat.succ n, a :: rest =>
    if a.success then (.success, 1)
    else if !a.retryable then (.nonRetryable, 1)
    else
      let p := run n rest
      (p.1, p.2 + 1)

theorem switches_after_commit :
    Buggy.run 2
      [
        { success := false, firstByteCommitted := true, retryable := true },
        { success := true, firstByteCommitted := false, retryable := true }
      ]
      = (.success, 2) := by native_decide

end Buggy

theorem correct_stops_on_committed_retryable :
    run 2
      [
        { success := false, firstByteCommitted := true, retryable := true },
        { success := true, firstByteCommitted := false, retryable := true }
      ]
      = (.committed, 1) := by native_decide

def diff_classify_table : List (Nat × Class) :=
  [
    (429, .retryable), (408, .retryable), (503, .retryable),
    (500, .retryable), (599, .retryable),
    (400, .nonRetryable), (401, .nonRetryable), (403, .nonRetryable),
    (404, .nonRetryable), (200, .nonRetryable), (0, .nonRetryable)
  ]

theorem diff_classify_table_ok :
    diff_classify_table.all (fun p => classifyStatus p.1 = p.2) = true := by
  native_decide

end Router.Failover
