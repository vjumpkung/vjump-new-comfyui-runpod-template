//! Inspection and gated maintenance of existing node folders (FR-BE-NODE-8/9).

use application::custom_nodes::{InstallNodeDependencies, MaintenanceGate};
use domain::shared::SafeName;

use super::*;
use crate::catalog::public_url;

/// One folder in the enabled or disabled node directory.
pub struct InstalledNode {
    pub name: String,
    pub enabled: bool,
    pub remote: Option<String>,
    pub branch: Option<String>,
    pub commit: Option<String>,
    pub dirty: bool,
}

/// The requested change to one installed node.
#[derive(Clone, Copy)]
pub enum NodeAction {
    Enable,
    Disable,
    Update,
    Uninstall,
}

/// Why a node cannot be inspected or changed.
#[derive(Debug, thiserror::Error)]
pub enum NodeActionError {
    #[error("The custom node name is invalid.")]
    InvalidName,
    #[error("The custom node is not installed.")]
    NotFound,
    #[error("A node with the same name is already in the destination folder.")]
    Conflict,
    #[error("The node is not a Git checkout.")]
    NotGit,
    #[error("The checkout has local changes. Clean it before updating.")]
    Dirty,
    #[error("The checkout could not be updated by a fast-forward pull.")]
    Pull,
    #[error("The node was updated, but its dependencies could not be installed.")]
    Dependencies,
    #[error("The node folder or checkout could not be accessed.")]
    Unavailable,
}

/// The two installed-node folders and the shared ComfyUI maintenance gate.
#[derive(Clone)]
pub struct InstalledNodes {
    tools: Arc<ProcessNodeTools>,
    gate: Arc<dyn MaintenanceGate>,
}

impl InstalledNodes {
    /// Shares tool configuration and the gate with the install worker.
    pub fn new(tools: Arc<ProcessNodeTools>, gate: Arc<dyn MaintenanceGate>) -> Self {
        Self { tools, gate }
    }

    /// Lists plain folders from both locations, with redacted Git metadata.
    pub async fn list(&self) -> Result<Vec<InstalledNode>, NodeActionError> {
        let mut nodes = Vec::new();
        for enabled in [true, false] {
            let root = self.directory(enabled);
            if !directory(&root).await? {
                continue;
            }
            let mut entries = fs::read_dir(root).await.map_err(unavailable)?;
            while let Some(entry) = entries.next_entry().await.map_err(unavailable)? {
                let Ok(name) = entry.file_name().into_string() else {
                    continue;
                };
                if self.valid_name(&name) && entry.file_type().await.is_ok_and(|kind| kind.is_dir())
                {
                    nodes.push(self.describe(name, enabled, &entry.path()).await);
                }
            }
        }
        nodes.sort_by(|a, b| a.name.cmp(&b.name).then(b.enabled.cmp(&a.enabled)));
        Ok(nodes)
    }

