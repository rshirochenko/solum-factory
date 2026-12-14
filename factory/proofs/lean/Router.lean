import Router.Cost
import Router.Failover
import Router.Hmm
import Router.Classifier
import Router.Routing

/-!
  Solum Weave Router — Lean 4 formal verification entrypoint.

  Approach: faithful Lean models of pure Rust functions (not Aeneas/Charon
  extraction). See `docs/LEAN_VERIFICATION.md` for rationale and coverage.
-/
