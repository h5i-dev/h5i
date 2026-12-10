//! The axum adapter (feature `axum`): the same kernels, authenticators and
//! wire formats ([`Api`]) on axum and hyper instead of the h1 server.
//!
//! A handler takes an authenticated [`Actor`], builds a kernel command, and
//! calls [`H5iApp::respond`]. For plain JSON commands, merge [`rpc_router`].
//! HTTP parsing is hyper's here, not the verified h1 parser: what is proven
//! about the HTTP layer holds on the h1 server only.
//!
//! ```ignore
//! async fn approve(State(app): State<App>, actor: Actor<DocsApp>, Path(doc): Path<u64>, h: HeaderMap) -> Response {
//!     app.respond(&actor, Command::Approve { doc }, &h).await
//! }
//!
//! let router = Router::new()
//!     .route("/documents/{id}/approve", post(approve))
//!     .with_state(app.clone())
//!     .merge(rpc_router(app));
//! ```

use std::sync::Arc;

use axum::extract::{FromRef, FromRequestParts, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use h5i_app_core::auth::{Authenticator, Credentials, Refusal};
use h5i_app_core::{HostEngine, HostKernel, ReplyCodec};
use h5i_app_json::Value;
use h5i_app_pg::{Engine, PgKernel, Store};
use tokio_util::task::LocalPoolHandle;

use h5i_app_server::kernel::{Answer, NO_KEYS, Outcome, idempotency_key};

use crate::json::{Api, JsonCodec, error_body};

/// A request's head as [`Credentials`]. axum extracts before the body is
/// read, so the body is empty.
struct Head<'a> {
    method: &'a [u8],
    target: &'a [u8],
    headers: &'a HeaderMap,
}

impl Credentials for Head<'_> {
    fn header(&self, name: &[u8]) -> Option<&[u8]> {
        let name = HeaderName::from_bytes(name).ok()?;
        self.headers.get(name).map(HeaderValue::as_bytes)
    }
    fn method(&self) -> &[u8] {
        self.method
    }
    fn target(&self) -> &[u8] {
        self.target
    }
    fn body(&self) -> &[u8] {
        b""
    }
}

/// Shared authenticator, extracted from your axum state via `FromRef`.
pub struct Auth<K: HostKernel>(pub Arc<dyn Authenticator<K::Principal> + Send + Sync>);

impl<K: HostKernel> Clone for Auth<K> {
    fn clone(&self) -> Self {
        Auth(self.0.clone())
    }
}

/// The authenticated caller, an axum extractor. The principal is private, so
/// the only way to get one is the extractor, which runs the [`Authenticator`].
pub struct Actor<K: HostKernel>(K::Principal);

impl<K: HostKernel> Actor<K> {
    pub fn principal(&self) -> &K::Principal {
        &self.0
    }

    /// Wrap a principal without the extractor. The name is greppable; use it
    /// only when the server authenticates its own way.
    pub fn assume_authenticated(principal: K::Principal) -> Self {
        Actor(principal)
    }
}

impl<K: HostKernel, St: Send + Sync> FromRequestParts<St> for Actor<K>
where
    Auth<K>: FromRef<St>,
{
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, state: &St) -> Result<Self, Self::Rejection> {
        let auth = Auth::<K>::from_ref(state);
        let target = parts.uri.path_and_query().map(|p| p.as_str()).unwrap_or("/");
        let head = Head { method: parts.method.as_str().as_bytes(), target: target.as_bytes(), headers: &parts.headers };
        auth.0.authenticate(&head).map(Actor).map_err(|r| refused(&r))
    }
}

/// A refusal: its status, `{"error": <reason>}` and its challenge.
pub fn refused(r: &Refusal) -> Response {
    let mut resp = reply(r.status, error_body(r.reason));
    if let Some(v) = r.challenge().and_then(|c| HeaderValue::from_bytes(c).ok()) {
        resp.headers_mut().insert(header::WWW_AUTHENTICATE, v);
    }
    resp
}

/// Engine handle for handlers: every route that goes through it goes through
/// the kernel. `engine()` hands out the engine itself, which executes as any
/// principal; routes should act with the request's `Actor` via `respond`.
///
/// Engines' futures need not be `Send` (the same [`h5i_app_core::Engine`]
/// runs on a device), and axum's handlers must be: commands run on a pool of
/// threads each running its futures in place, one per core.
/// `S` is the wire format ([`Api`], [`ReplyCodec`]): on PostgreSQL, the store.
pub struct H5iApp<K: HostKernel, S, E = Engine<K, S>> {
    engine: Arc<E>,
    pool: LocalPoolHandle,
    marker: std::marker::PhantomData<S>,
    auth: Auth<K>,
}

impl<K: HostKernel, S, E: HostEngine<K>> Clone for H5iApp<K, S, E> {
    fn clone(&self) -> Self {
        H5iApp { engine: self.engine.clone(), pool: self.pool.clone(), auth: self.auth.clone(), marker: std::marker::PhantomData }
    }
}

impl<K: HostKernel, S, E: HostEngine<K>> FromRef<H5iApp<K, S, E>> for Auth<K> {
    fn from_ref(i: &H5iApp<K, S, E>) -> Self {
        i.auth.clone()
    }
}

impl<K: PgKernel, S: Store<K> + ReplyCodec<K>> H5iApp<K, S> {
    /// The PostgreSQL engine, inferring the store from it.
    pub fn new(engine: Arc<Engine<K, S>>, auth: impl Authenticator<K::Principal> + Send + Sync + 'static) -> Self {
        Self::with_engine(engine, auth)
    }
}

