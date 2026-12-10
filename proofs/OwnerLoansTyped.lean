import Std

/-!
Handle tokens and returned-loan views over the heap owner/loan calculus. This file proves
statements about `Step`, not the Rust compiler or native memory. See
docs/spec/owner-loans-proof.md. Identifiers range over Nat; payload values, numeric reference
counts and reborrows are outside this ownership-obligation abstraction.
-/
namespace OwnerLoans.Typed

inductive Kind where
  | heap | strong | weak
  deriving DecidableEq

structure Owner where
  kind : Kind
  id : Nat
  deriving DecidableEq

structure Loan where
  target : Nat
  exclusive : Bool
  viewBacked : Bool
  deriving DecidableEq

/-- Owners and views live in separate partial maps; `disjoint` gives each place one occupant. -/
structure State where
  owners : Nat → Option Owner
  views : Nat → Option Nat
  loans : Nat → Option Loan

def empty : State := ⟨fun _ => none, fun _ => none, fun _ => none⟩

def setOwner (s : State) (p : Nat) (v : Option Owner) : State :=
  ⟨fun q => if q = p then v else s.owners q, s.views, s.loans⟩

def setView (s : State) (p : Nat) (v : Option Nat) : State :=
  ⟨s.owners, fun q => if q = p then v else s.views q, s.loans⟩

def setLoan (s : State) (l : Nat) (v : Option Loan) : State :=
  ⟨s.owners, s.views, fun i => if i = l then v else s.loans i⟩

@[simp] theorem setLoan_views (s : State) (l v) : (setLoan s l v).views = s.views := rfl
@[simp] theorem setLoan_owners (s : State) (l v) : (setLoan s l v).owners = s.owners := rfl
@[simp] theorem setView_owners (s : State) (p v) : (setView s p v).owners = s.owners := rfl
@[simp] theorem setView_loans (s : State) (p v) : (setView s p v).loans = s.loans := rfl
@[simp] theorem setOwner_views (s : State) (p v) : (setOwner s p v).views = s.views := rfl
@[simp] theorem setOwner_loans (s : State) (p v) : (setOwner s p v).loans = s.loans := rfl

def NoLoan (s : State) (a : Nat) : Prop :=
  ∀ i k, s.loans i = some k → k.target ≠ a

def NoExclusive (s : State) (a : Nat) : Prop :=
  ∀ i k, s.loans i = some k → k.target = a → k.exclusive = false

def Fresh (s : State) (a : Nat) : Prop :=
  ∀ p o, s.owners p = some o → o.id ≠ a

/-- Compatibility admits only shared/shared overlap at one target. -/
def Compatible (s : State) (a : Nat) (e : Bool) : Prop :=
  ∀ i k, s.loans i = some k → k.target = a →
    e = false ∧ k.exclusive = false

structure Invariant (s : State) : Prop where
  unique : ∀ p q o o', s.owners p = some o → s.owners q = some o' → o.id = o'.id → p = q
  live : ∀ i k, s.loans i = some k → ∃ p o, s.owners p = some o ∧ o.id = k.target
  separate : ∀ i j k v, s.loans i = some k → s.loans j = some v →
    k.target = v.target → k.exclusive = true → i = j
  viewLoan : ∀ p l, s.views p = some l → ∃ k, s.loans l = some k ∧ k.viewBacked = true
  loanView : ∀ l k, s.loans l = some k → k.viewBacked = true → ∃ p, s.views p = some l
  viewUnique : ∀ p q l, s.views p = some l → s.views q = some l → p = q
  disjoint : ∀ p o, s.owners p = some o → s.views p = none

/-- Counting operations read a token: strong to strong, strong to weak, weak to weak. -/
inductive Count : Kind → Kind → Prop where
  | retain : Count .strong .strong
  | downgrade : Count .strong .weak
  | weakRetain : Count .weak .weak

