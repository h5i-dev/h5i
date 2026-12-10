//! A PostgreSQL engine for h5i-app kernels.
//!
//! [`Engine`] runs each request in one SERIALIZABLE transaction: load the
//! tenant through a [`Store`], call `transition`, write, commit. Serialization
//! failures and dropped connections restart from `BEGIN`. With an idempotency
//! key a command runs at most once; without one, a connection lost during
//! `COMMIT` is reported as [`DbError::CommitUnknown`].
//!
//! A command the kernel declares read-only ([`TransactionalKernel::read_only`]) runs in a
//! `SERIALIZABLE READ ONLY DEFERRABLE` transaction instead, without advisory
//! locks: such a transaction waits for a snapshot that no serialization
//! failure can invalidate, so it is never retried for one. Writes take the
//! advisory locks [`Store::lock_for`] names before `BEGIN`; they only reduce
//! retries, SERIALIZABLE alone makes the outcome serial.
//!
//! Stores see only an opaque [`Tx`], so app code cannot run its own SQL. Each
//! attempt reads the [`Clock`] inside its transaction.
//!
//! # Example
//!
//! ```ignore
//! let engine = Engine::<Calc, CalcStore>::new(pool(&database_url, 8)?, EngineConfig::default());
//! engine.install_schema().await?;
//! let reply = engine.execute(&actor, &Command::Get).await?;
//! ```

mod cleanup;
pub mod migrate;
pub mod outbox;
mod roles;
mod statements;
mod table;
#[cfg(feature = "tls")]
pub mod tls;
#[cfg(test)]
mod reads_test;
#[cfg(test)]
mod pipeline_test;
#[cfg(test)]
mod ssi_test;
#[cfg(all(test, feature = "tls"))]
mod tls_test;

pub use roles::{lockdown, lockdown_sql};
#[cfg(feature = "tls")]
pub use roles::lockdown_tls;
pub use table::{column_of, count_read, create_index, create_tables, load_read, load_reads, load_table, load_tables, spec, store_writes, ColumnDef, Kind, PgField, Table, Value};
pub use h5i_app_core::Timestamp;
pub use h5i_app_sql as sql;
pub use h5i_app_pgsql as pgsql;

use deadpool_postgres::{Config, Runtime};
use h5i_app_core::{HostKernel, TenantId, Tenanted};

/// What the PostgreSQL engine needs of a kernel: a server kernel
/// ([`HostKernel`]) whose state is split by tenant ([`Tenanted`]): every row
/// is keyed by one.
pub trait PgKernel: HostKernel + Tenanted {}

impl<K: HostKernel + Tenanted> PgKernel for K {}
use std::future::Future;
use std::marker::PhantomData;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio_postgres::error::SqlState;
use tokio_postgres::{IsolationLevel, NoTls};

/// The transaction a `Store` works in. Offers only this crate's table operations.
/// Its statements are prepared once per connection (deadpool's statement
/// cache), at most `EngineConfig::statement_cache` of them.
pub struct Tx<'a>(pub(crate) &'a deadpool_postgres::Transaction<'a>, pub(crate) &'a statements::Statements, pub(crate) Option<ReadSqlMode>);

impl Tx<'_> {
    /// Select an equivalent SQL strategy for reads through this handle only.
    /// The returned handle uses the same transaction, snapshot and statement
    /// cache. It does not change the pool or other requests, so a Store can
    /// choose a strategy per command without racing concurrent requests.
    pub fn with_read_sql_mode(&self, mode: ReadSqlMode) -> Self {
        Tx(self.0, self.1, Some(mode))
    }

    /// This handle's override, or the pool's configured default.
    pub fn read_sql_mode(&self) -> ReadSqlMode {
        self.2.unwrap_or_else(|| self.1.read_sql_mode())
    }

    /// Backend process id, so fault tests can kill this connection.
    #[cfg(feature = "testing")]
    pub async fn backend_pid(&self) -> Result<i32, DbError> {
        Ok(self.0.query_one("SELECT pg_backend_pid()", &[]).await?.get(0))
    }

    /// This transaction's backend, isolation and identity, so fault tests
    /// can check that each attempt runs in a new transaction of the right kind.
    #[cfg(feature = "testing")]
    pub async fn info(&self) -> Result<TxInfo, DbError> {
        let row = self
            .0
            .query_one(
                "SELECT pg_backend_pid(), current_setting('transaction_isolation'),
                        current_setting('transaction_read_only') = 'on',
                        current_setting('transaction_deferrable') = 'on',
                        (SELECT virtualxid FROM pg_locks
                          WHERE locktype = 'virtualxid' AND pid = pg_backend_pid() LIMIT 1)",
                &[],
            )
            .await?;
        Ok(TxInfo { pid: row.try_get(0)?, isolation: row.try_get(1)?, read_only: row.try_get(2)?, deferrable: row.try_get(3)?, vxid: row.try_get(4)? })
    }
}

/// What [`Tx::info`] reports.
#[cfg(feature = "testing")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TxInfo {
    pub pid: i32,
    /// `current_setting('transaction_isolation')`, e.g. `serializable`.
    pub isolation: String,
    pub read_only: bool,
    pub deferrable: bool,
    /// The virtual transaction id: unique among running transactions, new
    /// for each transaction of a backend.
    pub vxid: String,
}

