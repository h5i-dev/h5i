import Veil
import Aeneas
import ButtonKernel
import Proofs
import H5iAppVeil

/-!
# Every press is answered (`compositional`)

`../Proofs.lean` proves what one `step` reports and when. This file runs
the **extracted** `step` in a model of the firmware's loop and its
environment, as a Veil transition system, and proves over every infinite
execution:

* `follows_level`: if the debounced level eventually stays at `b`, the
  kernel eventually agrees with it for good, under weak fairness of the
  shell passing a changed level on (`deliver`). With `b = false` that is
  `release_reported`: the press ends, `Release` is reported and the phase
  stays `Up`; with `b = true`, `press_reported`.
* `long_reported`: if the button stays down, ticks keep coming (weak
  fairness of `tick`) and the clock passes every time, the kernel
  eventually reports `LongHeld` and stays there, unless the press started
  within 5 s of the end of the `u64` millisecond clock (584 million years).
* `always_start_le`: the start of the current press is never in the future.

Model, not proof: the shell (`firmware/src/bin/button.rs`) waits for an
edge or the kernel's deadline, debounces, and calls `step` with the
debounced level or a tick; here it may deliver a changed level or tick at
any time, which includes what it does. The environment changes the
debounced level at will, and the clock only moves forward. EXTI, the
timer and the debouncing delay are trusted.
-/

open Aeneas Aeneas.Std Result button_kernel button_kernel.Proofs

namespace ButtonTemporal

structure Sys where
  phase : Phase
  /-- The debounced level of the button. -/
  level : Bool
  /-- The time, in milliseconds. -/
  now : U64
  /-- The last report. -/
  report : Report

/-- Whether the kernel thinks the button is down. -/
def isDown : Phase → Bool
  | .Up => false
  | _ => true

def isLong : Phase → Bool
  | .LongHeld _ => true
  | _ => false

def heldOrLong : Phase → Bool
  | .Held _ | .LongHeld _ => true
  | _ => false

/-- The press started in the last 5 s of the `u64` clock. -/
def Late (p : Phase) : Prop := ∃ st, startOf p = some st ∧ 18446744073709551615 < st.val + 5000

inductive Label where
  | env (b : Bool)
  | clock (t : U64)
  | deliver
  | tick

inductive Step : Label → Sys → Sys → Prop where
  /-- The debounced level changes. -/
  | env {s : Sys} (b : Bool) : Step (.env b) s { s with level := b }
  /-- Time passes. -/
  | clock {s : Sys} (t : U64) (h : s.now.val ≤ t.val) : Step (.clock t) s { s with now := t }
  /-- The shell passes a changed level to the extracted `step`. -/
  | deliver {s : Sys} {p : Phase} {r : Report} (hd : isDown s.phase ≠ s.level)
      (h : step s.phase (.Level s.level s.now) = ok (p, r)) :
      Step .deliver s { s with phase := p, report := r }
  /-- A deadline: the shell ticks the extracted `step`. -/
  | tick {s : Sys} {p : Phase} {r : Report} (h : step s.phase (.Tick s.now) = ok (p, r)) :
      Step .tick s { s with phase := p, report := r }

