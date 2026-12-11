//! The colour encoding of embassy's `stm32f4/src/bin/ws2812_spi.rs`, as an
//! h5i-app kernel.
//!
//! A WS2812 reads one bit per 1.25 us period from the length of a high
//! pulse. The SPI peripheral, clocked at 16 x 800 kHz in 16-bit frames,
//! sends one frame per WS2812 bit: `N0` (5 of 16 sixteenths high) for a 0,
//! `N1` (10 of 16) for a 1. A colour is 24 bits, green, red, blue, each byte
//! most significant bit first, followed by one all-low frame that holds the
//! line low.
//!
//! The original hard-codes the two colours it shows as frame tables;
//! `encode` computes the table for any colour. `proofs/` proves that it
//! sends exactly the bits of the colour in that order (so `encode` is
//! injective and `decode` inverts it), that it reproduces the original's two
//! tables, and the pulse widths of `N0` and `N1`.

#![no_std]

/// WS2812 bit 0: high for 5 of 16 sixteenths.
pub const N0: u16 = 0b1111_1000_0000_0000;
/// WS2812 bit 1: high for 10 of 16 sixteenths.
pub const N1: u16 = 0b1111_1111_1100_0000;
/// 24 colour bits and one trailing low frame.
pub const FRAMES: usize = 25;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color {
    pub g: u8,
    pub r: u8,
    pub b: u8,
}

/// The original's `TURN_OFF`.
pub const OFF: Color = Color { g: 0, r: 0, b: 0 };
/// The original's `DIM_WHITE`: bit 1 of each channel.
pub const DIM_WHITE: Color = Color { g: 2, r: 2, b: 2 };

/// The frame for the bit of `byte` selected by `mask`.
pub fn bit_frame(byte: u8, mask: u8) -> u16 {
    if byte & mask != 0 { N1 } else { N0 }
}

/// The 8 frames of one byte, most significant bit first.
pub fn byte_frames(x: u8) -> [u16; 8] {
    [
        bit_frame(x, 0x80),
        bit_frame(x, 0x40),
        bit_frame(x, 0x20),
        bit_frame(x, 0x10),
        bit_frame(x, 0x08),
        bit_frame(x, 0x04),
        bit_frame(x, 0x02),
        bit_frame(x, 0x01),
    ]
}

/// The SPI frames for one LED: green, red, blue, then a low frame.
pub fn encode(c: Color) -> [u16; FRAMES] {
    let g = byte_frames(c.g);
    let r = byte_frames(c.r);
    let b = byte_frames(c.b);
    [
        g[0], g[1], g[2], g[3], g[4], g[5], g[6], g[7], //
        r[0], r[1], r[2], r[3], r[4], r[5], r[6], r[7], //
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], //
        0,
    ]
}

/// The bit a frame stands for, read the way a WS2812 reads it: a pulse
/// still high at the 8th sixteenth is a 1.
pub fn frame_bit(w: u16) -> u8 {
    if w & 0x0100 != 0 { 1 } else { 0 }
}

/// The byte of 8 frames, most significant bit first.
pub fn decode_byte(f: &[u16; 8]) -> u8 {
    (frame_bit(f[0]) << 7)
        | (frame_bit(f[1]) << 6)
        | (frame_bit(f[2]) << 5)
        | (frame_bit(f[3]) << 4)
        | (frame_bit(f[4]) << 3)
        | (frame_bit(f[5]) << 2)
        | (frame_bit(f[6]) << 1)
        | frame_bit(f[7])
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;

    fn decode(w: &[u16; FRAMES]) -> Color {
        let part = |k: usize| {
            let mut f = [0u16; 8];
            f.copy_from_slice(&w[k..k + 8]);
            decode_byte(&f)
        };
        Color {
            g: part(0),
            r: part(8),
            b: part(16),
        }
    }

    #[test]
    fn original_tables() {
        assert_eq!(
            encode(OFF),
            [
                N0, N0, N0, N0, N0, N0, N0, N0, N0, N0, N0, N0, N0, N0, N0, N0, N0, N0, N0, N0, N0,
                N0, N0, N0, 0
            ]
        );
        assert_eq!(
            encode(DIM_WHITE),
            [
                N0, N0, N0, N0, N0, N0, N1, N0, N0, N0, N0, N0, N0, N0, N1, N0, N0, N0, N0, N0, N0,
                N0, N1, N0, 0
            ]
        );
    }

    #[test]
    fn round_trip() {
        for x in 0..=255u8 {
            let c = Color {
                g: x,
                r: x.wrapping_mul(7),
                b: !x,
            };
            assert_eq!(decode(&encode(c)), c);
        }
    }
}
