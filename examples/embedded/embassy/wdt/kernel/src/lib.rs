//! The loop of embassy's `stm32f4/src/bin/wdt.rs`, as an h5i-app kernel.
//!
//! The original unleashes the independent watchdog with a 1 s timeout,
//! blinks an LED (300 ms on, 300 ms off) and pets the watchdog at the end of
//! each of the first 5 blinks, then stops, so the MCU resets 1 s after the
//! last pet. Its counter is an `i32` incremented forever.
//!
//! Here `step` decides, for each blink, whether to pet, and counts only up
//! to `PETS` (it never overflows). `proofs/` proves that the watchdog is
//! petted at exactly the first `PETS` blinks, that `PERIOD_MS < TIMEOUT_MS`
//! so those pets keep it alive, and, in a timed model of the loop and the
//! watchdog, that the MCU is not reset before 4000 ms and is reset at
//! 4000 ms: 1 s after the 5th pet at 3000 ms.

#![no_std]

/// How many blinks end with a pet.
pub const PETS: u32 = 5;
/// One blink: 300 ms high, 300 ms low.
pub const HALF_PERIOD_MS: u64 = 300;
pub const PERIOD_MS: u64 = 2 * HALF_PERIOD_MS;
/// The watchdog's timeout, in microseconds as `IndependentWatchdog::new` takes it.
pub const TIMEOUT_US: u32 = 1_000_000;
pub const TIMEOUT_MS: u64 = 1_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Loop {
    /// Blinks that ended with a pet, up to `PETS`.
    pub petted: u32,
}

pub const INITIAL: Loop = Loop { petted: 0 };

/// At the end of a blink: the next state, and whether to pet the watchdog.
pub fn step(s: &Loop) -> (Loop, bool) {
    if s.petted < PETS {
        (
            Loop {
                petted: s.petted + 1,
            },
            true,
        )
    } else {
        (*s, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn five_pets() {
        let mut s = INITIAL;
        let mut pets = 0;
        for _ in 0..1000 {
            let (n, pet) = step(&s);
            if pet {
                pets += 1;
            }
            s = n;
        }
        assert_eq!(pets, 5);
    }
}
