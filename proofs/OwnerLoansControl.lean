import OwnerLoans

/-!
Branch/join and loop-backedge control over the heap owner/loan calculus. Owners and loans carry
the provenance a verifier tracks (the creating operation of each loan); the statements here are
about the single recorded state per block, not the Rust compiler. See docs/spec/owner-loans-proof.md.
-/
namespace OwnerLoans.Control
open OwnerLoans

structure CLoan where
  allocation : Nat
  exclusive : Bool
  created : Nat
  deriving DecidableEq

structure CState where
  owners : Nat → Option Nat
  loans : Nat → Option CLoan

/-- Forget loan provenance: the calculus of `OwnerLoans` sees owners and flat loans only. -/
def toBase (s : CState) : State :=
  ⟨s.owners, fun i => (s.loans i).map fun k => ⟨k.allocation, k.exclusive⟩⟩

def Named (s : CState) (a : Nat) : Prop :=
  ∃ i k, s.loans i = some k ∧ k.allocation = a

/-- Acyclic join of two diamond arms. Loans, including their creating operations, must be equal;
at every place either the owners are equal or two different identities created separately in the
two arms (`armA`, `armB`) are reconciled, provided no loan names either. -/
structure Join (armA armB : Nat → Prop) (z : Nat → Nat) (a b m : CState) : Prop where
  loansEqual : a.loans = b.loans
  loansMerged : m.loans = a.loans
  owners : ∀ p, (a.owners p = b.owners p ∧ m.owners p = a.owners p) ∨
    (∃ x y, a.owners p = some x ∧ b.owners p = some y ∧ x ≠ y ∧ armA x ∧ armB y ∧
      ¬ Named a x ∧ ¬ Named b y ∧ m.owners p = some (z p))

/-- A backedge returns to the header state exactly, owners and loan provenance included. -/
def Backedge (header e : CState) : Prop := e = header

/-- A single recorded state describes an iteration state only if every owner and every loan,
provenance included, agrees. -/
def Covers (recorded x : CState) : Prop :=
  (∀ p, x.owners p = recorded.owners p) ∧ x.loans = recorded.loans

theorem toBase_loans_equal (h : a.loans = b.loans) : (toBase a).loans = (toBase b).loans := by
  simp [toBase, h]

