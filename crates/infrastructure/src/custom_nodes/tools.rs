//! The fixed `git`, `python` and `uv` command forms of the custom-node installer
//! (FR-BE-NODE-3/4, NFR-SEC-8).

mod installed;

pub use installed::{InstalledNode, InstalledNodes, NodeAction, NodeActionError};

use std::{
    collections::HashSet,
    ffi::OsString,
    io,
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
};

use application::{
    acquisition::PortFuture,
    custom_nodes::{
        InstallLine, LogSink, NodeWorkspace, Prepared, ResolvedRequirements, StepError, StepOk,
    },
};
use domain::custom_nodes::{
    ProtectedPackages, RequirementEntry, constraints_text, parse_requirements,
};
use serde::Deserialize;
use tokio::fs;

use super::{
    NodesConfig,
    process::{self, LOG_LINE_BYTES, LineSink, Run, Stream},
};
use crate::{command::CommandSpec, shared::redact::Redactor};

/// Largest requirements file read, in bytes.
const MAX_REQUIREMENTS_BYTES: u64 = 4 * 1024 * 1024;
/// How deep `-r` includes may nest.
const MAX_INCLUDE_DEPTH: usize = 10;
/// `uv pip list --format json` prints the whole package list on one line.
const PACKAGE_LIST_LINE_BYTES: usize = 4 * 1024 * 1024;

/// Runs the real `git`, the ComfyUI Python and `uv` for [`NodeWorkspace`].
pub struct ProcessNodeTools {
    custom_nodes: PathBuf,
    git: PathBuf,
    python: PathBuf,
    uv: PathBuf,
    redactor: Arc<Redactor>,
    /// The manager's environment when this was built; `CommandSpec` filters it per command.
    env: Vec<(OsString, OsString)>,
}

impl ProcessNodeTools {
    /// Tools that inherit the allow-listed part of the manager's current environment.
    pub fn new(config: &NodesConfig, redactor: Arc<Redactor>) -> Self {
        Self::with_env(config, redactor, std::env::vars_os().collect())
    }

    /// Tools that take `env` as the manager's environment.
    pub fn with_env(
        config: &NodesConfig,
        redactor: Arc<Redactor>,
        env: Vec<(OsString, OsString)>,
    ) -> Self {
        Self {
            custom_nodes: config.custom_nodes_dir.clone(),
            git: config.git.clone(),
            python: config.python.clone(),
            uv: config.uv.clone(),
            redactor,
            env,
        }
    }

    /// `custom_nodes/<repo>`, only for a plain single-component folder name.
    fn repo_dir(&self, repo: &str) -> Result<PathBuf, StepError> {
        if is_plain_name(repo) {
            Ok(self.custom_nodes.join(repo))
        } else {
            Err(StepError::new(format!(
                "'{repo}' is not a valid repository folder name."
            )))
        }
    }

    /// `custom_nodes/<repo>/<cwd>`, where `cwd` is a relative path of plain folder names.
    fn install_dir(&self, repo: &str, cwd: &str) -> Result<PathBuf, StepError> {
        let mut dir = self.repo_dir(repo)?;
        for part in cwd.split('/').filter(|part| !part.is_empty()) {
            if !is_plain_name(part) {
                return Err(StepError::new(format!(
                    "'{cwd}' is not a folder of {repo}."
                )));
            }
            dir.push(part);
        }
        Ok(dir)
    }

    async fn run(
        &self,
        spec: CommandSpec,
        step: &str,
        max_line: usize,
        on_line: LineSink<'_>,
    ) -> Result<StepOk, StepError> {
        let program = spec.program_name();
        let command = spec.into_command(self.env.iter().cloned());
        process::run(
            command,
            &Run {
                step,
                program: &program,
                max_line,
                redactor: &self.redactor,
            },
            on_line,
        )
        .await
    }
}

