import CanKernel
import H5iAppLib.Basic
/-!
# Proofs about the CAN loopback frames

* `frame_valid`: frame `i` has identifier `i`, a valid 11-bit standard
  identifier, so the original's `StandardId::new(i).unwrap()` cannot fail.
* `next_spec`, `visits_all`: the counter goes up by one modulo 256, so the
  frames cycle through all 256 identifiers.
* `accept_all`: the accept-all filter passes every identifier.
* `exact_iff`: the exact filter for `x` passes a standard identifier iff it
  is `x`.
* `echoed_iff`: the loopback check holds iff the frame came back unchanged.
-/
open Aeneas Aeneas.Std Result can_kernel

namespace can_kernel.Proofs

theorem frame_valid (i : U8) : frame i ⦃ f => f.id.val = i.val ∧ f.id.val ≤ 0x7FF ∧ f.len.val = 1 ∧ f.data0 = i ⦄ := by
  unfold frame
  step*

@[step]
theorem next_spec (i : U8) : next i ⦃ j => j.val = (i.val + 1) % 256 ⦄ := by
  unfold next
  simp only [core.num.U8.wrapping_add, WP.spec_ok, UScalar.wrapping_add_val_eq]
  simp [U8.size, U8.numBits]

/-- `k` steps of the counter from `i`. -/
def iter (k : Nat) (i : U8) : Result U8 :=
  match k with
  | 0 => ok i
  | k + 1 => do let j ← iter k i; next j

theorem iter_val (k : Nat) (i : U8) : iter k i ⦃ j => j.val = (i.val + k) % 256 ⦄ := by
  induction k with
  | zero => have := i.hBounds; simp_all [iter]
  | succ k ih =>
    obtain ⟨j, hj, hv⟩ := H5iAppLib.spec_exists_ok ih
    simp only [iter, hj, bind_ok]
    apply WP.spec_mono (next_spec j)
    intro x hx; rw [hx, hv]; omega

/-- From any start, the counter reaches every value within 256 steps: the
loop sends all 256 frames in turn. -/
theorem visits_all (i v : U8) : ∃ k, k < 256 ∧ iter k i = ok v := by
  have hi : i.val < 256 := by scalar_tac
  have hv : v.val < 256 := by scalar_tac
  refine ⟨(v.val + 256 - i.val) % 256, by omega, ?_⟩
  obtain ⟨j, hj, hval⟩ := H5iAppLib.spec_exists_ok (iter_val ((v.val + 256 - i.val) % 256) i)
  rw [hj]
  congr 1
  apply UScalar.eq_of_val_eq
  rw [hval]; omega

theorem key (a : Nat) (h : a < 2048) :
    (((a &&& 2047) <<< 21) % 4294967296) &&& ((2047 <<< 21) % 4294967296) = a * 2097152 := by
  have e : a &&& 2047 = a := by
    rw [show (2047 : Nat) = 2 ^ 11 - 1 by rfl, Nat.and_two_pow_sub_one_eq_mod]; omega
  rw [e, show (2047 <<< 21) % 4294967296 = 2047 <<< 21 by decide,
    show (a <<< 21) % 4294967296 = a <<< 21 by rw [Nat.shiftLeft_eq]; omega,
    ← Nat.shiftLeft_and_distrib, e, Nat.shiftLeft_eq]

theorem shl21 (a : Nat) (h : a < 2048) : (a <<< 21) % 4294967296 = a * 2097152 := by
  rw [Nat.shiftLeft_eq]; simp; omega

/-- The accept-all filter passes every identifier. -/
theorem accept_all (id : U16) : accepts ACCEPT_ALL id = ok true := by
  have h : accepts ACCEPT_ALL id ⦃ b => b = true ⦄ := by
    unfold accepts ACCEPT_ALL
    step*
    simp_all [UScalar.eq_equiv]
  exact H5iAppLib.eq_ok_of_spec h

/-- The exact filter for `x` passes a standard identifier exactly when it
is `x`. -/
theorem exact_iff (want id : U16) (hx : want.val ≤ 0x7FF) (hid : id.val ≤ 0x7FF) :
    (do let f ← exact want; accepts f id) ⦃ b => (b = true ↔ id = want) ⦄ := by
  unfold exact accepts
  step*
  have k1 := key id.val (by omega)
  have k2 := key want.val (by omega)
  simp only [U32.size, U32.numBits] at *
  simp_all [UScalar.val_and, UScalar.eq_equiv]

/-- The loopback check holds exactly when the frame came back unchanged. -/
theorem echoed_iff (s g : Frame) : echoed s g ⦃ b => (b = true ↔ g = s) ⦄ := by
  unfold echoed
  rcases s with ⟨a, b, c⟩; rcases g with ⟨d, e, f⟩
  step*
  all_goals simp_all [eq_comm]

end can_kernel.Proofs
