//! embassy's `stm32f4/src/bin/rtc.rs`, with the calendar decided by the
//! verified `rtc_kernel`.
//!
//! The original builds 2020-05-15 10:30:15 with `DateTime::from`, which
//! checks only that the day is in 1..=31 (it would take February 31) and
//! leaves the day of the week to the caller, then unwraps `set_datetime`.
//! Here the time comes from `rtc_kernel::date`, which accepts only real
//! dates, and the day of the week from `rtc_kernel::weekday`; both are
//! proven (`rtc/proofs`). The firmware prints each new RTC reading on
//! USART2 (PA2, 115200 baud) and whether it is the proven `tick` of the
//! previous one.
//!
//! Trusted: the RTC peripheral and its driver, the LSI/LSE clock, the UART.

#![no_std]
#![no_main]

use embassy_executor::Spawner;
use embassy_stm32::rtc::{DateTime as HwTime, DayOfWeek, Rtc, RtcConfig};
use embassy_stm32::usart::{Config as UartConfig, UartTx};
use embassy_time::Timer;
use panic_halt as _;
use rtc_kernel::{DateTime, date, format, tick, weekday};

fn day_of_week(w: u8) -> DayOfWeek {
    match w {
        1 => DayOfWeek::Monday,
        2 => DayOfWeek::Tuesday,
        3 => DayOfWeek::Wednesday,
        4 => DayOfWeek::Thursday,
        5 => DayOfWeek::Friday,
        6 => DayOfWeek::Saturday,
        // `weekday` of a valid date is 1..=7 (`rtc/proofs`: weekday_spec).
        _ => DayOfWeek::Sunday,
    }
}

fn from_hw(t: &HwTime) -> DateTime {
    DateTime {
        year: t.year(),
        month: t.month(),
        day: t.day(),
        hour: t.hour(),
        minute: t.minute(),
        second: t.second(),
    }
}

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    let p = embassy_stm32::init(Default::default());
    let mut cfg = UartConfig::default();
    cfg.baudrate = 115_200;
    let Ok(mut out) = UartTx::new_blocking(p.USART2, p.PA2, cfg) else {
        loop {
            cortex_m::asm::wfi();
        }
    };
    let _ = out.blocking_write(b"Hello RTC!\r\n");

    // Some only for a real date in 2000..=2099 (`date_spec`).
    let Some(start) = date(2020, 5, 15, 10, 30, 15) else {
        let _ = out.blocking_write(b"invalid start time\r\n");
        loop {
            cortex_m::asm::wfi();
        }
    };
    let (mut rtc, time) = Rtc::new(p.RTC, RtcConfig::default());
    let hw = HwTime::from(
        start.year,
        start.month,
        start.day,
        day_of_week(weekday(&start)),
        start.hour,
        start.minute,
        start.second,
        0,
    );
    if hw.map(|t| rtc.set_datetime(t)).is_err() {
        let _ = out.blocking_write(b"RTC refused the time\r\n");
    }

    // Read ten times a second and print each new reading: on a working RTC
    // each is the proven `tick` of the one before.
    let mut prev: Option<DateTime> = None;
    loop {
        if let Ok(now) = time.now() {
            let now = from_hw(&now);
            if prev != Some(now) {
                let _ = out.blocking_write(&format(&now));
                let note: &[u8] = match prev {
                    Some(p) if tick(&p) == now => b" +1s\r\n",
                    Some(_) => b" jump\r\n",
                    None => b"\r\n",
                };
                let _ = out.blocking_write(note);
                prev = Some(now);
            }
        }
        Timer::after_millis(100).await;
    }
}