impl NodeWorkspace for ProcessNodeTools {
    fn prepare<'a>(&'a self, repo: &'a str) -> PortFuture<'a, Result<Prepared, StepError>> {
        Box::pin(async move {
            let dir = self.repo_dir(repo)?;
            match fs::symlink_metadata(&dir).await {
                Ok(_) => return Ok(Prepared::AlreadyInstalled),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(StepError::new(format!("Could not inspect {repo}: {error}")));
                }
            }
            fs::create_dir_all(&self.custom_nodes)
                .await
                .map_err(|error| {
                    StepError::new(format!("Could not create the custom_nodes folder: {error}"))
                })?;
            match fs::create_dir(&dir).await {
                Ok(()) => Ok(Prepared::Created),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    Ok(Prepared::AlreadyInstalled)
                }
                Err(error) => Err(StepError::new(format!(
                    "Could not create the folder for {repo}: {error}"
                ))),
            }
        })
    }

    fn clone_repo<'a>(
        &'a self,
        url: &'a str,
        repo: &'a str,
        log: LogSink<'a>,
    ) -> PortFuture<'a, Result<StepOk, StepError>> {
        Box::pin(async move {
            let dir = self.repo_dir(repo)?;
            let spec = CommandSpec::git(&self.git, &self.custom_nodes)
                .args(["clone", "--depth=1", "--single-branch", "--no-tags", "--"])
                .arg(url)
                .arg(&dir);
            let sink = |_: Stream, line: String| log(line);
            self.run(spec, "git clone", LOG_LINE_BYTES, &sink).await
        })
    }

    fn has_root_file<'a>(&'a self, repo: &'a str, name: &'a str) -> PortFuture<'a, bool> {
        Box::pin(async move {
            let Ok(dir) = self.repo_dir(repo) else {
                return false;
            };
            // A symlink is not a root file: it could point outside the repository.
            is_plain_name(name)
                && fs::symlink_metadata(dir.join(name))
                    .await
                    .is_ok_and(|metadata| metadata.is_file())
        })
    }

    fn run_install_py<'a>(
        &'a self,
        repo: &'a str,
        log: LogSink<'a>,
    ) -> PortFuture<'a, Result<StepOk, StepError>> {
        Box::pin(async move {
            let dir = self.repo_dir(repo)?;
            let spec = CommandSpec::new(&self.python, dir)
                .arg("install.py")
                .virtual_env_of(&self.python);
            let sink = |_: Stream, line: String| log(line);
            self.run(spec, "install.py", LOG_LINE_BYTES, &sink).await
        })
    }

    fn read_requirements<'a>(
        &'a self,
        repo: &'a str,
    ) -> PortFuture<'a, Result<ResolvedRequirements, StepError>> {
        Box::pin(async move {
            let dir = self.repo_dir(repo)?;
            tokio::task::spawn_blocking(move || resolve_requirements(&dir))
                .await
                .map_err(|error| {
                    StepError::new(format!("Could not read the requirements: {error}"))
                })?
        })
    }

    fn installed_versions<'a>(
        &'a self,
        repo: &'a str,
        names: &'a [&'a str],
    ) -> PortFuture<'a, Result<Vec<(String, String)>, StepError>> {
        Box::pin(async move {
            let dir = self.repo_dir(repo)?;
            let spec = CommandSpec::new(&self.uv, dir)
                .args(["pip", "list", "--format", "json"])
                .virtual_env_of(&self.python);
            let stdout = Mutex::new(Vec::<String>::new());
            let sink = |stream: Stream, line: String| {
                if stream == Stream::Stdout {
                    stdout
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(line);
                }
            };
            self.run(spec, "uv pip list", PACKAGE_LIST_LINE_BYTES, &sink)
                .await?;
            let lines = stdout.into_inner().unwrap_or_else(PoisonError::into_inner);
            parse_package_list(&lines, names)
        })
    }

    fn install_line<'a>(
        &'a self,
        repo: &'a str,
        line: InstallLine,
        log: LogSink<'a>,
    ) -> PortFuture<'a, Result<StepOk, StepError>> {
        Box::pin(async move {
            let dir = self.install_dir(repo, &line.cwd)?;
            let mut spec = CommandSpec::new(&self.uv, dir)
                .args(["pip", "install"])
                .virtual_env_of(&self.python);
            // The temporary folder must outlive the command.
            let mut pins_dir = None;
            if !line.pins.is_empty() {
                let temp = tempfile::tempdir().map_err(|error| {
                    StepError::new(format!("Could not create the constraints file: {error}"))
                })?;
                let file = temp.path().join("constraints.txt");
                fs::write(&file, constraints_text(&line.pins))
                    .await
                    .map_err(|error| {
                        StepError::new(format!("Could not write the constraints file: {error}"))
                    })?;
                spec = spec.arg("-c").arg(&file);
                pins_dir = Some(temp);
            }
            for constraint in &line.constraints {
                spec = spec.arg("-c").arg(constraint);
            }
            spec = spec.args(&line.globals).args(&line.args);
            let sink = |_: Stream, text: String| log(text);
            let result = self
                .run(spec, "uv pip install", LOG_LINE_BYTES, &sink)
                .await;
            drop(pins_dir);
            result
        })
    }

    fn remove<'a>(&'a self, repo: &'a str) -> PortFuture<'a, Result<(), StepError>> {
        Box::pin(async move {
            let dir = self.repo_dir(repo)?;
            match fs::symlink_metadata(&dir).await {
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(StepError::new(format!("Could not inspect {repo}: {error}"))),
                // `symlink_metadata` reports a symlink as a symlink, never as a directory.
                Ok(metadata) if metadata.is_dir() => fs::remove_dir_all(&dir)
                    .await
                    .map_err(|error| StepError::new(format!("Could not remove {repo}: {error}"))),
                Ok(_) => Err(StepError::new(format!(
                    "{repo} is not a plain folder, so it was left untouched."
                ))),
            }
        })
    }
}

