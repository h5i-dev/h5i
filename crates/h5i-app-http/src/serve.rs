//! The h1 server on tokio: accept connections and run
//! [`h5i_app_embedded::serve`] on each, the same server a microcontroller
//! runs over embassy-net.
//!
//! Handlers are not `Send` (they run on one core on a device), so the
//! connections run on a [`tokio::task::LocalSet`] on the calling thread;
//! [`serve_tcp`] makes one. Run one per core on listeners sharing a port
//! (`SO_REUSEPORT`) to use more cores.

use std::cell::Cell;
use std::future::Future;
use std::ops::Deref;
use std::rc::Rc;
use std::time::Duration;

use embedded_io_adapters::tokio_1::FromTokio;
use h5i_app_embedded::{Bound, Config, Limits, Router, Routes, serve};

/// tokio's clock as the server's time bound.
pub struct TokioBound(pub Duration);

impl Bound for TokioBound {
    async fn within<F: Future>(&self, f: F) -> Option<F::Output> {
        tokio::time::timeout(self.0, f).await.ok()
    }
}

/// How [`serve_tcp`] serves.
#[derive(Clone, Copy, Debug)]
pub struct Serving {
    /// Parser limits and requests per connection. The receive buffer bounds
    /// the limits further: a request's head and body must fit in `rx`.
    pub config: Config,
    /// Bytes of each connection's receive buffer.
    pub rx: usize,
    /// Bytes of each connection's transmit buffer: the largest response,
    /// head included.
    pub tx: usize,
    /// Connections served at once; more wait in the listen backlog.
    pub max_conns: usize,
    /// How long each request may take to arrive and each response to leave.
    pub bound: Duration,
}

impl Default for Serving {
    /// Room for a web client: 4 KiB heads, 16 KiB bodies, 64 KiB responses.
    fn default() -> Self {
        Serving {
            config: Config { limits: Limits { max_head: 4096, max_body: 16384 }, ..Config::default() },
            rx: 4096 + 16384,
            tx: 65536,
            max_conns: 256,
            bound: Duration::from_secs(10),
        }
    }
}

/// How long an accept loop waits after its `n`th error in a row (`n >= 1`):
/// 50 ms doubling to at most 2 s, so a persistent error (EMFILE) cannot spin.
pub fn backoff(n: u32) -> Duration {
    Duration::from_millis(50u64.saturating_mul(1u64 << (n.saturating_sub(1)).min(6))).min(Duration::from_secs(2))
}

/// Something that yields connections.
pub trait Accept {
    type Conn;
    fn accept(&self) -> impl Future<Output = std::io::Result<Self::Conn>>;
}

impl Accept for tokio::net::TcpListener {
    type Conn = tokio::net::TcpStream;
    async fn accept(&self) -> std::io::Result<tokio::net::TcpStream> {
        tokio::net::TcpListener::accept(self).await.map(|(s, _)| s)
    }
}

/// The next connection, waiting [`backoff`] after each error.
pub async fn accept_with_backoff<L: Accept>(l: &L) -> L::Conn {
    let mut errors = 0u32;
    loop {
        match l.accept().await {
            Ok(c) => return c,
            Err(e) => {
                errors += 1;
                if errors == 1 || errors.is_power_of_two() {
                    tracing::warn!(error = %e, errors, "accept failed");
                }
                tokio::time::sleep(backoff(errors)).await;
            }
        }
    }
}

/// Serve `router` with `state` on every connection `listener` accepts, at
/// most `opts.max_conns` at once. Runs until the task is dropped.
pub async fn serve_tcp<S, R>(listener: tokio::net::TcpListener, router: Router<R>, state: S, opts: Serving)
where
    S: 'static,
    R: Routes<S> + 'static,
{
    tokio::task::LocalSet::new().run_until(accept_loop(listener, Rc::new(router), Rc::new(state), opts)).await
}

/// [`serve_tcp`]'s loop over any [`Accept`] whose connections are tokio
/// streams, with the state behind any shared handle (`Rc<S>`, `&'static S`).
/// Must run inside a `LocalSet`.
pub async fn accept_loop<L, H, S, R>(listener: L, router: Rc<Router<R>>, state: H, opts: Serving)
where
    L: Accept<Conn: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + 'static>,
    H: Deref<Target = S> + Clone + 'static,
    S: 'static,
    R: Routes<S> + 'static,
{
    let live = Rc::new(Cell::new(0usize));
    loop {
        while live.get() >= opts.max_conns {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let sock = accept_with_backoff(&listener).await;
        live.set(live.get() + 1);
        let (live, router, state) = (live.clone(), router.clone(), state.clone());
        tokio::task::spawn_local(async move {
            let mut io = FromTokio::new(sock);
            let mut rx = vec![0u8; opts.rx];
            let mut tx = vec![0u8; opts.tx];
            let r = serve(&opts.config, &router, &*state, &mut rx, &mut tx, &mut io, &TokioBound(opts.bound)).await;
            if let Err(e) = r {
                tracing::debug!(error = ?e, "connection closed");
            }
            live.set(live.get() - 1);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_grows_and_is_capped() {
        assert_eq!(backoff(1), Duration::from_millis(50));
        assert_eq!(backoff(2), Duration::from_millis(100));
        assert!(backoff(7) <= Duration::from_secs(2));
        assert_eq!(backoff(u32::MAX), Duration::from_secs(2));
    }
}