/-- Operational guards are pre-state facts, never a post-state invariant. -/
inductive Step : State → State → Prop where
  | allocate (s p a) : s.owners p = none → s.views p = none → Fresh s a →
      Step s (setOwner s p (some ⟨.heap, a⟩))
  | weakEmpty (s p a) : s.owners p = none → s.views p = none → Fresh s a →
      Step s (setOwner s p (some ⟨.weak, a⟩))
  | move (s p q o) : s.owners p = some o → s.owners q = none → s.views q = none →
      NoLoan s o.id → Step s (setOwner (setOwner s p none) q (some o))
  | read (s p o) : s.owners p = some o → NoExclusive s o.id → Step s s
  | write (s p o) : s.owners p = some o → NoLoan s o.id → Step s s
  | viewRead (s p l k) : s.views p = some l → s.loans l = some k → Step s s
  | viewWrite (s p l k) : s.views p = some l → s.loans l = some k →
      k.exclusive = true → Step s s
  | drop (s p o) : s.owners p = some o → NoLoan s o.id → Step s (setOwner s p none)
  | handleDrop (s p o) : s.owners p = some o → o.kind ≠ .heap → NoLoan s o.id →
      Step s (setOwner s p none)
  | borrow (s p l o e) : s.owners p = some o → s.loans l = none →
      Compatible s o.id e → Step s (setLoan s l (some ⟨o.id, e, false⟩))
  | loanRead (s l k) : s.loans l = some k → Step s s
  | loanWrite (s l a v) : s.loans l = some ⟨a, true, v⟩ → Step s s
  | endLoan (s l k) : s.loans l = some k → k.viewBacked = false →
      Step s (setLoan s l none)
  | strongNew (s p q a b) : s.owners p = some ⟨.heap, a⟩ → s.owners q = none →
      s.views q = none → NoLoan s a → Fresh (setOwner s p none) b →
      Step s (setOwner (setOwner s p none) q (some ⟨.strong, b⟩))
  | countOwned (s p q a b x y) : Count x y → s.owners p = some ⟨x, a⟩ →
      NoExclusive s a → s.owners q = none → s.views q = none → Fresh s b →
      Step s (setOwner s q (some ⟨y, b⟩))
  | countViewed (s p r q l a b x y) : Count x y → s.views p = some l →
      s.loans l = some ⟨a, false, true⟩ → s.owners r = some ⟨x, a⟩ →
      s.owners q = none → s.views q = none → Fresh s b →
      Step s (setOwner s q (some ⟨y, b⟩))
  | viewBorrow (s p q l o e) : s.owners p = some o → s.owners q = none →
      s.views q = none → s.loans l = none → Compatible s o.id e →
      Step s (setView (setLoan s l (some ⟨o.id, e, true⟩)) q (some l))
  | viewMove (s p q l a e e') : s.views p = some l → s.views q = none →
      s.owners q = none → s.loans l = some ⟨a, e, true⟩ → (e' = true → e = true) →
      Step s (setView (setView (setLoan s l (some ⟨a, e', true⟩)) p none) q (some l))
  | viewEnd (s p l k) : s.views p = some l → s.loans l = some k →
      Step s (setView (setLoan s l none) p none)

theorem empty_invariant : Invariant empty := by
  constructor <;> simp [empty]


theorem clear_owner_preserves (h : Invariant s) (hp : s.owners p = some o)
    (hn : NoLoan s o.id) : Invariant (setOwner s p none) := by
  constructor
  · intro x y u w hx hy e
    by_cases ex : x = p
    · simp [setOwner, ex] at hx
    by_cases ey : y = p
    · simp [setOwner, ey] at hy
    exact h.unique x y u w (by simpa [setOwner, ex] using hx)
      (by simpa [setOwner, ey] using hy) e
  · intro i k hk
    obtain ⟨q, u, hq, hid⟩ := h.live i k hk
    have ne : q ≠ p := by
      intro eq
      subst q
      have same : u = o := Option.some.inj (hq.symm.trans hp)
      subst u
      exact hn i k hk hid.symm
    exact ⟨q, u, by simpa [setOwner, ne] using hq, hid⟩
  · exact h.separate
  · exact h.viewLoan
  · exact h.loanView
  · exact h.viewUnique
  · intro x u hx
    by_cases ex : x = p
    · simp [setOwner, ex] at hx
    exact h.disjoint x u (by simpa [setOwner, ex] using hx)

theorem insert_owner_preserves (h : Invariant s) (hf : Fresh s a)
    (vacant : s.owners p = none) (noView : s.views p = none) :
    Invariant (setOwner s p (some ⟨k, a⟩)) := by
  constructor
  · intro x y u w hx hy e
    by_cases ex : x = p
    · subst x
      have hu : (⟨k, a⟩ : Owner) = u := by simpa [setOwner] using hx
      subst u
      by_cases ey : y = p
      · exact ey.symm
      have hy' : s.owners y = some w := by simpa [setOwner, ey] using hy
      exact False.elim (hf y w hy' e.symm)
    by_cases ey : y = p
    · subst y
      have hw : (⟨k, a⟩ : Owner) = w := by simpa [setOwner] using hy
      subst w
      have hx' : s.owners x = some u := by simpa [setOwner, ex] using hx
      exact False.elim (hf x u hx' e)
    exact h.unique x y u w (by simpa [setOwner, ex] using hx)
      (by simpa [setOwner, ey] using hy) e
  · intro i kk hk
    obtain ⟨q, u, hq, hid⟩ := h.live i kk hk
    have ne : q ≠ p := by
      intro eq
      subst q
      simp [vacant] at hq
    exact ⟨q, u, by simpa [setOwner, ne] using hq, hid⟩
  · exact h.separate
  · exact h.viewLoan
  · exact h.loanView
  · exact h.viewUnique
  · intro x u hx
    by_cases ex : x = p
    · subst x
      exact noView
    exact h.disjoint x u (by simpa [setOwner, ex] using hx)

theorem insert_plain_loan_preserves (h : Invariant s) (owner : s.owners p = some o)
    (vacant : s.loans l = none) (guard : Compatible s o.id e) :
    Invariant (setLoan s l (some ⟨o.id, e, false⟩)) := by
  constructor
  · exact h.unique
  · intro i k hk
    by_cases eq : i = l
    · have ke : (⟨o.id, e, false⟩ : Loan) = k := by simpa [setLoan, eq] using hk
      subst k
      exact ⟨p, o, owner, rfl⟩
    exact h.live i k (by simpa [setLoan, eq] using hk)
  · intro i j k v hk hv ha he
    by_cases ei : i = l
    · by_cases ej : j = l
      · exact ei.trans ej.symm
      have ke : (⟨o.id, e, false⟩ : Loan) = k := by simpa [setLoan, ei] using hk
      subst k
      have old : s.loans j = some v := by simpa [setLoan, ej] using hv
      have conflict := (guard j v old ha.symm).1
      simp [conflict] at he
    by_cases ej : j = l
    · have ve : (⟨o.id, e, false⟩ : Loan) = v := by simpa [setLoan, ej] using hv
      subst v
      have old : s.loans i = some k := by simpa [setLoan, ei] using hk
      have conflict := (guard i k old ha).2
      simp [conflict] at he
    exact h.separate i j k v (by simpa [setLoan, ei] using hk)
      (by simpa [setLoan, ej] using hv) ha he
  · intro x m hx
    obtain ⟨k, hk, hb⟩ := h.viewLoan x m hx
    have ne : m ≠ l := by
      intro eq
      subst m
      simp [vacant] at hk
    exact ⟨k, by simpa [setLoan, ne] using hk, hb⟩
  · intro i k hk hb
    by_cases eq : i = l
    · have ke : (⟨o.id, e, false⟩ : Loan) = k := by simpa [setLoan, eq] using hk
      subst k
      simp at hb
    exact h.loanView i k (by simpa [setLoan, eq] using hk) hb
  · exact h.viewUnique
  · exact h.disjoint

theorem clear_plain_loan_preserves (h : Invariant s) (hl : s.loans l = some k)
    (hb : k.viewBacked = false) : Invariant (setLoan s l none) := by
  constructor
  · exact h.unique
  · intro i kk hk
    by_cases eq : i = l
    · simp [setLoan, eq] at hk
    exact h.live i kk (by simpa [setLoan, eq] using hk)
  · intro i j kk v hk hv ha he
    by_cases ei : i = l
    · simp [setLoan, ei] at hk
    by_cases ej : j = l
    · simp [setLoan, ej] at hv
    exact h.separate i j kk v (by simpa [setLoan, ei] using hk)
      (by simpa [setLoan, ej] using hv) ha he
  · intro x m hx
    obtain ⟨kk, hk, hbb⟩ := h.viewLoan x m hx
    have ne : m ≠ l := by
      intro eq
      subst m
      have same : kk = k := Option.some.inj (hk.symm.trans hl)
      subst kk
      simp [hb] at hbb
    exact ⟨kk, by simpa [setLoan, ne] using hk, hbb⟩
  · intro i kk hk hbb
    by_cases eq : i = l
    · simp [setLoan, eq] at hk
    exact h.loanView i kk (by simpa [setLoan, eq] using hk) hbb
  · exact h.viewUnique
  · exact h.disjoint

theorem insert_view_preserves (h : Invariant s) (owner : s.owners p = some o)
    (noOwner : s.owners q = none) (noView : s.views q = none)
    (vacant : s.loans l = none) (guard : Compatible s o.id e) :
    Invariant (setView (setLoan s l (some ⟨o.id, e, true⟩)) q (some l)) := by
  have base := insert_plain_loan_preserves h owner vacant guard
  constructor
  · exact h.unique
  · intro i k hk
    by_cases eq : i = l
    · have ke : (⟨o.id, e, true⟩ : Loan) = k := by simpa [setView, setLoan, eq] using hk
      subst k
      exact ⟨p, o, owner, rfl⟩
    exact h.live i k (by simpa [setView, setLoan, eq] using hk)
  · intro i j k v hk hv ha he
    by_cases ei : i = l
    · by_cases ej : j = l
      · exact ei.trans ej.symm
      have ke : (⟨o.id, e, true⟩ : Loan) = k := by simpa [setView, setLoan, ei] using hk
      subst k
      have old : s.loans j = some v := by simpa [setView, setLoan, ej] using hv
      have conflict := (guard j v old ha.symm).1
      simp [conflict] at he
    by_cases ej : j = l
    · have ve : (⟨o.id, e, true⟩ : Loan) = v := by simpa [setView, setLoan, ej] using hv
      subst v
      have old : s.loans i = some k := by simpa [setView, setLoan, ei] using hk
      have conflict := (guard i k old ha).2
      simp [conflict] at he
    exact h.separate i j k v (by simpa [setView, setLoan, ei] using hk)
      (by simpa [setView, setLoan, ej] using hv) ha he
  · intro x m hx
    by_cases ex : x = q
    · have ml : l = m := by simpa [setView, ex] using hx
      subst m
      exact ⟨⟨o.id, e, true⟩, by simp [setView, setLoan], rfl⟩
    have old : s.views x = some m := by simpa [setView, ex] using hx
    obtain ⟨k, hk, hb⟩ := h.viewLoan x m old
    have ne : m ≠ l := by
      intro eq
      subst m
      simp [vacant] at hk
    exact ⟨k, by simpa [setView, setLoan, ne] using hk, hb⟩
  · intro i k hk hb
    by_cases eq : i = l
    · exact ⟨q, by simp [setView, eq]⟩
    have old := h.loanView i k (by simpa [setView, setLoan, eq] using hk) hb
    obtain ⟨x, hx⟩ := old
    have ne : x ≠ q := by
      intro eq2
      subst x
      simp [noView] at hx
    exact ⟨x, by simpa [setView, ne] using hx⟩
  · intro x y m hx hy
    by_cases ex : x = q
    · by_cases ey : y = q
      · exact ex.trans ey.symm
      have ml : l = m := by simpa [setView, ex] using hx
      subst m
      have old : s.views y = some l := by simpa [setView, ey] using hy
      obtain ⟨k, hk, _⟩ := h.viewLoan y l old
      simp [vacant] at hk
    by_cases ey : y = q
    · have ml : l = m := by simpa [setView, ey] using hy
      subst m
      have old : s.views x = some l := by simpa [setView, ex] using hx
      obtain ⟨k, hk, _⟩ := h.viewLoan x l old
      simp [vacant] at hk
    exact h.viewUnique x y m (by simpa [setView, ex] using hx) (by simpa [setView, ey] using hy)
  · intro x u hx
    by_cases ex : x = q
    · subst x
      simp [noOwner] at hx
    simpa [setView, ex] using h.disjoint x u (by simpa [setView, setLoan] using hx)

theorem end_view_preserves (h : Invariant s) (hp : s.views p = some l) :
    Invariant (setView (setLoan s l none) p none) := by
  constructor
  · exact h.unique
  · intro i k hk
    by_cases eq : i = l
    · simp [setView, setLoan, eq] at hk
    exact h.live i k (by simpa [setView, setLoan, eq] using hk)
  · intro i j k v hk hv ha he
    by_cases ei : i = l
    · simp [setView, setLoan, ei] at hk
    by_cases ej : j = l
    · simp [setView, setLoan, ej] at hv
    exact h.separate i j k v (by simpa [setView, setLoan, ei] using hk)
      (by simpa [setView, setLoan, ej] using hv) ha he
  · intro x m hx
    by_cases ex : x = p
    · simp [setView, ex] at hx
    have old : s.views x = some m := by simpa [setView, ex] using hx
    have ne : m ≠ l := by
      intro eq
      subst m
      exact ex (h.viewUnique x p l old hp)
    obtain ⟨k, hk, hb⟩ := h.viewLoan x m old
    exact ⟨k, by simpa [setView, setLoan, ne] using hk, hb⟩
  · intro i k hk hb
    by_cases eq : i = l
    · simp [setView, setLoan, eq] at hk
    obtain ⟨x, hx⟩ := h.loanView i k (by simpa [setView, setLoan, eq] using hk) hb
    have ne : x ≠ p := by
      intro eq2
      subst x
      have : l = i := Option.some.inj (hp.symm.trans hx)
      exact eq this.symm
    exact ⟨x, by simpa [setView, ne] using hx⟩
  · intro x y m hx hy
    by_cases ex : x = p
    · simp [setView, ex] at hx
    by_cases ey : y = p
    · simp [setView, ey] at hy
    exact h.viewUnique x y m (by simpa [setView, ex] using hx) (by simpa [setView, ey] using hy)
  · intro x u hx
    by_cases ex : x = p
    · simp [setView, ex]
    simpa [setView, ex] using h.disjoint x u (by simpa [setView, setLoan] using hx)

theorem move_view_preserves (h : Invariant s) (hp : s.views p = some l)
    (hq : s.views q = none) (hqo : s.owners q = none)
    (hl : s.loans l = some ⟨a, e, true⟩) (weaker : e' = true → e = true) :
    Invariant (setView (setView (setLoan s l (some ⟨a, e', true⟩)) p none) q (some l)) := by
  have pq : p ≠ q := by
    intro eq
    subst q
    simp [hp] at hq
  have vm : ∀ x, (setView (setView (setLoan s l (some ⟨a, e', true⟩)) p none) q (some l)).views x =
      if x = q then some l else if x = p then none else s.views x := by
    intro x
    by_cases ex : x = q <;> by_cases exp : x = p <;> simp [setView, ex, exp]
  have old : ∀ x m, x ≠ q →
      (setView (setView (setLoan s l (some ⟨a, e', true⟩)) p none) q (some l)).views x = some m →
      x ≠ p ∧ s.views x = some m := by
    intro x m ex hx
    rw [vm x] at hx
    by_cases exp : x = p
    · simp [exp] at hx
      exact absurd hx.1 pq
    · simp [ex, exp] at hx
      exact ⟨exp, hx⟩
  constructor
  · exact h.unique
  · intro i k hk
    by_cases eq : i = l
    · have ke : (⟨a, e', true⟩ : Loan) = k := by simpa [setView, setLoan, eq] using hk
      subst k
      obtain ⟨x, u, hx, hid⟩ := h.live l ⟨a, e, true⟩ hl
      exact ⟨x, u, hx, hid⟩
    exact h.live i k (by simpa [setView, setLoan, eq] using hk)
  · intro i j k v hk hv ha he
    by_cases ei : i = l
    · have ke : (⟨a, e', true⟩ : Loan) = k := by simpa [setView, setLoan, ei] using hk
      subst k
      by_cases ej : j = l
      · exact ei.trans ej.symm
      have oldj : s.loans j = some v := by simpa [setView, setLoan, ej] using hv
      exact ei.trans (h.separate l j ⟨a, e, true⟩ v hl oldj ha (weaker he))
    by_cases ej : j = l
    · have ve : (⟨a, e', true⟩ : Loan) = v := by simpa [setView, setLoan, ej] using hv
      subst v
      have oldi : s.loans i = some k := by simpa [setView, setLoan, ei] using hk
      exact (h.separate i l k ⟨a, e, true⟩ oldi hl ha he).trans ej.symm
    exact h.separate i j k v (by simpa [setView, setLoan, ei] using hk)
      (by simpa [setView, setLoan, ej] using hv) ha he
  · intro x m hx
    by_cases ex : x = q
    · rw [vm x] at hx
      simp [ex] at hx
      subst m
      exact ⟨⟨a, e', true⟩, by simp [setLoan], rfl⟩
    obtain ⟨_, oldx⟩ := old x m ex hx
    obtain ⟨k, hk, hb⟩ := h.viewLoan x m oldx
    by_cases eq : m = l
    · subst m
      exact ⟨⟨a, e', true⟩, by simp [setLoan], rfl⟩
    exact ⟨k, by simpa [setLoan, eq] using hk, hb⟩
  · intro i k hk hb
    by_cases eq : i = l
    · exact ⟨q, by rw [vm q]; simp [eq]⟩
    obtain ⟨x, hx⟩ := h.loanView i k (by simpa [setLoan, eq] using hk) hb
    have nep : x ≠ p := by
      intro eq2
      subst x
      have : l = i := Option.some.inj (hp.symm.trans hx)
      exact eq this.symm
    have neq : x ≠ q := by
      intro eq2
      subst x
      simp [hq] at hx
    exact ⟨x, by rw [vm x]; simp [nep, neq, hx]⟩
  · intro x y m hx hy
    by_cases ex : x = q
    · by_cases ey : y = q
      · exact ex.trans ey.symm
      rw [vm x] at hx
      simp [ex] at hx
      subst m
      obtain ⟨eyp, oldy⟩ := old y l ey hy
      exact False.elim (eyp (h.viewUnique y p l oldy hp))
    by_cases ey : y = q
    · rw [vm y] at hy
      simp [ey] at hy
      subst m
      obtain ⟨exp, oldx⟩ := old x l ex hx
      exact False.elim (exp (h.viewUnique x p l oldx hp))
    obtain ⟨_, ox⟩ := old x m ex hx
    obtain ⟨_, oy⟩ := old y m ey hy
    exact h.viewUnique x y m ox oy
  · intro x u hx
    by_cases ex : x = q
    · subst x
      simp [hqo] at hx
    by_cases exp : x = p
    · subst x
      rw [vm p]
      simp [ex]
    rw [vm x]
    simp [ex, exp, h.disjoint x u hx]

theorem preservation (h : Invariant s) (step : Step s t) : Invariant t := by
  cases step with
  | allocate p a vacant noView fresh =>
      exact insert_owner_preserves h fresh vacant noView
  | weakEmpty p a vacant noView fresh =>
      exact insert_owner_preserves h fresh vacant noView
  | move p q o owner vacant noView noLoans =>
      have pq : p ≠ q := by
        intro eq
        subst q
        simp [vacant] at owner
      have fresh : Fresh (setOwner s p none) o.id := by
        intro x u hx
        by_cases eq : x = p
        · simp [setOwner, eq] at hx
        have old : s.owners x = some u := by simpa [setOwner, eq] using hx
        intro ide
        exact eq (h.unique x p u o old owner ide)
      exact insert_owner_preserves (clear_owner_preserves h owner noLoans) fresh
        (by simpa [setOwner, Ne.symm pq] using vacant) (by simpa using noView)
  | read => exact h
  | write => exact h
  | viewRead => exact h
  | viewWrite => exact h
  | drop p o owner noLoans => exact clear_owner_preserves h owner noLoans
  | handleDrop p o owner _ noLoans => exact clear_owner_preserves h owner noLoans
  | borrow p l o e owner vacant guard =>
      exact insert_plain_loan_preserves h owner vacant guard
  | loanRead => exact h
  | loanWrite => exact h
  | endLoan l k hl hb => exact clear_plain_loan_preserves h hl hb
  | strongNew p q a b owner vacant noView noLoans fresh =>
      have pq : p ≠ q := by
        intro eq
        subst q
        simp [vacant] at owner
      exact insert_owner_preserves (clear_owner_preserves h owner noLoans) fresh
        (by simpa [setOwner, Ne.symm pq] using vacant) (by simpa using noView)
  | countOwned p q a b x y _ owner _ vacant noView fresh =>
      exact insert_owner_preserves h fresh vacant noView
  | countViewed p r q l a b x y _ _ _ _ vacant noView fresh =>
      exact insert_owner_preserves h fresh vacant noView
  | viewBorrow p q l o e owner noOwner noView vacant guard =>
      exact insert_view_preserves h owner noOwner noView vacant guard
  | viewMove p q l a e e' hp hq hqo hl weaker =>
      exact move_view_preserves h hp hq hqo hl weaker
  | viewEnd p l k hp _ => exact end_view_preserves h hp

/-- Finite support has no numeric ceiling and need not be a minimal support. -/
def FiniteSupport (s : State) : Prop :=
  ∃ ps vs ls : List Nat,
    (∀ p, s.owners p ≠ none → p ∈ ps) ∧
    (∀ p, s.views p ≠ none → p ∈ vs) ∧
    (∀ l, s.loans l ≠ none → l ∈ ls)

theorem empty_finite : FiniteSupport empty := by
  exact ⟨[], [], [], by simp [empty], by simp [empty], by simp [empty]⟩

theorem set_owner_finite (h : FiniteSupport s) : FiniteSupport (setOwner s p v) := by
  obtain ⟨ps, vs, ls, hp, hv, hl⟩ := h
  refine ⟨p :: ps, vs, ls, ?_, hv, hl⟩
  intro q hq
  by_cases eq : q = p
  · simp [eq]
  exact List.mem_cons_of_mem p (hp q (by simpa [setOwner, eq] using hq))

theorem set_view_finite (h : FiniteSupport s) : FiniteSupport (setView s p v) := by
  obtain ⟨ps, vs, ls, hp, hv, hl⟩ := h
  refine ⟨ps, p :: vs, ls, hp, ?_, hl⟩
  intro q hq
  by_cases eq : q = p
  · simp [eq]
  exact List.mem_cons_of_mem p (hv q (by simpa [setView, eq] using hq))

theorem set_loan_finite (h : FiniteSupport s) : FiniteSupport (setLoan s l v) := by
  obtain ⟨ps, vs, ls, hp, hv, hl⟩ := h
  refine ⟨ps, vs, l :: ls, hp, hv, ?_⟩
  intro i hi
  by_cases eq : i = l
  · simp [eq]
  exact List.mem_cons_of_mem l (hl i (by simpa [setLoan, eq] using hi))

theorem finite_preservation (h : FiniteSupport s) (step : Step s t) : FiniteSupport t := by
  cases step with
  | allocate => exact set_owner_finite h
  | weakEmpty => exact set_owner_finite h
  | move => exact set_owner_finite (set_owner_finite h)
  | read => exact h
  | write => exact h
  | viewRead => exact h
  | viewWrite => exact h
  | drop => exact set_owner_finite h
  | handleDrop => exact set_owner_finite h
  | borrow => exact set_loan_finite h
  | loanRead => exact h
  | loanWrite => exact h
  | endLoan => exact set_loan_finite h
  | strongNew => exact set_owner_finite (set_owner_finite h)
  | countOwned => exact set_owner_finite h
  | countViewed => exact set_owner_finite h
  | viewBorrow => exact set_view_finite (set_loan_finite h)
  | viewMove => exact set_view_finite (set_view_finite (set_loan_finite h))
  | viewEnd => exact set_view_finite (set_loan_finite h)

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

theorem end_view_reachable (h : Invariant s) (hp : s.views p = some l) :
    ∃ t, Step s t ∧ t = setView (setLoan s l none) p none := by
  obtain ⟨k, hk, _⟩ := h.viewLoan p l hp
  exact ⟨_, Step.viewEnd s p l k hp hk, rfl⟩

/-- End every supported view; plain loans and owners are untouched. -/
theorem views_cleanup (ps : List Nat) :
    ∀ (s : State), Invariant s → (∀ p, s.views p ≠ none → p ∈ ps) →
    ∃ t, Reach s t ∧ Invariant t ∧ t.owners = s.owners ∧ (∀ p, t.views p = none) ∧
      (∀ i, t.loans i ≠ none → s.loans i ≠ none) := by
  induction ps with
  | nil =>
      intro s h support
      refine ⟨s, Reach.refl _, h, rfl, ?_, fun i hi => hi⟩
      intro p
      by_cases eq : s.views p = none
      · exact eq
      have impossible := support p eq
      simp at impossible
  | cons p ps ih =>
      intro s h support
      cases hv : s.views p with
      | none =>
          have tailSupport : ∀ q, s.views q ≠ none → q ∈ ps := by
            intro q hq
            have mem := support q hq
            have ne : q ≠ p := by
              intro eq
              subst q
              exact hq hv
            simpa [ne] using mem
          exact ih s h tailSupport
      | some l =>
          obtain ⟨k, hk, hb⟩ := h.viewLoan p l hv
          have step := Step.viewEnd s p l k hv hk
          have inv := preservation h step
          have tailSupport : ∀ q, (setView (setLoan s l none) p none).views q ≠ none → q ∈ ps := by
            intro q hq
            have ne : q ≠ p := by
              intro eq
              simp [setView, eq] at hq
            have old : s.views q ≠ none := by simpa [setView, ne] using hq
            have mem := support q old
            simpa [ne] using mem
          obtain ⟨t, rt, invt, owners, noViews, loanSub⟩ := ih _ inv tailSupport
          refine ⟨t, Reach.cons step rt, invt, owners, noViews, ?_⟩
          intro i hi
          have := loanSub i hi
          by_cases eq : i = l
          · simp [setLoan, eq] at this
          · simpa [setLoan, eq] using this

theorem plain_loans_cleanup (ls : List Nat) :
    ∀ (s : State), Invariant s → (∀ p, s.views p = none) →
    (∀ i, s.loans i ≠ none → i ∈ ls) →
    ∃ t, Reach s t ∧ t.owners = s.owners ∧ t.views = s.views ∧ ∀ i, t.loans i = none := by
  induction ls with
  | nil =>
      intro s h noViews support
      refine ⟨s, Reach.refl _, rfl, rfl, ?_⟩
      intro i
      by_cases eq : s.loans i = none
      · exact eq
      have impossible := support i eq
      simp at impossible
  | cons l ls ih =>
      intro s h noViews support
      cases hk : s.loans l with
      | none =>
          have tailSupport : ∀ i, s.loans i ≠ none → i ∈ ls := by
            intro i hi
            have mem := support i hi
            have ne : i ≠ l := by
              intro eq
              subst i
              exact hi hk
            simpa [ne] using mem
          exact ih s h noViews tailSupport
      | some k =>
          have plain : k.viewBacked = false := by
            cases hb : k.viewBacked with
            | false => rfl
            | true =>
                obtain ⟨p, hp⟩ := h.loanView l k hk hb
                simp [noViews p] at hp
          have step := Step.endLoan s l k hk plain
          have inv := preservation h step
          have tailSupport : ∀ i, (setLoan s l none).loans i ≠ none → i ∈ ls := by
            intro i hi
            have ne : i ≠ l := by
              intro eq
              simp [setLoan, eq] at hi
            have old : s.loans i ≠ none := by simpa [setLoan, ne] using hi
            have mem := support i old
            simpa [ne] using mem
          obtain ⟨t, rt, owners, views, noLoans⟩ :=
            ih (setLoan s l none) inv (by simpa using noViews) tailSupport
          exact ⟨t, Reach.cons step rt, owners, views, noLoans⟩

theorem owners_cleanup (ps : List Nat) :
    ∀ (s : State), (∀ p, s.views p = none) → (∀ i, s.loans i = none) →
    (∀ p, s.owners p ≠ none → p ∈ ps) → Reach s empty := by
  induction ps with
  | nil =>
      intro s noViews noLoans support
      have noOwners : ∀ p, s.owners p = none := by
        intro p
        by_cases eq : s.owners p = none
        · exact eq
        have impossible := support p eq
        simp at impossible
      have same : s = empty := by
        have ownersEq : s.owners = empty.owners := funext noOwners
        have viewsEq : s.views = empty.views := funext noViews
        have loansEq : s.loans = empty.loans := funext noLoans
        cases s
        simp_all [empty]
      rw [same]
      exact Reach.refl _
  | cons p ps ih =>
      intro s noViews noLoans support
      cases eq : s.owners p with
      | none =>
          have tailSupport : ∀ q, s.owners q ≠ none → q ∈ ps := by
            intro q hq
            have mem := support q hq
            have ne : q ≠ p := by
              intro e2
              subst q
              exact hq eq
            simpa [ne] using mem
          exact ih s noViews noLoans tailSupport
      | some o =>
          have guard : NoLoan s o.id := by
            intro i k hk
            simp [noLoans i] at hk
          have step := Step.drop s p o eq guard
          have tailSupport : ∀ q, (setOwner s p none).owners q ≠ none → q ∈ ps := by
            intro q hq
            have ne : q ≠ p := by
              intro e2
              simp [setOwner, e2] at hq
            have old : s.owners q ≠ none := by simpa [setOwner, ne] using hq
            have mem := support q old
            simpa [ne] using mem
          exact Reach.cons step (ih (setOwner s p none) (by simpa using noViews)
            (by simpa using noLoans) tailSupport)

/-- End every view, then every loan, then drop every owner. -/
theorem cleanup_reaches_empty (h : Invariant s) (finite : FiniteSupport s) : Reach s empty := by
  obtain ⟨ps, vs, ls, hp, hv, hl⟩ := finite
  obtain ⟨t, rt, inv, owners, noViews, loanSub⟩ := views_cleanup vs s h hv
  have support : ∀ i, t.loans i ≠ none → i ∈ ls := fun i hi => hl i (loanSub i hi)
  obtain ⟨u, ru, owners2, views2, noLoans⟩ := plain_loans_cleanup ls t inv noViews support
  have ownerSupport : ∀ p, u.owners p ≠ none → p ∈ ps := by
    intro p hpn
    exact hp p (by simpa [owners2, owners] using hpn)
  exact reach_trans rt (reach_trans ru
    (owners_cleanup ps u (by simpa [views2] using noViews) noLoans ownerSupport))

/-- Progress is an enabled cleanup step, not termination of arbitrary programs. -/
theorem cleanup_progress (h : Invariant s) (nonempty : s ≠ empty) : ∃ t, Step s t := by
  classical
  by_cases viewed : ∃ p l, s.views p = some l
  · obtain ⟨p, l, hp⟩ := viewed
    obtain ⟨k, hk, _⟩ := h.viewLoan p l hp
    exact ⟨_, Step.viewEnd s p l k hp hk⟩
  have noViews : ∀ p, s.views p = none := by
    intro p
    cases eq : s.views p with
    | none => rfl
    | some l => exact False.elim (viewed ⟨p, l, eq⟩)
  by_cases active : ∃ l k, s.loans l = some k
  · obtain ⟨l, k, hk⟩ := active
    have plain : k.viewBacked = false := by
      cases hb : k.viewBacked with
      | false => rfl
      | true =>
          obtain ⟨p, hp⟩ := h.loanView l k hk hb
          simp [noViews p] at hp
    exact ⟨_, Step.endLoan s l k hk plain⟩
  have noLoans : ∀ i, s.loans i = none := by
    intro i
    cases eq : s.loans i with
    | none => rfl
    | some k => exact False.elim (active ⟨i, k, eq⟩)
  by_cases owned : ∃ p o, s.owners p = some o
  · obtain ⟨p, o, hp⟩ := owned
    have guard : NoLoan s o.id := by
      intro i k hk
      simp [noLoans i] at hk
    exact ⟨_, Step.drop s p o hp guard⟩
  have noOwners : ∀ p, s.owners p = none := by
    intro p
    cases eq : s.owners p with
    | none => rfl
    | some o => exact False.elim (owned ⟨p, o, eq⟩)
  apply False.elim
  apply nonempty
  have ownersEq : s.owners = empty.owners := funext noOwners
  have viewsEq : s.views = empty.views := funext noViews
  have loansEq : s.loans = empty.loans := funext noLoans
  cases s
  simp_all [empty]

theorem reachable_cleanup (r : Reach empty s) : Reach s empty :=
  cleanup_reaches_empty (reachable_invariant r) (reachable_finite r)

-- Explicit projections name the safety claims independently.
theorem unique_live_owners (h : Invariant s) :
    ∀ p q o o', s.owners p = some o → s.owners q = some o' → o.id = o'.id → p = q := h.unique

theorem live_owner_for_every_loan (h : Invariant s) :
    ∀ i k, s.loans i = some k → ∃ p o, s.owners p = some o ∧ o.id = k.target := h.live

theorem exclusive_shared_separation (h : Invariant s) :
    ∀ i j k v, s.loans i = some k → s.loans j = some v →
      k.target = v.target → k.exclusive = true → i = j := h.separate

theorem view_loan_agreement (h : Invariant s) :
    (∀ p l, s.views p = some l → ∃ k, s.loans l = some k ∧ k.viewBacked = true) ∧
    (∀ l k, s.loans l = some k → k.viewBacked = true → ∃ p, s.views p = some l) ∧
    (∀ p q l, s.views p = some l → s.views q = some l → p = q) :=
  ⟨h.viewLoan, h.loanView, h.viewUnique⟩

theorem one_occupant_per_place (h : Invariant s) :
    ∀ p o, s.owners p = some o → s.views p = none := h.disjoint

#print axioms empty_invariant
#print axioms clear_owner_preserves
#print axioms insert_owner_preserves
#print axioms insert_plain_loan_preserves
#print axioms clear_plain_loan_preserves
#print axioms insert_view_preserves
#print axioms end_view_preserves
#print axioms move_view_preserves
#print axioms preservation
#print axioms empty_finite
#print axioms set_owner_finite
#print axioms set_view_finite
#print axioms set_loan_finite
#print axioms finite_preservation
#print axioms reach_trans
#print axioms reachable_invariant
#print axioms reachable_finite
#print axioms end_view_reachable
#print axioms views_cleanup
#print axioms plain_loans_cleanup
#print axioms owners_cleanup
#print axioms cleanup_reaches_empty
#print axioms cleanup_progress
#print axioms reachable_cleanup
#print axioms unique_live_owners
#print axioms live_owner_for_every_loan
#print axioms exclusive_shared_separation
#print axioms view_loan_agreement
#print axioms one_occupant_per_place

end OwnerLoans.Typed
