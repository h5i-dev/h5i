# h5i Manual

How to build applications with h5i and prove them correct in Lean 4.
`h5i <command> --help` is the authoritative flag reference; this manual
explains what each part is for and how the parts fit together.

---

## What h5i is

h5i (pronounced high-five) is a Rust framework for building formally verified
applications with Lean 4. It works with Axum for web applications and Embassy
for embedded firmware.

An h5i application has two halves:

- **The kernel**: plain Rust functions that make every decision the
  application makes. h5i translates the kernel into Lean 4, and you prove
  properties about it there.
- **The shell**: the HTTP server, the storage engine, the device drivers. This
  is ordinary infrastructure that runs the kernel, and the proofs do not cover
  it.

```text
kernel/src/lib.rs  ──h5i app extract──▶  proofs/generated/*.lean
       │                                          │
       │ runs inside                              │ imported by
       ▼                                          ▼
 Axum / Tokio server                     proofs/Theorems.lean
 Embassy firmware                        (your spec and proofs)
```

h5i writes no theorems for you beyond the framework's own obligations and the
authorization proofs it can generate. A property you never stated is not
proved. [What the proofs cover](#what-the-proofs-cover-and-what-they-assume)
lists exactly where the boundary sits.

---

## Install

```bash
cargo add h5i-app                           # the framework, in your application
curl -fsSL https://h5i.dev/install.sh | sh  # the h5i CLI
npx skills add nocompiler-dev/h5i                  # the agent skill (optional)
```

The CLI drives three external tools: Charon and Aeneas translate Rust to Lean,
and Lean checks the proofs. `h5i app doctor` reports whether each one is
installed at the version this release extracts with.

To build the CLI from source instead:

```bash
cargo install --path .
```

---

## Quick start

This walks through one full loop: create a project, prove it, break it on
purpose, and watch the proofs catch the bug.

### 1. Create a project

```bash
h5i app new counter
cd counter
```

`new` writes a project whose proofs already pass:

| Path | What it is |
|---|---|
| `kernel/src/lib.rs` | The application logic the proofs are about. |
| `proofs/Theorems.lean` | The spec and its proofs. You edit this. |
| `proofs/generated/` | Lean extracted from the kernel. Never edit it. |
| `h5i-app.toml` | What to extract, which theorems must exist, which bugs must be caught. |

### 2. Check the toolchain

```bash
h5i app doctor
```

If the project pins an older h5i Lean library than this CLI expects,
`h5i app doctor --fix` re-pins it.

### 3. Prove it

```bash
h5i app prove
```

`prove` runs two steps. `extract` translates `kernel/` into
`proofs/generated/`, and `check` builds the Lean project and runs the
[proof gate](#the-proof-gate). A passing run means every theorem named in
`h5i-app.toml` exists and is proved without shortcuts.

### 4. Try to break it

```bash
h5i app mutate
h5i app mutate --auto
```

`mutate` plants each bug listed in `h5i-app.toml` into a copy of the kernel and
checks that some proof stops building. `--auto` adds bugs generated from the
kernel's syntax. A bug that survives means your spec does not pin that
behaviour down. See [Mutation testing](#mutation-testing).

### 5. Make it yours

Edit the kernel, state what it should guarantee in `proofs/Theorems.lean`, and
rerun `h5i app prove`. The next chapter shows what a kernel and a theorem look
like. For full applications, the
[tutorials](https://github.com/nocompiler-dev/h5i/tree/main/examples/app) build seven
of them step by step.

---

## Kernels and proofs

### The kernel

A kernel is one function, usually called `transition`, that takes the current
state and a command and returns the result. The template from `h5i app new`
keeps a counter below a limit:

```rust
pub struct State {
    pub count: u64,
    pub limit: u64,
}

pub enum Command {
    Incr,
    Reset,
}

pub fn transition(s: &State, cmd: &Command) -> Result<State, Error> {
    match cmd {
        Command::Incr => {
            if s.count >= s.limit {
                Err(Error::AtLimit)
            } else {
                Ok(State { count: s.count + 1, limit: s.limit })
            }
        }
        Command::Reset => Ok(State { count: 0, limit: s.limit }),
    }
}
```

A kernel is written in the subset of Rust that Charon and Aeneas can
translate:

- No `?` operator, no closures, no `String`.
- Loops run over indices.
- No I/O and no async. The kernel only decides; the shell carries out.

In a web application the kernel also receives the acting principal and a
snapshot of the stored state, and returns the writes to commit along with the
reply. The [calculator tutorial](https://github.com/nocompiler-dev/h5i/blob/main/examples/app/calculator/TUTORIAL.md)
shows that shape.

### The proofs

After `h5i app extract`, the kernel exists as a Lean definition, and
`proofs/Theorems.lean` states facts about it. The template proves that no
command can push the counter past its limit:

```lean
def Inv (s : State) : Prop := s.count.val ≤ s.limit.val

theorem inv_preserved (s : State) (c : Command) (h : Inv s) :
    transition s c ⦃ r => ∀ s', r = .Ok s' → Inv s' ⦄ := by
  unfold transition Inv at *
  cases c <;> step*
```

The statement also rules out panics and arithmetic overflow, because the
extracted `transition` fails on either. An invariant alone is weak, since a
kernel that refuses every command also keeps it. The template therefore adds
`incr_below_limit`, which says `Incr` really does add one when there is room.

H5iAppLib supplies tactics and lemmas for extracted kernels (`step*`,
`h5i_invert`, `h5i_arith`, `h5i_search_any` and more). They are documented in
[`crates/h5i-app-core/proofs/README.md`](../crates/h5i-app-core/proofs/README.md).

### h5i-app.toml

The manifest ties the kernel to its proofs. A fuller one than the template's:

```toml
[extract]
crate = "kernel"
start-from = ["transition"]   # Charon start points, inside the crate
include = ["h5i_app_sql"]     # crates extracted with the kernel
schema = true                 # also start from what schema! generates
std-specs = true              # copy h5i-app-std's specs next to the extraction

[check]
theorems = ["my_kernel.inv_preserved"]   # must exist and pass the gate

[obligations]                            # each must state exactly H5iAppLib.Obligation.<X>
read-only = "my_kernel.ReadOnly.sound"   # required when a Kernel overrides read_only
panic-free = "my_kernel.panic_free"

[mutate]
targets = ["Theorems"]        # Lake targets a mutant must break (default: all)

[[mutant]]
name = "off_by_one"
function = "transition"       # optional: `old` must occur once in this function
old = "if s.count >= s.limit {"
new = "if s.count > s.limit {"
```

---

## Web applications

On a server, h5i-app runs the kernel behind an async HTTP server on Tokio,
with PostgreSQL or an in-memory engine for storage.

```toml
[dependencies]
h5i-app = { version = "0.5", features = ["http", "postgres"] }
```

| Feature | Adds |
|---|---|
| `http` | The HTTP server on Tokio, JSON kernel routes, bearer tokens. |
| `postgres` | The PostgreSQL engine. |
| `axum` | Serve the same kernel through Axum instead. |
| `tls` | Certificate-verified TLS to PostgreSQL (`pool_tls`). |

### Serving a kernel

```rust
let k = JsonCalls::<Calc, CalcStore, App<_>>::new();
let router = Router::new()
    .get(b"/healthz", healthz)
    .post(b"/rpc", k.rpc(|a: &App<_>| &a.auth));
let engine = Engine::<Calc, CalcStore>::new(
    pool(&url, 8)?, EngineConfig::default(),
);
engine.install_schema().await?;
let app = App { engine, auth: HmacAuth::new(secret, principal) };
let listener = TcpListener::bind("127.0.0.1:8080").await?;
serve_tcp(listener, router, app, Serving::default()).await;
```

By default the server parses HTTP with `h5i-app-h1`, a parser that is itself
extracted and proven. With the `axum` feature, `H5iApp::new(engine, auth)` and
`rpc_router` serve the same kernel through Axum. Requests then go through
hyper's parser instead of the proven one.

### Storage

- **PostgreSQL** runs each request in a SERIALIZABLE transaction and retries
  on serialization failure. Writes are compiled to SQL by `h5i-app-sql` and
  `h5i-app-pgsql`, both extracted and proven.
- **In memory**, `MemoryEngine::default()` splits state by tenant, and
  `MemoryEngine::single()` serves a kernel without tenants.
- **`schema!`** declares tables once and generates the Rust row types, the
  table mappings, and the matching Lean definitions.

An `Idempotency-Key` header makes a retried request return the first reply
instead of running twice. PostgreSQL keeps replies in the committing
transaction, and `MemoryEngine::default().keeping_replies::<Store>()` keeps
the latest 10 000. An engine that keeps no replies refuses the header with a
400 rather than ignore it.

### Deployment

The result is a standard Rust binary. It deploys wherever Axum does, including
Cloudflare Workers, Vercel and Fly.io.

---

## Embedded firmware

On a microcontroller, the same kernel runs under Embassy, `no_std` and
without a heap.

| Crate | Role |
|---|---|
| `h5i-app-device` | `SharedKernel` shares kernel state across async tasks; `DeviceEngine` commits it; `FlashStore` persists it. |
| `h5i-app-server` | An async, heap-free HTTP/1.1 server. The same server runs on a host. |
| `h5i-app-h1` | `no_std` HTTP/1.1 parsing and framing, extracted and proven. |

A device does not need HTTP at all. Tasks can call the kernel directly, and
the HTTP server is optional.

### The thermostat example

[`examples/embedded/`](../examples/embedded/README.md) builds a thermostat
three ways from one kernel:

- `thermostat/host` runs it on Tokio, for curl and tests.
- `thermostat/firmware` runs it on an STM32F407, emulated in Renode.
- `thermostat/xiao-rp2040` runs it on a Seeed XIAO RP2040 under Embassy, with
  HTTP over the USB-C port.

Its proofs show that no command panics, that relay indices out of range are
refused before any array access, and that in every reachable state the heater
is off at or above 35.0 °C.

On the device, a sensor task reports temperatures to the kernel, an actuator
task drives the pins from every committed state, and `FlashStore` keeps
committed states across resets. Writes are signed with HMAC-SHA256 and bound
to a boot id, so a replayed request is refused.

---

## The proof gate

`h5i app check` (and so `h5i app prove`) builds the proofs and refuses
shortcuts. It fails when hand-written Lean contains any of:

- `sorry` or `native_decide`
- an `axiom` declaration
- a theorem that depends on an axiom other than `propext`,
  `Classical.choice` and `Quot.sound`
- `initialize`, `implemented_by`, `extern` or `unsafe`
- term syntax, or macros and elaborators outside the `tactic` category

### Framework obligations

`check` also states the framework's own obligations
(`H5iAppLib.Obligation`) for the extracted functions:

- read-only soundness
- panic freedom
- tenant isolation
- storage
- authorization
- the spec of a `schema!` policy

A theorem named under `[obligations]` must have exactly the obligation's
statement, or `check` prints the expected type and fails. An obligation with
no named theorem is tried by automation and reported `open` if that fails.
The verdict is the Lean kernel's, elaborated without your hand-written Lean.

### Run records

Each run is recorded under `.h5i/app/runs`. A record is a local note of an
earlier verdict, not evidence. Rerun `check` to establish it again.

---

## Mutation testing

A proof can pass for the wrong reason. A theorem may be vacuous, or hold
because the kernel refuses everything. `h5i app mutate` tests the spec by
planting bugs and checking that each one breaks some proof.

```bash
h5i app mutate                 # the [[mutant]] entries in h5i-app.toml
h5i app mutate --auto          # plus mutants generated from the kernel's syntax
h5i app mutate --security      # plus authorization bugs
h5i app mutate --auto --list   # list them and exit
```

| Source | Bugs it plants |
|---|---|
| `[[mutant]]` | Your own `old` to `new` edits. |
| `--auto` | Comparison boundaries shifted, `==` and `!=` flipped, `&&` and `\|\|` swapped, `!` dropped, `if` conditions forced to `true` or `false`. |
| `--security` | A `Policy::permits` conjunct dropped, `visible` or `stored` made `true`, an actor comparison made `true`, the guard removed, every principal put in tenant 0. |

Each caught mutant's line names the declarations whose proofs broke. At the
end, the run lists every theorem that no caught mutant broke. Each is a lead
to look at (a weak statement, or one no mutant aims at), not a failure.

Mutants run in copies of the project. Each copy reuses the original's Lake
build and a Cargo target directory under `target/h5i-app-mutate/`, so a
mutant rebuilds only what its change reaches. Every mutant is a full Lean
build, so `--jobs` trades memory for speed.

---

## Authorization

h5i can prove authorization for you, with no hand-written Lean, when the
kernel opts in. The design is in
[`docs/design/design-app-authz.md`](design/design-app-authz.md).

1. Set `[authz] guarded` in `h5i-app.toml`.
2. Invoke `h5i_app_std::authz_kernel!` in the kernel. It writes
   `guarded_transition` and an `App` type whose transition is the guard.
3. Run `h5i app extract`. It writes `proofs/generated/Authz.lean`, which
   proves `<fn>.authorized`, `<fn>.kernel_apply_eq` and
   `Committed.pg_stored` from the framework's theorems.

If `sql_write` is more than a plain list of `schema!` table writes,
`[authz] storage` must name a hand-written storage proof.

### Tenant from token

`[obligations] principal` adds one more theorem, `TenantOfToken`: the tenant
of the principal built from a token is the token's tenant. `h5i app report`
then says whether the server is **linked**, meaning every `HmacAuth::new` is
given that function by path. Linking is a source check, not a proof.

### Lint

`h5i app lint` checks what the proofs assume but cannot see:

- every mutating route takes an authenticated `Actor`
- no `Command` field lets the client set its own identity or privilege
- no hand-written `impl TransactionalKernel`, `impl Store` or
  `impl AuthzKernel` replaces the generated ones
- every `h5i_app_*` dependency is the framework's own package

---

## Temporal properties with Veil

Some properties are about runs, not single steps: a heater always turns off
eventually, a request is always answered. h5i checks these with
[Veil](https://github.com/verse-lab/veil), an optional backend that is not
needed for anything else.

```toml
[verification]
temporal = true
temporal_backend = "veil"
temporal_dir = "proofs/temporal"
temporal_targets = ["ThermostatTemporal"]
```

| Command | What it does |
|---|---|
| `h5i app temporal-check` | Builds the temporal proofs and checks the declared theorems and Veil checks. Skips cleanly when `temporal = false`. |
| `h5i app check --temporal` | Runs the same check as part of the normal gate. |
| `h5i app model-check` | Runs Veil's explicit-state model checker on a Veil package. |
| `h5i app trace-replay` | Replays a Veil counterexample against the real Rust `FlashStore` or `DeviceEngine`. |

Each temporal theorem declares a scope, which the report records:

| Scope | Proved over |
|---|---|
| `kernel_implementation_level` | The extracted Rust kernel alone. |
| `compositional` | The extracted kernel composed with a hand-written model of the runtime. It does not prove the firmware refines that model. |
| `model_level` | A hand-written finite-state Veil model, explored exhaustively. |

The thermostat example has a worked setup in
`examples/embedded/thermostat/proofs/temporal`, and
[`crates/h5i-app-veil/README.md`](../crates/h5i-app-veil/README.md) covers the
backend in detail.

---

## What the proofs cover, and what they assume

The theorems are about the extracted kernel and the framework's extracted
components. Everything else is an assumption, listed as A1 to A12 in
[`docs/design/design-app-trust.md`](design/design-app-trust.md). Among them:

- the authenticator returns the principal that actually sent the request
- PostgreSQL runs the rendered SQL the way the model says
- SERIALIZABLE commits equal some serial order
- the engine meets its contract
- Charon, Aeneas and Lean translate faithfully
- for an `[authz]` app, the reviewed policy is what the author meant

`h5i app report` names the assumptions each route rests on. Routes,
authentication adapters, dependencies and deployments still need testing and
review.

---

## h5i app

Every verb takes project directories or `h5i-app.toml` files, and defaults to
the project the current directory is in. `--all` runs it on every project
under a directory.

| Command | What it does |
|---|---|
| `h5i app new <dir>` | Create a project whose proofs already pass. `--h5i-path` uses a local h5i checkout for the Lean library. |
| `h5i app doctor` | Check Charon, Aeneas and Lean versions. `--fix` re-pins an old Lean library. |
| `h5i app extract` | Translate the kernel to `proofs/generated/`. `--check` changes nothing and fails if it is stale (for CI). |
| `h5i app check` | Build the proofs and run the [proof gate](#the-proof-gate). |
| `h5i app prove` | `extract`, then `check`. |
| `h5i app mutate` | [Mutation testing](#mutation-testing). |
| `h5i app lint` | Source checks for what the proofs assume. See [Lint](#lint). |
| `h5i app report` | Per route: what it may do, the theorems that cover it, and what it assumes. `--json` for the versioned form. |
| `h5i app temporal-check` | [Temporal properties with Veil](#temporal-properties-with-veil). |
| `h5i app model-check` | Veil model checking on a Veil package. |
| `h5i app trace-replay` | Replay a Veil counterexample against the Rust implementation. |

### The report

`h5i app report` reads the sources, `h5i-app.toml` and `.h5i/app/runs`, and
runs no proof. For each HTTP route it lists:

- the kernel commands the route may build, and which run read-only
- whether its handler takes an `Actor`
- the theorems that cover it, and what the latest recorded `check` saw
- the assumptions (A1 to A12) it rests on
- what nothing verifies

Routes it cannot read, such as a `nest`, are listed under `errors`.

### Lake packages

`check` shares Aeneas, Mathlib and the other Lake packages across projects
in `$XDG_CACHE_HOME/h5i/lake`. Set `H5I_LAKE_CACHE` to use another directory,
or to `off` for a copy in each project.

---

## The console

```bash
h5i ui
h5i ui --open
h5i ui --port 0
```

`h5i ui` opens a read-only web view of the h5i-app projects in the current
repository. For each project you can:

- follow a guarantee from its spec to the code it covers
- see the conditions each route relies on, with any that drifted since the
  last recorded `check` marked
- browse the recorded Lean declarations with their source
- review each `mutate` run and which mutants survived

It reads `h5i-app.toml`, the sources and `.h5i/app/runs`, and runs no proof.
It binds to loopback and puts a random token in the URL, which any local
process that sees the URL can use, so keep the URL private.

---

## Spec Kit

[`presets/speckit/`](../presets/speckit/) is a
[Spec Kit](https://github.com/github/spec-kit) preset for writing an h5i-app
feature from a spec.

1. The spec states each invariant and authorization rule with an ID
   (`INV-01`, `AUTH-01`) and a counterexample.
2. The plan maps each ID to a theorem in `[check].theorems`, a `[[mutant]]`,
   and a guarantee in `h5i-app.ui.json`.
3. Implementation ends with `h5i app prove` and `h5i app mutate`.
4. `/speckit.h5i.trace` reports, per ID, what the latest run records show.

```bash
h5i skill speckit                              # writes ./h5i-speckit-preset
specify preset add --dev ./h5i-speckit-preset
```

Spec Kit runs separately; `h5i` does not call it.

---

## h5i skill

The agent skill in `skills/h5i/` is embedded in the binary at build time, so
it always matches the flags the installed binary has.

```bash
h5i skill install [--target <dir>]   # write it to ~/.claude/skills/h5i (or ~/.codex)
h5i skill show [<page>]              # print SKILL.md or one reference page
h5i skill path                       # where an install would write
h5i skill speckit [--target <dir>]   # write the Spec Kit preset
```

---

## Files

| Path | What it is |
|---|---|
| `h5i-app.toml` | The project manifest. |
| `kernel/` | The kernel crate. |
| `proofs/` | The Lake project of proofs. |
| `proofs/generated/` | Written by `h5i app extract`. Never edit. |
| `.h5i/app/runs` | Local records of `check` runs. Not evidence; rerun `check`. |

---

## Environment variables

All optional.

| Variable | Purpose |
|---|---|
| `H5I_LAKE_CACHE` | Where shared Lake packages live, or `off` for a copy per project. |
| `H5I_SKILL_DIR` | Where `h5i skill install` writes. |
| `H5I_AGENT` | Which runtime's skill directory `h5i skill install` defaults to (`claude`, `codex`). |
| `H5I_LOG` | `tracing_subscriber` filter for h5i's diagnostics, e.g. `h5i=debug`. `RUST_LOG` is the fallback. |
| `H5I_SKIP_WEB_BUILD` | Skip the console bundle, for a Rust-only build with no Node. |

---

## See also

- `h5i <command> --help`: the authoritative flag reference
- `man h5i`: the terse CLI reference
- [`examples/app/`](../examples/app/README.md): seven web application tutorials
- [`examples/embedded/`](../examples/embedded/README.md): the thermostat on a host, an STM32 and an RP2040
- [`crates/h5i-app/`](../crates/h5i-app/README.md): the framework crates
- [`docs/design/`](design/): the design behind each part
- [`skills/h5i/`](../skills/h5i/): the agent skill
- [`SECURITY.md`](../SECURITY.md): reporting a vulnerability
