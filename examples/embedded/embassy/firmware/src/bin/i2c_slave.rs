//! embassy's `stm32f4/src/bin/i2c_slave_async.rs`, with the buffer kept by
//! the verified `i2c_slave_kernel`.
//!
//! I2C1 (PB8 SCL, PB9 SDA) answers at address 0x42. The original lets the
//! driver write a controller's bytes straight into the shared buffer, so a
//! transfer that fails halfway leaves it half written. Here they land in a
//! scratch buffer and `on_write` takes them only from a transfer that
//! completed (`i2c_slave/proofs`); a read returns the buffer (`on_read`).
//! The I2C peripheral, its driver and the DMA are trusted.

#![no_std]
#![no_main]

use embassy_executor::Spawner;
use embassy_stm32::i2c::{self, I2c, SlaveAddrConfig, SlaveCommand, SlaveCommandKind};
use embassy_stm32::time::Hertz;
use embassy_stm32::{bind_interrupts, dma, peripherals};
use embassy_time::Timer;
use i2c_slave_kernel::{ADDRESS, BUFFER_SIZE, INITIAL, on_read, on_write};
use panic_halt as _;

bind_interrupts!(struct Irqs {
    I2C1_EV => i2c::EventInterruptHandler<peripherals::I2C1>;
    I2C1_ER => i2c::ErrorInterruptHandler<peripherals::I2C1>;
    DMA1_STREAM0 => dma::InterruptHandler<peripherals::DMA1_CH0>;
    DMA1_STREAM6 => dma::InterruptHandler<peripherals::DMA1_CH6>;
});

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    let p = embassy_stm32::init(Default::default());
    let mut config = i2c::Config::default();
    config.frequency = Hertz(100_000);
    let master = I2c::new(p.I2C1, p.PB8, p.PB9, p.DMA1_CH6, p.DMA1_CH0, Irqs, config);
    let mut target = master.into_slave_multimaster(SlaveAddrConfig::basic(ADDRESS));

    let mut regs = INITIAL;
    loop {
        match target.listen().await {
            Ok(SlaveCommand {
                kind: SlaveCommandKind::Write,
                ..
            }) => {
                let mut rx = [0u8; BUFFER_SIZE];
                let received = target.respond_to_write(&mut rx).await.ok();
                regs = on_write(&regs, &rx, received);
            }
            Ok(SlaveCommand {
                kind: SlaveCommandKind::Read,
                ..
            }) => {
                let _ = target.respond_to_read(&on_read(&regs)).await;
            }
            Err(_) => Timer::after_millis(100).await,
        }
    }
}
