//! The core types of h5i-app: the [`Kernel`] trait and an in-memory reference engine.
//!
//! A [`Kernel`] is a pure `transition` (what a command does) and `apply` (what
//! its writes mean), written in the Rust subset Aeneas translates to Lean.
//! [`MemoryEngine`] is the reference any real engine must match on commits.
//! The kernel has no clock; engines pass the time through [`Kernel::stamp`].
//!
//! # Example
//!
//! ```ignore
//! impl Kernel for Calc {
//!     type Principal = Principal;
//!     type Snapshot = Snapshot;
//!     type Command = Command;
//!     type WriteSet = Option<Memory>;
//!     type Reply = Reply;
//!     type Error = Error;
//!
//!     fn transition(actor: &Principal, snap: &Snapshot, cmd: &Command) -> Result<(Option<Memory>, Reply), Error> {
//!         kernel::transition(actor, snap, cmd)
//!     }
//!
//!     fn apply(snap: &Snapshot, w: &Option<Memory>) -> Snapshot {
//!         kernel::apply(snap, w)
//!     }
//! }
//!
//! // On a server, where state is split by tenant:
//! impl Tenanted for Calc {
//!     fn tenant(actor: &Principal) -> TenantId {
//!         TenantId(actor.org)
//!     }
//! }
//! ```
//!
//! # Features
//!
//! Without `std` (`default-features = false`) the crate is `no_std` and has
//! [`Kernel`], [`Engine`], [`auth`], [`TenantId`] and [`Timestamp`] (without
//! [`Timestamp::now`]): enough for a kernel and its engine on a
//! microcontroller. `alloc` adds [`ReplyCodec`],
//! [`Executor`] and [`sorted_by_key`]; `std` (the default) adds
//! [`MemoryEngine`], `Timestamp::now` and the `[authz]` binding, whose guard
//! (`h5i-app-std`) needs `std`.

#![cfg_attr(not(feature = "std"), no_std)]

#[cfg(feature = "alloc")]
extern crate alloc;

#[cfg(feature = "alloc")]
use alloc::{string::String, vec::Vec};
#[cfg(feature = "std")]
use std::collections::HashMap;
#[cfg(feature = "std")]
use std::sync::Mutex;
#[cfg(feature = "std")]
use std::time::{SystemTime, UNIX_EPOCH};

/// An organization. Every row and every SQL statement is scoped by one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TenantId(pub u64);

/// Microseconds since the Unix epoch.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Timestamp(pub u64);

impl Timestamp {
    pub const EPOCH: Timestamp = Timestamp(0);

    /// The system clock of this process.
    #[cfg(feature = "std")]
    pub fn now() -> Self {
        Timestamp(SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_micros() as u64).unwrap_or(0))
    }

    /// Saturates at `u64::MAX` microseconds.
    pub fn from_secs(secs: u64) -> Self {
        Timestamp(secs.saturating_mul(1_000_000))
    }

    pub fn micros(self) -> u64 {
        self.0
    }

    /// Whole seconds, rounded down.
    pub fn secs(self) -> u64 {
        self.0 / 1_000_000
    }
}

pub mod auth;
#[cfg(feature = "std")]
pub mod authz;
#[cfg(feature = "std")]
pub use authz::{Authz, AuthzKernel};
#[cfg(feature = "std")]
pub mod replay;

/// A state machine: `transition` decides what a command does and replies,
/// `apply` commits its writes. Implement on a marker type in the server or
/// firmware crate, delegating to the kernel crate.
///
/// Nothing here is about threads, tenants or storage: a kernel runs the same
/// on a microcontroller (`h5i-app-embedded`'s `DeviceEngine`) and on a
/// server. A server engine needs more, stated by [`Tenanted`] and
/// [`HostKernel`].
pub trait Kernel {
    type Principal: Clone;
    /// The state the kernel decides on. Engines never need to copy it: a
    /// device runs `transition` on the committed snapshot in place.
    type Snapshot;
    type Command;
    type WriteSet;
    type Reply;
    /// A refusal. Nothing is committed.
    type Error;

