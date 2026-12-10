import OwnerLoansControl

/-!
Expected kernel rejection, not a passing test. The mutant removes exactly the "no loan names
the owner" guard from the reconciliation of owners created separately in the two diamond arms.
Joining two valid arms that way leaves a loan naming an identity no merged owner has, so the
live-owner obligation is false. The final declaration attempts the same preservation proof
without that guard and must fail with an unsolved obligation.
-/
namespace OwnerLoans.Control.JoinMutant
open OwnerLoans OwnerLoans.Control

/-- `Join` without the two `Named` guards. -/
structure MutantJoin (armA armB : Nat → Prop) (z : Nat → Nat) (a b m : CState) : Prop where
  loansEqual : a.loans = b.loans
  loansMerged : m.loans = a.loans
  owners : ∀ p, (a.owners p = b.owners p ∧ m.owners p = a.owners p) ∨
    (∃ x y, a.owners p = some x ∧ b.owners p = some y ∧ x ≠ y ∧ armA x ∧ armB y ∧
      m.owners p = some (z p))

def armA (x : Nat) : Prop := x ≤ 1
def armB (y : Nat) : Prop := y = 5 ∨ y = 0
def z (p : Nat) : Nat := p + 10

def loans : Nat → Option CLoan := fun l => if l = 0 then some ⟨0, false, 7⟩ else none

def a : CState :=
  ⟨fun p => if p = 0 then some 0 else if p = 1 then some 1 else none, loans⟩

def b : CState :=
  ⟨fun p => if p = 0 then some 5 else if p = 1 then some 0 else none, loans⟩

def merged : CState :=
  ⟨fun p => if p = 0 then some (z 0) else if p = 1 then some (z 1) else none, loans⟩

theorem a_invariant : Invariant (toBase a) := by
  constructor
  · intro p q x hp hq
    simp only [toBase, a] at hp hq
    by_cases p0 : p = 0 <;> by_cases q0 : q = 0 <;> by_cases p1 : p = 1 <;> by_cases q1 : q = 1 <;>
      simp_all <;> omega
  · intro i k hk
    by_cases ei : i = 0
    · subst i
      simp [toBase, a, loans] at hk
      subst k
      exact ⟨0, by simp [toBase, a]⟩
    · simp [toBase, a, loans, ei] at hk
  · intro i j k v hk hv ha he
    by_cases ei : i = 0
    · subst i
      simp [toBase, a, loans] at hk
      subst k
      simp at he
    · simp [toBase, a, loans, ei] at hk

theorem b_invariant : Invariant (toBase b) := by
  constructor
  · intro p q x hp hq
    simp only [toBase, b] at hp hq
    by_cases p0 : p = 0 <;> by_cases q0 : q = 0 <;> by_cases p1 : p = 1 <;> by_cases q1 : q = 1 <;>
      simp_all <;> omega
  · intro i k hk
    by_cases ei : i = 0
    · subst i
      simp [toBase, b, loans] at hk
      subst k
      exact ⟨1, by simp [toBase, b]⟩
    · simp [toBase, b, loans, ei] at hk
  · intro i j k v hk hv ha he
    by_cases ei : i = 0
    · subst i
      simp [toBase, b, loans] at hk
      subst k
      simp at he
    · simp [toBase, b, loans, ei] at hk

theorem mutant_admits_join : MutantJoin armA armB z a b merged := by
  refine ⟨rfl, rfl, ?_⟩
  intro p
  by_cases p0 : p = 0
  · subst p
    exact Or.inr ⟨0, 5, by simp [a], by simp [b], by decide, by simp [armA], by simp [armB],
      by simp [merged]⟩
  by_cases p1 : p = 1
  · subst p
    exact Or.inr ⟨1, 0, by simp [a], by simp [b], by decide, by simp [armA], by simp [armB],
      by simp [merged]⟩
  exact Or.inl ⟨by simp [a, b, p0, p1], by simp [merged, a, p0, p1]⟩

theorem merged_not_invariant : ¬ Invariant (toBase merged) := by
  intro h
  obtain ⟨p, hp⟩ := h.live 0 ⟨0, false⟩ (by simp [toBase, merged, loans])
  by_cases p0 : p = 0
  · simp [toBase, merged, z, p0] at hp
  by_cases p1 : p = 1
  · simp [toBase, merged, z, p1] at hp
  · simp [toBase, merged, p0, p1] at hp

theorem z_injective : ∀ p q, z p = z q → p = q := by
  intro p q h
  simp [z] at h
  exact h

theorem z_fresh : ∀ p q c, a.owners q = some c → z p ≠ c := by
  intro p q c h
  simp only [a] at h
  by_cases q0 : q = 0
  · simp [q0] at h
    simp [z]
    omega
  by_cases q1 : q = 1
  · simp [q1] at h
    simp [z]
    omega
  · simp [q0, q1] at h

#print axioms a_invariant
#print axioms b_invariant
#print axioms mutant_admits_join
#print axioms merged_not_invariant

-- This is the real negative control. Do not replace it with an unrelated parse
-- error, `#guard_msgs`, a fake error exit, or an accepted theorem of negation.
theorem mutant_join_preserves_invariant : Invariant (toBase merged) := by
  apply join_invariant (armA := armA) (armB := armB) (z := z) (a := a) (b := b)
    z_injective z_fresh a_invariant
  refine ⟨rfl, rfl, fun p => match p with
    | 0 => Or.inr ⟨0, 5, by simp [a], by simp [b], by decide, by simp [armA], by simp [armB],
        ?named0a, ?named0b, by simp [merged]⟩
    | 1 => Or.inr ⟨1, 0, by simp [a], by simp [b], by decide, by simp [armA], by simp [armB],
        ?named1a, ?named1b, by simp [merged]⟩
    | n + 2 => Or.inl ⟨by simp [a, b], by simp [merged, a]⟩⟩
  all_goals simp [Named, a, b, loans]

end OwnerLoans.Control.JoinMutant
