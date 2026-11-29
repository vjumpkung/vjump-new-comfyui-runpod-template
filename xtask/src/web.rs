//! The pnpm package in `web/`: install and build, and the Node version notice.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

use crate::proc;

/// `pnpm --dir web install --frozen-lockfile` followed by `pnpm --dir web build`.
pub fn build(root: &Path) -> Result<(), String> {
    let pnpm = pnpm()?;
    require_package(root)?;
    notice_node_version(root)?;
    proc::run_checked(
        &pnpm,
        &["--dir", "web", "install", "--frozen-lockfile"],
        root,
        "pnpm install",
    )?;
    proc::run_checked(&pnpm, &["--dir", "web", "build"], root, "pnpm build")
}

/// The pnpm executable, resolved through PATH and PATHEXT.
pub fn pnpm() -> Result<OsString, String> {
    proc::find_program("pnpm")
        .map(PathBuf::into_os_string)
        .ok_or_else(|| "pnpm was not found on PATH".to_owned())
}

/// Fails with a clear message when the web package is not there.
pub fn require_package(root: &Path) -> Result<(), String> {
    if root.join("web").join("package.json").is_file() {
        Ok(())
    } else {
        Err("web/package.json is missing".to_owned())
    }
}

/// Prints a notice when the local Node differs from `web/.node-version` (CI uses the file).
pub fn notice_node_version(root: &Path) -> Result<(), String> {
    let node = proc::find_program("node").ok_or_else(|| "node was not found on PATH".to_owned())?;
    let output = proc::capture(node.as_os_str(), &["--version"], root)?;
    if !output.status.success() {
        return Err(format!(
            "node --version failed ({})",
            proc::describe(output.status)
        ));
    }
    let wanted = std::fs::read_to_string(root.join("web").join(".node-version"))
        .map_err(|error| format!("cannot read web/.node-version: {error}"))?;
    let current = String::from_utf8_lossy(&output.stdout);
    if let Some(message) = node_version_notice(&current, &wanted) {
        println!("{message}");
    }
    Ok(())
}

/// The notice for a Node mismatch, or `None` when the versions agree. A leading `v` and
/// surrounding whitespace are ignored.
pub fn node_version_notice(current: &str, wanted: &str) -> Option<String> {
    let current = current.trim().trim_start_matches('v');
    let wanted = wanted.trim().trim_start_matches('v');
    (current != wanted).then(|| {
        format!("notice: node {current} is not web/.node-version ({wanted}); CI uses {wanted}")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching_versions_give_no_notice() {
        assert_eq!(node_version_notice("v26.13.1\n", "26.13.1\n"), None);
        assert_eq!(node_version_notice("26.13.1", "v26.13.1"), None);
    }

    #[test]
    fn differing_versions_give_a_notice_naming_both() {
        let notice = node_version_notice("v24.22.1\n", "26.13.1\n").unwrap();
        assert_eq!(
            notice,
            "notice: node 24.22.1 is not web/.node-version (26.13.1); CI uses 26.13.1"
        );
    }

    #[test]
    fn the_package_must_exist() {
        let missing = Path::new("definitely-not-a-directory-xyz");
        assert_eq!(
            require_package(missing),
            Err("web/package.json is missing".to_owned())
        );
    }
}
