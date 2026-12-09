import H5iAppLib.Device
/-!
# Tasks watching the device engine

A model of tasks that follow the device engine's commits through
`DeviceEngine::changed_with(&mut seen, f)` (an actuator copying pin levels,
say), interleaved with the engine's writes at the granularity of its
critical sections:

| step | `DeviceEngine` |
|---|---|
| `publish` | a device step (`H5iAppLib.Device.Step`) under the write lock; a commit flips the snapshot slot |
| `notify` | `notify`: `version += 1`, every registered waker woken |
| `check t` | task `t` polls: inside the watch lock, `version ≠ seen` sets `seen := version` (then `read t`), otherwise registers its waker |
| `read t` | task `t` reads `f` of the committed snapshot (snapshot lock) |
| `done t` | task `t` acted on its value and calls `changed_with` again |
| `reset` | a reset: the engine restores, tasks start over with `f` of the restored snapshot |

Between `publish` and `notify` the writer still holds the write lock, so no
other write starts (`publish` needs `¬ pending`). Anything may interleave
between the other steps: interrupt handlers, other tasks, other cores.

Commits may be coalesced: a task busy acting on one value sees only the
latest commit when it next polls. What is proven:

- `Reachable.values`: every value a task acts on is `f` of a snapshot some
  serial run of the kernel reaches, so every `Run.inv` invariant holds of it;
- `Reachable.no_lost_wakeup`: a task waiting in `changed_with` while no
  commit is being published already holds `f` of the committed snapshot. A
  commit is never missed, only intermediate ones skipped.

Trusted (A6, with the engine): that `changed_with` and the engine's write
path take exactly these steps; and that a task does not miss exactly a
multiple of 2³² commits between two polls (`version` is a wrapping `u32`;
here a `Nat`).
-/
open Aeneas Aeneas.Std Result

namespace H5iAppLib.Device.Tasks

/-- Where a task is in its loop around `changed_with`. -/
inductive Phase
  /-- Polling `changed_with`: next, `check`. -/
  | polling
  /-- `seen` updated, about to read the snapshot. -/
  | reading
  /-- Waker registered: woken by the next `notify`. -/
  | waiting
  /-- Acting on its value. -/
  | busy
  deriving DecidableEq

/-- A task: the version it saw, where it is, and the value it holds. -/
structure Task (O : Type) where
  seen : Nat
  phase : Phase
  value : O

/-- The engine and its tasks. -/
structure Sys (S Key P C R T O : Type) where
  dev : State S Key P C R
  version : Nat
  /-- Published, not yet notified. -/
  pending : Bool
  tasks : T → Task O

variable {P S C WS R E Key T O : Type} [DecidableEq T]

/-- What `notify` does to a task: a waiting one polls again. -/
def wake (w : Task O) : Task O :=
  if w.phase = .waiting then { w with phase := .polling } else w

/-- A poll at version `v`: a new version is taken (then read), the same one
registers the waker. -/
def poll (v : Nat) (w : Task O) : Task O :=
  if v ≠ w.seen then { w with seen := v, phase := .reading } else { w with phase := .waiting }

/-- The read: the task now holds `x`, and acts on it. -/
def got (x : O) (w : Task O) : Task O := { w with phase := .busy, value := x }

/-- Done acting: poll again. -/
def again (w : Task O) : Task O := { w with phase := .polling }

@[simp] theorem wake_seen (w : Task O) : (wake w).seen = w.seen := by
  unfold wake; split <;> rfl

@[simp] theorem wake_value (w : Task O) : (wake w).value = w.value := by
  unfold wake; split <;> rfl

section
variable (transition : P → S → C → Result (core.result.Result (WS × R) E))
  (apply : S → WS → S) (Stamp : P → P → Prop) (init : S) (f : S → O)

/-- The device after a reset: what `restore` loads. -/
def restored (d : State S Key P C R) : State S Key P C R :=
  { snap := (d.saved.map Prod.fst).getD init, saved := d.saved,
    replies := (d.saved.map Prod.snd).getD [] }

/-- The engine and its tasks at boot. -/
def initial : Sys S Key P C R T O :=
  { dev := Device.initial init, version := 0, pending := false,
    tasks := fun _ => ⟨0, .busy, f init⟩ }

