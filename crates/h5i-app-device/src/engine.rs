//! [`DeviceEngine`]: a [`TransactionalKernel`]'s committed state on a
//! device, saved before it is seen.
//!
//! It holds one tenant's snapshot and runs commands like
//! `h5i_app_core::MemoryEngine::execute_at`: [`TransactionalKernel::stamp`],
//! then `transition` and `apply` (`h5i_app_core::prepare`), one write at a
//! time. `transition` runs on the committed snapshot in place, and `apply`
//! builds its result in a second slot; the write is saved to the engine's
//! [`Store`] (flash, say), with the [`ReplyTable`] if it has one, and only
//! then published by flipping which slot is committed. If saving fails, or
//! the call is dropped while saving, nothing changes.
//!
//! Readers ([`DeviceEngine::read`], [`DeviceEngine::changed_with`], read-only
//! commands) pin the committed slot and run with interrupts enabled; the
//! writer waits for readers still in the slot it reuses. So the locks are
//! Embassy's, over a [`RawMutex`] the application picks, and interrupts are
//! masked only to update a counter or flip the slot: the same few
//! instructions whatever the snapshot's size or what the closures do.
//! `CriticalSectionRawMutex` (the default) when interrupt handlers or other
//! cores read the engine, `ThreadModeRawMutex` or `NoopRawMutex` when one
//! executor owns it.
//!
//! Memory: two snapshots in the engine (the committed one and the previous
//! or next), plus what `transition` and `apply` use on the stack. A state
//! that needs neither durability nor interrupt-time reads is lighter in a
//! [`crate::SharedKernel`] (one copy).
//!
//! `H5iAppLib.Device` is the Lean model of this engine, and
//! `H5iAppLib.Device.Tasks` of tasks following it through
//! [`DeviceEngine::changed_with`]. It is an [`Engine`], like the server
//! engines: `h5i-app-server`'s kernel routes run it over HTTP. Tasks on the
//! device (an actuator, a sensor) run commands of their own through
//! [`Engine::execute`] (stamped with the engine's [`Clock`]) or
//! [`DeviceEngine::execute_at`].

use core::cell::{RefCell, UnsafeCell};
use core::marker::PhantomData;
use core::mem::MaybeUninit;
use core::task::Poll;

use embassy_sync::blocking_mutex::Mutex as Blocking;
use embassy_sync::blocking_mutex::raw::{CriticalSectionRawMutex, RawMutex};
use embassy_sync::mutex::Mutex;
use embassy_sync::waitqueue::{MultiWakerRegistration, WakerRegistration};
use h5i_app_core::{Engine, Executed, Timestamp, TransactionalKernel};

/// What an engine saves with each snapshot, in the same record, so a reset
/// restores both or neither: a [`ReplyTable`]'s replies.
pub trait Extra {
    /// Its bytes in `out`, or `None` if they do not fit.
    fn encode(&self, out: &mut [u8]) -> Option<usize>;
    /// Replace it with what `bytes` encode; `false` (and unchanged) for
    /// bytes `encode` cannot have written.
    fn decode(&mut self, bytes: &[u8]) -> bool;
}

/// Nothing saved with the snapshot.
impl Extra for () {
    fn encode(&self, _: &mut [u8]) -> Option<usize> {
        Some(0)
    }
    fn decode(&mut self, bytes: &[u8]) -> bool {
        bytes.is_empty()
    }
}

/// Where committed snapshots are kept across resets (A12: trusted).
pub trait Store<K: TransactionalKernel> {
    type Error: core::fmt::Debug;
    /// The last saved snapshot, if there is one, with what was saved with it
    /// decoded into `extra`.
    async fn load(&mut self, extra: &mut dyn Extra) -> Result<Option<K::Snapshot>, Self::Error>;
    /// Save `snap` with `extra`, in one record. When this returns `Ok`, a
    /// reset loads them (or later ones). If it fails or is cancelled, a reset
    /// may load them or the ones before.
    async fn save(&mut self, snap: &K::Snapshot, extra: &dyn Extra) -> Result<(), Self::Error>;
}

/// Keeps nothing: a reset starts from the initial snapshot.
pub struct NoStore;