/// A name that is exactly one normal path component.
fn is_plain_name(name: &str) -> bool {
    let mut components = Path::new(name).components();
    matches!(
        (components.next(), components.next()),
        (Some(Component::Normal(_)), None)
    )
}

#[derive(Deserialize)]
struct Package {
    name: String,
    version: String,
}

/// The versions of `names` in the JSON that `uv pip list --format json` printed.
fn parse_package_list(
    lines: &[String],
    names: &[&str],
) -> Result<Vec<(String, String)>, StepError> {
    let json = lines
        .iter()
        .rev()
        .find(|line| line.starts_with('['))
        .ok_or_else(|| StepError::new("uv pip list returned no JSON."))?;
    let packages: Vec<Package> = serde_json::from_str(json).map_err(|error| {
        StepError::new(format!("uv pip list returned unreadable JSON: {error}"))
    })?;
    Ok(packages
        .into_iter()
        .filter_map(|package| {
            let name = ProtectedPackages::normalize(&package.name);
            names
                .contains(&name.as_str())
                .then_some((name, package.version))
        })
        .collect())
}

/// Parses the root `requirements.txt` and every `-r` include inside the repository.
fn resolve_requirements(repo_dir: &Path) -> Result<ResolvedRequirements, StepError> {
    let root = repo_dir.canonicalize().map_err(|error| {
        StepError::new(format!("Could not open the repository folder: {error}"))
    })?;
    let file = root.join("requirements.txt");
    if !std::fs::symlink_metadata(&file).is_ok_and(|metadata| metadata.is_file()) {
        return Err(StepError::new("requirements.txt is not a regular file."));
    }
    let mut resolver = Resolver {
        root: &root,
        seen: HashSet::new(),
        out: ResolvedRequirements::default(),
    };
    resolver.load(&file, 0)?;
    Ok(resolver.out)
}