    /// Pure and deterministic. This is what the Lean proofs are about.
    fn transition(
        actor: &Self::Principal,
        snap: &Self::Snapshot,
        cmd: &Self::Command,
    ) -> Result<(Self::WriteSet, Self::Reply), Self::Error>;

    /// Meaning of a write set. After a commit, loading must return `apply(snap, ws)`.
    fn apply(snap: &Self::Snapshot, ws: &Self::WriteSet) -> Self::Snapshot;

    /// Put the attempt's time into the principal, right before `transition`.
    /// The default ignores it.
    ///
    /// ```ignore
    /// fn stamp(actor: &mut Principal, now: Timestamp) {
    ///     actor.now = now.secs();
    /// }
    /// ```
    fn stamp(actor: &mut Self::Principal, now: Timestamp) {
        let _ = (actor, now);
    }

    /// `cmd` never writes: whenever `transition` accepts it, the write set is
    /// empty. Engines may then run it on a read-only snapshot without the
    /// locks and retries of a write. Override only with a proof of
    /// `H5iAppLib.ReadOnly.Sound` for the kernel's own `read_only` (`h5i app
    /// lint` checks for one). The default declares nothing read-only.
    fn read_only(cmd: &Self::Command) -> bool {
        let _ = cmd;
        false
    }
}

/// The most general state machine: one step consumes an input and yields an
/// output, mutating the state in place.
///
/// A [`Kernel`] is the special case h5i verifies and engines run: a step
/// split into a pure decision (`transition`) and its commit (`apply`), so an
/// engine can make the commit durable (flash, a transaction) before it is
/// visible, and refuse without touching the state. [`Transactional`] is that
/// kernel as a `Machine`; `H5iAppLib.Machine` states, in Lean, that every state
/// it reaches is one a kernel `Run` reaches.
pub trait Machine {
    type Input;
    type Output;
    fn step(&mut self, input: Self::Input) -> Self::Output;
}

/// A [`Kernel`] as a [`Machine`]: the committed snapshot, stepping with
/// `transition` then `apply` (and keeping the snapshot on a refusal).
pub struct Transactional<K: Kernel> {
    pub snapshot: K::Snapshot,
}

impl<K: Kernel> Transactional<K> {
    pub const fn new(snapshot: K::Snapshot) -> Self {
        Transactional { snapshot }
    }
}

impl<K: Kernel> Machine for Transactional<K> {
    type Input = (K::Principal, K::Command);
    type Output = Result<K::Reply, K::Error>;

    fn step(&mut self, (actor, cmd): Self::Input) -> Self::Output {
        let (ws, reply) = K::transition(&actor, &self.snapshot, &cmd)?;
        self.snapshot = K::apply(&self.snapshot, &ws);
        Ok(reply)
    }
}

/// A kernel whose state is split by tenant: an engine keeps one snapshot per
/// tenant and runs a principal's commands only on its own.
pub trait Tenanted: Kernel {
    /// The only tenant this principal may read or write.
    fn tenant(actor: &Self::Principal) -> TenantId;
}

/// What a server engine (PostgreSQL, memory, the axum shell) needs of a
/// kernel: tenants (the PostgreSQL schema keys every row by tenant), a fresh
/// tenant's snapshot (`Default`), snapshots it can hand out (`Clone`), and
/// types it can share across threads. Implemented for every such kernel. A
/// device needs none of it.
pub trait HostKernel:
    Tenanted<
        Principal: Send + Sync,
        Snapshot: Send + Sync + Default + Clone,
        Command: Send + Sync,
        WriteSet: Send + Sync,
        Reply: Send + Sync,
        Error: Send + Sync,
    > + Send
    + Sync
    + 'static
{
}

impl<K> HostKernel for K where
    K: Tenanted<
            Principal: Send + Sync,
            Snapshot: Send + Sync + Default + Clone,
            Command: Send + Sync,
            WriteSet: Send + Sync,
            Reply: Send + Sync,
            Error: Send + Sync,
        > + Send
        + Sync
        + 'static
{
}

