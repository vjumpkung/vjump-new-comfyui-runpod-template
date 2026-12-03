//! The one builder for custom-node subprocesses (`01-architecture.md` section 7, D-46).
//!
//! The child gets an empty environment plus an allow-list copied from the manager's own, so
//! third-party code such as `install.py` never sees the manager's tokens (NFR-SEC-1, NFR-SEC-8).
//! Each child leads its own process group and dies with the manager.

use std::{
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    process::Stdio,
};

use tokio::process::{Child, Command};

/// Variables passed through by exact name.
const ALLOWED_NAMES: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "LANG",
    "LANGUAGE",
    "TZ",
    "TMPDIR",
    "VIRTUAL_ENV",
    "LD_LIBRARY_PATH",
    "PYTHONUNBUFFERED",
    "CMAKE_BUILD_PARALLEL_LEVEL",
    "MAX_JOBS",
    "CC",
    "CXX",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "REQUESTS_CA_BUNDLE",
    "CURL_CA_BUNDLE",
    "HF_HOME",
    "HF_HUB_CACHE",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "no_proxy",
];

/// Variables passed through by name prefix.
const ALLOWED_PREFIXES: &[&str] = &[
    "LC_", "UV_", "PIP_", "NV_", "NVIDIA_", "CUDA_", "TORCH_", "PYTORCH_",
];

/// A name containing any of these is never passed, even when the allow-list matches it.
const SECRET_MARKERS: &[&str] = &["TOKEN", "SECRET", "PASSWORD", "KEY"];

/// Whether a manager variable may reach a custom-node tool.
pub fn is_allowed_env(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    if upper.starts_with("RUNPOD_") || SECRET_MARKERS.iter().any(|marker| upper.contains(marker)) {
        return false;
    }
    ALLOWED_NAMES.contains(&name)
        || ALLOWED_PREFIXES
            .iter()
            .any(|prefix| name.starts_with(prefix))
}

/// One tool invocation: program, arguments, working directory and its own variables.
#[derive(Debug, Clone)]
pub struct CommandSpec {
    program: PathBuf,
    args: Vec<OsString>,
    cwd: PathBuf,
    env: Vec<(OsString, OsString)>,
}

impl CommandSpec {
    /// A command that runs `program` in `cwd`.
    pub fn new(program: impl Into<PathBuf>, cwd: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            cwd: cwd.into(),
            env: Vec::new(),
        }
    }

    /// `git` never prompts, and aborts a transfer that stays under 1 kB/s for 60 s.
    pub fn git(program: impl Into<PathBuf>, cwd: impl Into<PathBuf>) -> Self {
        Self::new(program, cwd)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_HTTP_LOW_SPEED_LIMIT", "1000")
            .env("GIT_HTTP_LOW_SPEED_TIME", "60")
    }

    /// Appends one argument.
    pub fn arg(mut self, arg: impl AsRef<OsStr>) -> Self {
        self.args.push(arg.as_ref().to_owned());
        self
    }

    /// Appends several arguments.
    pub fn args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        self.args
            .extend(args.into_iter().map(|arg| arg.as_ref().to_owned()));
        self
    }

    /// Sets one variable for the child, after the allow-list was applied.
    pub fn env(mut self, name: impl AsRef<OsStr>, value: impl AsRef<OsStr>) -> Self {
        self.env
            .push((name.as_ref().to_owned(), value.as_ref().to_owned()));
        self
    }

    /// Points `VIRTUAL_ENV` at the virtual environment that holds `python`
    /// (`/opt/venv/bin/python` gives `/opt/venv`). A bare program name leaves it alone.
    pub fn virtual_env_of(self, python: &Path) -> Self {
        match python
            .parent()
            .and_then(Path::parent)
            .filter(|dir| !dir.as_os_str().is_empty())
        {
            Some(venv) => self.env("VIRTUAL_ENV", venv),
            None => self,
        }
    }

    /// The program as shown in error messages.
    pub fn program_name(&self) -> String {
        self.program.to_string_lossy().into_owned()
    }

    /// The child's whole environment: the allowed part of `inherited`, then this command's own
    /// variables, which win.
    pub fn child_env<I>(&self, inherited: I) -> Vec<(OsString, OsString)>
    where
        I: IntoIterator<Item = (OsString, OsString)>,
    {
        let mut env: Vec<(OsString, OsString)> = inherited
            .into_iter()
            .filter(|(name, _)| name.to_str().is_some_and(is_allowed_env))
            .collect();
        for (name, value) in &self.env {
            env.retain(|(existing, _)| existing != name);
            env.push((name.clone(), value.clone()));
        }
        env
    }

    /// Builds the process: no stdin, piped output, its own process group, killed with the
    /// manager.
    pub fn into_command<I>(self, inherited: I) -> Command
    where
        I: IntoIterator<Item = (OsString, OsString)>,
    {
        let env = self.child_env(inherited);
        let mut command = Command::new(&self.program);
        command
            .args(&self.args)
            .current_dir(&self.cwd)
            .env_clear()
            .envs(env)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        command.process_group(0);
        #[cfg(target_os = "linux")]
        {
            let parent = std::process::id() as libc::pid_t;
            // SAFETY: the callback only uses non-allocating syscalls before exec.
            unsafe {
                command.pre_exec(move || {
                    if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL, 0, 0, 0) == -1 {
                        return Err(std::io::Error::last_os_error());
                    }
                    if libc::getppid() != parent {
                        return Err(std::io::Error::from_raw_os_error(libc::ESRCH));
                    }
                    Ok(())
                });
            }
        }
        command
    }
}

