//! `cargo xtask`: the single entry point agents and CI run (`01-architecture.md` section 8).
//!
//! * `check`     everything: fmt, clippy, tests, contract drift, arch, coverage gates,
//!   shellcheck and the web steps
//! * `arch`      the dependency-rule check on `cargo metadata`
//! * `build-web` install and build the pnpm package in `web/`
//! * `dist`      stage the release layout in `dist/opt/vjump-manager`
//! * `release-notes` print the draft release notes for a stable tag from RELEASE_* env (FR-CI-10)

mod arch;
mod check;
mod dist;
mod proc;
mod release_notes;
mod web;

use std::{
    path::{Path, PathBuf},
    process::ExitCode,
};

const USAGE: &str = "usage: cargo xtask <check|arch|build-web|dist|release-notes>";

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let command = args.next();
    if args.next().is_some() {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    }
    let root = workspace_root();
    let result = match command.as_deref() {
        Some("check") => return check::run(&root),
        Some("arch") => arch::run(&root),
        Some("build-web") => web::build(&root),
        Some("dist") => dist::run(&root),
        Some("release-notes") => release_notes::run(&root),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}

/// The repository root: the parent of this crate's manifest directory.
fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask lives in a subdirectory of the workspace")
        .to_owned()
}