    /// Applies a change under the gate. The caller can offer a runtime restart after success.
    pub async fn change(
        &self,
        name: String,
        action: NodeAction,
    ) -> Result<Option<InstalledNode>, NodeActionError> {
        if !self.valid_name(&name) {
            return Err(NodeActionError::InvalidName);
        }
        let _permit = self.gate.acquire().await;
        let enabled = self.existing(true, &name).await?;
        let disabled = self.existing(false, &name).await?;
        if enabled && disabled {
            return Err(NodeActionError::Conflict);
        }
        if !enabled && !disabled {
            return Err(NodeActionError::NotFound);
        }
        let current = self.directory(enabled).join(&name);
        match action {
            NodeAction::Enable | NodeAction::Disable => {
                let target_enabled = matches!(action, NodeAction::Enable);
                let parent = self.directory(target_enabled);
                let target = parent.join(&name);
                if enabled != target_enabled {
                    if !directory(&parent).await? {
                        match fs::create_dir(&parent).await {
                            Ok(()) => {}
                            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                                directory(&parent).await?;
                            }
                            Err(error) => return Err(unavailable(error)),
                        }
                    }
                    if fs::symlink_metadata(&target).await.is_ok() {
                        return Err(NodeActionError::Conflict);
                    }
                    fs::rename(&current, &target).await.map_err(unavailable)?;
                }
                Ok(Some(self.describe(name, target_enabled, &target).await))
            }
            NodeAction::Update => {
                self.update(&name, enabled, &current).await?;
                Ok(Some(self.describe(name, enabled, &current).await))
            }
            NodeAction::Uninstall => {
                fs::remove_dir_all(current).await.map_err(unavailable)?;
                Ok(None)
            }
        }
    }

    async fn update(&self, name: &str, enabled: bool, path: &Path) -> Result<(), NodeActionError> {
        if !directory(&path.join(".git")).await? {
            return Err(NodeActionError::NotGit);
        }
        if self.dirty(path).await? {
            return Err(NodeActionError::Dirty);
        }
        self.git(path, &["pull", "--ff-only"])
            .await
            .map_err(|_| NodeActionError::Pull)?;
        let tools = ProcessNodeTools {
            custom_nodes: self.directory(enabled),
            git: self.tools.git.clone(),
            python: self.tools.python.clone(),
            uv: self.tools.uv.clone(),
            redactor: Arc::clone(&self.tools.redactor),
            env: self.tools.env.clone(),
        };
        let log = |line: String| {
            tracing::debug!(node = name, "{}", tools.redactor.redact(&line));
        };
        let (_, failed) = InstallNodeDependencies::new(&tools)
            .execute(name, &log)
            .await
            .map_err(|_| NodeActionError::Dependencies)?;
        if !failed.is_empty() {
            return Err(NodeActionError::Dependencies);
        }
        Ok(())
    }

    async fn describe(&self, name: String, enabled: bool, path: &Path) -> InstalledNode {
        let mut node = InstalledNode {
            name,
            enabled,
            remote: None,
            branch: None,
            commit: None,
            dirty: false,
        };
        if directory(&path.join(".git")).await.unwrap_or(false) {
            let (remote, branch, commit, dirty) = tokio::join!(
                self.git(path, &["config", "--local", "--get", "remote.origin.url"]),
                self.git(path, &["symbolic-ref", "--quiet", "--short", "HEAD"]),
                self.git(path, &["rev-parse", "--verify", "HEAD"]),
                self.dirty(path),
            );
            node.remote = remote.ok().flatten().and_then(|remote| {
                // Keep public URL information, but omit SSH credentials and private query strings.
                let cleaned = self.tools.redactor.redact(&remote);
                if remote.starts_with("https://") || remote.starts_with("http://") {
                    Some(public_url(&self.tools.redactor, &remote))
                } else {
                    (cleaned == remote && !remote.contains(['@', '?', '#']))
                        .then(|| cleaned.into_owned())
                }
            });
            node.branch = branch.ok().flatten();
            node.commit = commit.ok().flatten();
            node.dirty = dirty.unwrap_or(true);
        }
        node
    }

    async fn dirty(&self, path: &Path) -> Result<bool, NodeActionError> {
        self.git(path, &["status", "--porcelain", "--untracked-files=normal"])
            .await
            .map(|line| line.is_some())
            .map_err(|_| NodeActionError::Unavailable)
    }

    async fn git(&self, path: &Path, args: &[&str]) -> Result<Option<String>, StepError> {
        let first = Mutex::new(None);
        let output = |stream, line| {
            if stream == Stream::Stdout {
                first
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .get_or_insert(line);
            }
        };
        let spec = CommandSpec::git(&self.tools.git, path)
            .env("GIT_OPTIONAL_LOCKS", "0")
            .args(["-c", "core.fsmonitor=false"])
            .args(args.iter().copied());
        self.tools.run(spec, "git", LOG_LINE_BYTES, &output).await?;
        Ok(first.into_inner().unwrap_or_else(PoisonError::into_inner))
    }

    fn valid_name(&self, name: &str) -> bool {
        !name.starts_with('.')
            && SafeName::try_from(name).is_ok()
            && self.tools.redactor.redact(name) == name
    }

    fn directory(&self, enabled: bool) -> PathBuf {
        if enabled {
            self.tools.custom_nodes.clone()
        } else {
            self.tools.custom_nodes.join(".disabled")
        }
    }

    async fn existing(&self, enabled: bool, name: &str) -> Result<bool, NodeActionError> {
        let parent = self.directory(enabled);
        if !directory(&parent).await? {
            return Ok(false);
        }
        directory(&parent.join(name)).await
    }
}

/// Reject links before allowing operations in an installed directory.
async fn directory(path: &Path) -> Result<bool, NodeActionError> {
    match fs::symlink_metadata(path).await {
        Ok(metadata) if metadata.is_dir() => Ok(true),
        Ok(_) => Err(NodeActionError::Unavailable),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(unavailable(error)),
    }
}

fn unavailable(_: io::Error) -> NodeActionError {
    NodeActionError::Unavailable
}
