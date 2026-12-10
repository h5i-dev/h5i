//! The engines, on a host: the device engine against its Lean model, its
//! snapshot slots, readers and cancellation; the shared kernel.

use core::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::vec::Vec;

use h5i_app_core::{Kernel, Timestamp, Transactional, TransactionalKernel};

use crate::*;

fn block_on<F: core::future::Future>(f: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(f)
}

/// A counter: `Add` needs an admin, `Read` writes nothing.
struct Ctr;

#[derive(Clone, Debug, PartialEq)]
struct Who {
    admin: bool,
    now: u64,
}

#[derive(Clone, Debug, PartialEq)]
enum Cmd {
    Add(u32),
    Read,
}

impl TransactionalKernel for Ctr {
    type Principal = Who;
    type Snapshot = u32;
    type Command = Cmd;
    type WriteSet = u32;
    type Reply = u64;
    type Error = u16;
    fn transition(a: &Who, s: &u32, c: &Cmd) -> Result<(u32, u64), u16> {
        match c {
            Cmd::Add(n) if a.admin => Ok((s + n, (s + n) as u64)),
            Cmd::Add(_) => Err(403),
            Cmd::Read => Ok((*s, *s as u64)),
        }
    }
    fn apply(_: &u32, w: &u32) -> u32 {
        *w
    }
    fn stamp(a: &mut Who, now: Timestamp) {
        a.now = now.secs();
    }
    fn read_only(c: &Cmd) -> bool {
        *c == Cmd::Read
    }
}

/// Saves into a cell (the snapshot) and `EXTRA` (what is saved with it);
/// fails while `broken`, never finishes while `hang`.
struct Mem<'a> {
    saved: &'a Cell<Option<u32>>,
    broken: &'a Cell<bool>,
    hang: &'a Cell<bool>,
}

std::thread_local! {
    static EXTRA: core::cell::RefCell<Vec<u8>> = const { core::cell::RefCell::new(Vec::new()) };
}

impl Store<Ctr> for Mem<'_> {
    type Error = ();
    async fn load(&mut self, extra: &mut dyn Extra) -> Result<Option<u32>, ()> {
        match self.saved.get() {
            Some(s) if EXTRA.with(|e| extra.decode(&e.borrow())) => Ok(Some(s)),
            _ => Ok(None),
        }
    }
    async fn save(&mut self, s: &u32, extra: &dyn Extra) -> Result<(), ()> {
        if self.broken.get() {
            return Err(());
        }
        if self.hang.get() {
            core::future::pending::<()>().await;
        }
        let mut buf = [0u8; 512];
        let n = extra.encode(&mut buf).ok_or(())?;
        EXTRA.with(|e| *e.borrow_mut() = buf[..n].to_vec());
        self.saved.set(Some(*s));
        Ok(())
    }
}

/// Keys scoped by the whole principal; replies as 8 bytes.
struct Keys;

impl KeyCodec<Ctr> for Keys {
    fn scope(a: &Who, out: &mut [u8]) -> Option<usize> {
        let b = [b'0' + a.admin as u8, b'0' + (a.now % 10) as u8];
        out.get_mut(..2)?.copy_from_slice(&b);
        Some(2)
    }
    fn fingerprint(c: &Cmd, out: &mut [u8]) -> Option<usize> {
        let b = match c {
            Cmd::Add(n) => [0, *n as u8, (*n >> 8) as u8, (*n >> 16) as u8, (*n >> 24) as u8],
            Cmd::Read => [1, 0, 0, 0, 0],
        };
        out.get_mut(..5)?.copy_from_slice(&b);
        Some(5)
    }
    fn encode_reply(r: &u64, out: &mut [u8]) -> Option<usize> {
        out.get_mut(..8)?.copy_from_slice(&r.to_le_bytes());
        Some(8)
    }
    fn decode_reply(b: &[u8]) -> Option<u64> {
        Some(u64::from_le_bytes(b.try_into().ok()?))
    }
}

/// Two replies; `scope/key` up to 11 bytes (keys up to 8).
type Table = ReplyTable<Ctr, Keys, 2, 11, 5, 8>;

