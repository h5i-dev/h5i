import Lake
open Lake DSL

-- Optional Veil temporal proofs for this example, on Veil's Lean toolchain;
-- `h5i app check` never needs them (see the thermostat's temporal/).
require h5i_app_veil from "../../../../../../crates/h5i-app-veil/proofs"

package usb_hid_keyboard_temporal

lean_lib UsbHidKeyboardKernel where
  srcDir := "../generated"
  roots := #[`UsbHidKeyboardKernel]

lean_lib Proofs where
  srcDir := ".."
  roots := #[`Proofs]

@[default_target] lean_lib UsbHidKeyboardTemporal where
  roots := #[`UsbHidKeyboardTemporal]