struct Resolver<'a> {
    root: &'a Path,
    /// Canonical paths of the files read so far; a file is read once.
    seen: HashSet<PathBuf>,
    out: ResolvedRequirements,
}

impl Resolver<'_> {
    /// Reads `file` (canonical, inside the root) and adds its entries in order.
    fn load(&mut self, file: &Path, depth: usize) -> Result<(), StepError> {
        if !self.seen.insert(file.to_path_buf()) {
            return Ok(());
        }
        let text = read_text(file)?;
        let cwd = relative_dir(self.root, file);
        let base = file.parent().unwrap_or(self.root).to_path_buf();
        for entry in parse_requirements(&text) {
            match entry {
                RequirementEntry::Include(target) => self.include(&base, &target, depth),
                RequirementEntry::Constraint(value) => {
                    let target = constraint_target(&base, &value);
                    self.out
                        .entries
                        .push((cwd.clone(), RequirementEntry::Constraint(target)));
                }
                RequirementEntry::Warning(message) => self.out.warnings.push(message),
                other => self.out.entries.push((cwd.clone(), other)),
            }
        }
        Ok(())
    }

    fn include(&mut self, base: &Path, target: &str, depth: usize) {
        if depth >= MAX_INCLUDE_DEPTH {
            self.warn(format!(
                "Included requirements file nested too deeply: {target}"
            ));
            return;
        }
        let Some(file) = base
            .join(target)
            .canonicalize()
            .ok()
            .filter(|file| file.is_file())
        else {
            self.warn(format!("Included requirements file not found: {target}"));
            return;
        };
        if !file.starts_with(self.root) {
            self.warn(format!(
                "Included requirements file is outside the repository: {target}"
            ));
            return;
        }
        if let Err(error) = self.load(&file, depth + 1) {
            self.warn(format!("Could not read {target}: {}", error.message));
        }
    }

    fn warn(&mut self, message: String) {
        self.out.warnings.push(message);
    }
}

