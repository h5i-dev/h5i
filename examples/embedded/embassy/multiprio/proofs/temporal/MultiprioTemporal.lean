import Veil
import Aeneas
import MultiprioKernel
import Proofs
import H5iAppVeil

/-!
# `low` always finishes, in bounded time (`compositional`)

A model of the original's three executors: fixed-priority preemptive
scheduling, one step per millisecond. Each task loops through
`*_WORK_MS` of CPU and `*_SLEEP_MS` of sleep (`../generated`, the
kernel's constants; `model_constants`). At every millisecond the CPU runs
the highest-priority task that has work: `high` (interrupt, priority 6),
then `med` (interrupt, priority 7), then `low` (thread mode). A task whose
sleep is over is due, and may be released any time after: timers, the
executors and interrupt latency may wake it late, never early.

Over every infinite execution, as a Veil transition system:

* `always_bounded` (safety): while a round of `low` is unfinished, fewer
  than `LOW_RESPONSE_MS` ms have passed since it was released. So a round
  ends at most `LOW_RESPONSE_MS` ms after it is due.
* `low_finishes_forever` (liveness): if milliseconds keep passing (weak
  fairness of `tick`) and `low`'s timer fires once it is due (weak fairness
  of `releaseL`), `low` finishes infinitely many rounds, however `high` and
  `med` are woken.

The proof counts CPU time: a potential per task (`potH`, `potM`) bounds the
ms it can take in any window by its budget, one round carried in, and
`multiprio_kernel.Proofs.bound_arith` turns that into the bound.