#[test]
fn restore_and_watch() {
    let saved = Cell::new(Some(41));
    let broken = Cell::new(false);
    let hang = Cell::new(false);
    let engine = DeviceEngine::with_store(0, Mem { saved: &saved, broken: &broken, hang: &hang });
    let admin = Who { admin: true, now: 0 };
    block_on(async {
        assert_eq!(engine.restore().await, Ok(true));
        assert_eq!(engine.snapshot(), 41);
        let mut seen = engine.version();
        let watcher = async {
            let mut got = std::vec::Vec::new();
            while got.last() != Some(&44) {
                got.push(engine.changed(&mut seen).await);
            }
            got
        };
        let writer = async {
            for _ in 0..3 {
                tokio::task::yield_now().await;
                engine.execute_at(&admin, &Cmd::Add(1), None).await.unwrap();
            }
            // A refusal and a read commit nothing.
            assert_eq!(
                engine.execute_at(&Who { admin: false, now: 0 }, &Cmd::Add(1), None).await,
                Err(Refused::Kernel(403))
            );
            engine.execute_at(&admin, &Cmd::Read, None).await.unwrap();
        };
        let (got, ()) = tokio::join!(watcher, writer);
        assert_eq!(got.last(), Some(&44));
        assert!(got.windows(2).all(|w| w[0] < w[1]), "{got:?}");
    });
}

