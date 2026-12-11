import Lake
open Lake DSL

-- Optional Veil temporal proofs for this example, on Veil's Lean toolchain;
-- `h5i app check` never needs them (see the thermostat's temporal/).
require h5i_app_veil from "../../../../../../crates/h5i-app-veil/proofs"

package button_temporal

lean_lib ButtonKernel where
  srcDir := "../generated"
  roots := #[`ButtonKernel]

lean_lib Proofs where
  srcDir := ".."
  roots := #[`Proofs]

@[default_target] lean_lib ButtonTemporal where
  roots := #[`ButtonTemporal]
