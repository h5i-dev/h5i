//! Running h5i kernels on a device: their state, shared between tasks and
//! interrupt handlers, and kept across resets. No HTTP: `h5i-app-server`
//! serves these engines over a network or a UART.
//!
//! - [`SharedKernel`]: a [`h5i_app_core::Kernel`]'s state, stepped by any
//!   task. One copy, nothing saved.
//! - [`DeviceEngine`]: a [`h5i_app_core::TransactionalKernel`]'s committed
//!   state, saved to a [`Store`] before it is seen, with idempotency keys
//!   ([`ReplyTable`]) kept across resets, readable from interrupt handlers.
//! - [`store::FlashStore`] (feature `flash`): a [`Store`] in NOR flash,
//!   crash-consistent; its protocol core ([`store_core`]) is extracted to
//!   Lean and proven (`proofs/FlashStoreProofs.lean`).
//!
//! `#![no_std]`, no allocator; the locks are Embassy's (`embassy-sync`), so
//! it runs under any executor.

#![no_std]
// No `Send` bound on `Store`: a device store runs on one executor.
#![allow(async_fn_in_trait)]

// Tests run on a host.
#[cfg(test)]
extern crate std;

pub mod engine;
#[cfg(feature = "flash")]
pub mod replay;
pub mod shared;
#[cfg(feature = "flash")]
pub mod store;
pub mod store_core;
#[cfg(test)]
mod tests;

pub use engine::*;
pub use shared::SharedKernel;
