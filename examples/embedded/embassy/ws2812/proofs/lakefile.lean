import Lake
open Lake DSL

-- Pinned to the Aeneas commit that generated generated/Ws2812Kernel.lean.
require aeneas from git
  "https://github.com/AeneasVerif/aeneas" @ "b86120db3183b0107eb5f2637b11c424cd06ef1c" / "backends/lean"

require h5i_app_lib from "../../../../../crates/h5i-app-core/proofs"

package ws2812_proofs

-- Generated Lean: the extracted Rust (`h5i app extract`). Do not edit.
lean_lib Generated where
  srcDir := "generated"
  roots := #[`Ws2812Kernel]

-- Hand-written spec and proofs.
@[default_target] lean_lib Proofs where
  roots := #[`Proofs]
