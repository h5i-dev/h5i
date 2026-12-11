//! The frames of embassy's `stm32f4/src/bin/can.rs`, as an h5i-app kernel.
//!
//! The original runs CAN1 in loopback, accepting every frame, and sends
//! frame `i` with standard identifier `i` and the one data byte `i`,
//! unwrapping `StandardId::new(i)`, then reads it back, with `i` wrapping
//! at 256. It does not check what comes back.
//!
//! Here `frame` builds the frame, `next` advances the counter, `accepts`
//! is the bxCAN 32-bit mask filter on a standard identifier, and `echoed`
//! checks the frame read back. `proofs/` proves that every identifier is a
//! valid 11-bit one (so the unwrap cannot fail), that the counter visits
//! all 256 frames in turn, that the accept-all filter accepts every
//! identifier and an exact filter only its own, and that `echoed` holds
//! exactly when the frame read back is the one sent.

#![no_std]

/// The largest standard (11-bit) identifier.
pub const MAX_STANDARD_ID: u16 = 0x7FF;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    pub id: u16,
    pub len: u8,
    pub data0: u8,
}

/// Frame `i`: identifier `i`, one data byte `i`.
pub fn frame(i: u8) -> Frame {
    Frame {
        id: i as u16,
        len: 1,
        data0: i,
    }
}

pub fn next(i: u8) -> u8 {
    i.wrapping_add(1)
}

/// A 32-bit mask filter bank, read for a standard identifier: the
/// identifier sits in bits 21-31 of both the filter and the mask.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mask32 {
    pub id: u32,
    pub mask: u32,
}

pub const ACCEPT_ALL: Mask32 = Mask32 { id: 0, mask: 0 };

/// A filter that accepts only `id`.
pub fn exact(id: u16) -> Mask32 {
    Mask32 {
        id: (id as u32 & 0x7FF) << 21,
        mask: 0x7FF << 21,
    }
}

/// Whether the filter passes a data frame with standard identifier `id`.
pub fn accepts(f: &Mask32, id: u16) -> bool {
    let reg = (id as u32 & 0x7FF) << 21;
    reg & f.mask == f.id & f.mask
}

/// The frame read back is the one sent.
pub fn echoed(sent: &Frame, got: &Frame) -> bool {
    sent.id == got.id && sent.len == got.len && sent.data0 == got.data0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters() {
        assert!(accepts(&ACCEPT_ALL, 0x123));
        assert!(accepts(&exact(0x123), 0x123));
        assert!(!accepts(&exact(0x123), 0x124));
        assert_eq!(next(255), 0);
        assert!(frame(255).id <= MAX_STANDARD_ID);
    }
}