Model, not proof: the NVIC, the executors, the time driver and their
overheads are trusted to behave as this scheduler (the firmware keeps each
task's CPU per round within its budget by working in 1 ms slices);
preemption happens at millisecond boundaries.
-/

open Aeneas Aeneas.Std Result multiprio_kernel multiprio_kernel.Proofs

namespace MultiprioTemporal

/-- A task: CPU ms left in this round (`0`: asleep or due), and ms of sleep
left (`0` with no work: due). -/
structure Task where
  work : Nat
  sleep : Nat

structure Sys where
  h : Task
  m : Task
  l : Task
  /-- Ghost, since `low` was last released: ms passed, ms `high` and `med`
  ran, and their potentials then. -/
  el : Nat
  uh : Nat
  um : Nat
  ph0 : Nat
  pm0 : Nat
  /-- Rounds `low` has finished. -/
  done : Nat

/-- The model's constants are the kernel's. -/
theorem model_constants :
    HIGH_WORK_MS.val = 1 ∧ HIGH_SLEEP_MS.val = 835 ∧ MED_WORK_MS.val = 1000 ∧
    MED_SLEEP_MS.val = 715 ∧ LOW_WORK_MS.val = 2000 ∧ LOW_SLEEP_MS.val = 1007 ∧
    LOW_RESPONSE_MS.val = 5812 :=
  ⟨hw_val, hs_val, mw_val, ms_val, lw_val, ls_val, bound_val⟩

/-- One millisecond of a task that runs (`run`) or not, sleeping `S` after
its round. -/
def advance (S : Nat) (t : Task) (run : Bool) : Task :=
  if run then
    if t.work = 1 then { work := 0, sleep := S } else { t with work := t.work - 1 }
  else if t.work = 0 ∧ 0 < t.sleep then { t with sleep := t.sleep - 1 } else t

/-- What `high` may still take: `work * S` while running, `(S - sleep) * C`
otherwise. Running a ms costs it `C + S`; any other ms adds at most `C`. -/
def potH (t : Task) : Nat := if 0 < t.work then t.work * 835 else (835 - t.sleep) * 1
def potM (t : Task) : Nat := if 0 < t.work then t.work * 715 else (715 - t.sleep) * 1000

def runH (s : Sys) : Bool := decide (0 < s.h.work)
def runM (s : Sys) : Bool := !runH s && decide (0 < s.m.work)
def runL (s : Sys) : Bool := !runH s && !runM s && decide (0 < s.l.work)

/-- One millisecond. -/
def tickS (s : Sys) : Sys where
  h := advance 835 s.h (runH s)
  m := advance 715 s.m (runM s)
  l := advance 1007 s.l (runL s)
  el := s.el + 1
  uh := s.uh + (if runH s then 1 else 0)
  um := s.um + (if runM s then 1 else 0)
  ph0 := s.ph0
  pm0 := s.pm0
  done := s.done + (if runL s ∧ s.l.work = 1 then 1 else 0)

/-- `low` is released: a new round, and the ghost accounting restarts. -/
def releaseLS (s : Sys) : Sys :=
  { s with l := { work := 2000, sleep := 0 }, el := 0, uh := 0, um := 0, ph0 := potH s.h, pm0 := potM s.m }

inductive Label where
  | tick
  | releaseH
  | releaseM
  | releaseL

inductive Step : Label → Sys → Sys → Prop where
  | tick (s : Sys) : Step .tick s (tickS s)
  | releaseH (s : Sys) (h : s.h.work = 0 ∧ s.h.sleep = 0) :
      Step .releaseH s { s with h := { work := 1, sleep := 0 } }
  | releaseM (s : Sys) (h : s.m.work = 0 ∧ s.m.sleep = 0) :
      Step .releaseM s { s with m := { work := 1000, sleep := 0 } }
  | releaseL (s : Sys) (h : s.l.work = 0 ∧ s.l.sleep = 0) : Step .releaseL s (releaseLS s)

/-- At boot all three tasks are spawned. -/
def init : Sys where
  h := { work := 1, sleep := 0 }
  m := { work := 1000, sleep := 0 }
  l := { work := 2000, sleep := 0 }
  el := 0
  uh := 0
  um := 0
  ph0 := 835
  pm0 := 715000
  done := 0

def rts : Veil.RelationalTransitionSystem Unit Sys Label where
  assumptions := fun _ => True
  init := fun _ s => s = init
  tr := fun _ s l s' => Step l s s'

def tickA : Lentil.action Sys := fun s s' => Step .tick s s'
def releaseLA : Lentil.action Sys := fun s s' => Step .releaseL s s'

/-! ## The invariant -/

def TaskOk (C S : Nat) (t : Task) : Prop := t.work ≤ C ∧ t.sleep ≤ S ∧ (0 < t.work → t.sleep = 0)

structure Inv (s : Sys) : Prop where
  h : TaskOk 1 835 s.h
  m : TaskOk 1000 715 s.m
  l : TaskOk 2000 1007 s.l
  acct : 0 < s.l.work →
    s.el = s.uh + s.um + (2000 - s.l.work) ∧
    s.uh * 836 + potH s.h ≤ s.el * 1 + s.ph0 ∧ s.ph0 ≤ 835 ∧
    s.um * 1715 + potM s.m ≤ s.el * 1000 + s.pm0 ∧ s.pm0 ≤ 715000

theorem advance_ok {C S : Nat} {t : Task} {run : Bool} (_hS : 0 < S) (ht : TaskOk C S t)
    (hrun : run = true → 0 < t.work) : TaskOk C S (advance S t run) := by
  obtain ⟨h1, h2, h3⟩ := ht
  unfold advance TaskOk
  split_ifs <;> simp_all <;> omega

theorem potH_le (t : Task) (ht : TaskOk 1 835 t) : potH t ≤ 835 := by
  obtain ⟨h1, h2, -⟩ := ht; unfold potH; split_ifs <;> omega

theorem potM_le (t : Task) (ht : TaskOk 1000 715 t) : potM t ≤ 715000 := by
  obtain ⟨h1, h2, -⟩ := ht; unfold potM; split_ifs <;> omega

/-- Running costs `high` `C + S` of potential, waiting adds at most `C`. -/
theorem potH_step (t : Task) (run : Bool) (ht : TaskOk 1 835 t) (hrun : run = true → 0 < t.work) :
    (if run then 836 else 0) + potH (advance 835 t run) ≤ 1 + potH t := by
  obtain ⟨h1, h2, h3⟩ := ht
  unfold potH advance
  cases run <;> simp only [Bool.false_eq_true, ite_false, ite_true] <;> split_ifs <;> simp_all <;> omega

theorem potM_step (t : Task) (run : Bool) (ht : TaskOk 1000 715 t) (hrun : run = true → 0 < t.work) :
    (if run then 1715 else 0) + potM (advance 715 t run) ≤ 1000 + potM t := by
  obtain ⟨h1, h2, h3⟩ := ht
  unfold potM advance
  cases run <;> simp only [Bool.false_eq_true, ite_false, ite_true] <;> split_ifs <;> simp_all <;> omega

set_option maxRecDepth 20000 in
theorem tick_inv (s : Sys) (hi : Inv s) : Inv (tickS s) := by
  obtain ⟨hh, hm, hl, hacct⟩ := hi
  have rh : runH s = true → 0 < s.h.work := by simp [runH]
  have rm : runM s = true → 0 < s.m.work := fun h => by simp [runM, runH] at h; omega
  have rl : runL s = true → 0 < s.l.work := fun h => by simp [runL, runM, runH] at h; omega
  refine ⟨advance_ok (by decide) hh rh, advance_ok (by decide) hm rm, advance_ok (by decide) hl rl, ?_⟩
  intro hw'
  -- `low` had work: it cannot gain work in a tick.
  have hw : 0 < s.l.work := by
    by_contra h0
    have : s.l.work = 0 := by omega
    have hr : runL s = false := by simp [runL, this]
    simp only [tickS, advance, hr, this, Bool.false_eq_true, ite_false] at hw'
    split_ifs at hw' <;> simp_all
  obtain ⟨a1, a2, a3, a4, a5⟩ := hacct hw
  have ph := potH_step s.h (runH s) hh rh
  have pm := potM_step s.m (runM s) hm rm
  -- Exactly one task runs, since `low` has work.
  have one : (if runH s then 1 else 0) + (if runM s then 1 else 0) + (if runL s then 1 else 0) = 1 := by
    simp only [runL, runM, runH]
    by_cases x : 0 < s.h.work <;> by_cases y : 0 < s.m.work <;> simp [x, y, hw]
  have lw : (advance 1007 s.l (runL s)).work + (if runL s then 1 else 0) = s.l.work := by
    unfold advance
    cases runL s <;> simp only [Bool.false_eq_true, ite_false, ite_true] <;> split_ifs <;> (try simp_all) <;> omega
  obtain ⟨hl1, -, -⟩ := hl
  simp only [tickS]
  revert one lw ph pm
  cases runH s <;> cases runM s <;> cases runL s <;>
    simp only [Bool.false_eq_true, ite_false, ite_true] <;> intro one lw ph pm <;>
    refine ⟨?_, ?_, a3, ?_, a5⟩ <;> omega

theorem step_inv {lb : Label} {s s' : Sys} (h : Step lb s s') (hi : Inv s) : Inv s' := by
  cases h with
  | tick => exact tick_inv s hi
  | releaseH s hr =>
    obtain ⟨hh, hm, hl, hacct⟩ := hi
    refine ⟨⟨by simp, by simp, by simp⟩, hm, hl, fun hw => ?_⟩
    obtain ⟨a1, a2, a3, a4, a5⟩ := hacct hw
    refine ⟨a1, ?_, a3, a4, a5⟩
    simp only [potH] at a2 ⊢; simp [hr.1, hr.2] at a2 ⊢; omega
  | releaseM s hr =>
    obtain ⟨hh, hm, hl, hacct⟩ := hi
    refine ⟨hh, ⟨by simp, by simp, by simp⟩, hl, fun hw => ?_⟩
    obtain ⟨a1, a2, a3, a4, a5⟩ := hacct hw
    refine ⟨a1, a2, a3, ?_, a5⟩
    simp only [potM] at a4 ⊢; simp [hr.1, hr.2] at a4 ⊢; omega
  | releaseL s hr =>
    obtain ⟨hh, hm, hl, -⟩ := hi
    exact ⟨hh, hm, ⟨by simp [releaseLS], by simp [releaseLS], by simp [releaseLS]⟩, fun _ =>
      ⟨by simp [releaseLS], by simp [releaseLS], potH_le _ hh, by simp [releaseLS], potM_le _ hm⟩⟩

theorem init_inv : Inv init :=
  ⟨⟨by decide, by decide, by decide⟩, ⟨by decide, by decide, by decide⟩,
   ⟨by decide, by decide, by decide⟩, fun _ => by simp [init, potH, potM]⟩

theorem always_inv (e : Lentil.exec Sys)
    (hInit : rts.init () (e 0))
    (hNext : ∀ n, rts.next () (e n) (e (n + 1)) ∨ e (n + 1) = e n) : ∀ n, Inv (e n) := by
  intro n
  induction n with
  | zero => have h0 : e 0 = init := hInit; rw [h0]; exact init_inv
  | succ n ih =>
    rcases hNext n with ⟨lb, hs⟩ | heq
    · exact step_inv hs ih
    · rw [heq]; exact ih

set_option maxRecDepth 20000 in
/-- While a round of `low` is unfinished, fewer than `LOW_RESPONSE_MS` ms
have passed since it was released. -/
theorem always_bounded (e : Lentil.exec Sys)
    (hInit : rts.init () (e 0))
    (hNext : ∀ n, rts.next () (e n) (e (n + 1)) ∨ e (n + 1) = e n) :
    Lentil.always (Lentil.state_pred (fun s => 0 < s.l.work → s.el < LOW_RESPONSE_MS.val)) e 0 := by
  intro n
  simp only [Lentil.state_pred, Nat.zero_add]
  intro hw
  obtain ⟨-, -, ⟨hl, -, -⟩, hacct⟩ := always_inv e hInit hNext n
  obtain ⟨a1, a2, a3, a4, a5⟩ := hacct hw
  refine bound_arith _ (e n).uh (e n).um (2000 - (e n).l.work) a1 ?_ ?_ ?_
  · rw [lw_val]; omega
  · rw [hw_val, hs_val]; omega
  · rw [mw_val, ms_val]; omega

/-! ## Liveness -/

theorem wf_fires {a : Lentil.action Sys} {e : Lentil.exec Sys} (hf : Lentil.weak_fairness a e 0)
    (j : Nat) (hen : ∀ n, j ≤ n → Lentil.enabled a (e n)) : ∃ n, j ≤ n ∧ a (e n) (e (n + 1)) := by
  have en : ∀ d, Lentil.tl_enabled a e (0 + j + d) := fun d => by
    simpa [Lentil.tl_enabled, Lentil.state_pred, Nat.zero_add] using hen (j + d) (by omega)
  obtain ⟨d, hd⟩ := hf j en
  exact ⟨j + d, by omega, by simpa [Lentil.action_pred, Nat.zero_add] using hd⟩

theorem tick_of {s s' : Sys} (h : Step .tick s s') : s' = tickS s := by
  generalize hl : Label.tick = l at h
  cases h with
  | tick => rfl
  | releaseH => cases hl
  | releaseM => cases hl
  | releaseL => cases hl

theorem step_done {lb : Label} {s s' : Sys} (h : Step lb s s') : s.done ≤ s'.done := by
  cases h with
  | tick => simp only [tickS]; omega
  | _ => exact Nat.le_refl _

theorem up_from {f : Nat → Nat} (a : Nat) (h : ∀ n, a ≤ n → f n ≤ f (n + 1)) :
    ∀ b, a ≤ b → f a ≤ f b := by
  intro b hab
  obtain ⟨d, rfl⟩ := Nat.exists_eq_add_of_le hab
  clear hab
  induction d with
  | zero => exact le_refl _
  | succ d ih => exact le_trans ih (h (a + d) (by omega))

theorem down_from {f : Nat → Nat} (a : Nat) (h : ∀ n, a ≤ n → f (n + 1) ≤ f n) :
    ∀ b, a ≤ b → f b ≤ f a := by
  intro b hab
  obtain ⟨d, rfl⟩ := Nat.exists_eq_add_of_le hab
  clear hab
  induction d with
  | zero => exact le_refl _
  | succ d ih => exact le_trans (h (a + d) (by omega)) ih

theorem releaseL_of {s s' : Sys} (h : Step .releaseL s s') : s' = releaseLS s := by
  generalize hl : Label.releaseL = l at h
  cases h with
  | releaseL => rfl
  | tick => cases hl
  | releaseH => cases hl
  | releaseM => cases hl

/-- A tick moves the ghost clock, so a release is not one. -/
theorem not_tick_el {s s' : Sys} (h : Step .tick s s') (he : s'.el = s.el) : False := by
  have := congrArg Sys.el (tick_of h); simp [tickS] at this; omega

/-- A step of the execution, stutters included. -/
def Next (s s' : Sys) : Prop := (∃ lb, Step lb s s') ∨ s' = s

/-- While `low` has work, the ghost clock only moves forward, by one per tick. -/
theorem awake_el {s s' : Sys} (h : Next s s') (hw : 0 < s.l.work) :
    s.el ≤ s'.el ∧ (Step .tick s s' → s'.el = s.el + 1) := by
  rcases h with ⟨lb, h⟩ | rfl
  · cases h with
    | tick => exact ⟨by simp [tickS], fun _ => rfl⟩
    | releaseH => exact ⟨le_refl _, fun h => (not_tick_el h rfl).elim⟩
    | releaseM => exact ⟨le_refl _, fun h => (not_tick_el h rfl).elim⟩
    | releaseL _ hr => omega
  · exact ⟨le_refl _, fun h => (not_tick_el h rfl).elim⟩

/-- `low` loses its work only by finishing a round. -/
theorem finish {s s' : Sys} (h : Next s s') (hw : 0 < s.l.work) (hw' : s'.l.work = 0) :
    s'.done = s.done + 1 := by
  rcases h with ⟨lb, h⟩ | rfl
  · cases h with
    | tick =>
      simp only [tickS, advance] at hw' ⊢
      by_cases r : runL s = true
      · simp only [r, ite_true] at hw' ⊢
        split_ifs at hw' with h1 <;> simp_all; omega
      · simp only [Bool.not_eq_true] at r
        simp only [r, Bool.false_eq_true, ite_false] at hw'
        split_ifs at hw' <;> simp_all
    | releaseH => simp_all
    | releaseM => simp_all
    | releaseL _ hr => omega
  · omega

/-- Asleep, `low` either wakes or sleeps less after a tick, and only
`releaseL` gives it work. -/
theorem asleep_step {s s' : Sys} (h : Next s s') (hw : s.l.work = 0) :
    (0 < s'.l.work ∧ Step .releaseL s s') ∨
    (s'.l.work = 0 ∧ s'.l.sleep ≤ s.l.sleep ∧ (Step .tick s s' → s'.l.sleep = s.l.sleep - 1)) := by
  rcases h with ⟨lb, h⟩ | rfl
  · cases h with
    | tick =>
      right
      have r : runL s = false := by simp [runL, hw]
      simp only [tickS, advance, r, Bool.false_eq_true, ite_false]
      refine ⟨?_, ?_, fun _ => ?_⟩ <;> split_ifs <;> simp_all
    | releaseH s hr => right; exact ⟨hw, le_refl _, fun h => (not_tick_el h rfl).elim⟩
    | releaseM s hr => right; exact ⟨hw, le_refl _, fun h => (not_tick_el h rfl).elim⟩
    | releaseL s hr => left; exact ⟨by simp [releaseLS], Step.releaseL s hr⟩
  · right; exact ⟨hw, le_refl _, fun h => (not_tick_el h rfl).elim⟩

theorem tick_enabled (s : Sys) : Lentil.enabled tickA s := ⟨_, Step.tick s⟩

/-- From any point, `low` finishes another round. -/
theorem progress (e : Lentil.exec Sys)
    (hInit : rts.init () (e 0))
    (hNext : ∀ n, rts.next () (e n) (e (n + 1)) ∨ e (n + 1) = e n)
    (hFairT : Lentil.weak_fairness tickA e 0)
    (hFairL : Lentil.weak_fairness releaseLA e 0) (j : Nat) :
    ∃ n, j ≤ n ∧ (e j).done + 1 ≤ (e n).done := by
  have nx : ∀ n, Next (e n) (e (n + 1)) := fun n => hNext n
  have mono : ∀ a b, a ≤ b → (e a).done ≤ (e b).done := fun a =>
    up_from (f := fun n => (e n).done) a (fun n _ => by
      rcases nx n with ⟨lb, h⟩ | heq
      · exact step_done h
      · show (e n).done ≤ (e (n + 1)).done
        rw [heq])
  -- Phase a: `low` gets work at some `n1 ≥ j`.
  have wake : ∃ n1, j ≤ n1 ∧ 0 < (e n1).l.work := by
    by_contra hno
    push Not at hno
    have asleep : ∀ n, j ≤ n → (e n).l.work = 0 := fun n hn => by have := hno n hn; omega
    -- Its sleep only shrinks, and every tick shrinks it until it is due.
    have shrink : ∀ n, j ≤ n → (e (n + 1)).l.sleep ≤ (e n).l.sleep ∧
        (Step .tick (e n) (e (n + 1)) → (e (n + 1)).l.sleep = (e n).l.sleep - 1) := by
      intro n hn
      rcases asleep_step (nx n) (asleep n hn) with ⟨h, -⟩ | ⟨-, h1, h2⟩
      · have := asleep (n + 1) (by omega); omega
      · exact ⟨h1, h2⟩
    have due : ∃ n2, j ≤ n2 ∧ (e n2).l.sleep = 0 := by
      have key : ∀ k, (∃ n, j ≤ n ∧ (e n).l.sleep + k ≤ (e j).l.sleep) ∨
          (∃ n, j ≤ n ∧ (e n).l.sleep = 0) := by
        intro k
        induction k with
        | zero => exact Or.inl ⟨j, le_refl _, by omega⟩
        | succ k ih =>
          rcases ih with ⟨n, hn, hk⟩ | h
          · obtain ⟨n', hn', ht⟩ := wf_fires hFairT n (fun m _ => tick_enabled _)
            have down : ∀ b, n ≤ b → (e b).l.sleep ≤ (e n).l.sleep :=
              down_from (f := fun m => (e m).l.sleep) n (fun m hm => (shrink m (by omega)).1)
            by_cases hz : (e n').l.sleep = 0
            · exact Or.inr ⟨n', by omega, hz⟩
            · have := (shrink n' (by omega)).2 ht
              have := down n' hn'
              exact Or.inl ⟨n' + 1, by omega, by omega⟩
          · exact Or.inr h
      rcases key ((e j).l.sleep + 1) with ⟨n, -, h⟩ | h
      · omega
      · exact h
    obtain ⟨n2, hn2, hz⟩ := due
    -- Due and never released: `releaseL` stays enabled, so it fires.
    have stays : ∀ n, n2 ≤ n → (e n).l.sleep = 0 := fun n hn => by
      have : (e n).l.sleep ≤ (e n2).l.sleep :=
        down_from (f := fun m => (e m).l.sleep) n2 (fun m hm => (shrink m (by omega)).1) n hn
      omega
    obtain ⟨n, hn, hs⟩ := wf_fires hFairL n2 (fun n hn =>
      ⟨_, Step.releaseL (e n) ⟨asleep n (by omega), stays n hn⟩⟩)
    have h1 := releaseL_of (s := e n) (s' := e (n + 1)) hs
    have := asleep (n + 1) (by omega)
    rw [h1] at this; simp [releaseLS] at this
  obtain ⟨n1, hjn1, hw1⟩ := wake
  -- Phase b: with work forever, the ghost clock would pass the bound.
  have hB := always_bounded e hInit hNext
  have bnd : ∀ n, 0 < (e n).l.work → (e n).el < 5812 := fun n hw => by
    have := hB n; simp only [Lentil.state_pred, Nat.zero_add, bound_val] at this; exact this hw
  have ends : ∃ n, n1 ≤ n ∧ (e n).l.work = 0 := by
    by_contra hno
    push Not at hno
    have awake : ∀ n, n1 ≤ n → 0 < (e n).l.work := fun n hn => by have := hno n hn; omega
    have grow : ∀ k, ∃ n, n1 ≤ n ∧ (e n1).el + k ≤ (e n).el := by
      intro k
      induction k with
      | zero => exact ⟨n1, le_refl _, le_refl _⟩
      | succ k ih =>
        obtain ⟨n, hn, hk⟩ := ih
        obtain ⟨n', hn', ht⟩ := wf_fires hFairT n (fun m _ => tick_enabled _)
        have up : ∀ b, n ≤ b → (e n).el ≤ (e b).el :=
          up_from (f := fun m => (e m).el) n (fun m hm => (awake_el (nx m) (awake m (by omega))).1)
        have := (awake_el (nx n') (awake n' (by omega))).2 ht
        have := up n' hn'
        exact ⟨n' + 1, by omega, by omega⟩
    obtain ⟨n, hn, hk⟩ := grow 5812
    have := bnd n (awake n hn)
    omega
  -- The first time it has no work, it has just finished a round.
  obtain ⟨n, hn, hz⟩ := ends
  have first : ∀ m, n1 ≤ m → (∀ i, n1 ≤ i → i ≤ m → 0 < (e i).l.work) ∨
      (e n1).done + 1 ≤ (e m).done := by
    intro m hm
    obtain ⟨d, rfl⟩ := Nat.exists_eq_add_of_le hm
    induction d with
    | zero =>
      left; intro i h1 h2
      have : i = n1 := by omega
      subst this; exact hw1
    | succ d ih =>
      rcases ih (by omega) with h | h
      · by_cases hw : 0 < (e (n1 + d + 1)).l.work
        · left; intro i h1 h2
          rcases Nat.lt_or_ge i (n1 + d + 1) with hi | hi
          · exact h i h1 (by omega)
          · have : i = n1 + d + 1 := by omega
            subst this; exact hw
        · right
          have := finish (nx (n1 + d)) (h _ (by omega) (le_refl _)) (by omega)
          have := mono n1 (n1 + d) (by omega)
          rw [← Nat.add_assoc]; omega
      · right; exact le_trans h (mono _ _ (by omega))
  rcases first n hn with h | h
  · have := h n hn (le_refl _); omega
  · exact ⟨n, by omega, le_trans (by have := mono j n1 hjn1; omega) h⟩

/-- If milliseconds keep passing and `low`'s timer fires once due, `low`
finishes infinitely many rounds, whatever `high` and `med` do. -/
theorem low_finishes_forever (e : Lentil.exec Sys)
    (hInit : rts.init () (e 0))
    (hNext : ∀ n, rts.next () (e n) (e (n + 1)) ∨ e (n + 1) = e n)
    (hFairT : Lentil.weak_fairness tickA e 0)
    (hFairL : Lentil.weak_fairness releaseLA e 0) :
    ∀ N : Nat, Lentil.eventually (Lentil.state_pred (fun s => N ≤ s.done)) e 0 := by
  intro N
  induction N with
  | zero => exact ⟨0, by simp [Lentil.state_pred]⟩
  | succ N ih =>
    obtain ⟨k, hk⟩ := ih
    simp only [Lentil.state_pred, Nat.zero_add] at hk
    obtain ⟨n, -, hn⟩ := progress e hInit hNext hFairT hFairL k
    exact ⟨n, by simp only [Lentil.state_pred, Nat.zero_add]; omega⟩

end MultiprioTemporal
