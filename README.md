# h5i

<p align="left">
  <a href="https://github.com/h5i-dev/h5i/actions/workflows/test.yaml"><img alt="tests" src="https://github.com/h5i-dev/h5i/actions/workflows/test.yaml/badge.svg"></a>
  <a href="https://github.com/h5i-dev/h5i/stargazers"><img alt="GitHub stars" src="https://img.shields.io/github/stars/h5i-dev/h5i?style=social"></a>
  <a href="https://github.com/h5i-dev/h5i/releases"><img alt="release" src="https://img.shields.io/github/v/release/h5i-dev/h5i?label=release"></a>
</p>

**h5i** (pronounced *high-five*) is a Rust framework for building applications and firmware whose logic is formally verified in Lean 4. Application logic lives in kernels that are translated to Lean 4 and proved there; the same kernel runs on a microcontroller and on a server, behind one async HTTP server over a verified HTTP/1.1 parser.

> While h5i focuses on source-level formal verification, our sibling project [NoCompiler](https://github.com/h5i-dev/NoCompiler) enables formal verification directly at the binary level. Check it out as well!

---

## 1. Install

```bash
# Add the Rust application framework
cargo add h5i-app

# Install the h5i CLI
curl -fsSL https://h5i.dev/install.sh | sh

# AI agent integration (optional)
npx skills add h5i-dev/h5i
```

---

## 2. Verifiable Application Framework

[`h5i-app`](crates/h5i-app/README.md) is a composable Rust application framework built around a verifiable application kernel, for bare-metal firmware first and servers alike.

- **Kernel-based architecture**: Separate application logic from infrastructure to verify and optimize core behavior.
- **Formal verification**: Translate Rust application logic into Lean 4 using [Aeneas](https://github.com/AeneasVerif/aeneas) and prove their properties.
- **Temporal logic and model checking**: Verify safety, liveness, and fairness-dependent properties of Rust application kernels and system-level models using [Veil](https://github.com/verse-lab/veil).
- **Automatic specification generation**: Generate Lean 4 specifications and proofs for common patterns, including database schemas, authorization, and storage operations (compatible with [spec-kit](https://github.com/github/spec-kit)).
- **One stack from device to server**: The same kernel, `Engine` contract and HTTP server run everywhere; only the engine differs.
  - **Embedded systems**: `no_std`, heap-free, on Embassy: plain `Kernel`s shared between tasks (`SharedKernel`), or `DeviceEngine` with flash.
  - **Servers**: on tokio, with PostgreSQL or in-memory engines; [Axum](https://github.com/tokio-rs/axum) is an optional adapter.
  - **GPUs**: Accelerate supported kernels with GPU execution while retaining CPU fallback.

```toml
[dependencies]
h5i-app = { version = "0.5.7", features = ["http", "postgres"] }
```

<p align="center">
  <img src="./docs/_static/calculator-rust-lean-proof.svg" alt="A Rust kernel and the Lean proof about it" width="99%" />
</p>

## 3. CLI

```bash
h5i app new counter && cd counter            # Scaffold a new project
h5i app extract                              # Extract Lean 4 models from Rust
h5i app prove                                # Verify properties with Lean 4
h5i app mutate                               # Test proof sensitivity with mutations
h5i app report                               # What each route is proven to do, and what it assumes
h5i ui                                       # Review guarantees, changes and mutants in the browser
```

---

## 4. License

h5i is licensed under the Apache License 2.0. See [LICENSE](LICENSE).
