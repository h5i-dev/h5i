//! embassy's `stm32f4/src/bin/flash.rs` on an STM32F407VG (1 MiB, one
//! bank), with each region checked by the verified `flash_kernel` before
//! it is erased or written.
//!
//! The original unwraps every flash call and tests three regions, one of
//! them across a second bank the F407 lacks. Here a region is erased only
//! if `erase_range` names its sectors (`flash/proofs`: exactly the regions
//! of whole sectors), a write is made only if `write_ok` accepts it, and
//! the read-back is compared with what `program` says an erased byte
//! becomes. Results go to USART2 (PA2, 115200). The flash controller and
//! its driver are trusted, and so is that sectors 5 and 11 hold no firmware.

#![no_std]
#![no_main]

use embassy_executor::Spawner;
use embassy_stm32::flash::{Blocking, Flash};
use embassy_stm32::mode::Blocking as BlockingMode;
use embassy_stm32::usart::{Config as UartConfig, UartTx};
use flash_kernel::{ERASED, KIB, erase_range, program, write_ok};
use panic_halt as _;

type Out = UartTx<'static, BlockingMode>;

fn say(out: &mut Out, s: &[u8]) {
    let _ = out.blocking_write(s);
}

fn test_region(f: &mut Flash<'_, Blocking>, out: &mut Out, from: u32, to: u32) {
    let Some((_first, _last)) = erase_range(from, to) else {
        say(out, b"refused: not whole sectors of this flash\r\n");
        return;
    };
    let mut buf = [0u8; 32];
    if f.blocking_erase(from, to).is_err() {
        say(out, b"erase failed\r\n");
        return;
    }
    if f.blocking_read(from, &mut buf).is_err() || buf.iter().any(|&b| b != ERASED) {
        say(out, b"not erased\r\n");
        return;
    }
    let mut data = [0u8; 32];
    for (i, d) in data.iter_mut().enumerate() {
        *d = i as u8 + 1;
    }
    if !write_ok(from, data.len() as u32) || f.blocking_write(from, &data).is_err() {
        say(out, b"write failed\r\n");
        return;
    }
    if f.blocking_read(from, &mut buf).is_err() {
        say(out, b"read failed\r\n");
        return;
    }
    // Over an erased byte, programming `d` reads back `d` (`program_erased`).
    let ok = buf
        .iter()
        .zip(data.iter())
        .all(|(&got, &d)| got == program(ERASED, d));
    say(out, if ok { b"ok\r\n" } else { b"mismatch\r\n" });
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
    say(&mut out, b"Hello Flash!\r\n");
    let mut f = Flash::new_blocking(p.FLASH);

    say(&mut out, b"sector 5: ");
    test_region(&mut f, &mut out, 128 * KIB, 256 * KIB);
    say(
        &mut out,
        b"896 KiB..1152 KiB (the original's second bank): ",
    );
    test_region(&mut f, &mut out, (1024 - 128) * KIB, (1024 + 128) * KIB);
    say(&mut out, b"sector 11: ");
    test_region(&mut f, &mut out, (1024 - 128) * KIB, 1024 * KIB);
    say(&mut out, b"sector 5 + 1 KiB: ");
    test_region(&mut f, &mut out, 128 * KIB, 257 * KIB);
    loop {
        cortex_m::asm::wfi();
    }
}
