//! JSON kernel routes on the h1 server, with what a server engine adds to a
//! device's routes (`h5i_app_embedded::kernel::Calls`): idempotency keys and
//! JSON error bodies.
//!
//! ```ignore
//! let k = JsonCalls::<Calc, CalcStore, App>::new();
//! let router = Router::new()
//!     .get(b"/healthz", healthz)
//!     .post(b"/rpc", k.rpc(|a: &App| &a.auth));
//! ```

use core::marker::PhantomData;

use h5i_app_core::auth::{Authenticator, Refusal};
use h5i_app_core::{Executor, HostKernel, Kernel, ReplyCodec};
use h5i_app_embedded::kernel::Device;
use h5i_app_embedded::{Handler, Request, Response};
use h5i_app_json::Value;

/// A kernel's JSON wire format (trusted, assumption A3). Replies and errors
/// are rendered through the verified writer (`h5i-app-json`).
pub trait Api<K: Kernel>: Send + Sync + 'static {
    /// A command from a `POST /rpc` body.
    fn decode_command(body: serde_json::Value) -> Result<K::Command, String>;
    fn encode_reply(reply: &K::Reply) -> Value;
    /// A refusal's status and body.
    fn encode_error(err: &K::Error) -> (u16, Value);
}

/// `{"error": <message>}`.
pub fn error_body(msg: &str) -> Value {
    Value::obj([("error", Value::str(msg))])
}

/// `body` rendered by the verified writer into `out`, as `application/json`;
/// an empty 500 if it does not fit.
pub fn json(out: &mut [u8], status: u16, body: &Value) -> Response {
    Response::json(out, status, &body.to_bytes())
}

/// A refusal: its status, `{"error": <reason>}` and its challenge.
pub fn refused(out: &mut [u8], r: &Refusal) -> Response {
    let resp = json(out, r.status, &error_body(r.reason));
    match r.challenge() {
        Some(c) => resp.header_copy(b"WWW-Authenticate", c),
        None => resp,
    }
}

/// A route's command decoder (trusted, A2): the command, or the status and
/// message to refuse with. The kernel's theorems hold for every command, so
/// a bad decoding can do no more than a client could ask for.
pub type Decode<K> = for<'a, 'r> fn(&'a Request<'r>) -> Result<<K as Kernel>::Command, (u16, String)>;

/// The body as JSON, decoded by `A::decode_command`: the decoder of
/// [`JsonCalls::rpc`].
pub fn rpc_command<K: Kernel, A: Api<K>>(req: &Request<'_>) -> Result<K::Command, (u16, String)> {
    let body: serde_json::Value = serde_json::from_slice(req.body).map_err(|e| (400, e.to_string()))?;
    A::decode_command(body).map_err(|m| (400, m))
}

type Marker<K, A, S> = PhantomData<fn() -> (K, A, S)>;

/// Builds JSON kernel routes for kernel `K`, wire format `A` and server
/// state `S`, whose engine is a server engine ([`Executor`]).
pub struct JsonCalls<K, A, S>(Marker<K, A, S>);

impl<K, A, S> JsonCalls<K, A, S>
where
    K: HostKernel,
    A: Api<K> + ReplyCodec<K>,
    S: Device<K, Engine: Executor<K>>,
{
    pub const fn new() -> Self {
        JsonCalls(PhantomData)
    }

    /// Authenticate with `auth(state)`, decode with `decode`, run the command
    /// (honoring `Idempotency-Key`) and render the result.
    pub fn call<Au: Authenticator<K::Principal>>(&self, auth: fn(&S) -> &Au, decode: Decode<K>) -> JsonCall<K, A, S, Au> {
        JsonCall { auth, decode, _m: PhantomData }
    }

    /// `POST /rpc`: a JSON command in the body ([`rpc_command`]).
    pub fn rpc<Au: Authenticator<K::Principal>>(&self, auth: fn(&S) -> &Au) -> JsonCall<K, A, S, Au> {
        self.call(auth, rpc_command::<K, A>)
    }
}

impl<K, A, S> Default for JsonCalls<K, A, S>
where
    K: HostKernel,
    A: Api<K> + ReplyCodec<K>,
    S: Device<K, Engine: Executor<K>>,
{
    fn default() -> Self {
        JsonCalls::new()
    }
}

/// A JSON kernel route; see [`JsonCalls::call`].
pub struct JsonCall<K: Kernel, A, S, Au> {
    auth: fn(&S) -> &Au,
    decode: Decode<K>,
    _m: PhantomData<fn() -> A>,
}

impl<K, A, S, Au> Handler<S> for JsonCall<K, A, S, Au>
where
    K: HostKernel,
    A: Api<K> + ReplyCodec<K>,
    S: Device<K, Engine: Executor<K>>,
    Au: Authenticator<K::Principal>,
{
    async fn call(&self, req: &Request<'_>, state: &S, out: &mut [u8]) -> Response {
        let actor = match (self.auth)(state).authenticate(req) {
            Ok(a) => a,
            Err(r) => return refused(out, &r),
        };
        let cmd = match (self.decode)(req) {
            Ok(c) => c,
            Err((status, m)) => return json(out, status, &error_body(&m)),
        };
        run::<K, A, S::Engine>(state.engine(), &actor, &cmd, req.header(b"idempotency-key"), out).await
    }
}

/// Run `cmd` on `engine` and render the outcome: the reply (200), the
/// kernel's refusal (`A::encode_error`), a reused idempotency key (422), or
/// an engine failure (503, logged).
pub async fn run<K, A, E>(engine: &E, actor: &K::Principal, cmd: &K::Command, key: Option<&[u8]>, out: &mut [u8]) -> Response
where
    K: HostKernel,
    A: Api<K> + ReplyCodec<K>,
    E: Executor<K>,
{
    let result = match key {
        Some(k) => match core::str::from_utf8(k) {
            Ok(k) => engine.execute_idempotent::<A>(actor, k, cmd).await,
            Err(_) => return json(out, 400, &error_body("idempotency key is not UTF-8")),
        },
        None => Executor::execute(engine, actor, cmd).await,
    };
    match result {
        Ok(Ok(r)) => json(out, 200, &A::encode_reply(&r)),
        Ok(Err(e)) => {
            let (status, body) = A::encode_error(&e);
            json(out, status, &body)
        }
        Err(ref e) if E::is_idempotency_conflict(e) => json(out, 422, &error_body("idempotency key reused")),
        Err(e) => {
            tracing::error!(error = %e, "request failed");
            json(out, 503, &error_body("unavailable"))
        }
    }
}