impl<K: TransactionalKernel> Store<K> for NoStore {
    type Error = core::convert::Infallible;
    async fn load(&mut self, _: &mut dyn Extra) -> Result<Option<K::Snapshot>, Self::Error> {
        Ok(None)
    }
    async fn save(&mut self, _: &K::Snapshot, _: &dyn Extra) -> Result<(), Self::Error> {
        Ok(())
    }
}

/// The time a [`DeviceEngine`] stamps commands with ([`TransactionalKernel::stamp`]).
pub trait Clock {
    /// `None` runs commands unstamped.
    fn now(&self) -> Option<Timestamp>;
}

/// No clock: commands run unstamped.
pub struct NoClock;

impl Clock for NoClock {
    fn now(&self) -> Option<Timestamp> {
        None
    }
}

impl<F: Fn() -> Option<Timestamp>> Clock for F {
    fn now(&self) -> Option<Timestamp> {
        self()
    }
}

/// Why a command was not committed.
#[derive(Debug, PartialEq, Eq)]
pub enum Refused<E, S> {
    /// The kernel refused it.
    Kernel(E),
    /// The kernel accepted it, the store could not save the result: nothing
    /// changed.
    Store(S),
}

/// What a [`DeviceEngine`] remembers of commands sent with an idempotency
/// key ([`Engine::execute_keyed`]), saved with the snapshot ([`Extra`]).
pub trait Replies<K: TransactionalKernel>: Extra {
    /// Whether it keeps any: an engine with [`NoReplies`] answers `None`.
    const KEEPS: bool;
    /// What `key` sent by `actor` recalls for `cmd`.
    fn recall(&self, actor: &K::Principal, key: &str, cmd: &K::Command) -> Recall<K::Reply>;
    /// Keep `reply` for `key`, evicting the oldest entry when full; what
    /// [`Replies::undo`] needs to take it back.
    fn keep(&mut self, actor: &K::Principal, key: &str, cmd: &K::Command, reply: &K::Reply) -> Self::Undo;
    /// Take back a [`Replies::keep`] whose save failed.
    fn undo(&mut self, undo: Self::Undo);
    type Undo;
}

/// See [`Replies::recall`].
#[derive(Debug, PartialEq, Eq)]
pub enum Recall<R> {
    /// Not seen: run the command.
    Unknown,
    /// Seen with this command: its reply.
    Replay(R),
    /// Seen with another command.
    Conflict,
    /// Longer than the table can hold, or a reply it cannot encode.
    TooLong,
}

/// Keeps no replies.
pub struct NoReplies;

impl Extra for NoReplies {
    fn encode(&self, _: &mut [u8]) -> Option<usize> {
        Some(0)
    }
    fn decode(&mut self, bytes: &[u8]) -> bool {
        bytes.is_empty()
    }
}

impl<K: TransactionalKernel> Replies<K> for NoReplies {
    const KEEPS: bool = false;
    type Undo = ();
    fn recall(&self, _: &K::Principal, _: &str, _: &K::Command) -> Recall<K::Reply> {
        Recall::Unknown
    }
    fn keep(&mut self, _: &K::Principal, _: &str, _: &K::Command, _: &K::Reply) {}
    fn undo(&mut self, _: ()) {}
}

/// How a [`ReplyTable`] stores what it keeps, as bytes (trusted, like
/// `h5i_app_core::ReplyCodec` on a server): the table holds bytes, so it is
/// saved with the snapshot as is.
pub trait KeyCodec<K: TransactionalKernel> {
    /// Whom a key belongs to: another principal's key is another key. Must
    /// not contain `/`.
    fn scope(actor: &K::Principal, out: &mut [u8]) -> Option<usize>;
    /// Rejects a key reused for another command.
    fn fingerprint(cmd: &K::Command, out: &mut [u8]) -> Option<usize>;
    fn encode_reply(reply: &K::Reply, out: &mut [u8]) -> Option<usize>;
    fn decode_reply(bytes: &[u8]) -> Option<K::Reply>;
}

