//! The flash geometry behind embassy's `stm32f4/src/bin/flash.rs`, for the
//! STM32F407VG (1 MiB, one bank), as an h5i-app kernel.
//!
//! The original erases and rewrites three regions and unwraps every result,
//! so a region that is not whole sectors, or does not exist on the chip,
//! panics. One of its regions crosses into a second bank that the F407 does
//! not have. Here `erase_range` names the sectors a region covers, and only
//! for a region of whole sectors; `write_ok` checks a write's alignment and
//! bounds; `program` is what NOR programming does to a byte.
//!
//! `proofs/` proves that the sector map tiles the flash exactly, that
//! `sector_of` finds the one sector holding an offset, that `erase_range`
//! accepts exactly the regions made of whole sectors and returns their
//! first and last, that `write_ok` accepts exactly the aligned in-bounds
//! writes, and that a byte programmed after an erase reads back as written
//! (programming can only clear bits).

#![no_std]

pub const KIB: u32 = 1024;
pub const FLASH_SIZE: u32 = 1024 * KIB;
pub const SECTORS: u8 = 12;
/// The F4's programming unit with a 32-bit parallelism (`WRITE_SIZE`).
pub const WRITE_SIZE: u32 = 4;
/// What an erased byte reads as.
pub const ERASED: u8 = 0xFF;

/// Sectors 0-3 are 16 KiB, 4 is 64 KiB, 5-11 are 128 KiB.
pub fn sector_size(i: u8) -> u32 {
    if i < 4 {
        16 * KIB
    } else if i == 4 {
        64 * KIB
    } else if i < SECTORS {
        128 * KIB
    } else {
        0
    }
}

/// Where sector `i` starts; `FLASH_SIZE` for `i >= SECTORS`.
pub fn sector_start(i: u8) -> u32 {
    if i <= 4 {
        i as u32 * 16 * KIB
    } else if i < SECTORS {
        (i as u32 - 4) * 128 * KIB
    } else {
        FLASH_SIZE
    }
}

/// The sector holding `offset`.
pub fn sector_of(offset: u32) -> Option<u8> {
    if offset < 64 * KIB {
        Some((offset / (16 * KIB)) as u8)
    } else if offset < 128 * KIB {
        Some(4)
    } else if offset < FLASH_SIZE {
        Some((offset / (128 * KIB)) as u8 + 4)
    } else {
        None
    }
}

/// `offset` is where a sector starts, or the end of the flash.
pub fn is_boundary(offset: u32) -> bool {
    match sector_of(offset) {
        Some(i) => sector_start(i) == offset,
        None => offset == FLASH_SIZE,
    }
}

/// The first and last sectors of `[from, to)`, if it is whole sectors.
pub fn erase_range(from: u32, to: u32) -> Option<(u8, u8)> {
    if from < to && is_boundary(from) && is_boundary(to) {
        match (sector_of(from), sector_of(to - 1)) {
            (Some(a), Some(b)) => Some((a, b)),
            _ => None,
        }
    } else {
        None
    }
}

/// A write of `len` bytes at `offset` is aligned and inside the flash.
pub fn write_ok(offset: u32, len: u32) -> bool {
    offset % WRITE_SIZE == 0
        && len % WRITE_SIZE == 0
        && offset <= FLASH_SIZE
        && len <= FLASH_SIZE - offset
}

/// What a byte reads as after programming `new` over `old`: NOR
/// programming only clears bits.
pub fn program(old: u8, new: u8) -> u8 {
    old & new
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regions() {
        // The original's sector 5.
        assert_eq!(erase_range(128 * KIB, 256 * KIB), Some((5, 5)));
        // Its region across banks: past the end of a 1 MiB part.
        assert_eq!(erase_range((1024 - 128) * KIB, (1024 + 128) * KIB), None);
        assert_eq!(erase_range(0, FLASH_SIZE), Some((0, 11)));
        assert_eq!(erase_range(16 * KIB, 64 * KIB), Some((1, 3)));
        assert_eq!(erase_range(16 * KIB, 70 * KIB), None);
        assert_eq!(sector_of(FLASH_SIZE - 1), Some(11));
        assert!(write_ok(128 * KIB, 32));
        assert!(!write_ok(128 * KIB + 1, 32));
    }
}