/// Opaque connection pool, so app code cannot take a raw connection.
#[derive(Clone)]
pub struct Pool(pub(crate) deadpool_postgres::Pool, pub(crate) Arc<statements::Statements>, pub(crate) Arc<cleanup::Cleanup>);

/// SQL generation strategy for declarative reads and exact counts.
pub use h5i_app_pgsql::ReadSqlMode;

impl Pool {
    /// Select the SQL strategy for this pool and all its clones/engines.
    /// Defaults to `Membership`. Configure before serving requests for a
    /// consistent strategy across a request. Changing it does not alter results,
    /// isolation or locks; existing prepared statements remain cache-bounded.
    pub fn set_read_sql_mode(&self, mode: ReadSqlMode) {
        self.1.set_read_sql_mode(mode);
    }

    /// Current strategy, shared by all clones of this pool.
    pub fn read_sql_mode(&self) -> ReadSqlMode {
        self.1.read_sql_mode()
    }

    /// What the cleanups of cancelled requests' connections did.
    pub fn cleanup_stats(&self) -> &CleanupStats {
        &self.2.stats
    }
}

pub use cleanup::CleanupStats;

#[derive(Debug)]
pub enum DbError {
    Postgres(tokio_postgres::Error),
    Pool(String),
    Decode(String),
    IdempotencyConflict,
    RetriesExhausted,
    /// The connection dropped during COMMIT, so it may or may not have committed.
    CommitUnknown(tokio_postgres::Error),
    /// A migration left `tenant` failing the invariant check; it was rolled back.
    InvariantViolated { tenant: u64, migrations: String },
}

impl std::fmt::Display for DbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DbError::Postgres(e) => write!(f, "postgres: {e}"),
            DbError::Pool(e) => write!(f, "pool: {e}"),
            DbError::Decode(e) => write!(f, "decode: {e}"),
            DbError::IdempotencyConflict => write!(f, "idempotency key reused for a different command"),
            DbError::RetriesExhausted => write!(f, "too many serialization failures"),
            DbError::CommitUnknown(e) => write!(f, "commit outcome unknown: {e}"),
            DbError::InvariantViolated { tenant, migrations } => {
                write!(f, "migrations [{migrations}] break the invariants of tenant {tenant}; rolled back")
            }
        }
    }
}

impl std::error::Error for DbError {}

impl From<tokio_postgres::Error> for DbError {
    fn from(e: tokio_postgres::Error) -> Self {
        DbError::Postgres(e)
    }
}

impl DbError {
    fn code(&self) -> Option<&SqlState> {
        match self {
            DbError::Postgres(e) => e.code(),
            _ => None,
        }
    }

    /// Safe to rerun from BEGIN: the attempt certainly did not commit.
    fn is_retryable(&self) -> bool {
        match self {
            DbError::Postgres(e) => {
                e.is_closed()
                    || matches!(e.code(), Some(c) if *c == SqlState::T_R_SERIALIZATION_FAILURE
                        || *c == SqlState::T_R_DEADLOCK_DETECTED
                        || *c == SqlState::ADMIN_SHUTDOWN
                        || *c == SqlState::CRASH_SHUTDOWN)
                    || ssi_exhausted(e)
            }
            _ => false,
        }
    }
}

/// For integration tests: the environment variable `var` naming a test
/// database (or another resource a test needs). Unset, the test should
/// skip: this prints "`var` not set; skipping" and returns `None`. With
/// `H5I_APP_TEST_REQUIRE_DB` set (CI sets it), it panics instead, so a run
/// that lacks the database fails rather than passing every test: libtest
/// hides what passing tests print, so a printed skip alone goes unseen.
pub fn test_env(var: &str) -> Option<String> {
    let required = std::env::var_os("H5I_APP_TEST_REQUIRE_DB").is_some_and(|v| !v.is_empty());
    test_env_of(var, std::env::var(var).ok(), required)
}

fn test_env_of(var: &str, value: Option<String>, required: bool) -> Option<String> {
    match value {
        Some(v) => Some(v),
        None if required => panic!("{var} not set, and H5I_APP_TEST_REQUIRE_DB requires this test to run"),
        None => {
            eprintln!("{var} not set; skipping");
            None
        }
    }
}

/// SERIALIZABLE ran out of its shared structures: the read/write conflict
/// pool (sized from `max_connections`) or the predicate lock table
/// (`max_pred_locks_per_transaction`). PostgreSQL reports both as 53200
/// (`out_of_memory`); the transaction was aborted and the space frees as
/// concurrent serializable transactions end, so a retry after a backoff
/// can succeed. Other 53200 errors (real memory exhaustion) stay fatal.
fn ssi_exhausted(e: &tokio_postgres::Error) -> bool {
    let Some(db) = e.as_db_error() else { return false };
    ssi_exhausted_report(db.code(), db.message(), db.hint())
}

/// [`ssi_exhausted`] on the parts of a server error report.
pub(crate) fn ssi_exhausted_report(code: &SqlState, message: &str, hint: Option<&str>) -> bool {
    *code == SqlState::OUT_OF_MEMORY
        && (message.contains("RWConflictPool") || hint.is_some_and(|h| h.contains("max_pred_locks_per_transaction")))
}

/// No server error code on COMMIT: the connection dropped and COMMIT may have landed.
fn commit_error(e: tokio_postgres::Error) -> DbError {
    if e.code().is_some() {
        DbError::Postgres(e)
    } else {
        DbError::CommitUnknown(e)
    }
}

