//! Running external programs: PATH x PATHEXT resolution (so `pnpm` finds `pnpm.CMD` on
//! Windows) and a thin wrapper that reports failures as strings.

use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Output, Stdio},
};

/// The `cargo` that launched xtask, so child cargo runs use the same toolchain.
pub fn cargo() -> OsString {
    std::env::var_os("CARGO").unwrap_or_else(|| OsString::from("cargo"))
}

/// Finds an executable on `PATH`. On Windows each directory is tried with every `PATHEXT`
/// extension, which is how `pnpm` resolves to `pnpm.CMD`.
pub fn find_program(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let dirs: Vec<PathBuf> = std::env::split_paths(&path).collect();
    let extensions = executable_extensions();
    candidates(name, &dirs, &extensions)
        .into_iter()
        .find(|candidate| candidate.is_file())
}

fn executable_extensions() -> Vec<String> {
    if cfg!(windows) {
        let pathext = std::env::var("PATHEXT").unwrap_or_default();
        let list: Vec<String> = pathext
            .split(';')
            .filter(|extension| !extension.is_empty())
            .map(str::to_owned)
            .collect();
        if list.is_empty() {
            [".COM", ".EXE", ".BAT", ".CMD"].map(str::to_owned).to_vec()
        } else {
            list
        }
    } else {
        Vec::new()
    }
}

/// Every path worth trying for `name`, in search order: directory by directory, and within a
/// directory the bare name first when it already has an extension, then each extension.
/// With no extensions (non-Windows) only the bare name is tried.
pub fn candidates(name: &str, dirs: &[PathBuf], extensions: &[String]) -> Vec<PathBuf> {
    let has_extension = Path::new(name).extension().is_some();
    let mut found = Vec::new();
    for dir in dirs {
        if extensions.is_empty() || has_extension {
            found.push(dir.join(name));
        }
        for extension in extensions {
            found.push(dir.join(format!("{name}{extension}")));
        }
    }
    found
}

/// Runs `program` in `cwd` and captures its output. Stderr is discarded.
pub fn capture(program: &OsStr, args: &[&str], cwd: &Path) -> Result<Output, String> {
    Command::new(program)
        .args(args)
        .current_dir(cwd)
        .stderr(Stdio::null())
        .output()
        .map_err(|error| format!("cannot run {}: {error}", program.to_string_lossy()))
}

/// Runs `program` and turns a non-zero exit into an error naming `what`.
pub fn run_checked(program: &OsStr, args: &[&str], cwd: &Path, what: &str) -> Result<(), String> {
    run_command_checked(Command::new(program).args(args).current_dir(cwd), what)
}

/// Runs a configured command with inherited stdio.
pub fn run_command_checked(command: &mut Command, what: &str) -> Result<(), String> {
    let status = command.status().map_err(|error| {
        format!(
            "cannot run {}: {error}",
            command.get_program().to_string_lossy()
        )
    })?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{what} failed ({})", describe(status)))
    }
}

/// `exit code 1` or `terminated by a signal`.
pub fn describe(status: ExitStatus) -> String {
    match status.code() {
        Some(code) => format!("exit code {code}"),
        None => "terminated by a signal".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dirs() -> Vec<PathBuf> {
        vec![PathBuf::from("a"), PathBuf::from("b")]
    }

    fn exts() -> Vec<String> {
        vec![".EXE".to_owned(), ".CMD".to_owned()]
    }

    #[test]
    fn extensions_are_tried_per_directory_in_pathext_order() {
        let found = candidates("pnpm", &dirs(), &exts());
        let expected: Vec<PathBuf> = ["a/pnpm.EXE", "a/pnpm.CMD", "b/pnpm.EXE", "b/pnpm.CMD"]
            .into_iter()
            .map(PathBuf::from)
            .collect();
        assert_eq!(found, expected);
    }

    #[test]
    fn a_name_with_an_extension_is_tried_as_is_first() {
        let found = candidates("pnpm.cmd", &dirs()[..1], &exts());
        assert_eq!(found[0], PathBuf::from("a/pnpm.cmd"));
        assert_eq!(found.len(), 3);
    }

    #[test]
    fn without_extensions_only_the_bare_name_is_tried() {
        let found = candidates("shellcheck", &dirs(), &[]);
        assert_eq!(
            found,
            [PathBuf::from("a/shellcheck"), PathBuf::from("b/shellcheck")]
        );
    }

    #[test]
    fn find_program_locates_cargo_and_rejects_nonsense() {
        assert!(find_program("cargo").is_some());
        assert!(find_program("definitely-not-a-real-program-xyz").is_none());
    }

    #[test]
    fn failed_commands_are_reported_with_their_label() {
        let cargo = cargo();
        let cwd = std::env::current_dir().unwrap();
        run_checked(&cargo, &["--version"], &cwd, "cargo version").unwrap();
        let error = run_checked(&cargo, &["no-such-subcommand-xyz"], &cwd, "bogus").unwrap_err();
        assert!(error.starts_with("bogus failed (exit code"), "{error}");
        let missing = run_checked(
            OsStr::new("definitely-not-a-real-program-xyz"),
            &[],
            &cwd,
            "bogus",
        );
        assert!(missing.unwrap_err().starts_with("cannot run"));
        let output = capture(&cargo, &["--version"], &cwd).unwrap();
        assert!(String::from_utf8_lossy(&output.stdout).starts_with("cargo "));
    }
}
