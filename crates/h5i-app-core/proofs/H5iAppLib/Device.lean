import H5iAppLib.Runs
/-!
# The device engine

A model of `h5i_app_server::kernel::DeviceEngine`, the engine a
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
| `commit` | `execute_at`: `prepare` (`transition`, `apply`) accepted on the committed snapshot, `Store::save` of the result with the reply table returned `Ok`, published |
| `commitKeyed` | `execute_keyed` on an unknown key: `ReplyTable::keep` (evicting the oldest entries), then `commit` with the new table |
| `saveFailed` | `save` returned `Err`: nothing published, the table restored (`Replies::undo`); flash may hold the new snapshot and table or the old ones |
| `forget` | entries dropped from the table in RAM |
| `reset` | a reset: RAM lost, `restore` loads the stored snapshot and table, or the initial ones |

Steps that change nothing are left out: a refusal, a read-only command (it
runs on the committed snapshot without writing), a replay and a conflict.

The store holds the snapshot and the reply table in one record, so a reset
restores both: a reply sent before a power cut is replayed after it.

Trusted, with the Rust that runs these steps (A6): that the engine takes
exactly these steps, holding its write lock from `transition` to publishing;
and (A12) that the store loads what it last saved, or, after a failed save,
that or the snapshot and table it was saving. How tasks see commits
(`DeviceEngine::changed_with`) is `H5iAppLib.Device.Tasks`. `Stamp a a'` relates the principal a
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

/-- What the engine holds: the committed snapshot and the reply table (in
RAM), and what the store would load: a snapshot and a table, saved together. -/
structure State (S Key P C R : Type) where
  snap : S
  saved : Option (S × List (Entry Key P C R))
  replies : List (Entry Key P C R)

variable {P S C WS R E Key : Type}

section
variable (transition : P → S → C → Result (core.result.Result (WS × R) E))
  (apply : S → WS → S) (Stamp : P → P → Prop) (init : S)

/-- The table `keep` makes for a new reply: the entry, then a sublist of the
old table (eviction). -/
def Kept (old new : List (Entry Key P C R)) (e : Entry Key P C R) : Prop :=
  ∃ rest, rest.Sublist old ∧ new = e :: rest

