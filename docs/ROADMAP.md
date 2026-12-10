# ROADMAP

Status: in progress, 2026-12-09. This file is the scope authority: what h5i is,
what is built, and what is deliberately not. The design behind each part lives
in `docs/design/`, one file per part.

> h5i is a Rust framework for building applications and firmware whose kernels
> are formally verified in Lean 4.

- **Build** with h5i-app: application logic lives in kernels, separate from
  the infrastructure that runs them. Firmware comes first: the same kernel, the
  same `Engine` contract and the same async HTTP server over a verified
  HTTP/1.1 parser run on a microcontroller and on a server; only the engine
  differs (`DeviceEngine` with flash, or PostgreSQL and memory on a server,
  with Axum as an option).
- **Verify**: the kernel is extracted to Lean 4 and stated properties are
  proved, from tenant isolation and authorization to the app's own state
  invariants; Veil checks temporal properties over runs. The scope and the
  assumption ledger live in
  [`design-app-roadmap.md`](design/design-app-roadmap.md) and
  [`design-app-trust.md`](design/design-app-trust.md); `h5i app` is the CLI
  over it, and `h5i ui` is where a project's guarantees are reviewed.

On 2026-12-09 the browser sessions, the sandbox (boxes), and the red-teaming
tools (websec, recon, the security regression test runner, projects) were
removed from h5i, so the project is about one thing. They remain in git
history and in releases up to v0.5.7.

## Where it stands

| part | status | design |
| --- | --- | --- |
| h5i-app | `h5i app` new, extract, check, prove, lint, mutate, doctor, report | [`design-app.md`](design/design-app.md), [`design-app-roadmap.md`](design/design-app-roadmap.md) |
| firmware | `h5i-app-device`: `SharedKernel`, `DeviceEngine`, flash store; `h5i-app-server`: heap-free HTTP server on Embassy, HMAC auth; the thermostat example on STM32 and RP2040 | [`design-app-embedded.md`](design/design-app-embedded.md) |
| one stack for device and server | the `Engine` contract, the h1 server on tokio, shared `Authenticator`; Axum optional (2026-12-09) | [`crates/h5i-app/README.md`](../crates/h5i-app/README.md) |
| framework-proven authorization | the guard and its theorem in h5i-app-std, `[authz]` in `h5i app`, the forum example | [`design-app-authz.md`](design/design-app-authz.md) |
| app console | `h5i ui`: guarantees, changes, mutation records | [`design-app-console.md`](design/design-app-console.md) |

## How to read the design set

| file | sections | covers |
| --- | --- | --- |
| [`design-app.md`](design/design-app.md) | | h5i-app: architecture, layout, proof patterns, checks |
| [`design-app-trust.md`](design/design-app-trust.md) | A1 to A12 | what h5i-app proves and what it assumes |
| [`design-app-embedded.md`](design/design-app-embedded.md) | | the firmware stack |
| [`design-app-authz.md`](design/design-app-authz.md) | | framework-proven authorization |
| [`design-app-console.md`](design/design-app-console.md) | | reviewing an app in `h5i ui` |
| [`design-app-numbers.md`](design/design-app-numbers.md) | | proof effort, check times, performance |
| [`design-app-executors.md`](design/design-app-executors.md) | | the RAM and CUDA executors |
| [`design-app-roadmap.md`](design/design-app-roadmap.md) | | what is left for h5i-app, the assumption ledger |
