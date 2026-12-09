//! Binding a verified kernel to the server, as `h5i-app-http` does for axum.
//!
//! [`DeviceEngine`] holds one tenant's snapshot and runs commands like
//! `h5i_app_core::MemoryEngine::execute_at`: [`Kernel::stamp`], `transition`,
//! then `apply`, one write at a time, on the committed snapshot in place (it
//! is never copied). Its locks are Embassy's, over a [`RawMutex`] the
//! application picks: `CriticalSectionRawMutex` (the default) when interrupt
//! handlers or other cores share the engine, `ThreadModeRawMutex` or
//! `NoopRawMutex` when one executor owns it, so `transition` runs without
//! masking interrupts. `H5iAppLib.Device` is the Lean model of this engine. It is an [`Engine`], like the server
//! engines, and kernel routes run any [`Engine`] ([`Device::engine`]). Before a write is visible it is saved
//! to the engine's [`Store`] (flash, say); if saving fails, nothing changes.
//! Tasks on the device (an actuator, a sensor) see every committed state
//! through [`DeviceEngine::changed`] and run commands of their own through
//! [`Engine::execute`] (stamped with the engine's [`Clock`]) or
//! [`DeviceEngine::execute_at`].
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

use core::cell::RefCell;
use core::marker::PhantomData;
use core::task::Poll;

use embassy_sync::blocking_mutex::Mutex as Blocking;
use embassy_sync::blocking_mutex::raw::{CriticalSectionRawMutex, RawMutex};
use embassy_sync::mutex::Mutex;
use embassy_sync::waitqueue::MultiWakerRegistration;
use h5i_app_core::{Engine, Executed, Kernel, Timestamp};

use crate::{Handler, Request, Response};

/// Where committed snapshots are kept across resets.
pub trait Store<K: Kernel> {
    type Error: core::fmt::Debug;
    /// The last saved snapshot, if there is one.
    async fn load(&mut self) -> Result<Option<K::Snapshot>, Self::Error>;
    /// Save `snap`. When this returns `Ok`, a reset loads `snap` (or a
    /// later one). If it fails or is cancelled, a reset may load `snap` or
    /// the one before.
    async fn save(&mut self, snap: &K::Snapshot) -> Result<(), Self::Error>;
}

/// Keeps nothing: a reset starts from the initial snapshot.
pub struct NoStore;

impl<K: Kernel> Store<K> for NoStore {
    type Error = core::convert::Infallible;
    async fn load(&mut self) -> Result<Option<K::Snapshot>, Self::Error> {
        Ok(None)
    }
    async fn save(&mut self, _: &K::Snapshot) -> Result<(), Self::Error> {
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
/// key ([`Engine::execute_keyed`]).
pub trait Replies<K: Kernel> {
    /// Whether it keeps any: an engine with [`NoReplies`] answers `None`.
    const KEEPS: bool;
    /// What `key` sent by `actor` recalls for `cmd`.
    fn recall(&self, actor: &K::Principal, key: &str, cmd: &K::Command) -> Recall<K::Reply>;
    /// Keep `reply` for `key`, evicting the oldest entry when full.
    fn keep(&mut self, actor: &K::Principal, key: &str, cmd: &K::Command, reply: &K::Reply);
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
    /// Longer than the table can hold.
    TooLong,
}

/// Keeps no replies.
pub struct NoReplies;

impl<K: Kernel> Replies<K> for NoReplies {
    const KEEPS: bool = false;
    fn recall(&self, _: &K::Principal, _: &str, _: &K::Command) -> Recall<K::Reply> {
        Recall::Unknown
    }
    fn keep(&mut self, _: &K::Principal, _: &str, _: &K::Command, _: &K::Reply) {}
}

/// The last `N` keyed commands with their replies, keys up to `KEY` bytes,
/// in RAM: a key is remembered until `N` later keyed commands evict it, or a
/// reset. A key is scoped to the principal that sent it (compared whole) and
/// bound to its command, so another principal's key is a different key, and
/// the same key with a different command is a conflict.
pub struct ReplyTable<K: Kernel, const N: usize, const KEY: usize = 64> {
    entries: [Option<Entry<K, KEY>>; N],
    /// Where the next entry goes.
    next: usize,
}

struct Entry<K: Kernel, const KEY: usize> {
    actor: K::Principal,
    key: [u8; KEY],
    len: usize,
    cmd: K::Command,
    reply: K::Reply,
}

impl<K: Kernel, const N: usize, const KEY: usize> ReplyTable<K, N, KEY> {
    pub const fn new() -> Self {
        ReplyTable { entries: [const { None }; N], next: 0 }
    }
}

impl<K: Kernel, const N: usize, const KEY: usize> Default for ReplyTable<K, N, KEY> {
    fn default() -> Self {
        ReplyTable::new()
    }
}

impl<K, const N: usize, const KEY: usize> Replies<K> for ReplyTable<K, N, KEY>
where
    K: Kernel<Principal: PartialEq, Command: PartialEq + Clone, Reply: Clone>,
{
    const KEEPS: bool = N > 0;

    fn recall(&self, actor: &K::Principal, key: &str, cmd: &K::Command) -> Recall<K::Reply> {
        if key.len() > KEY {
            return Recall::TooLong;
        }
        let found = self.entries.iter().flatten().find(|e| e.actor == *actor && &e.key[..e.len] == key.as_bytes());
        match found {
            None => Recall::Unknown,
            Some(e) if e.cmd == *cmd => Recall::Replay(e.reply.clone()),
            Some(_) => Recall::Conflict,
        }
    }

    fn keep(&mut self, actor: &K::Principal, key: &str, cmd: &K::Command, reply: &K::Reply) {
        if N == 0 || key.len() > KEY {
            return;
        }
        let mut k = [0; KEY];
        k[..key.len()].copy_from_slice(key.as_bytes());
        self.entries[self.next] = Some(Entry { actor: actor.clone(), key: k, len: key.len(), cmd: cmd.clone(), reply: reply.clone() });
        self.next = (self.next + 1) % N;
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

/// One tenant's state on the device.
pub struct DeviceEngine<K: Kernel, St = NoStore, C = NoClock, R = NoReplies, M: RawMutex = CriticalSectionRawMutex> {
    /// The committed snapshot: what readers see and what the store holds.
    snap: Blocking<M, RefCell<K::Snapshot>>,
    watch: Blocking<M, RefCell<Watch>>,
    /// Held for the whole of a write, so writes are serialized; reads take
    /// only `snap`, briefly. The reply table is written with the store.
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
            snap: Blocking::new(RefCell::new(snap)),
            watch: Blocking::new(RefCell::new(Watch {
                version: 0,
                last: Timestamp::EPOCH,
                wakers: MultiWakerRegistration::new(),
            })),
            store: Mutex::new((store, replies)),
            clock,
        }
    }

    /// Load the stored snapshot, if any, in place of the initial one; call
    /// once at boot, before serving. Whether one was loaded.
    pub async fn restore(&self) -> Result<bool, St::Error> {
        let mut st = self.store.lock().await;
        match st.0.load().await? {
            Some(s) => {
                self.snap.lock(|c| *c.borrow_mut() = s);
                self.notify();
                Ok(true)
            }
            None => Ok(false),
        }
    }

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
            let (actor, _) = self.stamped(actor, now);
            return self.read(|s| K::transition(&actor, s, cmd)).map(|(_, r)| r).map_err(Refused::Kernel);
        }
        let mut st = self.store.lock().await;
        self.write(&mut st.0, actor, cmd, now).await
    }

