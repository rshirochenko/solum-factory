/-!
  Heuristic classifier probability / sensitivity bounds.

  Rust citations:
  * `sensitivities`, `confidence_score`, `complexity_tier`
    — `crates/router-classifier/src/heuristic.rs`
-/

namespace Router.Classifier

inductive Complexity where
  | low | mid | high
  deriving DecidableEq, Repr

def costSensitivity : Complexity → Nat
  | .low => 75
  | .mid => 45
  | .high => 20

def baseLatencySensitivity : Complexity → Nat
  | .low => 70
  | .mid => 40
  | .high => 15

def adjustShort (base tokens toolCount : Nat) : Nat :=
  if tokens < 200 && toolCount = 0 then min 100 (base + 15) else base

def adjustImages (v : Nat) (hasImages : Bool) : Nat :=
  if hasImages then v - min 10 v else v

def latencySensitivity (c : Complexity) (tokens toolCount : Nat) (hasImages : Bool) : Nat :=
  adjustImages (adjustShort (baseLatencySensitivity c) tokens toolCount) hasImages

/-- Body of `confidence_score` before the final `min(0.95)` (Unit100). -/
def confidenceBody
    (promptNonempty : Bool) (tokens : Nat) (domainChat hasToolsOrImages : Bool) : Nat :=
  let c := 55
  let c := if promptNonempty then c + 15 else c
  let c := if tokens > 40 then c + 10 else c
  let c := if !domainChat then c + 10 else c
  if hasToolsOrImages then c + 5 else c

def confidenceScore
    (promptNonempty : Bool) (tokens : Nat) (domainChat hasToolsOrImages : Bool) : Nat :=
  min 95 (confidenceBody promptNonempty tokens domainChat hasToolsOrImages)

def complexityFromScore (score : Int) : Complexity :=
  if score ≤ 1 then .low
  else if score ≤ 3 then .mid
  else .high

theorem costSensitivity_le_100 (c : Complexity) : costSensitivity c ≤ 100 := by
  cases c <;> decide

theorem adjustShort_le_100 (base tokens toolCount : Nat) (hb : base ≤ 100) :
    adjustShort base tokens toolCount ≤ 100 := by
  unfold adjustShort
  by_cases h : tokens < 200 && toolCount = 0
  · simp [h]; exact Nat.min_le_left _ _
  · simp [h]; exact hb

theorem adjustImages_le (v : Nat) (hasImages : Bool) :
    adjustImages v hasImages ≤ v := by
  unfold adjustImages
  cases hasImages <;> simp [Nat.sub_le]

theorem latencySensitivity_le_100
    (c : Complexity) (tokens toolCount : Nat) (hasImages : Bool) :
    latencySensitivity c tokens toolCount hasImages ≤ 100 := by
  have hb : baseLatencySensitivity c ≤ 100 := by cases c <;> decide
  have hs := adjustShort_le_100 _ tokens toolCount hb
  exact Nat.le_trans (adjustImages_le _ hasImages) hs

theorem confidenceScore_le_95
    (promptNonempty : Bool) (tokens : Nat) (domainChat hasToolsOrImages : Bool) :
    confidenceScore promptNonempty tokens domainChat hasToolsOrImages ≤ 95 :=
  Nat.min_le_left _ _

theorem confidenceBody_ge_55
    (promptNonempty : Bool) (tokens : Nat) (domainChat hasToolsOrImages : Bool) :
    55 ≤ confidenceBody promptNonempty tokens domainChat hasToolsOrImages := by
  unfold confidenceBody
  cases promptNonempty <;> cases domainChat <;> cases hasToolsOrImages <;>
    (by_cases ht : tokens > 40 <;> simp [ht])

theorem confidenceScore_ge_55
    (promptNonempty : Bool) (tokens : Nat) (domainChat hasToolsOrImages : Bool) :
    55 ≤ confidenceScore promptNonempty tokens domainChat hasToolsOrImages := by
  have h := confidenceBody_ge_55 promptNonempty tokens domainChat hasToolsOrImages
  unfold confidenceScore
  exact (Nat.le_min).2 ⟨by decide, h⟩

theorem complexityFromScore_total (score : Int) :
    complexityFromScore score = .low ∨
    complexityFromScore score = .mid ∨
    complexityFromScore score = .high := by
  unfold complexityFromScore
  split
  · left; rfl
  · split
    · right; left; rfl
    · right; right; rfl

namespace Buggy

/-- Broken: starts at 70 and never caps — can exceed 95. -/
def confidenceScore
    (promptNonempty : Bool) (tokens : Nat) (domainChat hasToolsOrImages : Bool) : Nat :=
  let c := 70
  let c := if promptNonempty then c + 15 else c
  let c := if tokens > 40 then c + 10 else c
  let c := if !domainChat then c + 10 else c
  if hasToolsOrImages then c + 5 else c

theorem confidence_can_exceed_95 :
    95 < Buggy.confidenceScore true 100 false true := by native_decide

end Buggy

def diff_short_chat_confidence : Nat := confidenceScore true 2 true false
theorem diff_short_chat_confidence_70 : diff_short_chat_confidence = 70 := by native_decide

def diff_low_cost_sens : Nat := costSensitivity .low
theorem diff_low_cost_sens_75 : diff_low_cost_sens = 75 := rfl

end Router.Classifier