/// Maps snapshots and write sets to tables. Keep it to [`load_table`] and
/// [`store_writes`] calls, as `schema!` generates.
pub trait Store<K: PgKernel>: Send + Sync + 'static {
    /// Usually `schema_ddl()`, from [`create_tables`].
    fn ddl() -> Vec<String>;

    /// Names of the tables created by `ddl`, for [`lockdown`].
    fn tables() -> Vec<&'static str>;

    fn load(tx: &Tx<'_>, tenant: TenantId) -> impl Future<Output = Result<K::Snapshot, DbError>> + Send;

    /// The rows `cmd` reads when `actor` runs it. Load less than the whole
    /// tenant only with a frame theorem: `transition` must give the same
    /// result on what this returns as on `load`.
    fn load_for(
        tx: &Tx<'_>,
        tenant: TenantId,
        actor: &K::Principal,
        cmd: &K::Command,
    ) -> impl Future<Output = Result<K::Snapshot, DbError>> + Send {
        let _ = (actor, cmd);
        Self::load(tx, tenant)
    }

    /// Advisory locks to hold while `cmd` runs, to queue conflicting writes
    /// instead of retrying them. Only a performance hint: SERIALIZABLE makes
    /// any choice correct. The default locks the whole tenant.
    fn lock_for(actor: &K::Principal, cmd: &K::Command) -> Lock {
        let _ = (actor, cmd);
        Lock::Tenant
    }

    /// A later `load` must return `K::apply(before, ws)`.
    fn write(tx: &Tx<'_>, tenant: TenantId, ws: &K::WriteSet) -> impl Future<Output = Result<(), DbError>> + Send;
}

/// Advisory locks an engine takes before a write's `BEGIN` ([`Store::lock_for`]).
///
/// `Tenant` takes the tenant's lock exclusively. `Keys` takes it shared and
/// then one exclusive lock per key (hashed with the tenant, sorted), so two
/// commands queue only if they share a key or one of them locks the tenant.
/// `None` takes nothing. Locks are always taken in that order, so they never
/// deadlock. Without `EngineConfig::tenant_lock` nothing is locked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Lock {
    Tenant,
    Keys(Vec<u64>),
    None,
}

impl Lock {
    /// A lock key from a tag (say, a table) and the bytes of a value.
    pub fn key(tag: &str, value: &[u8]) -> u64 {
        // FNV-1a: stable across processes and builds, unlike `DefaultHasher`.
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in tag.as_bytes().iter().chain([0u8].iter()).chain(value.iter()) {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        h
    }
}

/// The bigint advisory lock of `key` in `tenant`: negative, so it never
/// meets a tenant's own lock (the tenant id).
fn key_lock(tenant: TenantId, key: u64) -> i64 {
    let mut x = tenant.0 ^ key.rotate_left(17) ^ 0x9e37_79b9_7f4a_7c15;
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^= x >> 31;
    (x | (1 << 63)) as i64
}

pub use h5i_app_core::ReplyCodec;

/// Advisory lock key held while installing the schema ("h5i\0", 1).
const SCHEMA_LOCK: (i32, i32) = (0x6935_6800, 1);

pub(crate) const FRAMEWORK_TABLES: &[&str] = &["h5i_idempotency", "h5i_outbox", "h5i_clock"];

const FRAMEWORK_DDL: &str = "CREATE TABLE IF NOT EXISTS h5i_idempotency (
  tenant_id BIGINT NOT NULL,
  key TEXT NOT NULL,
  fingerprint BYTEA NOT NULL,
  reply BYTEA NOT NULL,
  PRIMARY KEY (tenant_id, key)
);
CREATE TABLE IF NOT EXISTS h5i_clock (
  tenant_id BIGINT PRIMARY KEY,
  last BIGINT NOT NULL
)";

/// Where the engine reads the time, once per attempt.
#[derive(Clone, Debug, Default)]
pub enum Clock {
    /// This process's system clock.
    #[default]
    System,
    /// PostgreSQL's `transaction_timestamp()`: one clock for every server of a database.
    Database,
    /// Always this time. For tests.
    Fixed(Timestamp),
    /// Whatever the handle was last set to. For tests that move time.
    Manual(ManualClock),
}

/// A clock that tests set by hand; clones share the time.
#[derive(Clone, Debug, Default)]
pub struct ManualClock(Arc<AtomicU64>);

impl ManualClock {
    pub fn new(t: Timestamp) -> Self {
        ManualClock(Arc::new(AtomicU64::new(t.0)))
    }

    pub fn set(&self, t: Timestamp) {
        self.0.store(t.0, Ordering::SeqCst);
    }

    pub fn get(&self) -> Timestamp {
        Timestamp(self.0.load(Ordering::SeqCst))
    }
}