/// A device with a reply table runs a keyed command once: a retry
/// replays, another command under the key conflicts, another principal's
/// key is its own, the oldest key is evicted when the table is full, and
/// a failed save keeps nothing, and a reset remembers what was saved.
/// Without a table, keys are refused.
#[test]
fn idempotency_keys_on_a_device() {
    use embassy_sync::blocking_mutex::raw::NoopRawMutex;
    use h5i_app_core::Engine;
    let saved = Cell::new(None);
    let broken = Cell::new(false);
    let hang = Cell::new(false);
    let mem = Mem { saved: &saved, broken: &broken, hang: &hang };
    // One executor owns it: no critical sections.
    EXTRA.with(|e| e.borrow_mut().clear());
    let engine: DeviceEngine<Ctr, Mem<'_>, NoClock, Table, NoopRawMutex> =
        DeviceEngine::build(0, mem, NoClock, Table::new());
    let admin = Who { admin: true, now: 0 };
    let other = Who { admin: true, now: 1 };
    block_on(async {
        let keyed = |a, k, c| engine.execute_keyed(a, k, c);
        assert_eq!(keyed(&admin, "a", &Cmd::Add(2)).await, Some(Ok(Ok(2))));
        assert_eq!(keyed(&admin, "a", &Cmd::Add(2)).await, Some(Ok(Ok(2))));
        assert_eq!(engine.read(|s| *s), 2);
        assert_eq!(keyed(&admin, "a", &Cmd::Add(3)).await, Some(Err(DeviceError::KeyReused)));
        assert!(DeviceEngine::<Ctr, Mem<'_>, NoClock, Table, NoopRawMutex>::is_idempotency_conflict(&DeviceError::KeyReused));
        assert_eq!(keyed(&other, "a", &Cmd::Add(3)).await, Some(Ok(Ok(5))));
        assert_eq!(keyed(&admin, "much-too-long", &Cmd::Add(1)).await, Some(Err(DeviceError::KeyTooLong)));
        // A refusal is not kept: the same key may run once allowed.
        let guest = Who { admin: false, now: 0 };
        assert_eq!(keyed(&guest, "g", &Cmd::Add(1)).await, Some(Ok(Err(403))));
        // A failed save commits nothing and keeps nothing.
        broken.set(true);
        assert_eq!(keyed(&admin, "b", &Cmd::Add(1)).await, Some(Err(DeviceError::Store(()))));
        broken.set(false);
        assert_eq!(keyed(&admin, "b", &Cmd::Add(1)).await, Some(Ok(Ok(6))));
        assert_eq!(saved.get(), Some(6));
        // A reset remembers the saved keys: "b" replays.
        let rebooted: DeviceEngine<Ctr, Mem<'_>, NoClock, Table, NoopRawMutex> =
            DeviceEngine::build(0, Mem { saved: &saved, broken: &broken, hang: &hang }, NoClock, Table::new());
        assert_eq!(rebooted.restore().await, Ok(true));
        assert_eq!(rebooted.execute_keyed(&admin, "b", &Cmd::Add(1)).await, Some(Ok(Ok(6))));
        assert_eq!(rebooted.read(|s| *s), 6);
        // Two entries: ("a", other) and ("b", admin); ("a", admin) was evicted.
        assert_eq!(keyed(&admin, "a", &Cmd::Add(1)).await, Some(Ok(Ok(7))));
    });
    let plain = DeviceEngine::<Ctr>::new(0);
    assert_eq!(block_on(plain.execute_keyed(&admin, "a", &Cmd::Add(1))), None);
}

/// The two snapshot slots: every snapshot written is dropped exactly
/// once (Miri checks for leaks and double drops), readers see the latest
/// commit, and a refused command leaves it.
#[test]
fn snapshot_slots_drop_each_snapshot_once() {
    use h5i_app_core::Engine;
    struct Text;
    impl TransactionalKernel for Text {
        type Principal = ();
        type Snapshot = std::string::String;
        type Command = char;
        type WriteSet = char;
        type Reply = usize;
        type Error = ();
        fn transition(_: &(), s: &std::string::String, c: &char) -> Result<(char, usize), ()> {
            if *c == '!' { Err(()) } else { Ok((*c, s.len() + 1)) }
        }
        fn apply(s: &std::string::String, c: &char) -> std::string::String {
            let mut n = s.clone();
            n.push(*c);
            n
        }
    }
    for writes in 0..4 {
        let engine = DeviceEngine::<Text>::new(std::string::String::from("x"));
        block_on(async {
            for i in 0..writes {
                assert_eq!(engine.execute(&(), &'a').await, Ok(Ok(i + 2)));
                assert_eq!(engine.execute(&(), &'!').await, Ok(Err(())));
            }
        });
        assert_eq!(engine.read(|s| s.len()), 1 + writes);
    }
}

/// One operation of the conformance test below.
#[derive(Clone, Debug)]
enum Op {
    /// A command, keyed or not, by an admin or a guest.
    Run { admin: bool, key: Option<u8>, add: u32 },
    /// The next saves fail.
    Break(bool),
    /// Power cut: a new engine restores from the store.
    Reset,
}

fn op() -> impl proptest::strategy::Strategy<Value = Op> {
    use proptest::prelude::*;
    prop_oneof![
        6 => (any::<bool>(), proptest::option::of(0u8..4), 1u32..4).prop_map(|(admin, key, add)| Op::Run { admin, key, add }),
        1 => any::<bool>().prop_map(Op::Break),
        1 => Just(Op::Reset),
    ]
}

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig::with_cases(200))]

    /// `DeviceEngine` takes only the steps of its Lean model,
    /// `H5iAppLib.Device.Step`, checked against a reference that keeps
    /// every reply (the model's table before `forget`): each outcome is
    /// the model's `commit`/`commitKeyed` (the snapshot is `apply` of the
    /// old one and the store holds it), `saveFailed` (nothing
    /// published, the store unchanged), a refusal, a replay of a reply
    /// the reference kept for the same key, sender and command, or a
    /// conflict for a key it kept with another command; a reset loads
    /// what the store holds: the snapshot and the replies saved with it
    /// (`reset` in the model keeps `saved`).
    #[test]
    fn device_engine_follows_its_model(ops in proptest::collection::vec(op(), 1..60)) {
        use h5i_app_core::Engine;
        let saved = Cell::new(None);
        let broken = Cell::new(false);
    let hang = Cell::new(false);
        EXTRA.with(|e| e.borrow_mut().clear());
        let mk = || DeviceEngine::<_, _, _, _>::build(0, Mem { saved: &saved, broken: &broken, hang: &hang }, NoClock, Table::new());
        let mut engine = mk();
        // The model: committed snapshot, and every kept (key, admin, add, reply).
        let mut snap = 0u32;
        let mut kept: std::vec::Vec<(u8, bool, u32, u64)> = std::vec::Vec::new();
        for op in ops {
            match op {
                Op::Break(b) => broken.set(b),
                Op::Reset => {
                    engine = mk();
                    block_on(engine.restore()).unwrap();
                    snap = saved.get().unwrap_or(0);
                }
                Op::Run { admin, key, add } => {
                    let who = Who { admin, now: 0 };
                    let cmd = Cmd::Add(add);
                    let before = saved.get();
                    let out = match key {
                        None => block_on(engine.execute(&who, &cmd)),
                        Some(k) => block_on(engine.execute_keyed(&who, &std::format!("{k}"), &cmd)).unwrap(),
                    };
                    let same_key = key.and_then(|k| kept.iter().find(|e| e.0 == k && e.1 == admin).copied());
                    match out {
                        Ok(Ok(r)) if engine.read(|s| *s) == snap => {
                            // A replay: the reference kept this reply for this key, sender and command.
                            let e = same_key.expect("a replay of a key the model never kept");
                            proptest::prop_assert_eq!((e.2, e.3), (add, r));
                        }
                        Ok(Ok(r)) => {
                            // `commit` / `commitKeyed`.
                            proptest::prop_assert!(admin);
                            snap += add;
                            proptest::prop_assert_eq!(r, snap as u64);
                            proptest::prop_assert_eq!(engine.read(|s| *s), snap);
                            proptest::prop_assert_eq!(saved.get(), Some(snap));
                            if let Some(k) = key {
                                kept.retain(|e| !(e.0 == k && e.1 == admin));
                                kept.push((k, admin, add, r));
                            }
                        }
                        Ok(Err(e)) => {
                            proptest::prop_assert!(!admin && e == 403);
                            proptest::prop_assert_eq!(engine.read(|s| *s), snap);
                        }
                        Err(DeviceError::Store(())) => {
                            // `saveFailed` (not stored): nothing published.
                            proptest::prop_assert!(broken.get());
                            proptest::prop_assert_eq!(engine.read(|s| *s), snap);
                            proptest::prop_assert_eq!(saved.get(), before);
                        }
                        Err(DeviceError::KeyReused) => {
                            let e = same_key.expect("a conflict on a key the model never kept");
                            proptest::prop_assert_ne!(e.2, add);
                        }
                        Err(DeviceError::KeyTooLong) => proptest::prop_assert!(false, "keys are one byte"),
                    }
                }
            }
        }
    }
}

