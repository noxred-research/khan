import OwnerLoansTyped

/-!
Expected kernel rejection, not a passing test. The mutant removes exactly the `NoLoan`
admission guard from the handle-token drop. Its admitted drop of a loaned strong token leaves a
live loan with no owner, so the live-owner obligation is false. The final declaration attempts
the same removal proof without that guard and must fail with an unsolved obligation.
-/
namespace OwnerLoans.Typed.TokenMutant
open OwnerLoans.Typed

inductive MutantStep : State → State → Prop where
  | regular : Step s t → MutantStep s t
  | handleDrop (s p o) : s.owners p = some o → o.kind ≠ .heap →
      MutantStep s (setOwner s p none)

def before : State :=
  ⟨fun p => if p = 0 then some ⟨.strong, 0⟩ else none,
   fun _ => none,
   fun l => if l = 0 then some ⟨0, false, false⟩ else none⟩

def after : State := setOwner before 0 none

theorem before_invariant : Invariant before := by
  constructor
  · intro p q o o' hp hq e
    by_cases ep : p = 0
    · by_cases eq : q = 0
      · exact ep.trans eq.symm
      · simp [before, eq] at hq
    · simp [before, ep] at hp
  · intro i k hk
    by_cases ei : i = 0
    · have ke : (⟨0, false, false⟩ : Loan) = k := by simpa [before, ei] using hk
      subst k
      exact ⟨0, ⟨.strong, 0⟩, by simp [before], rfl⟩
    · simp [before, ei] at hk
  · intro i j k v hk hv ha he
    by_cases ei : i = 0
    · have ke : (⟨0, false, false⟩ : Loan) = k := by simpa [before, ei] using hk
      subst k
      simp at he
    · simp [before, ei] at hk
  · intro p l hp
    simp [before] at hp
  · intro l k hk hb
    by_cases el : l = 0
    · have ke : (⟨0, false, false⟩ : Loan) = k := by simpa [before, el] using hk
      subst k
      simp at hb
    · simp [before, el] at hk
  · intro p q l hp
    simp [before] at hp
  · intro p o hp
    simp [before]

theorem mutant_admits_token_drop : MutantStep before after :=
  MutantStep.handleDrop before 0 ⟨.strong, 0⟩ (by simp [before]) (by decide)

theorem after_not_invariant : ¬ Invariant after := by
  intro h
  obtain ⟨p, o, hp, hid⟩ := h.live 0 ⟨0, false, false⟩ (by simp [after, setOwner, before])
  by_cases ep : p = 0
  · simp [after, setOwner, ep] at hp
  · simp [after, setOwner, before, ep] at hp

#print axioms before_invariant
#print axioms mutant_admits_token_drop
#print axioms after_not_invariant

-- This is the real negative control. Do not replace it with an unrelated parse
-- error, `#guard_msgs`, a fake error exit, or an accepted theorem of negation.
theorem mutant_preserves_dropped_loaned_token : Invariant after := by
  apply clear_owner_preserves before_invariant (p := 0) (o := ⟨.strong, 0⟩) (by simp [before])
  simp [NoLoan, before]

end OwnerLoans.Typed.TokenMutant
