//! The core types of h5i-app: the [`Kernel`] traits and an in-memory reference engine.
//!
//! A [`Kernel`] is a state machine, `step(state, input) -> output`, written
//! in the Rust subset Aeneas translates to Lean. A [`TransactionalKernel`] is
//! one split into a pure `transition` (what a command does) and `apply` (what
//! its writes mean), so engines can make commits durable before they are
//! seen. [`MemoryEngine`] is the reference any real engine must match on
//! commits. Kernels have no clock: an input carries the time it needs, and
//! engines pass it to a transactional kernel through
//! [`TransactionalKernel::stamp`].
//!
//! # Example
//!
//! ```ignore
//! impl TransactionalKernel for Calc {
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
//! [`Kernel`], [`TransactionalKernel`], [`Engine`], [`auth`], [`TenantId`] and [`Timestamp`] (without
//! [`Timestamp::now`]): enough for a kernel and its engine on a
//! microcontroller. `alloc` adds [`ReplyCodec`] and [`sorted_by_key`];
//! `std` (the default) adds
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

/// A kernel: a state machine. One step consumes an input, updates the state
/// in place and yields an output. Implement on a marker type, delegating to
/// the kernel crate, so `step` is the pure function Aeneas extracts: its Lean
/// counterpart is `H5iAppLib.Kernel`, a `step : S → I → Result (O × S)`, and
/// `H5iAppLib.Kernel.Reachable.inv` is the invariant rule for it.
///
/// Nothing here is about principals, time, tenants, threads or storage. A
/// controller, a protocol or a filter is a `Kernel`; what the input carries
/// (a reading, a timer tick with its time, a command with who sent it) is the
/// application's type. Run one directly (`K::step(&mut state, input)` in a
/// control loop), or share it between tasks (`h5i-app-device`'s
/// `SharedKernel`).
///
/// ```ignore
/// impl Kernel for Heater {
///     type State = State;
///     type Input = Event;
///     type Output = Option<Power>;
///     fn step(state: &mut State, input: Event) -> Option<Power> {
///         heater::step(state, input)
///     }
/// }
/// ```
///
/// [`TransactionalKernel`] is the special case whose step is split into a
/// decision and its commit; [`Transactional`] is it as a `Kernel`.
pub trait Kernel {
    type State;
    type Input;
    type Output;

    fn step(state: &mut Self::State, input: Self::Input) -> Self::Output;
}

/// A [`Kernel`] whose step is split in two: `transition` decides what a
/// command does and replies, without touching the state, and `apply`
/// commits its writes. That split is what lets an engine make a commit
/// durable (flash, a transaction) before anyone sees it, retry it, or refuse
/// without touching the state: [`prepare`] is the step, and the engine
/// decides when its result becomes the committed state. Use it when commits
/// must be atomic and durable, or served from a database; a plain [`Kernel`]
/// otherwise.
///
/// Commands come from a `Principal`: who (or which input source) sent them.
/// The HTTP routes fill it from the authenticator, a device task from its
/// own identity; a kernel without senders uses `()`. Engines with a clock
/// put the time into it with `stamp`, before `transition`.
///
/// It runs the same on a microcontroller (`h5i-app-device`'s
/// `DeviceEngine`) and on a server. A server engine needs more, stated by
/// [`HostKernel`] (and [`Tenanted`] for one that splits state by tenant).
/// [`Transactional`] runs it as a [`Kernel`], and `H5iAppLib.Kernel.transactional`
/// is that in Lean: every theorem about kernels applies to it.
pub trait TransactionalKernel {
    type Principal;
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

/// A [`TransactionalKernel`] as a [`Kernel`]: the state is the snapshot, the
/// input a `(principal, command)`, and a step is [`prepare`] then committing
/// its result (keeping the snapshot on a refusal).
pub struct Transactional<K>(core::marker::PhantomData<fn() -> K>);

impl<K: TransactionalKernel> Kernel for Transactional<K> {
    type State = K::Snapshot;
    type Input = (K::Principal, K::Command);
    type Output = Result<K::Reply, K::Error>;

