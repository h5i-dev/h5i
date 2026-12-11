# h5i-app

A Rust application framework for [h5i](https://github.com/nocompiler-dev/h5i).
Write application logic in Rust and prove its properties in Lean 4.

[![Crates.io](https://img.shields.io/crates/v/h5i-app)](https://crates.io/crates/h5i-app)

```toml
[dependencies]
h5i-app = { version = "0.5", features = ["http", "postgres"] }
```

| Crate | Role |
|---|---|
| `h5i-app` | feature-gated entry point for web and database integrations |
| `h5i-app-core` | the `Kernel` and `TransactionalKernel` traits, the `Engine` contract, authentication (`auth`) and an in-memory reference engine |
| `h5i-app-http` | the h1 server on tokio, JSON kernel routes (`JsonCalls`), bearer tokens; Axum as the optional `axum` feature |
| `h5i-app-pg` | the PostgreSQL engine |
| `h5i-app-schema` | `schema!`: row types, table mappings, generated Lean |
| `h5i-app-sql` | write sets to keyed SQL statements (extracted, proven) |
| `h5i-app-pgsql` | statements to PostgreSQL text (extracted, proven) |
| `h5i-app-json` | the reply JSON writer (extracted, proven) |
| `h5i-app-token` | bearer-token encoding and parsing (extracted, proven) |
| `h5i-app-std` | extractable kernel utilities and reusable verified authorization guards |
| `h5i-app-h1` | `no_std`, heap-free HTTP/1.1 parsing and framing (extracted, proven) |
| `h5i-app-device` | kernels on a device: `SharedKernel`, `DeviceEngine`, the flash store (proven protocol) |
| `h5i-app-server` | async, heap-free HTTP server over `h5i-app-h1`, on a microcontroller or a host |
| `h5i-app-gpu` | optional batch execution adapters with CPU fallback and differential checks |

Kernel crates depend directly on the extractable components they use, so extraction does not pull in tokio, Axum or PostgreSQL drivers. A server and a microcontroller run the same kernel, the same `Engine` contract and the same HTTP server (`h5i-app-server`); only the engine differs (PostgreSQL or memory on a server, `h5i-app-device`'s `DeviceEngine` with flash on a device, which also runs without HTTP). Embedded and GPU support are separate crates, not `h5i-app` feature flags.

## High level features

- Write application logic as pure Rust functions and prove custom properties in Lean 4 via [Aeneas](https://github.com/AeneasVerif/aeneas).
- Reuse verified components and generic guarantees, including authorization guards and storage compilation.
- Serve kernels with one async HTTP server over the verified `h5i-app-h1` parser, on tokio or on a microcontroller; [Axum](https://github.com/tokio-rs/axum) is an option on a server.
- Run web requests in SERIALIZABLE PostgreSQL transactions, with retries and idempotency keys.
- Declare tables once with `schema!` to generate Rust mappings and Lean proof artifacts.
- Optionally accelerate eligible batch workloads on GPUs, with CPU fallback and differential testing.

The server/PostgreSQL path separates extracted logic from trusted infrastructure:

```mermaid
flowchart LR
    H["HTTP: h1 parser (extracted) and server shell (trusted)"] --> K["kernel (extracted)"]
    K --> S["storage: plan, SQL compiler (extracted)"]
    S --> DB["engine, PostgreSQL (trusted)"]

    K -. Aeneas .-> A["application-specific proofs"]
    S -. Aeneas .-> B["framework-provided proofs"]
    DB -. "SQL model" .-> B
    SP["Spec (reviewed)"] --> A
    A --> D["db_inv"]
    B --> D
```

## Usage example

The kernel is one function that decides what a command does. This one, from
[the calculator tutorial](https://github.com/nocompiler-dev/h5i/blob/main/examples/app/calculator/TUTORIAL.md), keeps one number per user:

```rust
pub fn transition(actor: &Principal, snap: &Snapshot, cmd: &Command) -> Result<(Option<Memory>, Reply), Error> {
    match cmd {
        Command::Set { value } => Ok((Some(Memory { user: actor.user, value: *value }), Reply::Value(*value))),
        Command::Apply { op, arg } => {
            let m = memory_of(&snap.memories, actor.user);
            match compute(*op, m, *arg) {
                Ok(v) => Ok((Some(Memory { user: actor.user, value: v }), Reply::Value(v))),
                Err(e) => Err(e),
            }
        }
        Command::Get => Ok((None, Reply::Value(memory_of(&snap.memories, actor.user)))),
    }
}
```

The server around it is the h1 server, the one a microcontroller runs, with
JSON kernel routes over the PostgreSQL engine (or `MemoryEngine`):

```rust
let k = JsonCalls::<Calc, CalcStore, App<_>>::new();
let router = Router::new().get(b"/healthz", healthz).post(b"/rpc", k.rpc(|a: &App<_>| &a.auth));
let engine = Engine::<Calc, CalcStore>::new(pool(&url, 8)?, EngineConfig::default());
engine.install_schema().await?;
let app = App { engine, auth: HmacAuth::new(secret, principal) };
serve_tcp(TcpListener::bind("127.0.0.1:8080").await?, router, app, Serving::default()).await;
```

An `Idempotency-Key` header makes a retried request replay the first reply
instead of running twice, on every engine that keeps replies: PostgreSQL in
the committing transaction, `MemoryEngine::default().keeping_replies::<CalcStore>()`
in memory (the latest 10 000), and a `DeviceEngine` built with a `ReplyTable`,
saved with the snapshot so a reset keeps it. An engine that keeps none
refuses the key (400) rather than ignore it. A kernel without tenants runs on
`MemoryEngine::single()`; `default()` splits state by `Tenanted::tenant`, which
the PostgreSQL engine requires.

With the `axum` feature, the same kernel, store and authenticator serve on
Axum instead (`H5iApp::new(engine, auth)` and `rpc_router`), answering the
same way; HTTP parsing is then hyper's, not the verified parser.

`pool` connects over plain TCP. For certificate-verified TLS to PostgreSQL, enable the `tls` feature and use `pool_tls` with `Roots::WebPki` or `Roots::PemFile(ca)`. For the full trust boundary and assumptions, see [what h5i-app proves and assumes](https://github.com/nocompiler-dev/h5i/blob/main/docs/design/design-app-trust.md).

After the kernel is translated to Lean, you can prove properties of it, for
example that after any successful command a `get` by the same user returns its
result:

```lean
theorem get_after (a : Principal) (s s' : Snapshot) (c : Command) (w : Option Memory) (v : U64)
    (hroom : s.memories.length < Usize.max)
    (ht : transition a s c = ok (.Ok (w, .Value v))) (hs : apply s w = ok s') :
    transition a s' .Get = ok (.Ok (none, .Value v))
```

## License

This project is licensed under the [Apache-2.0 license](https://github.com/nocompiler-dev/h5i/blob/main/LICENSE).
