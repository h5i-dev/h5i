//! embassy's `stm32f4/src/bin/button_exti.rs` and `rp/src/bin/debounce.rs`
//! on the STM32F4-Discovery user button (PA0, active high, EXTI0), with
//! what to report decided by the verified `button_kernel::step`.
//!
//! The shell waits for an edge or the kernel's next deadline. After an
//! edge it waits `DEBOUNCE_MS`, reads the level again and passes it on only
//! if it really changed (`debounced`). Reports go to USART2 (PA2, 115200).
//! `button/proofs` proves what `step` reports; the EXTI, the timer and the
//! UART are trusted, and a bounce longer than `DEBOUNCE_MS` reads as a press.

#![no_std]
#![no_main]

use button_kernel::{DEBOUNCE_MS, INITIAL, Input, Report, debounced, next_deadline, step};
use embassy_executor::Spawner;
use embassy_futures::select::{Either, select};
use embassy_stm32::exti::{self, ExtiInput};
use embassy_stm32::gpio::Pull;
use embassy_stm32::usart::{Config as UartConfig, UartTx};
use embassy_stm32::{bind_interrupts, interrupt};
use embassy_time::{Instant, Timer};
use panic_halt as _;

bind_interrupts!(struct Irqs {
    EXTI0 => exti::InterruptHandler<interrupt::typelevel::EXTI0>;
});

/// `n` in decimal, into `buf`; the digits written.
fn decimal(mut n: u64, buf: &mut [u8; 20]) -> &[u8] {
    let mut i = buf.len();
    loop {
        i -= 1;
        buf[i] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            return &buf[i..];
        }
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
    let mut button = ExtiInput::new(p.PA0, p.EXTI0, Pull::Down, Irqs);
    let _ = out.blocking_write(b"Press the USER button...\r\n");

    let mut phase = INITIAL;
    loop {
        let before = button.is_high();
        let input = match next_deadline(&phase) {
            None => {
                button.wait_for_any_edge().await;
                None
            }
            Some(t) => match select(
                button.wait_for_any_edge(),
                Timer::at(Instant::from_millis(t)),
            )
            .await
            {
                Either::First(()) => None,
                Either::Second(()) => Some(Input::Tick {
                    now: Instant::now().as_millis(),
                }),
            },
        };
        let input = match input {
            Some(tick) => tick,
            None => {
                Timer::after_millis(DEBOUNCE_MS).await;
                match debounced(before, button.is_high()) {
                    Some(down) => Input::Level {
                        down,
                        now: Instant::now().as_millis(),
                    },
                    None => continue,
                }
            }
        };
        let (next, report) = step(&phase, &input);
        phase = next;
        let mut buf = [0u8; 20];
        let _ = match report {
            Report::Nothing => Ok(()),
            Report::Press => out.blocking_write(b"Pressed\r\n"),
            Report::Held => out.blocking_write(b"Held\r\n"),
            Report::LongHeld => out.blocking_write(b"Long held\r\n"),
            Report::Release { ms } => out
                .blocking_write(b"Released after ")
                .and_then(|_| out.blocking_write(decimal(ms, &mut buf)))
                .and_then(|_| out.blocking_write(b" ms\r\n")),
        };
    }
}
