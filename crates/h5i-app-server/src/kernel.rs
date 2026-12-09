//! Binding a verified kernel to the server, as `h5i-app-http` does for axum.
//!
//! [`DeviceEngine`] holds one tenant's snapshot and runs commands like
//! `h5i_app_core::MemoryEngine::execute_at`: [`Kernel::stamp`], then
//! [`prepare`] (`transition`, `apply`), one write at a time. `transition`
//! runs on the committed snapshot in place and outside any critical section,
//! and its result is written into a second slot: interrupts are masked only
//! to flip which slot is committed (and while readers read), the same time
//! whatever the snapshot's size.
//! The locks are Embassy's, over a [`RawMutex`] the application picks:
//! `CriticalSectionRawMutex` (the default) when interrupt handlers or other
//! cores read the engine, `ThreadModeRawMutex` or `NoopRawMutex` when one
//! executor owns it. The engine holds two snapshots (the committed one and
//! the previous or next), and a write builds one more on the stack before
//! moving it into its slot: a write is saved before it is visible.
//!
//! `H5iAppLib.Device` is the Lean model of this engine. It is an
//! [`Engine`], like the server engines, and kernel routes run any [`Engine`]
//! ([`Device::engine`]). Before a write is visible it is saved to the
//! engine's [`Store`] (flash, say), with the [`ReplyTable`] if it has one;
//! if saving fails, nothing changes. Tasks on the device (an actuator, a
//! sensor) see committed states through [`DeviceEngine::changed_with`] and
//! run commands of their own through [`Engine::execute`] (stamped with the
//! engine's [`Clock`]) or [`DeviceEngine::execute_at`].
//!
//! A route runs a command through [`Calls::call`], which binds it to one
//! decoder: the router decides which decoder runs, so a path can only ever
//! produce the commands its own decoder produces. The kernel's theorems hold
//! for every command, so the trusted decoding can do no more than a client
//! could ask for. The same routes run on a server: [`Calls`] works over any
//! [`Engine`], and `h5i-app-http`'s JSON routes are [`Calls`] with a JSON
//! [`Codec`].
//!
//! ```ignore
//! let k = Calls::<Thermostat, Wire, App>::new();
//! Router::new()
//!     .get(b"/state", k.call(open, |_| Ok(Command::Read)))
//!     .put(b"/mode", k.call(admin, decode_mode))
//! ```

use core::cell::{RefCell, UnsafeCell};
use core::marker::PhantomData;
use core::mem::MaybeUninit;
use core::task::Poll;

use embassy_sync::blocking_mutex::Mutex as Blocking;
use embassy_sync::blocking_mutex::raw::{CriticalSectionRawMutex, RawMutex};
use embassy_sync::mutex::Mutex;
use embassy_sync::waitqueue::MultiWakerRegistration;
use h5i_app_core::{Engine, Executed, Kernel, Timestamp, prepare};