impl<K: HostKernel, S, E: HostEngine<K>> H5iApp<K, S, E> {
    /// Any other server engine.
    pub fn with_engine(engine: Arc<E>, auth: impl Authenticator<K::Principal> + Send + Sync + 'static) -> Self {
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
        H5iApp { engine, pool: LocalPoolHandle::new(threads), auth: Auth(Arc::new(auth)), marker: std::marker::PhantomData }
    }

    pub fn engine(&self) -> &E {
        &self.engine
    }

    /// Run `cmd` and render the result. Honors the `Idempotency-Key` header.
    pub async fn respond(&self, actor: &Actor<K>, cmd: K::Command, headers: &HeaderMap) -> Response
    where
        S: Api<K>,
    {
        match self.run(actor, cmd, headers).await {
            Ok(r) => reply(200, S::encode_reply(&r)),
            Err(res) => res,
        }
    }

    /// Like [`respond`](Self::respond), but returns a successful reply
    /// unrendered (e.g. to set a cookie). Errors come back rendered.
    // The error is an axum `Response`, which handlers return as is; boxing it
    // would make every caller unbox it.
    #[allow(clippy::result_large_err)]
    pub async fn run(&self, actor: &Actor<K>, cmd: K::Command, headers: &HeaderMap) -> Result<K::Reply, Response>
    where
        S: Api<K>,
    {
        // The same key handling and answers as the h1 routes
        // (`h5i_app_server::kernel::respond`).
        let key = match idempotency_key(headers.get("idempotency-key").map(|v| v.as_bytes())) {
            Ok(k) => k,
            Err(r) => return Err(reply(r.status, error_body(r.message()))),
        };
        let (engine, principal, key) = (self.engine.clone(), actor.principal().clone(), key.map(str::to_owned));
        let ran = self
            .pool
            .spawn_pinned(move || async move {
                match key {
                    Some(k) => engine.execute_keyed(&principal, &k, &cmd).await,
                    None => Some(engine.execute(&principal, &cmd).await),
                }
            })
            .await;
        let result = match ran {
            Ok(Some(Ok(Ok(r)))) => return Ok(r),
            Ok(Some(other)) => other,
            Ok(None) => return Err(reply(NO_KEYS.0, error_body(NO_KEYS.1))),
            Err(e) => {
                tracing::error!(error = %e, "request task failed");
                return Err(reply(503, error_body("unavailable")));
            }
        };
        Err(match Outcome::of(&result, E::is_idempotency_conflict).answer::<JsonCodec<S>>() {
            Answer::Reply(r) => reply(200, S::encode_reply(r)),
            Answer::Refused(e) => {
                let (status, body) = S::encode_error(e);
                reply(status, body)
            }
            Answer::Message(status, m) => reply(status, error_body(m)),
        })
    }
}

/// Ready-made `POST /rpc` taking a JSON command. Merge or nest it into your router.
pub fn engine_rpc_router<K, S, E>(app: H5iApp<K, S, E>) -> Router
where
    K: HostKernel,
    E: HostEngine<K>,
    S: Api<K> + Send + Sync + 'static,
{
    Router::new().route("/rpc", post(rpc::<K, S, E>)).with_state(app)
}

async fn rpc<K, S, E>(
    State(app): State<H5iApp<K, S, E>>,
    actor: Actor<K>,
    headers: HeaderMap,
    body: Json<serde_json::Value>,
) -> Response
where
    K: HostKernel,
    E: HostEngine<K>,
    S: Api<K> + Send + Sync + 'static,
{
    match S::decode_command(body.0) {
        Ok(cmd) => app.respond(&actor, cmd, &headers).await,
        Err(m) => reply(400, error_body(&m)),
    }
}

/// Every response body goes through the verified writer (`h5i-app-json`).
pub fn reply(status: u16, body: Value) -> Response {
    let status = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    (status, [(header::CONTENT_TYPE, "application/json")], body.to_bytes()).into_response()
}

/// PostgreSQL router, preserving the original two generic parameters.
pub fn rpc_router<K: PgKernel, S: Store<K> + ReplyCodec<K> + Api<K>>(app: H5iApp<K, S>) -> Router {
    engine_rpc_router(app)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Typechecked without a database: `new` infers the store from the engine.
    #[allow(dead_code)]
    fn constructor_infers_store<K: PgKernel, S: Store<K> + ReplyCodec<K>>(engine: Arc<Engine<K, S>>, auth: crate::HmacAuth<K::Principal>)
    where
        K::Principal: Clone,
    {
        let app = H5iApp::new(engine, auth);
        let _: &Engine<K, S> = app.engine();
    }

    #[allow(dead_code)]
    fn another_engine<K: HostKernel, S>(engine: Arc<h5i_app_core::MemoryEngine<K>>, auth: crate::HmacAuth<K::Principal>) {
        let app = H5iApp::<K, S, _>::with_engine(engine, auth);
        let _: &h5i_app_core::MemoryEngine<K> = app.engine();
    }

    #[test]
    fn head_credentials() {
        let mut headers = HeaderMap::new();
        headers.insert(header::AUTHORIZATION, HeaderValue::from_static("Bearer k"));
        let h = Head { method: b"GET", target: b"/x?y", headers: &headers };
        assert_eq!(h.header(b"Authorization"), Some(&b"Bearer k"[..]));
        assert_eq!(h.header(b"bad name"), None);
        let a = h5i_app_core::auth::PskAuth { key: b"k", principal: 1u8 };
        assert_eq!(a.authenticate(&h), Ok(1));
    }

    #[test]
    fn refusals_keep_status_and_challenge() {
        let r = refused(&Refusal::unauthorized("nope").with_challenge(b"Bearer"));
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(r.headers()[header::WWW_AUTHENTICATE], "Bearer");
        assert_eq!(refused(&Refusal::forbidden("no")).status(), StatusCode::FORBIDDEN);
    }
}
