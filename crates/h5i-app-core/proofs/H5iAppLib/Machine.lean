import H5iAppLib.Runs
/-!
# A kernel as a state machine

`h5i_app_core::Transactional` runs a kernel as a `Machine`: one step takes
`(principal, command)`, runs `transition` on the state it holds and, if
accepted, replaces the state with `apply` of it; a refusal leaves the state
as it was. `Steps` is a sequence of those steps from a state, with the
events they produce, and `Steps.run` says it continues any `Run` reaching
that state. So every theorem about runs holds for a kernel driven directly
(a control loop calling `Machine::step`), with no engine around it.
-/
open Aeneas Aeneas.Std Result

namespace H5iAppLib.Machine

variable {P S C WS R E : Type}

/-- `Transactional::step`s from `s` ending in `s'`, producing `evs`. -/
inductive Steps (transition : P → S → C → Result (core.result.Result (WS × R) E)) (apply : S → WS → S) :
    S → S → List (Event P C R E) → Prop
  | nil {s} : Steps transition apply s s []
  | ok {s s' evs a c ws r} : transition a s c = Result.ok (.Ok (ws, r)) →
      Steps transition apply (apply s ws) s' evs → Steps transition apply s s' (.ok a c r :: evs)
  | err {s s' evs a c e} : transition a s c = Result.ok (.Err e) →
      Steps transition apply s s' evs → Steps transition apply s s' (.err a c e :: evs)

variable {transition : P → S → C → Result (core.result.Result (WS × R) E)} {apply : S → WS → S}

/-- Steps from a state a run reaches continue that run. -/
theorem Steps.run {init s s' : S} {pre evs : List (Event P C R E)}
    (hs : Steps transition apply s s' evs) (hr : Run transition id apply init s pre) :
    Run transition id apply init s' (pre ++ evs) := by
  induction hs generalizing pre with
  | nil => simpa using hr
  | ok ht _ ih => simpa using ih (Run.ok hr rfl ht)
  | err ht _ ih => simpa using ih (Run.err hr rfl ht)

/-- From the initial state, steps are a run. -/
theorem Steps.run_init {init s' : S} {evs : List (Event P C R E)}
    (hs : Steps transition apply init s' evs) : Run transition id apply init s' evs := by
  simpa using hs.run (pre := []) Run.nil

end H5iAppLib.Machine
