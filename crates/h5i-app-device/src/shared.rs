//! A [`Kernel`]'s state shared between tasks, with nothing else: no store,
//! no transactions, no second copy.
//!
//! [`SharedKernel`] holds one state. [`SharedKernel::step`] runs
//! [`Kernel::step`] on it in place, under an async lock (Embassy's
//! `Mutex`), so steps are serialized and interrupts stay enabled while
//! they run: the lock masks them only to take and release itself. Tasks
//! read the state with [`SharedKernel::read`] and wait for steps with
//! [`SharedKernel::changed_with`], as with a [`crate::DeviceEngine`].
//!
//! Use it when a step needs no durability and readers may wait for a step in
//! progress: a controller fed by a sensor task and read by an actuator task.
//! Use a [`crate::DeviceEngine`] when commits must be saved before they are
//! seen, or read from interrupt handlers without waiting (it keeps two
//! copies of the state for that). Driven from one place only, a kernel
//! needs neither: call `K::step(&mut state, input)`.
//!
//! The states it holds are the ones `H5iAppLib.Kernel.Reachable` describes
//! (steps one at a time, from the initial state); that it runs them so is
//! trusted, like the engines'.

use core::cell::RefCell;
use core::task::Poll;

use embassy_sync::blocking_mutex::Mutex as Blocking;
use embassy_sync::blocking_mutex::raw::{CriticalSectionRawMutex, RawMutex};
use embassy_sync::mutex::Mutex;
use embassy_sync::waitqueue::MultiWakerRegistration;
use h5i_app_core::Kernel;

struct Steps {
    /// Steps since boot.
    version: u32,
    wakers: MultiWakerRegistration<4>,
}

/// A [`Kernel`]'s state, stepped by any task. See the [module](self) docs.
pub struct SharedKernel<K: Kernel, M: RawMutex = CriticalSectionRawMutex> {
    state: Mutex<M, K::State>,
    steps: Blocking<M, RefCell<Steps>>,
}

impl<K: Kernel, M: RawMutex> SharedKernel<K, M> {
    pub const fn new(state: K::State) -> Self {
        SharedKernel {
            state: Mutex::new(state),
            steps: Blocking::new(RefCell::new(Steps { version: 0, wakers: MultiWakerRegistration::new() })),
        }
    }

    /// Run one step on the state, after any step in progress.
    pub async fn step(&self, input: K::Input) -> K::Output {
        let output = K::step(&mut *self.state.lock().await, input);
        self.steps.lock(|s| {
            let mut s = s.borrow_mut();
            s.version = s.version.wrapping_add(1);
            s.wakers.wake();
        });
        output
    }

    /// `f` of the state, after any step in progress.
    pub async fn read<T>(&self, f: impl FnOnce(&K::State) -> T) -> T {
        f(&*self.state.lock().await)
    }

    /// `f` of the state, unless a step or a read is in progress: for an
    /// interrupt handler, which cannot wait.
    pub fn try_read<T>(&self, f: impl FnOnce(&K::State) -> T) -> Option<T> {
        self.state.try_lock().ok().map(|s| f(&s))
    }

    /// How many steps have run since boot.
    pub fn version(&self) -> u32 {
        self.steps.lock(|s| s.borrow().version)
    }

    /// Wait until the step count differs from `*seen`, then return `f` of
    /// the state and update `*seen`. Steps that run while the caller is
    /// busy are coalesced: it sees the latest state.
    pub async fn changed_with<T>(&self, seen: &mut u32, f: impl FnOnce(&K::State) -> T) -> T {
        core::future::poll_fn(|cx| {
            self.steps.lock(|s| {
                let mut s = s.borrow_mut();
                if s.version != *seen {
                    *seen = s.version;
                    Poll::Ready(())
                } else {
                    s.wakers.register(cx.waker());
                    Poll::Pending
                }
            })
        })
        .await;
        self.read(f).await
    }
}