/// Runs commands one at a time in memory. A real engine must behave like this
/// on its committed requests, in some serial order.
/// Identifies a stored reply: (tenant, reply scope, idempotency key).
#[cfg(feature = "std")]
type ReplyKey = (TenantId, String, String);
/// A stored reply: (command fingerprint, encoded reply bytes).
#[cfg(feature = "std")]
type StoredReply = (Vec<u8>, Vec<u8>);

#[cfg(feature = "std")]
pub struct MemoryEngine<K: HostKernel> {
    tenants: Mutex<HashMap<TenantId, Tenant<K>>>,
    replies: Mutex<HashMap<ReplyKey, StoredReply>>,
    /// How [`Engine::execute_keyed`] keeps replies; `None` keeps none.
    codec: Option<Codec<K>>,
}

/// A [`ReplyCodec`] as values, so one `MemoryEngine` type serves kernels with
/// and without one.
#[cfg(feature = "std")]
struct Codec<K: HostKernel> {
    fingerprint: fn(&K::Command) -> Vec<u8>,
    scope: fn(&K::Principal) -> String,
    encode: fn(&K::Reply) -> Vec<u8>,
    decode: fn(&[u8]) -> Result<K::Reply, String>,
}

#[cfg(feature = "std")]
impl<K: HostKernel> Codec<K> {
    fn of<C: ReplyCodec<K>>() -> Self {
        Codec { fingerprint: C::fingerprint, scope: C::scope, encode: C::encode, decode: C::decode }
    }
}

#[cfg(feature = "std")]
impl<K: HostKernel> Clone for Codec<K> {
    fn clone(&self) -> Self {
        *self
    }
}
#[cfg(feature = "std")]
impl<K: HostKernel> Copy for Codec<K> {}

#[cfg(feature = "std")]
struct Tenant<K: HostKernel> {
    snap: K::Snapshot,
    /// Time of the latest commit through `execute_at`.
    last: Timestamp,
}

#[cfg(feature = "std")]
impl<K: HostKernel> Default for Tenant<K> {
    fn default() -> Self {
        Tenant { snap: K::Snapshot::default(), last: Timestamp::EPOCH }
    }
}

#[cfg(feature = "std")]
impl<K: HostKernel> Default for MemoryEngine<K> {
    fn default() -> Self {
        MemoryEngine { tenants: Mutex::new(HashMap::new()), replies: Mutex::new(HashMap::new()), codec: None }
    }
}

#[cfg(feature = "std")]
impl<K: HostKernel> MemoryEngine<K> {
    /// Run `cmd` with `actor` as given: no clock, no stamp.
    pub fn execute(&self, actor: &K::Principal, cmd: &K::Command) -> Result<K::Reply, K::Error> {
        let tenant = K::tenant(actor);
        let mut tenants = self.tenants.lock().unwrap();
        let t = tenants.entry(tenant).or_default();
        let (ws, reply) = K::transition(actor, &t.snap, cmd)?;
        t.snap = K::apply(&t.snap, &ws);
        Ok(reply)
    }

    /// Run `cmd` at `now` via [`Kernel::stamp`]. Like `h5i-app-pg`'s `monotonic`, a
    /// `now` before the tenant's last commit is raised to it.
    pub fn execute_at(&self, actor: &K::Principal, now: Timestamp, cmd: &K::Command) -> Result<K::Reply, K::Error> {
        let tenant = K::tenant(actor);
        let mut tenants = self.tenants.lock().unwrap();
        let t = tenants.entry(tenant).or_default();
        let now = now.max(t.last);
        let mut actor = actor.clone();
        K::stamp(&mut actor, now);
        let (ws, reply) = K::transition(&actor, &t.snap, cmd)?;
        t.snap = K::apply(&t.snap, &ws);
        t.last = now;
        Ok(reply)
    }

    /// Keep replies for idempotency keys sent through [`Engine::execute_keyed`]
    /// (the routes), encoded with `C`.
    pub fn keeping_replies<C: ReplyCodec<K>>(mut self) -> Self {
        self.codec = Some(Codec::of::<C>());
        self
    }

