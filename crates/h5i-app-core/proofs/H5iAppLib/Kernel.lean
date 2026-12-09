import H5iAppLib.Basic
import H5iAppLib.Runs
/-!
# Kernels

`h5i_app_core::Kernel` is a state machine, `fn step(state: &mut S, input: I) -> O`.
Aeneas extracts such a function to `S → I → Result (O × S)` (the output and
the state after it), so that is `Kernel.step` here. `Kernel.Reachable` is
the states steps reach from an initial one, and `Kernel.Reachable.inv` the
invariant rule: a property of the initial state that every step keeps holds
in every reachable state. That is all a kernel driven directly (a control
loop) or shared between tasks (`h5i_app_device::SharedKernel`, steps one at
a time) needs.

`h5i_app_core::TransactionalKernel` is the special case whose step is
`transition` then `apply` (and nothing on a refusal);
`h5i_app_core::Transactional` runs one as a `Kernel`, and
`Kernel.transactional` is that kernel here. `transactional_reachable_iff`
says its reachable states are exactly those a `Run` reaches, so every
theorem about kernels holds for a transactional one, and every theorem about
runs for it driven as a kernel.
-/
open Aeneas Aeneas.Std Result

namespace H5iAppLib

/-- A kernel's step, as Aeneas extracts `fn step(state: &mut S, input: I) -> O`. -/
structure Kernel (S I O : Type) where
  step : S → I → Result (O × S)

namespace Kernel

variable {S I O : Type}

/-- The states steps reach from `init`. -/
inductive Reachable (k : Kernel S I O) (init : S) : S → Prop
  | init : Reachable k init init
  | step {s i o s'} : Reachable k init s → k.step s i = ok (o, s') → Reachable k init s'

/-- The invariant rule: what holds initially and every step keeps holds in
every reachable state. -/
theorem Reachable.inv {k : Kernel S I O} {init : S} (P : S → Prop) (h0 : P init)
    (hs : ∀ s i o s', P s → k.step s i = ok (o, s') → P s') {s : S}
    (h : k.Reachable init s) : P s := by
  induction h with
  | init => exact h0
  | step _ hst ih => exact hs _ _ _ _ ih hst

/-- An output some step gives from a reachable state. -/
def Emits (k : Kernel S I O) (init : S) (o : O) : Prop :=
  ∃ s i s', k.Reachable init s ∧ k.step s i = ok (o, s')

/-- Every output satisfies `Q` if every step from a state satisfying the
invariant `P` does. -/
theorem Emits.of_inv {k : Kernel S I O} {init : S} (P : S → Prop) (Q : O → Prop) (h0 : P init)
    (hs : ∀ s i o s', P s → k.step s i = ok (o, s') → P s' ∧ Q o) {o : O}
    (h : k.Emits init o) : Q o := by
  obtain ⟨s, i, s', hr, hst⟩ := h
  exact (hs s i o s' (hr.inv P h0 (fun s i o s' hp h => (hs s i o s' hp h).1)) hst).2

variable {P C WS R E : Type}

/-- A transactional kernel as a kernel (`h5i_app_core::Transactional`): the
input is `(principal, command)`; an accepted command's state is `apply` of
its write set, a refused one's the state it was in. -/
def transactional (transition : P → S → C → Result (core.result.Result (WS × R) E))
    (apply : S → WS → S) : Kernel S (P × C) (core.result.Result R E) where
  step s ac := do
    let x ← transition ac.1 s ac.2
    match x with
    | .Ok (ws, r) => ok (.Ok r, apply s ws)
    | .Err e => ok (.Err e, s)

variable {transition : P → S → C → Result (core.result.Result (WS × R) E)} {apply : S → WS → S}

/-- What one step of `transactional` is. -/
theorem transactional_step {s s' : S} {a : P} {c : C} {o : core.result.Result R E} :
    (transactional transition apply).step s (a, c) = ok (o, s') ↔
      (∃ ws r, transition a s c = ok (.Ok (ws, r)) ∧ o = .Ok r ∧ s' = apply s ws) ∨
      (∃ e, transition a s c = ok (.Err e) ∧ o = .Err e ∧ s' = s) := by
  simp only [transactional]
  constructor
  · intro h
    obtain ⟨x, hx, hk⟩ := bind_tc_eq_ok.1 h
    cases x with
    | Ok p =>
      obtain ⟨ws, r⟩ := p
      have := Result.ok_injective hk
      simp only [Prod.mk.injEq] at this
      exact Or.inl ⟨ws, r, hx, this.1.symm, this.2.symm⟩
    | Err e =>
      have := Result.ok_injective hk
      simp only [Prod.mk.injEq] at this
      exact Or.inr ⟨e, hx, this.1.symm, this.2.symm⟩
  · rintro (⟨ws, r, ht, rfl, rfl⟩ | ⟨e, ht, rfl, rfl⟩) <;> simp [ht]

/-- A transactional kernel driven as a kernel reaches exactly the states its
runs reach. -/
theorem transactional_reachable_iff {init s : S} :
    (transactional transition apply).Reachable init s ↔ ∃ evs, Run transition id apply init s evs := by
  constructor
  · intro h
    induction h with
    | init => exact ⟨[], Run.nil⟩
    | @step s i o s' _ hst ih =>
      obtain ⟨evs, hr⟩ := ih
      obtain ⟨a, c⟩ := i
      rcases transactional_step.mp hst with ⟨ws, r, ht, -, rfl⟩ | ⟨e, ht, -, rfl⟩
      · exact ⟨_, Run.ok hr rfl ht⟩
      · exact ⟨_, Run.err hr rfl ht⟩
  · rintro ⟨evs, h⟩
    induction h with
    | nil => exact Reachable.init
    | @ok st evs s₀ a c ws r _ hs ht ih =>
      subst hs
      exact Reachable.step ih (transactional_step.mpr (Or.inl ⟨ws, r, ht, rfl, rfl⟩))
    | @err st evs s₀ a c e _ hs ht ih =>
      subst hs
      exact Reachable.step ih (transactional_step.mpr (Or.inr ⟨e, ht, rfl, rfl⟩))

end Kernel

end H5iAppLib
