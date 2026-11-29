//! `cargo xtask check`: the one command agents run (AGENTS.md section 5).
//!
//! Steps run in order and the first failure stops the run, naming the step. Windows can
//! skip shellcheck when it is unavailable. Linux CI runs the Unix-only tests and shellcheck.

use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};

use crate::{arch, proc, web};

/// Directory of the ts-rs generated contract types, relative to the repository root.
const CONTRACTS_DIR: &str = "web/src/shared/api/contracts";

/// Shell script directories checked by shellcheck, relative to the repository root.
const SHELL_DIRS: [&str; 2] = ["docker", "docker/test"];

/// The `pnpm --dir web ...` steps, in order.
const WEB_STEPS: [(&str, &str); 6] = [
    ("web:install", "install"),
    ("web:lint", "lint"),
    ("web:format", "format:check"),
    ("web:typecheck", "typecheck"),
    ("web:test", "test:coverage"),
    ("web:build", "build"),
];

struct Failure {
    step: String,
    message: String,
}

struct Runner<'a> {
    root: &'a Path,
    passed: usize,
    shellcheck_skipped: bool,
}

/// Runs every check and prints the summary line.
pub fn run(root: &Path) -> ExitCode {
    let mut runner = Runner::new(root);
    if !cfg!(unix) {
        println!("notice: Unix-only tests run in Linux CI or Docker");
    }
    match runner.run_all() {
        Ok(()) => {
            println!("{}", summary(runner.passed, runner.shellcheck_skipped));
            ExitCode::SUCCESS
        }
        Err(failure) => {
            eprintln!("check: step '{}' failed: {}", failure.step, failure.message);
            ExitCode::FAILURE
        }
    }
}

/// The final line of a successful run.
fn summary(passed: usize, shellcheck_skipped: bool) -> String {
    if shellcheck_skipped {
        format!("check: {passed} passed, 1 skipped (shellcheck)")
    } else {
        format!("check: all {passed} steps passed")
    }
}

impl<'a> Runner<'a> {
    fn new(root: &'a Path) -> Self {
        Self {
            root,
            passed: 0,
            shellcheck_skipped: false,
        }
    }

    fn run_all(&mut self) -> Result<(), Failure> {
        let cargo = proc::cargo();
        self.cargo(&cargo, "fmt", &["fmt", "--all", "--", "--check"])?;
        self.cargo(
            &cargo,
            "clippy",
            &[
                "clippy",
                "--workspace",
                "--all-targets",
                "--locked",
                "--",
                "-D",
                "warnings",
            ],
        )?;

        let generated = tempfile::tempdir().map_err(|error| {
            failure(
                "test",
                format!("cannot create temporary contract export directory: {error}"),
            )
        })?;
        self.step("test", |root| {
            proc::run_command_checked(
                Command::new(&cargo)
                    .args(["test", "--workspace", "--locked"])
                    .current_dir(root)
                    .env("TS_RS_EXPORT_DIR", generated.path()),
                "cargo test",
            )
        })?;
        self.step("contract-drift", |root| {
            compare_contracts(&root.join(CONTRACTS_DIR), generated.path())
        })?;

        self.step("arch", arch::run)?;

        self.llvm_cov(&cargo, "coverage-domain", "domain", "90")?;
        self.llvm_cov(&cargo, "coverage-application", "application", "80")?;
        self.shellcheck()?;
        self.web()
    }

    /// Runs one step: prints its name, counts it as passed, or returns its failure.
    fn step(
        &mut self,
        name: &str,
        action: impl FnOnce(&Path) -> Result<(), String>,
    ) -> Result<(), Failure> {
        println!("==> {name}");
        action(self.root).map_err(|message| failure(name, message))?;
        self.passed += 1;
        Ok(())
    }

    fn cargo(&mut self, cargo: &OsString, name: &str, args: &[&str]) -> Result<(), Failure> {
        self.step(name, |root| proc::run_checked(cargo, args, root, name))
    }

    fn llvm_cov(
        &mut self,
        cargo: &OsString,
        name: &str,
        package: &str,
        minimum: &str,
    ) -> Result<(), Failure> {
        self.cargo(
            cargo,
            name,
            &[
                "llvm-cov",
                "-p",
                package,
                "--locked",
                "--fail-under-lines",
                minimum,
            ],
        )
    }

    fn shellcheck(&mut self) -> Result<(), Failure> {
        let Some(shellcheck) = proc::find_program("shellcheck") else {
            if cfg!(windows) {
                println!(
                    "notice: skipping shellcheck on Windows: shellcheck was not found on PATH"
                );
                self.shellcheck_skipped = true;
                return Ok(());
            }
            return Err(failure(
                "shellcheck",
                "shellcheck was not found on PATH".to_owned(),
            ));
        };
        let scripts = shell_scripts(self.root);
        if scripts.is_empty() {
            return Err(failure("shellcheck", "no shell scripts found".to_owned()));
        }
        let files: Vec<&str> = scripts.iter().map(String::as_str).collect();
        self.step("shellcheck", |root| {
            proc::run_checked(shellcheck.as_os_str(), &files, root, "shellcheck")
        })
    }

    fn web(&mut self) -> Result<(), Failure> {
        web::require_package(self.root).map_err(|message| failure("web", message))?;
        let pnpm = web::pnpm().map_err(|message| failure("web:install", message))?;
        web::notice_node_version(self.root).map_err(|message| failure("web:install", message))?;
        for (name, script) in WEB_STEPS {
            let args: Vec<&str> = if script == "install" {
                vec!["--dir", "web", "install", "--frozen-lockfile"]
            } else {
                vec!["--dir", "web", script]
            };
            self.step(name, |root| proc::run_checked(&pnpm, &args, root, name))?;
        }
        Ok(())
    }
}

