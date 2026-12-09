//! Per-noun CLI handler modules. `lib.rs` owns the top-level parse and
//! dispatch; each noun's clap enum and handlers live here.

pub mod completion;
pub mod skill;
// The app console. Gated with the `web` feature it drives, so a
// `--no-default-features` binary has no `ui` verb rather than a broken one.
#[cfg(feature = "web")]
pub mod ui;

/// `Repository::discover(".")` with an actionable failure: the console reads
/// the projects of the enclosing repository, so outside one there is nothing
/// to show.
#[cfg(feature = "web")]
pub fn discover_repo(verb: &str) -> anyhow::Result<git2::Repository> {
    git2::Repository::discover(".").map_err(|e| {
        if e.code() == git2::ErrorCode::NotFound {
            anyhow::anyhow!(
                "`{verb}` needs to run inside a git repository — cd into your project, \
                 or create one with `git init`"
            )
        } else {
            e.into()
        }
    })
}