#[derive(Clone, Debug)]
pub struct EngineConfig {
    pub max_attempts: u32,
    /// Advisory locks for writes, as [`Store::lock_for`] names them. Only
    /// reduces retries; SERIALIZABLE gives correctness. Off: no locks at all.
    pub tenant_lock: bool,
    /// Where each attempt reads the time.
    pub clock: Clock,
    /// Never let time go back in commit order within a tenant (via `h5i_clock`).
    /// Costs a read per attempt and a write per commit.
    pub monotonic: bool,
    /// Prepared statements kept per connection; the least recently used is
    /// closed beyond this. Applies to the engine's pool (shared with every
    /// engine on a clone of it).
    pub statement_cache: usize,
    /// PostgreSQL's `lock_timeout` for a write's lock waits: advisory locks
    /// before `BEGIN` and row locks inside the transaction. A wait that
    /// exceeds it fails the request with `DbError::Postgres` (55P03, before
    /// COMMIT, so certainly not committed; not retried). Set on the session
    /// before each write attempt (one more message exchange), so engines
    /// sharing a pool should agree on it. `None`, the default, leaves the
    /// server's setting (normally no limit): a held tenant then queues
    /// writes rather than failing them.
    pub lock_timeout: Option<Duration>,
}

impl Default for EngineConfig {
    fn default() -> Self {
        EngineConfig {
            max_attempts: 20,
            tenant_lock: true,
            clock: Clock::System,
            monotonic: false,
            statement_cache: statements::DEFAULT_CAPACITY,
            lock_timeout: None,
        }
    }
}

impl EngineConfig {
    /// The database's clock, monotonic. Use this if the kernel decides on time.
    pub fn database_time(self) -> Self {
        EngineConfig { clock: Clock::Database, monotonic: true, ..self }
    }
}

#[derive(Default, Debug)]
pub struct EngineStats {
    pub attempts: AtomicU64,
    pub retries: AtomicU64,
    pub commits: AtomicU64,
    pub replays: AtomicU64,
    /// Requests run on the read-only path (also counted in `attempts`).
    pub reads: AtomicU64,
}

pub struct Engine<K: PgKernel, S: Store<K>> {
    pool: Pool,
    config: EngineConfig,
    pub stats: EngineStats,
    _marker: PhantomData<fn() -> (K, S)>,
}

/// `url` with the app's tables in PostgreSQL schema `schema`, so apps sharing a
/// database share no tables. Pass the same schema in `lockdown`'s admin URL.
/// The name must be lowercase: `search_path` folds an unquoted name to
/// lowercase, while `install_schema` creates the schema as written.
pub fn with_schema(url: &str, schema: &str) -> Result<String, DbError> {
    if schema.is_empty() || !schema.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_') {
        return Err(DbError::Decode(format!("schema name {schema:?} must be [a-z0-9_]+")));
    }
    let sep = if url.contains('?') { '&' } else { '?' };
    Ok(format!("{url}{sep}options=-c%20search_path%3D{schema}"))
}

/// A pool of plain TCP connections. A URL with `sslmode=require` fails to
/// connect; use [`pool_tls`] for TLS.
pub fn pool(url: &str, max_size: usize) -> Result<Pool, DbError> {
    let mut cfg = Config::new();
    cfg.url = Some(url.to_string());
    cfg.pool = Some(deadpool_postgres::PoolConfig::new(max_size));
    cfg.create_pool(Some(Runtime::Tokio1), NoTls)
        .map(|p| Pool(p, Arc::new(statements::Statements::new(statements::DEFAULT_CAPACITY)), cleanup::Cleanup::new(cleanup::Connector::Plain)))
        .map_err(|e| DbError::Pool(e.to_string()))
}

/// A pool whose connections all use TLS, verifying the server's certificate
/// against `roots` and its host name (libpq's `sslmode=verify-full`). The
/// URL's `sslmode` is raised to `require`, so a server without TLS is refused
/// instead of used in the clear; `sslmode=disable` in the URL is an error.
/// The host must be a name or IP address in the certificate, not a Unix socket.
#[cfg(feature = "tls")]
pub fn pool_tls(url: &str, max_size: usize, roots: &tls::Roots) -> Result<Pool, DbError> {
    tls::require_tls(url)?;
    let connector = tls::RustlsConnect::new(roots)?;
    let mut cfg = Config::new();
    cfg.url = Some(url.to_string());
    cfg.ssl_mode = Some(deadpool_postgres::SslMode::Require);
    cfg.pool = Some(deadpool_postgres::PoolConfig::new(max_size));
    cfg.create_pool(Some(Runtime::Tokio1), connector.clone())
        .map(|p| Pool(p, Arc::new(statements::Statements::new(statements::DEFAULT_CAPACITY)), cleanup::Cleanup::new(cleanup::Connector::Tls(connector))))
        .map_err(|e| DbError::Pool(e.to_string()))
}

struct Idem<'a, K: PgKernel> {
    key: &'a str,
    fingerprint: Vec<u8>,
    encode: fn(&K::Reply) -> Vec<u8>,
    decode: fn(&[u8]) -> Result<K::Reply, String>,
}

/// Result of a committed command, for single-owner cache maintenance.
/// `writes` is from the successful transaction attempt, never a recomputation.
/// A replay must invalidate a cache: an earlier ambiguous COMMIT may have
/// applied this command before the retry found its durable reply.
pub struct Committed<K: PgKernel> {
    pub result: Result<K::Reply, K::Error>,
    pub writes: Option<K::WriteSet>,
    pub replayed: bool,
}

enum Attempt<K: PgKernel> {
    Done(Result<K::Reply, K::Error>, Option<K::WriteSet>),
    Replayed(K::Reply),
}

impl<K: PgKernel, S: Store<K>> Engine<K, S> {
    pub fn new(pool: Pool, config: EngineConfig) -> Self {
        pool.1.set_capacity(config.statement_cache);
        Engine { pool, config, stats: EngineStats::default(), _marker: PhantomData }
    }

