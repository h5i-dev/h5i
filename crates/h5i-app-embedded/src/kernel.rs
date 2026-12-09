//! Binding a verified kernel to the server, as `h5i-app-http` does for axum.
//!
//! [`DeviceEngine`] holds one tenant's snapshot and runs commands like
//! `h5i_app_core::MemoryEngine::execute_at`: [`Kernel::stamp`], `transition`,
//! then `apply`, one write at a time. It is an [`Engine`], like the server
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
//! could ask for.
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

use critical_section::Mutex as CsMutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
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

struct Watch {
    /// Committed writes since boot.
    version: u32,
    /// Time of the latest commit; a later `now` is never earlier.
    last: Timestamp,
    wakers: MultiWakerRegistration<4>,
}

/// One tenant's state on the device.
pub struct DeviceEngine<K: Kernel, St = NoStore, C = NoClock> {
    /// The committed snapshot: what readers see and what the store holds.
    snap: CsMutex<RefCell<K::Snapshot>>,
    watch: CsMutex<RefCell<Watch>>,
    /// Held for the whole of a write, so writes are serialized; reads take
    /// only `snap`, briefly.
    store: Mutex<CriticalSectionRawMutex, St>,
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
        DeviceEngine {
            snap: CsMutex::new(RefCell::new(snap)),
            watch: CsMutex::new(RefCell::new(Watch {
                version: 0,
                last: Timestamp::EPOCH,
                wakers: MultiWakerRegistration::new(),
            })),
            store: Mutex::new(store),
            clock,
        }
    }

    /// Load the stored snapshot, if any, in place of the initial one; call
    /// once at boot, before serving. Whether one was loaded.
    pub async fn restore(&self) -> Result<bool, St::Error> {
        let mut st = self.store.lock().await;
        match st.load().await? {
            Some(s) => {
                critical_section::with(|cs| *self.snap.borrow_ref_mut(cs) = s);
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
            let snap = self.snapshot();
            return K::transition(&actor, &snap, cmd).map(|(_, r)| r).map_err(Refused::Kernel);
        }
        let mut st = self.store.lock().await;
        let (actor, now) = self.stamped(actor, now);
        let snap = self.snapshot();
        let (ws, reply) = K::transition(&actor, &snap, cmd).map_err(Refused::Kernel)?;
        let next = K::apply(&snap, &ws);
        st.save(&next).await.map_err(Refused::Store)?;
        critical_section::with(|cs| {
            *self.snap.borrow_ref_mut(cs) = next;
            if let Some(t) = now {
                self.watch.borrow_ref_mut(cs).last = t;
            }
        });
        drop(st);
        self.notify();
        Ok(reply)
    }

    fn stamped(&self, actor: &K::Principal, now: Option<Timestamp>) -> (K::Principal, Option<Timestamp>) {
        let mut actor = actor.clone();
        let now = now.map(|t| t.max(critical_section::with(|cs| self.watch.borrow_ref(cs).last)));
        if let Some(t) = now {
            K::stamp(&mut actor, t);
        }
        (actor, now)
    }

    fn notify(&self) {
        critical_section::with(|cs| {
            let mut w = self.watch.borrow_ref_mut(cs);
            w.version = w.version.wrapping_add(1);
            w.wakers.wake();
        });
    }

    /// The committed snapshot.
    pub fn snapshot(&self) -> K::Snapshot {
        critical_section::with(|cs| self.snap.borrow_ref(cs).clone())
    }

    /// How many writes (and restores) have committed since boot.
    pub fn version(&self) -> u32 {
        critical_section::with(|cs| self.watch.borrow_ref(cs).version)
    }

    /// Wait until the committed version differs from `*seen`, then return
    /// the snapshot and update `*seen`. Start with `seen = engine.version()`
    /// after acting on `engine.snapshot()`. Commits that land while the
    /// caller is busy are coalesced: it sees the latest one.
    pub async fn changed(&self, seen: &mut u32) -> K::Snapshot {
        core::future::poll_fn(|cx| {
            critical_section::with(|cs| {
                let mut w = self.watch.borrow_ref_mut(cs);
                if w.version != *seen {
                    *seen = w.version;
                    Poll::Ready(self.snap.borrow_ref(cs).clone())
                } else {
                    w.wakers.register(cx.waker());
                    Poll::Pending
                }
            })
        })
        .await
    }
}

