import ButtonKernel
import H5iAppLib.Basic
/-!
# Proofs about the button kernel

* `step_total`: `step` never panics, for any phase and input.
* `step_allowed`, `reports_well_formed`: every run from `INITIAL`
  reports `Press (Held (LongHeld)?)? Release`, press after press.
* `held_timing`, `long_timing`, `release_ms`: `Held` comes only from a tick
  at least `HELD_MS` into the press, `LongHeld` at least `LONG_MS`, and
  `Release` carries the time since the press.
* `held_prompt`, `long_prompt`: the first tick past those times reports them.
* `next_deadline_spec`: the deadlines the shell waits for are those times,
  saturating instead of overflowing.
-/
open Aeneas Aeneas.Std Result button_kernel

namespace button_kernel.Proofs

theorem held_val : HELD_MS.val = 1000 := by unfold HELD_MS; rfl
theorem long_val : LONG_MS.val = 5000 := by unfold LONG_MS; rfl

@[step]
theorem elapsed_spec (s n : U64) : elapsed s n ⦃ e => e.val = n.val - s.val ⦄ := by
  unfold elapsed
  step*

theorem max_val : (core.num.U64.MAX).val = 18446744073709551615 := by
  simp [core.num.U64.MAX, U64.rMax]

@[step]
theorem after_spec (s d : U64) : after s d ⦃ r => r.val = min (s.val + d.val) U64.max ⦄ := by
  unfold after
  step*
  all_goals (simp only [max_val, U64.max_eq, U64.rMax] at *; scalar_tac)

/-- The phases, without their times. -/
inductive A | up | down | held | long
  deriving DecidableEq

def absP : Phase → A
  | .Up => .up
  | .Down _ => .down
  | .Held _ => .held
  | .LongHeld _ => .long

/-- When the current press started. -/
def startOf : Phase → Option U64
  | .Up => none
  | .Down s | .Held s | .LongHeld s => some s

/-- The reports allowed from each phase: `Press (Held (LongHeld)?)? Release`. -/
def Allowed : A → Report → A → Prop
  | a, .Nothing, b => a = b
  | .up, .Press, .down => True
  | .down, .Held, .held => True
  | .held, .LongHeld, .long => True
  | .down, .Release _, .up | .held, .Release _, .up | .long, .Release _, .up => True
  | _, _, _ => False

/-- What one step does. -/
theorem step_spec (p : Phase) (i : Input) : step p i ⦃ r =>
    Allowed (absP p) r.2 (absP r.1) ∧
    (r.2 = .Held → ∃ s n, p = .Down s ∧ i = .Tick n ∧ 1000 ≤ n.val - s.val) ∧
    (r.2 = .LongHeld → ∃ s n, p = .Held s ∧ i = .Tick n ∧ 5000 ≤ n.val - s.val) ∧
    (∀ ms, r.2 = .Release ms → ∃ s n, startOf p = some s ∧ i = .Level false n ∧ ms.val = n.val - s.val) ∧
    (r.2 = .Press → ∃ n, i = .Level true n ∧ r.1 = .Down n) ∧
    (r.2 ≠ .Press → r.1 ≠ .Up → startOf r.1 = startOf p) ⦄ := by
  have := held_val
  have := long_val
  unfold step
  cases i <;> cases p <;> step* <;> simp_all [Allowed, absP, startOf]

theorem step_total (p : Phase) (i : Input) : ∃ r, step p i = ok r := H5iAppLib.ok_of (step_spec p i)

/-- `Held` is reported at the first tick at least `HELD_MS` into the press. -/
theorem held_prompt (s n : U64) (h : 1000 ≤ n.val - s.val) :
    step (.Down s) (.Tick n) = ok (.Held s, .Held) := by
  have := held_val
  have hs : step (.Down s) (.Tick n) ⦃ r => r = (.Held s, .Held) ⦄ := by
    unfold step; step*
  exact H5iAppLib.eq_ok_of_spec hs

/-- `LongHeld` is reported at the first tick at least `LONG_MS` into the press. -/
theorem long_prompt (s n : U64) (h : 5000 ≤ n.val - s.val) :
    step (.Held s) (.Tick n) = ok (.LongHeld s, .LongHeld) := by
  have := long_val
  have hs : step (.Held s) (.Tick n) ⦃ r => r = (.LongHeld s, .LongHeld) ⦄ := by
    unfold step; step*
  exact H5iAppLib.eq_ok_of_spec hs

/-- The shell's deadlines: `HELD_MS` after the press while down, `LONG_MS`
after it while held, saturating at `u64::MAX`; none otherwise. -/
theorem next_deadline_spec (p : Phase) : next_deadline p ⦃ d =>
    (∀ s, p = .Down s → ∃ t, d = some t ∧ t.val = min (s.val + 1000) U64.max) ∧
    (∀ s, p = .Held s → ∃ t, d = some t ∧ t.val = min (s.val + 5000) U64.max) ∧
    ((p = .Up ∨ ∃ s, p = .LongHeld s) → d = none) ⦄ := by
  have := held_val
  have := long_val
  unfold next_deadline
  cases p <;> step* <;> simp_all

/-- A debounced change is reported only if the level really changed. -/
theorem debounced_spec (a b : Bool) : debounced a b = ok (if a ≠ b then some b else none) := by
  unfold debounced; cases a <;> cases b <;> rfl

/-! ## Runs -/

/-- The phases and reports of a run of `step` from `INITIAL`, newest first. -/
inductive Reach : Phase → List Report → Prop
  | init : Reach INITIAL []
  | step {p p' rs} (i : Input) (r : Report) : Reach p rs → step p i = ok (p', r) → Reach p' (r :: rs)

/-- The reports of a run, oldest first, drive the automaton from `up` to the
run's phase. -/
inductive Accepts : A → List Report → A → Prop
  | nil (a) : Accepts a [] a
  | cons {a b c r rs} : Accepts a rs b → Allowed b r c → Accepts a (r :: rs) c

/-- Every run reports `Press (Held (LongHeld)?)? Release`, press after press:
its reports are accepted by the automaton, ending in the run's phase. -/
theorem reports_well_formed {p : Phase} {rs : List Report} (h : Reach p rs) : Accepts .up rs (absP p) := by
  induction h with
  | init => unfold INITIAL; exact .nil _
  | step i r _ hs ih =>
    have := H5iAppLib.post_of_ok (step_spec _ i) hs
    exact .cons ih this.1

end button_kernel.Proofs
