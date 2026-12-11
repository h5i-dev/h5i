import MultiprioKernel
import H5iAppLib.Basic
/-!
# The arithmetic of the multiprio timing plan

The scheduling argument itself is in `temporal/` (Veil). What it needs from
the constants is proven here:

* the constants, as numbers (`*_val`);
* `within_bound_spec`: `within_bound ms` iff `ms ≤ LOW_RESPONSE_MS`;
* `utilization_lt_one`: `high` and `med` together use less than the whole CPU;
* `bound_arith`: the step from the CPU accounting to the bound. While `low`
  is unfinished `E` ms after it was due, every one of those ms went to some
  task; `low` got fewer than `LOW_WORK_MS` of them, and `high` and `med` at
  most what their budgets allow over `E` ms (one round carried in). Then
  `E < LOW_RESPONSE_MS`.
* `bound_tight`: the accounting allows `E = LOW_RESPONSE_MS - 1`, so this
  argument gives no smaller bound.
-/
open Aeneas Aeneas.Std Result multiprio_kernel

namespace multiprio_kernel.Proofs

theorem hw_val : HIGH_WORK_MS.val = 1 := by unfold HIGH_WORK_MS; rfl
theorem hs_val : HIGH_SLEEP_MS.val = 835 := by unfold HIGH_SLEEP_MS; rfl
theorem mw_val : MED_WORK_MS.val = 1000 := by unfold MED_WORK_MS; rfl
theorem ms_val : MED_SLEEP_MS.val = 715 := by unfold MED_SLEEP_MS; rfl
theorem lw_val : LOW_WORK_MS.val = 2000 := by unfold LOW_WORK_MS; rfl
theorem ls_val : LOW_SLEEP_MS.val = 1007 := by unfold LOW_SLEEP_MS; rfl
theorem bound_val : LOW_RESPONSE_MS.val = 5812 := by unfold LOW_RESPONSE_MS; rfl

theorem within_bound_spec (ms : U64) : within_bound ms ⦃ b => (b = true ↔ ms.val ≤ LOW_RESPONSE_MS.val) ⦄ := by
  unfold within_bound
  step*

theorem utilization_lt_one :
    HIGH_WORK_MS.val * (MED_WORK_MS.val + MED_SLEEP_MS.val) +
      MED_WORK_MS.val * (HIGH_WORK_MS.val + HIGH_SLEEP_MS.val) <
    (HIGH_WORK_MS.val + HIGH_SLEEP_MS.val) * (MED_WORK_MS.val + MED_SLEEP_MS.val) := by
  simp only [hw_val, hs_val, mw_val, ms_val]; decide

theorem bound_arith (E uh um ul : Nat) (hE : E = uh + um + ul) (hl : ul < LOW_WORK_MS.val)
    (hh : uh * (HIGH_WORK_MS.val + HIGH_SLEEP_MS.val) ≤ E * HIGH_WORK_MS.val + HIGH_WORK_MS.val * HIGH_SLEEP_MS.val)
    (hm : um * (MED_WORK_MS.val + MED_SLEEP_MS.val) ≤ E * MED_WORK_MS.val + MED_WORK_MS.val * MED_SLEEP_MS.val) :
    E < LOW_RESPONSE_MS.val := by
  simp only [hw_val, hs_val, mw_val, ms_val, lw_val, bound_val] at *
  omega

theorem bound_tight : ∃ E uh um ul : Nat, E = uh + um + ul ∧ ul < LOW_WORK_MS.val ∧
    uh * (HIGH_WORK_MS.val + HIGH_SLEEP_MS.val) ≤ E * HIGH_WORK_MS.val + HIGH_WORK_MS.val * HIGH_SLEEP_MS.val ∧
    um * (MED_WORK_MS.val + MED_SLEEP_MS.val) ≤ E * MED_WORK_MS.val + MED_WORK_MS.val * MED_SLEEP_MS.val ∧
    E = LOW_RESPONSE_MS.val - 1 := by
  refine ⟨5811, 7, 3805, 1999, ?_⟩
  simp only [hw_val, hs_val, mw_val, ms_val, lw_val, bound_val]
  decide

end multiprio_kernel.Proofs
