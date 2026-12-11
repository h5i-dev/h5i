import FlashKernel
import H5iAppLib.Basic
import Mathlib.Tactic.IntervalCases
open Aeneas Aeneas.Std Result flash_kernel

namespace flash_kernel.Proofs

/-! ## The sector map, on natural numbers -/

def sizeN (i : Nat) : Nat := if i < 4 then 16384 else if i = 4 then 65536 else if i < 12 then 131072 else 0
def startN (i : Nat) : Nat := if i ≤ 4 then i * 16384 else if i < 12 then (i - 4) * 131072 else 1048576
def sectorOfN (o : Nat) : Option Nat :=
  if o < 65536 then some (o / 16384) else if o < 131072 then some 4
  else if o < 1048576 then some (o / 131072 + 4) else none

theorem kib_val : KIB.val = 1024 := by unfold KIB; rfl
theorem sectors_val : SECTORS.val = 12 := by unfold SECTORS; rfl
theorem write_size_val : WRITE_SIZE.val = 4 := by unfold WRITE_SIZE; rfl
theorem flash_size_eq : FLASH_SIZE = ok 1048576#u32 := by unfold FLASH_SIZE KIB; rfl

@[step]
theorem flash_size_spec : FLASH_SIZE ⦃ x => x.val = 1048576 ⦄ := by rw [flash_size_eq]; simp

@[step]
theorem sector_size_spec (i : U8) : sector_size i ⦃ r => r.val = sizeN i.val ⦄ := by
  unfold sector_size
  have := kib_val; have := sectors_val
  step*
  all_goals (simp_all [sizeN]; try (split_ifs <;> omega))

@[step]
theorem sector_start_spec (i : U8) : sector_start i ⦃ r => r.val = startN i.val ⦄ := by
  unfold sector_start
  have := kib_val; have := sectors_val
  step*
  all_goals (simp_all [startN]; first | omega | (split_ifs <;> omega))

@[step]
theorem sector_of_spec (o : U32) : sector_of o ⦃ r => r.map (·.val) = sectorOfN o.val ⦄ := by
  unfold sector_of
  have := kib_val
  step*
  all_goals (simp_all [sectorOfN])
  all_goals (first | omega | (split_ifs <;> (try simp) <;> omega))

/-! ## The map tiles the flash -/

/-- Each sector starts where the previous one ends, none is empty, and they
cover `[0, FLASH_SIZE)`. -/
theorem tiling : startN 0 = 0 ∧ startN 12 = 1048576 ∧
    ∀ i < 12, startN (i + 1) = startN i + sizeN i ∧ 0 < sizeN i := by decide

theorem start_mono {i j : Nat} (hi : i ≤ 12) (hj : j ≤ 12) (h : i < j) : startN i < startN j := by
  interval_cases i <;> interval_cases j <;> simp_all [startN]

/-- `sectorOfN` finds the sector holding an offset ... -/
theorem sectorOf_sound {o i : Nat} (h : sectorOfN o = some i) :
    i < 12 ∧ startN i ≤ o ∧ o < startN i + sizeN i := by
  unfold sectorOfN at h
  split_ifs at h <;> (simp at h; subst h; simp only [startN, sizeN]; split_ifs <;> omega)

/-- ... the only one ... -/
theorem sectorOf_unique {o i : Nat} (hi : i < 12) (h1 : startN i ≤ o) (h2 : o < startN i + sizeN i) :
    sectorOfN o = some i := by
  interval_cases i <;> simp_all [startN, sizeN, sectorOfN] <;> first | omega | (split_ifs <;> (try simp) <;> omega)

theorem end_le {i : Nat} (hi : i < 12) : startN i + sizeN i ≤ 1048576 := by
  interval_cases i <;> simp [startN, sizeN]

/-- ... and there is one for every offset in the flash. -/
theorem sectorOf_complete {o : Nat} (h : o < 1048576) : ∃ i, sectorOfN o = some i := by
  unfold sectorOfN; split_ifs <;> simp

/-- A sector boundary, or the end of the flash. -/
def boundaryN (o : Nat) : Prop :=
  match sectorOfN o with
  | some i => startN i = o
  | none => o = 1048576