/// The last `N` keyed commands' replies, saved with the snapshot: a key is
/// remembered until `N` later keyed commands evict it, across resets. An
/// entry is `scope/key` (up to `ID` bytes), the command's fingerprint (up to
/// `FP`) and the encoded reply (up to `RB`), all by `C`.
pub struct ReplyTable<K, C, const N: usize, const ID: usize = 48, const FP: usize = 16, const RB: usize = 64> {
    entries: [Entry<ID, FP, RB>; N],
    /// Where the next entry goes.
    next: usize,
    _k: PhantomData<fn() -> (K, C)>,
}

/// One kept reply (opaque; [`Replies::Undo`] of a [`ReplyTable`]).
#[derive(Clone, Copy)]
pub struct Entry<const ID: usize, const FP: usize, const RB: usize> {
    /// 0: empty.
    id_len: u8,
    id: [u8; ID],
    fp_len: u8,
    fp: [u8; FP],
    reply_len: u16,
    reply: [u8; RB],
}

impl<const ID: usize, const FP: usize, const RB: usize> Entry<ID, FP, RB> {
    const EMPTY: Self = Entry { id_len: 0, id: [0; ID], fp_len: 0, fp: [0; FP], reply_len: 0, reply: [0; RB] };

    fn id(&self) -> &[u8] {
        &self.id[..self.id_len as usize]
    }
}

impl<K, C, const N: usize, const ID: usize, const FP: usize, const RB: usize> ReplyTable<K, C, N, ID, FP, RB> {
    pub const fn new() -> Self {
        assert!(ID <= 255 && FP <= 255 && RB <= u16::MAX as usize);
        ReplyTable { entries: [Entry::EMPTY; N], next: 0, _k: PhantomData }
    }
}

impl<K, C, const N: usize, const ID: usize, const FP: usize, const RB: usize> Default for ReplyTable<K, C, N, ID, FP, RB> {
    fn default() -> Self {
        ReplyTable::new()
    }
}

/// `scope/key` into `out`.
fn entry_id<K: TransactionalKernel, C: KeyCodec<K>>(actor: &K::Principal, key: &str, out: &mut [u8]) -> Option<usize> {
    let n = C::scope(actor, out)?;
    if out[..n].contains(&b'/') {
        return None;
    }
    let total = n + 1 + key.len();
    let dst = out.get_mut(n..total)?;
    dst[0] = b'/';
    dst[1..].copy_from_slice(key.as_bytes());
    Some(total)
}

impl<K: TransactionalKernel, C: KeyCodec<K>, const N: usize, const ID: usize, const FP: usize, const RB: usize> Replies<K>
    for ReplyTable<K, C, N, ID, FP, RB>
{
    const KEEPS: bool = N > 0;
    /// The slot and what it held.
    type Undo = Option<(usize, Entry<ID, FP, RB>)>;

    fn recall(&self, actor: &K::Principal, key: &str, cmd: &K::Command) -> Recall<K::Reply> {
        let mut id = [0; ID];
        let mut fp = [0; FP];
        let (Some(id_len), Some(fp_len)) = (entry_id::<K, C>(actor, key, &mut id), C::fingerprint(cmd, &mut fp)) else {
            return Recall::TooLong;
        };
        match self.entries.iter().find(|e| e.id_len > 0 && e.id() == &id[..id_len]) {
            None => Recall::Unknown,
            Some(e) if e.fp[..e.fp_len as usize] == fp[..fp_len] => match C::decode_reply(&e.reply[..e.reply_len as usize]) {
                Some(r) => Recall::Replay(r),
                None => Recall::TooLong,
            },
            Some(_) => Recall::Conflict,
        }
    }

    fn keep(&mut self, actor: &K::Principal, key: &str, cmd: &K::Command, reply: &K::Reply) -> Self::Undo {
        if N == 0 {
            return None;
        }
        let mut e = Entry::EMPTY;
        let id_len = entry_id::<K, C>(actor, key, &mut e.id)?;
        let fp_len = C::fingerprint(cmd, &mut e.fp)?;
        let reply_len = C::encode_reply(reply, &mut e.reply)?;
        (e.id_len, e.fp_len, e.reply_len) = (id_len as u8, fp_len as u8, reply_len as u16);
        let slot = self.next;
        let old = core::mem::replace(&mut self.entries[slot], e);
        self.next = (slot + 1) % N;
        Some((slot, old))
    }

    fn undo(&mut self, undo: Self::Undo) {
        if let Some((slot, old)) = undo {
            self.entries[slot] = old;
            self.next = slot;
        }
    }
}

