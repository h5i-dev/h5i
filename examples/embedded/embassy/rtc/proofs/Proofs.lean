import RtcKernel
import H5iAppLib.Basic
open Aeneas Aeneas.Std Result rtc_kernel

namespace rtc_kernel.Proofs

theorem min_year_val : MIN_YEAR.val = 2000 := by unfold MIN_YEAR; rfl
theorem max_year_val : MAX_YEAR.val = 2099 := by unfold MAX_YEAR; rfl

/-! ## The calendar, on natural numbers -/

def leapN (y : Nat) : Bool := y % 400 = 0 || (y % 100 ≠ 0 && y % 4 = 0)

def dimN (y m : Nat) : Nat :=
  if m = 1 ∨ m = 3 ∨ m = 5 ∨ m = 7 ∨ m = 8 ∨ m = 10 ∨ m = 12 then 31
  else if m = 4 ∨ m = 6 ∨ m = 9 ∨ m = 11 then 30
  else if m = 2 then (if leapN y then 29 else 28)
  else 0

@[step]
theorem is_leap_spec (y : U16) : is_leap y ⦃ b => b = leapN y.val ⦄ := by
  unfold is_leap leapN
  step*
  all_goals (rename_i h1 h2; have := congrArg UScalar.val h2; have := fun e => h1 (UScalar.eq_of_val_eq e); simp_all)

@[simp] theorem u8_lit (n : Nat) : (UScalar.mk (BitVec.ofNat 8 n) : U8).val = n % 256 := by
  simp [UScalar.val]

theorem mk_val (bv : BitVec 8) : (UScalar.mk bv : U8).val = bv.toNat := rfl

@[step]
theorem days_in_month_spec (y : U16) (m : U8) : days_in_month y m ⦃ r => r.val = dimN y.val m.val ⦄ := by
  unfold days_in_month
  split
  case h_12 =>
    step*
    all_goals (subst b_post; simp_all [dimN])
  case h_13 =>
    obtain ⟨bv⟩ := m
    simp only [UScalar.mk.injEq, BitVec.toNat_eq, mk_val] at *
    simp only [WP.spec_ok, dimN]
    simp_all
  all_goals simp [dimN]

/-- A real time in the RTC's range. -/
def Valid (t : DateTime) : Prop :=
  2000 ≤ t.year.val ∧ t.year.val ≤ 2099 ∧ 1 ≤ t.month.val ∧ t.month.val ≤ 12 ∧
  1 ≤ t.day.val ∧ t.day.val ≤ dimN t.year.val t.month.val ∧
  t.hour.val < 24 ∧ t.minute.val < 60 ∧ t.second.val < 60

@[step]
theorem valid_spec (t : DateTime) : valid t ⦃ b => (b = true ↔ Valid t) ⦄ := by
  unfold valid
  have := min_year_val
  have := max_year_val
  step*
  all_goals (simp_all [Valid]; try omega)

/-- `date` accepts exactly the valid times, unchanged. -/
theorem date_spec (y : U16) (mo d h mi sec : U8) :
    date y mo d h mi sec ⦃ r => ∀ t, (r = some t ↔
      (t = { year := y, month := mo, day := d, hour := h, minute := mi, second := sec } ∧ Valid t)) ⦄ := by
  unfold date
  step*

/-! ## Counting seconds -/

def yearLen (y : Nat) : Nat := if leapN y then 366 else 365

/-- Days from 2000-01-01 to the first of January of `y`. -/
def daysBeforeYear (y : Nat) : Nat := ((List.range (y - 2000)).map (fun i => yearLen (2000 + i))).sum

/-- Days from the first of January of `y` to the first of month `m`. -/
def daysBeforeMonth (y m : Nat) : Nat := ((List.range (m - 1)).map (fun i => dimN y (i + 1))).sum

/-- Seconds since 2000-01-01 00:00:00. -/
def toSec (t : DateTime) : Nat :=
  (((daysBeforeYear t.year.val + daysBeforeMonth t.year.val t.month.val + (t.day.val - 1)) * 24
    + t.hour.val) * 60 + t.minute.val) * 60 + t.second.val

/-- 2099-12-31 23:59:59, the last second the RTC holds. -/
def isLast (t : DateTime) : Bool :=
  t.year.val = 2099 ∧ t.month.val = 12 ∧ t.day.val = 31 ∧ t.hour.val = 23 ∧ t.minute.val = 59 ∧ t.second.val = 59

theorem daysBeforeYear_succ (y : Nat) (h : 2000 ≤ y) : daysBeforeYear (y + 1) = daysBeforeYear y + yearLen y := by
  unfold daysBeforeYear
  rw [show y + 1 - 2000 = (y - 2000) + 1 by omega, List.range_succ]
  simp [show 2000 + (y - 2000) = y by omega]

theorem daysBeforeMonth_succ (y m : Nat) (h : 1 ≤ m) :
    daysBeforeMonth y (m + 1) = daysBeforeMonth y m + dimN y m := by
  unfold daysBeforeMonth
  rw [show m + 1 - 1 = (m - 1) + 1 by omega, List.range_succ]
  simp [show m - 1 + 1 = m by omega]