use crate::{Handler, Request, Response};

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
pub trait Store<K: Kernel> {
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

impl<K: Kernel> Store<K> for NoStore {
    type Error = core::convert::Infallible;
    async fn load(&mut self, _: &mut dyn Extra) -> Result<Option<K::Snapshot>, Self::Error> {
        Ok(None)
    }
    async fn save(&mut self, _: &K::Snapshot, _: &dyn Extra) -> Result<(), Self::Error> {
        Ok(())
    }
}

/// The time a [`DeviceEngine`] stamps commands with ([`Kernel::stamp`]).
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
pub trait Replies<K: Kernel>: Extra {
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

impl<K: Kernel> Replies<K> for NoReplies {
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
pub trait KeyCodec<K: Kernel> {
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
fn entry_id<K: Kernel, C: KeyCodec<K>>(actor: &K::Principal, key: &str, out: &mut [u8]) -> Option<usize> {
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

impl<K: Kernel, C: KeyCodec<K>, const N: usize, const ID: usize, const FP: usize, const RB: usize> Replies<K>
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

/// The committed snapshot, in one of two slots. The writer (holding the
/// engine's write lock) reads the active slot and builds the next snapshot
/// into the other one without any lock; publishing flips `active` inside
/// `lock`. Readers read the active slot inside `lock`, so no reader is in a
/// slot while the writer fills it. The time interrupts are masked (with
/// `CriticalSectionRawMutex`) to publish is the same whatever the size of
/// the snapshot, and no copy of it is made inside a critical section.
struct Committed<M: RawMutex, S> {
    lock: Blocking<M, ()>,
    slots: [UnsafeCell<MaybeUninit<S>>; 2],
    /// The active slot (0 or 1). Changed inside `lock` by the writer.
    active: UnsafeCell<u8>,
    /// Whether the inactive slot holds a snapshot (to drop). The writer's.
    spare: UnsafeCell<bool>,
}

// SAFETY: `active` and the active slot are read inside `lock` (readers) or
// by the one writer holding the write lock, the only code that changes
// them; the inactive slot is touched only by that writer. `S: Send` because
// snapshots move in from the writer's context, `S: Sync` because readers in
// other contexts (tasks, interrupt handlers) share the active one.
unsafe impl<M: RawMutex + Sync, S: Send + Sync> Sync for Committed<M, S> {}

impl<M: RawMutex, S> Committed<M, S> {
    const fn new(snap: S) -> Self {
        Committed {
            lock: Blocking::new(()),
            slots: [UnsafeCell::new(MaybeUninit::new(snap)), UnsafeCell::new(MaybeUninit::uninit())],
            active: UnsafeCell::new(0),
            spare: UnsafeCell::new(false),
        }
    }

    /// SAFETY: inside `lock`, or the writer.
    unsafe fn active(&self) -> &S {
        unsafe { (*self.slots[*self.active.get() as usize].get()).assume_init_ref() }
    }

    fn read<T>(&self, f: impl FnOnce(&S) -> T) -> T {
        // SAFETY: inside `lock`, `active` and its slot are not changed.
        self.lock.lock(|_| f(unsafe { self.active() }))
    }

    /// For the writer only.
    ///
    /// SAFETY: the caller holds the engine's write lock.
    unsafe fn read_as_writer<T>(&self, f: impl FnOnce(&S) -> T) -> T {
        f(unsafe { self.active() })
    }

    /// Publish `next`: written into the inactive slot outside any lock, then
    /// made active inside `lock` (a one-byte write). The snapshot it replaces
    /// stays in its slot until the next publish.
    ///
    /// SAFETY: the caller holds the engine's write lock and no reference
    /// from `read_as_writer` is alive.
    unsafe fn replace(&self, next: S) {
        unsafe {
            let inactive = 1 - *self.active.get();
            let slot = &mut *self.slots[inactive as usize].get();
            if *self.spare.get() {
                slot.assume_init_drop();
            }
            slot.write(next);
            self.lock.lock(|_| *self.active.get() = inactive);
            *self.spare.get() = true;
        }
    }
}

impl<M: RawMutex, S> Drop for Committed<M, S> {
    fn drop(&mut self) {
        let active = *self.active.get_mut() as usize;
        // SAFETY: the active slot always holds a snapshot; the other one does
        // when `spare` says so.
        unsafe {
            self.slots[active].get_mut().assume_init_drop();
            if *self.spare.get_mut() {
                self.slots[1 - active].get_mut().assume_init_drop();
            }
        }
    }
}

/// One tenant's state on the device.
pub struct DeviceEngine<K: Kernel, St = NoStore, C = NoClock, R = NoReplies, M: RawMutex = CriticalSectionRawMutex> {
    snap: Committed<M, K::Snapshot>,
    watch: Blocking<M, RefCell<Watch>>,
    /// Held for the whole of a write, so writes are serialized; reads take
    /// only `snap`'s lock, briefly. The reply table is saved with the
    /// snapshot.
    store: Mutex<M, (St, R)>,
    clock: C,
}

impl<K: Kernel> DeviceEngine<K, NoStore> {
    pub const fn new(snap: K::Snapshot) -> Self {
        DeviceEngine::with_store(snap, NoStore)
    }
}

impl<K: Kernel, St: Store<K>> DeviceEngine<K, St> {
    /// Starts from `snap` until [`DeviceEngine::restore`] loads the stored
    /// one.
    pub const fn with_store(snap: K::Snapshot, store: St) -> Self {
        DeviceEngine::with_clock(snap, store, NoClock)
    }
}

impl<K: Kernel, St: Store<K>, C: Clock> DeviceEngine<K, St, C> {
    /// Like [`DeviceEngine::with_store`], stamping commands run through
    /// [`Engine::execute`] with `clock`.
    pub const fn with_clock(snap: K::Snapshot, store: St, clock: C) -> Self {
        DeviceEngine::build(snap, store, clock, NoReplies)
    }
}

impl<K: Kernel, St: Store<K>, C: Clock, R: Replies<K>, M: RawMutex> DeviceEngine<K, St, C, R, M> {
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
                // SAFETY: we hold the write lock; no writer reference is alive.
                unsafe { self.snap.replace(s) };
                self.notify();
                Ok(true)
            }
            None => Ok(false),
        }
    }

