# h5i-app-device

h5i kernels on a device: their state, shared between Embassy tasks and
interrupt handlers, and kept across resets. `no_std`, heap-free, under any
executor (the locks are `embassy-sync`'s). No HTTP:
[`h5i-app-server`](https://github.com/nocompiler-dev/h5i/tree/main/crates/h5i-app-server)
serves these engines over TCP or a UART, but a firmware without a network
uses them directly.

| Item | Feature | What it is |
|---|---|---|
| `SharedKernel` | | a `Kernel`'s state, stepped by any task; one copy, nothing saved |
| `DeviceEngine` | | a `TransactionalKernel`'s committed state, saved before it is seen |
| `ReplyTable` | | idempotency keys' replies, saved with the snapshot |
| `store::FlashStore` | `flash` | snapshots in NOR flash that survive a reset |
| `store_core` | | the flash store's protocol, extracted to Lean and proven |

## Which one

A kernel is `h5i_app_core::Kernel`: `step(&mut state, input) -> output`.

- Driven from one place (a control loop): no engine, call
  `K::step(&mut state, input)`.
- Stepped by several tasks: `SharedKernel<K>`. `step(input).await` runs one
  step in place under an async lock, so interrupts stay enabled while it
  runs; `read(f).await`, `changed_with(&mut seen, f).await` for watchers,
  `try_read(f)` for an interrupt handler (it cannot wait).
- Commits that must be durable, or a state that interrupt handlers read
  without waiting: a `TransactionalKernel` (`transition`, then `apply`) on a
  `DeviceEngine`. `h5i_app_core::Transactional<K>` is such a kernel as a
  `Kernel`, so it also runs on a `SharedKernel`.

## `DeviceEngine`

It holds one tenant's snapshot and runs commands the way
`MemoryEngine::execute_at` does (stamp, `transition`, `apply`), one write at
a time.

- A write is saved to the engine's `Store` before anyone can see it. If the
  save fails, or the call is dropped while saving (a connection timing out),
  nothing changes.
- Readers (`read(f)`, `changed_with(&mut seen, f)`, read-only commands) pin
  the committed snapshot and run with interrupts enabled; they never wait.
  Commits a busy task misses are coalesced into the latest.
- Interrupts are masked only to pin, unpin, or flip which of the two
  snapshot slots is committed: a few instructions whatever the snapshot's
  size or what the closures do. `scripts/embedded/cs-bench.sh` measures it
  on an STM32F407 in Renode:

  | 200 each | before (closure, or `transition`, in the section) | now |
  |---|---|---|
  | 1 KiB snapshot write | max 2184 cycles | max 42 |
  | read-only command summing 1 KiB | max 1323 | max 42 |
  | read whose closure sums 1 KiB | max 1323 | max 42 |

- Memory: two snapshots in the engine (the committed one and the previous
  or next). `apply` builds its result in its slot: a 1 KiB write uses 400
  bytes of stack. A state needing neither durability nor interrupt-time
  reads fits in one copy in a `SharedKernel`.
- Idempotency keys: built with a `ReplyTable<K, C, N>` (`DeviceEngine::build`),
  the engine keeps the last `N` keyed commands' replies, encoded by `C`
  (`KeyCodec`), saved with the snapshot in the same record: a retry replays
  the reply, across resets too, and the same key with another command is
  refused. Without one, keyed commands are refused.
- The locks are Embassy's, over a `RawMutex` chosen in the type:
  `CriticalSectionRawMutex` by default (interrupt handlers or other cores
  read the engine); `ThreadModeRawMutex` or `NoopRawMutex` when one
  executor owns it.
- `DeviceEngine` is an `h5i_app_core::Engine`: kernel routes run it like the
  server engines.

## Keeping state across resets (`store`)

`FlashStore` keeps snapshots (and what the engine saves with them) in NOR
flash, in two alternating regions with a CRC per record. A power cut at any
point leaves either the new record or the one before it. A save identical
to the last one is skipped. Its protocol (`store_core`) is extracted to Lean
and proven crash-consistent (`proofs/FlashStoreProofs.lean`, checked by
`h5i app check`).

## What is proven, what is trusted

- `H5iAppLib.Kernel`: the reachable states of a kernel and the invariant
  rule; a transactional kernel, run as a kernel, reaches exactly the states
  its runs reach.
- `H5iAppLib.Device` models the engine's steps (commits, failed or dropped
  saves, replays, resets) and proves every state it reaches, and every reply
  it replays, comes from a run of the kernel; `H5iAppLib.Device.Tasks` adds
  tasks following it through `changed_with` and proves they act only on
  reached snapshots and never miss a commit.
- Trusted: that the Rust engines take only those steps (a property test
  checks `DeviceEngine` against the model; Miri checks the slots), and the
  `Store` contract (assumption A12).
