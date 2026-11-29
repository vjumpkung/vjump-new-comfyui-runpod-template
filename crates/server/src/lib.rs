//! Presentation layer and composition root of the Resource Manager: axum controllers and
//! presenters, static web serving, the CLI and the `serve` command.
//!
//! This is the only crate that wires adapters to use cases (`01-architecture.md` section 1).

pub mod cli;
pub mod client;
pub mod http;
pub mod serve;

use application::health::BuildInfo;

/// Version and commit of this build. The commit comes from the `GIT_COMMIT` build variable
/// and is `unknown` when it was not set.
pub fn build_info() -> BuildInfo {
    BuildInfo {
        version: env!("CARGO_PKG_VERSION").to_owned(),
        commit: option_env!("GIT_COMMIT")
            .filter(|commit| !commit.is_empty())
            .unwrap_or("unknown")
            .to_owned(),
    }
}
