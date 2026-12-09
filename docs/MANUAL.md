# h5i Manual

The command reference for h5i. `h5i <command> --help` is authoritative for
flags; this manual explains what the commands are for.

---

## What h5i is

h5i (pronounced high-five) is a Rust framework for building applications and
firmware whose logic is formally verified in Lean 4. Application logic lives
in a kernel crate; Charon and Aeneas translate it to Lean 4, and `h5i app`
gates the proofs about it. The same kernel runs on a microcontroller, served by
a heap-free HTTP/1.1 server over a verified parser, and on a server, where the
same HTTP server (or, optionally, Axum) fronts a PostgreSQL or in-memory
engine.

The proofs are about the kernel. Around it sit the HTTP shell, the storage
engine, the device I/O, your configuration, your deployment, and the spec
itself, which may have left something out. [What the proofs cover, and what
they assume](#what-the-proofs-cover-and-what-they-assume) writes that
boundary down.

h5i writes no theorems for you beyond the framework's own obligations and
generated authorization proofs, so a property you never stated is not proved.
A `passed` run under `.h5i/app/runs` and the report `h5i app report` derives
from the sources are records of an earlier verdict; rerunning `h5i app check`
refreshes them.

---

## Install

```bash
curl -fsSL https://h5i.dev/install.sh | sh   # prebuilt binary
cargo install --path .                       # from source
cargo add h5i-app                            # the framework, in your application
```

Then give your agent the skill:

```bash
h5i skill install           # writes ~/.claude/skills/h5i (or ~/.codex)
npx skills add h5i-dev/h5i  # the same bytes, without the binary
```

---

## Command groups

| Group | What it is for |
|---|---|
| [`h5i app`](#h5i-app) | Build verified applications with h5i-app: extract a kernel to Lean, gate its proofs, mutate it. |
| [`h5i ui`](#the-console) | The app console: each project's guarantees, what changed, and its mutation evidence, read-only. |
| [`h5i skill`](#h5i-skill) | Write or print the agent skill this binary carries. |
| `h5i completion` | Shell completions for bash, zsh, fish and friends. |

---

## h5i app

An h5i-app application keeps its logic in a kernel crate: pure Rust functions
that decide what each command does. Charon and Aeneas translate the kernel to
Lean 4, and you prove properties about it there. The shell around the kernel is
ordinary infrastructure: one async HTTP/1.1 server over the extracted parser,
on a device with `DeviceEngine` and flash, or on a server with PostgreSQL or
memory (Axum is an option there), and the batch adapters of `h5i-app-gpu`
where a workload fits a GPU. The framework ships its own extracted
and proven components (SQL compilation, the reply JSON writer, bearer tokens,
HTTP/1.1 parsing), so a kernel crate depends only on what it uses and extraction
never pulls in Axum or a database driver. The tutorials under
[`examples/app/`](https://github.com/h5i-dev/h5i/tree/main/examples/app) build
seven applications this way.

`h5i app` runs the proof loop. A project is the kernel crate, a Lake project of
proofs under `proofs/`, and an `h5i-app.toml` that says what to extract, which
theorems must exist, and which bugs the proofs must reject.

```bash
h5i app new counter            # a kernel, proofs that already pass, h5i-app.toml
cd counter
h5i app doctor                 # Charon, Aeneas, Lean and the h5i Lean library at the versions this h5i pins
h5i app doctor --fix           # a project pinned to an older h5i Lean library: pin it at this release
h5i app prove                  # extract to proofs/generated/, lake build, then the gate
h5i app lint                   # routes take an Actor; no client-set identity in Command
h5i app report                 # per route: commands, covering theorems, assumptions (--json)
h5i app mutate                 # each [[mutant]] must break a proof
h5i app mutate --auto --list   # mutants generated from the kernel's syntax
h5i app mutate --security      # authorization bugs; each line names the proofs that broke
```

`h5i app new` fetches the h5i-app Lean library from git at this binary's
release tag; `--h5i-path <checkout>` uses a local checkout instead. For CI,
`h5i app extract --check` changes nothing and fails if `proofs/generated/` is
stale, and `--all` runs a verb on every project under a directory.

### The proof gate

`check` (and so `prove`) fails on `sorry` or `native_decide` in hand-written
Lean, on any `axiom` declaration, and on any theorem of a hand-written module
that depends on an axiom other than `propext`, `Classical.choice` and
`Quot.sound`. Hand-written modules may not use `initialize`, `implemented_by`,
`extern`, `unsafe`, term syntax, or macros and elaborators outside the `tactic`
category.

`check` also states the framework's obligations (`H5iAppLib.Obligation`:
read-only soundness, panic freedom, tenant isolation, storage, authorization,
and the spec of a `schema!` policy) for the extracted functions. A theorem
named under `[obligations]` must have exactly that statement, or `check`
prints the expected type and fails. An obligation with no named theorem is
tried by automation and reported `open` if that fails. The verdict is the Lean
kernel's, elaborated without the project's hand-written Lean. A `passed` run
under `.h5i/app/runs` is a local record; rerun `check` to establish it.

### Mutants

`mutate` runs each mutant in a copy of the project: it edits the kernel,
re-extracts and rebuilds the proofs. A mutant is caught when the proofs stop
building. One that survives is behaviour the spec does not pin down, such as a
theorem that holds because the kernel refuses everything. `--auto` generates
mutants from the kernel's syntax: comparison boundaries, flipped `==` and `!=`,
swapped `&&` and `||`, dropped `!`, and `if` conditions forced to `true` or
`false`. `--security` adds authorization bugs: a conjunct of `Policy::permits`
dropped, `visible` or `stored` made `true`, a comparison with the actor made
`true`, the guard removed, every principal put in tenant 0, and the same
changes made to a `schema!` policy's generator. Each caught mutant's line names
the declarations whose proofs broke, and the run ends by listing the theorems
no caught mutant broke: each is a lead (a vacuous or weak statement, or one no
mutant aims at), not a failure. The copy reuses the original's Lake build
(`proofs/.lake/build`) and a Cargo target directory per job under
`target/h5i-app-mutate/` (removed by `cargo clean`), so a mutant rebuilds only
what its change reaches; the kernel and its path crates are always rebuilt.

### Framework-proven authorization

`[authz] guarded` opts a kernel into authorization the framework proves for it
([`docs/design/design-app-authz.md`](design/design-app-authz.md)). The kernel
invokes `h5i_app_std::authz_kernel!`, which writes `guarded_transition` and an
`App` type whose `TransactionalKernel::transition` is the guard, and the server runs `App`
on the store its mapping macro generates. `extract` then writes
`proofs/generated/Authz.lean`, which proves `<fn>.authorized`,
`<fn>.kernel_apply_eq` and `Committed.pg_stored` from the framework's theorems
with no hand-written Lean. If `sql_write` is more than a plain list of
`schema!` table writes, `[authz] storage` must name a hand-written storage
proof. `lint` flags a hand-written `impl TransactionalKernel`, `impl Store` or `impl
AuthzKernel`, and `lint` and `check` both fail unless every `h5i_app_*`
dependency is the framework's own package.

`[obligations] principal` opts in to one more theorem: `TenantOfToken`, that
the tenant of the principal built from a token is the token's tenant. `h5i app
report` then says whether the server is linked, meaning every `HmacAuth::new`
is given that function by path. Linked is a `syn` source check and no proof.
Each route is reported as `proven, linked`, `proven, not linked`, `open` or
`not_stated`, and every `or_anonymous` and `Actor::assume_authenticated` is
listed for review.

### The report

`report` lists, for each HTTP route of each project, the kernel commands it may
build and which run on the read-only path, whether its handler takes an
`Actor`, the theorems that cover it and what the latest recorded `check` run
observed for each, the assumption ids (A1 to A12) it rests on, and what nothing
verifies. It is derived from the sources, `h5i-app.toml` and `.h5i/app/runs`,
and runs no proof. `--json` prints the versioned form. Routes it cannot read,
such as a `nest`, are listed under `errors`.
[`docs/design/design-app-trust.md`](design/design-app-trust.md) says what the
report does not establish.

```toml
# h5i-app.toml
[extract]
crate = "kernel"
start-from = ["transition"]   # Charon start points, inside the crate
include = ["h5i_app_sql"]     # crates extracted with the kernel
schema = true                 # also start from what schema! generates
std-specs = true              # copy h5i-app-std's specs next to the extraction

[authz]
guarded = ["guarded_transition"]   # written by h5i_app_std::authz_kernel!
# storage = "my_kernel.Storage.db_inv"   # only if the storage proof cannot be generated

[check]
theorems = ["my_kernel.inv_preserved"]   # must exist and pass the gate

[obligations]                            # each must state exactly H5iAppLib.Obligation.<X>
read-only = "my_kernel.ReadOnly.sound"   # ReadOnlySound: required when a Kernel overrides read_only
panic-free = "my_kernel.panic_free"      # PanicFree
# authorized = "..."                     # Authorized, with the app's own allowed/visible
# principal = "principal"                # opt in to tenant-of-token ([authz] only)
# tenant-of-token = "my_kernel.Tenant.t" # TenantOfToken; default: automation

[mutate]
targets = ["Theorems"]        # Lake targets a mutant must break (default: all)

[[mutant]]
name = "off_by_one"
function = "transition"       # optional: `old` must occur once in this fn (or `Type::method`), not the whole file
old = "if s.count >= s.limit {"
new = "if s.count > s.limit {"
```

### What the proofs cover, and what they assume

The theorems are about the extracted kernel and the framework's extracted
components. Everything else is an assumption, listed as A1 to A12 in
[`docs/design/design-app-trust.md`](design/design-app-trust.md): the
authenticator returns the principal that sent the request, PostgreSQL runs the
rendered SQL as the model says, SERIALIZABLE commits equal some serial order,
the engine meets its contract, Charon, Aeneas and Lean translate faithfully,
and for an `[authz]` app the reviewed surface is what the author meant. `h5i
app report` names the assumptions each route rests on. GPU execution is tested
rather than proven: `h5i-app-gpu` runs the same kernel source on both backends
and checks that the outputs agree, and a GPU batch never commits application
state on its own.

### Spec Kit

[`presets/speckit/`](../presets/speckit/) is a
[Spec Kit](https://github.com/github/spec-kit) preset for writing an h5i-app
feature from a spec. The spec states each invariant and authorization rule
with an ID (`INV-01`, `AUTH-01`) and a counterexample. The plan maps each ID to
a theorem in `[check].theorems`, a `[[mutant]]`, and a guarantee node in
`h5i-app.ui.json`. Implementation ends with `h5i app prove` and `h5i app
mutate`, and `/speckit.h5i.trace` reports, per ID, what the latest run records
show. Spec Kit runs separately; `h5i` does not call it.

```bash
h5i skill speckit                              # writes ./h5i-speckit-preset
specify preset add --dev ./h5i-speckit-preset
```

The exported `preset.yml` carries the h5i version, so `specify preset list`
shows which release it came from.

---

## The console

```bash
h5i ui
h5i ui --port 0
h5i ui --open
```

`h5i ui` opens a read-only web screen over the h5i-app projects in the
repository it was started in. Select a project and follow a guarantee from its
specification to the code, the conditions it relies on, and the bugs its
proofs detect. The page lists promises and conditions per route, marks a
condition that drifted since the last recorded `check`, draws the application
flow as a map, and keeps a catalog of the recorded Lean declarations with their
source. The mutation view shows each `h5i app mutate` experiment and which
mutants survived. It reads `h5i-app.toml`, the sources and `.h5i/app/runs`, and
runs no proof itself.

Every route is a GET. It binds loopback and uses a random bearer token in the
URL, which the page trades for a `SameSite=Strict` cookie; any local process or
page that obtains the URL can read it, so keep it private.

---

## h5i skill

`skills/h5i/` is embedded in the binary at build time, so the skill cannot
document flags the installed binary lacks.

```bash
h5i skill install [--target <dir>]   # write it out
h5i skill show [<page>]              # print SKILL.md or one reference page
h5i skill path                       # where an install would write
h5i skill speckit [--target <dir>]   # write the Spec Kit preset
```

---

## Files

| Path | What it is |
|---|---|
| `h5i-app.toml`, `proofs/` | An h5i-app project: what to extract, the Lake project of proofs, and `proofs/generated/` from `h5i app extract`. |
| `.h5i/app/runs` | Local records of `h5i app check` runs. Not evidence; rerun `check`. |

---

## Environment variables

All optional.

| Variable | Purpose |
|---|---|
| `H5I_SKILL_DIR` | Where `h5i skill install` writes. |
| `H5I_AGENT` | Which runtime's skill directory `h5i skill install` defaults to (`claude`, `codex`). |
| `H5I_LOG` | `tracing_subscriber` filter for h5i's own diagnostics, e.g. `h5i=debug`. Goes to stderr. `RUST_LOG` is honoured as a fallback. |
| `H5I_SKIP_WEB_BUILD` | Skip the console bundle and leave a stub, for a Rust-only build with no Node on the machine. |

---

## See also

- `h5i <command> --help`: the authoritative flag reference
- `man h5i`: the terse CLI reference
- [`skills/h5i/`](../skills/h5i/): the agent-facing skill (`h5i skill show`)
- [`crates/h5i-app/`](../crates/h5i-app/README.md) and [`examples/app/`](../examples/app/README.md): the framework and its tutorials
- [`docs/ROADMAP.md`](ROADMAP.md): what is built and what is not
- [`docs/design/`](design/): the design behind each part
- [`SECURITY.md`](../SECURITY.md): reporting a vulnerability