    fn step(state: &mut K::Snapshot, (actor, cmd): Self::Input) -> Self::Output {
        let (next, reply) = prepare::<K>(&actor, state, &cmd)?;
        *state = next;
        Ok(reply)
    }
}

/// One step of a kernel, without committing it: the snapshot after `cmd`
/// and the reply, or the refusal. Every engine runs commands through this
/// (`MemoryEngine`, `DeviceEngine`, [`Transactional`]); what it adds is when
/// the result becomes the committed snapshot (after saving it, under a lock).
/// `H5iAppLib.Kernel.transactional` is its Lean counterpart.
pub fn prepare<K: TransactionalKernel>(actor: &K::Principal, snap: &K::Snapshot, cmd: &K::Command) -> Result<(K::Snapshot, K::Reply), K::Error> {
    let (ws, reply) = K::transition(actor, snap, cmd)?;
    Ok((K::apply(snap, &ws), reply))
}

/// A kernel whose state is split by tenant: an engine keeps one snapshot per
/// tenant and runs a principal's commands only on its own.
pub trait Tenanted: TransactionalKernel {
    /// The only tenant this principal may read or write.
    fn tenant(actor: &Self::Principal) -> TenantId;
}

/// What a server engine (memory, PostgreSQL, the axum shell) needs of a
/// kernel: a fresh snapshot (`Default`), snapshots and principals it can copy
/// (`Clone`: to hand out, to stamp), and types it can share across threads.
/// Implemented for every such kernel. Tenants are separate ([`Tenanted`]):
/// the PostgreSQL engine needs them, `MemoryEngine` uses them if given. A
/// device needs none of it.
pub trait HostKernel:
    TransactionalKernel<
        Principal: Send + Sync + Clone,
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
    K: TransactionalKernel<
            Principal: Send + Sync + Clone,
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

/// Identifies a stored reply: (tenant, reply scope, idempotency key).
#[cfg(feature = "std")]
type ReplyKey = (TenantId, String, String);
/// A stored reply: (command fingerprint, encoded reply bytes).
#[cfg(feature = "std")]
type StoredReply = (Vec<u8>, Vec<u8>);

/// Runs commands one at a time in memory. A real engine must behave like this
/// on its committed requests, in some serial order.
///
/// `MemoryEngine::default()` splits state by [`Tenanted::tenant`];
/// [`MemoryEngine::single`] keeps one state for a kernel without tenants.
#[cfg(feature = "std")]
pub struct MemoryEngine<K: HostKernel> {
    tenants: Mutex<HashMap<TenantId, Tenant<K>>>,
    replies: Mutex<Replies>,
    /// How [`Engine::execute_keyed`] keeps replies; `None` keeps none.
    codec: Option<Codec<K>>,
    tenant: fn(&K::Principal) -> TenantId,
}

/// Kept replies, the oldest evicted first past `max`.
#[cfg(feature = "std")]
struct Replies {
    map: HashMap<ReplyKey, StoredReply>,
    order: std::collections::VecDeque<ReplyKey>,
    max: usize,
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

/// State split by [`Tenanted::tenant`].
#[cfg(feature = "std")]
impl<K: HostKernel + Tenanted> Default for MemoryEngine<K> {
    fn default() -> Self {
        MemoryEngine::with_tenant(K::tenant)
    }
}

#[cfg(feature = "std")]
impl<K: HostKernel> MemoryEngine<K> {
    /// One state for every principal (`TenantId(0)`): a kernel without tenants.
    pub fn single() -> Self {
        MemoryEngine::with_tenant(|_| TenantId(0))
    }

    fn with_tenant(tenant: fn(&K::Principal) -> TenantId) -> Self {
        MemoryEngine {
            tenants: Mutex::new(HashMap::new()),
            replies: Mutex::new(Replies { map: HashMap::new(), order: Default::default(), max: 10_000 }),
            codec: None,
            tenant,
        }
    }
}

#[cfg(feature = "std")]
impl<K: HostKernel> MemoryEngine<K> {
    /// Run `cmd` with `actor` as given: no clock, no stamp.
    pub fn execute(&self, actor: &K::Principal, cmd: &K::Command) -> Result<K::Reply, K::Error> {
        let tenant = (self.tenant)(actor);
        let mut tenants = self.tenants.lock().unwrap();
        let t = tenants.entry(tenant).or_default();
        let (next, reply) = prepare::<K>(actor, &t.snap, cmd)?;
        t.snap = next;
        Ok(reply)
    }

    /// Run `cmd` at `now` via [`TransactionalKernel::stamp`]. Like `h5i-app-pg`'s `monotonic`, a
    /// `now` before the tenant's last commit is raised to it.
    pub fn execute_at(&self, actor: &K::Principal, now: Timestamp, cmd: &K::Command) -> Result<K::Reply, K::Error> {
        let tenant = (self.tenant)(actor);
        let mut tenants = self.tenants.lock().unwrap();
        let t = tenants.entry(tenant).or_default();
        let now = now.max(t.last);
        let mut actor = actor.clone();
        K::stamp(&mut actor, now);
        let (next, reply) = prepare::<K>(&actor, &t.snap, cmd)?;
        t.snap = next;
        t.last = now;
        Ok(reply)
    }