/// Bytes: `next` (u16), then per entry `id_len id fp_len fp reply_len(u16) reply`.
impl<K, C, const N: usize, const ID: usize, const FP: usize, const RB: usize> Extra for ReplyTable<K, C, N, ID, FP, RB> {
    fn encode(&self, out: &mut [u8]) -> Option<usize> {
        let mut w = 0;
        let mut put = |b: &[u8]| -> Option<()> {
            out.get_mut(w..w + b.len())?.copy_from_slice(b);
            w += b.len();
            Some(())
        };
        put(&(self.next as u16).to_le_bytes())?;
        for e in &self.entries {
            put(&[e.id_len])?;
            put(e.id())?;
            put(&[e.fp_len])?;
            put(&e.fp[..e.fp_len as usize])?;
            put(&e.reply_len.to_le_bytes())?;
            put(&e.reply[..e.reply_len as usize])?;
        }
        Some(w)
    }

    fn decode(&mut self, bytes: &[u8]) -> bool {
        if bytes.is_empty() {
            // Saved without a table (or a table of none): start empty.
            *self = ReplyTable::new();
            return true;
        }
        let mut r = 0;
        let mut take = |n: usize| -> Option<&[u8]> {
            let b = bytes.get(r..r + n)?;
            r += n;
            Some(b)
        };
        let mut table = ReplyTable::<K, C, N, ID, FP, RB>::new();
        let parsed = (|| -> Option<()> {
            let next = u16::from_le_bytes(take(2)?.try_into().ok()?) as usize;
            if N > 0 && next >= N {
                return None;
            }
            table.next = next;
            for e in table.entries.iter_mut() {
                let id_len = take(1)?[0] as usize;
                e.id.get_mut(..id_len)?.copy_from_slice(take(id_len)?);
                let fp_len = take(1)?[0] as usize;
                e.fp.get_mut(..fp_len)?.copy_from_slice(take(fp_len)?);
                let reply_len = u16::from_le_bytes(take(2)?.try_into().ok()?) as usize;
                e.reply.get_mut(..reply_len)?.copy_from_slice(take(reply_len)?);
                (e.id_len, e.fp_len, e.reply_len) = (id_len as u8, fp_len as u8, reply_len as u16);
            }
            Some(())
        })();
        if parsed.is_none() || r != bytes.len() {
            return false;
        }
        *self = table;
        true
    }
}

/// An infrastructure failure of a [`DeviceEngine`] ([`Engine::Error`]).
#[derive(Debug, PartialEq, Eq)]
pub enum DeviceError<S> {
    /// The store could not save the result: nothing changed.
    Store(S),
    /// An idempotency key reused for a different command.
    KeyReused,
    /// An idempotency key longer than the reply table holds.
    KeyTooLong,
}

struct Watch {
    /// Committed writes since boot.
    version: u32,
    /// Time of the latest commit; a later `now` is never earlier.
    last: Timestamp,
    wakers: MultiWakerRegistration<4>,
}

/// Readers in each slot, and the writer waiting for one to empty.
struct Pins {
    count: [u16; 2],
    writer: WakerRegistration,
}

/// The committed snapshot, in one of two slots.
///
/// A reader pins the active slot inside `lock` (a counter), runs its
/// closure with interrupts enabled, and unpins it inside `lock`. The writer
/// (holding the engine's write lock) reads the active slot without a lock,
/// waits until no reader is pinned on the other one, builds the next
/// snapshot there, and publishes it by flipping `active` inside `lock`.
/// Interrupts are masked (with `CriticalSectionRawMutex`) only for those
/// counter updates and the flip: the same few instructions whatever the
/// snapshot's size or what the closures do.
///
/// A reader never waits; the writer waits only for readers already inside
/// the slot it is about to reuse, which finish without waiting on anything.
struct Committed<M: RawMutex, S> {
    lock: Blocking<M, RefCell<Pins>>,
    slots: [UnsafeCell<MaybeUninit<S>>; 2],
    /// The active slot (0 or 1). Changed inside `lock` by the writer.
    active: UnsafeCell<u8>,
    /// Whether the inactive slot holds a snapshot (to drop). The writer's.
    spare: UnsafeCell<bool>,
}

