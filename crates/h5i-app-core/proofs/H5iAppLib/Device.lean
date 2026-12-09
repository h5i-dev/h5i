import H5iAppLib.Runs
/-!
# The device engine

A model of `h5i_app_embedded::kernel::DeviceEngine`, the engine a
microcontroller runs, and the theorem that it only ever holds states a `Run`
of the kernel reaches: whatever interleaving of requests, refusals, failed
saves, idempotent retries and resets the device goes through, the committed
snapshot, the stored snapshot and every reply it replays come from serial
runs of `transition`.

So an invariant proven with `Run.inv` holds on the device at all times
(`Reachable.inv`), including after a power cut, and a reply replayed for an
idempotency key is one the kernel gave on a reachable state
(`Reachable.replay`). The model's steps are the engine's, one per outcome of
`DeviceEngine::write` and `execute_keyed`, `restore` and eviction:

| step | `DeviceEngine` |
|---|---|
| `commit` | `write`: `transition` accepted on the committed snapshot, `apply`, `Store::save` returned `Ok`, published |
| `commitKeyed` | `execute_keyed` on an unknown key: `commit`, then `ReplyTable::keep` |
| `saveFailed` | `save` returned `Err`: nothing published; flash may hold the new snapshot or the old one |
| `forget` | `ReplyTable` evicting its oldest entries |
| `reset` | a reset: RAM lost, `restore` loads the stored snapshot, or the initial one |

Steps that change nothing are left out: a refusal, a read-only command (it
runs on the committed snapshot without writing), a replay and a conflict.

Trusted, with the Rust that runs these steps (A6): that the engine takes
exactly these steps, holding its write lock from `transition` to publishing;
and (A12) that the store loads what it last saved, or, after a failed save,
that or the snapshot it was saving. `Stamp a a'` relates the principal a
route authenticated to the one `transition` ran with (`Kernel::stamp`).
-/
open Aeneas Aeneas.Std Result

namespace H5iAppLib.Device

/-- A kept reply (`ReplyTable`): the key, the principal that sent it, the
command and the reply. -/
structure Entry (Key P C R : Type) where
  key : Key
  actor : P
  cmd : C
  reply : R

/-- What the engine holds: the committed snapshot (in RAM), what the store
would load, and the reply table (in RAM). -/
structure State (S Key P C R : Type) where
  snap : S
  saved : Option S
  replies : List (Entry Key P C R)

variable {P S C WS R E Key : Type}

section
variable (transition : P → S → C → Result (core.result.Result (WS × R) E))
  (apply : S → WS → S) (Stamp : P → P → Prop) (init : S)

