//! The buffer of embassy's `stm32f4/src/bin/i2c_slave_async.rs`, as an
//! h5i-app kernel.
//!
//! The original answers at address 0x42 with an 8-byte buffer: a write from
//! the controller lands in it, a read returns it. The driver writes the
//! received bytes straight into the shared buffer, so a transfer that fails
//! halfway leaves it half updated.
//!
//! Here the firmware receives into a scratch buffer and hands the outcome
//! to `on_write`, which takes the received prefix only if the transfer
//! succeeded. `proofs/` proves that a successful write of `n` bytes sets the
//! first `min(n, 8)` and keeps the rest, that a failed one changes nothing,
//! that a read returns the buffer, and so that a read returns the bytes of
//! the last complete write.

#![no_std]

pub const ADDRESS: u8 = 0x42;
pub const BUFFER_SIZE: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Regs {
    pub buf: [u8; BUFFER_SIZE],
}

pub const INITIAL: Regs = Regs {
    buf: [0; BUFFER_SIZE],
};

/// Byte `k` after a write of `n` bytes: the received one if it was written.
fn pick(k: usize, n: usize, new: u8, old: u8) -> u8 {
    if k < n { new } else { old }
}

/// After a controller write into `rx`: `Some(n)` bytes received, or `None`
/// if the transfer failed.
pub fn on_write(r: &Regs, rx: &[u8; BUFFER_SIZE], received: Option<usize>) -> Regs {
    match received {
        None => *r,
        Some(n) => Regs {
            buf: [
                pick(0, n, rx[0], r.buf[0]),
                pick(1, n, rx[1], r.buf[1]),
                pick(2, n, rx[2], r.buf[2]),
                pick(3, n, rx[3], r.buf[3]),
                pick(4, n, rx[4], r.buf[4]),
                pick(5, n, rx[5], r.buf[5]),
                pick(6, n, rx[6], r.buf[6]),
                pick(7, n, rx[7], r.buf[7]),
            ],
        },
    }
}

/// What a controller read gets.
pub fn on_read(r: &Regs) -> [u8; BUFFER_SIZE] {
    r.buf
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_and_failed() {
        let r = on_write(&INITIAL, &[1, 2, 3, 4, 5, 6, 7, 8], Some(3));
        assert_eq!(on_read(&r), [1, 2, 3, 0, 0, 0, 0, 0]);
        assert_eq!(on_write(&r, &[9; 8], None), r);
        assert_eq!(on_read(&on_write(&r, &[9; 8], Some(20))), [9; 8]);
    }
}