    /// `f` of the committed snapshot, in place: interrupts (with
    /// `CriticalSectionRawMutex`) are masked while `f` runs, so keep it short.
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
    K: Kernel<Principal: Clone>,
    St: Store<K>,
    C: Clock,
    R: Replies<K>,
    M: RawMutex,
{
    /// Run `cmd` as `actor`, stamped with `now` if given (raised to the
    /// last commit's time, as `MemoryEngine::execute_at` does), whatever the
    /// engine's [`Clock`] says. A [`Kernel::read_only`] command runs on the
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
        let (next, reply) = unsafe { self.snap.read_as_writer(|s| prepare::<K>(&actor, s, cmd)) }.map_err(Refused::Kernel)?;
        self.commit(store, replies, next, now).await.map_err(Refused::Store)?;
        Ok(reply)
    }

    /// Save `next` with the reply table, then publish it; with the write
    /// lock held. Nothing is published if the save fails.
    async fn commit(&self, store: &mut St, replies: &R, next: K::Snapshot, now: Option<Timestamp>) -> Result<(), St::Error> {
        store.save(&next, replies).await?;
        // SAFETY: we hold the write lock; no writer reference is alive.
        unsafe { self.snap.replace(next) };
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
    K: Kernel<Principal: Clone>,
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
    /// the reply was sent still remembers it. A failed save keeps nothing.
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
                match unsafe { self.snap.read_as_writer(|s| prepare::<K>(&stamped, s, cmd)) } {
                    Err(e) => Ok(Err(e)),
                    Ok((next, reply)) => {
                        let undo = replies.keep(actor, key, cmd, &reply);
                        match self.commit(store, replies, next, now).await {
                            Ok(()) => Ok(Ok(reply)),
                            Err(e) => {
                                replies.undo(undo);
                                Err(DeviceError::Store(e))
                            }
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

/// Authentication is shared with every other HTTP stack: see
/// [`h5i_app_core::auth`]. A [`Request`] is its [`Credentials`].
pub use h5i_app_core::auth::{Anyone, Authenticator, Credentials, PskAuth, Refusal, ct_eq};

impl Credentials for Request<'_> {
    fn header(&self, name: &[u8]) -> Option<&[u8]> {
        Request::header(self, name)
    }
    fn method(&self) -> &[u8] {
        self.method_bytes()
    }
    fn target(&self) -> &[u8] {
        Request::target(self)
    }
    fn body(&self) -> &[u8] {
        self.body
    }
}

/// The wire format of a kernel route (A3: trusted): replies, the kernel's
/// refusals, and the route's own refusals. Commands are decoded per route
/// ([`Calls::call`]).
pub trait Codec<K: Kernel> {
    /// The reply's body in `out`, or `None` if it does not fit.
    fn encode_reply(reply: &K::Reply, out: &mut [u8]) -> Option<usize>;
    /// A kernel refusal's status and body.
    fn encode_error(err: &K::Error, out: &mut [u8]) -> (u16, usize);
    /// The body of a refusal that is not the kernel's: authentication,
    /// decoding, an idempotency key, an engine failure. None by default.
    fn encode_message(status: u16, message: &str, out: &mut [u8]) -> usize {
        let _ = (status, message, out);
        0
    }
    /// An engine failure, about to be answered 503: where to log it.
    fn engine_failed(error: &dyn core::fmt::Debug) {
        let _ = error;
    }
    /// The content type of every body above.
    const CONTENT_TYPE: &'static [u8] = b"application/json";
}

/// A refusal that is not the kernel's, as a response: `status`, and the
/// codec's body for `message`.
pub fn message<K: Kernel, C: Codec<K>>(status: u16, message: &str, out: &mut [u8]) -> Response {
    match C::encode_message(status, message, out).min(out.len()) {
        0 => Response::status(status),
        len => Response::new(status, C::CONTENT_TYPE, len),
    }
}

/// An authentication refusal as a response: its status, the codec's body for
/// its reason, and its challenge as `WWW-Authenticate`.
pub fn refused<K: Kernel, C: Codec<K>>(r: &Refusal, out: &mut [u8]) -> Response {
    let resp = message::<K, C>(r.status, r.reason, out);
    match r.challenge() {
        Some(c) => resp.header_copy(b"WWW-Authenticate", c),
        None => resp,
    }
}

/// What running a command came to, for [`render`].
pub enum Outcome<'a, K: Kernel> {
    Reply(&'a K::Reply),
    /// The kernel refused it.
    Refused(&'a K::Error),
    /// The idempotency key was used before for a different command.
    KeyReused,
    /// The engine could not run it.
    Unavailable(&'a dyn core::fmt::Debug),
}

impl<'a, K: Kernel> Outcome<'a, K> {
    /// The outcome of `result`, from an engine whose conflicts `conflict`
    /// recognizes.
    pub fn of<E: core::fmt::Debug>(result: &'a Executed<K, E>, conflict: fn(&E) -> bool) -> Self {
        match result {
            Ok(Ok(r)) => Outcome::Reply(r),
            Ok(Err(e)) => Outcome::Refused(e),
            Err(e) if conflict(e) => Outcome::KeyReused,
            Err(e) => Outcome::Unavailable(e),
        }
    }
}

/// What a kernel route answers for an outcome, before encoding: see
/// [`Outcome::answer`].
pub enum Answer<'a, K: Kernel> {
    /// 200 with the reply.
    Reply(&'a K::Reply),
    /// The kernel's refusal, with the codec's status.
    Refused(&'a K::Error),
    /// A refusal that is not the kernel's.
    Message(u16, &'static str),
}

impl<'a, K: Kernel> Outcome<'a, K> {
    /// The answer every kernel route gives, on every stack (the h1 routes
    /// through [`render`], `h5i-app-http`'s axum adapter directly): the
    /// reply, the kernel's refusal, 422 for a reused key, 503 for an engine
    /// failure (logged through `C::engine_failed`).
    pub fn answer<C: Codec<K>>(self) -> Answer<'a, K> {
        match self {
            Outcome::Reply(r) => Answer::Reply(r),
            Outcome::Refused(e) => Answer::Refused(e),
            Outcome::KeyReused => Answer::Message(422, "idempotency key reused"),
            Outcome::Unavailable(e) => {
                C::engine_failed(e);
                Answer::Message(503, "unavailable")
            }
        }
    }
}

/// An `Idempotency-Key` field's value as a key: `None` without one, a 400
/// if it is not UTF-8.
pub fn idempotency_key(value: Option<&[u8]>) -> Result<Option<&str>, Rejection> {
    match value {
        None => Ok(None),
        Some(v) => core::str::from_utf8(v).map(Some).map_err(|_| Rejection::new(400, "idempotency key is not UTF-8")),
    }
}

/// The refusal for a key sent to an engine that keeps no replies.
pub const NO_KEYS: (u16, &str) = (400, "this server keeps no idempotency keys");

/// [`Outcome::answer`], encoded by `C` into `out`.
pub fn render<K: Kernel, C: Codec<K>>(outcome: Outcome<'_, K>, out: &mut [u8]) -> Response {
    match outcome.answer::<C>() {
        Answer::Reply(r) => match C::encode_reply(r, out) {
            Some(len) => Response::new(200, C::CONTENT_TYPE, len),
            None => Response::status(500),
        },
        Answer::Refused(e) => {
            let (status, len) = C::encode_error(e, out);
            Response::new(status, C::CONTENT_TYPE, len.min(out.len()))
        }
        Answer::Message(status, m) => message::<K, C>(status, m, out),
    }
}

/// What a kernel route's state gives it: the engine that runs its commands.
/// A [`DeviceEngine`] on a microcontroller; on a host, any [`Engine`]
/// (`h5i_app_core::MemoryEngine`, the PostgreSQL engine). Time is the
/// engine's own (a [`DeviceEngine`]'s [`Clock`]).
pub trait Device<K: Kernel> {
    type Engine: Engine<K>;
    fn engine(&self) -> &Self::Engine;
}

/// A decoder's refusal: a status and a message (up to 96 bytes, cut at a
/// character boundary), rendered by the route's [`Codec`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rejection {
    pub status: u16,
    msg: [u8; 96],
    len: u8,
}

impl Rejection {
    pub fn new(status: u16, message: &str) -> Self {
        let mut end = message.len().min(96);
        while !message.is_char_boundary(end) {
            end -= 1;
        }
        let mut msg = [0; 96];
        msg[..end].copy_from_slice(&message.as_bytes()[..end]);
        Rejection { status, msg, len: end as u8 }
    }

    pub fn message(&self) -> &str {
        core::str::from_utf8(&self.msg[..self.len as usize]).unwrap_or("")
    }
}

/// A bare status.
impl From<u16> for Rejection {
    fn from(status: u16) -> Self {
        Rejection::new(status, "")
    }
}

/// A route's command decoder (A2: trusted).
pub type Decode<K> = for<'a, 'r> fn(&'a Request<'r>) -> Result<<K as Kernel>::Command, Rejection>;

type Marker<K, C, S> = PhantomData<fn() -> (K, C, S)>;

/// Builds kernel routes for kernel `K`, codec `C` and server state `S`.
pub struct Calls<K, C, S>(Marker<K, C, S>);

impl<K: Kernel, C: Codec<K>, S: Device<K>> Calls<K, C, S> {
    pub const fn new() -> Self {
        Calls(PhantomData)
    }

    /// A handler that authenticates with `auth(state)`, decodes with
    /// `decode`, runs the command (once per `Idempotency-Key`, if sent) and
    /// encodes the result.
    pub fn call<A: Authenticator<K::Principal>>(&self, auth: fn(&S) -> &A, decode: Decode<K>) -> Call<K, C, S, A> {
        Call { auth, decode, _k: PhantomData }
    }
}

impl<K: Kernel, C: Codec<K>, S: Device<K>> Default for Calls<K, C, S> {
    fn default() -> Self {
        Calls::new()
    }
}

/// A kernel route; see [`Calls::call`].
pub struct Call<K: Kernel, C, S, A> {
    auth: fn(&S) -> &A,
    decode: Decode<K>,
    _k: PhantomData<fn() -> C>,
}

impl<K, C, S, A> Handler<S> for Call<K, C, S, A>
where
    K: Kernel,
    C: Codec<K>,
    S: Device<K>,
    A: Authenticator<K::Principal>,
{
    async fn call(&self, req: &Request<'_>, state: &S, out: &mut [u8]) -> Response {
        respond::<K, C, S, A>(state, (self.auth)(state), self.decode, req, out).await
    }
}

/// Authenticate, decode, execute (once per `Idempotency-Key`) and render:
/// what a kernel route does.
pub async fn respond<K, C, S, A>(state: &S, auth: &A, decode: Decode<K>, req: &Request<'_>, out: &mut [u8]) -> Response
where
    K: Kernel,
    C: Codec<K>,
    S: Device<K>,
    A: Authenticator<K::Principal>,
{
    let actor = match auth.authenticate(req) {
        Ok(a) => a,
        Err(r) => return refused::<K, C>(&r, out),
    };
    let cmd = match decode(req) {
        Ok(c) => c,
        Err(r) => return message::<K, C>(r.status, r.message(), out),
    };
    let engine = state.engine();
    let result = match idempotency_key(req.header(b"idempotency-key")) {
        Err(r) => return message::<K, C>(r.status, r.message(), out),
        Ok(None) => engine.execute(&actor, &cmd).await,
        Ok(Some(k)) => match engine.execute_keyed(&actor, k, &cmd).await {
            Some(r) => r,
            None => return message::<K, C>(NO_KEYS.0, NO_KEYS.1, out),
        },
    };
    render::<K, C>(Outcome::of(&result, <S::Engine as Engine<K>>::is_idempotency_conflict), out)
}