// SAFETY: `active` and the pin counts change only inside `lock`; a pinned
// slot is not written or dropped (the writer waits for its count to reach
// zero, and only ever writes the inactive slot, which no new reader can pin
// since readers pin the active one); `spare` and the inactive slot belong
// to the one writer holding the write lock. `S: Send` because snapshots
// move in from the writer's context, `S: Sync` because readers in other
// contexts (tasks, interrupt handlers) share the active one.
unsafe impl<M: RawMutex + Sync, S: Send + Sync> Sync for Committed<M, S> {}

/// Unpins its slot when dropped, a panic included.
struct Pinned<'a, M: RawMutex, S> {
    c: &'a Committed<M, S>,
    slot: usize,
}

impl<M: RawMutex, S> Drop for Pinned<'_, M, S> {
    fn drop(&mut self) {
        self.c.lock.lock(|p| {
            let mut p = p.borrow_mut();
            p.count[self.slot] -= 1;
            if p.count[self.slot] == 0 {
                p.writer.wake();
            }
        });
    }
}

impl<M: RawMutex, S> Committed<M, S> {
    const fn new(snap: S) -> Self {
        Committed {
            lock: Blocking::new(RefCell::new(Pins { count: [0; 2], writer: WakerRegistration::new() })),
            slots: [UnsafeCell::new(MaybeUninit::new(snap)), UnsafeCell::new(MaybeUninit::uninit())],
            active: UnsafeCell::new(0),
            spare: UnsafeCell::new(false),
        }
    }

    /// `f` of the committed snapshot, with interrupts enabled while it runs.
    fn read<T>(&self, f: impl FnOnce(&S) -> T) -> T {
        let slot = self.lock.lock(|p| {
            let mut p = p.borrow_mut();
            // SAFETY: inside `lock`.
            let slot = unsafe { *self.active.get() } as usize;
            p.count[slot] = p.count[slot].checked_add(1).expect("too many readers");
            slot
        });
        let _pin = Pinned { c: self, slot };
        // SAFETY: the slot was active when pinned, so it holds a snapshot,
        // and the writer neither writes nor drops a pinned slot.
        f(unsafe { (*self.slots[slot].get()).assume_init_ref() })
    }

    /// For the writer only: the committed snapshot, which only it changes.
    ///
    /// SAFETY: the caller holds the engine's write lock.
    unsafe fn read_as_writer<T>(&self, f: impl FnOnce(&S) -> T) -> T {
        f(unsafe { (*self.slots[*self.active.get() as usize].get()).assume_init_ref() })
    }

    /// Wait until no reader is in the inactive slot, then drop what it
    /// holds: the slot is free for [`Committed::stage`].
    ///
    /// SAFETY: the caller holds the engine's write lock.
    async unsafe fn vacate(&self) {
        core::future::poll_fn(|cx| {
            self.lock.lock(|p| {
                let mut p = p.borrow_mut();
                // SAFETY: inside `lock`.
                let inactive = 1 - unsafe { *self.active.get() } as usize;
                if p.count[inactive] == 0 {
                    Poll::Ready(())
                } else {
                    p.writer.register(cx.waker());
                    Poll::Pending
                }
            })
        })
        .await;
        unsafe {
            if *self.spare.get() {
                let inactive = 1 - *self.active.get() as usize;
                (*self.slots[inactive].get()).assume_init_drop();
                *self.spare.get() = false;
            }
        }
    }

    /// Build the next snapshot, `f` of the committed one, in the inactive
    /// slot (vacated): not visible until [`Committed::publish`].
    ///
    /// SAFETY: the caller holds the engine's write lock and has vacated the
    /// slot since the last publish.
    unsafe fn stage(&self, f: impl FnOnce(&S) -> S) {
        unsafe {
            let active = *self.active.get() as usize;
            let current = (*self.slots[active].get()).assume_init_ref();
            (*self.slots[1 - active].get()).write(f(current));
            *self.spare.get() = true;
        }
    }

