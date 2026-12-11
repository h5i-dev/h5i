//! The button logic of embassy's `stm32f4/src/bin/button_exti.rs` and
//! `rp/src/bin/debounce.rs`, as an h5i-app kernel.
//!
//! `button_exti` reports "Pressed" and "Released" on each edge;
//! `debounce` reads the level again 20 ms after an edge, keeps only real
//! changes, and classifies a press by how long it lasts: released within
//! 1 s, "Held" at 1 s, "Long Held" at 5 s. The original takes any debounced
//! change for a press, so a button already down at boot makes its release
//! a "press".
//!
//! Here the async shell waits for edges and deadlines and feeds the kernel
//! debounced levels (`debounced`) and deadline ticks; `step` decides what
//! to report. `proofs/` proves that `step` never panics (times are `u64`
//! milliseconds; nothing overflows, whatever the inputs), that reports
//! follow `Press (Held (LongHeld)?)? Release` press after press, that
//! `Held` and `LongHeld` come only at or after 1 s and 5 s into the press and
//! no later than the first tick past them, and that `Release` carries the
//! time since the press.

#![no_std]

pub const DEBOUNCE_MS: u64 = 20;
pub const HELD_MS: u64 = 1_000;
pub const LONG_MS: u64 = 5_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Up,
    /// Down since `start`, less than `HELD_MS` ago as far as ticks have told.
    Down {
        start: u64,
    },
    Held {
        start: u64,
    },
    LongHeld {
        start: u64,
    },
}

pub const INITIAL: Phase = Phase::Up;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    /// The debounced level changed: the button is now down (`true`) or up.
    Level { down: bool, now: u64 },
    /// A deadline (`next_deadline`) passed.
    Tick { now: u64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Report {
    Nothing,
    Press,
    Held,
    LongHeld,
    /// Released, `ms` after the press.
    Release {
        ms: u64,
    },
}

/// The level after an edge and a `DEBOUNCE_MS` wait, if it really changed.
pub fn debounced(before: bool, after: bool) -> Option<bool> {
    if before != after { Some(after) } else { None }
}

/// `now - start`, or 0 if a clock went backwards.
pub fn elapsed(start: u64, now: u64) -> u64 {
    if now >= start { now - start } else { 0 }
}

/// `start + d`, saturating.
fn after(start: u64, d: u64) -> u64 {
    if start <= u64::MAX - d {
        start + d
    } else {
        u64::MAX
    }
}

/// When the shell should send the next `Tick`, if any.
pub fn next_deadline(p: &Phase) -> Option<u64> {
    match p {
        Phase::Up => None,
        Phase::Down { start } => Some(after(*start, HELD_MS)),
        Phase::Held { start } => Some(after(*start, LONG_MS)),
        Phase::LongHeld { .. } => None,
    }
}

pub fn step(p: &Phase, i: &Input) -> (Phase, Report) {
    match i {
        Input::Level { down, now } => {
            let down = *down;
            match p {
                Phase::Up => {
                    if down {
                        (Phase::Down { start: *now }, Report::Press)
                    } else {
                        (Phase::Up, Report::Nothing)
                    }
                }
                Phase::Down { start } | Phase::Held { start } | Phase::LongHeld { start } => {
                    if down {
                        (*p, Report::Nothing)
                    } else {
                        (
                            Phase::Up,
                            Report::Release {
                                ms: elapsed(*start, *now),
                            },
                        )
                    }
                }
            }
        }
        Input::Tick { now } => match p {
            Phase::Down { start } => {
                if elapsed(*start, *now) >= HELD_MS {
                    (Phase::Held { start: *start }, Report::Held)
                } else {
                    (*p, Report::Nothing)
                }
            }
            Phase::Held { start } => {
                if elapsed(*start, *now) >= LONG_MS {
                    (Phase::LongHeld { start: *start }, Report::LongHeld)
                } else {
                    (*p, Report::Nothing)
                }
            }
            _ => (*p, Report::Nothing),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(inputs: &[Input]) -> [Report; 8] {
        let mut p = INITIAL;
        let mut out = [Report::Nothing; 8];
        let mut k = 0;
        for i in inputs {
            let (n, r) = step(&p, i);
            p = n;
            if r != Report::Nothing {
                out[k] = r;
                k += 1;
            }
        }
        out
    }

    #[test]
    fn short_and_long() {
        use Input::*;
        let r = run(&[
            Level {
                down: true,
                now: 100,
            },
            Tick { now: 600 },
            Level {
                down: false,
                now: 700,
            },
        ]);
        assert_eq!(r[..2], [Report::Press, Report::Release { ms: 600 }]);
        let r = run(&[
            Level { down: true, now: 0 },
            Tick { now: 1000 },
            Tick { now: 5000 },
            Level {
                down: false,
                now: 6000,
            },
        ]);
        assert_eq!(
            r[..4],
            [
                Report::Press,
                Report::Held,
                Report::LongHeld,
                Report::Release { ms: 6000 }
            ]
        );
        // Released at boot: no press.
        assert_eq!(
            run(&[Level {
                down: false,
                now: 5
            }])[0],
            Report::Nothing
        );
    }

    #[test]
    fn no_overflow() {
        assert_eq!(
            next_deadline(&Phase::Down {
                start: u64::MAX - 1
            }),
            Some(u64::MAX)
        );
        assert_eq!(
            step(
                &Phase::Down { start: 10 },
                &Input::Level {
                    down: false,
                    now: 5
                }
            )
            .1,
            Report::Release { ms: 0 }
        );
    }
}
