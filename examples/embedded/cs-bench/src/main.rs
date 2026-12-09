//! How long a `DeviceEngine` masks interrupts, in CPU cycles (DWT CYCCNT).
//!
//! The critical-section implementation here is the single-core one
//! (`cpsid i`), timing every outermost section from its `acquire` to its
//! `release` (both included). Two kernels run through a
//! `DeviceEngine` with the default `CriticalSectionRawMutex`: the thermostat
//! (a 16-byte snapshot), and `Big`, whose 1 KiB snapshot is summed by every
//! `transition` and copied by every `apply`. Each does `N` writes and `N`
//! reads. The results land in `RESULTS`, which `scripts/embedded/cs-bench.sh`
//! reads through the Renode monitor.

#![no_std]
#![no_main]

use core::future::Future;
use core::pin::pin;
use core::task::{Context, Poll, Waker};

use cortex_m::peripheral::DWT;
use cortex_m_rt::entry;
use h5i_app_core::Kernel;
use h5i_app_server::kernel::DeviceEngine;
use panic_halt as _;
use thermostat_app::{SENSOR, Thermostat, outputs};
use thermostat_kernel::{Command, Device};

const N: u32 = 200;

/// Per workload: the longest section, the total, and how many there were.
#[repr(C)]
pub struct Sections {
    pub max: u32,
    pub total: u32,
    pub count: u32,
}

#[repr(C)]
pub struct Results {
    /// 0xC5B3_0001 once every workload has run.
    pub done: u32,
    pub thermostat_write: Sections,
    pub thermostat_read: Sections,
    pub big_write: Sections,
    pub big_read: Sections,
    /// Cycles of one `transition` + `apply` of `Big`, outside any section.
    pub big_prepare: u32,
    /// Every `acquire`, nested or not.
    pub acquires: u32,
}

const ZERO: Sections = Sections { max: 0, total: 0, count: 0 };

#[unsafe(no_mangle)]
pub static mut RESULTS: Results = Results {
    done: 0,
    thermostat_write: ZERO,
    thermostat_read: ZERO,
    big_write: ZERO,
    big_read: ZERO,
    big_prepare: 0,
    acquires: 0,
};

/// Where the sections of the running workload are counted.
static mut CURRENT: Sections = ZERO;
static mut START: u32 = 0;
/// Nesting depth: only outermost sections are timed.
static mut DEPTH: u32 = 0;

struct SingleCore;
critical_section::set_impl!(SingleCore);

unsafe impl critical_section::Impl for SingleCore {
    unsafe fn acquire() -> bool {
        let was_enabled = cortex_m::register::primask::read().is_inactive();
        cortex_m::interrupt::disable();
        unsafe {
            RESULTS.acquires += 1;
            if DEPTH == 0 {
                START = DWT::cycle_count();
            }
            DEPTH += 1;
        }
        was_enabled
    }

    unsafe fn release(was_enabled: bool) {
        unsafe {
            DEPTH -= 1;
            if DEPTH == 0 {
                let d = DWT::cycle_count().wrapping_sub(START);
                let c = &mut *core::ptr::addr_of_mut!(CURRENT);
                c.max = c.max.max(d);
                c.total = c.total.wrapping_add(d);
                c.count += 1;
            }
            if was_enabled {
                cortex_m::interrupt::enable();
            }
        }
    }
}

fn block_on<F: Future>(f: F) -> F::Output {
    let mut f = pin!(f);
    let mut cx = Context::from_waker(Waker::noop());
    loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
    }
}

/// Run `f`, counting its sections into `out`.
fn measure(out: *mut Sections, f: impl FnOnce()) {
    unsafe { CURRENT = ZERO };
    f();
    unsafe { core::ptr::write_volatile(out, core::ptr::read_volatile(core::ptr::addr_of!(CURRENT))) };
}

/// A 1 KiB snapshot: every command sums it and sets one word.
struct Big;

impl Kernel for Big {
    type Principal = ();
    type Snapshot = [u32; 256];
    type Command = u32;
    type WriteSet = (usize, u32);
    type Reply = u32;
    type Error = ();

    fn transition(_: &(), s: &[u32; 256], c: &u32) -> Result<((usize, u32), u32), ()> {
        let sum = s.iter().fold(0u32, |a, x| a.wrapping_add(*x));
        Ok((((*c as usize) % 256, sum.wrapping_add(*c)), sum))
    }

    fn apply(s: &[u32; 256], w: &(usize, u32)) -> [u32; 256] {
        let mut n = *s;
        n[w.0] = w.1;
        n
    }
}

static THERMOSTAT: DeviceEngine<Thermostat> = DeviceEngine::new(thermostat_kernel::INITIAL);
static BIG: DeviceEngine<Big> = DeviceEngine::new([0; 256]);

#[entry]
fn main() -> ! {
    let mut p = cortex_m::Peripherals::take().unwrap();
    p.DCB.enable_trace();
    p.DWT.enable_cycle_counter();

    let admin = Device { admin: true };
    measure(unsafe { core::ptr::addr_of_mut!(RESULTS.thermostat_write) }, || {
        for i in 0..N {
            let cmd = if i % 2 == 0 { Command::ReportTemp { dc: 200 + (i % 50) as i16 } } else { Command::SetSetpoint { dc: 150 + (i % 100) as i16 } };
            let actor = if i % 2 == 0 { SENSOR } else { admin };
            let _ = block_on(THERMOSTAT.execute_at(&actor, &cmd, None));
        }
    });
    measure(unsafe { core::ptr::addr_of_mut!(RESULTS.thermostat_read) }, || {
        for _ in 0..N {
            core::hint::black_box(THERMOSTAT.read(outputs));
        }
    });
    measure(unsafe { core::ptr::addr_of_mut!(RESULTS.big_write) }, || {
        for i in 0..N {
            let _ = block_on(BIG.execute_at(&(), &i, None));
        }
    });
    measure(unsafe { core::ptr::addr_of_mut!(RESULTS.big_read) }, || {
        for i in 0..N {
            core::hint::black_box(BIG.read(|s| s[(i % 256) as usize]));
        }
    });
    let s = [7u32; 256];
    let t0 = DWT::cycle_count();
    let r = core::hint::black_box(Big::transition(&(), core::hint::black_box(&s), &3).map(|(w, _)| Big::apply(&s, &w)));
    let t1 = DWT::cycle_count();
    let _ = core::hint::black_box(r);
    unsafe {
        RESULTS.big_prepare = t1.wrapping_sub(t0);
        core::ptr::write_volatile(core::ptr::addr_of_mut!(RESULTS.done), 0xC5B3_0001);
    }
    loop {
        cortex_m::asm::wfi();
    }
}
