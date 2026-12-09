//! The app console: `h5i ui`. A read-only, loopback-only view of the
//! repository's h5i-app projects: their guarantees, changes and mutation
//! records (`apps`). Every route is a GET behind a per-session token.

use std::path::PathBuf;
use std::sync::Arc;

use axum::{
    extract::{Path, Request, State},
    http::{header, StatusCode},
    middleware::Next,
    response::{IntoResponse, Json, Response},
    routing::get,
    Router,
};
use serde::Serialize;

/// The cookie the page uses after it has spent the token in the URL.
const COOKIE: &str = "h5i_console";

/// 128 bits, hex.
const TOKEN_BYTES: usize = 16;

/// `n` bytes of OS entropy, hex.
fn hex(n: usize) -> std::io::Result<String> {
    let mut b = vec![0u8; n];
    getrandom::fill(&mut b).map_err(|e| std::io::Error::other(e.to_string()))?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

#[derive(Clone)]
pub struct AppState {
    pub repo_path: PathBuf,
    /// This session's token. Never written to disk.
    pub token: String,
    /// A second token, minted only when the console is asked to hand itself to
    /// a browser, and spent by the first request that presents it.
    ///
    /// `--open` puts a URL on another program's command line, and on Linux
    /// `/proc/<pid>/cmdline` is world-readable, so the session token would sit
    /// there for as long as the browser process lives. A one-shot is worth
    /// nothing the moment the page has loaded.
    handoff: Arc<std::sync::Mutex<Option<String>>>,
}

impl AppState {
    pub fn new(repo_path: PathBuf, token: String) -> Self {
        Self { repo_path, token, handoff: Arc::new(std::sync::Mutex::new(None)) }
    }

    /// The live one-shot token, if one was minted and not yet spent.
    fn handoff(&self) -> Option<String> {
        self.handoff.lock().ok().and_then(|h| h.clone())
    }

    /// Spend it. Idempotent, and safe to call when there is none.
    fn spend_handoff(&self) {
        if let Ok(mut h) = self.handoff.lock() {
            *h = None;
        }
    }
}

// ── the gate ─────────────────────────────────────────────────────────────────

/// Why a request was turned away. Distinct variants because they mean very
/// different things to whoever is reading the logs: one is a missing token, the
/// other is a page that should not have been asking at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// No token, or the wrong one.
    Unauthorized,
    /// An `Origin` header naming somewhere other than this console.
    ForeignOrigin,
}

impl Refusal {
    pub fn status(self) -> (StatusCode, &'static str) {
        match self {
            Refusal::Unauthorized => (
                StatusCode::UNAUTHORIZED,
                "h5i console: missing or wrong token — open the URL `h5i ui` printed",
            ),
            Refusal::ForeignOrigin => (
                StatusCode::FORBIDDEN,
                "h5i console: refused a cross-origin request",
            ),
        }
    }
}

/// The whole authorization decision, as a pure function of the four things it depends on, so it
/// can be tested without a socket.
pub fn authorize(
    query: Option<&str>,
    cookie_header: Option<&str>,
    origin: Option<&str>,
    sec_fetch_site: &[&str],
    expected: &str,
    self_origin: &str,
) -> Result<(), Refusal> {
    if let Some(o) = origin
        && o != self_origin
    {
        return Err(Refusal::ForeignOrigin);
    }
    let from_query = query.and_then(|q| param(q, "token"));
    // Foreign if *any* reading of the head says so: one value answers for
    // itself, two that disagree are a head no browser produced.
    if sec_fetch_site.iter().any(|site| {
        !matches!(site.trim(), "same-origin" | "none") && from_query.is_none()
    }) {
        return Err(Refusal::ForeignOrigin);
    }
    // A token in the query answers for itself, right or wrong: it is what the
    // operator just pasted, and falling back to the cookie behind a wrong one
    // would make a bad link look like a good one.
    if let Some(t) = from_query {
        return if token_matches(expected, &t) { Ok(()) } else { Err(Refusal::Unauthorized) };
    }
    let matched = cookie_header
        .is_some_and(|c| cookies(c, COOKIE).any(|value| token_matches(expected, value)));
    if matched { Ok(()) } else { Err(Refusal::Unauthorized) }
}

