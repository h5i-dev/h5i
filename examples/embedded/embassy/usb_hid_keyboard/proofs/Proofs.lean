import UsbHidKeyboardKernel
import H5iAppLib.Basic
/-!
# Proofs about the keyboard kernel

* `report_keys`: a report is the 8-byte boot layout with no modifier and
  key `a` alone down, or no key down.
* `pending_iff`: a report is pending exactly while the host's view differs
  from the button, and it is the button's.
* `failed_write_keeps_pending`: a failed write changes nothing, so a lost
  release is sent again.
* `sent_syncs`: after a write that went through, nothing is pending.
* `no_repeat`: a report sent is never the one the host already has.
* `reset_release`: after a bus reset with the button up nothing is sent;
  with it down, the press is sent again.
* `leds_spec`: the LED bits of an output report.
-/
open Aeneas Aeneas.Std Result usb_hid_keyboard_kernel

namespace usb_hid_keyboard_kernel.Proofs

theorem key_a_val : KEY_A.val = 4 := by unfold KEY_A; rfl

/-- The report for a key state, as bytes. -/
def reportN (down : Bool) : List Nat := [0, 0, if down then 4 else 0, 0, 0, 0, 0, 0]

@[step]
theorem report_spec (d : Bool) : report d ⦃ r => r.val.map (·.val) = reportN d ⦄ := by
  unfold report
  cases d <;> simp [reportN, Array.make, key_a_val]

/-- The keys a report holds down: bytes 2 to 7, without zeros. -/
def keysOf (r : List Nat) : List Nat := ((r.drop 2).take 6).filter (· ≠ 0)

theorem report_keys (d : Bool) : report d ⦃ r =>
    r.val.length = 8 ∧ (r.val.map (·.val))[0]? = some 0 ∧
    keysOf (r.val.map (·.val)) = (if d then [4] else []) ⦄ := by
  apply WP.spec_mono (report_spec d)
  intro r h
  have hl : (r.val.map (·.val)).length = 8 := by rw [h]; rfl
  refine ⟨by simp, by rw [h]; rfl, ?_⟩
  rw [h]; cases d <;> simp [keysOf, reportN]

def hostDown (k : Keyboard) : Bool := k.acked.getD false

theorem pending_iff (k : Keyboard) : pending k ⦃ p =>
    (p = none ↔ hostDown k = k.down) ∧ ∀ r, p = some r → r.val.map (·.val) = reportN k.down ⦄ := by
  unfold pending host_down
  rcases k with ⟨d, _ | a⟩ <;> step* <;> simp_all [hostDown]

theorem failed_write_keeps_pending (k : Keyboard) : on_sent k false = ok k := by
  unfold on_sent; rfl

theorem sent_syncs (k : Keyboard) : on_sent k true ⦃ k' => k'.down = k.down ∧ hostDown k' = k'.down ∧
    pending k' ⦃ p => p = none ⦄ ⦄ := by
  unfold on_sent
  simp only [if_true, WP.spec_ok]
  refine ⟨trivial, by simp [hostDown], ?_⟩
  apply WP.spec_mono (pending_iff _)
  intro p ⟨h, _⟩
  exact h.2 (by simp [hostDown])

/-- A pending report is never the one the host already acknowledged. -/
theorem no_repeat (k : Keyboard) (a : Bool) (ha : k.acked = some a) :
    pending k ⦃ p => ∀ r, p = some r → r.val.map (·.val) ≠ reportN a ⦄ := by
  apply WP.spec_mono (pending_iff k)
  rintro p ⟨h1, h2⟩ r rfl
  rw [h2 r rfl]
  have : hostDown k ≠ k.down := fun e => by simp at h1; exact h1 e
  simp [hostDown, ha] at this
  cases a <;> cases hd : k.down <;> simp_all [reportN]

/-- After a bus reset, the button's state is sent if it is down, and
nothing if it is up. -/
theorem reset_release (k : Keyboard) : on_reset k ⦃ k' => k'.down = k.down ∧ hostDown k' = false ⦄ := by
  unfold on_reset; simp [hostDown]

theorem bit_ne (b m : U8) (j : Nat) (hm : m.val = 2 ^ j) :
    (b &&& m != 0#u8) = b.val.testBit j := by
  rw [Bool.eq_iff_iff, bne_iff_ne, ne_eq, UScalar.eq_equiv, UScalar.val_and, hm, Nat.and_two_pow]
  cases b.val.testBit j <;> simp

theorem leds_spec (b : U8) : leds b ⦃ l =>
    l.num_lock = b.val.testBit 0 ∧ l.caps_lock = b.val.testBit 1 ∧ l.scroll_lock = b.val.testBit 2 ⦄ := by
  unfold leds
  simp only [lift, bind_ok, WP.spec_ok]
  rw [bit_ne b 1#u8 0 rfl, bit_ne b 2#u8 1 rfl, bit_ne b 4#u8 2 rfl]
  simp

end usb_hid_keyboard_kernel.Proofs
