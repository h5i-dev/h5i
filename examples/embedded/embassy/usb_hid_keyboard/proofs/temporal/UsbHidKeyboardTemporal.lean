import Veil
import Aeneas
import UsbHidKeyboardKernel
import Proofs
import H5iAppVeil

/-!
# The host catches up with the button (`compositional`)

`../Proofs.lean` proves each kernel function: a failed write keeps the
report pending, a successful one syncs the kernel's view of the host. This
file puts the **extracted** functions in a loop with a model of the
firmware and the USB host, as a Veil transition system, and proves over
every infinite execution:

* `always_agrees` (safety): the kernel's view of the host (`hostDown`) is
  the host's real view, and the kernel's key state is the button's.
* `host_follows_button` (liveness): if the button eventually stays at `b`,
  bus resets eventually stop, and a write the firmware keeps retrying is
  eventually accepted (weak fairness of `sendOk`), then the host eventually
  sees `b` and keeps seeing it. Writes may fail any number of times.

The original example sends one report per edge and drops it when the write
fails, so a lost release leaves the key held on the host forever: the
liveness theorem is false for it.

Model, not proof: the firmware loop (`firmware/src/bin/usb_hid_keyboard.rs`)
takes one of these steps at a time; the host keeps the keys of the last
report it accepted and forgets them on a bus reset. The USB stack and the
interleaving of the firmware's futures are trusted.
-/

open Aeneas Aeneas.Std Result usb_hid_keyboard_kernel usb_hid_keyboard_kernel.Proofs

namespace UsbHidKeyboardTemporal

structure Sys where
  /-- The kernel's state, as the firmware keeps it. -/
  k : Keyboard
  /-- The physical button. -/
  button : Bool
  /-- Whether the host holds `a` down: the key byte of the last report it
  accepted since the last bus reset. -/
  host : Bool

