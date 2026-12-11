import WdtKernel
import H5iAppLib.Basic
/-!
# Proofs about the watchdog loop

* `petAt_eq`: the blink `n` (from 0) ends with a pet exactly when `n < 5`.
* `period_lt_timeout`: a blink (600 ms) is shorter than the timeout (1000 ms).
* `alive_before`, `reset_at`: in the timed model of the loop (blink `n` ends
  at `(n + 1) * PERIOD_MS`, when the pet, if any, happens) and of the
  watchdog (it resets the MCU at the first instant `TIMEOUT_MS` after its
  start or its last pet), the MCU runs until 4000 ms and is reset then.

The timed model assumes the loop body takes no time besides its two
`Timer::after_millis(300)` and that the watchdog's timeout is exactly
`TIMEOUT_US`; the driver's prescaler rounding and LSI accuracy are trusted.
-/
open Aeneas Aeneas.Std Result wdt_kernel

namespace wdt_kernel.Proofs

theorem pets_val : PETS.val = 5 := by unfold PETS; rfl

theorem step_spec (s : Loop) :
    step s ⦃ r => (s.petted.val < 5 → r.1.petted.val = s.petted.val + 1 ∧ r.2 = true) ∧
      (5 ≤ s.petted.val → r = (s, false)) ⦄ := by
  unfold step
  have := pets_val
  step*

/-- The loop state after `n` blinks. -/
def stateAfter : Nat → Result Loop
  | 0 => ok INITIAL
  | n + 1 => do let s ← stateAfter n; let r ← step s; ok r.1

/-- Whether blink `n` ends with a pet. -/
def petAt (n : Nat) : Result Bool := do let s ← stateAfter n; let r ← step s; ok r.2

theorem stateAfter_val (n : Nat) : ∃ s, stateAfter n = ok s ∧ s.petted.val = min n 5 := by
  induction n with
  | zero => exact ⟨INITIAL, rfl, by unfold INITIAL; simp⟩
  | succ n ih =>
    obtain ⟨s, hs, hv⟩ := ih
    obtain ⟨r, hr, hp⟩ := H5iAppLib.spec_exists_ok (step_spec s)
    refine ⟨r.1, by simp [stateAfter, hs, hr], ?_⟩
    by_cases h : s.petted.val < 5
    · rw [(hp.1 h).1]; omega
    · rw [hp.2 (by omega)]; simp; omega

/-- The watchdog is petted at exactly the first `PETS` blinks. -/
theorem petAt_eq (n : Nat) : petAt n = ok (decide (n < 5)) := by
  obtain ⟨s, hs, hv⟩ := stateAfter_val n
  obtain ⟨r, hr, hp⟩ := H5iAppLib.spec_exists_ok (step_spec s)
  simp only [petAt, hs, bind_ok, hr]
  by_cases h : n < 5
  · rw [(hp.1 (by omega)).2]; simp [h]
  · rw [hp.2 (by omega)]; simp [h]

/-- In particular the loop never overflows its counter, whatever it runs. -/
theorem step_total (s : Loop) : ∃ r, step s = ok r := H5iAppLib.ok_of (step_spec s)

/-- A blink is shorter than the timeout, so petting at every blink keeps the
MCU alive; the timeout in microseconds is the one in milliseconds. -/
theorem period_lt_timeout :
    PERIOD_MS = ok 600#u64 ∧ TIMEOUT_MS.val = 1000 ∧ TIMEOUT_US.val = 1000 * TIMEOUT_MS.val := by
  refine ⟨?_, by unfold TIMEOUT_MS; rfl, by unfold TIMEOUT_US TIMEOUT_MS; rfl⟩
  unfold PERIOD_MS HALF_PERIOD_MS
  rfl

/-! ## The timed model -/

/-- At time `t` (ms after `unleash`) the watchdog has not fired: less than
`TIMEOUT_MS` has passed since its start or since some pet before `t`. -/
def Alive (t : Nat) : Prop :=
  t < 1000 ∨ ∃ n, petAt n = ok true ∧ (n + 1) * 600 ≤ t ∧ t < (n + 1) * 600 + 1000

/-- The MCU is not reset before 4000 ms. -/
theorem alive_before (t : Nat) (ht : t < 4000) : Alive t := by
  unfold Alive
  by_cases h : t < 1000
  · exact Or.inl h
  · right
    refine ⟨min (t / 600 - 1) 4, ?_, ?_, ?_⟩
    · rw [petAt_eq]; simp
    · omega
    · omega

/-- It is reset at 4000 ms, 1000 ms after the 5th and last pet. -/
theorem reset_at : ¬ Alive 4000 := by
  unfold Alive
  rintro (h | ⟨n, hp, h1, h2⟩)
  · omega
  · rw [petAt_eq] at hp
    simp at hp
    omega

end wdt_kernel.Proofs
