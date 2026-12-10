import Aeneas
import Lentil
import H5iAppLib.DeviceTasks
import Veil.Core.Tools.ModelChecker.TransitionSystem

/-!
# The device engine and its tasks, as a Veil system (`H5iAppVeil.Embedded.Tasks`)

`H5iAppLib.Device.Tasks` (in `h5i-app-core`'s proofs) models
`DeviceEngine` with tasks following it through `changed_with`, interleaved
at the granularity of the engine's critical sections, and proves that tasks
act only on snapshots serial runs reach and never miss a commit. This module
makes that system a `Veil.RelationalTransitionSystem` (`tasksRTS`) and lifts
both theorems to Lentil's `□` on every execution, so a Veil temporal model
(the thermostat's, say) can rely on them instead of assuming an atomic
"actuator reads the latest snapshot" step.
-/

namespace H5iAppVeil.Embedded.Tasks

open Aeneas Aeneas.Std Result H5iAppLib.Device.Tasks

variable {P S C WS R E Key T O : Type} [DecidableEq T]

/-- `H5iAppLib.Device.Tasks.Step` as a Veil transition system. -/
def tasksRTS
    (transition : P → S → C → Result (core.result.Result (WS × R) E))
    (apply : S → WS → S) (Stamp : P → P → Prop) (init : S) (f : S → O) :
    Veil.RelationalTransitionSystem Unit (Sys S Key P C R T O) Unit where
  assumptions := fun _ => True
  init := fun _ s => s = initial init f
  tr := fun _ s _ s' => Step transition apply Stamp init f s s'

variable {transition : P → S → C → Result (core.result.Result (WS × R) E)}
  {apply : S → WS → S} {Stamp : P → P → Prop} {init : S} {f : S → O}

/-- Veil's reachable states of `tasksRTS` are the model's. -/
theorem reachable_of_veil {s : Sys S Key P C R T O}
    (h : (tasksRTS (Key := Key) (T := T) transition apply Stamp init f).reachable () s) :
    Reachable transition apply Stamp init f s := by
  induction h with
  | init s _ hinit => cases hinit; exact .init
  | step s s' _ hn ih =>
    obtain ⟨_, hs⟩ := hn
    exact .step ih hs

/-- A property of every reachable state holds at every point of every
execution. -/
theorem lentil_always {Q : Sys S Key P C R T O → Prop}
    (hQ : ∀ s, Reachable transition apply Stamp init f s → Q s)
    (e : Lentil.exec (Sys S Key P C R T O))
    (hInit : (tasksRTS (Key := Key) (T := T) transition apply Stamp init f).init () (e 0))
    (hNext : ∀ n, (tasksRTS transition apply Stamp init f).next () (e n) (e (n + 1)) ∨ e (n + 1) = e n) :
    Lentil.always (Lentil.state_pred Q) e 0 := by
  have hreach : ∀ k, (tasksRTS (Key := Key) (T := T) transition apply Stamp init f).reachable () (e k) := by
    intro k
    induction k with
    | zero => exact .init _ trivial hInit
    | succ n ih =>
      rcases hNext n with hn | heq
      · exact .step _ _ ih hn
      · rw [heq]; exact ih
  intro k
  simpa [Lentil.state_pred] using hQ _ (reachable_of_veil (hreach k))

/-- `□`: every value a task acts on is `f` of a snapshot keeping every
`Run.inv` invariant `I`. -/
theorem always_values (I : S → Prop)
    (hI : ∀ x evs, H5iAppLib.Run transition id apply init x evs → I x)
    (e : Lentil.exec (Sys S Key P C R T O))
    (hInit : (tasksRTS (Key := Key) (T := T) transition apply Stamp init f).init () (e 0))
    (hNext : ∀ n, (tasksRTS transition apply Stamp init f).next () (e n) (e (n + 1)) ∨ e (n + 1) = e n) :
    Lentil.always (Lentil.state_pred (fun s => ∀ t, ∃ x, I x ∧ (s.tasks t).value = f x)) e 0 :=
  lentil_always (fun _ h t => h.values I hI t) e hInit hNext

/-- `□`: a task waiting in `changed_with` while no commit is being published
holds `f` of the committed snapshot (no lost wakeup). -/
theorem always_current
    (e : Lentil.exec (Sys S Key P C R T O))
    (hInit : (tasksRTS (Key := Key) (T := T) transition apply Stamp init f).init () (e 0))
    (hNext : ∀ n, (tasksRTS transition apply Stamp init f).next () (e n) (e (n + 1)) ∨ e (n + 1) = e n) :
    Lentil.always (Lentil.state_pred (fun s => s.pending = false →
      ∀ t, (s.tasks t).phase = .waiting → (s.tasks t).value = f s.dev.snap)) e 0 :=
  lentil_always (fun _ h hp t hw => h.no_lost_wakeup hp t hw) e hInit hNext

end H5iAppVeil.Embedded.Tasks