    /// The staged snapshot.
    ///
    /// SAFETY: the caller holds the engine's write lock, after a `stage`.
    unsafe fn staged(&self) -> &S {
        unsafe { (*self.slots[1 - *self.active.get() as usize].get()).assume_init_ref() }
    }

    /// Make the staged snapshot the committed one (a one-byte write inside
    /// `lock`). The one it replaces stays in its slot until the next
    /// `vacate`, for readers still in it.
    ///
    /// SAFETY: the caller holds the engine's write lock, after a `stage`.
    unsafe fn publish(&self) {
        self.lock.lock(|_| unsafe { *self.active.get() = 1 - *self.active.get() });
    }
}

impl<M: RawMutex, S> Drop for Committed<M, S> {
    fn drop(&mut self) {
        let active = *self.active.get_mut() as usize;
        // SAFETY: the active slot always holds a snapshot; the other one does
        // when `spare` says so. No reader is left: they borrow `self`.
        unsafe {
            self.slots[active].get_mut().assume_init_drop();
            if *self.spare.get_mut() {
                self.slots[1 - active].get_mut().assume_init_drop();
            }
        }
    }
}

/// One tenant's state on the device.
pub struct DeviceEngine<K: TransactionalKernel, St = NoStore, C = NoClock, R = NoReplies, M: RawMutex = CriticalSectionRawMutex> {
    snap: Committed<M, K::Snapshot>,
    watch: Blocking<M, RefCell<Watch>>,
    /// Held for the whole of a write, so writes are serialized; reads take
    /// only `snap`'s lock, briefly. The reply table is saved with the
    /// snapshot.
    store: Mutex<M, (St, R)>,
    clock: C,
}

impl<K: TransactionalKernel> DeviceEngine<K, NoStore> {
    pub const fn new(snap: K::Snapshot) -> Self {
        DeviceEngine::with_store(snap, NoStore)
    }
}

impl<K: TransactionalKernel, St: Store<K>> DeviceEngine<K, St> {
    /// Starts from `snap` until [`DeviceEngine::restore`] loads the stored
    /// one.
    pub const fn with_store(snap: K::Snapshot, store: St) -> Self {
        DeviceEngine::with_clock(snap, store, NoClock)
    }
}

impl<K: TransactionalKernel, St: Store<K>, C: Clock> DeviceEngine<K, St, C> {
    /// Like [`DeviceEngine::with_store`], stamping commands run through
    /// [`Engine::execute`] with `clock`.
    pub const fn with_clock(snap: K::Snapshot, store: St, clock: C) -> Self {
        DeviceEngine::build(snap, store, clock, NoReplies)
    }
}

impl<K: TransactionalKernel, St: Store<K>, C: Clock, R: Replies<K>, M: RawMutex> DeviceEngine<K, St, C, R, M> {
    /// Every part chosen: the store, the clock, the reply table
    /// ([`ReplyTable`] to honor idempotency keys) and, through the type, the
    /// raw mutex.
    pub const fn build(snap: K::Snapshot, store: St, clock: C, replies: R) -> Self {
        DeviceEngine {
            snap: Committed::new(snap),
            watch: Blocking::new(RefCell::new(Watch {
                version: 0,
                last: Timestamp::EPOCH,
                wakers: MultiWakerRegistration::new(),
            })),
            store: Mutex::new((store, replies)),
            clock,
        }
    }

    /// Load the stored snapshot and reply table, if any, in place of the
    /// initial ones; call once at boot, before serving. Whether one was
    /// loaded.
    pub async fn restore(&self) -> Result<bool, St::Error> {
        let mut st = self.store.lock().await;
        let (store, replies) = &mut *st;
        match store.load(replies).await? {
            Some(s) => {
                // SAFETY: we hold the write lock; vacated before staging.
                unsafe {
                    self.snap.vacate().await;
                    self.snap.stage(|_| s);
                    self.snap.publish();
                }
                self.notify();
                Ok(true)
            }
            None => Ok(false),
        }
    }

