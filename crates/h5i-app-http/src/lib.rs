//! HTTP for h5i-app kernels on a server.
//!
//! The server is `h5i-app-server`'s: the verified h1 parser
//! (`h5i-app-h1`), routing and kernel routes, the same code a
//! microcontroller runs. This crate adds what a server needs on top:
//!
//! - [`serve_tcp`] (feature `tokio`, on by default): the accept loop on a
//!   tokio listener;
//! - [`JsonCalls`]: JSON kernel routes over any [`Engine`](h5i_app_core::Engine)
//!   (PostgreSQL, memory, a device's), with idempotency keys and JSON error
//!   bodies;
//! - [`HmacAuth`]: bearer tokens, an [`Authenticator`] like the device's.
//!
//! The axum shell is optional (feature `axum`, module [`mod@axum`]): the
//! same kernels, authenticators and wire formats on axum and hyper.
//!
//! ```ignore
//! struct App { engine: Engine<Calc, CalcStore>, auth: HmacAuth<Principal> }
//! impl Device<Calc> for App {
//!     type Engine = Engine<Calc, CalcStore>;
//!     fn engine(&self) -> &Self::Engine { &self.engine }
//! }
//!
//! let k = JsonCalls::<Calc, CalcStore, App>::new();
//! let router = Router::new().get(b"/healthz", healthz).post(b"/rpc", k.rpc(|a: &App| &a.auth));
//! serve_tcp(listener, router, app, Serving::default()).await;
//! ```
//!
//! Request decoding is trusted, but the kernel's theorems hold for every
//! command, so a bad decoding can't do more than a client could ask for.
//! Token parsing (`h5i-app-token`), reply rendering (`h5i-app-json`) and,
//! on the h1 server, HTTP parsing (`h5i-app-h1`) are verified.

#![allow(async_fn_in_trait)]

pub mod json;
#[cfg(feature = "tokio")]
pub mod serve;
mod token;

#[cfg(feature = "axum")]
pub mod axum;

pub use h5i_app_core::{Engine, HostEngine};
pub use h5i_app_core::auth::{Anyone, Authenticator, Credentials, PskAuth, Refusal};
pub use h5i_app_server::kernel::Device;
pub use h5i_app_server::{Config, Handler, Limits, Method, Request, Response, Router, Routes};
pub use json::{Api, Decode, JsonCall, JsonCalls, JsonCodec, error_body, rpc_command};
#[cfg(feature = "tokio")]
pub use serve::{Serving, TokioBound, serve_tcp};
pub use token::HmacAuth;

#[cfg(feature = "axum")]
pub use crate::axum::{Actor, Auth, H5iApp, engine_rpc_router, reply, rpc_router};
