//! The host runner's accept loop, kept apart from `main` so it can be tested.

use std::rc::Rc;
use std::time::Duration;

use h5i_app_embedded::Config;
use h5i_app_http::serve::{Serving, accept_loop};
pub use h5i_app_http::serve::{Accept, TokioBound, accept_with_backoff, backoff};
use thermostat_app::{App, sim_router};

/// The firmware's buffers.
pub const RX: usize = 2048;
pub const TX: usize = 1024;

/// Serve connections on `listener` with the firmware's limits and buffers,
/// at most `max_conns` at once (the rest wait in the listen backlog). Each
/// request must arrive, and each response leave, within `bound`. The loop
/// is the one a web app's server runs (`h5i_app_http::serve`). Run inside a
/// `LocalSet`.
pub async fn run(listener: tokio::net::TcpListener, app: &'static App, max_conns: usize, bound: Duration) {
    let opts = Serving { config: Config::default(), rx: RX, tx: TX, max_conns, bound };
    accept_loop(listener, Rc::new(sim_router()), app, opts).await
}

/// A boot id that differs from run to run.
pub fn boot_id() -> u32 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
    h.finish() as u32
}