/// Compare in constant time w.r.t. content. The lengths are public (both are
/// fixed-width hex), so only the bytes are hidden.
fn token_matches(expected: &str, given: &str) -> bool {
    if expected.len() != given.len() {
        return false;
    }
    expected
        .bytes()
        .zip(given.bytes())
        .fold(0u8, |acc, (a, b)| acc | (a ^ b))
        == 0
}

/// First value of `key` in a `a=b&c=d` query string.
fn param(query: &str, key: &str) -> Option<String> {
    query.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=')?;
        (k == key).then(|| v.to_string())
    })
}

/// Every value of `name` in a `Cookie:` header.
///
/// Every, not the first. Cookies are not scoped by port, so a page served from
/// any other loopback port  can set a second `h5i_console` on a longer path. RFC 6265 §5.4
/// orders longer paths first, so reading one value let that page lock the
/// operator out of their own console until they cleared a cookie they have no
/// way to see. Reopening the printed URL did not repair it: that sets the
/// `Path=/` cookie, which is the one being shadowed.
fn cookies<'a>(header: &'a str, name: &'a str) -> impl Iterator<Item = &'a str> {
    header.split(';').filter_map(move |kv| {
        let (k, v) = kv.trim().split_once('=')?;
        (k == name).then_some(v)
    })
}

async fn gate(State(state): State<Arc<AppState>>, req: Request, next: Next) -> Response {
    let host = req
        .headers()
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("127.0.0.1");
    // The Origin check below compares against our own Host header, which a
    // DNS-rebinding page satisfies trivially: it arrives as
    // `Host: evil.test:<port>` / `Origin: http://evil.test:<port>`, which match
    // each other. Requiring the Host to actually name loopback is what makes
    // "foreign origins refused" true rather than self-referential. (The token
    // cookie already held this shut; the documented property did not.)
    if !is_loopback_host(host) {
        return Refusal::ForeignOrigin.status().into_response();
    }
    let self_origin = format!("http://{host}");
    // Every value, not the first: see `authorize`. A repeated field arrives as
    // two lines through any HTTP/2-to-1.1 hop, and reading only one of them
    // lets the other say something else.
    let sites: Vec<&str> = req
        .headers()
        .get_all("sec-fetch-site")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .collect();
    let verdict = authorize(
        req.uri().query(),
        req.headers()
            .get(header::COOKIE)
            .and_then(|h| h.to_str().ok()),
        req.headers()
            .get(header::ORIGIN)
            .and_then(|h| h.to_str().ok()),
        &sites,
        &state.token,
        &self_origin,
    );
    // The one-shot handoff gets the same head and the same rules, with a
    // different expected token, and is spent on the way through. Only an
    // *Unauthorized* falls through to it: a foreign origin is a refusal
    // whatever token it carries.
    let verdict = match verdict {
        Err(Refusal::Unauthorized) => match state.handoff() {
            Some(handoff) => {
                let second = authorize(
                    req.uri().query(),
                    req.headers()
                        .get(header::COOKIE)
                        .and_then(|h| h.to_str().ok()),
                    req.headers()
                        .get(header::ORIGIN)
                        .and_then(|h| h.to_str().ok()),
                    &sites,
                    &handoff,
                    &self_origin,
                );
                if second.is_ok() {
                    state.spend_handoff();
                }
                second
            }
            None => Err(Refusal::Unauthorized),
        },
        other => other,
    };
    match verdict {
        Ok(()) => next.run(req).await,
        Err(r) => r.status().into_response(),
    }
}

/// Does this `Host` header name the loopback interface? Port-insensitive: the
/// console binds an ephemeral port, so the name is the part worth pinning.
fn is_loopback_host(host: &str) -> bool {
    let name = match host.rsplit_once(':') {
        // Only strip a trailing all-digit port; `[::1]` has colons of its own.
        Some((h, p)) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => h,
        _ => host,
    };
    let name = name.trim_matches(|c| c == '[' || c == ']');
    name.eq_ignore_ascii_case("localhost") || name == "127.0.0.1" || name == "::1"
}

// ── the bundle ───────────────────────────────────────────────────────────────

#[derive(rust_embed::Embed)]
// The frontend project and its build output live in `web/`; this
// crate's build script guarantees the directory exists.
#[folder = "web/dist/"]
struct Asset;