/// A keyed write whose save is dropped before it ends (a connection timing
/// out) keeps no reply: a retry runs the command, it does not replay a
/// reply for a snapshot never published, and another command under the
/// key is not a conflict.
#[test]
fn a_dropped_save_keeps_no_reply() {
    use h5i_app_core::Engine;
    let saved = Cell::new(None);
    let broken = Cell::new(false);
    let hang = Cell::new(false);
    EXTRA.with(|e| e.borrow_mut().clear());
    let engine: DeviceEngine<Ctr, Mem<'_>, NoClock, Table> =
        DeviceEngine::build(0, Mem { saved: &saved, broken: &broken, hang: &hang }, NoClock, Table::new());
    let admin = Who { admin: true, now: 0 };
    block_on(async {
        hang.set(true);
        {
            let call = core::pin::pin!(engine.execute_keyed(&admin, "a", &Cmd::Add(5)));
            let waker = std::task::Waker::noop();
            assert!(call.poll(&mut core::task::Context::from_waker(waker)).is_pending());
            // Dropped mid-save.
        }
        hang.set(false);
        assert_eq!(engine.read(|s| *s), 0);
        assert_eq!(saved.get(), None);
        assert_eq!(engine.execute_keyed(&admin, "a", &Cmd::Add(2)).await, Some(Ok(Ok(2))));
        assert_eq!(engine.execute_keyed(&admin, "a", &Cmd::Add(2)).await, Some(Ok(Ok(2))));
        assert_eq!(engine.read(|s| *s), 2);
        // The write lock was released with the dropped call.
        assert_eq!(engine.execute(&admin, &Cmd::Add(1)).await, Ok(Ok(3)));
    });
}

/// A text, for the reader tests (a heap value: Miri sees use after free).
struct Text;

impl TransactionalKernel for Text {
    type Principal = ();
    type Snapshot = std::string::String;
    type Command = char;
    type WriteSet = char;
    type Reply = usize;
    type Error = ();
    fn transition(_: &(), s: &std::string::String, c: &char) -> Result<(char, usize), ()> {
        Ok((*c, s.len() + 1))
    }
    fn apply(s: &std::string::String, c: &char) -> std::string::String {
        let mut n = s.clone();
        n.push(*c);
        n
    }
}