    /// A dispatcher for effects queued with [`outbox::enqueue`], sharing this engine's pool.
    pub fn dispatcher<E: Send + Sync, D: outbox::Deliver<E>>(
        &self,
        registry: std::collections::HashMap<u64, E>,
        deliver: D,
        config: outbox::DispatchConfig,
    ) -> outbox::Dispatcher<E, D> {
        outbox::Dispatcher::new(self.pool.clone(), registry, deliver, config)
    }

    /// Idempotent. Takes an advisory lock, since `CREATE TABLE IF NOT EXISTS` races.
    pub async fn install_schema(&self) -> Result<(), DbError> {
        let mut client = self.pool.0.get().await.map_err(|e| DbError::Pool(e.to_string()))?;
        let tx = client.transaction().await?;
        // Two-int form: a separate key space from the per-tenant bigint locks.
        tx.execute("SELECT pg_advisory_xact_lock($1, $2)", &[&SCHEMA_LOCK.0, &SCHEMA_LOCK.1]).await?;
        // The first schema on the search path, as set by `with_schema`.
        let path: String = tx.query_one("SELECT current_setting('search_path')", &[]).await?.get(0);
        if let Some(first) = path.split(',').next().map(|s| s.trim().trim_matches('"'))
            && first != "$user"
            && first != "public"
        {
            tx.batch_execute(&format!("CREATE SCHEMA IF NOT EXISTS \"{}\"", roles::ident(first)?)).await?;
        }
        tx.batch_execute(FRAMEWORK_DDL).await?;
        tx.batch_execute(outbox::OUTBOX_DDL).await?;
        for stmt in S::ddl() {
            tx.batch_execute(&stmt).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// Committed state of a tenant, for tests. Deferrable, so it never fails to serialize.
    pub async fn snapshot(&self, tenant: TenantId) -> Result<K::Snapshot, DbError> {
        let mut client = self.pool.0.get().await.map_err(|e| DbError::Pool(e.to_string()))?;
        let tx = client.build_transaction().isolation_level(IsolationLevel::Serializable).read_only(true).deferrable(true).start().await?;
        let snap = S::load(&Tx(&tx, &self.pool.1, None), tenant).await?;
        tx.commit().await?;
        Ok(snap)
    }

    /// What `cmd` would read for `actor`, for tests of `Store::load_for`.
    pub async fn snapshot_for(&self, actor: &K::Principal, cmd: &K::Command) -> Result<K::Snapshot, DbError> {
        let tenant = K::tenant(actor);
        let mut client = self.pool.0.get().await.map_err(|e| DbError::Pool(e.to_string()))?;
        let tx = client.build_transaction().isolation_level(IsolationLevel::Serializable).read_only(true).deferrable(true).start().await?;
        let snap = S::load_for(&Tx(&tx, &self.pool.1, None), tenant, actor, cmd).await?;
        tx.commit().await?;
        Ok(snap)
    }

    /// Outer error: infrastructure. Inner error: the kernel refused.
    pub async fn execute(&self, actor: &K::Principal, cmd: &K::Command) -> Result<Result<K::Reply, K::Error>, DbError> {
        self.run(actor, cmd, None).await
    }

    /// At most once per `(tenant, scope, key)`; a repeat gets the stored reply.
    /// Refusals are not stored.
    pub async fn execute_idempotent(
        &self,
        actor: &K::Principal,
        key: &str,
        cmd: &K::Command,
    ) -> Result<Result<K::Reply, K::Error>, DbError>
    where
        S: ReplyCodec<K>,
    {
        let scope = S::scope(actor);
        if scope.contains('/') {
            return Err(DbError::Decode(format!("idempotency scope {scope:?} contains '/'")));
        }
        let key = format!("{scope}/{key}");
        let idem = Idem { key: &key, fingerprint: S::fingerprint(cmd), encode: S::encode, decode: S::decode };
        self.run(actor, cmd, Some(idem)).await
    }

    /// Execute and retain the actual committed write set for a cache owner.
    pub async fn execute_committed(&self, actor: &K::Principal, cmd: &K::Command) -> Result<Committed<K>, DbError> {
        self.run_committed(actor, cmd, None).await
    }

    pub async fn execute_idempotent_committed<C: ReplyCodec<K>>(&self, actor: &K::Principal, key: &str, cmd: &K::Command) -> Result<Committed<K>, DbError> {
        let scope = C::scope(actor);
        if scope.contains('/') { return Err(DbError::Decode("scope contains '/'".into())); }
        let key = format!("{scope}/{key}");
        self.run_committed(actor, cmd, Some(Idem { key: &key, fingerprint: C::fingerprint(cmd), encode: C::encode, decode: C::decode })).await
    }

    async fn run(&self, actor: &K::Principal, cmd: &K::Command, idem: Option<Idem<'_, K>>) -> Result<Result<K::Reply, K::Error>, DbError> {
        Ok(self.run_committed(actor, cmd, idem).await?.result)
    }

    async fn run_committed(&self, actor: &K::Principal, cmd: &K::Command, idem: Option<Idem<'_, K>>) -> Result<Committed<K>, DbError> {
        // With a key the reply is stored, which is a write.
        if idem.is_none() && K::read_only(cmd) {
            return Ok(Committed { result: self.run_read(actor, cmd).await?, writes: None, replayed: false });
        }
        let tenant = K::tenant(actor);
        let lock = if self.config.tenant_lock { S::lock_for(actor, cmd) } else { Lock::None };
        let lock_timeout = self.config.lock_timeout.map(|d| d.as_millis().max(1));
        for attempt in 0..self.config.max_attempts {
            self.stats.attempts.fetch_add(1, Ordering::Relaxed);
            let mut client = cleanup::Conn::new(self.pool.0.get().await.map_err(|e| DbError::Pool(e.to_string()))?, self.pool.2.clone());
            if let Some(ms) = lock_timeout
                && let Err(e) = client.get().batch_execute(&format!("SET lock_timeout = {ms}")).await
            {
                client.release();
                return Err(e.into());
            }
            let result = match self.lock(client.get(), tenant, &lock).await {
                Ok(()) => {
                    let r = self.attempt(client.get(), tenant, actor, cmd, idem.as_ref()).await;
                    self.unlock(client, &lock).await;
                    r
                }
                Err(e) => {
                    self.unlock(client, &lock).await;
                    Err(e)
                }
            };
            match result {
                Ok(Attempt::Done(r, writes)) => {
                    if r.is_ok() {
                        self.stats.commits.fetch_add(1, Ordering::Relaxed);
                    }
                    return Ok(Committed { result: r, writes, replayed: false });
                }
                Ok(Attempt::Replayed(r)) => {
                    self.stats.replays.fetch_add(1, Ordering::Relaxed);
                    return Ok(Committed { result: Ok(r), writes: None, replayed: true });
                }
                // With a key, a retry after an unknown commit replays or reruns safely.
                Err(e)
                    if e.is_retryable()
                        || (idem.is_some()
                            && (e.code() == Some(&SqlState::UNIQUE_VIOLATION) || matches!(e, DbError::CommitUnknown(_)))) =>
                {
                    self.stats.retries.fetch_add(1, Ordering::Relaxed);
                    tracing::debug!(attempt, error = %e, "retrying transaction");
                    tokio::time::sleep(backoff(attempt)).await;
                }
                Err(e) => return Err(e),
            }
        }
        Err(DbError::RetriesExhausted)
    }

    /// Taken before BEGIN so the snapshot is read after the wait. Tenant
    /// first, then keys in ascending order: one global order, so no deadlock.
    async fn lock(&self, client: &deadpool_postgres::Object, tenant: TenantId, lock: &Lock) -> Result<(), DbError> {
        match lock {
            Lock::None => {}
            Lock::Tenant => {
                client.execute("SELECT pg_advisory_lock($1)", &[&table::tenant_param(tenant)?]).await?;
            }
            Lock::Keys(keys) => {
                client.execute("SELECT pg_advisory_lock_shared($1)", &[&table::tenant_param(tenant)?]).await?;
                let mut ids: Vec<i64> = keys.iter().map(|k| key_lock(tenant, *k)).collect();
                ids.sort_unstable();
                ids.dedup();
                for id in ids {
                    client.execute("SELECT pg_advisory_lock($1)", &[&id]).await?;
                }
            }
        }
        Ok(())
    }

    /// Releases every session-level advisory lock this connection holds,
    /// then returns it to the pool. If that fails, the connection goes
    /// through the cleanup of a cancelled request (`cleanup`).
    async fn unlock(&self, mut client: cleanup::Conn, lock: &Lock) {
        if *lock == Lock::None || client.get().execute("SELECT pg_advisory_unlock_all()", &[]).await.is_ok() {
            client.release();
        }
    }

    /// A read-only command: no advisory lock, a `SERIALIZABLE READ ONLY
    /// DEFERRABLE` transaction, retried only when the connection drops.
    async fn run_read(&self, actor: &K::Principal, cmd: &K::Command) -> Result<Result<K::Reply, K::Error>, DbError> {
        let tenant = K::tenant(actor);
        for attempt in 0..self.config.max_attempts {
            self.stats.attempts.fetch_add(1, Ordering::Relaxed);
            self.stats.reads.fetch_add(1, Ordering::Relaxed);
            // Cancelled mid-read (say, waiting for a deferrable snapshot),
            // the connection is cleaned before the pool reuses it.
            let mut client = cleanup::Conn::new(self.pool.0.get().await.map_err(|e| DbError::Pool(e.to_string()))?, self.pool.2.clone());
            let result = self.read_attempt(client.get(), tenant, actor, cmd).await;
            client.release();
            match result {
                Ok(r) => {
                    if r.is_ok() {
                        self.stats.commits.fetch_add(1, Ordering::Relaxed);
                    }
                    return Ok(r);
                }
                // Nothing was written, so rerunning is always safe.
                Err(e) if e.is_retryable() => {
                    self.stats.retries.fetch_add(1, Ordering::Relaxed);
                    tracing::debug!(attempt, error = %e, "retrying read-only transaction");
                    tokio::time::sleep(backoff(attempt)).await;
                }
                Err(e) => return Err(e),
            }
        }
        Err(DbError::RetriesExhausted)
    }

    async fn read_attempt(
        &self,
        client: &mut deadpool_postgres::Object,
        tenant: TenantId,
        actor: &K::Principal,
        cmd: &K::Command,
    ) -> Result<Result<K::Reply, K::Error>, DbError> {
        let tid = table::tenant_param(tenant)?;
        let tx = client
            .build_transaction()
            .isolation_level(IsolationLevel::Serializable)
            .read_only(true)
            .deferrable(true)
            .start()
            .await?;
        // The clock is pipelined with the load: no round trip of its own.
        let (now, snap) =
            both(futures_util::future::join(self.read_clock(&tx, tid), S::load_for(&Tx(&tx, &self.pool.1, None), tenant, actor, cmd)).await)?;
        let mut actor = actor.clone();
        K::stamp(&mut actor, now);
        match K::transition(&actor, &snap, cmd) {
            Err(refusal) => {
                tx.rollback().await?;
                Ok(Err(refusal))
            }
            Ok((ws, reply)) => {
                // Empty by `H5iAppLib.ReadOnly.Sound`. Were it not, PostgreSQL
                // refuses the write in this READ ONLY transaction and the
                // request fails rather than losing it.
                S::write(&Tx(&tx, &self.pool.1, None), tenant, &ws).await?;
                tx.commit().await?;
                Ok(Ok(reply))
            }
        }
    }

    async fn attempt(
        &self,
        client: &mut deadpool_postgres::Object,
        tenant: TenantId,
        actor: &K::Principal,
        cmd: &K::Command,
        idem: Option<&Idem<'_, K>>,
    ) -> Result<Attempt<K>, DbError> {
        let tid = table::tenant_param(tenant)?;
        let tx = client.build_transaction().isolation_level(IsolationLevel::Serializable).start().await?;
        // The clock is pipelined with the first statement after it (the
        // idempotency lookup or the load): no round trip of its own. Every
        // statement of the attempt sees the same `transaction_timestamp()`.
        let load = async {
            if let Some(idem) = idem {
                let stored = tx
                    .query_opt("SELECT fingerprint, reply FROM h5i_idempotency WHERE tenant_id = $1 AND key = $2", &[&tid, &idem.key])
                    .await?;
                if let Some(row) = stored {
                    let fp: Vec<u8> = row.try_get(0)?;
                    if fp != idem.fingerprint {
                        return Err(DbError::IdempotencyConflict);
                    }
                    let bytes: Vec<u8> = row.try_get(1)?;
                    return Ok(Err((idem.decode)(&bytes).map_err(DbError::Decode)?));
                }
            }
            Ok(Ok(S::load_for(&Tx(&tx, &self.pool.1, None), tenant, actor, cmd).await?))
        };
        let (now, loaded) = both(futures_util::future::join(self.read_clock(&tx, tid), load).await)?;
        let snap = match loaded {
            Ok(snap) => snap,
            Err(reply) => {
                tx.commit().await?;
                return Ok(Attempt::Replayed(reply));
            }
        };
        let mut actor = actor.clone();
        K::stamp(&mut actor, now);
        let decision = K::transition(&actor, &snap, cmd);
        // Replies are only comparable when a codec exists (keyed requests).
        let encoded = match (&decision, idem) {
            (Ok((_, reply)), Some(idem)) => Some((idem.encode)(reply)),
            _ => None,
        };
        match decision {
            Err(refusal) => {
                tx.rollback().await?;
                Ok(Attempt::Done(Err(refusal), None))
            }
            Ok((ws, reply)) => {
                S::write(&Tx(&tx, &self.pool.1, None), tenant, &ws).await?;
                if let (Some(idem), Some(bytes)) = (idem, &encoded) {
                    tx.execute(
                        "INSERT INTO h5i_idempotency (tenant_id, key, fingerprint, reply) VALUES ($1, $2, $3, $4)",
                        &[&tid, &idem.key, &idem.fingerprint, bytes],
                    )
                    .await?;
                }
                if self.config.monotonic {
                    tx.execute(
                        "INSERT INTO h5i_clock (tenant_id, last) VALUES ($1, $2)
                         ON CONFLICT (tenant_id) DO UPDATE SET last = EXCLUDED.last",
                        &[&tid, &time_param(now)?],
                    )
                    .await?;
                }
                tx.commit().await.map_err(commit_error)?;
                Ok(Attempt::Done(Ok(reply), Some(ws)))
            }
        }
    }
}

impl<K: PgKernel, S: Store<K>> Engine<K, S> {
    /// Under `monotonic`, never before the tenant's last commit. Reading that
    /// row makes a concurrent commit force a retry. The statements are
    /// prepared once per connection, so each costs one message exchange
    /// (and the engine pipelines them with the load).
    async fn read_clock(&self, tx: &deadpool_postgres::Transaction<'_>, tid: i64) -> Result<Timestamp, DbError> {
        let clock = match &self.config.clock {
            Clock::System => Timestamp::now(),
            Clock::Database => {
                let st = table::prepare(&Tx(tx, &self.pool.1, None), DATABASE_CLOCK).await?;
                let row = tx.query_one(&st, &[]).await?;
                Timestamp(row.get::<_, i64>(0).max(0) as u64)
            }
            Clock::Fixed(t) => *t,
            Clock::Manual(m) => m.get(),
        };
        if !self.config.monotonic {
            return Ok(clock);
        }
        let st = table::prepare(&Tx(tx, &self.pool.1, None), "SELECT last FROM h5i_clock WHERE tenant_id = $1").await?;
        let last = tx.query_opt(&st, &[&tid]).await?;
        let last = Timestamp(last.map(|r| r.get::<_, i64>(0)).unwrap_or(0).max(0) as u64);
        Ok(clock.max(last))
    }
}

/// Two pipelined results, or the error that failed the transaction (the
/// first that is not "current transaction is aborted"; `table::pipelined`).
fn both<A, B>((a, b): (Result<A, DbError>, Result<B, DbError>)) -> Result<(A, B), DbError> {
    match (a, b) {
        (Ok(a), Ok(b)) => Ok((a, b)),
        (Err(e), Ok(_)) | (Ok(_), Err(e)) => Err(e),
        (Err(x), Err(y)) => Err(if x.code() == Some(&SqlState::IN_FAILED_SQL_TRANSACTION) { y } else { x }),
    }
}

fn time_param(t: Timestamp) -> Result<i64, DbError> {
    i64::try_from(t.0).map_err(|_| DbError::Decode(format!("time {} does not fit in BIGINT", t.0)))
}

/// `Clock::Database`: the transaction's start, in microseconds.
const DATABASE_CLOCK: &str = "SELECT (extract(epoch FROM transaction_timestamp()) * 1000000)::bigint";

fn backoff(attempt: u32) -> Duration {
    let cap_ms = 1u64 << attempt.min(8);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
    Duration::from_micros(u64::from(nanos) % (cap_ms * 1000) + 100)
}

/// The PostgreSQL engine as an [`h5i_app_core::Engine`]: idempotency keys are
/// kept by `S` ([`ReplyCodec`]) in the transaction that commits the writes.
impl<K: PgKernel, S: Store<K> + ReplyCodec<K>> h5i_app_core::Engine<K> for Engine<K, S> {
    type Error = DbError;

    async fn execute(&self, actor: &K::Principal, cmd: &K::Command) -> h5i_app_core::Executed<K, DbError> {
        Engine::execute(self, actor, cmd).await
    }

    async fn execute_keyed(&self, actor: &K::Principal, key: &str, cmd: &K::Command) -> Option<h5i_app_core::Executed<K, DbError>> {
        Some(self.keyed::<S>(actor, key, cmd).await)
    }

    fn is_idempotency_conflict(e: &DbError) -> bool {
        matches!(e, DbError::IdempotencyConflict)
    }
}

impl<K: PgKernel, S: Store<K>> Engine<K, S> {
    /// Run `cmd` once per (scope, `key`), keeping its reply with `C`.
    pub async fn keyed<C: ReplyCodec<K>>(&self, actor: &K::Principal, key: &str, cmd: &K::Command) -> h5i_app_core::Executed<K, DbError> {
        let scope = C::scope(actor);
        if scope.contains('/') {
            return Err(DbError::Decode("scope contains '/'".into()));
        }
        let key = format!("{scope}/{key}");
        self.run(
            actor,
            cmd,
            Some(Idem { key: &key, fingerprint: C::fingerprint(cmd), encode: C::encode, decode: C::decode }),
        )
        .await
    }
}

#[cfg(test)]
mod lock_tests {
    use super::*;

    #[test]
    fn key_locks_stay_out_of_tenant_locks() {
        for t in [0u64, 1, 7, u64::MAX] {
            for k in [0u64, 1, Lock::key("article", b"a"), u64::MAX] {
                // Tenant locks are the (non-negative) tenant ids.
                assert!(key_lock(TenantId(t), k) < 0);
            }
        }
        assert_ne!(key_lock(TenantId(1), 5), key_lock(TenantId(2), 5));
        assert_ne!(key_lock(TenantId(1), 5), key_lock(TenantId(1), 6));
    }

    #[test]
    fn lock_keys_are_stable() {
        // Two servers must agree on a key, so it may not depend on the process.
        assert_eq!(Lock::key("article", b"hello"), 0xe58c_2868_5d42_b9e9);
        assert_ne!(Lock::key("article", b"x"), Lock::key("articlex", b""));
    }
}

#[cfg(test)]
mod test_env_tests {
    use super::test_env_of;

    #[test]
    fn a_missing_database_skips_unless_required() {
        assert_eq!(test_env_of("X", Some("u".into()), true), Some("u".into()));
        assert_eq!(test_env_of("X", None, false), None);
        assert!(std::panic::catch_unwind(|| test_env_of("X", None, true)).is_err());
    }
}

#[cfg(test)]
mod schema_tests {
    use super::*;

    #[test]
    fn with_schema_sets_the_search_path() {
        let url = "postgres://u@localhost/db";
        assert_eq!(with_schema(url, "board").unwrap(), "postgres://u@localhost/db?options=-c%20search_path%3Dboard");
        assert_eq!(with_schema("postgres://localhost/db?sslmode=disable", "app_2").unwrap(),
                   "postgres://localhost/db?sslmode=disable&options=-c%20search_path%3Dapp_2");
    }

    #[test]
    fn with_schema_refuses_names_postgres_would_fold() {
        // `search_path=Board` names schema `board`, but `install_schema` would
        // create `"Board"` and then fail with "no schema has been selected".
        for bad in ["Board", "APP", "myApp"] {
            assert!(with_schema("postgres://localhost/db", bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn with_schema_refuses_other_names() {
        for bad in ["a b", "a;b", "a-b", ""] {
            assert!(with_schema("postgres://localhost/db", bad).is_err(), "{bad:?}");
        }
    }
}