fn read_text(path: &Path) -> Result<String, StepError> {
    let name = path
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    let unreadable = |error: io::Error| StepError::new(format!("Could not read {name}: {error}"));
    if std::fs::metadata(path).map_err(unreadable)?.len() > MAX_REQUIREMENTS_BYTES {
        return Err(StepError::new(format!(
            "{name} is larger than {} MiB.",
            MAX_REQUIREMENTS_BYTES / (1024 * 1024)
        )));
    }
    let bytes = std::fs::read(path).map_err(unreadable)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// The folder of `file` relative to `root`, with `/` separators; empty for the root itself.
fn relative_dir(root: &Path, file: &Path) -> String {
    file.parent()
        .and_then(|parent| parent.strip_prefix(root).ok())
        .map(|relative| {
            relative
                .components()
                .filter_map(|part| match part {
                    Component::Normal(name) => Some(name.to_string_lossy().into_owned()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("/")
        })
        .unwrap_or_default()
}

/// A constraints URL as it is, or a constraints file as an absolute path.
fn constraint_target(base: &Path, value: &str) -> String {
    let lower = value.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        value.to_owned()
    } else {
        base.join(value).to_string_lossy().into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(list: &[&str]) -> Vec<String> {
        list.iter().map(|line| (*line).to_owned()).collect()
    }

    #[test]
    fn plain_names_are_one_normal_component() {
        for name in ["ComfyUI-GGUF", "a.b_c", "x.git"] {
            assert!(is_plain_name(name), "{name}");
        }
        for name in ["", ".", "..", "a/b", "/abs", "a/..", "../a"] {
            assert!(!is_plain_name(name), "{name}");
        }
    }

    #[test]
    fn the_package_list_keeps_normalized_protected_names_from_the_last_json_line() {
        let parsed = parse_package_list(
            &lines(&[
                "warning: ignored",
                r#"[{"name":"Torch","version":"2.10.0"},{"name":"six","version":"1"},{"name":"NumPy","version":"2.2.6"}]"#,
            ]),
            &["numpy", "torch"],
        )
        .unwrap();
        assert_eq!(
            parsed,
            [
                ("torch".to_owned(), "2.10.0".to_owned()),
                ("numpy".to_owned(), "2.2.6".to_owned())
            ]
        );
        assert!(
            parse_package_list(&lines(&["no json here"]), &["torch"])
                .unwrap_err()
                .message
                .contains("no JSON")
        );
        assert!(
            parse_package_list(&lines(&["[oops"]), &["torch"])
                .unwrap_err()
                .message
                .contains("unreadable JSON")
        );
    }

    #[test]
    fn includes_resolve_inside_the_repository_with_their_own_folder() {
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path().join("repo");
        std::fs::create_dir_all(repo.join("sub")).unwrap();
        std::fs::write(
            repo.join("requirements.txt"),
            "six\n-r sub/more.txt\n-r sub/more.txt\n-r missing.txt\n-r ../outside.txt\n\
             -c pins.txt\n-c https://example.invalid/c.txt\n--index-url https://example.invalid/simple\n\
             --bogus\nrequests --hash=abc\n",
        )
        .unwrap();
        std::fs::write(repo.join("sub/more.txt"), "-r ../requirements.txt\nattrs\n").unwrap();
        std::fs::write(temp.path().join("outside.txt"), "secret-package\n").unwrap();

        let resolved = resolve_requirements(&repo).unwrap();
        let root = repo.canonicalize().unwrap();
        let spec = |cwd: &str, line: &str| {
            (
                cwd.to_owned(),
                RequirementEntry::Spec {
                    line: line.to_owned(),
                },
            )
        };
        assert_eq!(
            resolved.entries,
            [
                spec("", "six"),
                spec("sub", "attrs"),
                (
                    String::new(),
                    RequirementEntry::Constraint(
                        root.join("pins.txt").to_string_lossy().into_owned()
                    )
                ),
                (
                    String::new(),
                    RequirementEntry::Constraint("https://example.invalid/c.txt".to_owned())
                ),
                (
                    String::new(),
                    RequirementEntry::Global(lines(&[
                        "--index-url",
                        "https://example.invalid/simple"
                    ]))
                ),
                spec("", "requests"),
            ]
        );
        assert_eq!(
            resolved.warnings,
            [
                "Included requirements file not found: missing.txt",
                "Included requirements file is outside the repository: ../outside.txt",
                "Ignoring unsupported requirements option: --bogus",
                "Ignoring per-requirement options in: requests --hash=abc",
            ]
        );
    }

    #[test]
    fn includes_that_nest_too_deeply_are_reported() {
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(repo.join("requirements.txt"), "-r r1.txt\n").unwrap();
        for depth in 1..=12 {
            std::fs::write(
                repo.join(format!("r{depth}.txt")),
                format!("pkg{depth}\n-r r{}.txt\n", depth + 1),
            )
            .unwrap();
        }
        let resolved = resolve_requirements(&repo).unwrap();
        assert_eq!(resolved.entries.len(), MAX_INCLUDE_DEPTH);
        assert!(resolved.warnings[0].contains("nested too deeply"));
    }

    #[test]
    fn a_missing_or_oversized_root_file_is_an_error() {
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        assert!(
            resolve_requirements(&repo)
                .unwrap_err()
                .message
                .contains("regular file")
        );
        assert!(
            resolve_requirements(&temp.path().join("nope"))
                .unwrap_err()
                .message
                .contains("repository folder")
        );
        let size = usize::try_from(MAX_REQUIREMENTS_BYTES).unwrap() + 1;
        std::fs::write(repo.join("requirements.txt"), vec![b'a'; size]).unwrap();
        assert!(
            resolve_requirements(&repo)
                .unwrap_err()
                .message
                .contains("larger than 4 MiB")
        );
    }
}
