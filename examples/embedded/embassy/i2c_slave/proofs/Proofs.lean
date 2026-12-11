import I2cSlaveKernel
import H5iAppLib.Basic
import Mathlib.Tactic.IntervalCases
/-!
# Proofs about the I2C target buffer

* `write_spec`: a successful write of `n` bytes sets the first `min n 8`
  bytes and keeps the others.
* `failed_write`: a failed transfer changes nothing.
* `read_spec`: a read returns the buffer.
* `read_after_write`: a read after a complete write of 8 or more bytes
  returns exactly what was written.
-/
open Aeneas Aeneas.Std Result i2c_slave_kernel

namespace i2c_slave_kernel.Proofs

@[step]
theorem pick_spec (k n : Usize) (a b : U8) : pick k n a b ⦃ x => x = if k.val < n.val then a else b ⦄ := by
  unfold pick; split <;> simp_all

theorem write_spec (r : Regs) (rx : Array U8 8#usize) (n : Usize) : on_write r rx (some n) ⦃ r' =>
    ∀ k, k < 8 → r'.buf.val[k]! = if k < n.val then rx.val[k]! else r.buf.val[k]! ⦄ := by
  unfold on_write
  step*
  intro k hk
  interval_cases k <;> simp_all [Array.make]

theorem failed_write (r : Regs) (rx : Array U8 8#usize) : on_write r rx none = ok r := by
  unfold on_write; rfl

theorem read_spec (r : Regs) : on_read r = ok r.buf := by unfold on_read; rfl

/-- After a complete write, a read returns exactly what was written. -/
theorem read_after_write (r : Regs) (rx : Array U8 8#usize) (n : Usize) (hn : 8 ≤ n.val) :
    (do let r' ← on_write r rx (some n); on_read r') ⦃ out => out.val = rx.val ⦄ := by
  obtain ⟨r', h, hp⟩ := H5iAppLib.spec_exists_ok (write_spec r rx n)
  rw [h]; simp only [bind_ok, read_spec, WP.spec_ok]
  apply List.ext_getElem
  · simp
  · intro k h1 h2
    have hk : k < 8 := by simpa using h2
    have := hp k hk
    rw [if_pos (by omega)] at this
    rw [List.getElem!_eq_getElem?_getD, List.getElem!_eq_getElem?_getD,
      List.getElem?_eq_getElem h1, List.getElem?_eq_getElem h2] at this
    simpa using this

end i2c_slave_kernel.Proofs