theorem boundary_iff (o : Nat) : boundaryN o ↔ ∃ i ≤ 12, startN i = o := by
  unfold boundaryN
  cases h : sectorOfN o with
  | some i =>
    have := sectorOf_sound h
    constructor
    · intro e; exact ⟨i, by omega, e⟩
    · rintro ⟨j, hj, rfl⟩
      by_cases hj' : j = 12
      · subst hj'; have := end_le this.1; simp [startN] at *; omega
      · have := sectorOf_unique (o := startN j) (i := j) (by omega) (le_refl _)
          (by have := (tiling.2.2 j (by omega)).2; omega)
        rw [h] at this; simp at this; subst this; rfl
  | none =>
    constructor
    · intro e; exact ⟨12, le_refl _, by simp [startN, e]⟩
    · rintro ⟨j, hj, rfl⟩
      by_cases hj' : j = 12
      · subst hj'; simp [startN]
      · have := sectorOf_unique (o := startN j) (i := j) (by omega) (le_refl _)
          (by have := (tiling.2.2 j (by omega)).2; omega)
        rw [h] at this; simp at this

@[step]
theorem is_boundary_spec (o : U32) : is_boundary o ⦃ b => (b = true ↔ boundaryN o.val) ⦄ := by
  unfold is_boundary
  step*
  all_goals (rename_i ho; subst ho; simp only [Option.map] at o_post)
  · simp only [boundaryN, ← o_post, decide_eq_true_eq, UScalar.eq_equiv, i_post]
  · simp only [boundaryN, ← o_post, decide_eq_true_eq, UScalar.eq_equiv, i1_post]

/-- `[f, t)` is sectors `a` to `b`, whole. -/
def Whole (f t a b : Nat) : Prop := a ≤ b ∧ b < 12 ∧ f = startN a ∧ t = startN b + sizeN b

theorem whole_of {f t a b : Nat} (hft : f < t) (hf : boundaryN f) (ht : boundaryN t)
    (ha : sectorOfN f = some a) (hb : sectorOfN (t - 1) = some b) : Whole f t a b := by
  obtain ⟨i, hi, rfl⟩ := (boundary_iff f).1 hf
  obtain ⟨j, hj, rfl⟩ := (boundary_iff t).1 ht
  have hij : i < j := by
    by_contra h
    rcases Nat.lt_or_eq_of_le (Nat.not_lt.1 h) with h' | h'
    · have := start_mono hj hi h'; omega
    · subst h'; omega
  have ti := tiling.2.2 i (by omega)
  have tj := tiling.2.2 (j - 1) (by omega)
  rw [show j - 1 + 1 = j by omega] at tj
  have ea := sectorOf_unique (o := startN i) (i := i) (by omega) (le_refl _) (by omega)
  have hb' : startN (j - 1) ≤ startN j - 1 := by
    have := start_mono (i := j - 1) (j := j) (by omega) hj (by omega); omega
  have eb := sectorOf_unique (o := startN j - 1) (i := j - 1) (by omega) hb' (by omega)
  rw [ea] at ha; rw [eb] at hb
  simp at ha hb; subst ha hb
  refine ⟨by omega, by omega, rfl, by omega⟩

theorem of_whole {f t a b : Nat} (h : Whole f t a b) :
    f < t ∧ boundaryN f ∧ boundaryN t ∧ sectorOfN f = some a ∧ sectorOfN (t - 1) = some b := by
  obtain ⟨hab, hb, rfl, rfl⟩ := h
  have tb := tiling.2.2 b hb
  have ta := tiling.2.2 a (by omega)
  refine ⟨?_, (boundary_iff _).2 ⟨a, by omega, rfl⟩, (boundary_iff _).2 ⟨b + 1, by omega, by omega⟩,
    sectorOf_unique (by omega) (le_refl _) (by omega), sectorOf_unique hb (by omega) (by omega)⟩
  rcases Nat.lt_or_eq_of_le hab with h | h
  · have := start_mono (i := a) (j := b + 1) (by omega) (by omega) (by omega); omega
  · subst h; omega