    /// Run `cmd` once per (tenant, scope, `key`), keeping replies with `c`.
    fn keyed(&self, c: &Codec<K>, actor: &K::Principal, key: &str, cmd: &K::Command) -> Executed<K, MemoryError> {
        let scope = (c.scope)(actor);
        if scope.contains('/') {
            return Err(MemoryError::Decode("scope contains '/'".into()));
        }
        // Held across the run, so two retries of one key cannot both run.
        let mut replies = self.replies.lock().unwrap();
        let key = (K::tenant(actor), scope, key.to_owned());
        let fp = (c.fingerprint)(cmd);
        if let Some((old, bytes)) = replies.get(&key) {
            if old != &fp {
                return Err(MemoryError::IdempotencyConflict);
            }
            return (c.decode)(bytes).map(Ok).map_err(MemoryError::Decode);
        }
        let reply = self.execute(actor, cmd);
        if let Ok(ref r) = reply {
            replies.insert(key, (fp, (c.encode)(r)));
        }
        Ok(reply)
    }

    /// Start `tenant` from `snap`, e.g. what a database already holds.
    pub fn with_snapshot(self, tenant: TenantId, snap: K::Snapshot) -> Self {
        self.tenants.lock().unwrap().insert(tenant, Tenant { snap, last: Timestamp::EPOCH });
        self
    }

    pub fn snapshot(&self, tenant: TenantId) -> K::Snapshot {
        self.tenants.lock().unwrap().get(&tenant).map(|t| t.snap.clone()).unwrap_or_default()
    }

    /// Time of the tenant's latest commit through `execute_at`.
    pub fn last_time(&self, tenant: TenantId) -> Timestamp {
        self.tenants.lock().unwrap().get(&tenant).map(|t| t.last).unwrap_or_default()
    }
}

/// Sort rows by key, for comparing snapshots.
#[cfg(feature = "alloc")]
pub fn sorted_by_key<T: Clone, O: Ord, F: Fn(&T) -> O>(rows: &[T], key: F) -> Vec<T> {
    let mut v = rows.to_vec();
    v.sort_by_key(|r| key(r));
    v
}

#[cfg(all(test, feature = "std"))]
mod tests {
    use super::*;

    /// Records the time of every command.
    struct Log;

    impl Tenanted for Log {
        fn tenant(_: &u64) -> TenantId {
            TenantId(1)
        }
    }

    impl Kernel for Log {
        type Principal = u64;
        type Snapshot = Vec<u64>;
        type Command = ();
        type WriteSet = u64;
        type Reply = u64;
        type Error = ();

        fn transition(now: &u64, _: &Vec<u64>, _: &()) -> Result<(u64, u64), ()> {
            Ok((*now, *now))
        }

        fn apply(snap: &Vec<u64>, t: &u64) -> Vec<u64> {
            let mut s = snap.clone();
            s.push(*t);
            s
        }

        fn stamp(actor: &mut u64, now: Timestamp) {
            *actor = now.secs();
        }
    }

    /// A kernel driven directly, as a `Machine`: `transition` then `apply`.
    #[test]
    fn transactional_steps() {
        let mut m = Transactional::<Log>::new(Vec::new());
        assert_eq!(m.step((3, ())), Ok(3));
        assert_eq!(m.step((4, ())), Ok(4));
        assert_eq!(m.snapshot, vec![3, 4]);
    }

    #[test]
    fn execute_at_never_goes_back() {
        let m = MemoryEngine::<Log>::default();
        assert_eq!(m.execute_at(&0, Timestamp::from_secs(5), &()), Ok(5));
        assert_eq!(m.execute_at(&0, Timestamp::from_secs(3), &()), Ok(5));
        assert_eq!(m.execute_at(&0, Timestamp::from_secs(9), &()), Ok(9));
        // `execute` does not stamp.
        assert_eq!(m.execute(&2, &()), Ok(2));
        assert_eq!(m.snapshot(TenantId(1)), vec![5, 5, 9, 2]);
        assert_eq!(m.last_time(TenantId(1)), Timestamp::from_secs(9));
    }
}

