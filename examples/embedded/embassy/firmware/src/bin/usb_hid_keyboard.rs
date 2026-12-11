//! embassy's `stm32f4/src/bin/usb_hid_keyboard.rs` on the STM32F4-Discovery
//! (user button PA0, USB OTG FS on PA11/PA12), with the reports decided by
//! the verified `usb_hid_keyboard_kernel`.
//!
//! The original sends a press or release report on each edge and drops a
//! report whose write fails, which can leave `a` held on the host. Here a
//! report is sent while `pending` has one and kept pending until a write
//! goes through (`usb_hid_keyboard/proofs`); a bus reset makes the host's
//! view "no key". The LED report from the host drives PD12 (Num Lock), PD13
//! (Caps Lock) and PD14 (Scroll Lock) through `leds`.
//!
//! Trusted: the USB stack and driver, the HID descriptor (`usbd-hid`), the
//! clock tree, EXTI and GPIO.

#![no_std]
#![no_main]

use core::cell::RefCell;

use embassy_executor::Spawner;
use embassy_futures::join::join;
use embassy_futures::select::{Either, select};
use embassy_stm32::exti::{self, ExtiInput};
use embassy_stm32::gpio::{Level, Output, Pull, Speed};
use embassy_stm32::time::Hertz;
use embassy_stm32::usb::Driver;
use embassy_stm32::{Config, bind_interrupts, interrupt, peripherals, usb};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::signal::Signal;
use embassy_time::Timer;
use embassy_usb::class::hid::{
    HidBootProtocol, HidReaderWriter, HidSubclass, ReportId, RequestHandler, State,
};
use embassy_usb::control::OutResponse;
use embassy_usb::{Builder, Handler};
use panic_halt as _;
use usb_hid_keyboard_kernel::{INITIAL, leds, on_button, on_reset, on_sent, pending};
use usbd_hid::descriptor::{KeyboardReport, SerializedDescriptor};

bind_interrupts!(struct Irqs {
    OTG_FS => usb::InterruptHandler<peripherals::USB_OTG_FS>;
    EXTI0 => exti::InterruptHandler<interrupt::typelevel::EXTI0>;
});

/// A bus reset or reconfiguration: the host forgot the keys.
static RESET: Signal<CriticalSectionRawMutex, ()> = Signal::new();

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    let mut config = Config::default();
    {
        use embassy_stm32::rcc::*;
        // 8 MHz crystal: 168 MHz SYSCLK, 48 MHz for USB.
        config.rcc.hse = Some(Hse {
            freq: Hertz(8_000_000),
            mode: HseMode::Oscillator,
        });
        config.rcc.pll_src = PllSource::HSE;
        config.rcc.pll = Some(Pll {
            prediv: PllPreDiv::DIV4,
            mul: PllMul::MUL168,
            divp: Some(PllPDiv::DIV2),
            divq: Some(PllQDiv::DIV7),
            divr: None,
        });
        config.rcc.ahb_pre = AHBPrescaler::DIV1;
        config.rcc.apb1_pre = APBPrescaler::DIV4;
        config.rcc.apb2_pre = APBPrescaler::DIV2;
        config.rcc.sys = Sysclk::PLL1_P;
        config.rcc.mux.clk48sel = mux::Clk48sel::PLL1_Q;
    }
    let p = embassy_stm32::init(config);

    let mut ep_out_buffer = [0u8; 256];
    let mut usb_config = usb::Config::default();
    usb_config.vbus_detection = false;
    let driver = Driver::new_fs(
        p.USB_OTG_FS,
        Irqs,
        p.PA12,
        p.PA11,
        &mut ep_out_buffer,
        usb_config,
    );

    let mut config = embassy_usb::Config::new(0xc0de, 0xcafe);
    config.manufacturer = Some("Embassy");
    config.product = Some("HID keyboard example (h5i)");
    config.serial_number = Some("12345678");
    config.max_power = 100;
    config.max_packet_size_0 = 64;

    let mut config_descriptor = [0; 256];
    let mut bos_descriptor = [0; 256];
    let mut msos_descriptor = [0; 256];
    let mut control_buf = [0; 64];
    let mut device_handler = ResetHandler;
    let mut state = State::new();
    let mut builder = Builder::new(
        driver,
        config,
        &mut config_descriptor,
        &mut bos_descriptor,
        &mut msos_descriptor,
        &mut control_buf,
    );
    builder.handler(&mut device_handler);

    let hid_config = embassy_usb::class::hid::Config {
        report_descriptor: KeyboardReport::desc(),
        request_handler: None,
        poll_ms: 60,
        max_packet_size: 64,
        // The kernel's reports are the boot keyboard layout, which is also
        // the input report of `KeyboardReport`'s descriptor.
        hid_subclass: HidSubclass::Boot,
        hid_boot_protocol: HidBootProtocol::Keyboard,
    };
    let hid = HidReaderWriter::<_, 1, 8>::new(&mut builder, &mut state, hid_config);
    let mut usb = builder.build();
    let usb_fut = usb.run();

    let mut button = ExtiInput::new(p.PA0, p.EXTI0, Pull::Down, Irqs);
    let (reader, mut writer) = hid.split();

    let in_fut = async {
        let mut k = INITIAL;
        loop {
            if RESET.try_take().is_some() {
                k = on_reset(&k);
            }
            if let Some(report) = pending(&k) {
                let ok = writer.write(&report).await.is_ok();
                k = on_sent(&k, ok);
                if !ok {
                    Timer::after_millis(10).await;
                }
                continue;
            }
            match select(button.wait_for_any_edge(), RESET.wait()).await {
                Either::First(()) => k = on_button(&k, button.is_high()),
                Either::Second(()) => k = on_reset(&k),
            }
        }
    };

    let leds_out = RefCell::new([
        Output::new(p.PD12, Level::Low, Speed::Low),
        Output::new(p.PD13, Level::Low, Speed::Low),
        Output::new(p.PD14, Level::Low, Speed::Low),
    ]);
    let mut handler = LedHandler { pins: &leds_out };
    let out_fut = async {
        reader.run(false, &mut handler).await;
    };

    join(usb_fut, join(in_fut, out_fut)).await;
}

struct LedHandler<'a, 'd> {
    pins: &'a RefCell<[Output<'d>; 3]>,
}

impl RequestHandler for LedHandler<'_, '_> {
    fn get_report(&mut self, _id: ReportId, _buf: &mut [u8]) -> Option<usize> {
        None
    }

    fn set_report(&mut self, _id: ReportId, data: &[u8]) -> OutResponse {
        if let Some(&b) = data.first() {
            let l = leds(b);
            let mut pins = self.pins.borrow_mut();
            pins[0].set_level(Level::from(l.num_lock));
            pins[1].set_level(Level::from(l.caps_lock));
            pins[2].set_level(Level::from(l.scroll_lock));
        }
        OutResponse::Accepted
    }
}

struct ResetHandler;

impl Handler for ResetHandler {
    fn reset(&mut self) {
        RESET.signal(());
    }

    fn configured(&mut self, _configured: bool) {
        RESET.signal(());
    }
}