/// Kills the child's whole process group when dropped, unless the child was reaped first.
/// Dropping a `Child` kills only the child itself, and its helpers must not outlive a job.
#[cfg(unix)]
pub struct GroupGuard(Option<libc::pid_t>);

#[cfg(unix)]
impl GroupGuard {
    /// Guards the group led by `child`.
    pub fn new(child: &Child) -> Self {
        Self(child.id().and_then(|id| libc::pid_t::try_from(id).ok()))
    }

    /// Call once the child was reaped: its PID may be reused from then on.
    pub fn disarm(&mut self) {
        self.0 = None;
    }
}

#[cfg(unix)]
impl Drop for GroupGuard {
    fn drop(&mut self) {
        if let Some(pid) = self.0 {
            // SAFETY: the child leads its own group and was not reaped, so the PID is still
            // its own; `kill` has no memory-safety requirements.
            unsafe {
                libc::kill(-pid, libc::SIGKILL);
            }
        }
    }
}

/// There are no process groups on this platform.
#[cfg(not(unix))]
pub struct GroupGuard;

#[cfg(not(unix))]
impl GroupGuard {
    /// Guards nothing.
    pub fn new(_child: &Child) -> Self {
        Self
    }

    /// Does nothing.
    pub fn disarm(&mut self) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
        pairs
            .iter()
            .map(|(name, value)| (OsString::from(name), OsString::from(value)))
            .collect()
    }

    fn names(env: &[(OsString, OsString)]) -> Vec<String> {
        env.iter()
            .map(|(name, _)| name.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn only_allow_listed_names_pass_and_secret_like_names_never_do() {
        for name in [
            "PATH",
            "HOME",
            "LC_ALL",
            "UV_INDEX_URL",
            "UV_EXCLUDE",
            "PIP_INDEX_URL",
            "NVIDIA_VISIBLE_DEVICES",
            "CUDA_VISIBLE_DEVICES",
            "TORCH_CUDA_ARCH_LIST",
            "PYTORCH_CUDA_ALLOC_CONF",
            "HF_HOME",
            "http_proxy",
            "VIRTUAL_ENV",
        ] {
            assert!(is_allowed_env(name), "{name} should pass");
        }
        for name in [
            "HF_TOKEN",
            "HUGGINGFACE_TOKEN",
            "CIVITAI_TOKEN",
            "MANAGER_AUTH_TOKEN",
            "JUPYTER_TOKEN",
            "RUNPOD_POD_ID",
            "RUNPOD_API_KEY",
            "AWS_SECRET_ACCESS_KEY",
            "PIP_KEYRING_PROVIDER",
            "UV_INDEX_PASSWORD",
            "CUDA_API_KEY",
            "pip_token",
            "PUBLIC_KEY",
            "PRE_DOWNLOAD_MODEL_URL",
            "SSH_AUTH_SOCK",
            "PYTHONPATH",
        ] {
            assert!(!is_allowed_env(name), "{name} must be dropped");
        }
    }

    #[test]
    fn child_env_keeps_the_allowed_part_and_own_variables_win() {
        let spec = CommandSpec::git("git", ".").env("HOME", "/own-home");
        let child = spec.child_env(env(&[
            ("PATH", "/usr/bin"),
            ("HOME", "/root"),
            ("HF_TOKEN", "canary"),
            ("RUNPOD_POD_ID", "pod"),
            ("GIT_TERMINAL_PROMPT", "1"),
        ]));
        let find = |name: &str| {
            child
                .iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.to_string_lossy().into_owned())
        };
        assert_eq!(find("PATH").as_deref(), Some("/usr/bin"));
        assert_eq!(find("HOME").as_deref(), Some("/own-home"));
        assert_eq!(find("GIT_TERMINAL_PROMPT").as_deref(), Some("0"));
        assert_eq!(find("GIT_HTTP_LOW_SPEED_LIMIT").as_deref(), Some("1000"));
        assert_eq!(find("GIT_HTTP_LOW_SPEED_TIME").as_deref(), Some("60"));
        assert_eq!(find("HF_TOKEN"), None);
        assert_eq!(find("RUNPOD_POD_ID"), None);
        assert_eq!(names(&child).len(), 5);
    }

    #[test]
    fn the_virtual_env_comes_from_the_python_path() {
        let child = CommandSpec::new("uv", ".")
            .virtual_env_of(Path::new("/opt/venv/bin/python"))
            .child_env(env(&[("VIRTUAL_ENV", "/elsewhere")]));
        assert_eq!(
            child,
            vec![(OsString::from("VIRTUAL_ENV"), OsString::from("/opt/venv"))]
        );
        let untouched = CommandSpec::new("uv", ".")
            .virtual_env_of(Path::new("python3"))
            .child_env(env(&[("VIRTUAL_ENV", "/elsewhere")]));
        assert_eq!(
            untouched,
            vec![(OsString::from("VIRTUAL_ENV"), OsString::from("/elsewhere"))]
        );
    }

    #[test]
    fn the_program_name_is_the_configured_path() {
        let spec = CommandSpec::new("/usr/bin/git", ".")
            .arg("clone")
            .args(["--depth=1"]);
        assert_eq!(spec.program_name(), "/usr/bin/git");
        assert_eq!(spec.args.len(), 2);
    }
}