/// Needed to replay stored replies for idempotency keys.
#[cfg(feature = "alloc")]
pub trait ReplyCodec<K: HostKernel>: Send + Sync + 'static {
    /// Rejects a key reused for a different command. Leave out the time, since retries arrive later.
    fn fingerprint(cmd: &K::Command) -> Vec<u8>;
    /// Owner of a key, so one user cannot replay another's reply. Must not contain `/`.
    fn scope(actor: &K::Principal) -> String;
    fn encode(reply: &K::Reply) -> Vec<u8>;
    fn decode(bytes: &[u8]) -> Result<K::Reply, String>;
}


/// A command's outcome: the kernel's own result (a reply or a typed refusal),
/// wrapped in the engine's infrastructure result (`E`). The inner `Result` is
/// the application's decision; the outer is whether the engine could run it.
pub type Executed<K, E> = Result<Result<<K as Kernel>::Reply, <K as Kernel>::Error>, E>;

/// Runs a kernel's commands against its committed state: the contract every
/// engine meets, on a microcontroller (`h5i-app-embedded`'s `DeviceEngine`)
/// or on a server (PostgreSQL, memory).
///
/// On every committed command an engine behaves like [`Kernel::transition`]
/// then [`Kernel::apply`] on the latest committed snapshot, in some serial
/// order, and it publishes the new snapshot before returning the reply. A
/// refusal (`Ok(Err(_))`) commits nothing; an infrastructure failure
/// (`Err(_)`) commits nothing either, unless the engine documents an unknown
/// outcome (a dropped PostgreSQL `COMMIT`). An engine that owns a clock
/// stamps the actor with [`Kernel::stamp`] before `transition`.
///
/// A command sent with an idempotency key runs at most once per key: a retry
/// with the same key and the same command gets the first outcome back
/// instead of running again, and the same key with a different command is
/// refused ([`Engine::is_idempotency_conflict`]). How long a key is
/// remembered is the engine's: in the transaction that commits the writes
/// (PostgreSQL), or in memory until eviction or restart (`MemoryEngine`, a
/// `DeviceEngine` with a reply table). An engine that keeps no replies
/// answers `None`, and a route refuses the key rather than ignore it.
///
/// `no_std`, and the futures need not be `Send`: a single-core executor runs
/// them in place. [`Executor`] is the hosted extension: `Send` futures, for
/// tokio and axum. Every `Executor` is also an `Engine`, through
/// [`engine_via_executor!`].
pub trait Engine<K: Kernel> {
    type Error: core::fmt::Debug;
    fn execute(&self, actor: &K::Principal, cmd: &K::Command) -> impl core::future::Future<Output = Executed<K, Self::Error>>;
    /// Run `cmd` once per `key` (see above); `None` if this engine keeps no
    /// replies.
    fn execute_keyed(&self, actor: &K::Principal, key: &str, cmd: &K::Command) -> impl core::future::Future<Output = Option<Executed<K, Self::Error>>>;
    /// `e` says a key was reused for a different command.
    fn is_idempotency_conflict(e: &Self::Error) -> bool;
}

/// `impl Engine<K> for $ty` by delegating to its [`Executor`] impl, keeping
/// replies with the [`ReplyCodec`] `keys = $c`. (Not a blanket impl: a
/// downstream kernel could then make `DeviceEngine` an `Executor` too, and the
/// impls would overlap.)
#[cfg(feature = "alloc")]
#[macro_export]
macro_rules! engine_via_executor {
    (impl<$($g:ident $(: $b:path)?),*> for $ty:ty, keys = $c:ty) => {
        impl<$($g $(: $b)?),*> $crate::Engine<K> for $ty where $c: $crate::ReplyCodec<K> {
            type Error = <Self as $crate::Executor<K>>::Error;
            fn execute(&self, actor: &K::Principal, cmd: &K::Command) -> impl ::core::future::Future<Output = $crate::Executed<K, Self::Error>> {
                <Self as $crate::Executor<K>>::execute(self, actor, cmd)
            }
            async fn execute_keyed(&self, actor: &K::Principal, key: &str, cmd: &K::Command) -> ::core::option::Option<$crate::Executed<K, Self::Error>> {
                ::core::option::Option::Some(<Self as $crate::Executor<K>>::execute_idempotent::<$c>(self, actor, key, cmd).await)
            }
            fn is_idempotency_conflict(e: &Self::Error) -> bool {
                <Self as $crate::Executor<K>>::is_idempotency_conflict(e)
            }
        }
    };
}

