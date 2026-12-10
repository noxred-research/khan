import OwnerLoansControl

/-!
Expected kernel rejection, not a passing test. The mutant accepts any invariant-preserving end
state at a loop backedge instead of requiring the header state exactly. A single recorded header
state then fails to describe the next iteration: the accepted end state replaces the carried
owner identity. The final declaration attempts to prove that the header covers the accepted end
state and must fail with an unsolved obligation.
-/
namespace OwnerLoans.Control.LoopMutant
open OwnerLoans OwnerLoans.Control

/-- Backedge acceptance that only asks the end state to satisfy the invariant. -/
def MutantBackedge (_header e : CState) : Prop := Invariant (toBase e)

def header : CState :=
  ⟨fun p => some (2 * p), fun _ => none⟩

def replaced : CState :=
  ⟨fun p => some (2 * p + 1), fun _ => none⟩

theorem header_invariant : Invariant (toBase header) := by
  constructor
  · intro p q x hp hq
    simp only [toBase, header] at hp hq
    simp at hp hq
    omega
  · intro i k hk
    simp [toBase, header] at hk
  · intro i j k v hk hv ha he
    simp [toBase, header] at hk

theorem replaced_invariant : Invariant (toBase replaced) := by
  constructor
  · intro p q x hp hq
    simp only [toBase, replaced] at hp hq
    simp at hp hq
    omega
  · intro i k hk
    simp [toBase, replaced] at hk
  · intro i j k v hk hv ha he
    simp [toBase, replaced] at hk

theorem mutant_accepts_replacement : MutantBackedge header replaced := replaced_invariant

theorem replacement_differs_everywhere : ∀ p, replaced.owners p ≠ header.owners p := by
  intro p
  simp [replaced, header]

#print axioms header_invariant
#print axioms replaced_invariant
#print axioms mutant_accepts_replacement
#print axioms replacement_differs_everywhere

-- This is the real negative control. Do not replace it with an unrelated parse
-- error, `#guard_msgs`, a fake error exit, or an accepted theorem of negation.
theorem mutant_backedge_covers : Covers header replaced := by
  refine ⟨fun p => ?_, rfl⟩
  simp [replaced, header]

end OwnerLoans.Control.LoopMutant