    /// `f` of the committed snapshot, in place, with interrupts enabled: from
    /// a task or an interrupt handler, never waiting. A write in progress
    /// does not affect it; one that commits meanwhile is seen by the next
    /// read.
    pub fn read<T>(&self, f: impl FnOnce(&K::Snapshot) -> T) -> T {
        self.snap.read(f)
    }

    /// A copy of the committed snapshot.
    pub fn snapshot(&self) -> K::Snapshot
    where
        K::Snapshot: Clone,
    {
        self.read(K::Snapshot::clone)
    }

    /// How many writes (and restores) have committed since boot.
    pub fn version(&self) -> u32 {
        self.watch.lock(|w| w.borrow().version)
    }

    /// Wait until the committed version differs from `*seen`, then return
    /// `f` of the snapshot and update `*seen`. Start with `seen =
    /// engine.version()` after acting on the snapshot. Commits that land
    /// while the caller is busy are coalesced: it sees the latest one
    /// (`H5iAppLib.Device.Tasks` models this).
    pub async fn changed_with<T>(&self, seen: &mut u32, f: impl Fn(&K::Snapshot) -> T) -> T {
        core::future::poll_fn(|cx| {
            let ready = self.watch.lock(|w| {
                let mut w = w.borrow_mut();
                if w.version != *seen {
                    *seen = w.version;
                    true
                } else {
                    w.wakers.register(cx.waker());
                    false
                }
            });
            if ready { Poll::Ready(self.read(&f)) } else { Poll::Pending }
        })
        .await
    }

    /// [`DeviceEngine::changed_with`], returning a copy of the snapshot.
    pub async fn changed(&self, seen: &mut u32) -> K::Snapshot
    where
        K::Snapshot: Clone,
    {
        self.changed_with(seen, K::Snapshot::clone).await
    }

    fn notify(&self) {
        self.watch.lock(|w| {
            let mut w = w.borrow_mut();
            w.version = w.version.wrapping_add(1);
            w.wakers.wake();
        });
    }
}

impl<K, St, C, R, M> DeviceEngine<K, St, C, R, M>
where
    K: TransactionalKernel<Principal: Clone>,
    St: Store<K>,
    C: Clock,
    R: Replies<K>,
    M: RawMutex,
{
    /// Run `cmd` as `actor`, stamped with `now` if given (raised to the
    /// last commit's time, as `MemoryEngine::execute_at` does), whatever the
    /// engine's [`Clock`] says. A [`TransactionalKernel::read_only`] command runs on the
    /// current snapshot without waiting for writes.
    pub async fn execute_at(
        &self,
        actor: &K::Principal,
        cmd: &K::Command,
        now: Option<Timestamp>,
    ) -> Result<K::Reply, Refused<K::Error, St::Error>> {
        if K::read_only(cmd) {
            let actor = self.stamped(actor, now).0;
            return self.read(|s| K::transition(&actor, s, cmd)).map(|(_, r)| r).map_err(Refused::Kernel);
        }
        let mut st = self.store.lock().await;
        let (store, replies) = &mut *st;
        let (actor, now) = self.stamped(actor, now);
        // SAFETY: we hold the write lock.
        let reply = unsafe { self.stage(&actor, cmd).await }.map_err(Refused::Kernel)?;
        // SAFETY: we hold the write lock, after `stage`.
        unsafe { self.commit(store, replies, now).await }.map_err(Refused::Store)?;
        Ok(reply)
    }

    /// `transition` on the committed snapshot, and `apply` of it built in
    /// the spare slot: the next snapshot, not yet visible. A refusal stages
    /// nothing. `h5i_app_core::prepare`, with the result built in place.
    ///
    /// SAFETY: the caller holds the write lock.
    async unsafe fn stage(&self, actor: &K::Principal, cmd: &K::Command) -> Result<K::Reply, K::Error> {
        unsafe {
            self.snap.vacate().await;
            let (ws, reply) = self.snap.read_as_writer(|s| K::transition(actor, s, cmd))?;
            self.snap.stage(|s| K::apply(s, &ws));
            Ok(reply)
        }
    }

    /// Save the staged snapshot with the reply table, then publish it.
    /// Nothing is published if the save fails or is cancelled; the staged
    /// snapshot is dropped by the next write.
    ///
    /// SAFETY: the caller holds the write lock, after a successful `stage`.
    async unsafe fn commit(&self, store: &mut St, replies: &R, now: Option<Timestamp>) -> Result<(), St::Error> {
        store.save(unsafe { self.snap.staged() }, replies).await?;
        unsafe { self.snap.publish() };
        if let Some(t) = now {
            self.watch.lock(|w| w.borrow_mut().last = t);
        }
        self.notify();
        Ok(())
    }

    fn stamped(&self, actor: &K::Principal, now: Option<Timestamp>) -> (K::Principal, Option<Timestamp>) {
        let mut actor = actor.clone();
        let now = now.map(|t| t.max(self.watch.lock(|w| w.borrow().last)));
        if let Some(t) = now {
            K::stamp(&mut actor, t);
        }
        (actor, now)
    }
}