/-- One step of the engine or of one task (see the table above). -/
inductive Step : Sys S Key P C R T O → Sys S Key P C R T O → Prop
  | publish {s : Sys S Key P C R T O} {d'} :
      s.pending = false → Device.Step transition apply Stamp init s.dev d' →
      Step s { s with dev := d', pending := true }
  | notify {s : Sys S Key P C R T O} :
      s.pending = true →
      Step s { s with pending := false, version := s.version + 1, tasks := fun t => wake (s.tasks t) }
  | check {s : Sys S Key P C R T O} (t : T) :
      (s.tasks t).phase = .polling →
      Step s { s with tasks := Function.update s.tasks t (poll s.version (s.tasks t)) }
  | read {s : Sys S Key P C R T O} (t : T) :
      (s.tasks t).phase = .reading →
      Step s { s with tasks := Function.update s.tasks t (got (f s.dev.snap) (s.tasks t)) }
  | done {s : Sys S Key P C R T O} (t : T) :
      (s.tasks t).phase = .busy →
      Step s { s with tasks := Function.update s.tasks t (again (s.tasks t)) }
  | reset {s : Sys S Key P C R T O} :
      Step s { dev := restored init s.dev, version := 0, pending := false,
               tasks := fun _ => ⟨0, .busy, f (restored init s.dev).snap⟩ }

/-- States the engine and its tasks reach from `initial`. -/
inductive Reachable : Sys S Key P C R T O → Prop
  | init : Reachable (initial init f)
  | step {s s'} : Reachable s → Step transition apply Stamp init f s s' → Reachable s'

/-- What every reachable state satisfies. -/
structure Inv (s : Sys S Key P C R T O) : Prop where
  dev : Device.Reachable transition apply Stamp init s.dev
  seen_le : ∀ t, (s.tasks t).seen ≤ s.version
  current : s.pending = false → ∀ t, (s.tasks t).seen = s.version →
    (s.tasks t).phase ≠ .reading → (s.tasks t).value = f s.dev.snap
  values : ∀ t, ∃ x, RunReached transition apply init x ∧ (s.tasks t).value = f x

end

variable {transition : P → S → C → Result (core.result.Result (WS × R) E)}
  {apply : S → WS → S} {Stamp : P → P → Prop} {init : S} {f : S → O}

/-- A device step from `d` to `restored init d`: a reset. -/
theorem restored_step (d : State S Key P C R) :
    Device.Step transition apply Stamp init d (restored init d) :=
  Device.Step.reset

/-- Every step keeps `Inv`. -/
theorem Step.inv {s s' : Sys S Key P C R T O}
    (hs : Step transition apply Stamp init f s s') (h : Inv transition apply Stamp init f s) :
    Inv transition apply Stamp init f s' := by
  cases hs with
  | publish _ hd =>
    exact ⟨h.dev.step hd, h.seen_le, fun hp => by simp at hp, h.values⟩
  | notify _ =>
    refine ⟨h.dev, fun t => ?_, fun _ t ht => ?_, fun t => ?_⟩
    · simpa using Nat.le_succ_of_le (h.seen_le t)
    · have := h.seen_le t
      simp only [wake_seen] at ht; omega
    · obtain ⟨x, hx, hv⟩ := h.values t
      exact ⟨x, hx, by simpa using hv⟩
  | check t hp =>
    refine ⟨h.dev, fun u => ?_, fun hpend u hu hr => ?_, fun u => ?_⟩
    · by_cases hut : u = t
      · subst hut; simp only [Function.update_self, poll]; split
        · exact le_refl _
        · exact h.seen_le u
      · simp [Function.update_of_ne hut, h.seen_le u]
    · by_cases hut : u = t
      · subst hut
        by_cases hne : s.version = (s.tasks u).seen
        · simp only [Function.update_self, poll, hne, ne_eq, not_true_eq_false, if_false] at hu hr ⊢
          exact h.current hpend u hne.symm (by rw [hp]; simp)
        · simp [Function.update_self, poll, hne] at hr
      · simp only [Function.update_of_ne hut] at hu hr ⊢
        exact h.current hpend u hu hr
    · obtain ⟨x, hx, hv⟩ := h.values u
      refine ⟨x, hx, ?_⟩
      by_cases hut : u = t
      · subst hut; simp only [Function.update_self, poll]; split <;> exact hv
      · simp [Function.update_of_ne hut, hv]
  | read t _ =>
    refine ⟨h.dev, fun u => ?_, fun hpend u hu hr => ?_, fun u => ?_⟩
    · by_cases hut : u = t
      · subst hut; simpa [got] using h.seen_le u
      · simp [Function.update_of_ne hut, h.seen_le u]
    · by_cases hut : u = t
      · subst hut; simp [got]
      · simp only [Function.update_of_ne hut] at hu hr ⊢
        exact h.current hpend u hu hr
    · by_cases hut : u = t
      · subst hut; exact ⟨_, h.dev.sound.snap, by simp [got]⟩
      · simpa [Function.update_of_ne hut] using h.values u
  | done t hp =>
    refine ⟨h.dev, fun u => ?_, fun hpend u hu hr => ?_, fun u => ?_⟩
    · by_cases hut : u = t
      · subst hut; simpa [again] using h.seen_le u
      · simp [Function.update_of_ne hut, h.seen_le u]
    · by_cases hut : u = t
      · subst hut
        simp only [Function.update_self, again] at hu ⊢
        exact h.current hpend u hu (by rw [hp]; simp)
      · simp only [Function.update_of_ne hut] at hu hr ⊢
        exact h.current hpend u hu hr
    · by_cases hut : u = t
      · subst hut; simpa [again] using h.values u
      · simpa [Function.update_of_ne hut] using h.values u
  | reset =>
    have hd := h.dev.step (restored_step (transition := transition) (apply := apply) (Stamp := Stamp) s.dev)
    exact ⟨hd, fun _ => le_refl _, fun _ _ _ _ => rfl, fun _ => ⟨_, hd.sound.snap, rfl⟩⟩

/-- Every reachable state satisfies `Inv`. -/
theorem Reachable.inv {s : Sys S Key P C R T O}
    (h : Reachable transition apply Stamp init f s) : Inv transition apply Stamp init f s := by
  induction h with
  | init =>
    exact ⟨Device.Reachable.init, fun _ => le_refl _, fun _ _ _ _ => rfl,
      fun _ => ⟨init, ⟨[], Run.nil⟩, rfl⟩⟩
  | step _ hs ih => exact hs.inv ih

/-- Every value a task acts on is `f` of a snapshot some serial run of the
kernel reaches: an invariant of every run (`Run.inv`) holds of it. -/
theorem Reachable.values {s : Sys S Key P C R T O} (h : Reachable transition apply Stamp init f s)
    (I : S → Prop) (hI : ∀ x evs, Run transition id apply init x evs → I x) (t : T) :
    ∃ x, I x ∧ (s.tasks t).value = f x := by
  obtain ⟨x, ⟨evs, hr⟩, hv⟩ := h.inv.values t
  exact ⟨x, hI x evs hr, hv⟩

/-- A waiting task saw the current version: versions change only by
`notify`, which wakes every waiting task. -/
theorem Reachable.waiting_seen {s : Sys S Key P C R T O}
    (h : Reachable transition apply Stamp init f s) (t : T)
    (hw : (s.tasks t).phase = .waiting) : (s.tasks t).seen = s.version := by
  induction h with
  | init => simp [initial] at hw
  | step _ hs ih =>
    cases hs with
    | publish => exact ih hw
    | notify => simp only [wake] at hw; split at hw <;> simp_all
    | check u hpu =>
      by_cases hut : t = u
      · subst hut
        simp only [Function.update_self, poll] at hw ⊢
        split at hw
        · simp at hw
        · next hne => simp only [ne_eq, not_not] at hne; simp [hne]
      · simp only [Function.update_of_ne hut] at hw ⊢; exact ih hw
    | read u _ =>
      by_cases hut : t = u
      · subst hut; simp [got] at hw
      · simp only [Function.update_of_ne hut] at hw ⊢; exact ih hw
    | done u _ =>
      by_cases hut : t = u
      · subst hut; simp [again] at hw
      · simp only [Function.update_of_ne hut] at hw ⊢; exact ih hw
    | reset => simp at hw

/-- No lost wakeup: a task waiting in `changed_with`, while no commit is
being published, already holds `f` of the committed snapshot. Commits it
skipped were superseded; the latest one it has. -/
theorem Reachable.no_lost_wakeup {s : Sys S Key P C R T O}
    (h : Reachable transition apply Stamp init f s) (hp : s.pending = false) (t : T)
    (hw : (s.tasks t).phase = .waiting) : (s.tasks t).value = f s.dev.snap :=
  h.inv.current hp t (h.waiting_seen t hw) (by rw [hw]; simp)

end H5iAppLib.Device.Tasks
