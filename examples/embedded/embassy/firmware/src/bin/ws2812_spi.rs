//! embassy's `stm32f4/src/bin/ws2812_spi.rs`, with the frame tables computed
//! by the verified `ws2812_kernel::encode` instead of written by hand.
//!
//! A WS2812 on PB5 (SPI1 MOSI). The SPI sends one 16-bit frame per WS2812
//! bit, so it must run at 16 x 800 kHz = 12.8 MHz: SYSCLK 25.5 MHz from a
//! 12 MHz HSE, APB2 / 2. The clock tree and the DMA are trusted; what is
//! proven is the content of every frame sent (`ws2812/proofs`).

#![no_std]
#![no_main]

use embassy_executor::Spawner;
use embassy_stm32::time::khz;
use embassy_stm32::{bind_interrupts, dma, peripherals, spi};
use embassy_time::{Duration, Ticker, Timer};
use panic_halt as _;
use ws2812_kernel::{DIM_WHITE, OFF, encode};

bind_interrupts!(struct Irqs {
    DMA2_STREAM3 => dma::InterruptHandler<peripherals::DMA2_CH3>;
});

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    let mut config = embassy_stm32::Config::default();
    {
        use embassy_stm32::rcc::{
            Hse, HseMode, Pll, PllMul, PllPDiv, PllPreDiv, PllSource, Sysclk,
        };
        use embassy_stm32::time::mhz;
        config.rcc.hse = Some(Hse {
            freq: mhz(12),
            mode: HseMode::Oscillator,
        });
        config.rcc.pll_src = PllSource::HSE;
        config.rcc.pll = Some(Pll {
            prediv: PllPreDiv::DIV6,
            mul: PllMul::MUL102,
            divp: Some(PllPDiv::DIV8),
            divq: None,
            divr: None,
        });
        config.rcc.sys = Sysclk::PLL1_P;
    }
    let p = embassy_stm32::init(config);

    let mut spi_config = spi::Config::default();
    spi_config.frequency = khz(12_800);
    let mut ws2812 = spi::Spi::new_txonly_nosck(p.SPI1, p.PB5, p.DMA2_CH3, Irqs, spi_config);

    let colors = [encode(OFF), encode(DIM_WHITE)];
    let mut ticker = Ticker::every(Duration::from_millis(500));
    loop {
        for frames in &colors {
            // A failed transfer leaves the LED as it was; try the next colour.
            let _ = ws2812.write(frames).await;
            // The LED latches after at least 50 us low.
            Timer::after_micros(50).await;
            ticker.next().await;
        }
    }
}
