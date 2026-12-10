import OwnerLoansTyped

/-!
Expected kernel rejection, not a passing test. The mutant removes exactly the compatibility
guard from view creation. Its admitted exclusive view over an allocation that already has a
shared loan makes the exclusive-separation obligation false. The final declaration attempts the
same insertion proof without that guard and must fail with an unsolved compatibility obligation.
-/
namespace OwnerLoans.Typed.ViewMutant
open OwnerLoans.Typed

inductive MutantStep : State → State → Prop where
  | regular : Step s t → MutantStep s t
  | viewBorrow (s p q l o e) : s.owners p = some o → s.owners q = none →
      s.views q = none → s.loans l = none →
      MutantStep s (setView (setLoan s l (some ⟨o.id, e, true⟩)) q (some l))

def before : State :=
  ⟨fun p => if p = 0 then some ⟨.heap, 0⟩ else none,
   fun _ => none,
   fun l => if l = 0 then some ⟨0, false, false⟩ else none⟩

def after : State := setView (setLoan before 1 (some ⟨0, true, true⟩)) 1 (some 1)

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
      exact ⟨0, ⟨.heap, 0⟩, by simp [before], rfl⟩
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

theorem mutant_admits_conflicting_view : MutantStep before after :=
  MutantStep.viewBorrow before 0 1 1 ⟨.heap, 0⟩ true (by simp [before]) (by simp [before])
    (by simp [before]) (by simp [before])

theorem after_not_invariant : ¬ Invariant after := by
  intro h
  have impossible := h.separate 1 0 ⟨0, true, true⟩ ⟨0, false, false⟩
    (by simp [after, setView, setLoan]) (by simp [after, setView, setLoan, before]) rfl rfl
  omega

#print axioms before_invariant
#print axioms mutant_admits_conflicting_view
#print axioms after_not_invariant

-- This is the real negative control. Do not replace it with an unrelated parse
-- error, `#guard_msgs`, a fake error exit, or an accepted theorem of negation.
theorem mutant_preserves_conflicting_view : Invariant after := by
  apply insert_view_preserves before_invariant (p := 0) (o := ⟨.heap, 0⟩) (by simp [before])
    (by simp [before]) (by simp [before]) (by simp [before])
  simp [Compatible, before]

end OwnerLoans.Typed.ViewMutant