impl<K, St, C, R, M> Engine<K> for DeviceEngine<K, St, C, R, M>
where
    K: TransactionalKernel<Principal: Clone>,
    St: Store<K>,
    C: Clock,
    R: Replies<K>,
    M: RawMutex,
{
    type Error = DeviceError<St::Error>;

    /// [`DeviceEngine::execute_at`] at the engine's [`Clock`].
    async fn execute(&self, actor: &K::Principal, cmd: &K::Command) -> Executed<K, Self::Error> {
        match self.execute_at(actor, cmd, self.clock.now()).await {
            Ok(r) => Ok(Ok(r)),
            Err(Refused::Kernel(e)) => Ok(Err(e)),
            Err(Refused::Store(e)) => Err(DeviceError::Store(e)),
        }
    }

    /// With a [`ReplyTable`]: recall the key, or run `cmd` as a write,
    /// keep its reply and save both with the snapshot, all under the write
    /// lock, so two retries of one key cannot both run, and a reset after
    /// the reply was sent still remembers it. A failed save keeps nothing,
    /// nor does a call dropped while saving (a connection timing out).
    async fn execute_keyed(&self, actor: &K::Principal, key: &str, cmd: &K::Command) -> Option<Executed<K, Self::Error>> {
        if !R::KEEPS {
            return None;
        }
        let mut st = self.store.lock().await;
        let (store, replies) = &mut *st;
        Some(match replies.recall(actor, key, cmd) {
            Recall::Replay(r) => Ok(Ok(r)),
            Recall::Conflict => Err(DeviceError::KeyReused),
            Recall::TooLong => Err(DeviceError::KeyTooLong),
            Recall::Unknown => {
                let (stamped, now) = self.stamped(actor, self.clock.now());
                // SAFETY: we hold the write lock.
                match unsafe { self.stage(&stamped, cmd).await } {
                    Err(e) => Ok(Err(e)),
                    Ok(reply) => {
                        // Taken back if the save fails or this future is
                        // dropped before it ends: the reply is kept only
                        // with the snapshot it belongs to.
                        let undo = replies.keep(actor, key, cmd, &reply);
                        let kept = Kept::<K, R> { replies, undo: Some(undo), _k: PhantomData };
                        // SAFETY: we hold the write lock, after `stage`.
                        match unsafe { self.commit(store, kept.replies, now).await } {
                            Ok(()) => {
                                kept.keep();
                                Ok(Ok(reply))
                            }
                            Err(e) => Err(DeviceError::Store(e)),
                        }
                    }
                }
            }
        })
    }

    fn is_idempotency_conflict(e: &Self::Error) -> bool {
        matches!(e, DeviceError::KeyReused)
    }
}

/// A reply kept for a key, taken back when dropped unless [`Kept::keep`]
/// says its snapshot was published.
struct Kept<'a, K: TransactionalKernel, R: Replies<K>> {
    replies: &'a mut R,
    undo: Option<R::Undo>,
    _k: PhantomData<fn() -> K>,
}

impl<K: TransactionalKernel, R: Replies<K>> Kept<'_, K, R> {
    fn keep(mut self) {
        self.undo = None;
    }
}

impl<K: TransactionalKernel, R: Replies<K>> Drop for Kept<'_, K, R> {
    fn drop(&mut self) {
        if let Some(undo) = self.undo.take() {
            self.replies.undo(undo);
        }
    }
}