def init : Sys := { phase := INITIAL, level := false, now := 0#u64, report := .Nothing }

def rts : Veil.RelationalTransitionSystem Unit Sys Label where
  assumptions := fun _ => True
  init := fun _ s => s = init
  tr := fun _ s l s' => Step l s s'

def deliverA : Lentil.action Sys := fun s s' => Step .deliver s s'
def tickA : Lentil.action Sys := fun s s' => Step .tick s s'

/-! ## What the extracted `step` does here -/

theorem elapsed_ok (st n : U64) : ∃ v, elapsed st n = ok v := H5iAppLib.ok_of (elapsed_spec st n)

/-- A delivered level becomes the kernel's. -/
theorem deliver_level {p p' : Phase} {r : Report} {b : Bool} {n : U64} (hd : isDown p ≠ b)
    (h : step p (.Level b n) = ok (p', r)) : isDown p' = b ∧ (b = true → startOf p' = some n) := by
  cases p with
  | Up =>
    cases b
    · exact absurd rfl hd
    · simp only [step, ite_true, ok.injEq, Prod.mk.injEq] at h
      obtain ⟨rfl, rfl⟩ := h; simp [isDown, startOf]
  | Down st | Held st | LongHeld st =>
    cases b
    · obtain ⟨v, hv⟩ := elapsed_ok st n
      simp only [step, Bool.false_eq_true, ite_false, hv, bind_ok, ok.injEq, Prod.mk.injEq] at h
      obtain ⟨rfl, rfl⟩ := h; simp [isDown]
    · exact absurd rfl hd

theorem deliver_enabled (s : Sys) (hd : isDown s.phase ≠ s.level) : Lentil.enabled deliverA s := by
  obtain ⟨⟨p, r⟩, h⟩ := step_total s.phase (.Level s.level s.now)
  exact ⟨_, Step.deliver hd h⟩

theorem tick_enabled (s : Sys) : Lentil.enabled tickA s := by
  obtain ⟨⟨p, r⟩, h⟩ := step_total s.phase (.Tick s.now)
  exact ⟨_, Step.tick h⟩

/-- A tick keeps the press and its start, and only moves it forward. -/
theorem tick_shape {p p' : Phase} {r : Report} {n : U64} (h : step p (.Tick n) = ok (p', r)) :
    isDown p' = isDown p ∧ startOf p' = startOf p ∧
    (heldOrLong p → heldOrLong p') ∧ (isLong p → isLong p') := by
  cases p with
  | Up =>
    simp only [step, ok.injEq, Prod.mk.injEq] at h; obtain ⟨rfl, rfl⟩ := h
    simp
  | Down st | Held st =>
    obtain ⟨v, hv⟩ := elapsed_ok st n
    simp only [step, hv, bind_ok] at h
    split at h <;>
      (simp only [ok.injEq, Prod.mk.injEq] at h; obtain ⟨rfl, rfl⟩ := h
       simp [isDown, startOf, heldOrLong, isLong])
  | LongHeld st =>
    simp only [step, ok.injEq, Prod.mk.injEq] at h; obtain ⟨rfl, rfl⟩ := h
    simp

theorem deliver_inv {s s' : Sys} (h : Step .deliver s s') :
    isDown s'.phase = s.level ∧ s'.level = s.level ∧ s'.now = s.now := by
  generalize hl : Label.deliver = l at h
  cases h with
  | deliver hd hs => exact ⟨(deliver_level hd hs).1, rfl, rfl⟩
  | env => cases hl
  | clock => cases hl
  | tick => cases hl

theorem tick_inv {s s' : Sys} (h : Step .tick s s') :
    ∃ p r, step s.phase (.Tick s.now) = ok (p, r) ∧ s'.phase = p := by
  generalize hl : Label.tick = l at h
  cases h with
  | tick hs => exact ⟨_, _, hs, rfl⟩
  | env => cases hl
  | clock => cases hl
  | deliver => cases hl

theorem step_now {l : Label} {s s' : Sys} (h : Step l s s') : s.now.val ≤ s'.now.val := by
  cases h with
  | clock t ht => exact ht
  | _ => exact Nat.le_refl _

/-! ## Safety -/

def StartLe (s : Sys) : Prop := ∀ st, startOf s.phase = some st → st.val ≤ s.now.val

theorem step_startLe {l : Label} {s s' : Sys} (h : Step l s s') (hi : StartLe s) : StartLe s' := by
  cases h with
  | env _ => exact hi
  | clock t ht => intro st hst; have := hi st hst; simp only at this ⊢; omega
  | @deliver s0 p r hd hs =>
    intro st hst
    simp only at hst ⊢
    rcases Bool.eq_false_or_eq_true s.level with hl | hl
    · have := (deliver_level hd hs).2 hl
      rw [this] at hst; cases hst; exact Nat.le_refl _
    · have := (deliver_level hd hs).1
      rw [hl] at this
      cases p <;> simp_all [isDown, startOf]
  | tick hs =>
    intro st hst
    simp only at hst ⊢
    rw [(tick_shape hs).2.1] at hst
    exact hi st hst

theorem always_start_le (e : Lentil.exec Sys)
    (hInit : rts.init () (e 0))
    (hNext : ∀ n, rts.next () (e n) (e (n + 1)) ∨ e (n + 1) = e n) :
    Lentil.always (Lentil.state_pred StartLe) e 0 := by
  intro n
  simp only [Lentil.state_pred, Nat.zero_add]
  induction n with
  | zero =>
    have h0 : e 0 = init := hInit
    rw [h0]; intro st hst; simp [init, INITIAL, startOf] at hst
  | succ n ih =>
    rcases hNext n with ⟨l, hs⟩ | heq
    · exact step_startLe hs ih
    · rw [heq]; exact ih

/-! ## Temporal helpers -/

/-- Weak fairness, from a point on: an action enabled from `j` on happens. -/
theorem wf_fires {a : Lentil.action Sys} {e : Lentil.exec Sys} (hf : Lentil.weak_fairness a e 0)
    (j : Nat) (hen : ∀ n, j ≤ n → Lentil.enabled a (e n)) : ∃ n, j ≤ n ∧ a (e n) (e (n + 1)) := by
  have en : ∀ d, Lentil.tl_enabled a e (0 + j + d) := fun d => by
    simpa [Lentil.tl_enabled, Lentil.state_pred, Nat.zero_add] using hen (j + d) (by omega)
  obtain ⟨d, hd⟩ := hf j en
  exact ⟨j + d, by omega, by simpa [Lentil.action_pred, Nat.zero_add] using hd⟩

/-- A property that holds at `j` and that no step from `j` on breaks holds from `j` on. -/
theorem holds_from {e : Lentil.exec Sys} {P : Sys → Prop} (j : Nat) (hj : P (e j))
    (hstep : ∀ n, j ≤ n → P (e n) → P (e (n + 1))) : ∀ n, j ≤ n → P (e n) := by
  intro n hn
  obtain ⟨d, rfl⟩ := Nat.exists_eq_add_of_le hn
  induction d with
  | zero => simpa using hj
  | succ d ih => exact hstep (j + d) (by omega) (ih (by omega))

theorem ev_always {e : Lentil.exec Sys} {P : Sys → Prop} (j : Nat) (h : ∀ n, j ≤ n → P (e n)) :
    Lentil.eventually (Lentil.always (Lentil.state_pred P)) e 0 :=
  ⟨j, fun d => by simpa [Lentil.state_pred, Nat.zero_add] using h (j + d) (by omega)⟩

theorem from_ev_always {e : Lentil.exec Sys} {P : Sys → Prop}
    (h : Lentil.eventually (Lentil.always (Lentil.state_pred P)) e 0) : ∃ K, ∀ n, K ≤ n → P (e n) := by
  obtain ⟨K, hK⟩ := h
  refine ⟨K, fun n hn => ?_⟩
  obtain ⟨d, rfl⟩ := Nat.exists_eq_add_of_le hn
  simpa [Lentil.state_pred, Nat.zero_add] using hK d

/-! ## Liveness -/

/-- Once the level stays at `b`, a step never moves the kernel away from `b`,
and leaves the press as it is once the kernel agrees. -/
theorem step_level {l : Label} {s s' : Sys} (h : Step l s s') (hb : s'.level = b) (hb0 : s.level = b)
    (hag : isDown s.phase = b) : isDown s'.phase = b ∧ startOf s'.phase = startOf s.phase ∧
      (heldOrLong s.phase → heldOrLong s'.phase) ∧ (isLong s.phase → isLong s'.phase) := by
  cases h with
  | env _ => exact ⟨hag, rfl, id, id⟩
  | clock _ _ => exact ⟨hag, rfl, id, id⟩
  | deliver hd _ => exact absurd (hag.trans hb0.symm) hd
  | tick hs =>
    obtain ⟨h1, h2, h3, h4⟩ := tick_shape hs
    exact ⟨h1.trans hag, h2, h3, h4⟩

/-- If the debounced level eventually stays at `b`, the kernel eventually
agrees with it for good. -/
theorem follows_level (e : Lentil.exec Sys)
    (hNext : ∀ n, rts.next () (e n) (e (n + 1)) ∨ e (n + 1) = e n)
    (hFair : Lentil.weak_fairness deliverA e 0) (b : Bool)
    (hStable : Lentil.eventually (Lentil.always (Lentil.state_pred (fun s => s.level = b))) e 0) :
    ∃ J, ∀ n, J ≤ n → isDown (e n).phase = b ∧ startOf (e n).phase = startOf (e J).phase := by
  obtain ⟨K, hK⟩ := from_ev_always hStable
  have keep : ∀ n, K ≤ n → isDown (e n).phase = b → isDown (e (n + 1)).phase = b ∧
      startOf (e (n + 1)).phase = startOf (e n).phase := by
    intro n hn hag
    rcases hNext n with ⟨l, hs⟩ | heq
    · obtain ⟨h1, h2, -, -⟩ := step_level hs (hK (n + 1) (by omega)) (hK n hn) hag
      exact ⟨h1, h2⟩
    · rw [heq]; exact ⟨hag, rfl⟩
  have reach : ∃ J, K ≤ J ∧ isDown (e J).phase = b := by
    by_contra hno
    push Not at hno
    obtain ⟨n, hn, hs⟩ := wf_fires hFair K (fun n hn => deliver_enabled _ (by
      rw [hK n hn]; exact hno n hn))
    exact hno (n + 1) (by omega) (by rw [(deliver_inv hs).1, hK n hn])
  obtain ⟨J, hKJ, hJ⟩ := reach
  refine ⟨J, fun n hn => ?_⟩
  have hd := holds_from (P := fun s => isDown s.phase = b) J hJ
    (fun m hm h => (keep m (by omega) h).1) n hn
  refine ⟨hd, ?_⟩
  exact holds_from (P := fun s => isDown s.phase = b ∧ startOf s.phase = startOf (e J).phase) J ⟨hJ, rfl⟩
    (fun m hm ⟨h1, h2⟩ => by
      obtain ⟨k1, k2⟩ := keep m (by omega) h1
      exact ⟨k1, k2.trans h2⟩) n hn |>.2

/-- The button released for good: the kernel reports the release and stays `Up`. -/
theorem release_reported (e : Lentil.exec Sys)
    (hNext : ∀ n, rts.next () (e n) (e (n + 1)) ∨ e (n + 1) = e n)
    (hFair : Lentil.weak_fairness deliverA e 0)
    (hUp : Lentil.eventually (Lentil.always (Lentil.state_pred (fun s => s.level = false))) e 0) :
    Lentil.eventually (Lentil.always (Lentil.state_pred (fun s => s.phase = .Up))) e 0 := by
  obtain ⟨J, hJ⟩ := follows_level e hNext hFair false hUp
  exact ev_always J (fun n hn => by
    have := (hJ n hn).1
    cases h : (e n).phase <;> simp_all [isDown])

/-- The button held for good: the kernel reports the press and stays pressed. -/
theorem press_reported (e : Lentil.exec Sys)
    (hNext : ∀ n, rts.next () (e n) (e (n + 1)) ∨ e (n + 1) = e n)
    (hFair : Lentil.weak_fairness deliverA e 0)
    (hDown : Lentil.eventually (Lentil.always (Lentil.state_pred (fun s => s.level = true))) e 0) :
    Lentil.eventually (Lentil.always (Lentil.state_pred (fun s => s.phase ≠ .Up))) e 0 := by
  obtain ⟨J, hJ⟩ := follows_level e hNext hFair true hDown
  exact ev_always J (fun n hn => by
    have := (hJ n hn).1
    intro h; rw [h] at this; simp [isDown] at this)

/-- Held for good, with ticks and time passing: `LongHeld` is reported and
stays, unless the press started in the last 5 s of the `u64` clock. -/
theorem long_reported (e : Lentil.exec Sys)
    (hInit : rts.init () (e 0))
    (hNext : ∀ n, rts.next () (e n) (e (n + 1)) ∨ e (n + 1) = e n)
    (hFairD : Lentil.weak_fairness deliverA e 0)
    (hFairT : Lentil.weak_fairness tickA e 0)
    (hDown : Lentil.eventually (Lentil.always (Lentil.state_pred (fun s => s.level = true))) e 0)
    (hTime : ∀ T : Nat, T ≤ 18446744073709551615 →
      Lentil.eventually (Lentil.state_pred (fun s => T ≤ s.now.val)) e 0) :
    Lentil.eventually (Lentil.always (Lentil.state_pred (fun s => isLong s.phase ∨ Late s.phase))) e 0 := by
  obtain ⟨K, hK⟩ := from_ev_always hDown
  obtain ⟨J0, hJ0⟩ := follows_level e hNext hFairD true hDown
  let J := J0 + K
  have hJ : ∀ n, J ≤ n → isDown (e n).phase = true ∧ startOf (e n).phase = startOf (e J).phase := by
    intro n hn
    obtain ⟨a1, a2⟩ := hJ0 n (by omega)
    exact ⟨a1, a2.trans (hJ0 J (by omega)).2.symm⟩
  have hStartLe := always_start_le e hInit hNext
  -- The press and its start are fixed from `J` on.
  obtain ⟨st, hst⟩ : ∃ st, startOf (e J).phase = some st := by
    have := (hJ J (Nat.le_refl _)).1
    cases h : (e J).phase <;> simp_all [isDown, startOf]
  have start : ∀ n, J ≤ n → startOf (e n).phase = some st := fun n hn => (hJ n hn).2.trans hst
  by_cases hlate : 18446744073709551615 < st.val + 5000
  · exact ev_always J (fun n hn => Or.inr ⟨st, start n hn, hlate⟩)
  push Not at hlate
  -- The clock passes `st + 5000` and stays past it.
  obtain ⟨n0, hn0⟩ := hTime (st.val + 5000) hlate
  have hclock : ∀ n, n0 ≤ n → st.val + 5000 ≤ (e n).now.val := by
    refine holds_from (P := fun s => st.val + 5000 ≤ s.now.val) n0 (by simpa [Lentil.state_pred, Nat.zero_add] using hn0) ?_
    intro m _ hm
    rcases hNext m with ⟨l, hs⟩ | heq
    · exact Nat.le_trans hm (step_now hs)
    · rw [heq]; exact hm
  let M := J + K + n0
  -- From `M` on, a step keeps the press, and a tick moves it to `Held`/`LongHeld`.
  have keep : ∀ n, M ≤ n → (heldOrLong (e n).phase → heldOrLong (e (n + 1)).phase) ∧
      (isLong (e n).phase → isLong (e (n + 1)).phase) := by
    intro n hn
    rcases hNext n with ⟨l, hs⟩ | heq
    · obtain ⟨-, -, h3, h4⟩ := step_level hs (hK (n + 1) (by omega)) (hK n (by omega)) (hJ n (by omega)).1
      exact ⟨h3, h4⟩
    · rw [heq]; exact ⟨id, id⟩
  have tick_up : ∀ n, M ≤ n → Step .tick (e n) (e (n + 1)) →
      heldOrLong (e (n + 1)).phase ∧ (heldOrLong (e n).phase → isLong (e (n + 1)).phase) := by
    intro n hn hs
    have hsn := start n (by omega)
    have hc := hclock n (by omega)
    have hle : st.val ≤ (e n).now.val := by
      have := hStartLe n; simp only [Lentil.state_pred, Nat.zero_add] at this; exact this st hsn
    obtain ⟨p, r, h, hp'⟩ := tick_inv hs
    rw [hp']
    have hd := (hJ n (by omega)).1
    cases hp : (e n).phase with
    | Up => rw [hp] at hd; simp [isDown] at hd
    | Down s0 =>
      rw [hp] at h hsn; simp only [startOf, Option.some.injEq] at hsn; subst hsn
      rw [held_prompt _ _ (by omega)] at h
      simp only [ok.injEq, Prod.mk.injEq] at h; obtain ⟨rfl, rfl⟩ := h
      simp [heldOrLong]
    | Held s0 =>
      rw [hp] at h hsn; simp only [startOf, Option.some.injEq] at hsn; subst hsn
      rw [long_prompt _ _ (by omega)] at h
      simp only [ok.injEq, Prod.mk.injEq] at h; obtain ⟨rfl, rfl⟩ := h
      simp [heldOrLong, isLong]
    | LongHeld s0 =>
      rw [hp] at h
      simp only [step, ok.injEq, Prod.mk.injEq] at h; obtain ⟨rfl, rfl⟩ := h
      simp [heldOrLong, isLong]
  -- Two fair ticks.
  obtain ⟨n1, hn1, ht1⟩ := wf_fires hFairT M (fun n _ => tick_enabled _)
  have h1 := (tick_up n1 hn1 ht1).1
  have hHL : ∀ n, n1 + 1 ≤ n → heldOrLong (e n).phase :=
    holds_from (P := fun s => heldOrLong s.phase = true) (n1 + 1) h1 (fun m hm h => (keep m (by omega)).1 h)
  obtain ⟨n2, hn2, ht2⟩ := wf_fires hFairT (n1 + 1) (fun n _ => tick_enabled _)
  have h2 := (tick_up n2 (by omega) ht2).2 (hHL n2 hn2)
  exact ev_always (n2 + 1) (fun n hn =>
    Or.inl (holds_from (P := fun s => isLong s.phase = true) (n2 + 1) h2
      (fun m hm h => (keep m (by omega)).2 h) n hn))

end ButtonTemporal
