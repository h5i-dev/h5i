//! JSON kernel routes on the h1 server. They are the device's routes
//! (`h5i_app_server::kernel::Calls`) with a JSON [`Codec`]: one
//! implementation of authenticate → decode → execute (once per
//! `Idempotency-Key`) → answer, on a microcontroller and on a server, over
//! any [`Engine`](h5i_app_core::Engine).
//!
//! ```ignore
//! let k = JsonCalls::<Calc, CalcStore, App>::new();
//! let router = Router::new()
//!     .get(b"/healthz", healthz)
//!     .post(b"/rpc", k.rpc(|a: &App| &a.auth));
//! ```

use core::marker::PhantomData;

use h5i_app_core::TransactionalKernel;
use h5i_app_core::auth::{Authenticator, Refusal};
use h5i_app_server::kernel::{Call, Calls, Codec, Device, Rejection};
use h5i_app_server::{Request, Response};
use h5i_app_json::Value;

/// A kernel's JSON wire format (trusted, assumption A3). Replies and errors
/// are rendered through the verified writer (`h5i-app-json`).
pub trait Api<K: TransactionalKernel>: 'static {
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

/// `A` as the route [`Codec`]: replies and refusals by `A`, every other
/// refusal as `{"error": <message>}`, engine failures logged.
pub struct JsonCodec<A>(PhantomData<fn() -> A>);

fn copy(out: &mut [u8], body: &Value) -> Option<usize> {
    let bytes = body.to_bytes();
    let dst = out.get_mut(..bytes.len())?;
    dst.copy_from_slice(&bytes);
    Some(bytes.len())
}

impl<K: TransactionalKernel, A: Api<K>> Codec<K> for JsonCodec<A> {
    fn encode_reply(reply: &K::Reply, out: &mut [u8]) -> Option<usize> {
        copy(out, &A::encode_reply(reply))
    }
    fn encode_error(err: &K::Error, out: &mut [u8]) -> (u16, usize) {
        let (status, body) = A::encode_error(err);
        match copy(out, &body) {
            Some(len) => (status, len),
            None => (500, 0),
        }
    }
    fn encode_message(_: u16, message: &str, out: &mut [u8]) -> usize {
        copy(out, &error_body(message)).unwrap_or(0)
    }
    fn engine_failed(error: &dyn core::fmt::Debug) {
        tracing::error!(error = ?error, "request failed");
    }
}

/// A route's command decoder (trusted, A2): the command, or the status and
/// message to refuse with. The kernel's theorems hold for every command, so
/// a bad decoding can do no more than a client could ask for.
pub use h5i_app_server::kernel::Decode;

/// The body as JSON, decoded by `A::decode_command`: the decoder of
/// [`JsonCalls::rpc`].
pub fn rpc_command<K: TransactionalKernel, A: Api<K>>(req: &Request<'_>) -> Result<K::Command, Rejection> {
    let body: serde_json::Value = serde_json::from_slice(req.body).map_err(|e| Rejection::new(400, &e.to_string()))?;
    A::decode_command(body).map_err(|m| Rejection::new(400, &m))
}

/// JSON kernel routes for kernel `K`, wire format `A` and server state `S`:
/// [`Calls`] with [`JsonCodec`], plus [`JsonCalls::rpc`].
pub struct JsonCalls<K, A, S>(Marker<K, A, S>);

type Marker<K, A, S> = PhantomData<fn() -> (K, A, S)>;

/// A JSON kernel route.
pub type JsonCall<K, A, S, Au> = Call<K, JsonCodec<A>, S, Au>;

impl<K: TransactionalKernel, A: Api<K>, S: Device<K>> JsonCalls<K, A, S> {
    pub const fn new() -> Self {
        JsonCalls(PhantomData)
    }

    /// Authenticate with `auth(state)`, decode with `decode`, run the command
    /// (honoring `Idempotency-Key`) and render the result.
    pub fn call<Au: Authenticator<K::Principal>>(&self, auth: fn(&S) -> &Au, decode: Decode<K>) -> JsonCall<K, A, S, Au> {
        Calls::<K, JsonCodec<A>, S>::new().call(auth, decode)
    }

    /// `POST /rpc`: a JSON command in the body ([`rpc_command`]).
    pub fn rpc<Au: Authenticator<K::Principal>>(&self, auth: fn(&S) -> &Au) -> JsonCall<K, A, S, Au> {
        self.call(auth, rpc_command::<K, A>)
    }
}

impl<K: TransactionalKernel, A: Api<K>, S: Device<K>> Default for JsonCalls<K, A, S> {
    fn default() -> Self {
        JsonCalls::new()
    }
}
