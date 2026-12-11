//! The timing plan of embassy's `stm32f4/src/bin/multiprio.rs`, as an
//! h5i-app kernel.
//!
//! The original runs three tasks on three executors: `high` in an interrupt
//! at priority 6, `med` in one at priority 7, `low` in thread mode. Each
//! loops: compute for a while, then sleep. Higher priorities preempt lower
//! ones, so `low`'s computation takes longer than its CPU time; the
//! original prints how long, and says nothing about whether it ever ends.
//!
//! Here each task's CPU budget per round (`*_WORK_MS`) and its sleep
//! (`*_SLEEP_MS`) are the kernel's, and `LOW_RESPONSE_MS` bounds how long a
//! round of `low` can take from the moment it is due. `proofs/temporal`
//! proves, over every execution of a model of fixed-priority preemptive
//! scheduling with these constants (any task may wake late), that `low`
//! finishes each round within `LOW_RESPONSE_MS` and, if its timer keeps
//! firing, finishes rounds forever. `proofs/` proves the arithmetic the
//! bound rests on. The firmware runs the tasks with these numbers and
//! checks each measured round against `within_bound`.

#![no_std]

/// `high`: a tick, 1 ms of CPU, every 835 ms (27374 ticks of 32.768 kHz).
pub const HIGH_WORK_MS: u32 = 1;
pub const HIGH_SLEEP_MS: u32 = 835;
/// `med`: 1 s of CPU, then 715 ms of sleep (23421 ticks).
pub const MED_WORK_MS: u32 = 1000;
pub const MED_SLEEP_MS: u32 = 715;
/// `low`: 2 s of CPU, then 1007 ms of sleep (32983 ticks).
pub const LOW_WORK_MS: u32 = 2000;
pub const LOW_SLEEP_MS: u32 = 1007;

/// The longest a round of `low` takes from the moment it is due, preempted
/// by `high` and `med` at their worst.
pub const LOW_RESPONSE_MS: u32 = 5812;

/// Whether a measured round of `low` kept the bound.
pub fn within_bound(ms: u64) -> bool {
    ms <= LOW_RESPONSE_MS as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bound() {
        assert!(within_bound(5812));
        assert!(!within_bound(5813));
        // high and med together leave the CPU free some of the time.
        let (th, tm) = (HIGH_WORK_MS + HIGH_SLEEP_MS, MED_WORK_MS + MED_SLEEP_MS);
        assert!(HIGH_WORK_MS * tm + MED_WORK_MS * th < th * tm);
    }
}
