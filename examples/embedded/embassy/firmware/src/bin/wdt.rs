//! embassy's `stm32f4/src/bin/wdt.rs`, with when to pet decided by the
//! verified `wdt_kernel::step`.
//!
//! The LED is on PD12 (the original uses PB7 of a Nucleo board). The
//! watchdog is petted at the end of the first 5 blinks only; `wdt/proofs`
//! proves that, and that in the timed model the MCU resets at 4000 ms. The
//! IWDG and its driver, and the timer, are trusted.

#![no_std]
#![no_main]

use embassy_executor::Spawner;
use embassy_stm32::gpio::{Level, Output, Speed};
use embassy_stm32::wdg::IndependentWatchdog;
use embassy_time::Timer;
use panic_halt as _;
use wdt_kernel::{HALF_PERIOD_MS, INITIAL, TIMEOUT_US, step};

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    let p = embassy_stm32::init(Default::default());
    let mut led = Output::new(p.PD12, Level::High, Speed::Low);
    let mut wdt = IndependentWatchdog::new(p.IWDG, TIMEOUT_US);
    wdt.unleash();

    let mut s = INITIAL;
    loop {
        led.set_high();
        Timer::after_millis(HALF_PERIOD_MS).await;
        led.set_low();
        Timer::after_millis(HALF_PERIOD_MS).await;
        let (next, pet) = step(&s);
        if pet {
            wdt.pet();
        }
        s = next;
    }
}