/-- `erase_range` accepts exactly the regions made of whole sectors, and
names their first and last. -/
theorem erase_range_spec (f t : U32) : erase_range f t ⦃ r =>
    (∀ a b, r = some (a, b) → Whole f.val t.val a.val b.val) ∧
    (r = none → ∀ a b, ¬ Whole f.val t.val a b) ⦄ := by
  unfold erase_range
  step*
  all_goals (refine ⟨?_, ?_⟩)
  all_goals (try (intro a' b' h; simp at h; done))
  all_goals (try (intro h; simp at h))
  all_goals first
    | (intro a' b' h
       simp only [Option.some.injEq, Prod.mk.injEq] at h
       obtain ⟨rfl, rfl⟩ := h
       subst ‹o = some _› ‹o1 = some _›
       simp only [Option.map] at o_post o1_post
       exact whole_of (by simpa [UScalar.lt_equiv] using ‹f < t›) (b_post.1 ‹_›) (b1_post.1 ‹_›) o_post.symm
         (by rw [← i_post]; exact o1_post.symm))
    | (intro _ a' b' hw
       obtain ⟨h1, h2, h3, h4, h5⟩ := of_whole hw
       try simp only [UScalar.lt_equiv] at *
       simp_all)

/-- `write_ok` accepts exactly the writes aligned to `WRITE_SIZE` that fit
in the flash. -/
theorem write_ok_spec (o l : U32) : write_ok o l ⦃ b =>
    (b = true ↔ o.val % 4 = 0 ∧ l.val % 4 = 0 ∧ o.val + l.val ≤ 1048576) ⦄ := by
  unfold write_ok
  have := write_size_val
  step*

/-- What an erased byte reads as after programming `d`: `d`. -/
theorem program_erased (d : U8) : program ERASED d = ok d := by
  unfold program ERASED
  simp only [ok.injEq]
  apply UScalar.eq_of_val_eq
  simp only [UScalar.val_and]
  have := d.hBounds
  have h : d.val < 256 := by simp_all
  have : ∀ n < 256, 255 &&& n = n := by decide +kernel
  exact this _ h

/-- Programming can only clear bits: reading back `new` needs every bit of
`new` set in `old`. -/
theorem program_reads_back (old new : U8) :
    program old new = ok new ↔ old.val &&& new.val = new.val := by
  unfold program
  simp only [ok.injEq]
  constructor
  · intro h; have := congrArg UScalar.val h; simpa using this
  · intro h; apply UScalar.eq_of_val_eq; simpa using h

/-! ## The original's regions on the F407 -/

/-- Sector 5, which the original erases first: accepted. -/
theorem plan_sector5 : erase_range 131072#u32 262144#u32 ⦃ r => ∀ a b, r = some (a, b) ↔ a.val = 5 ∧ b.val = 5 ⦄ := by
  apply WP.spec_mono (erase_range_spec _ _)
  rintro r ⟨h1, h2⟩ a b
  constructor
  · intro h
    obtain ⟨-, -, -, ha, hb⟩ := of_whole (h1 a b h)
    simp [sectorOfN] at ha hb
    omega
  · rintro ⟨ha, hb⟩
    cases r with
    | none => exact absurd (h2 rfl 5 5) (by simp [Whole, startN, sizeN])
    | some p =>
      obtain ⟨a', b'⟩ := p
      obtain ⟨-, -, -, ha', hb'⟩ := of_whole (h1 a' b' rfl)
      simp [sectorOfN] at ha' hb'
      have e1 : a' = a := UScalar.eq_of_val_eq (by omega)
      have e2 : b' = b := UScalar.eq_of_val_eq (by omega)
      rw [e1, e2]

/-- The original's region across banks, 896 KiB to 1152 KiB: refused, since
the F407 has 1 MiB in one bank. -/
theorem plan_cross_bank : erase_range 917504#u32 1179648#u32 ⦃ r => r = none ⦄ := by
  apply WP.spec_mono (erase_range_spec _ _)
  rintro r ⟨h1, -⟩
  cases r with
  | none => rfl
  | some p =>
    obtain ⟨a, b⟩ := p
    have := h1 a b rfl
    simp [Whole] at this
    have := end_le this.2.1
    omega

end flash_kernel.Proofs