    /// One write, with the write lock held: decide and apply on the
    /// committed snapshot in place, save the result, then publish it.
    async fn write(&self, store: &mut St, actor: &K::Principal, cmd: &K::Command, now: Option<Timestamp>) -> Result<K::Reply, Refused<K::Error, St::Error>> {
        let (actor, now) = self.stamped(actor, now);
        let (next, reply) = self
            .read(|s| K::transition(&actor, s, cmd).map(|(ws, r)| (K::apply(s, &ws), r)))
            .map_err(Refused::Kernel)?;
        store.save(&next).await.map_err(Refused::Store)?;
        self.snap.lock(|c| *c.borrow_mut() = next);
        if let Some(t) = now {
            self.watch.lock(|w| w.borrow_mut().last = t);
        }
        self.notify();
        Ok(reply)
    }

    fn stamped(&self, actor: &K::Principal, now: Option<Timestamp>) -> (K::Principal, Option<Timestamp>) {
        let mut actor = actor.clone();
        let now = now.map(|t| t.max(self.watch.lock(|w| w.borrow().last)));
        if let Some(t) = now {
            K::stamp(&mut actor, t);
        }
        (actor, now)
    }

    fn notify(&self) {
        self.watch.lock(|w| {
            let mut w = w.borrow_mut();
            w.version = w.version.wrapping_add(1);
            w.wakers.wake();
        });
    }

    /// `f` of the committed snapshot, in place.
    pub fn read<T>(&self, f: impl FnOnce(&K::Snapshot) -> T) -> T {
        self.snap.lock(|c| f(&c.borrow()))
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
    /// while the caller is busy are coalesced: it sees the latest one.
    pub async fn changed_with<T>(&self, seen: &mut u32, f: impl Fn(&K::Snapshot) -> T) -> T {
        core::future::poll_fn(|cx| {
            self.watch.lock(|w| {
                let mut w = w.borrow_mut();
                if w.version != *seen {
                    *seen = w.version;
                    Poll::Ready(self.read(&f))
                } else {
                    w.wakers.register(cx.waker());
                    Poll::Pending
                }
            })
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
}

impl<K: Kernel, St: Store<K>, C: Clock, R: Replies<K>, M: RawMutex> Engine<K> for DeviceEngine<K, St, C, R, M> {
    type Error = DeviceError<St::Error>;

    /// [`DeviceEngine::execute_at`] at the engine's [`Clock`].
    async fn execute(&self, actor: &K::Principal, cmd: &K::Command) -> Executed<K, Self::Error> {
        match self.execute_at(actor, cmd, self.clock.now()).await {
            Ok(r) => Ok(Ok(r)),
            Err(Refused::Kernel(e)) => Ok(Err(e)),
            Err(Refused::Store(e)) => Err(DeviceError::Store(e)),
        }
    }

    /// With a [`ReplyTable`]: recall the key, or run `cmd` as a write and
    /// keep its reply, all under the write lock, so two retries of one key
    /// cannot both run. The table lives in RAM: a reset forgets it.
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
            Recall::Unknown => match self.write(store, actor, cmd, self.clock.now()).await {
                Ok(r) => {
                    replies.keep(actor, key, cmd, &r);
                    Ok(Ok(r))
                }
                Err(Refused::Kernel(e)) => Ok(Err(e)),
                Err(Refused::Store(e)) => Err(DeviceError::Store(e)),
            },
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