theorem daysBeforeMonth_one (y : Nat) : daysBeforeMonth y 1 = 0 := by simp [daysBeforeMonth]

theorem december (y : Nat) : daysBeforeMonth y 12 + dimN y 12 = yearLen y := by
  simp [daysBeforeMonth, List.range, List.range.loop, dimN, yearLen]
  cases leapN y <;> simp

theorem dimN_le (y m : Nat) : dimN y m ≤ 31 := by
  unfold dimN; split_ifs <;> omega

theorem dimN_pos (y m : Nat) (h1 : 1 ≤ m) (h2 : m ≤ 12) : 1 ≤ dimN y m := by
  unfold dimN; split_ifs <;> omega

attribute [local irreducible] dimN daysBeforeYear daysBeforeMonth yearLen in
/-- One tick keeps a time valid and adds exactly one second, except that the
last second the RTC holds is followed by the first. -/
theorem tick_spec (t : DateTime) (hv : Valid t) :
    tick t ⦃ t' => Valid t' ∧ toSec t' = (if isLast t then 0 else toSec t + 1) ⦄ := by
  unfold tick
  have := min_year_val
  have := max_year_val
  obtain ⟨hy1, hy2, hm1, hm2, hd1, hd2, hh, hmi, hs⟩ := hv
  have e1 := daysBeforeMonth_succ t.year.val t.month.val hm1
  have e2 := daysBeforeYear_succ t.year.val hy1
  have e3 := december t.year.val
  have e4 := dimN_pos t.year.val (t.month.val + 1)
  have e5 : dimN t.year.val 12 = 31 := by simp [dimN]
  have e6 := daysBeforeMonth_one t.year.val
  have e7 := daysBeforeMonth_one (t.year.val + 1)
  have e8 : daysBeforeYear 2000 = 0 := by simp [daysBeforeYear]
  have e9 : dimN 2000 1 = 31 := by simp [dimN]
  have e10 := dimN_le t.year.val t.month.val
  step*
  all_goals (simp only [UScalar.lt_equiv, not_lt] at *)
  all_goals (simp only [Valid, toSec, isLast] at *)
  all_goals (simp only [decide_eq_true_eq] at *)
  all_goals (refine ⟨?_, ?_⟩)
  all_goals (simp only [U8.ofNat, UScalar.ofNat, UScalar.ofNatCore_val_eq, max_year_val] at *)
  all_goals (try simp only [i_post] at ⊢)
  all_goals (try simp only [i1_post] at ⊢)
  all_goals (try simp only [e1, e2, e7] at ⊢)
  · omega
  · rw [if_neg (by omega)]; omega
  · omega
  · rw [if_neg (by omega)]; omega
  · omega
  · rw [if_neg (by omega)]; omega
  · omega
  · rw [if_neg (by omega)]; omega
  · have := e4 (by omega) (by omega); omega
  · rw [if_neg (by omega)]; omega
  · have := dimN_pos (t.year.val + 1) 1 (by omega) (by omega); omega
  · have hm : t.month.val = 12 := by omega
    rw [if_neg (by omega)]
    rw [hm] at hd2 i_post ⊢
    omega
  · rw [min_year_val]; omega
  · have hm : t.month.val = 12 := by omega
    rw [hm] at hd2 i_post
    rw [if_pos (by omega), min_year_val, e8, daysBeforeMonth_one]

/-- Every time reached from a valid one by any number of ticks is valid. -/
theorem ticks_valid (t : DateTime) (hv : Valid t) (n : Nat) :
    ∀ t', (Nat.repeat (fun r => r >>= tick) n (ok t)) = ok t' → Valid t' := by
  induction n with
  | zero => intro t' h; simp [Nat.repeat] at h; subst h; exact hv
  | succ n ih =>
    intro t' h
    simp only [Nat.repeat] at h
    cases hr : Nat.repeat (fun r => r >>= tick) n (ok t) using Result.cases with
    | ret r =>
      rw [hr] at h
      have := H5iAppLib.post_of_ok (tick_spec r (ih r hr)) (by simpa using h)
      exact this.1
    | vis e k => rw [hr] at h; simp at h
    | div => rw [hr] at h; simp at h

/-- The time the original sets is valid: `date` returns it. -/
theorem start_valid : Valid START := by
  unfold START Valid; simp [dimN]

/-! ## Day of the week -/

def offN (m : Nat) : Nat := [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4].getD (m - 1) 0

/-- Sakamoto's sum without the day. -/
def coreN (y m : Nat) : Nat :=
  let y' := if m < 3 then y - 1 else y
  y' + y' / 4 - y' / 100 + y' / 400 + offN m

/-- Days since 2000-01-01 of the date of `t`. -/
def daysOf (t : DateTime) : Nat :=
  daysBeforeYear t.year.val + daysBeforeMonth t.year.val t.month.val + (t.day.val - 1)

