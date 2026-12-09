---
name: h5i
description: h5i (pronounced high-five) is a Rust framework for building applications and firmware around kernels that are formally verified with Lean 4, served by one async HTTP server on bare-metal devices and servers, with optional GPU execution.
---

# h5i

h5i (pronounced high-five) is a Rust framework for building applications and firmware around kernels that are formally verified with Lean 4, served by one async HTTP server on bare-metal devices and servers, with optional GPU execution.

Use `h5i-app` to build an application and `h5i app` to translate and check its
Lean 4 proofs. Use the other CLI tools for the task at hand.

## Choose the workflow

| Task | Tool | Read |
| --- | --- | --- |
| Build a Rust app or prove its kernel properties | `h5i-app`, `h5i app` | [references/app.md](references/app.md) |
| Run or serve a kernel on a bare-metal device | `h5i-app-device`, `h5i-app-server`, Renode | [references/embedded.md](references/embedded.md) |
| Verify safety, liveness, or fairness over runs | `h5i app temporal-check`, Veil | [references/temporal.md](references/temporal.md) |
| Review an app's guarantees, changes, and mutants | `h5i ui` | `h5i ui --help` |

Read the reference for the chosen task before acting. Check installed commands
and flags with `h5i <command> --help`.

## Build and verify

For new h5i-app projects, start with the scaffold and keep application decisions
in the extractable Rust kernel. Keep HTTP authentication, decoding, and storage
in the adapter and engine. The kernel receives the authenticated actor, a
snapshot, and a command; its result determines the write and reply.

```bash
h5i app new ./ledger
cd ledger
h5i app doctor
h5i app lint
h5i app prove
h5i app mutate
```

`prove` extracts Rust through Charon and Aeneas to Lean 4, then checks the
proofs. `mutate` tests whether selected kernel defects break them. For an
existing Rust project, choose the `h5i-app` features it needs and follow
[references/app.md](references/app.md) for the manifest, proof, CI, and trust
boundary workflow.

Only call a property formally verified after its theorem passed the proof gate
for the current extracted kernel. Review the statement and its hypotheses:
the gate cannot decide whether a specification is meaningful or an assumption
is justified. Identify which HTTP, storage, deployment, and tool behavior lies
outside the theorem; consult `docs/design/design-app-trust.md` when working in this repository.