/// Readers run their closures outside any critical section: while one is
/// inside its closure, another thread's reader and the first write go
/// through (the host's critical section is one global lock, so a closure
/// run inside it would block them). The second write needs the first
/// reader's slot, so it waits for it to leave, and the reader's snapshot
/// stays intact meanwhile.
#[test]
fn readers_run_outside_critical_sections() {
    use h5i_app_core::Engine;
    let engine = DeviceEngine::<Text>::new(std::string::String::from("x"));
    let inside = AtomicBool::new(false);
    let leave = AtomicBool::new(false);
    let writes = AtomicU32::new(0);
    std::thread::scope(|t| {
        t.spawn(|| {
            engine.read(|s| {
                inside.store(true, Ordering::SeqCst);
                while !leave.load(Ordering::SeqCst) {
                    std::thread::yield_now();
                }
                assert_eq!(s, "x");
            })
        });
        while !inside.load(Ordering::SeqCst) {
            std::thread::yield_now();
        }
        let writer = t.spawn(|| {
            block_on(async {
                for _ in 0..2 {
                    engine.execute(&(), &'y').await.unwrap().unwrap();
                    writes.fetch_add(1, Ordering::SeqCst);
                }
            })
        });
        // The first write commits, and readers see it, while the first
        // reader is still in its closure.
        while writes.load(Ordering::SeqCst) < 1 {
            std::thread::yield_now();
        }
        assert_eq!(engine.read(|s| s.clone()), "xy");
        // The second write waits for the first reader's slot.
        for _ in 0..1000 {
            std::thread::yield_now();
        }
        assert_eq!(writes.load(Ordering::SeqCst), 1);
        leave.store(true, Ordering::SeqCst);
        writer.join().unwrap();
    });
    assert_eq!(engine.read(|s| s.clone()), "xyy");
}

/// A read-only command runs as a reader: on the committed snapshot, while a
/// write is in progress, without waiting for it.
#[test]
fn read_only_commands_do_not_wait_for_writes() {
    let saved = Cell::new(Some(7));
    let broken = Cell::new(false);
    let hang = Cell::new(false);
    EXTRA.with(|e| e.borrow_mut().clear());
    let engine = DeviceEngine::with_store(0, Mem { saved: &saved, broken: &broken, hang: &hang });
    let admin = Who { admin: true, now: 0 };
    block_on(async {
        engine.restore().await.unwrap();
        hang.set(true);
        let write = core::pin::pin!(engine.execute_at(&admin, &Cmd::Add(1), None));
        let waker = std::task::Waker::noop();
        let mut write = write;
        assert!(write.as_mut().poll(&mut core::task::Context::from_waker(waker)).is_pending());
        assert_eq!(engine.execute_at(&admin, &Cmd::Read, None).await, Ok(7));
    });
}

/// A thermostat-like controller as a plain kernel: no transactions.
struct Heater;

#[derive(Debug, PartialEq)]
struct HeaterState {
    target: i32,
    on: bool,
}

enum Event {
    Reading(i32),
    Target(i32),
}

impl Kernel for Heater {
    type State = HeaterState;
    type Input = Event;
    type Output = bool;
    fn step(s: &mut HeaterState, e: Event) -> bool {
        match e {
            Event::Reading(t) => s.on = t < s.target,
            Event::Target(t) => s.target = t,
        }
        s.on
    }
}

/// A shared kernel steps in place, one step at a time; watchers see the
/// latest state; `try_read` fails while a step holds the state.
#[test]
fn shared_kernel_steps_and_watch() {
    let k = SharedKernel::<Heater>::new(HeaterState { target: 20, on: false });
    block_on(async {
        let mut seen = k.version();
        assert!(k.step(Event::Reading(18)).await);
        assert!(k.changed_with(&mut seen, |s| s.on).await);
        // A new target acts on the next reading.
        assert!(k.step(Event::Target(15)).await);
        assert!(!k.step(Event::Reading(18)).await);
        // Two steps since: seen once, coalesced.
        assert_eq!(k.changed_with(&mut seen, |s| (s.target, s.on)).await, (15, false));
        assert_eq!(seen, k.version());
        assert_eq!(k.try_read(|s| s.target), Some(15));
        let held = k.read(|s| s.target);
        assert_eq!(held.await, 15);
    });
    // Directly, without sharing.
    let mut s = HeaterState { target: 20, on: false };
    assert!(Heater::step(&mut s, Event::Reading(10)));
}

/// A transactional kernel is a kernel: shared, it steps with `transition`
/// then `apply`, keeping the state on a refusal.
#[test]
fn a_transactional_kernel_is_a_kernel() {
    let k = SharedKernel::<Transactional<Ctr>>::new(1);
    let admin = Who { admin: true, now: 0 };
    let guest = Who { admin: false, now: 0 };
    block_on(async {
        assert_eq!(k.step((admin.clone(), Cmd::Add(2))).await, Ok(3));
        assert_eq!(k.step((guest, Cmd::Add(2))).await, Err(403));
        assert_eq!(k.read(|s| *s).await, 3);
        assert_eq!(k.step((admin, Cmd::Add(1))).await, Ok(4));
    });
}
