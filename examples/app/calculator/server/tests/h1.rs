//! The calculator over HTTP: the h1 server on a TCP socket, with the
//! in-memory engine and, given H5I_APP_TEST_DATABASE_URL, PostgreSQL. The
//! same routes and server, and the same answers, over both.

use std::net::SocketAddr;

use calculator_server::{App, Calc, CalcStore, principal, router};
use h5i_app_core::{HostEngine, MemoryEngine};
use h5i_app_http::{HmacAuth, Serving, serve_tcp};
use h5i_app_pg::{Engine, EngineConfig, pool};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Serve on a fresh port from a thread of its own; the token issuer.
async fn start<E: HostEngine<Calc>>(make: impl FnOnce() -> E + Send + 'static) -> (SocketAddr, HmacAuth<calculator_kernel::Principal>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let listener = listener.into_std().unwrap();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async move {
            let listener = tokio::net::TcpListener::from_std(listener).unwrap();
            let app = App { engine: make(), auth: HmacAuth::new("secret", principal) };
            serve_tcp(listener, router(), app, Serving::default()).await
        });
    });
    (addr, HmacAuth::new("secret", principal))
}

async fn rpc(addr: SocketAddr, token: &str, key: Option<&str>, body: &str) -> (u16, String) {
    let mut req = format!("POST /rpc HTTP/1.1\r\nHost: t\r\nConnection: close\r\nAuthorization: Bearer {token}\r\n");
    if let Some(k) = key {
        req += &format!("Idempotency-Key: {k}\r\n");
    }
    req += &format!("Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len());
    let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
    s.write_all(req.as_bytes()).await.unwrap();
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).await.unwrap();
    let text = String::from_utf8(buf).unwrap();
    (text[9..12].parse().unwrap(), text.split("\r\n\r\n").nth(1).unwrap_or("").to_string())
}

/// The tutorial's session, in a fresh organization.
async fn session(addr: SocketAddr, auth: &HmacAuth<calculator_kernel::Principal>) {
    let org = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() as u64 % (1 << 50);
    let (alice, bob) = (auth.issue(org, 1, 60), auth.issue(org, 2, 60));
    let ok = |v: u64| (200, format!(r#"{{"value":{v}}}"#));
    assert_eq!(rpc(addr, &alice, None, r#"{"cmd":"set","value":6}"#).await, ok(6));
    assert_eq!(rpc(addr, &alice, None, r#"{"cmd":"apply","op":"mul","arg":7}"#).await, ok(42));
    assert_eq!(rpc(addr, &bob, None, r#"{"cmd":"get"}"#).await, ok(0));
    assert_eq!(rpc(addr, &alice, None, r#"{"cmd":"apply","op":"div","arg":0}"#).await, (422, r#"{"error":"division_by_zero"}"#.into()));
    assert_eq!(rpc(addr, &alice, None, r#"{"cmd":"apply","op":"sub","arg":43}"#).await, (422, r#"{"error":"underflow"}"#.into()));
    assert_eq!(rpc(addr, &alice, None, r#"{"cmd":"get"}"#).await, ok(42));
    // A retry with the same key replays the reply; it does not add twice.
    assert_eq!(rpc(addr, &alice, Some("k1"), r#"{"cmd":"apply","op":"add","arg":1}"#).await, ok(43));
    assert_eq!(rpc(addr, &alice, Some("k1"), r#"{"cmd":"apply","op":"add","arg":1}"#).await, ok(43));
    assert_eq!(rpc(addr, &alice, None, r#"{"cmd":"get"}"#).await, ok(43));
    assert_eq!(rpc(addr, &alice, None, r#"{"cmd":"launch"}"#).await.0, 400);
    assert_eq!(rpc(addr, "v1.bad", None, r#"{"cmd":"get"}"#).await.0, 401);
}

#[tokio::test]
async fn over_the_memory_engine() {
    let (addr, auth) = start(|| MemoryEngine::<Calc>::default().keeping_replies::<CalcStore>()).await;
    session(addr, &auth).await;
}

#[tokio::test]
async fn over_postgres() {
    let Some(url) = h5i_app_pg::test_env("H5I_APP_TEST_DATABASE_URL") else {
        return;
    };
    let url = h5i_app_pg::with_schema(&url, "calculator_h1").unwrap();
    let engine = Engine::<Calc, CalcStore>::new(pool(&url, 4).unwrap(), EngineConfig::default());
    engine.install_schema().await.unwrap();
    let (addr, auth) = start(move || engine).await;
    session(addr, &auth).await;
}