fn embedded(path: &str) -> Response {
    match Asset::get(path) {
        Some(content) => {
            let mime = mime_guess::from_path(path).first_or_octet_stream();
            ([(header::CONTENT_TYPE, mime.as_ref())], content.data).into_response()
        }
        None => (StatusCode::NOT_FOUND, format!("no such asset: {path}")).into_response(),
    }
}

/// `/`: the console page, plus the cookie that lets its `fetch` calls back in.
///
/// Reaching this handler means [`gate`] already accepted the request, so the
/// cookie is only ever handed to someone who proved they had the token.
async fn index(State(state): State<Arc<AppState>>) -> Response {
    let mut resp = embedded("index.html");
    let cookie = format!(
        "{COOKIE}={}; Path=/; HttpOnly; SameSite=Strict",
        state.token
    );
    if let Ok(v) = header::HeaderValue::from_str(&cookie) {
        resp.headers_mut().insert(header::SET_COOKIE, v);
    }
    resp
}

async fn asset(Path(path): Path<String>) -> Response {
    // The `/assets/*path` route strips the prefix; rust-embed indexes by the
    // full path under web/dist/, so it goes back on.
    embedded(&format!("assets/{path}"))
}

// ── apps ──────────────────────────────────────────────────────────────────────

#[derive(serde::Deserialize)]
struct AppQuery {
    project: String,
    baseline: Option<String>,
    path: Option<String>,
    revision: Option<String>,
    anchor: Option<String>,
}

async fn api_apps(State(state): State<Arc<AppState>>) -> Response {
    let result = tokio::task::spawn_blocking(move || crate::console::apps::discover(&state.repo_path)).await;
    app_response(result)
}

fn app_response<T: Serialize>(result: Result<Result<T, String>, tokio::task::JoinError>) -> Response {
    match result {
        Ok(Ok(value)) => Json(value).into_response(),
        Ok(Err(message)) => (StatusCode::BAD_REQUEST, Json(serde_json::json!({"error": message}))).into_response(),
        Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, "App reader failed").into_response(),
    }
}

async fn api_app(State(state): State<Arc<AppState>>, axum::extract::Query(q): axum::extract::Query<AppQuery>) -> Response {
    app_response(tokio::task::spawn_blocking(move || crate::console::apps::detail(&state.repo_path, &q.project)).await)
}
async fn api_app_changes(State(state): State<Arc<AppState>>, axum::extract::Query(q): axum::extract::Query<AppQuery>) -> Response {
    app_response(tokio::task::spawn_blocking(move || crate::console::apps::history(&state.repo_path, &q.project, q.baseline.as_deref().unwrap_or("HEAD"))).await)
}
async fn api_app_source(State(state): State<Arc<AppState>>, axum::extract::Query(q): axum::extract::Query<AppQuery>) -> Response {
    app_response(tokio::task::spawn_blocking(move || crate::console::apps::source(&state.repo_path, &q.project, q.path.as_deref().unwrap_or(""), q.revision.as_deref(), q.anchor.as_deref().unwrap_or(""))).await)
}

