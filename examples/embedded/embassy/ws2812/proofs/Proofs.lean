import Ws2812Kernel
import H5iAppLib.Basic
open Aeneas Aeneas.Std Result ws2812_kernel

namespace ws2812_kernel.Proofs

theorem n0_val : N0.val = 63488 := by unfold N0; rfl
theorem n1_val : N1.val = 65472 := by unfold N1; rfl

/-- The frame for one bit. -/
def frameOf (b : Bool) : U16 := if b then N1 else N0

/-- The bits of a byte, most significant first. -/
def bits (x : U8) : List Bool :=
  [x.val.testBit 7, x.val.testBit 6, x.val.testBit 5, x.val.testBit 4,
   x.val.testBit 3, x.val.testBit 2, x.val.testBit 1, x.val.testBit 0]

/-- What the LED must receive for `c`: green, red, blue, MSB first, one
frame per bit, then a low frame. -/
def spec (c : Color) : List U16 :=
  (bits c.g ++ bits c.r ++ bits c.b).map frameOf ++ [0#u16]

theorem land_pow (x j : Nat) : (x &&& 2 ^ j = 0) = (x.testBit j = false) := by
  rw [Nat.and_two_pow]; cases x.testBit j <;> simp

theorem bit_frame_pow (x : U8) (m : U8) (j : Nat) (hm : m.val = 2 ^ j) :
    bit_frame x m = ok (frameOf (x.val.testBit j)) := by
  unfold bit_frame frameOf
  simp [lift, hm, land_pow]
  cases x.val.testBit j <;> simp

theorem byte_frames_eq (x : U8) :
    ∃ a, byte_frames x = ok a ∧ a.val = (bits x).map frameOf := by
  unfold byte_frames
  simp only [bit_frame_pow x 128#u8 7 rfl, bit_frame_pow x 64#u8 6 rfl, bit_frame_pow x 32#u8 5 rfl,
    bit_frame_pow x 16#u8 4 rfl, bit_frame_pow x 8#u8 3 rfl, bit_frame_pow x 4#u8 2 rfl,
    bit_frame_pow x 2#u8 1 rfl, bit_frame_pow x 1#u8 0 rfl]
  simp only [bind_ok]
  exact ⟨_, rfl, rfl⟩

@[step]
theorem byte_frames_spec (x : U8) : byte_frames x ⦃ a => a.val = (bits x).map frameOf ⦄ := by
  obtain ⟨a, h, hv⟩ := byte_frames_eq x
  rw [h]; simpa using hv

/-- `encode` sends exactly the colour's bits, green, red, blue, MSB first,
then a low frame. -/
theorem encode_spec (c : Color) : encode c ⦃ a => a.val = spec c ⦄ := by
  unfold encode
  step*
  simp only [*, Array.make, spec, bits, List.map, List.cons_append, List.nil_append]
  simp

theorem frame_bit_frameOf (b : Bool) :
    frame_bit (frameOf b) = ok (if b then 1#u8 else 0#u8) := by
  unfold frame_bit frameOf
  cases b <;> simp [lift, n0_val, n1_val]

@[step]
theorem frame_bit_spec (w : U16) : frame_bit w ⦃ y => y.val = (w.val.testBit 8).toNat ⦄ := by
  unfold frame_bit
  have h := land_pow w.val 8
  simp only [lift]
  cases hb : w.val.testBit 8 <;> simp_all

theorem frameOf_bit8 (b : Bool) : (frameOf b).val.testBit 8 = b := by
  cases b <;> simp [frameOf, n0_val, n1_val] <;> decide

/-- The 8-bit reconstruction: a byte is the OR of its bits shifted into place. -/
theorem recon : ∀ n < 256,
    ((((((((n.testBit 7).toNat <<< 7 % 256 ||| (n.testBit 6).toNat <<< 6 % 256) |||
      (n.testBit 5).toNat <<< 5 % 256) ||| (n.testBit 4).toNat <<< 4 % 256) |||
      (n.testBit 3).toNat <<< 3 % 256) ||| (n.testBit 2).toNat <<< 2 % 256) |||
      (n.testBit 1).toNat <<< 1 % 256) ||| (n.testBit 0).toNat) = n := by
  decide +kernel

/-- Reading the frames of `x` back, the way the LED does, gives `x`. -/
theorem decode_byte_spec (f : Array U16 8#usize) (x : U8) (hf : f.val = (bits x).map frameOf) :
    decode_byte f ⦃ y => y = x ⦄ := by
  unfold decode_byte
  step*
  simp only [hf, bits, List.map, List.getElem_cons_zero, List.getElem_cons_succ] at *
  simp only [*, frameOf_bit8] at *
  apply UScalar.eq_of_val_eq
  simp only [UScalar.val_or, *, show U8.size = 256 by simp [U8.size, U8.numBits]]
  exact recon x.val (by have := x.hBounds; simp_all)

/-- `encode` never panics. -/
theorem encode_total (c : Color) : ∃ a, encode c = ok a :=
  H5iAppLib.ok_of (encode_spec c)

theorem frameOf_inj {a b : Bool} (h : frameOf a = frameOf b) : a = b := by
  cases a <;> cases b <;> simp_all [frameOf] <;>
    (have := congrArg UScalar.val h; simp [n0_val, n1_val] at this)

/-- A byte is determined by its bits. -/
theorem bits_inj {x y : U8} (h : bits x = bits y) : x = y := by
  simp only [bits, List.cons.injEq, and_true] at h
  obtain ⟨h7, h6, h5, h4, h3, h2, h1, h0⟩ := h
  have hx := recon x.val (by have := x.hBounds; simp_all)
  have hy := recon y.val (by have := y.hBounds; simp_all)
  apply UScalar.eq_of_val_eq
  rw [← hx, ← hy, h7, h6, h5, h4, h3, h2, h1, h0]

theorem spec_inj {c d : Color} (h : spec c = spec d) : c = d := by
  simp only [spec, List.append_cancel_right_eq] at h
  have hm := List.map_injective_iff.mpr (fun _ _ => frameOf_inj) h
  have hl : ∀ x : U8, (bits x).length = 8 := fun _ => rfl
  obtain ⟨hgr, hb⟩ := List.append_inj hm (by simp [hl])
  obtain ⟨hg, hr⟩ := List.append_inj hgr (by simp [hl])
  cases c; cases d
  simp only [Color.mk.injEq]
  exact ⟨bits_inj hg, bits_inj hr, bits_inj hb⟩

/-- Different colours give different frame sequences. -/
theorem encode_injective {c d : Color} {a : Array U16 25#usize}
    (hc : encode c = ok a) (hd : encode d = ok a) : c = d := by
  have h1 := H5iAppLib.post_of_ok (encode_spec c) hc
  have h2 := H5iAppLib.post_of_ok (encode_spec d) hd
  exact spec_inj (h1.symm.trans h2)

/-- The original's `TURN_OFF` table. -/
theorem encode_off : encode OFF ⦃ a => a.val =
    [N0, N0, N0, N0, N0, N0, N0, N0, N0, N0, N0, N0, N0, N0, N0, N0,
     N0, N0, N0, N0, N0, N0, N0, N0, 0#u16] ⦄ := by
  have h := encode_spec OFF
  unfold OFF at *
  simpa [spec, bits, frameOf] using h

/-- The original's `DIM_WHITE` table. -/
theorem encode_dim_white : encode DIM_WHITE ⦃ a => a.val =
    [N0, N0, N0, N0, N0, N0, N1, N0, N0, N0, N0, N0, N0, N0, N1, N0,
     N0, N0, N0, N0, N0, N0, N1, N0, 0#u16] ⦄ := by
  have h := encode_spec DIM_WHITE
  unfold DIM_WHITE at *
  have t : ∀ j ∈ [7, 6, 5, 4, 3, 2], Nat.testBit 2 j = false := by decide
  have t1 : Nat.testBit 2 1 = true := by decide
  simpa [spec, bits, frameOf, t, t1] using h

/-! ## The waveform

At 16 x 800 kHz each 16-bit frame lasts one WS2812 bit period of 1250 ns,
1250/16 ns per SPI bit, sent MSB first. A frame is a single high pulse
followed by low: `k` ones then `16 - k` zeros. -/

/-- `w` is one pulse `k` sixteenths long, starting the period. -/
def Pulse (w : Nat) (k : Nat) : Prop := w = 2 ^ 16 - 2 ^ (16 - k)

theorem n0_pulse : Pulse N0.val 5 := by simp [Pulse, n0_val]
theorem n1_pulse : Pulse N1.val 10 := by simp [Pulse, n1_val]

/-- The WS2812B datasheet: T0H = 400 ns ± 150, T1H = 800 ns ± 150. With
`k` sixteenths of 1250 ns high: 5 gives 390.6 ns, 10 gives 781.3 ns. -/
theorem pulse_widths :
    250 * 16 ≤ 5 * 1250 ∧ 5 * 1250 ≤ 550 * 16 ∧ 650 * 16 ≤ 10 * 1250 ∧ 10 * 1250 ≤ 950 * 16 := by
  decide

/-- The trailing frame holds the line low for its whole period. -/
theorem trailer_low (c : Color) : encode c ⦃ a => a.val.getLast? = some 0#u16 ⦄ := by
  have h := encode_spec c
  apply WP.spec_mono h
  intro a ha
  rw [ha, spec, List.getLast?_append]
  simp

end ws2812_kernel.Proofs
