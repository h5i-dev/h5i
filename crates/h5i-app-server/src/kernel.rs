//! Binding a verified kernel to the server, as `h5i-app-http` does for axum.
//!
//! A route runs a command through [`Calls::call`], which binds it to one
//! decoder: the router decides which decoder runs, so a path can only ever
//! produce the commands its own decoder produces. The kernel's theorems hold
//! for every command, so the trusted decoding can do no more than a client
//! could ask for. Routes run any [`Engine`] ([`Device::engine`]): a
//! [`DeviceEngine`] on a device (from `h5i-app-device`, re-exported here),
//! a `MemoryEngine` or the PostgreSQL engine on a server. `h5i-app-http`'s
//! JSON routes are [`Calls`] with a JSON [`Codec`].
//!
//! ```ignore
//! let k = Calls::<Thermostat, Wire, App>::new();
//! Router::new()
//!     .get(b"/state", k.call(open, |_| Ok(Command::Read)))
//!     .put(b"/mode", k.call(admin, decode_mode))
//! ```

use core::marker::PhantomData;

use h5i_app_core::{Engine, Executed, TransactionalKernel};

use crate::{Handler, Request, Response};

/// The device engines and what they are built from.
pub use h5i_app_device::engine::*;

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
pub trait Codec<K: TransactionalKernel> {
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
pub fn message<K: TransactionalKernel, C: Codec<K>>(status: u16, message: &str, out: &mut [u8]) -> Response {
    match C::encode_message(status, message, out).min(out.len()) {
        0 => Response::status(status),
        len => Response::new(status, C::CONTENT_TYPE, len),
    }
}

/// An authentication refusal as a response: its status, the codec's body for
/// its reason, and its challenge as `WWW-Authenticate`.
pub fn refused<K: TransactionalKernel, C: Codec<K>>(r: &Refusal, out: &mut [u8]) -> Response {
    let resp = message::<K, C>(r.status, r.reason, out);
    match r.challenge() {
        Some(c) => resp.header_copy(b"WWW-Authenticate", c),
        None => resp,
    }
}

/// What running a command came to, for [`render`].
pub enum Outcome<'a, K: TransactionalKernel> {
    Reply(&'a K::Reply),
    /// The kernel refused it.
    Refused(&'a K::Error),
    /// The idempotency key was used before for a different command.
    KeyReused,
    /// The engine could not run it.
    Unavailable(&'a dyn core::fmt::Debug),
}

impl<'a, K: TransactionalKernel> Outcome<'a, K> {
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
pub enum Answer<'a, K: TransactionalKernel> {
    /// 200 with the reply.
    Reply(&'a K::Reply),
    /// The kernel's refusal, with the codec's status.
    Refused(&'a K::Error),
    /// A refusal that is not the kernel's.
    Message(u16, &'static str),
}

impl<'a, K: TransactionalKernel> Outcome<'a, K> {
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
pub fn render<K: TransactionalKernel, C: Codec<K>>(outcome: Outcome<'_, K>, out: &mut [u8]) -> Response {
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
pub trait Device<K: TransactionalKernel> {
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
pub type Decode<K> = for<'a, 'r> fn(&'a Request<'r>) -> Result<<K as TransactionalKernel>::Command, Rejection>;

type Marker<K, C, S> = PhantomData<fn() -> (K, C, S)>;

/// Builds kernel routes for kernel `K`, codec `C` and server state `S`.
pub struct Calls<K, C, S>(Marker<K, C, S>);

impl<K: TransactionalKernel, C: Codec<K>, S: Device<K>> Calls<K, C, S> {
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

impl<K: TransactionalKernel, C: Codec<K>, S: Device<K>> Default for Calls<K, C, S> {
    fn default() -> Self {
        Calls::new()
    }
}

/// A kernel route; see [`Calls::call`].
pub struct Call<K: TransactionalKernel, C, S, A> {
    auth: fn(&S) -> &A,
    decode: Decode<K>,
    _k: PhantomData<fn() -> C>,
}

impl<K, C, S, A> Handler<S> for Call<K, C, S, A>
where
    K: TransactionalKernel,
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
    K: TransactionalKernel,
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