    /// Keep replies for idempotency keys sent through [`Engine::execute_keyed`]
    /// (the routes), encoded with `C`: the latest 10 000, or
    /// [`MemoryEngine::max_replies`].
    pub fn keeping_replies<C: ReplyCodec<K>>(mut self) -> Self {
        self.codec = Some(Codec::of::<C>());
        self
    }

    /// Keep at most `max` replies, evicting the oldest.
    pub fn max_replies(self, max: usize) -> Self {
        self.replies.lock().unwrap().max = max.max(1);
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
        let key = ((self.tenant)(actor), scope, key.to_owned());
        let fp = (c.fingerprint)(cmd);
        if let Some((old, bytes)) = replies.map.get(&key) {
            if old != &fp {
                return Err(MemoryError::IdempotencyConflict);
            }
            return (c.decode)(bytes).map(Ok).map_err(MemoryError::Decode);
        }
        let reply = self.execute(actor, cmd);
        if let Ok(ref r) = reply {
            while replies.map.len() >= replies.max {
                let Some(old) = replies.order.pop_front() else { break };
                replies.map.remove(&old);
            }
            replies.order.push_back(key.clone());
            replies.map.insert(key, (fp, (c.encode)(r)));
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

    impl TransactionalKernel for Log {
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

    /// A transactional kernel driven directly, as a `Kernel`: `transition`
    /// then `apply`.
    #[test]
    fn transactional_steps() {
        let mut s = Vec::new();
        assert_eq!(Transactional::<Log>::step(&mut s, (3, ())), Ok(3));
        assert_eq!(Transactional::<Log>::step(&mut s, (4, ())), Ok(4));
        assert_eq!(s, vec![3, 4]);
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
pub type Executed<K, E> = Result<Result<<K as TransactionalKernel>::Reply, <K as TransactionalKernel>::Error>, E>;

/// Runs a kernel's commands against its committed state: the contract every
/// engine meets, on a microcontroller (`h5i-app-server`'s `DeviceEngine`)
/// or on a server (PostgreSQL, memory).
///
/// On every committed command an engine behaves like [`TransactionalKernel::transition`]
/// then [`TransactionalKernel::apply`] on the latest committed snapshot, in some serial
/// order, and it publishes the new snapshot before returning the reply. A
/// refusal (`Ok(Err(_))`) commits nothing; an infrastructure failure
/// (`Err(_)`) commits nothing either, unless the engine documents an unknown
/// outcome (a dropped PostgreSQL `COMMIT`). An engine that owns a clock
/// stamps the actor with [`TransactionalKernel::stamp`] before `transition`.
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
/// them in place, and a host runs them on one thread per connection
/// (`h5i-app-http`'s `serve_tcp`) or on a pinned pool (its axum adapter). One
/// trait for every engine: device, memory, PostgreSQL.
pub trait Engine<K: TransactionalKernel> {
    type Error: core::fmt::Debug;
    fn execute(&self, actor: &K::Principal, cmd: &K::Command) -> impl core::future::Future<Output = Executed<K, Self::Error>>;
    /// Run `cmd` once per `key` (see above); `None` if this engine keeps no
    /// replies.
    fn execute_keyed(&self, actor: &K::Principal, key: &str, cmd: &K::Command) -> impl core::future::Future<Output = Option<Executed<K, Self::Error>>>;
    /// `e` says a key was reused for a different command.
    fn is_idempotency_conflict(e: &Self::Error) -> bool;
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

/// A server engine as a bound: an [`Engine`] that can be shared across
/// threads and whose failures can cross them. Implemented for every such
/// engine: `MemoryEngine`, the PostgreSQL engines.
pub trait HostEngine<K: HostKernel>: Engine<K, Error: Send + 'static> + Send + Sync + 'static {}

impl<K: HostKernel, T: Engine<K, Error: Send + 'static> + Send + Sync + 'static> HostEngine<K> for T {}

#[cfg(feature = "std")]
#[derive(Debug)]
pub enum MemoryError { IdempotencyConflict, Decode(String) }
#[cfg(feature = "std")]
impl std::fmt::Display for MemoryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { write!(f, "{self:?}") }
}
#[cfg(feature = "std")]
impl std::error::Error for MemoryError {}
