#![cfg(feature = "tokio")]
//! The h1 server on tokio, over TCP, with JSON kernel routes on a server
//! engine (`MemoryEngine`): what a web app runs, with no axum.

use std::time::Duration;

use h5i_app_core::{TransactionalKernel, MemoryEngine, ReplyCodec, TenantId, Tenanted};
use h5i_app_http::{Api, Device, HmacAuth, JsonCalls, Request, Response, Router, Serving, error_body, serve_tcp};
use h5i_app_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// A counter per tenant; adding past 100 is refused.
struct Ctr;

#[derive(Clone, Debug, PartialEq)]
struct Who {
    org: u64,
}

#[derive(Debug)]
enum Cmd {
    Add(u64),
    Get,
}

impl TransactionalKernel for Ctr {
    type Principal = Who;
    type Snapshot = u64;
    type Command = Cmd;
    type WriteSet = u64;
    type Reply = u64;
    type Error = ();

    fn transition(_: &Who, s: &u64, c: &Cmd) -> Result<(u64, u64), ()> {
        match c {
            Cmd::Add(n) if s + n <= 100 => Ok((s + n, s + n)),
            Cmd::Add(_) => Err(()),
            Cmd::Get => Ok((*s, *s)),
        }
    }

    fn apply(_: &u64, w: &u64) -> u64 {
        *w
    }
}

impl Tenanted for Ctr {
    fn tenant(a: &Who) -> TenantId {
        TenantId(a.org)
    }
}

struct Wire;

impl Api<Ctr> for Wire {
    fn decode_command(body: serde_json::Value) -> Result<Cmd, String> {
        match (body["cmd"].as_str(), body["n"].as_u64()) {
            (Some("add"), Some(n)) => Ok(Cmd::Add(n)),
            (Some("get"), _) => Ok(Cmd::Get),
            _ => Err("unknown command".into()),
        }
    }
    fn encode_reply(r: &u64) -> Value {
        Value::obj([("value", (*r).into())])
    }
    fn encode_error(_: &()) -> (u16, Value) {
        (422, error_body("too_big"))
    }
}

impl ReplyCodec<Ctr> for Wire {
    fn fingerprint(c: &Cmd) -> Vec<u8> {
        format!("{c:?}").into_bytes()
    }
    fn scope(a: &Who) -> String {
        format!("o{}", a.org)
    }
    fn encode(r: &u64) -> Vec<u8> {
        r.to_be_bytes().to_vec()
    }
    fn decode(b: &[u8]) -> Result<u64, String> {
        Ok(u64::from_be_bytes(b.try_into().map_err(|_| "bad reply")?))
    }
}

struct App {
    engine: MemoryEngine<Ctr>,
    auth: HmacAuth<Who>,
}

impl Device<Ctr> for App {
    type Engine = MemoryEngine<Ctr>;
    fn engine(&self) -> &MemoryEngine<Ctr> {
        &self.engine
    }
}

async fn healthz(_: &Request<'_>, _: &App, out: &mut [u8]) -> Response {
    Response::text(out, 200, b"ok")
}

/// One request on a fresh connection: the status and the body.
async fn call(addr: std::net::SocketAddr, req: String) -> (u16, String) {
    let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
    s.write_all(req.as_bytes()).await.unwrap();
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).await.unwrap();
    let text = String::from_utf8(buf).unwrap();
    let status = text[9..12].parse().unwrap();
    let body = text.split("\r\n\r\n").nth(1).unwrap_or("").to_string();
    (status, body)
}

fn rpc(token: Option<&str>, key: Option<&str>, body: &str) -> String {
    let mut h = String::from("POST /rpc HTTP/1.1\r\nHost: t\r\nConnection: close\r\n");
    if let Some(t) = token {
        h += &format!("Authorization: Bearer {t}\r\n");
    }
    if let Some(k) = key {
        h += &format!("Idempotency-Key: {k}\r\n");
    }
    h + &format!("Content-Length: {}\r\n\r\n{body}", body.len())
}

#[tokio::test]
async fn json_routes_over_tcp() {
    let auth = HmacAuth::new("secret", |org, _user| Who { org });
    let (t1, t2) = (auth.issue(1, 1, 60), auth.issue(2, 1, 60));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let k = JsonCalls::<Ctr, Wire, App>::new();
        let router = Router::new().get(b"/healthz", healthz).post(b"/rpc", k.rpc(|a: &App| &a.auth));
        let app = App { engine: MemoryEngine::default().keeping_replies::<Wire>(), auth };
        let opts = Serving { bound: Duration::from_secs(2), ..Serving::default() };
        rt.block_on(serve_tcp(listener, router, app, opts));
    });

    assert_eq!(call(addr, "GET /healthz HTTP/1.1\r\nHost: t\r\nConnection: close\r\n\r\n".into()).await, (200, "ok".into()));
    // No token, a bad token.
    assert_eq!(call(addr, rpc(None, None, r#"{"cmd":"get"}"#)).await, (401, r#"{"error":"missing authorization"}"#.into()));
    assert_eq!(call(addr, rpc(Some("v1.x"), None, r#"{"cmd":"get"}"#)).await.0, 401);
    // A reply, a kernel refusal, a bad body.
    assert_eq!(call(addr, rpc(Some(&t1), None, r#"{"cmd":"add","n":40}"#)).await, (200, r#"{"value":40}"#.into()));
    assert_eq!(call(addr, rpc(Some(&t1), None, r#"{"cmd":"add","n":99}"#)).await, (422, r#"{"error":"too_big"}"#.into()));
    assert_eq!(call(addr, rpc(Some(&t1), None, r#"{"cmd":"nope"}"#)).await, (400, r#"{"error":"unknown command"}"#.into()));
    assert_eq!(call(addr, rpc(Some(&t1), None, "{")).await.0, 400);
    // A retried request replays its reply instead of adding again; a key
    // reused for another command is refused.
    assert_eq!(call(addr, rpc(Some(&t1), Some("a"), r#"{"cmd":"add","n":2}"#)).await, (200, r#"{"value":42}"#.into()));
    assert_eq!(call(addr, rpc(Some(&t1), Some("a"), r#"{"cmd":"add","n":2}"#)).await, (200, r#"{"value":42}"#.into()));
    assert_eq!(call(addr, rpc(Some(&t1), Some("a"), r#"{"cmd":"add","n":3}"#)).await.0, 422);
    assert_eq!(call(addr, rpc(Some(&t1), None, r#"{"cmd":"get"}"#)).await, (200, r#"{"value":42}"#.into()));
    // Another tenant has its own counter.
    assert_eq!(call(addr, rpc(Some(&t2), None, r#"{"cmd":"get"}"#)).await, (200, r#"{"value":0}"#.into()));
}