fn failure(step: &str, message: String) -> Failure {
    Failure {
        step: step.to_owned(),
        message,
    }
}

/// `docker/*.sh` and `docker/test/*.sh` as paths relative to `root`, sorted.
fn shell_scripts(root: &Path) -> Vec<String> {
    let mut scripts = Vec::new();
    for dir in SHELL_DIRS {
        let Ok(entries) = fs::read_dir(root.join(dir)) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|extension| extension == "sh") && path.is_file() {
                scripts.push(format!("{dir}/{}", entry.file_name().to_string_lossy()));
            }
        }
    }
    scripts.sort();
    scripts
}

/// Compares every generated file by relative path and exact bytes.
fn compare_contracts(checked_in: &Path, generated: &Path) -> Result<(), String> {
    let generated = contract_files(generated)?;
    if generated.is_empty() {
        return Err("the contract tests did not export any files".to_owned());
    }
    let checked_in = contract_files(checked_in)?;
    let mut changes = Vec::new();
    for (path, contents) in &generated {
        match checked_in.get(path) {
            None => changes.push(format!("missing {}", path.display())),
            Some(existing) if existing != contents => {
                changes.push(format!("changed {}", path.display()))
            }
            _ => {}
        }
    }
    for path in checked_in
        .keys()
        .filter(|path| !generated.contains_key(*path))
    {
        changes.push(format!("stale {}", path.display()));
    }
    if changes.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "contract types differ from a fresh export ({CONTRACTS_DIR}): {}",
            changes.join(", ")
        ))
    }
}

fn contract_files(dir: &Path) -> Result<BTreeMap<PathBuf, Vec<u8>>, String> {
    let mut files = Vec::new();
    collect_files(dir, dir, &mut files)?;
    files
        .into_iter()
        .map(|relative| {
            let path = dir.join(&relative);
            let contents = fs::read(&path)
                .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
            Ok((relative, contents))
        })
        .collect()
}

fn collect_files(base: &Path, dir: &Path, files: &mut Vec<PathBuf>) -> Result<(), String> {
    let read_error = |error| format!("cannot read {}: {error}", dir.display());
    let entries = fs::read_dir(dir).map_err(read_error)?;
    for entry in entries {
        let entry = entry.map_err(read_error)?;
        let path = entry.path();
        if entry.file_type().map_err(read_error)?.is_dir() {
            collect_files(base, &path, files)?;
        } else if let Ok(relative) = path.strip_prefix(base) {
            files.push(relative.to_owned());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_reports_whether_shellcheck_ran() {
        assert_eq!(summary(14, false), "check: all 14 steps passed");
        assert_eq!(
            summary(13, true),
            "check: 13 passed, 1 skipped (shellcheck)"
        );
    }

    #[test]
    fn steps_count_and_the_first_failure_names_the_step() {
        let mut runner = Runner::new(Path::new("."));
        runner.step("one", |_| Ok(())).ok().unwrap();
        runner.step("two", |_| Ok(())).ok().unwrap();
        let error = runner
            .step("three", |_| Err("boom".to_owned()))
            .err()
            .unwrap();
        assert_eq!(
            (error.step.as_str(), error.message.as_str()),
            ("three", "boom")
        );
        assert_eq!(runner.passed, 2);
    }

    #[test]
    fn contract_drift_detects_changed_bytes_and_missing_and_stale_paths() {
        let checked_in = tempfile::tempdir().unwrap();
        let generated = tempfile::tempdir().unwrap();
        let checked_in = checked_in.path();
        let generated = generated.path();

        assert_eq!(
            compare_contracts(checked_in, generated).unwrap_err(),
            "the contract tests did not export any files"
        );

        for dir in [checked_in, generated] {
            fs::create_dir(dir.join("sub")).unwrap();
            fs::write(dir.join("a.ts"), b"export type A = 1;\n").unwrap();
            fs::write(dir.join("sub").join("b.ts"), b"export type B = 2;\n").unwrap();
        }
        compare_contracts(checked_in, generated).unwrap();

        fs::write(checked_in.join("a.ts"), b"export type A = 1;\r\n").unwrap();
        fs::rename(
            checked_in.join("sub").join("b.ts"),
            checked_in.join("retired.ts"),
        )
        .unwrap();
        let error = compare_contracts(checked_in, generated).unwrap_err();
        let missing = Path::new("sub").join("b.ts");
        assert!(
            error.contains(&format!(
                "changed a.ts, missing {}, stale retired.ts",
                missing.display()
            )),
            "{error}"
        );
    }

    #[test]
    fn shell_scripts_lists_both_directories_sorted() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir_all(root.join("docker").join("test")).unwrap();
        fs::write(root.join("docker").join("start.sh"), "").unwrap();
        fs::write(root.join("docker").join("config.ini"), "").unwrap();
        fs::write(root.join("docker").join("test").join("smoke.sh"), "").unwrap();
        fs::create_dir_all(root.join("docker").join("dir.sh")).unwrap();
        assert_eq!(
            shell_scripts(root),
            ["docker/start.sh", "docker/test/smoke.sh"]
        );
        assert!(shell_scripts(&root.join("nowhere")).is_empty());
    }

    #[test]
    fn the_web_steps_run_install_first_and_build_last() {
        assert_eq!(WEB_STEPS[0], ("web:install", "install"));
        assert_eq!(WEB_STEPS[5], ("web:build", "build"));
        let scripts: Vec<&str> = WEB_STEPS.iter().map(|(_, script)| *script).collect();
        assert_eq!(
            scripts,
            [
                "install",
                "lint",
                "format:check",
                "typecheck",
                "test:coverage",
                "build"
            ]
        );
    }
}