/-- Sakamoto's formula agrees with counting days from 2000-01-01 (a
Saturday), for every month of the RTC's range. -/
theorem core_mod : ∀ y < 100, ∀ m < 12,
    coreN (2000 + y) (m + 1) % 7 = (daysBeforeYear (2000 + y) + daysBeforeMonth (2000 + y) (m + 1) + 5) % 7 := by
  decide +kernel

theorem offsets_get (n : Nat) (h : n < (WEEKDAY_OFFSETS.val).length) :
    ((WEEKDAY_OFFSETS.val)[n]'h).val = offN (n + 1) := by
  have hl : (WEEKDAY_OFFSETS.val).length = 12 := by unfold WEEKDAY_OFFSETS; rfl
  have hn : n < 12 := hl ▸ h
  unfold WEEKDAY_OFFSETS
  obtain _|_|_|_|_|_|_|_|_|_|_|_|n := n <;> simp [Array.make, offN]
  omega

theorem offN_le (m : Nat) : offN m ≤ 6 := by
  unfold offN
  obtain _|_|_|_|_|_|_|_|_|_|_|_|_|k := m <;> simp

/-- The day of the week the RTC is set with: 1 = Monday ... 7 = Sunday,
counted from Saturday 2000-01-01. -/
theorem weekday_spec (t : DateTime) (hv : Valid t) :
    weekday t ⦃ w => w.val = (daysOf t + 5) % 7 + 1 ⦄ := by
  obtain ⟨hy1, hy2, hm1, hm2, hd1, hd2, hh, hmi, hs⟩ := hv
  have := dimN_le t.year.val t.month.val
  have hc := core_mod (t.year.val - 2000) (by omega) (t.month.val - 1) (by omega)
  rw [show 2000 + (t.year.val - 2000) = t.year.val by omega, show t.month.val - 1 + 1 = t.month.val by omega] at hc
  unfold weekday
  step*
  all_goals (split <;> step*)
  all_goals (try (have h8 : i8.val = offN t.month.val := (by rw [i8_post, offsets_get]; congr 1; simp [i7_post, i6_post]; omega)))
  all_goals (have h8' := offN_le t.month.val)
  all_goals (simp only [coreN] at hc)
  all_goals (try simp only [x_post] at *)
  all_goals (try simp only [i10_post] at *)
  all_goals (simp only [UScalar.lt_equiv, U16.cast_U32_val_eq, U8.cast_U32_val_eq, U8.ofNat, U32.ofNat, UScalar.ofNat,
    UScalar.ofNatCore_val_eq] at *)
  all_goals (try split at hc)
  all_goals (try scalar_tac)
  all_goals (simp only [UScalar.eq_equiv, UScalar.ofNatCore_val_eq] at *)
  all_goals (try rw [UScalar.cast_val_mod_pow_of_inBounds_eq _ _ (by simp; omega)])
  all_goals (unfold daysOf; omega)

/-! ## Display -/

@[step]
theorem digit_spec (d : U16) : digit d ⦃ c => c.val = 48 + d.val % 10 ⦄ := by
  unfold digit
  step*

/-- `format` writes the four year digits, `-`, two month digits, `-`, two
day digits, a space, and two digits each of hour, minute and second, with
`:` between. -/
theorem format_spec (t : DateTime) : format t ⦃ a => a.val.map (·.val) =
    [48 + t.year.val / 1000 % 10, 48 + t.year.val / 100 % 10, 48 + t.year.val / 10 % 10, 48 + t.year.val % 10,
     45, 48 + t.month.val / 10 % 10, 48 + t.month.val % 10,
     45, 48 + t.day.val / 10 % 10, 48 + t.day.val % 10,
     32, 48 + t.hour.val / 10 % 10, 48 + t.hour.val % 10,
     58, 48 + t.minute.val / 10 % 10, 48 + t.minute.val % 10,
     58, 48 + t.second.val / 10 % 10, 48 + t.second.val % 10] ⦄ := by
  unfold format
  step*
  simp_all [Array.make]

/-- The decimal number written at `i`, `n` characters long. -/
def field (v : List Nat) (i n : Nat) : Nat := ((v.drop i).take n).foldl (fun acc c => acc * 10 + (c - 48)) 0

/-- Reading the display back gives the time it shows. -/
theorem format_readback (t : DateTime) (hv : Valid t) : format t ⦃ a =>
    field (a.val.map (·.val)) 0 4 = t.year.val ∧ field (a.val.map (·.val)) 5 2 = t.month.val ∧
    field (a.val.map (·.val)) 8 2 = t.day.val ∧ field (a.val.map (·.val)) 11 2 = t.hour.val ∧
    field (a.val.map (·.val)) 14 2 = t.minute.val ∧ field (a.val.map (·.val)) 17 2 = t.second.val ⦄ := by
  obtain ⟨hy1, hy2, hm1, hm2, hd1, hd2, hh, hmi, hs⟩ := hv
  have := dimN_le t.year.val t.month.val
  apply WP.spec_mono (format_spec t)
  intro a ha
  rw [ha]
  simp only [field, List.drop, List.take, List.foldl]
  omega

end rtc_kernel.Proofs
