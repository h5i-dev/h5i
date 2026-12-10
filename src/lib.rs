//! `h5i`: build Rust applications and firmware whose kernels are verified in
//! Lean 4.
//!
//! The library owns the whole CLI: the top-level parse and the dispatch into
//! `cli/`. `src/main.rs` is a three-line binary over [`run`]. It is a library
//! so the clap command tree has a second consumer: `examples/gen_man.rs`
//! renders `docs/man/man1/h5i.1` from it.

use clap::{CommandFactory, Parser, Subcommand};

pub mod cli;
#[cfg(feature = "web")]
pub mod console;
pub mod skill;
pub mod speckit;

#[derive(Parser)]
#[command(
    name = "h5i",
    about = "h5i: build Rust applications and firmware whose kernels are formally verified in Lean 4",
    version
)]
pub struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
pub enum Commands {
    /// Build verified applications with h5i-app: extract the kernel to Lean,
    /// gate the proofs, and test the spec with mutants.
    ///
    /// A project is a kernel crate, a Lake project of proofs about it, and an
    /// `h5i-app.toml` that ties them together. `h5i app new` starts one that
    /// already proves; `h5i app prove` extracts and checks; `h5i app mutate`
    /// injects bugs that the proofs must reject.
    App {
        #[command(subcommand)]
        action: h5i_app_cli::AppCommands,
    },

    /// Open the app console in a browser: the repository's h5i-app projects,
    /// their guarantees, what changed, and the mutation evidence.
    ///
    /// The server is loopback-only and every route is a GET. The URL carries a
    /// token minted for this session and held in memory only.
    #[cfg(feature = "web")]
    Ui {
        /// Port to bind on 127.0.0.1. `0` asks the OS for a free one.
        #[arg(long, default_value = "8765")]
        port: u16,
        /// Also hand the URL to this desktop's browser.
        #[arg(long)]
        open: bool,
    },

    /// Write or print the agent skill this binary carries.
    Skill {
        #[command(subcommand)]
        action: cli::skill::SkillCommands,
    },

    /// Generate a shell completion script (bash, zsh, fish, …); e.g.
    /// `h5i completion bash > /etc/bash_completion.d/h5i`
    Completion {
        /// Shell to generate completions for
        #[arg(value_enum)]
        shell: clap_complete::Shell,
    },
}

pub fn run() -> anyhow::Result<()> {
    init_tracing();
    let argv: Vec<String> = std::env::args().collect();
    maybe_version_json(&argv);
    let cli = Cli::parse_from(argv);

    match cli.command {
        #[cfg(feature = "web")]
        Commands::Ui { port, open } => cli::ui::run(port, open)?,
        Commands::App { action } => {
            let cx = h5i_app_cli::Context {
                default_rev: concat!("v", env!("CARGO_PKG_VERSION")).into(),
            };
            h5i_app_cli::run(action, &cx)?
        }
        Commands::Skill { action } => cli::skill::run(action)?,
        Commands::Completion { shell } => cli::completion::run(shell)?,
    }

    Ok(())
}

fn init_tracing() {
    // Off by default. Users opt in via RUST_LOG / H5I_LOG (e.g.
    // `H5I_LOG=h5i=debug`). Writes to stderr so it doesn't poison stdout
    // for piped consumers.
    let filter = tracing_subscriber::EnvFilter::try_from_env("H5I_LOG")
        .or_else(|_| tracing_subscriber::EnvFilter::try_from_default_env())
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("off"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_target(false)
        .without_time()
        .try_init();
}

/// `h5i --version --json` prints machine-readable build facts. Handled before
/// clap because clap owns `--version` and would print its own string.
fn maybe_version_json(argv: &[String]) {
    let mut wants_version = false;
    let mut wants_json = false;
    for tok in argv.iter().skip(1) {
        if tok == "--" || !tok.starts_with('-') {
            break;
        }
        match tok.as_str() {
            "--version" | "-V" => wants_version = true,
            "--json" => wants_json = true,
            _ => {}
        }
    }
    if !(wants_version && wants_json) {
        return;
    }
    let out = serde_json::json!({
        "name": "h5i",
        "version": env!("CARGO_PKG_VERSION"),
        "features": compiled_features(),
    });
    println!(
        "{}",
        serde_json::to_string_pretty(&out).expect("version json is serializable")
    );
    std::process::exit(0);
}

/// Compiled feature flags for this binary, sorted so JSON output is diffable.
// One cfg-gated `push` per feature, so a new feature is a one-line addition.
// clippy sees `Vec::new()` + `push` and suggests `vec![]`, but the pushes are
// conditional. Collapsing them would reintroduce paired cfg/cfg(not) bindings.
#[allow(clippy::vec_init_then_push)]
fn compiled_features() -> Vec<&'static str> {
    #[allow(unused_mut)]
    let mut features: Vec<&str> = Vec::new();
    #[cfg(feature = "web")]
    features.push("web");
    features.sort_unstable();
    features
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_json_features_match_compiled_build() {
        let features = compiled_features();
        #[cfg(feature = "web")]
        assert!(features.contains(&"web"));
        #[cfg(not(feature = "web"))]
        assert!(!features.contains(&"web"));
        let mut sorted = features.clone();
        sorted.sort_unstable();
        assert_eq!(features, sorted);
    }

    #[test]
    fn the_command_tree_is_valid() {
        Cli::command().debug_assert();
    }
}
