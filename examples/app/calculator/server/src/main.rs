use calculator_server::{App, Calc, CalcStore, principal, router};
use h5i_app_core::MemoryEngine;
use h5i_app_http::{HmacAuth, Serving, serve_tcp};
use h5i_app_pg::{Engine, EngineConfig, pool};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::from_default_env()).init();
    let secret = std::env::var("H5I_APP_SECRET")?;
    let addr = std::env::var("LISTEN").unwrap_or_else(|_| "127.0.0.1:8080".into());

    let auth = HmacAuth::new(secret, principal);
    if let Ok(spec) = std::env::var("H5I_APP_ISSUE") {
        // H5I_APP_ISSUE=<org>:<user> prints a one-day token and exits.
        let (o, u) = spec.split_once(':').ok_or("H5I_APP_ISSUE=<org>:<user>")?;
        println!("{}", auth.issue(o.parse()?, u.parse()?, 86_400));
        return Ok(());
    }

    let listener = tokio::net::TcpListener::bind(&addr).await?;
    // The same routes and server over either engine.
    match std::env::var("DATABASE_URL") {
        Ok(url) => {
            let engine = Engine::<Calc, CalcStore>::new(pool(&h5i_app_pg::with_schema(&url, "calculator")?, 8)?, EngineConfig::default());
            engine.install_schema().await?;
            tracing::info!(%addr, "listening (PostgreSQL)");
            serve_tcp(listener, router(), App { engine, auth }, Serving::default()).await;
        }
        Err(_) => {
            tracing::warn!(%addr, "DATABASE_URL is not set: listening with the in-memory engine; state is lost on exit");
            serve_tcp(listener, router(), App { engine: MemoryEngine::<Calc>::default().keeping_replies::<CalcStore>(), auth }, Serving::default()).await;
        }
    }
    Ok(())
}
