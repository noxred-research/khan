import Std

/-!
Unbounded finite-support heap owner/loan model. This file proves statements about
`Step`, not the Rust compiler or native memory. See docs/spec/owner-loans-proof.md.
All identifiers range over Nat. Payload values and allocation failure are outside
this ownership-obligation abstraction.
-/
namespace OwnerLoans

structure Loan where
  allocation : Nat
  exclusive : Bool
  deriving DecidableEq

structure State where
  owners : Nat → Option Nat
  loans : Nat → Option Loan

def empty : State := ⟨fun _ => none, fun _ => none⟩

def setOwner (s : State) (p : Nat) (v : Option Nat) : State :=
  ⟨fun q => if q = p then v else s.owners q, s.loans⟩

def setLoan (s : State) (l : Nat) (v : Option Loan) : State :=
  ⟨s.owners, fun i => if i = l then v else s.loans i⟩

def NoLoan (s : State) (a : Nat) : Prop :=
  ∀ i k, s.loans i = some k → k.allocation ≠ a

def NoExclusive (s : State) (a : Nat) : Prop :=
  ∀ i k, s.loans i = some k → k.allocation = a → k.exclusive = false

def Fresh (s : State) (a : Nat) : Prop :=
  ∀ p, s.owners p ≠ some a

structure Invariant (s : State) : Prop where
  unique : ∀ p q a, s.owners p = some a → s.owners q = some a → p = q
  live : ∀ i k, s.loans i = some k → ∃ p, s.owners p = some k.allocation
  separate : ∀ i j k v, s.loans i = some k → s.loans j = some v →
    k.allocation = v.allocation → k.exclusive = true → i = j

/-- Operational guards are pre-state facts, never a post-state invariant. -/
inductive Step : State → State → Prop where
  | allocate (s p a) : s.owners p = none → Fresh s a →
      Step s (setOwner s p (some a))
  | move (s p q a) : s.owners p = some a → s.owners q = none → NoLoan s a →
      Step s (setOwner (setOwner s p none) q (some a))
  | read (s p a) : s.owners p = some a → NoExclusive s a → Step s s
  | write (s p a) : s.owners p = some a → NoLoan s a → Step s s
  | drop (s p a) : s.owners p = some a → NoLoan s a → Step s (setOwner s p none)
  | sharedBorrow (s p l a) : s.owners p = some a → s.loans l = none →
      NoExclusive s a → Step s (setLoan s l (some ⟨a, false⟩))
  | exclusiveBorrow (s p l a) : s.owners p = some a → s.loans l = none →
      NoLoan s a → Step s (setLoan s l (some ⟨a, true⟩))
  | loanRead (s l k) : s.loans l = some k → Step s s
  | loanWrite (s l a) : s.loans l = some ⟨a, true⟩ → Step s s
  | endLoan (s l k) : s.loans l = some k → Step s (setLoan s l none)

theorem empty_invariant : Invariant empty := by
  constructor <;> simp [empty]

theorem clear_owner_preserves (h : Invariant s)
    (hp : s.owners p = some a) (hn : NoLoan s a) :
    Invariant (setOwner s p none) := by
  constructor
  · intro x y b hx hy
    by_cases ex : x = p
    · simp [setOwner, ex] at hx
    by_cases ey : y = p
    · simp [setOwner, ey] at hy
    exact h.unique x y b (by simpa [setOwner, ex] using hx)
      (by simpa [setOwner, ey] using hy)
  · intro i k hk
    obtain ⟨q, hq⟩ := h.live i k hk
    have ne : q ≠ p := by
      intro eq
      subst q
      have eqAlloc : k.allocation = a := (Option.some.inj (hq.symm.trans hp))
      exact hn i k hk eqAlloc
    exact ⟨q, by simpa [setOwner, ne] using hq⟩
  · exact h.separate