/-- What the host reads from a report: byte 2 is `KEY_A`. -/
def keyOf (r : Array U8 8#usize) : Bool := (r.val.map (·.val))[2]? == some 4

inductive Label where
  | press (b : Bool)
  | sendOk
  | sendFail
  | reset

/-- One step of the firmware, each through the extracted kernel. -/
inductive Step : Label → Sys → Sys → Prop where
  /-- An edge of the button, passed to `on_button`. -/
  | press {s : Sys} {k' : Keyboard} (b : Bool) (h : on_button s.k b = ok k') :
      Step (.press b) s { s with k := k', button := b }
  /-- `pending` has a report; the host accepts it; `on_sent _ true`. -/
  | sendOk {s : Sys} {r : Array U8 8#usize} {k' : Keyboard}
      (hp : pending s.k = ok (some r)) (hs : on_sent s.k true = ok k') :
      Step .sendOk s { s with k := k', host := keyOf r }
  /-- `pending` has a report; the write fails; `on_sent _ false`. -/
  | sendFail {s : Sys} {r : Array U8 8#usize} {k' : Keyboard}
      (hp : pending s.k = ok (some r)) (hs : on_sent s.k false = ok k') :
      Step .sendFail s { s with k := k' }
  /-- A bus reset: the host forgets its keys; `on_reset`. -/
  | reset {s : Sys} {k' : Keyboard} (h : on_reset s.k = ok k') :
      Step .reset s { s with k := k', host := false }

def init : Sys := { k := INITIAL, button := false, host := false }

def rts : Veil.RelationalTransitionSystem Unit Sys Label where
  assumptions := fun _ => True
  init := fun _ s => s = init
  tr := fun _ s l s' => Step l s s'

def sendOkA : Lentil.action Sys := fun s s' => Step .sendOk s s'
def resetA : Lentil.action Sys := fun s s' => Step .reset s s'

def Agrees (s : Sys) : Prop := s.k.down = s.button ∧ hostDown s.k = s.host

/-- A pending report carries the key state. -/
theorem keyOf_pending {k : Keyboard} {r : Array U8 8#usize} (hp : pending k = ok (some r)) :
    keyOf r = k.down := by
  have h := H5iAppLib.post_of_ok (pending_iff k) hp
  rw [keyOf, h.2 r rfl]
  cases k.down <;> simp [reportN]

theorem pending_some (k : Keyboard) (h : hostDown k ≠ k.down) :
    ∃ r, pending k = ok (some r) := by
  obtain ⟨p, hp⟩ := H5iAppLib.ok_of (pending_iff k)
  have hpost := H5iAppLib.post_of_ok (pending_iff k) hp
  cases p with
  | none => exact absurd (hpost.1.mp rfl) h
  | some r => exact ⟨r, hp⟩

theorem step_agrees {l : Label} {s s' : Sys} (h : Step l s s') (ha : Agrees s) : Agrees s' := by
  obtain ⟨hd, hh⟩ := ha
  cases h with
  | press b hk =>
    simp only [on_button, ok.injEq] at hk; subst hk
    exact ⟨rfl, by simpa [hostDown] using hh⟩
  | sendOk hp hs =>
    simp only [on_sent, ite_true, ok.injEq] at hs; subst hs
    exact ⟨hd, by simp [hostDown, keyOf_pending hp]⟩
  | sendFail _ hs =>
    simp only [on_sent, Bool.false_eq_true, ite_false, ok.injEq] at hs; subst hs
    exact ⟨hd, hh⟩
  | reset hk =>
    simp only [on_reset, ok.injEq] at hk; subst hk
    exact ⟨hd, rfl⟩

/-- Safety: on every execution, the kernel's view of the host is right and
its key state is the button's. -/
theorem always_agrees (e : Lentil.exec Sys)
    (hInit : rts.init () (e 0))
    (hNext : ∀ n, rts.next () (e n) (e (n + 1)) ∨ e (n + 1) = e n) :
    Lentil.always (Lentil.state_pred Agrees) e 0 := by
  intro n
  simp only [Lentil.state_pred, Nat.zero_add]
  induction n with
  | zero =>
    have h0 : e 0 = init := hInit
    rw [h0]; simp [Agrees, init, INITIAL, hostDown]
  | succ n ih =>
    rcases hNext n with ⟨l, hs⟩ | heq
    · exact step_agrees hs ih
    · rw [heq]; exact ih

/-- From a state where the button is `b`, a step that is not a reset either
keeps the host's view or makes it `b`. -/
theorem step_host {l : Label} {s s' : Sys} (h : Step l s s') (ha : Agrees s)
    (hb : s'.button = b) (hr : l ≠ .reset) : s'.host = s.host ∨ s'.host = b := by
  obtain ⟨hd, _⟩ := ha
  cases h with
  | press _ hk => exact Or.inl rfl
  | sendOk hp _ => exact Or.inr (by simp only [keyOf_pending hp]; rw [hd]; exact hb)
  | sendFail _ _ => exact Or.inl rfl
  | reset _ => exact absurd rfl hr

theorem sendOk_host {s s' : Sys} (h : Step .sendOk s s') (ha : Agrees s) :
    s'.host = s.button := by
  generalize hl : Label.sendOk = l at h
  cases h with
  | sendOk hp _ => simp only [keyOf_pending hp]; exact ha.1
  | press => cases hl
  | sendFail => cases hl
  | reset => cases hl

/-- Liveness: if the button eventually stays at `b`, resets eventually
stop, and a retried write is eventually accepted, the host eventually sees
`b` for good. -/
theorem host_follows_button (e : Lentil.exec Sys)
    (hInit : rts.init () (e 0))
    (hNext : ∀ n, rts.next () (e n) (e (n + 1)) ∨ e (n + 1) = e n)
    (hFair : Lentil.weak_fairness sendOkA e 0)
    (b : Bool)
    (hStable : Lentil.eventually (Lentil.always (Lentil.state_pred (fun s => s.button = b))) e 0)
    (hQuiet : Lentil.eventually (Lentil.always (Lentil.tl_not (Lentil.action_pred resetA))) e 0) :
    Lentil.eventually (Lentil.always (Lentil.state_pred (fun s => s.host = b))) e 0 := by
  have hAg := always_agrees e hInit hNext
  have ag : ∀ n, Agrees (e n) := fun n => by simpa [Lentil.state_pred] using hAg n
  obtain ⟨K1, h1⟩ := hStable
  obtain ⟨K2, h2⟩ := hQuiet
  have btn : ∀ n, K1 ≤ n → (e n).button = b := fun n hn => by
    obtain ⟨d, rfl⟩ := Nat.exists_eq_add_of_le hn
    simpa [Lentil.state_pred] using h1 d
  have quiet : ∀ n, K2 ≤ n → ¬ Step .reset (e n) (e (n + 1)) := fun n hn => by
    obtain ⟨d, rfl⟩ := Nat.exists_eq_add_of_le hn
    simpa [Lentil.tl_not, Lentil.action_pred, resetA] using h2 d
  let K := K1 + K2
  -- After `K`, the host's view only ever moves to `b`.
  have moves : ∀ n, K ≤ n → (e (n + 1)).host = (e n).host ∨ (e (n + 1)).host = b := by
    intro n hn
    rcases hNext n with ⟨l, hs⟩ | heq
    · have hl : l ≠ .reset := by
        rintro rfl; exact quiet n (by omega) hs
      exact step_host hs (ag n) (btn (n + 1) (by omega)) hl
    · exact Or.inl (by rw [heq])
  -- It gets there: otherwise `sendOk` stays enabled and fairness fires it.
  have reach : ∃ j, K ≤ j ∧ (e j).host = b := by
    by_contra hno
    push Not at hno
    have en : ∀ d, Lentil.tl_enabled sendOkA e (0 + K + d) := by
      intro d
      simp only [Lentil.tl_enabled, Lentil.state_pred, Lentil.enabled, Nat.zero_add]
      have hj := hno (K + d) (by omega)
      obtain ⟨hd, hh⟩ := ag (K + d)
      have hne : hostDown (e (K + d)).k ≠ (e (K + d)).k.down := by
        rw [hh, hd, btn (K + d) (by omega)]; exact hj
      obtain ⟨r, hp⟩ := pending_some _ hne
      exact ⟨_, Step.sendOk (k' := { (e (K + d)).k with acked := some (e (K + d)).k.down }) hp rfl⟩
    obtain ⟨d, hd⟩ := hFair K en
    have hs : Step .sendOk (e (K + d)) (e (K + d + 1)) := by
      simpa [Lentil.action_pred, sendOkA, Nat.zero_add] using hd
    -- `sendOk` sets the host's view to the key state, which is `b`.
    exact hno (K + d + 1) (by omega)
      (by rw [sendOk_host hs (ag (K + d)), btn (K + d) (by omega)])
  obtain ⟨j, hKj, hj⟩ := reach
  refine ⟨j, fun m => ?_⟩
  simp only [Lentil.state_pred, Nat.zero_add]
  induction m with
  | zero => simpa using hj
  | succ m ih =>
    rcases moves (j + m) (by omega) with h | h
    · rw [← Nat.add_assoc, h]; exact ih
    · rw [← Nat.add_assoc]; exact h

end UsbHidKeyboardTemporal
