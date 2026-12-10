import OwnerLoans

/-!
Expected kernel rejection, not a passing test. The mutant removes exactly the
NoLoan admission guard from M07. Its admitted shared/exclusive conflict makes
I3 false. The final declaration attempts the same insertion proof without that
guard and must fail with an unsolved compatibility obligation.
-/
namespace OwnerLoans.ConflictMutant
open OwnerLoans

inductive MutantStep : State → State → Prop where
  | regular : Step s t → MutantStep s t
  | exclusiveBorrow (s p l a) : s.owners p = some a → s.loans l = none →
      MutantStep s (setLoan s l (some ⟨a, true⟩))

def before : State :=
  ⟨fun p => if p = 0 then some 0 else none,
   fun l => if l = 0 then some ⟨0, false⟩ else none⟩

def after : State := setLoan before 1 (some ⟨0, true⟩)

theorem before_invariant : Invariant before := by
  constructor
  · intro p q a hp hq
    by_cases ep : p = 0
    · by_cases eq : q = 0
      · exact ep.trans eq.symm
      · simp [before, eq] at hq
    · simp [before, ep] at hp
  · intro i k hk
    by_cases ei : i = 0
    · have ke : (⟨0, false⟩ : Loan) = k := by simpa [before, ei] using hk
      subst k
      exact ⟨0, by simp [before]⟩
    · simp [before, ei] at hk
  · intro i j k v hk hv ha he
    by_cases ei : i = 0
    · have ke : (⟨0, false⟩ : Loan) = k := by simpa [before, ei] using hk
      subst k
      simp at he
    · simp [before, ei] at hk

theorem mutant_admits_conflict : MutantStep before after := by
  exact MutantStep.exclusiveBorrow before 0 1 0
    (by simp [before]) (by simp [before])

theorem after_not_invariant : ¬ Invariant after := by
  intro h
  have impossible := h.separate 1 0 ⟨0, true⟩ ⟨0, false⟩
    (by simp [after, setLoan]) (by simp [after, setLoan, before]) rfl rfl
  omega

#print axioms before_invariant
#print axioms mutant_admits_conflict
#print axioms after_not_invariant

-- This is the real negative control. Do not replace it with an unrelated parse
-- error, `#guard_msgs`, a fake error exit, or an accepted theorem of negation.
theorem mutant_preserves_conflicting_state : Invariant after := by
  apply insert_loan_preserves before_invariant
    (p := 0) (by simp [before])
  simp [Compatible, before]

end OwnerLoans.ConflictMutant