/-- One step of the device engine (see the table above). -/
inductive Step : State S Key P C R → State S Key P C R → Prop
  | commit {st : State S Key P C R} {a c ws r} :
      transition a st.snap c = ok (.Ok (ws, r)) →
      Step st { st with snap := apply st.snap ws, saved := some (apply st.snap ws, st.replies) }
  | commitKeyed {st : State S Key P C R} {k a a' c ws r t} :
      Stamp a a' → transition a' st.snap c = ok (.Ok (ws, r)) → Kept st.replies t ⟨k, a, c, r⟩ →
      Step st { snap := apply st.snap ws, saved := some (apply st.snap ws, t), replies := t }
  /-- A failed save: RAM unchanged; the store may hold what was being
  saved, the new snapshot with the table (`t`: the old one, or the one
  `keep` made for this command's reply). -/
  | saveFailed {st : State S Key P C R} {a c ws r t} (stored : Bool) :
      transition a st.snap c = ok (.Ok (ws, r)) →
      (t = st.replies ∨ ∃ k a₀, Stamp a₀ a ∧ Kept st.replies t ⟨k, a₀, c, r⟩) →
      Step st { st with saved := if stored then some (apply st.snap ws, t) else st.saved }
  | forget {st : State S Key P C R} {kept} :
      kept.Sublist st.replies → Step st { st with replies := kept }
  | reset {st : State S Key P C R} :
      Step st { snap := (st.saved.map Prod.fst).getD init, saved := st.saved,
                replies := (st.saved.map Prod.snd).getD [] }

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
  saved : ∀ x t, st.saved = some (x, t) →
    RunReached transition apply init x ∧ ∀ e ∈ t, ReplyFired transition apply Stamp init e
  replies : ∀ e ∈ st.replies, ReplyFired transition apply Stamp init e

end

variable {transition : P → S → C → Result (core.result.Result (WS × R) E)}
  {apply : S → WS → S} {Stamp : P → P → Prop} {init : S}

/-- An accepted command on a reached snapshot reaches the applied one. -/
theorem RunReached.commit {s a c ws r} (h : RunReached transition apply init s)
    (ht : transition a s c = ok (.Ok (ws, r))) : RunReached transition apply init (apply s ws) := by
  obtain ⟨evs, hr⟩ := h
  exact ⟨_, Run.ok hr rfl ht⟩

/-- A table `keep` made: every entry fired, given the old ones did and the
new one did. -/
theorem Kept.fired {old new : List (Entry Key P C R)} {e}
    (hk : Kept old new e) (hold : ∀ x ∈ old, ReplyFired transition apply Stamp init x)
    (he : ReplyFired transition apply Stamp init e) :
    ∀ x ∈ new, ReplyFired transition apply Stamp init x := by
  obtain ⟨rest, hsub, rfl⟩ := hk
  intro x hx
  rcases List.mem_cons.1 hx with rfl | hx
  · exact he
  · exact hold x (hsub.subset hx)

/-- Every step keeps `Sound`. -/
theorem Step.sound {st st' : State S Key P C R}
    (hs : Step transition apply Stamp init st st') (h : Sound transition apply Stamp init st) :
    Sound transition apply Stamp init st' := by
  cases hs with
  | commit ht =>
    have hn := h.snap.commit ht
    exact ⟨hn, fun x t hx => (by cases hx; exact ⟨hn, h.replies⟩), h.replies⟩
  | @commitKeyed k a a' c ws r t hst ht hk =>
    have hn := h.snap.commit ht
    have ht' := hk.fired h.replies ⟨a', st.snap, ws, hst, h.snap, ht⟩
    exact ⟨hn, fun x t' hx => (by cases hx; exact ⟨hn, ht'⟩), ht'⟩
  | @saveFailed a c ws r t stored ht hts =>
    refine ⟨h.snap, fun x t' hx => ?_, h.replies⟩
    cases stored
    · exact h.saved x t' hx
    · cases hx
      refine ⟨h.snap.commit ht, ?_⟩
      rcases hts with rfl | ⟨k, a₀, hst, hk⟩
      · exact h.replies
      · exact hk.fired h.replies ⟨a, st.snap, ws, hst, h.snap, ht⟩
  | forget hsub => exact ⟨h.snap, h.saved, fun e he => h.replies e (hsub.subset he)⟩
  | reset =>
    cases hx : st.saved with
    | none => exact ⟨⟨[], Run.nil⟩, by simp, fun _ he => (by simp at he)⟩
    | some p =>
      obtain ⟨x, t⟩ := p
      have := h.saved x t hx
      exact ⟨by simpa using this.1, by simpa [hx] using h.saved, by simpa using this.2⟩

/-- Every state the device reaches is `Sound`. -/
theorem Reachable.sound {st : State S Key P C R}
    (h : Reachable transition apply Stamp init st) : Sound transition apply Stamp init st := by
  induction h with
  | init => exact ⟨⟨[], Run.nil⟩, fun _ _ hx => (by cases hx), fun _ he => (by simp [initial] at he)⟩
  | step _ hs ih => exact hs.sound ih

/-- An invariant of every run (`Run.inv`) holds on the device's committed
snapshot, and on what its store would load after a reset, at all times. -/
theorem Reachable.inv (I : S → Prop)
    (hI : ∀ s evs, Run transition id apply init s evs → I s)
    {st : State S Key P C R} (h : Reachable transition apply Stamp init st) :
    I st.snap ∧ ∀ x t, st.saved = some (x, t) → I x := by
  have hs := h.sound
  obtain ⟨evs, hr⟩ := hs.snap
  refine ⟨hI _ _ hr, fun x t hx => ?_⟩
  obtain ⟨evs', hr'⟩ := (hs.saved x t hx).1
  exact hI _ _ hr'

/-- A reply the device replays for an idempotency key, before or after a
reset, is one the kernel gave the same sender for the same command, on a
state a run reaches (so where every `Run.inv` invariant holds). -/
theorem Reachable.replay {st : State S Key P C R} (h : Reachable transition apply Stamp init st)
    {e : Entry Key P C R} (he : e ∈ st.replies) : ReplyFired transition apply Stamp init e :=
  h.sound.replies e he

end H5iAppLib.Device