pub fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/assets/*path", get(asset))
        .route("/api/apps", get(api_apps))
        .route("/api/apps/detail", get(api_app))
        .route("/api/apps/changes", get(api_app_changes))
        .route("/api/apps/source", get(api_app_source))
        .layer(axum::middleware::from_fn_with_state(state.clone(), gate))
        .with_state(state)
}

// ── entry point ──────────────────────────────────────────────────────────────

/// A bound console, before it starts serving.
///
/// Split from [`Console::serve`]: binding can fail (a port in use is the common case) and the caller wants to
/// print the URL, token and all, before blocking forever.
pub struct Console {
    listener: std::net::TcpListener,
    state: Arc<AppState>,
}

impl Console {
    /// Bind loopback and mint this session's token. `port` 0 asks the OS for a
    /// free one, which [`Console::url`] then reports.
    pub fn bind(repo_path: PathBuf, port: u16) -> std::io::Result<Console> {
        let listener = std::net::TcpListener::bind(("127.0.0.1", port)).map_err(|e| {
            if e.kind() == std::io::ErrorKind::AddrInUse {
                std::io::Error::new(e.kind(), format!("port {port} is already in use — pick another with `h5i ui --port <N>`"))
            } else {
                e
            }
        })?;
        let token = hex(TOKEN_BYTES)?;
        Ok(Console {
            listener,
            state: Arc::new(AppState::new(repo_path, token)),
        })
    }

    /// The one URL that works. The token is in the query string because that
    /// is the only channel a terminal has to a browser; the page trades it for
    /// a cookie on first load.
    pub fn url(&self) -> std::io::Result<String> {
        let addr = self.listener.local_addr()?;
        Ok(format!("http://{}/?token={}", addr, self.state.token))
    }

    /// The URL to hand to a *program* rather than to a human.
    ///
    /// Carries a single-use token, because `--open` puts this string on another
    /// process's command line where any other local uid can read it. Mints one
    /// per call and forgets the previous, so only the newest handoff is live.
    pub fn handoff_url(&self) -> std::io::Result<String> {
        let addr = self.listener.local_addr()?;
        let once = hex(TOKEN_BYTES)?;
        if let Ok(mut slot) = self.state.handoff.lock() {
            *slot = Some(once.clone());
        }
        Ok(format!("http://{addr}/?token={once}"))
    }

    /// Serve until the process is interrupted. Builds its own runtime, so
    /// nothing above this module needs to know the console is async.
    pub fn serve(self) -> std::io::Result<()> {
        self.listener
            .set_nonblocking(true)
            ?;
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            ?;
        rt.block_on(async move {
            let listener = tokio::net::TcpListener::from_std(self.listener)?;
            axum::serve(listener, router(self.state))
                .await
                
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A DNS-rebinding page arrives with Host and Origin that match each other,
    /// so comparing them proves nothing. The Host has to name loopback.
    #[test]
    fn the_gate_requires_a_loopback_host() {
        for good in ["127.0.0.1:8080", "localhost:1", "[::1]:9", "LOCALHOST", "127.0.0.1"] {
            assert!(is_loopback_host(good), "{good} should be accepted");
        }
        for bad in ["evil.test:8080", "example.com", "127.0.0.1.evil.test", "10.0.0.1:80"] {
            assert!(!is_loopback_host(bad), "{bad} should be refused");
        }
    }

    #[test]
    fn tokens_are_hex_of_the_requested_width_and_distinct() {
        let a = hex(TOKEN_BYTES).unwrap();
        assert_eq!(a.len(), TOKEN_BYTES * 2);
        assert!(a.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_ne!(a, hex(TOKEN_BYTES).unwrap());
    }

    #[test]
    fn nothing_gets_in_without_the_token() {
        let tok = "0123456789abcdef";
        let ok = |q: Option<&str>, c: Option<&str>| {
            authorize(q, c, None, &[], tok, "http://127.0.0.1:8765").is_ok()
        };
        assert!(ok(Some("token=0123456789abcdef"), None));
        assert!(ok(None, Some("h5i_console=0123456789abcdef")));
        assert!(ok(Some("fps=10&token=0123456789abcdef"), None));
        assert!(!ok(None, None));
        assert!(!ok(Some("token=0123456789abcdee"), None));
        assert!(!ok(None, Some("h5i_console=nope")));
        // A cookie for something else on loopback is not this console's token.
        assert!(!ok(None, Some("jupyter=0123456789abcdef")));
    }

    #[test]
    fn a_page_on_another_origin_is_refused_even_holding_the_token() {
        let tok = "0123456789abcdef";
        let me = "http://127.0.0.1:8765";
        assert_eq!(
            authorize(
                Some("token=0123456789abcdef"),
                None,
                Some("http://evil.test"),
                &[],
                tok,
                me
            ),
            Err(Refusal::ForeignOrigin)
        );
        // Same-origin XHR sends Origin too, and must still work.
        assert!(
            authorize(None, Some("h5i_console=0123456789abcdef"), Some(me), &["same-origin"], tok, me)
                .is_ok()
        );
    }

    /// `--open` hands the URL to a browser opener, and on Linux
    /// `/proc/<pid>/cmdline` is world-readable, so the session token would be
    /// legible to every other uid for the life of that process. The handoff is
    /// a different token and it is spent by the page load it exists for.
    #[test]
    fn the_url_handed_to_a_browser_is_single_use_and_is_not_the_session_token() {
        let c = Console::bind(std::env::temp_dir(), 0).expect("binds");
        let once = c.handoff_url().expect("mints");
        assert!(!once.contains(&c.state.token), "the session token must not travel: {once}");
        let presented = once.rsplit_once("token=").expect("carries one").1.to_string();

        // It works, once.
        assert!(c.state.handoff().is_some());
        assert!(authorize(
            Some(&format!("token={presented}")),
            None,
            None,
            &[],
            &c.state.handoff().unwrap(),
            "http://127.0.0.1:1",
        )
        .is_ok());
        c.state.spend_handoff();
        assert!(c.state.handoff().is_none(), "and is gone after it is spent");

        // A second mint replaces the first rather than adding to it.
        let a = c.handoff_url().expect("mints");
        let b = c.handoff_url().expect("mints");
        assert_ne!(a, b);
        assert!(b.contains(&c.state.handoff().unwrap()));
    }

    /// The other half of the same fact: cookies have no port. A page on any
    /// other loopback port cannot *ride* the console cookie (above) but could
    /// set one, and reading only the first value let it lock the operator out.
    #[test]
    fn a_shadowing_cookie_from_another_loopback_port_does_not_lock_the_console() {
        let tok = "0123456789abcdef";
        let me = "http://127.0.0.1:8765";
        // RFC 6265 §5.4 puts the longer path first, so this is the order the
        // browser actually sends after `document.cookie = "h5i_console=junk;
        // path=/api"` on another port.
        let shadowed = Some("h5i_console=junk; h5i_console=0123456789abcdef");
        assert!(authorize(None, shadowed, None, &["same-origin"], tok, me).is_ok());
        // And a head carrying only wrong values is still refused.
        assert_eq!(
            authorize(None, Some("h5i_console=junk; h5i_console=nope"), None, &[], tok, me),
            Err(Refusal::Unauthorized)
        );
    }

    /// The gap `Origin` alone cannot close.
    /// A markup-driven GET (`<img>`, `<script src>`, `<link>`) sends no
    /// `Origin` at all, and the console's cookie is `SameSite=Strict`, which
    /// constrains cross-*site* requests only. Two loopback ports are different
    /// origins and the same site, so a page served by any other local service
    /// (an agent-written dev server, say) reached this console with its cookie
    /// attached.
    #[test]
    fn a_page_on_another_loopback_port_cannot_ride_the_console_cookie() {
        let tok = "0123456789abcdef";
        let me = "http://127.0.0.1:8765";
        let cookie = Some("h5i_console=0123456789abcdef");

        // What a subresource fetch from 127.0.0.1:<other> looks like: no
        // `Origin`, the cookie attached, `same-site` because the port is not
        // part of a site.
        assert_eq!(
            authorize(None, cookie, None, &["same-site"], tok, me),
            Err(Refusal::ForeignOrigin)
        );
        // And from off the machine entirely, on the cookie alone.
        assert_eq!(
            authorize(None, cookie, None, &["cross-site"], tok, me),
            Err(Refusal::ForeignOrigin)
        );
        // A head that says two things does not get to pick the generous one.
        assert_eq!(
            authorize(None, cookie, None, &["same-origin", "cross-site"], tok, me),
            Err(Refusal::ForeignOrigin)
        );

        // The console's own requests, and a URL typed or clicked from outside
        // the browser, still work.
        assert!(authorize(None, cookie, None, &["same-origin"], tok, me).is_ok());
        assert!(authorize(None, cookie, None, &["none"], tok, me).is_ok());

        // ...and so does the printed invite link, wherever it was clicked from:
        // the capability arrived *with* the request rather than out of the jar,
        // which is the whole distinction.
        assert!(
            authorize(
                Some("token=0123456789abcdef"),
                None,
                None,
                &["cross-site"],
                tok,
                me
            )
            .is_ok()
        );
    }

    #[test]
    fn the_console_binds_loopback_and_puts_the_token_in_the_url() {
        let c = Console::bind(PathBuf::from("."), 0).expect("bind an ephemeral port");
        let url = c.url().expect("a bound listener has an address");
        assert!(url.starts_with("http://127.0.0.1:"), "{url}");
        assert!(url.contains("?token="), "{url}");
        assert_eq!(c.state.token.len(), TOKEN_BYTES * 2);
    }
}
