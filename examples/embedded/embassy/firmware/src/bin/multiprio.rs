//! embassy's `stm32f4/src/bin/multiprio.rs`, with each task's CPU budget
//! and sleep, and the bound on `low`'s rounds, from the verified
//! `multiprio_kernel`.
//!
//! Three executors as in the original: `high` in UART4's interrupt at
//! priority 6, `med` in UART5's at priority 7, `low` in thread mode. Each
//! task works in 1 ms slices (`block_for`, which waits on the clock, so a
//! preempted slice takes less CPU, never more), so a round never takes
//! more CPU than its budget; then it sleeps. `low` times each round and
//! prints it on USART2 (PA2, 115200) with `within_bound`.
//!
//! `multiprio/proofs/temporal` proves, for fixed-priority preemptive
//! scheduling with these budgets and any late wakeups, that a round of
//! `low` ends within `LOW_RESPONSE_MS` of being due, and that `low` keeps
//! finishing rounds. The NVIC, the executors, the time driver and their
//! overheads are trusted to schedule as that model does.

#![no_std]
#![no_main]

use cortex_m_rt::entry;
use embassy_executor::{Executor, InterruptExecutor};
use embassy_stm32::interrupt;
use embassy_stm32::interrupt::{InterruptExt, Priority};
use embassy_stm32::mode::Blocking;
use embassy_stm32::usart::{Config as UartConfig, UartTx};
use embassy_time::{Duration, Instant, Timer, block_for};
use multiprio_kernel::{
    HIGH_SLEEP_MS, HIGH_WORK_MS, LOW_SLEEP_MS, LOW_WORK_MS, MED_SLEEP_MS, MED_WORK_MS, within_bound,
};
use panic_halt as _;
use static_cell::StaticCell;

/// `ms` of CPU at most, in 1 ms slices.
fn work(ms: u32) {
    for _ in 0..ms {
        block_for(Duration::from_millis(1));
    }
}

#[embassy_executor::task]
async fn run_high() {
    loop {
        work(HIGH_WORK_MS);
        Timer::after_millis(HIGH_SLEEP_MS as u64).await;
    }
}

#[embassy_executor::task]
async fn run_med() {
    loop {
        work(MED_WORK_MS);
        Timer::after_millis(MED_SLEEP_MS as u64).await;
    }
}

fn write_u64(out: &mut UartTx<'static, Blocking>, mut v: u64) {
    let mut buf = [0u8; 20];
    let mut i = buf.len();
    loop {
        i -= 1;
        buf[i] = b'0' + (v % 10) as u8;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    let _ = out.blocking_write(&buf[i..]);
}

#[embassy_executor::task]
async fn run_low(mut out: UartTx<'static, Blocking>) {
    loop {
        let start = Instant::now();
        work(LOW_WORK_MS);
        let ms = start.elapsed().as_millis();
        let _ = out.blocking_write(b"[low] round in ");
        write_u64(&mut out, ms);
        let verdict: &[u8] = if within_bound(ms) {
            b" ms: within bound\r\n"
        } else {
            b" ms: OVER BOUND\r\n"
        };
        let _ = out.blocking_write(verdict);
        Timer::after_millis(LOW_SLEEP_MS as u64).await;
    }
}

static EXECUTOR_HIGH: InterruptExecutor = InterruptExecutor::new();
static EXECUTOR_MED: InterruptExecutor = InterruptExecutor::new();
static EXECUTOR_LOW: StaticCell<Executor> = StaticCell::new();

#[interrupt]
unsafe fn UART4() {
    unsafe { EXECUTOR_HIGH.on_interrupt() }
}

#[interrupt]
unsafe fn UART5() {
    unsafe { EXECUTOR_MED.on_interrupt() }
}

#[entry]
fn main() -> ! {
    let p = embassy_stm32::init(Default::default());
    let mut cfg = UartConfig::default();
    cfg.baudrate = 115_200;
    let Ok(mut out) = UartTx::new_blocking(p.USART2, p.PA2, cfg) else {
        loop {
            cortex_m::asm::wfi();
        }
    };
    let _ = out.blocking_write(b"Hello multiprio!\r\n");

    interrupt::UART4.set_priority(Priority::P6);
    let spawner = EXECUTOR_HIGH.start(interrupt::UART4);
    spawner.spawn(run_high().unwrap());

    interrupt::UART5.set_priority(Priority::P7);
    let spawner = EXECUTOR_MED.start(interrupt::UART5);
    spawner.spawn(run_med().unwrap());

    let executor = EXECUTOR_LOW.init(Executor::new());
    executor.run(|spawner| {
        spawner.spawn(run_low(out).unwrap());
    });
}
