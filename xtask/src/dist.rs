//! `cargo xtask dist`: builds the web UI and the release binary, then stages them in the
//! layout of the image under `dist/opt/vjump-manager/{bin,web}` (`dist/` is gitignored).

use std::{
    fs,
    path::{Path, PathBuf},
};

use crate::{proc, web};

const BINARY: &str = "vjump-manager";

/// Builds and stages the release layout.
pub fn run(root: &Path) -> Result<(), String> {
    web::build(root)?;
    proc::run_checked(
        &proc::cargo(),
        &[
            "build",
            "--release",
            "--locked",
            "--package",
            "server",
            "--bin",
            BINARY,
        ],
        root,
        "cargo build --release",
    )?;
    let stage = root.join("dist").join("opt").join(BINARY);
    if stage.exists() {
        fs::remove_dir_all(&stage)
            .map_err(|error| format!("cannot clear {}: {error}", stage.display()))?;
    }
    let bin = stage.join("bin");
    fs::create_dir_all(&bin)
        .map_err(|error| format!("cannot create {}: {error}", bin.display()))?;
    let binary_name = format!("{BINARY}{}", std::env::consts::EXE_SUFFIX);
    let built = target_dir(root).join("release").join(&binary_name);
    fs::copy(&built, bin.join(&binary_name))
        .map_err(|error| format!("cannot copy {}: {error}", built.display()))?;
    copy_dir(&root.join("web").join("dist"), &stage.join("web"))?;
    println!("dist: staged {}", stage.display());
    Ok(())
}

fn target_dir(root: &Path) -> PathBuf {
    match std::env::var_os("CARGO_TARGET_DIR") {
        Some(dir) => root.join(dir),
        None => root.join("target"),
    }
}

/// Copies `from` into `to` recursively, creating `to`.
fn copy_dir(from: &Path, to: &Path) -> Result<(), String> {
    let fail = |path: &Path, error: std::io::Error| format!("{}: {error}", path.display());
    fs::create_dir_all(to).map_err(|error| fail(to, error))?;
    for entry in fs::read_dir(from).map_err(|error| fail(from, error))? {
        let entry = entry.map_err(|error| fail(from, error))?;
        let source = entry.path();
        let target = to.join(entry.file_name());
        if entry
            .file_type()
            .map_err(|error| fail(&source, error))?
            .is_dir()
        {
            copy_dir(&source, &target)?;
        } else {
            fs::copy(&source, &target).map_err(|error| fail(&source, error))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_dir_copies_nested_files() {
        let base = std::env::temp_dir().join(format!("xtask-dist-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let from = base.join("from");
        fs::create_dir_all(from.join("assets")).unwrap();
        fs::write(from.join("index.html"), "<html>").unwrap();
        fs::write(from.join("assets").join("app.js"), "js").unwrap();
        let to = base.join("to");
        copy_dir(&from, &to).unwrap();
        assert_eq!(fs::read_to_string(to.join("index.html")).unwrap(), "<html>");
        assert_eq!(
            fs::read_to_string(to.join("assets").join("app.js")).unwrap(),
            "js"
        );
        assert!(copy_dir(&base.join("missing"), &base.join("out")).is_err());
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn the_binary_name_carries_the_platform_suffix() {
        let name = format!("{BINARY}{}", std::env::consts::EXE_SUFFIX);
        assert_eq!(name.ends_with(".exe"), cfg!(windows));
    }
}
