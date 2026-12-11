//! embassy's `stm32f4/src/bin/can.rs`, with the frames, the counter and
//! the check of what comes back from the verified `can_kernel`.
//!
//! CAN1 (PA11 RX, PA12 TX) in silent loopback at 1 Mbit/s, accepting every
//! frame. Frame `i` has standard identifier `i` and data byte `i`
//! (`frame`); `can/proofs` proves the identifier is always a valid 11-bit
//! one, so building it cannot fail, that `next` cycles through all 256
//! frames, and that `echoed` holds exactly when the frame came back
//! unchanged. Each result goes to USART2 (PA2, 115200). The bxCAN
//! peripheral, its driver and the filter bank set by `Mask32::accept_all`
//! are trusted; `accepts(&ACCEPT_ALL, ..)` is what that bank does
//! (`accept_all`).

#![no_std]
#![no_main]

use can_kernel::{ACCEPT_ALL, Frame as KFrame, accepts, echoed, frame, next};
use embassy_executor::Spawner;
use embassy_stm32::bind_interrupts;
use embassy_stm32::can::filter::Mask32;
use embassy_stm32::can::{
    Can, Fifo, Frame, Id, Rx0InterruptHandler, Rx1InterruptHandler, SceInterruptHandler,
    StandardId, TxInterruptHandler,
};
use embassy_stm32::peripherals::CAN1;
use embassy_stm32::usart::{Config as UartConfig, UartTx};
use panic_halt as _;

bind_interrupts!(struct Irqs {
    CAN1_RX0 => Rx0InterruptHandler<CAN1>;
    CAN1_RX1 => Rx1InterruptHandler<CAN1>;
    CAN1_SCE => SceInterruptHandler<CAN1>;
    CAN1_TX => TxInterruptHandler<CAN1>;
});

fn from_hw(f: &Frame) -> Option<KFrame> {
    let Id::Standard(id) = f.id() else {
        return None;
    };
    let data = f.data();
    Some(KFrame {
        id: id.as_raw(),
        len: data.len() as u8,
        data0: data.first().copied().unwrap_or(0),
    })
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

    let mut can = Can::new(p.CAN1, p.PA11, p.PA12, Irqs);
    can.modify_filters()
        .enable_bank(0, Fifo::Fifo0, Mask32::accept_all());
    can.modify_config()
        .set_loopback(true)
        .set_silent(true)
        .set_bitrate(1_000_000);
    can.enable().await;

    let mut i: u8 = 0;
    loop {
        let sent = frame(i);
        // Valid for every `i` (`frame_valid`): `None` never happens.
        let Some(id) = StandardId::new(sent.id) else {
            continue;
        };
        let Ok(tx) = Frame::new_data(id, &[sent.data0]) else {
            continue;
        };
        can.write(&tx).await;
        let line: &[u8] = match can.read().await {
            Ok(env) => match from_hw(&env.frame) {
                Some(got) if accepts(&ACCEPT_ALL, got.id) && echoed(&sent, &got) => {
                    b"frame echoed\r\n"
                }
                Some(_) => b"frame changed\r\n",
                None => b"extended frame\r\n",
            },
            Err(_) => b"bus error\r\n",
        };
        let _ = out.blocking_write(line);
        i = next(i);
    }
}
