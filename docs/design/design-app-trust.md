# What h5i-app proves, and what it assumes

Assumption IDs (A1 to A12) come from the ledger in
[design-app-roadmap.md](design-app-roadmap.md); code and other docs cite
them. The IDs and names are defined once, in
`crates/h5i-app-report/src/assumptions.rs`; its tests fail if the roadmap's
ledger or this page disagrees with it.

## Proven in Lean

Every theorem is about the Rust as Charon and Aeneas extract it: the
kernel's `transition` and `apply`, the token parser and encoder, the JSON
writer, and the storage path.

| Code | Proven | Where |
|---|---|---|
| `sql_writes`, generated table operations | store what `apply` computes | `Storage.lean`, `H5iAppLib.Store` |
| `h5i_app_sql::plan` | computes `planA` | `crates/h5i-app-sql/proofs` |
| `h5i_app_pgsql::valid`, `create`, `select`, `compile`, `render` | under `H5iAppLib.Pg`, a compiled statement does to the tenant's rows what `H5iAppLib.Sql.exec` says and touches no other tenant or table (`Pg.compile_sound`); a compiled `SELECT` returns the tenant's matching rows once each (`Pg.select_sound`); a quoted name reads back as itself (`Pg.lexName_quote`) | `crates/h5i-app-pgsql/proofs` |
| `H5iAppLib.Query` | the meaning of declarative reads, and slice lemmas for frame theorems | `crates/h5i-app-core/proofs/H5iAppLib/Query.lean` |
| generated `PgServed`, `pg_loaded_inv` | an invariant kept by accepted write sets holds in every state of a multi-tenant database and every snapshot loaded from it | `generated/Schema.lean` |
| `h5i_app_h1::parse_head`, `chunk_step`, `read_body`, `recv_step`, `carry`, `write_head`, `write_field` | `parse_head` computes `Spec.parseHead` and `chunk_step` `Spec.chunkStep` on every input (so neither panics); `read_body` returns `Spec.dechunk` of the body bytes received, with the message end and in-place payload proven (`read_body_chunked`); a decided `parse_head` result does not change with more input (`parseHead_prefix`); the receive loop over `recv_step` gives the same action and payload for every split of the same bytes into reads, and `carry` starts the next request with exactly the bytes after `used` (`drive_split`, `drive_at_once`, `drive_next`); `write_head` writes exactly `Spec.renderHead` (`write_head_spec`); `write_field` writes exactly `name: value` CRLF and only for a non-reserved token name and a value of field bytes without edge whitespace (`write_field_spec`); accepted heads are well formed (`accept_wellformed`); the result depends only on the first `max_head` bytes (`parse_head_reads`); every parser in the lenient family `Interp` agrees on head length and framing (`no_smuggling`, relative to that family; see [design-app-embedded.md](design-app-embedded.md)) | `crates/h5i-app-h1/proofs` |
| thermostat `transition`, `apply`, `read_only` | no panic for any command (a relay index ≥ 4 is refused, not indexed); heater interlock and setpoint range in every reachable state; `ReadOnly.Sound` | `examples/embedded/thermostat/proofs` |
| `h5i_app_std::authz::guard`, `guard_viewed` | for every kernel and policy: a committed command's writes are permitted, each in the state the writes before it leave; its disclosed rows are stored as disclosed and visible; read-only commands under `guard_viewed` are noninterfering with what the view hides, and `ReadOnly.Sound` | `crates/h5i-app-std/proofs/AuthzSpecs.lean`, `generated/Authz.lean` |
| framework-defined obligations | `H5iAppLib.Obligation`: each app's read-only, storage, panic-freedom and authorization theorems, where named or generated, have exactly the framework's statement for its extracted functions (`check` compares types); `TenantIsolation` is proven once from `Pg.compileAll_sound` and `Pg.select_sound` | `crates/h5i-app-core/proofs/H5iAppLib/Obligation.lean`, [design-app-authz.md](design-app-authz.md#obligations) |
| `schema!` `policy` blocks | the extracted `policy::permits`, `visible` and `stored` compute `PolicySpec`, which is rendered from the block, not from the generated Rust | `generated/Schema.lean` (`examples/app/notes`) |
| `tenant-of-token` (opt-in, `[obligations] principal`) | `TenantOfToken`: the kernel's `tenant_of` (the tenant `authz_kernel!` gives the engine) of what the principal function returns is the token's tenant, for every tenant and user. Whether the server gives `HmacAuth::new` that function is a source check (`linked`, by `syn`), not a proof | `H5iAppLib.Obligation`, `examples/app/notes/proofs/Tenant.lean`, [design-app-authz.md](design-app-authz.md#the-tenant-of-a-token) |

Each server app with hand-written proofs applies `pg_loaded_inv` to its
extracted `transition`, `sql_writes` and `decode` as `db_inv`: for the
server's schema and any tenant, every database reached by loading with the
compiled `SELECT`s, running a successful `transition` and storing its
compiled writes, among other tenants' compiled statements, holds a state
satisfying `Inv`, and every later load decodes to a snapshot satisfying
`Inv`. An `[authz]` app instead gets `Committed.pg_stored` generated, with no
invariant beyond it; its store is generated by `schema!`, and that the
server runs it is trusted ([design-app-authz.md](design-app-authz.md)).

### Declarative reads: tested, not proven

`h5i_app_pgsql::compile_read` is not extracted. It is checked against
`h5i_app_sql::eval`, a reference evaluator that follows the Lean
definitions: 3,200 random reads on PostgreSQL (`crates/h5i-app-pg/src/reads_test.rs`:
nested `IN`, windows both ways, `NULL`s, a second tenant's rows), and 200
evaluator answers checked as `#guard`s in the Lean build
(`crates/h5i-app-sql/tests/query_cases.rs`). `compile_read` rejects `IN` on
a nullable column and windows over text or bytes keys (collation-dependent
order). Trusted: PostgreSQL evaluates `SELECT`, `IN`, scalar subqueries and
`ORDER BY ... LIMIT ... OFFSET` as documented, and the tests' coverage.

The opt-in `ReadSqlMode::ScalarWhenUnique` (set on the pool before serving)
replaces `IN` by scalar `=` when the subquery fixes the whole primary key.
An empty lookup gives SQL UNKNOWN, which selects the same rows as FALSE only
because the language has no negation; adding negation needs this reviewed
again. It is tested by 120 more PostgreSQL cases per mode and adds no formal
guarantee.

## Enforced by structure

| Property | How |
|---|---|
| Handlers go through the kernel (A8) | App code gets `H5iApp::respond` / `Engine::execute`, never a DB handle. A `Store` gets an opaque `h5i_app_pg::Tx` with only `load_table`, `load_read`, `count_read` and `store_writes`. `cargo deny check bans` rejects database crates outside `h5i-app-pg`. `h5i_app_pg::lockdown` gives the tables to a NOLOGIN owner and row access only to the engine's role. Not confined: `H5iApp::engine()` executes as any principal, and `Engine::snapshot`/`snapshot_for` and `Engine::migrate` act outside commands (`h5i app lint` flags the first two for `[authz]` apps). A superuser bypasses all of this. |
| Tenant isolation | Every compiled statement filters on or writes its tenant, `tenant_id` is in every primary key, and `Pg.compile_sound` proves other tenants' rows stay as they were; `H5iAppLib.Obligation.TenantIsolation` states it, with reads, for each app's schema. The engine and each `Store` must pass `K::tenant(actor)` consistently. |
| Every column is persisted | `table!` must list every field to compile. |
| Running code is the extracted code (A9) | CI re-extracts every kernel and extracted crate with pinned tools and fails on a diff. |
| Embedded memory per connection, no heap | `h5i-app-h1` and `h5i-app-server` are `no_std` without `alloc`; buffers are the caller's fixed arrays; the thermostat firmware's link fails if statics plus a 16 KiB stack exceed RAM (`firmware/size.x`). Not a Lean theorem. |

## Assumed

| ID | Assumption | Mitigation |
|---|---|---|
| A1 | The `Authenticator` returns the principal that sent the request. | An accepted token's signed payload is proven to be exactly `enc(tenant, user, exp)`. HMAC-SHA256 from libcrux 0.0.8 (HACL*-verified, pre-1.0). Trusted: the key and its storage, the expiry clock, `ct_eq`. Which tenant the principal is in is the principal function's and the kernel's tenant's doing, reviewed, unless `tenant-of-token` is proven and the server linked (`h5i app report` says which). |
| A2 | The JSON codec decodes the command the client meant. | Theorems cover every command, so this affects correctness, not security. `deny_unknown_fields`; tagged enum. |
| A3 | Reply rendering shows the kernel's reply. | Bytes come from the proven `h5i-app-json` writer. Trusted: the app's reply-to-`Value` mapping and `Value` flattening (tested against serde_json). On devices, strings, keys and numbers come from the proven `h5i_app_json::slice` writer; `json::Writer`'s commas are trusted (tested against the `Vec` writer). |
| A4 | PostgreSQL runs the rendered subset (`CREATE TABLE IF NOT EXISTS`, `INSERT ... ON CONFLICT`, `DELETE ... WHERE`, `SELECT ... WHERE`) as `H5iAppLib.Pg` says: `=` only for equal non-`NULL` values, `IS NOT DISTINCT FROM` also for `NULL`, a statement fails or has the modeled effect, text compares byte by byte, the driver converts `Val` losslessly, and existing tables came from the same schema. `schema_spec()` describes the tables correctly. | The path up to the model is proven. Each server's `tests/postgres.rs` runs against PostgreSQL. Every compile checks `h5i_app_pgsql::valid`; `schema_is_valid` checks numbering and key lengths. |
| A5 | SERIALIZABLE commits equal some serial order. | Documented PostgreSQL guarantee. Theorems over `H5iAppLib.Run` cover concurrency only through this. |
| A6 | The engine meets its contract: `crates/h5i-app-pg` the contract below; `MemoryEngine` and `DeviceEngine` the [in-memory contract](#in-memory-and-device-engine-contract-a6). `h5i app report` lists, per route, which engines its server runs (`engines:`). | App code cannot reach its pool or transaction. Each bullet of the contract has a test against PostgreSQL with injected faults (killed backends, lost COMMITs, forced serialization failures and deadlocks, cancelled requests, 64 concurrent clients, a server restart); CI fails a run that skips them. [What is tested](#how-the-contract-is-tested) lists them and what is not. |
| A7 | Charon, Aeneas and Lean translate faithfully and check soundly. | Axiom gate; Rust-vs-Lean differential test. |
| A8 | The engine role is not a superuser and no other service has its credentials. On a device or in memory: no code but the engine writes its snapshot. | h5i-app cannot stop a superuser. The device engine's snapshot is private; `read` and `changed_with` give shared references only. |
| A12 | A device `Store` loads the snapshot and reply table it last saved (one record), and `save` returns `Ok` only once they would survive a reset. | `FlashStore`'s power-cut tests (a cut at every write step loads the old or the new record, never a mix); `NoStore` keeps nothing. Cited only by routes on a `DeviceEngine`. |
| A11 | For `[authz]` apps, the reviewed surface (`Policy`, `View`, `Disclose`, the `authz_kernel!` call and its tenant unless `tenant-of-token` is proven and linked, the `h5i-app-*` dependencies, the engine line) is what the author meant, and the author does not deceive their reviewer. `Disclose` lists every row a reply carries; `View` hides what `visible` hides; a write command's handler does not copy hidden rows into its writes or derived reply values; replayed idempotent replies were shown to the same user before. | The surface is Rust extracted with the kernel, with no generator between it and the theorem. Read-only commands under `guard_viewed` do not rely on `Disclose`. |
| | Shell inputs in the principal are true: slugs (Wastebin), GitHub teams and download counts (crates.io), password checks (Atuin, Wastebin, Conduit), time in Conduit's commands. | Theorems hold for every value; each app's README lists them. |
| | The clock (`Clock::System`, or `Clock::Database` via `transaction_timestamp()`) is right; `HmacAuth` expiry uses the system clock. | A wrong time only leads to decisions on that time. `H5iAppLib.ReachableT` proofs hold for database runs only under `monotonic`. |
| | axum, hyper and tokio deliver requests and responses intact. | Widely used. |
| | On devices: the `h5i-app-server` shell and the `h5i-app-device` engines (`DeviceEngine`'s snapshot slots and reader pins, `SharedKernel`; in the receive loop only `io.read` into `rx[filled..]` and `filled += n`; the request and response timeouts; routing, handlers, `Request` views, the loop around `write_field`, kernel binding, per-route command decoding, `form` and `json::Object` reading, `HmacAuth`, `FlashStore` and its snapshot codec, UART framing in `link`) is trusted, as are the thermostat's sensor conversion and pin mapping; embassy, the HAL, `embedded-io`, `critical-section`, RustCrypto's `hmac`/`sha2` and Renode's models are assumed. | Shell tests, smuggling corpus, proptest, `httparse` differential, serde_json agreement, flash power-cut tests, Renode smoke test. |
| | A shared UART: connection boundaries come from `uart-gateway.py` and the device's `link` framing (one gateway connection's bytes never join another's request; each holds the line for at most 5 s; no client receives another's response). Structural and tested, not proven. The line authenticates nobody: a direct writer to the UART (or Renode's UART socket) can forge markers. | Host tests on a mock line (`h5i-app-server` `tests::uart`), Renode smoke (hijack, silent client, stale responses). |

## Deployment

1. As admin: `CREATE ROLE app_engine LOGIN PASSWORD '...'` (not a superuser, not the table owner).
2. As admin: `Engine::install_schema`, then `h5i_app_pg::lockdown::<App, Store>(admin_url, "h5i_owner", "app_engine")`. Idempotent; rerun after adding tables. With `with_schema`, use the schema in both URLs.
3. Run the server with `DATABASE_URL` for `app_engine`. Other roles get `permission denied` (`tests/lockdown.rs`).

## In-memory and device engine contract (A6)

`MemoryEngine` (tests, a server without a database) and `DeviceEngine` (a
microcontroller) run each command as `H5iAppLib.Run` does, one at a time:

- A write holds the engine's lock from `transition` until the result is
  published: `transition` and `apply` run on the committed snapshot, the
  result is saved (device: `Store::save`) and only then published. A failed
  save publishes nothing, as a refusal does. `H5iAppLib.Device` models the
  device engine's steps and proves every committed snapshot reachable by a
  `Run` of the kernel.
- A `read_only` command runs on the committed snapshot without the write
  lock, sound by `H5iAppLib.ReadOnly.Sound`.
- An idempotency key runs its command at most once while remembered:
  `MemoryEngine` keeps replies with the codec given to `keeping_replies`
  until the process exits; a `DeviceEngine` with a `ReplyTable` keeps the
  last `N` keyed commands, saved with the snapshot (`N` later keys forget
  one; a reset does not, and a write whose save fails or is dropped keeps
  nothing). A
  key is scoped to its principal and bound to its command; another command
  under it is refused (422). An engine that keeps no replies refuses keys
  (400) rather than ignore them. Tested in `h5i-app-core` and
  `h5i-app-device` (`idempotency_keys_on_a_device`, `a_dropped_save_keeps_no_reply`).
- Time: a stamped `now` is never before the last commit's.

## Trusted engine contract (A6)

- One attempt loads one tenant, calls `transition`, writes and commits in one SERIALIZABLE transaction. Prepared-statement caching and pipelined reads change neither the text, the parameters nor the snapshot.
- Each retry opens a new transaction, reloads, reads a new time and reruns `transition`.
- A refused transition rolls back and writes no app or framework rows.
- App writes, the idempotency reply, `h5i_clock` and outbox rows commit in the same transaction.
- Keys are stored per `(tenant, ReplyCodec::scope(actor), key)`; reuse with another fingerprint is rejected.
- A connection lost before COMMIT aborts or retries from BEGIN. If lost during COMMIT, a keyed request retries; an unkeyed one returns `DbError::CommitUnknown`, and the caller must assume neither outcome. An unkeyed request whose connection dropped just before COMMIT, so that only COMMIT notices, also returns `CommitUnknown` (it did not commit). A keyed request that runs out of attempts after an unknown COMMIT returns `RetriesExhausted` although it may have committed; resending the key returns the stored reply.
- Advisory locks (`Store::lock_for`) are taken before BEGIN in one global order and released before the connection returns to the pool. If the request is cancelled (its future dropped) or the release fails, the connection stays counted against the pool while a cleanup task cancels any statement still running on it (over TLS if the pool uses TLS), rolls back and releases every advisory lock, and only then returns it; this applies to row-lock waits and to the read-only path too. A connection the cleanup cannot reset within 30 s is detached, at most 2 per pool at a time, so cancellations cannot hold more server backends than the pool's size plus 2. `EngineConfig::lock_timeout` (off by default) bounds a write's lock waits: one that exceeds it fails with 55P03 before COMMIT. No proof depends on the locks.
- A `TransactionalKernel::read_only` command runs in one `SERIALIZABLE READ ONLY DEFERRABLE` transaction, without locks or an idempotency key (a keyed request takes the write path), retried only on connection loss. A non-empty write set fails the request instead of being dropped.
- Outbox deliveries may repeat, keep a stable key, and go only through the destination registry.

Also trusted: the `ReplyCodec` fingerprint and scope, the clock source, the
registry, PostgreSQL's cancel requests, and the code implementing the contract. If all
this holds, each tenant's committed state comes from a serial sequence of
successful transitions, so `db_inv` applies to it and every later load.

A read-only kernel proves `H5iAppLib.ReadOnly.Sound` for its extracted
`read_only` (`h5i app lint` fails a server that overrides `read_only`
without it; `guard_viewed` provides it as `<fn>.read_only_sound`). Because
such a request writes nothing and PostgreSQL's deferrable read-only snapshot
shows a prefix of the serial order, the reply is `transition` of a reachable
state. Trusted: the safe-snapshot guarantee, and that `TransactionalKernel::read_only`
delegates to the proven function (the lint checks a proof exists, not the
delegation).

### How the contract is tested

`crates/h5i-app-pg/tests/faults.rs` runs a small kernel through the engine
against PostgreSQL. Its store calls a per-tenant hook at fixed points of an
attempt (in `load`, before and after the writes, after the outbox rows), so a
test can terminate the attempt's backend (`pg_terminate_backend`), fail the
call, block it or race an outside transaction there. A TCP proxy in the test
loses a COMMIT either before forwarding it or after the server answered it.
The only engine change for this is `Tx::info`, behind the `testing` feature.
`H5I_APP_TEST_ADMIN_URL` (a superuser) is needed besides
`H5I_APP_TEST_DATABASE_URL`. A database test skips when its variables are
unset, except with `H5I_APP_TEST_REQUIRE_DB` set: then it fails
(`h5i_app_pg::test_env`). CI and `scripts/app/ci-rust-tests.sh` set it, so
a run without the database fails instead of passing every test (libtest
hides what passing tests print, so a printed skip alone goes unseen).

| Contract bullet | Tests |
|---|---|
| One attempt, one SERIALIZABLE transaction; a retry is a new transaction, reloads, reads a new time and reruns `transition` | `serialization_failures_retry_in_a_new_transaction` (two forced 40001s: three transactions with distinct virtual xids, each reload sees the outside commit, times increase), `serialization_failures_exhaust_after_max_attempts`, `deadlocks_are_retried` (a real 40P01 between the advisory lock and a row lock), `monotonic_time_never_goes_back` |
| A refusal writes no app or framework row | `idempotency_keys_replay_and_conflict` |
| App writes, reply, `h5i_clock` and outbox rows commit together | `framework_rows_commit_with_the_app_writes` (COMMIT lost before: none of the four; after: all four), `outbox_is_atomic_and_redelivers_with_one_key` |
| Keys per `(tenant, scope, key)`; another fingerprint is rejected | `idempotency_keys_replay_and_conflict`, `concurrent_requests_with_one_key_run_once` (32 clients, with and without locks: one write, 31 replays, one reply) |
| Connection lost before or during COMMIT | `killed_before_commit_retries_once` (killed at each hook point, keyed and unkeyed: one effect, new connection), `lost_commit_with_key_runs_once`, `lost_commit_without_key_is_unknown` (`CommitUnknown`, not retried; one case committed, one did not) |
| Advisory locks before BEGIN, one order, released | `advisory_locks_are_released` (after a failed attempt and a killed connection, `pg_locks` shows none and another pool gets the tenant at once; a queued request waits in `pg_advisory_lock` before its snapshot and commits without a retry), `cancelled_requests_leave_no_write_and_no_lock` |
| Read-only commands | `read_only_path` (READ ONLY DEFERRABLE, no advisory lock, retried once after a kill, not retried otherwise, a non-empty write set fails with 25006, a keyed read takes the write path) |
| Outbox deliveries repeat with a stable key, only through the registry | `outbox_is_atomic_and_redelivers_with_one_key` (a failed delivery and a dispatcher that dies holding its lease are redelivered with the same key; an unknown destination is marked dead) |
| Commits equal a serial order (with A5) | `concurrent_moves_are_serial` (64 clients, 512 moves on 4 cells, with and without advisory locks: total conserved, one commit per successful reply, a serial order of exactly those commands through `transition` reproduces every reply and write set and ends in the stored state) and the same for the ledger example (`examples/app/ledger/server/tests/concurrency.rs`: `Spec.Inv` holds afterwards) |
| Cancellation | `cancelled_requests_leave_no_write_and_no_lock` (dropped after its writes, keyed and unkeyed, and while waiting for the tenant lock), `cancelled_waiters_stay_within_the_pool` (40 requests cancelled while waiting for the tenant's advisory lock or, without advisory locks, its row lock: the engine's backends stay within its pools, another client still connects, every connection is cleaned and none detached), `tls_test::cancelled_waiter_is_cleaned_over_tls`, `lock_timeout_bounds_lock_waits` |

`tests/restart.rs` restarts the server (`H5I_APP_TEST_RESTART_CMD`) while
32 clients write, half with keys: every keyed request, resent after an error,
takes effect exactly once; every unkeyed success once, an unknown commit at
most once, any other error not at all; the same engine serves again without
a process restart. It restarts the database, so it is `#[ignore]`d and run
alone: in CI by `scripts/app/ci-restart-test.sh`, which restarts the service
container (`docker restart`).

`cancelled_requests_leave_no_write_and_no_lock` found a bug, now fixed: a
request dropped between taking its advisory locks and releasing them returned
its connection to the pool still holding them, so every other server blocked
on that tenant until the same pooled connection ran another locked request.
The first fix closed such connections instead; a review found that a
connection detached while its statement still waited on the server kept its
backend open outside the pool's count, so each cancelled waiter cost one
backend until `max_connections` ran out for every client of the server
(`cancelled_waiters_stay_within_the_pool`: 41 backends for pools of 2 + 1).
The cleanup task above replaced it.

Not tested: the cleanup's fallbacks (detaching after 30 s, the limit of 2,
and a drop without a tokio runtime); `Clock::Database` and `monotonic` under concurrency or faults;
`Engine::migrate` under faults; TLS connections under faults other than a
cancelled waiter; a crash of the
server or of the host (`docker restart` shuts PostgreSQL down cleanly);
network partitions and delays short of a closed connection; a server that
stays down longer than a restart; overflowing SERIALIZABLE's conflict pool, which needs
`max_connections ≥ 200` (`ssi_test.rs`, ignored); that a deferrable
read-only transaction never fails to serialize.

### Per-route guarantee report

`h5i app report` (`--json` for the versioned form, schema
`h5i_app_report::guarantees`) lists, for each project and each HTTP route:
the kernel commands the route may build and whether each runs on the
read-only path, whether the handler takes an `Actor`, the theorems that
cover it with their Lean file, the assumption IDs it rests on, and what
nothing verifies. Everything comes from the syntax trees of the server and
kernel crates, `h5i-app.toml` and `.h5i/app/runs`: a theorem is reported
`passed` only when the latest recorded `h5i app check` run passed and gated
it, and `passed_on_other_inputs` when the sources changed since.

The report proves nothing. It reads routes registered with
`.route("<literal>", get(handler)…)` and `rpc_router`; a `nest`, fallback or
non-literal path is listed as an error and its routes are missing. "Takes an
`Actor`" means a parameter's type names `Actor`, as in `h5i app lint`. A
route's commands are the `Command::…` paths in its handler, or every variant
for `/rpc`, whose decoder is trusted (A2). The read-only path is read off a
`read_only` written as a `match` or `matches!`; any other shape is reported
as unknown. That a theorem covers a route means the theorem is about every
command (or every read-only one) of the kernel the route runs; that the
route runs that kernel is A8, checked by `lint` and `cargo deny`, not by the
report.

## Not covered

- Refusals are not stored under idempotency keys; a retried refusal runs again on the new state.
- Migrations are checked, not proven, and do not establish reachability: `Engine::migrate` commits only if every tenant passes the proven-exact checker. Cost grows with data.
- Effects arrive at least once; receivers dedupe by delivery key. The dispatcher, its registry and `Deliver` are trusted; endpoint address checks belong there.
- The RAM executor and the CUDA experiment add no kernel theorem; their trusted parts are in [design-app-executors.md](design-app-executors.md). Lean says nothing about GPU execution.