/-- One step of the device engine (see the table above). -/
inductive Step : State S Key P C R → State S Key P C R → Prop
  | commit {st : State S Key P C R} {a c ws r} :
      transition a st.snap c = ok (.Ok (ws, r)) →
      Step st { st with snap := apply st.snap ws, saved := some (apply st.snap ws) }
  | commitKeyed {st : State S Key P C R} {k a a' c ws r} :
      Stamp a a' → transition a' st.snap c = ok (.Ok (ws, r)) →
      Step st { snap := apply st.snap ws, saved := some (apply st.snap ws),
                replies := ⟨k, a, c, r⟩ :: st.replies }
  | saveFailed {st : State S Key P C R} {a c ws r} (stored : Bool) :
      transition a st.snap c = ok (.Ok (ws, r)) →
      Step st { st with saved := if stored then some (apply st.snap ws) else st.saved }
  | forget {st : State S Key P C R} {kept} :
      kept.Sublist st.replies → Step st { st with replies := kept }
  | reset {st : State S Key P C R} :
      Step st { snap := st.saved.getD init, saved := st.saved, replies := [] }

/-- The engine at boot, before any store existed. -/
def initial : State S Key P C R := { snap := init, saved := none, replies := [] }

/-- States the engine reaches from `initial`. -/
inductive Reachable : State S Key P C R → Prop
  | init : Reachable (initial init)
  | step {st st'} : Reachable st → Step transition apply Stamp init st st' → Reachable st'

/-- A snapshot some serial run of the kernel reaches. -/
def RunReached (s : S) : Prop := ∃ evs, Run transition id apply init s evs

/-- A kept reply is one the kernel gave to the same (stamped) sender for the
same command on a state some run reaches. -/
def ReplyFired (e : Entry Key P C R) : Prop :=
  ∃ a' s ws, Stamp e.actor a' ∧ RunReached transition apply init s ∧
    transition a' s e.cmd = ok (.Ok (ws, e.reply))

/-- What every reachable state satisfies. -/
structure Sound (st : State S Key P C R) : Prop where
  snap : RunReached transition apply init st.snap
  saved : ∀ x, st.saved = some x → RunReached transition apply init x
  replies : ∀ e ∈ st.replies, ReplyFired transition apply Stamp init e

end

variable {transition : P → S → C → Result (core.result.Result (WS × R) E)}
  {apply : S → WS → S} {Stamp : P → P → Prop} {init : S}

/-- An accepted command on a reached snapshot reaches the applied one. -/
theorem RunReached.commit {s a c ws r} (h : RunReached transition apply init s)
    (ht : transition a s c = ok (.Ok (ws, r))) : RunReached transition apply init (apply s ws) := by
  obtain ⟨evs, hr⟩ := h
  exact ⟨_, Run.ok hr rfl ht⟩

/-- Every step keeps `Sound`. -/
theorem Step.sound {st st' : State S Key P C R}
    (hs : Step transition apply Stamp init st st') (h : Sound transition apply Stamp init st) :
    Sound transition apply Stamp init st' := by
  cases hs with
  | commit ht =>
    have hn := h.snap.commit ht
    exact ⟨hn, fun x hx => (by cases hx; exact hn), h.replies⟩
  | @commitKeyed k a a' c ws r hst ht =>
    have hn := h.snap.commit ht
    refine ⟨hn, fun x hx => (by cases hx; exact hn), fun e he => ?_⟩
    rcases List.mem_cons.1 he with rfl | he
    · exact ⟨a', st.snap, ws, hst, h.snap, ht⟩
    · exact h.replies e he
  | saveFailed stored ht =>
    refine ⟨h.snap, fun x hx => ?_, h.replies⟩
    cases stored
    · exact h.saved x hx
    · cases hx; exact h.snap.commit ht
  | forget hsub => exact ⟨h.snap, h.saved, fun e he => h.replies e (hsub.subset he)⟩
  | reset =>
    refine ⟨?_, h.saved, fun _ he => (by simp at he)⟩
    cases hx : st.saved with
    | none => exact ⟨[], Run.nil⟩
    | some x => simpa [hx] using h.saved x hx

/-- Every state the device reaches is `Sound`. -/
theorem Reachable.sound {st : State S Key P C R}
    (h : Reachable transition apply Stamp init st) : Sound transition apply Stamp init st := by
  induction h with
  | init => exact ⟨⟨[], Run.nil⟩, fun _ hx => (by cases hx), fun _ he => (by simp [initial] at he)⟩
  | step _ hs ih => exact hs.sound ih

/-- An invariant of every run (`Run.inv`) holds on the device's committed
snapshot, and on what its store would load after a reset, at all times. -/
theorem Reachable.inv (I : S → Prop)
    (hI : ∀ s evs, Run transition id apply init s evs → I s)
    {st : State S Key P C R} (h : Reachable transition apply Stamp init st) :
    I st.snap ∧ ∀ x, st.saved = some x → I x := by
  have hs := h.sound
  obtain ⟨evs, hr⟩ := hs.snap
  refine ⟨hI _ _ hr, fun x hx => ?_⟩
  obtain ⟨evs', hr'⟩ := hs.saved x hx
  exact hI _ _ hr'

/-- A reply the device replays for an idempotency key is one the kernel gave
the same sender for the same command, on a state a run reaches (so where
every `Run.inv` invariant holds). -/
theorem Reachable.replay {st : State S Key P C R} (h : Reachable transition apply Stamp init st)
    {e : Entry Key P C R} (he : e ∈ st.replies) : ReplyFired transition apply Stamp init e :=
  h.sound.replies e he

end H5iAppLib.Device