theorem insert_owner_preserves (h : Invariant s) (hf : Fresh s a)
    (vacant : s.owners p = none) :
    Invariant (setOwner s p (some a)) := by
  constructor
  · intro x y b hx hy
    by_cases ex : x = p
    · subst x
      have ab : a = b := by simpa [setOwner] using hx
      by_cases ey : y = p
      · exact ey.symm
      have hy' : s.owners y = some a := by simpa [setOwner, ey, ← ab] using hy
      exact False.elim (hf y hy')
    by_cases ey : y = p
    · subst y
      have ab : a = b := by simpa [setOwner] using hy
      have hx' : s.owners x = some a := by simpa [setOwner, ex, ← ab] using hx
      exact False.elim (hf x hx')
    exact h.unique x y b (by simpa [setOwner, ex] using hx)
      (by simpa [setOwner, ey] using hy)
  · intro i k hk
    obtain ⟨q, hq⟩ := h.live i k hk
    have ne : q ≠ p := by
      intro eq
      subst q
      simp [vacant] at hq
    exact ⟨q, by simpa [setOwner, ne] using hq⟩
  · exact h.separate


/-- Compatibility admits only shared/shared overlap at one allocation. -/
def Compatible (s : State) (a : Nat) (e : Bool) : Prop :=
  ∀ i k, s.loans i = some k → k.allocation = a →
    e = false ∧ k.exclusive = false

theorem insert_loan_preserves (h : Invariant s)
    (owner : s.owners p = some a) (guard : Compatible s a e) :
    Invariant (setLoan s l (some ⟨a, e⟩)) := by
  constructor
  · exact h.unique
  · intro i k hk
    by_cases eq : i = l
    · have ke : (⟨a, e⟩ : Loan) = k := by simpa [setLoan, eq] using hk
      subst k
      exact ⟨p, owner⟩
    exact h.live i k (by simpa [setLoan, eq] using hk)
  · intro i j k v hk hv ha he
    by_cases ei : i = l
    · by_cases ej : j = l
      · exact ei.trans ej.symm
      have ke : (⟨a, e⟩ : Loan) = k := by simpa [setLoan, ei] using hk
      subst k
      have old : s.loans j = some v := by simpa [setLoan, ej] using hv
      have conflict := (guard j v old ha.symm).1
      simp [conflict] at he
    by_cases ej : j = l
    · have ve : (⟨a, e⟩ : Loan) = v := by simpa [setLoan, ej] using hv
      subst v
      have old : s.loans i = some k := by simpa [setLoan, ei] using hk
      have conflict := (guard i k old ha).2
      simp [conflict] at he
    exact h.separate i j k v (by simpa [setLoan, ei] using hk)
      (by simpa [setLoan, ej] using hv) ha he

theorem clear_loan_preserves (h : Invariant s) :
    Invariant (setLoan s l none) := by
  constructor
  · exact h.unique
  · intro i k hk
    by_cases eq : i = l
    · simp [setLoan, eq] at hk
    exact h.live i k (by simpa [setLoan, eq] using hk)
  · intro i j k v hk hv ha he
    by_cases ei : i = l
    · simp [setLoan, ei] at hk
    by_cases ej : j = l
    · simp [setLoan, ej] at hv
    exact h.separate i j k v (by simpa [setLoan, ei] using hk)
      (by simpa [setLoan, ej] using hv) ha he

theorem preservation (h : Invariant s) (step : Step s t) : Invariant t := by
  cases step with
  | allocate p a vacant fresh =>
      exact insert_owner_preserves h fresh vacant
  | move p q a owner vacant noLoans =>
      have pq : p ≠ q := by
        intro eq
        subst q
        simp [vacant] at owner
      have fresh : Fresh (setOwner s p none) a := by
        intro x hx
        by_cases eq : x = p
        · simp [setOwner, eq] at hx
        have old : s.owners x = some a := by simpa [setOwner, eq] using hx
        exact eq (h.unique x p a old owner)
      exact insert_owner_preserves (clear_owner_preserves h owner noLoans) fresh
        (by simpa [setOwner, Ne.symm pq] using vacant)
  | read => exact h
  | write => exact h
  | drop p a owner noLoans => exact clear_owner_preserves h owner noLoans
  | sharedBorrow p l a owner vacant noExclusive =>
      apply insert_loan_preserves h owner
      intro i k hk ha
      exact ⟨rfl, noExclusive i k hk ha⟩
  | exclusiveBorrow p l a owner vacant noLoans =>
      apply insert_loan_preserves h owner
      intro i k hk ha
      exact False.elim (noLoans i k hk ha)
  | loanRead => exact h
  | loanWrite => exact h
  | endLoan => exact clear_loan_preserves h

/-- Finite support has no numeric ceiling and need not be a minimal support. -/
def FiniteSupport (s : State) : Prop :=
  ∃ ps ls : List Nat,
    (∀ p, s.owners p ≠ none → p ∈ ps) ∧
    (∀ l, s.loans l ≠ none → l ∈ ls)

theorem empty_finite : FiniteSupport empty := by
  exact ⟨[], [], by simp [empty], by simp [empty]⟩

theorem set_owner_finite (h : FiniteSupport s) :
    FiniteSupport (setOwner s p v) := by
  obtain ⟨ps, ls, hp, hl⟩ := h
  refine ⟨p :: ps, ls, ?_, hl⟩
  intro q hq
  by_cases eq : q = p
  · simp [eq]
  exact List.mem_cons_of_mem p (hp q (by simpa [setOwner, eq] using hq))

theorem set_loan_finite (h : FiniteSupport s) :
    FiniteSupport (setLoan s l v) := by
  obtain ⟨ps, ls, hp, hl⟩ := h
  refine ⟨ps, l :: ls, hp, ?_⟩
  intro i hi
  by_cases eq : i = l
  · simp [eq]
  exact List.mem_cons_of_mem l (hl i (by simpa [setLoan, eq] using hi))

theorem finite_preservation (h : FiniteSupport s) (step : Step s t) :
    FiniteSupport t := by
  cases step with
  | allocate => exact set_owner_finite h
  | move => exact set_owner_finite (set_owner_finite h)
  | read => exact h
  | write => exact h
  | drop => exact set_owner_finite h
  | sharedBorrow => exact set_loan_finite h
  | exclusiveBorrow => exact set_loan_finite h
  | loanRead => exact h
  | loanWrite => exact h
  | endLoan => exact set_loan_finite h

inductive Reach : State → State → Prop where
  | refl (s) : Reach s s
  | cons : Step s t → Reach t u → Reach s u

theorem reach_trans (a : Reach s t) (b : Reach t u) : Reach s u := by
  induction a with
  | refl => exact b
  | cons step _ ih => exact Reach.cons step (ih b)

theorem reachable_invariant (r : Reach empty s) : Invariant s := by
  have general : ∀ {x y}, Reach x y → Invariant x → Invariant y := by
    intro x y path
    induction path with
    | refl => exact fun h => h
    | cons step _ ih => exact fun h => ih (preservation h step)
  exact general r empty_invariant

theorem reachable_finite (r : Reach empty s) : FiniteSupport s := by
  have general : ∀ {x y}, Reach x y → FiniteSupport x → FiniteSupport y := by
    intro x y path
    induction path with
    | refl => exact fun h => h
    | cons step _ ih => exact fun h => ih (finite_preservation h step)
  exact general r empty_finite

theorem clear_loan_reachable (s : State) (l : Nat) :
    Reach s (setLoan s l none) := by
  cases eq : s.loans l with
  | some k => exact Reach.cons (Step.endLoan s l k eq) (Reach.refl _)
  | none =>
      have same : setLoan s l none = s := by
        have funEq : (fun i => if i = l then none else s.loans i) = s.loans := by
          funext i
          by_cases hi : i = l <;> simp [hi, eq]
        cases s
        simp_all [setLoan]
      rw [same]
      exact Reach.refl _

theorem loans_cleanup (ls : List Nat) (s : State)
    (support : ∀ i, s.loans i ≠ none → i ∈ ls) :
    ∃ t, Reach s t ∧ t.owners = s.owners ∧ ∀ i, t.loans i = none := by
  induction ls generalizing s with
  | nil =>
      refine ⟨s, Reach.refl _, rfl, ?_⟩
      intro i
      by_cases eq : s.loans i = none
      · exact eq
      have impossible := support i eq
      simp at impossible
  | cons l ls ih =>
      have tailSupport : ∀ i, (setLoan s l none).loans i ≠ none → i ∈ ls := by
        intro i hi
        have ne : i ≠ l := by
          intro eq
          simp [setLoan, eq] at hi
        have old : s.loans i ≠ none := by simpa [setLoan, ne] using hi
        have mem := support i old
        simpa [ne] using mem
      obtain ⟨t, rt, owners, noLoans⟩ := ih (setLoan s l none) tailSupport
      exact ⟨t, reach_trans (clear_loan_reachable s l) rt, owners, noLoans⟩

theorem owners_cleanup (ps : List Nat) (s : State)
    (support : ∀ p, s.owners p ≠ none → p ∈ ps)
    (noLoans : ∀ i, s.loans i = none) : Reach s empty := by
  induction ps generalizing s with
  | nil =>
      have noOwners : ∀ p, s.owners p = none := by
        intro p
        by_cases eq : s.owners p = none
        · exact eq
        have impossible := support p eq
        simp at impossible
      have same : s = empty := by
        have ownersEq : s.owners = empty.owners := funext noOwners
        have loansEq : s.loans = empty.loans := funext noLoans
        cases s
        simp_all [empty]
      rw [same]
      exact Reach.refl _
  | cons p ps ih =>
      have tailSupport : ∀ q, (setOwner s p none).owners q ≠ none → q ∈ ps := by
        intro q hq
        have ne : q ≠ p := by
          intro eq
          simp [setOwner, eq] at hq
        have old : s.owners q ≠ none := by simpa [setOwner, ne] using hq
        have mem := support q old
        simpa [ne] using mem
      have rest := ih (setOwner s p none) tailSupport noLoans
      cases eq : s.owners p with
      | some a =>
          have guard : NoLoan s a := by
            intro i k hk
            simp [noLoans i] at hk
          exact Reach.cons (Step.drop s p a eq guard) rest
      | none =>
          have same : setOwner s p none = s := by
            have funEq : (fun q => if q = p then none else s.owners q) = s.owners := by
              funext q
              by_cases hq : q = p <;> simp [hq, eq]
            cases s
            simp_all [setOwner]
          simpa [same] using rest

/-- End every supported loan, then drop every supported owner. -/
theorem cleanup_reaches_empty (finite : FiniteSupport s) : Reach s empty := by
  obtain ⟨ps, ls, hp, hl⟩ := finite
  obtain ⟨t, rt, owners, noLoans⟩ := loans_cleanup ls s hl
  have support : ∀ p, t.owners p ≠ none → p ∈ ps := by
    simpa [owners] using hp
  exact reach_trans rt (owners_cleanup ps t support noLoans)

/-- Progress is an enabled cleanup step, not termination of arbitrary programs. -/
theorem cleanup_progress (nonempty : s ≠ empty) : ∃ t, Step s t := by
  classical
  by_cases active : ∃ l k, s.loans l = some k
  · obtain ⟨l, k, hk⟩ := active
    exact ⟨_, Step.endLoan s l k hk⟩
  have noLoans : ∀ i, s.loans i = none := by
    intro i
    cases eq : s.loans i with
    | none => rfl
    | some k => exact False.elim (active ⟨i, k, eq⟩)
  by_cases owned : ∃ p a, s.owners p = some a
  · obtain ⟨p, a, hp⟩ := owned
    have guard : NoLoan s a := by
      intro i k hk
      simp [noLoans i] at hk
    exact ⟨_, Step.drop s p a hp guard⟩
  have noOwners : ∀ p, s.owners p = none := by
    intro p
    cases eq : s.owners p with
    | none => rfl
    | some a => exact False.elim (owned ⟨p, a, eq⟩)
  apply False.elim
  apply nonempty
  have ownersEq : s.owners = empty.owners := funext noOwners
  have loansEq : s.loans = empty.loans := funext noLoans
  cases s
  simp_all [empty]

theorem reachable_cleanup (r : Reach empty s) : Reach s empty :=
  cleanup_reaches_empty (reachable_finite r)

-- Explicit projections name the three safety claims independently.
theorem unique_live_owners (h : Invariant s) :
    ∀ p q a, s.owners p = some a → s.owners q = some a → p = q := h.unique

theorem live_owner_for_every_loan (h : Invariant s) :
    ∀ i k, s.loans i = some k → ∃ p, s.owners p = some k.allocation := h.live

theorem exclusive_shared_separation (h : Invariant s) :
    ∀ i j k v, s.loans i = some k → s.loans j = some v →
      k.allocation = v.allocation → k.exclusive = true → i = j := h.separate

#print axioms empty_invariant
#print axioms clear_owner_preserves
#print axioms insert_owner_preserves
#print axioms insert_loan_preserves
#print axioms clear_loan_preserves
#print axioms preservation
#print axioms empty_finite
#print axioms set_owner_finite
#print axioms set_loan_finite
#print axioms finite_preservation
#print axioms reach_trans
#print axioms reachable_invariant
#print axioms reachable_finite
#print axioms clear_loan_reachable
#print axioms loans_cleanup
#print axioms owners_cleanup
#print axioms cleanup_reaches_empty
#print axioms cleanup_progress
#print axioms reachable_cleanup
#print axioms unique_live_owners
#print axioms live_owner_for_every_loan
#print axioms exclusive_shared_separation

end OwnerLoans