/// `MemoryEngine` keeps replies with the codec given to
/// [`MemoryEngine::keeping_replies`], or none.
#[cfg(feature = "std")]
impl<K: HostKernel> Engine<K> for MemoryEngine<K> {
    type Error = MemoryError;
    async fn execute(&self, actor: &K::Principal, cmd: &K::Command) -> Executed<K, MemoryError> {
        Ok(MemoryEngine::execute(self, actor, cmd))
    }
    async fn execute_keyed(&self, actor: &K::Principal, key: &str, cmd: &K::Command) -> Option<Executed<K, MemoryError>> {
        let codec = self.codec?;
        Some(self.keyed(&codec, actor, key, cmd))
    }
    fn is_idempotency_conflict(e: &MemoryError) -> bool {
        matches!(e, MemoryError::IdempotencyConflict)
    }
}

/// A server engine as a bound: an [`Engine`] (what kernel routes run) that is
/// also an [`Executor`] (`Send`, idempotency keys). Implemented for every
/// such engine: `MemoryEngine`, the PostgreSQL engines.
#[cfg(feature = "alloc")]
pub trait HostEngine<K: HostKernel>: Engine<K> + Executor<K> {}

#[cfg(feature = "alloc")]
impl<K: HostKernel, T: Engine<K> + Executor<K>> HostEngine<K> for T {}

/// The hosted [`Engine`]: shared across threads, `Send` futures, and
/// idempotency keys. Infrastructure failures are separate from kernel refusals.
/// Implementations must publish committed state before acknowledging a write.
#[cfg(feature = "alloc")]
pub trait Executor<K: HostKernel>: Send + Sync + 'static {
    type Error: core::error::Error + Send + Sync;
    fn is_idempotency_conflict(error: &Self::Error) -> bool;
    fn execute(&self, actor: &K::Principal, cmd: &K::Command) -> impl core::future::Future<Output = Executed<K, Self::Error>> + Send;
    fn execute_idempotent<C: ReplyCodec<K>>(&self, actor: &K::Principal, key: &str, cmd: &K::Command) -> impl core::future::Future<Output = Executed<K, Self::Error>> + Send;
    fn snapshot_for(&self, actor: &K::Principal, cmd: &K::Command) -> impl core::future::Future<Output = Result<K::Snapshot, Self::Error>> + Send;
}

#[cfg(feature = "std")]
#[derive(Debug)]
pub enum MemoryError { IdempotencyConflict, Decode(String) }
#[cfg(feature = "std")]
impl std::fmt::Display for MemoryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { write!(f, "{self:?}") }
}
#[cfg(feature = "std")]
impl std::error::Error for MemoryError {}
#[cfg(feature = "std")]
impl<K: HostKernel> Executor<K> for MemoryEngine<K> {
    type Error = MemoryError;
    fn is_idempotency_conflict(e: &MemoryError) -> bool { matches!(e, MemoryError::IdempotencyConflict) }
    async fn execute(&self, actor: &K::Principal, cmd: &K::Command) -> Executed<K, MemoryError> { Ok(self.execute(actor, cmd)) }
    async fn snapshot_for(&self, actor: &K::Principal, _: &K::Command) -> Result<K::Snapshot, MemoryError> { Ok(self.snapshot(K::tenant(actor))) }
    async fn execute_idempotent<C: ReplyCodec<K>>(&self, actor: &K::Principal, key: &str, cmd: &K::Command) -> Executed<K, MemoryError> {
        self.keyed(&Codec::of::<C>(), actor, key, cmd)
    }
}