theorem join_invariant (hz : ∀ p q, z p = z q → p = q)
    (hfresh : ∀ p q c, a.owners q = some c → z p ≠ c)
    (inv : Invariant (toBase a)) (j : Join armA armB z a b m) :
    Invariant (toBase m) := by
  have loansBase : (toBase m).loans = (toBase a).loans := by simp [toBase, j.loansMerged]
  constructor
  · intro p q x hp hq
    have hp' : m.owners p = some x := hp
    have hq' : m.owners q = some x := hq
    rcases j.owners p with ⟨ep, mp⟩ | ⟨u, v, au, bv, ne, ua, vb, na, nb, mp⟩ <;>
    rcases j.owners q with ⟨eq, mq⟩ | ⟨u', v', au', bv', ne', ua', vb', na', nb', mq⟩
    · exact inv.unique p q x (by simpa [toBase, mp] using hp') (by simpa [toBase, mq] using hq')
    · rw [mq] at hq'
      rw [mp] at hp'
      exact False.elim (hfresh q p x hp' (Option.some.inj hq'))
    · rw [mp] at hp'
      rw [mq] at hq'
      exact False.elim (hfresh p q x hq' (Option.some.inj hp'))
    · rw [mp] at hp'
      rw [mq] at hq'
      exact hz p q ((Option.some.inj hp').trans (Option.some.inj hq').symm)
  · intro i k hk
    have hk' : (toBase a).loans i = some k := by rw [← loansBase]; exact hk
    obtain ⟨p, hp⟩ := inv.live i k hk'
    have hp' : a.owners p = some k.allocation := hp
    rcases j.owners p with ⟨ep, mp⟩ | ⟨u, v, au, bv, ne, ua, vb, na, nb, mp⟩
    · exact ⟨p, by simpa [toBase, mp] using hp'⟩
    · exfalso
      apply na
      simp only [toBase, Option.map_eq_some_iff] at hk'
      obtain ⟨c, hc, hck⟩ := hk'
      refine ⟨i, c, hc, ?_⟩
      have xa : u = k.allocation := Option.some.inj (au.symm.trans hp')
      subst hck
      simpa using xa.symm
  · intro i j k v hk hv ha he
    rw [loansBase] at hk hv
    exact inv.separate i j k v hk hv ha he

theorem join_shape (j : Join armA armB z a b m) :
    ∀ p, (a.owners p = none ↔ m.owners p = none) ∧ (b.owners p = none ↔ m.owners p = none) := by
  intro p
  rcases j.owners p with ⟨e, mp⟩ | ⟨x, y, ax, by', _, _, _, _, _, mp⟩
  · rw [mp, e]
    exact ⟨Iff.rfl, Iff.rfl⟩
  · simp [ax, by', mp]

theorem join_loans (j : Join armA armB z a b m) : m.loans = a.loans ∧ m.loans = b.loans :=
  ⟨j.loansMerged, j.loansMerged.trans j.loansEqual⟩

/-- A place/loan cleanup plan written against the joined state applies to both arms. -/
theorem join_plan_applies (j : Join armA armB z a b m) (ps ls : List Nat)
    (supported : (∀ p, m.owners p ≠ none → p ∈ ps) ∧ (∀ i, m.loans i ≠ none → i ∈ ls)) :
    ((∀ p, a.owners p ≠ none → p ∈ ps) ∧ (∀ i, a.loans i ≠ none → i ∈ ls)) ∧
    ((∀ p, b.owners p ≠ none → p ∈ ps) ∧ (∀ i, b.loans i ≠ none → i ∈ ls)) := by
  have shape := join_shape j
  have loans := join_loans j
  refine ⟨⟨?_, ?_⟩, ⟨?_, ?_⟩⟩
  · intro p hp
    exact supported.1 p (fun e => hp ((shape p).1.mpr e))
  · intro i hi
    exact supported.2 i (by rw [loans.1]; exact hi)
  · intro p hp
    exact supported.1 p (fun e => hp ((shape p).2.mpr e))
  · intro i hi
    exact supported.2 i (by rw [loans.2]; exact hi)

theorem join_finite (j : Join armA armB z a b m) (f : FiniteSupport (toBase a)) :
    FiniteSupport (toBase m) := by
  obtain ⟨ps, ls, hp, hl⟩ := f
  refine ⟨ps, ls, ?_, ?_⟩
  · intro p hpn
    apply hp p
    intro e
    exact hpn ((join_shape j p).1.mp e)
  · intro i hi
    apply hl i
    simp only [toBase] at hi ⊢
    rw [j.loansMerged] at hi
    exact hi

/-- Joining a state with itself needs no reconciliation. -/
theorem join_refl (armA armB : Nat → Prop) (z : Nat → Nat) (s : CState) :
    Join armA armB z s s s :=
  ⟨rfl, rfl, fun _ => Or.inl ⟨rfl, rfl⟩⟩

/-- The exact backedge is the only way the recorded header state covers an iteration end. -/
theorem backedge_covers (b : Backedge header e) : Covers header e := by
  subst b
  exact ⟨fun _ => rfl, rfl⟩

theorem covers_backedge (c : Covers header e) : Backedge header e := by
  obtain ⟨owners, loans⟩ := c
  cases e with
  | mk eo el =>
    cases header with
    | mk ho hl =>
      have same : eo = ho := funext owners
      simp only at loans
      subst same
      subst loans
      rfl

/-- Repeated loop-body relation. -/
inductive Iter (R : CState → CState → Prop) : Nat → CState → CState → Prop where
  | zero (s) : Iter R 0 s s
  | succ : R s t → Iter R n t u → Iter R (n + 1) s u

/-- A body that returns to its header state can be iterated any number of times. -/
theorem loop_header_fixed (R : CState → CState → Prop) (header e : CState)
    (back : Backedge header e) (body : R header e) : ∀ n, Iter R n header header := by
  intro n
  induction n with
  | zero => exact Iter.zero header
  | succ n ih =>
      have step : R header header := by
        rw [back] at body
        exact body
      exact Iter.succ step ih

theorem loop_invariant_iterated (R : CState → CState → Prop)
    (preserves : ∀ x y, R x y → Invariant (toBase x) → Invariant (toBase y))
    (inv : Invariant (toBase header)) (it : Iter R n header t) : Invariant (toBase t) := by
  have general : ∀ {k x y}, Iter R k x y → Invariant (toBase x) → Invariant (toBase y) := by
    intro k x y path
    induction path with
    | zero => exact fun h => h
    | succ step _ ih => exact fun h => ih (preserves _ _ step h)
  exact general it inv

/-- After any number of iterations the cleanup plan of the header still empties the state. -/
theorem loop_exit_cleanup (R : CState → CState → Prop) (header e : CState)
    (back : Backedge header e) (body : R header e)
    (f : FiniteSupport (toBase header)) (n : Nat) :
    Iter R n header header ∧ Reach (toBase header) empty :=
  ⟨loop_header_fixed R header e back body n, cleanup_reaches_empty f⟩

#print axioms toBase_loans_equal
#print axioms join_invariant
#print axioms join_shape
#print axioms join_loans
#print axioms join_plan_applies
#print axioms join_finite
#print axioms join_refl
#print axioms backedge_covers
#print axioms covers_backedge
#print axioms loop_header_fixed
#print axioms loop_invariant_iterated
#print axioms loop_exit_cleanup

end OwnerLoans.Control