impl<K: Kernel, St: Store<K>, C: Clock> Engine<K> for DeviceEngine<K, St, C> {
    type Error = St::Error;

    /// [`DeviceEngine::execute_at`] at the engine's [`Clock`].
    async fn execute(&self, actor: &K::Principal, cmd: &K::Command) -> Executed<K, St::Error> {
        match self.execute_at(actor, cmd, self.clock.now()).await {
            Ok(r) => Ok(Ok(r)),
            Err(Refused::Kernel(e)) => Ok(Err(e)),
            Err(Refused::Store(e)) => Err(e),
        }
    }

    /// The committed snapshot: the device holds one tenant, all of it.
    async fn snapshot_for(&self, _: &K::Principal, _: &K::Command) -> Result<K::Snapshot, St::Error> {
        Ok(self.snapshot())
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

/// A refusal as a response: its status, no body, and its challenge as
/// `WWW-Authenticate`.
pub fn refused(r: &Refusal) -> Response {
    let resp = Response::status(r.status);
    match r.challenge() {
        Some(c) => resp.header_copy(b"WWW-Authenticate", c),
        None => resp,
    }
}

/// The wire format of a kernel's replies and refusals (A3: trusted).
/// Commands are decoded per route ([`Calls::call`]).
pub trait Codec<K: Kernel> {
    /// The reply's body in `out`, or `None` if it does not fit.
    fn encode_reply(reply: &K::Reply, out: &mut [u8]) -> Option<usize>;
    /// A refusal's status and body.
    fn encode_error(err: &K::Error, out: &mut [u8]) -> (u16, usize);
    /// The content type of replies and errors.
    const CONTENT_TYPE: &'static [u8] = b"application/json";
}

/// What a kernel route's state gives it: the engine that runs its commands.
/// A [`DeviceEngine`] on a microcontroller; on a host, any [`Engine`]
/// (`h5i_app_core::MemoryEngine`, the PostgreSQL engine). Time is the
/// engine's own (a [`DeviceEngine`]'s [`Clock`]).
pub trait Device<K: Kernel> {
    type Engine: Engine<K>;
    fn engine(&self) -> &Self::Engine;
}

/// A route's command decoder (A2: trusted).
pub type Decode<K> = for<'a, 'r> fn(&'a Request<'r>) -> Result<<K as Kernel>::Command, u16>;

type Marker<K, C, S> = PhantomData<fn() -> (K, C, S)>;

/// Builds kernel routes for kernel `K`, codec `C` and server state `S`.
pub struct Calls<K, C, S>(Marker<K, C, S>);

impl<K: Kernel, C: Codec<K>, S: Device<K>> Calls<K, C, S> {
    pub const fn new() -> Self {
        Calls(PhantomData)
    }

    /// A handler that authenticates with `auth(state)`, decodes with
    /// `decode`, runs the command and encodes the result.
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

/// Authenticate, decode, execute and encode: what a kernel route does. An
/// engine failure (the store could not save) is a 503.
pub async fn respond<K, C, S, A>(state: &S, auth: &A, decode: Decode<K>, req: &Request<'_>, out: &mut [u8]) -> Response
where
    K: Kernel,
    C: Codec<K>,
    S: Device<K>,
    A: Authenticator<K::Principal>,
{
    let actor = match auth.authenticate(req) {
        Ok(a) => a,
        Err(r) => return refused(&r),
    };
    let cmd = match decode(req) {
        Ok(c) => c,
        Err(s) => return Response::status(s),
    };
    match state.engine().execute(&actor, &cmd).await {
        Ok(Ok(reply)) => match C::encode_reply(&reply, out) {
            Some(len) => Response::new(200, C::CONTENT_TYPE, len),
            None => Response::status(500),
        },
        Ok(Err(e)) => {
            let (status, len) = C::encode_error(&e, out);
            Response::new(status, C::CONTENT_TYPE, len.min(out.len()))
        }
        Err(_) => Response::status(503),
    }
}
