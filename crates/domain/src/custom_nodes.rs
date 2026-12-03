//! Custom-node install jobs: repository URL rules, the job and item state machines, the
//! protected-package policy and the `requirements.txt` parser (FR-BE-NODE).

use std::collections::VecDeque;

use thiserror::Error;

use crate::shared::SafeName;

/// Most jobs kept in the history. Only finished jobs are pruned.
pub const MAX_JOBS: usize = 20;

/// Most log lines kept for one item. The oldest lines are dropped first.
pub const MAX_LOG_LINES: usize = 200;

/// Most URLs in one job.
pub const MAX_URLS: usize = 100;

/// Message of a job and its unfinished items after a manager restart (FR-BE-NODE-7).
pub const INTERRUPTED_MESSAGE: &str = "interrupted by manager restart";

/// Number of failed requirement lines named in a summary before "and K more".
const SUMMARY_LINES: usize = 5;

/// Lifecycle of an install job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeJobStatus {
    /// Waiting for the maintenance gate or an earlier job.
    Queued,
    /// Installing its repositories.
    Running,
    /// No item failed.
    Completed,
    /// Some items failed and some did not.
    Partial,
    /// Every item failed, or the job was interrupted.
    Failed,
}

/// Lifecycle of one repository inside a job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeItemStatus {
    /// Waiting for its turn.
    Queued,
    /// Cloning or installing dependencies.
    Installing,
    /// Cloned and its dependencies were handled.
    Installed,
    /// The destination folder already existed.
    AlreadyInstalled,
    /// An error stopped the item.
    Failed,
}

impl NodeItemStatus {
    /// Whether the item can no longer change.
    pub const fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Installed | Self::AlreadyInstalled | Self::Failed
        )
    }
}

/// How the dependencies of an installed repository were handled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DependencyMethod {
    /// The repository has neither `install.py` nor `requirements.txt`. Wire value `none`.
    NoDependencies,
    /// `install.py` ran and there is no `requirements.txt`.
    InstallPy,
    /// `requirements.txt` was installed line by line. It wins over `install.py`.
    RequirementsTxt,
}

/// Why a string is not a [`RepoUrl`]. The messages are the item failure texts users see.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RepoUrlError {
    /// The scheme is missing or is neither `https` nor `http`.
    #[error("Repository URL must use HTTPS.")]
    Scheme,
    /// The text contains whitespace or a control character.
    #[error("Repository URL must not contain whitespace or control characters.")]
    Whitespace,
    /// There is nothing between the scheme and the first `/`.
    #[error("Repository URL must include a host.")]
    MissingHost,
    /// The authority contains `@`.
    #[error("Repository URLs containing credentials are not supported.")]
    Credentials,
    /// The URL contains `?` or `#`.
    #[error("Repository URL must not contain a query or fragment.")]
    QueryOrFragment,
    /// Fewer than two non-empty path segments.
    #[error("Repository URL must have at least two path segments.")]
    PathSegments,
    /// The last segment is not a usable folder name.
    #[error("Repository URL does not contain a valid repository name.")]
    RepositoryName,
}

/// A validated git repository URL (FR-BE-NODE-2): `https://` (or `http://`) with a host, no
/// credentials, no query or fragment, at least two path segments and a repository name that is
/// a [`SafeName`] made of `[A-Za-z0-9._-]`. Nothing is percent-decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoUrl {
    url: String,
    repository: SafeName,
    insecure: bool,
}

impl RepoUrl {
    /// Validates `input` after trimming surrounding whitespace.
    pub fn parse(input: &str) -> Result<Self, RepoUrlError> {
        let url = input.trim();
        if url.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(RepoUrlError::Whitespace);
        }
        let (insecure, rest) = if let Some(rest) = strip_scheme(url, "https://") {
            (false, rest)
        } else if let Some(rest) = strip_scheme(url, "http://") {
            (true, rest)
        } else {
            return Err(RepoUrlError::Scheme);
        };
        let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
        if authority.is_empty() {
            return Err(RepoUrlError::MissingHost);
        }
        if authority.contains('@') {
            return Err(RepoUrlError::Credentials);
        }
        if url.contains(['?', '#']) {
            return Err(RepoUrlError::QueryOrFragment);
        }
        let segments: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
        let [_, .., last] = segments.as_slice() else {
            return Err(RepoUrlError::PathSegments);
        };
        let name = strip_git_suffix(last);
        if name.is_empty()
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
        {
            return Err(RepoUrlError::RepositoryName);
        }
        let repository = SafeName::new(name).map_err(|_| RepoUrlError::RepositoryName)?;
        Ok(Self {
            url: url.to_owned(),
            repository,
            insecure,
        })
    }

    /// The trimmed URL as supplied.
    pub fn as_str(&self) -> &str {
        &self.url
    }

    /// The destination folder name under `custom_nodes`.
    pub fn repository(&self) -> &SafeName {
        &self.repository
    }

    /// Whether the scheme is `http`, which is accepted for parity with a warning.
    pub const fn is_insecure(&self) -> bool {
        self.insecure
    }
}

fn strip_scheme<'a>(url: &'a str, scheme: &str) -> Option<&'a str> {
    let head = url.get(..scheme.len())?;
    head.eq_ignore_ascii_case(scheme)
        .then(|| &url[scheme.len()..])
}

/// Removes one trailing `.git`, ASCII case-insensitive.
fn strip_git_suffix(name: &str) -> &str {
    let bytes = name.as_bytes();
    match bytes.len().checked_sub(4) {
        Some(start) if bytes[start..].eq_ignore_ascii_case(b".git") => &name[..start],
        _ => name,
    }
}

/// A job or item operation that the state machine refuses.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum NodeJobError {
    /// A job needs 1 to [`MAX_URLS`] URLs.
    #[error("a job needs between 1 and {MAX_URLS} URLs, got {count}")]
    UrlCount {
        /// Number of URLs supplied.
        count: usize,
    },
    /// The job has no item at this position.
    #[error("the job has no item {index}")]
    NoSuchItem {
        /// Position that was asked for.
        index: u32,
    },
    /// The item cannot move between these states.
    #[error("item {index} cannot move from {from:?} to {to:?}")]
    InvalidTransition {
        /// Item position.
        index: u32,
        /// Current state.
        from: NodeItemStatus,
        /// Requested state.
        to: NodeItemStatus,
    },
    /// The job's state does not allow the operation.
    #[error("the job is {status:?}, which does not allow this")]
    InvalidJobState {
        /// Current job state.
        status: NodeJobStatus,
    },
    /// The job cannot finish while an item is still waiting or installing.
    #[error("item {index} has not finished")]
    ItemNotFinished {
        /// First unfinished item.
        index: u32,
    },
}

/// One repository of a job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeInstallItem {
    index: u32,
    url: String,
    repo: Result<RepoUrl, RepoUrlError>,
    status: NodeItemStatus,
    dependency_method: Option<DependencyMethod>,
    message: String,
    logs: VecDeque<String>,
    created_dir: bool,
    failed_requirements: bool,
}

impl NodeInstallItem {
    fn new(index: u32, url: String) -> Self {
        let repo = RepoUrl::parse(&url);
        Self {
            index,
            url,
            repo,
            status: NodeItemStatus::Queued,
            dependency_method: None,
            message: "Waiting to install.".to_owned(),
            logs: VecDeque::new(),
            created_dir: false,
            failed_requirements: false,
        }
    }

    /// Rebuilds a persisted item. The URL is parsed again, and no requirement failure is
    /// remembered.
    pub fn restore(
        index: u32,
        url: String,
        status: NodeItemStatus,
        dependency_method: Option<DependencyMethod>,
        message: String,
        logs: Vec<String>,
        created_dir: bool,
    ) -> Self {
        let mut item = Self::new(index, url);
        item.status = status;
        item.dependency_method = dependency_method;
        item.message = message;
        let skip = logs.len().saturating_sub(MAX_LOG_LINES);
        item.logs = logs.into_iter().skip(skip).collect();
        item.created_dir = created_dir;
        item
    }

    /// Position in the submitted list.
    pub const fn index(&self) -> u32 {
        self.index
    }

    /// The URL exactly as submitted.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// The validated URL, or why the submitted one is not valid.
    pub fn repo(&self) -> Result<&RepoUrl, &RepoUrlError> {
        self.repo.as_ref()
    }

    /// The repository folder name, or `None` when the URL is invalid.
    pub fn repository(&self) -> Option<&str> {
        self.repo
            .as_ref()
            .ok()
            .map(|repo| repo.repository().as_str())
    }

    /// Current state.
    pub const fn status(&self) -> NodeItemStatus {
        self.status
    }

    /// How dependencies were handled. `None` until the item is installed.
    pub const fn dependency_method(&self) -> Option<DependencyMethod> {
        self.dependency_method
    }

    /// Human-readable English status text.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// The most recent log lines, oldest first.
    pub const fn logs(&self) -> &VecDeque<String> {
        &self.logs
    }

    /// Whether this job created the destination folder.
    pub const fn created_dir(&self) -> bool {
        self.created_dir
    }

    fn label(&self) -> &str {
        self.repository().unwrap_or(&self.url)
    }

    fn move_to(&mut self, from: NodeItemStatus, to: NodeItemStatus) -> Result<(), NodeJobError> {
        if self.status != from {
            return Err(NodeJobError::InvalidTransition {
                index: self.index,
                from: self.status,
                to,
            });
        }
        self.status = to;
        Ok(())
    }
}

/// How the end-of-job ComfyUI restart went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestartOutcome {
    /// No restart was needed or possible.
    NotNeeded,
    /// ComfyUI was restarted.
    Restarted,
    /// The restart failed with this message.
    Failed(String),
}

/// A custom-node install job (aggregate): the list of repositories and its progress.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeInstallJob {
    id: String,
    status: NodeJobStatus,
    message: String,
    restarted: bool,
    created_at_ms: u64,
    items: Vec<NodeInstallItem>,
}

impl NodeInstallJob {
    /// Creates a queued job. Invalid URLs are kept: they fail when their turn comes, so the
    /// legacy clients still receive `202`.
    pub fn new(
        id: impl Into<String>,
        created_at_ms: u64,
        urls: Vec<String>,
    ) -> Result<Self, NodeJobError> {
        if urls.is_empty() || urls.len() > MAX_URLS {
            return Err(NodeJobError::UrlCount { count: urls.len() });
        }
        let count = urls.len();
        let items = urls
            .into_iter()
            .zip(0..)
            .map(|(url, index)| NodeInstallItem::new(index, url))
            .collect();
        Ok(Self {
            id: id.into(),
            status: NodeJobStatus::Queued,
            message: format!("Queued {count} custom node(s) for installation."),
            restarted: false,
            created_at_ms,
            items,
        })
    }

    /// Rebuilds a persisted job.
    pub fn restore(
        id: String,
        status: NodeJobStatus,
        message: String,
        restarted: bool,
        created_at_ms: u64,
        items: Vec<NodeInstallItem>,
    ) -> Self {
        Self {
            id,
            status,
            message,
            restarted,
            created_at_ms,
            items,
        }
    }

    /// Job ID.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Current state.
    pub const fn status(&self) -> NodeJobStatus {
        self.status
    }

    /// Human-readable English status text.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// Whether ComfyUI was restarted at the end of the job.
    pub const fn restarted(&self) -> bool {
        self.restarted
    }

    /// Creation time in epoch milliseconds.
    pub const fn created_at_ms(&self) -> u64 {
        self.created_at_ms
    }

    /// The items in submission order.
    pub fn items(&self) -> &[NodeInstallItem] {
        &self.items
    }

    /// Whether the job reached `completed`, `partial` or `failed`.
    pub const fn is_finished(&self) -> bool {
        matches!(
            self.status,
            NodeJobStatus::Completed | NodeJobStatus::Partial | NodeJobStatus::Failed
        )
    }

    /// Moves `queued` to `running`.
    pub fn start(&mut self) -> Result<(), NodeJobError> {
        if self.status != NodeJobStatus::Queued {
            return Err(NodeJobError::InvalidJobState {
                status: self.status,
            });
        }
        self.status = NodeJobStatus::Running;
        self.message = format!("Installing {} custom node(s).", self.items.len());
        Ok(())
    }

    fn item_mut(&mut self, index: u32) -> Result<&mut NodeInstallItem, NodeJobError> {
        usize::try_from(index)
            .ok()
            .and_then(|position| self.items.get_mut(position))
            .ok_or(NodeJobError::NoSuchItem { index })
    }

    /// `queued` to `installing`.
    pub fn item_installing(&mut self, index: u32) -> Result<(), NodeJobError> {
        let item = self.item_mut(index)?;
        item.move_to(NodeItemStatus::Queued, NodeItemStatus::Installing)?;
        item.message = "Installing...".to_owned();
        Ok(())
    }

    /// `installing` to `already_installed`. The dependency method stays unset.
    pub fn item_already_installed(&mut self, index: u32) -> Result<(), NodeJobError> {
        let item = self.item_mut(index)?;
        item.move_to(NodeItemStatus::Installing, NodeItemStatus::AlreadyInstalled)?;
        item.message = format!("Custom node '{}' is already installed.", item.label());
        Ok(())
    }

    /// `installing` to `installed`. `failed_lines` are the requirement lines that did not
    /// install; the node still counts as installed.
    pub fn item_installed(
        &mut self,
        index: u32,
        method: DependencyMethod,
        failed_lines: &[String],
    ) -> Result<(), NodeJobError> {
        let item = self.item_mut(index)?;
        item.move_to(NodeItemStatus::Installing, NodeItemStatus::Installed)?;
        item.dependency_method = Some(method);
        item.failed_requirements = !failed_lines.is_empty();
        item.message = if failed_lines.is_empty() {
            format!("Installed {}.", item.label())
        } else {
            format!(
                "Installed {}, but {} requirement(s) failed: {}",
                item.label(),
                failed_lines.len(),
                summarize_requirements(failed_lines)
            )
        };
        Ok(())
    }

    /// `installing` to `failed`.
    pub fn item_failed(
        &mut self,
        index: u32,
        message: impl Into<String>,
    ) -> Result<(), NodeJobError> {
        let item = self.item_mut(index)?;
        item.move_to(NodeItemStatus::Installing, NodeItemStatus::Failed)?;
        item.message = message.into();
        Ok(())
    }

    /// Records that the job created the item's destination folder.
    pub fn item_mark_created_dir(&mut self, index: u32) -> Result<(), NodeJobError> {
        self.item_mut(index)?.created_dir = true;
        Ok(())
    }

    /// Records that the destination folder was removed again, so a later recovery never
    /// deletes a folder that someone else created under the same name.
    pub fn item_clear_created_dir(&mut self, index: u32) -> Result<(), NodeJobError> {
        self.item_mut(index)?.created_dir = false;
        Ok(())
    }

    /// Appends a log line, dropping the oldest beyond [`MAX_LOG_LINES`].
    pub fn push_log(&mut self, index: u32, line: impl Into<String>) -> Result<(), NodeJobError> {
        let logs = &mut self.item_mut(index)?.logs;
        if logs.len() >= MAX_LOG_LINES {
            logs.pop_front();
        }
        logs.push_back(line.into());
        Ok(())
    }

    /// Ends a running job once every item is terminal (FR-BE-NODE-5): `failed` when every
    /// item failed, `completed` when none failed, otherwise `partial`.
    pub fn finish(&mut self, restart: RestartOutcome) -> Result<(), NodeJobError> {
        if self.status != NodeJobStatus::Running {
            return Err(NodeJobError::InvalidJobState {
                status: self.status,
            });
        }
        if let Some(item) = self.items.iter().find(|item| !item.status.is_terminal()) {
            return Err(NodeJobError::ItemNotFinished { index: item.index });
        }
        let count_of = |status: NodeItemStatus| {
            self.items
                .iter()
                .filter(|item| item.status == status)
                .count()
        };
        let installed = count_of(NodeItemStatus::Installed);
        let already = count_of(NodeItemStatus::AlreadyInstalled);
        let failed = count_of(NodeItemStatus::Failed);
        let with_failed_requirements = self
            .items
            .iter()
            .filter(|item| item.failed_requirements)
            .count();

        let mut message = format!(
            "Processed {} custom node(s): {installed} installed, {already} already installed, \
             {failed} failed.",
            self.items.len()
        );
        if with_failed_requirements > 0 {
            message.push_str(&format!(
                " {with_failed_requirements} installed node(s) have failed requirements."
            ));
        }
        match &restart {
            RestartOutcome::NotNeeded => {}
            RestartOutcome::Restarted => message.push_str(" ComfyUI was restarted."),
            RestartOutcome::Failed(error) => {
                message.push_str(&format!(" ComfyUI restart failed: {error}"));
            }
        }

        self.status = if failed == self.items.len() {
            NodeJobStatus::Failed
        } else if failed == 0 {
            NodeJobStatus::Completed
        } else {
            NodeJobStatus::Partial
        };
        self.message = message;
        self.restarted = restart == RestartOutcome::Restarted;
        Ok(())
    }

    /// Startup recovery (FR-BE-NODE-7). A `running` job becomes `failed` and its unfinished
    /// items fail too; a queued or finished job is left alone. Returns the position and
    /// repository name of every item whose folder the job created and that never reached
    /// `installed`, so the caller can remove the partial clone.
    pub fn recover_interrupted(&mut self) -> Vec<(u32, String)> {
        if self.status != NodeJobStatus::Running {
            return Vec::new();
        }
        self.status = NodeJobStatus::Failed;
        self.message = INTERRUPTED_MESSAGE.to_owned();
        let mut partial = Vec::new();
        for item in &mut self.items {
            if !item.status.is_terminal() {
                item.status = NodeItemStatus::Failed;
                item.message = INTERRUPTED_MESSAGE.to_owned();
            }
            if item.created_dir
                && item.status != NodeItemStatus::Installed
                && let Some(repository) = item.repository()
            {
                partial.push((item.index, repository.to_owned()));
            }
        }
        partial
    }
}

/// Removes the oldest finished jobs while there are more than `max`. `jobs` is ordered oldest
/// first. Queued and running jobs are never removed.
pub fn prune_jobs(jobs: &mut Vec<NodeInstallJob>, max: usize) {
    let mut position = 0;
    while jobs.len() > max && position < jobs.len() {
        if jobs[position].is_finished() {
            jobs.remove(position);
        } else {
            position += 1;
        }
    }
}

/// "a, b, c, d, e and K more": the first five lines, then how many were left out.
pub fn summarize_requirements(lines: &[String]) -> String {
    let shown = lines
        .iter()
        .take(SUMMARY_LINES)
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ");
    match lines.len().checked_sub(SUMMARY_LINES) {
        Some(more) if more > 0 => format!("{shown} and {more} more"),
        _ => shown,
    }
}

/// Packages that custom nodes must never install or change, so they cannot replace the
/// image's CUDA build of PyTorch (FR-BE-NODE-4).
#[derive(Debug, Clone, Copy)]
pub struct ProtectedPackages;

impl ProtectedPackages {
    /// Normalized names, in alphabetical order.
    pub const NAMES: [&'static str; 5] = [
        "numpy",
        "torch",
        "torchaudio",
        "torchvision",
        "transformers",
    ];

    /// Lowercases `name` and turns every run of `-`, `_` and `.` into one `-`.
    pub fn normalize(name: &str) -> String {
        let mut out = String::with_capacity(name.len());
        let mut in_separator = false;
        for c in name.chars() {
            if matches!(c, '-' | '_' | '.') {
                if !in_separator {
                    out.push('-');
                }
                in_separator = true;
            } else {
                in_separator = false;
                out.extend(c.to_lowercase());
            }
        }
        out
    }

    /// The protected package an already normalized `name` is, if any.
    pub fn find(name: &str) -> Option<&'static str> {
        Self::NAMES.into_iter().find(|protected| *protected == name)
    }

    /// The normalized package name a requirement refers to, if one can be read.
    ///
    /// Order: a `#egg=NAME` fragment, a `.whl` filename (unless the spec is a
    /// `name @ url` direct reference), then the leading name.
    pub fn requirement_name(spec: &str) -> Option<String> {
        if let Some(name) = egg_name(spec) {
            return Some(Self::normalize(name));
        }
        if !is_direct_reference(spec)
            && let Some(name) = wheel_name(spec)
        {
            return Some(Self::normalize(&name));
        }
        leading_name(spec).map(Self::normalize)
    }

    /// The protected package a requirement spec names, if it names one.
    pub fn protected_name(spec: &str) -> Option<&'static str> {
        Self::requirement_name(spec).and_then(|name| Self::find(&name))
    }
}

/// A deprecated package and the maintained package installed in its place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PackageReplacement {
    /// The normalized name of the deprecated package.
    pub deprecated: &'static str,
    /// The normalized name of the package installed instead.
    pub replacement: &'static str,
}

/// Deprecated packages that custom nodes must not install: the installer installs the
/// replacement instead (FR-BE-NODE-4, D-63). `nvidia-ml-py` provides the `pynvml` module.
#[derive(Debug, Clone, Copy)]
pub struct DeprecatedPackages;

impl DeprecatedPackages {
    /// `(deprecated, replacement)`, both normalized.
    const REPLACEMENTS: [(&'static str, &'static str); 1] = [("pynvml", "nvidia-ml-py")];

    /// The replacement for the deprecated package a requirement spec names, if it names one.
    pub fn replacement(spec: &str) -> Option<PackageReplacement> {
        let name = ProtectedPackages::requirement_name(spec)?;
        Self::REPLACEMENTS
            .into_iter()
            .find(|(deprecated, _)| *deprecated == name)
            .map(|(deprecated, replacement)| PackageReplacement {
                deprecated,
                replacement,
            })
    }
}

fn is_name_start(c: char) -> bool {
    c.is_ascii_alphanumeric()
}

fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')
}

/// `[A-Za-z0-9][A-Za-z0-9._-]*` at the start of `text`.
fn name_prefix(text: &str) -> Option<&str> {
    let first = text.chars().next()?;
    if !is_name_start(first) {
        return None;
    }
    let end = text.find(|c: char| !is_name_char(c)).unwrap_or(text.len());
    Some(&text[..end])
}

/// The name of the first `#egg=NAME` fragment.
fn egg_name(spec: &str) -> Option<&str> {
    spec.match_indices("#egg=")
        .find_map(|(position, marker)| name_prefix(&spec[position + marker.len()..]))
}

/// `name`, optional `[extras]`, then `@`: a PEP 508 direct reference.
fn is_direct_reference(spec: &str) -> bool {
    let Some(name) = name_prefix(spec) else {
        return false;
    };
    let mut rest = spec[name.len()..].trim_start();
    if let Some(after) = rest.strip_prefix('[') {
        let Some(close) = after.find(']') else {
            return false;
        };
        rest = after[close + 1..].trim_start();
    }
    rest.starts_with('@')
}

/// The package name of a wheel filename such as `torch-2.0-cp311-linux.whl`.
///
/// The filename is the leftmost run without `/`, `\` or whitespace that contains a `.whl`
/// followed by `?`, `#` or the end of the spec. The last such `.whl` of the run ends it.
fn wheel_name(spec: &str) -> Option<String> {
    let is_separator = |c: char| c == '/' || c == '\\' || c.is_whitespace();
    let mut start = 0;
    loop {
        let rest = &spec[start..];
        let length = rest.find(is_separator).unwrap_or(rest.len());
        let at_end = start + length == spec.len();
        if let Some(filename) = wheel_filename(&rest[..length], at_end) {
            let decoded = percent_decode(filename);
            return decoded.split('-').next().map(str::to_owned);
        }
        if at_end {
            return None;
        }
        start += length + rest[length..].chars().next().map_or(0, char::len_utf8);
    }
}

/// The part of `token` before its last `.whl` that is followed by `?`, `#` or, when the token
/// ends the spec, nothing.
fn wheel_filename(token: &str, at_end: bool) -> Option<&str> {
    let bytes = token.as_bytes();
    (1..=bytes.len().saturating_sub(4))
        .rev()
        .find_map(|position| {
            let tail = &bytes[position + 4..];
            let terminated = tail.first().is_some_and(|byte| matches!(byte, b'?' | b'#'))
                || (tail.is_empty() && at_end);
            (bytes[position..position + 4].eq_ignore_ascii_case(b".whl") && terminated)
                .then(|| &token[..position])
        })
}

/// Percent-decoding as `urllib.parse.unquote`: invalid sequences stay, invalid UTF-8 becomes
/// U+FFFD.
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let hex = |byte: u8| char::from(byte).to_digit(16);
        if bytes[index] == b'%'
            && let (Some(high), Some(low)) = (
                bytes.get(index + 1).copied().and_then(hex),
                bytes.get(index + 2).copied().and_then(hex),
            )
        {
            out.push(u8::try_from(high * 16 + low).unwrap_or(b'%'));
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The leading package name when it is followed by the end, whitespace or one of
/// `[ ( < > = ! ~ ; @ ,`.
fn leading_name(spec: &str) -> Option<&str> {
    let name = name_prefix(spec)?;
    match spec[name.len()..].chars().next() {
        None => Some(name),
        Some(c) if c.is_whitespace() || "[(<>=!~;@,".contains(c) => Some(name),
        Some(_) => None,
    }
}

/// One meaningful line of a `requirements.txt`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequirementEntry {
    /// A requirement specifier installed on its own.
    Spec {
        /// The specifier without per-requirement options.
        line: String,
    },
    /// `-e X`: installed as `-e X`.
    Editable(String),
    /// `-r X`: another requirements file, resolved by the adapter.
    Include(String),
    /// `-c X`: a constraints file or URL applied to every install.
    Constraint(String),
    /// Install arguments applied to every install, such as `["--index-url", "X"]`.
    Global(Vec<String>),
    /// A line that is ignored, with the reason shown in the log.
    Warning(String),
}

impl RequirementEntry {
    /// The text logged for an installable entry: the spec, or `-e X`.
    pub fn line(&self) -> Option<String> {
        match self {
            Self::Spec { line } => Some(line.clone()),
            Self::Editable(target) => Some(format!("-e {target}")),
            _ => None,
        }
    }

    /// The arguments appended to `uv pip install` for an installable entry.
    pub fn install_args(&self) -> Option<Vec<String>> {
        match self {
            Self::Spec { line } => Some(vec![line.clone()]),
            Self::Editable(target) => Some(vec!["-e".to_owned(), target.clone()]),
            _ => None,
        }
    }

    /// The protected package this entry would install, if it is one. Editable entries are
    /// checked through their `#egg=` fragment.
    pub fn protected_name(&self) -> Option<&'static str> {
        match self {
            Self::Spec { line } => ProtectedPackages::protected_name(line),
            Self::Editable(target) => ProtectedPackages::protected_name(target),
            _ => None,
        }
    }

    /// The maintained package installed instead of the deprecated one this entry names, if it
    /// names one. Editable entries are checked through their `#egg=` fragment.
    pub fn replacement(&self) -> Option<PackageReplacement> {
        match self {
            Self::Spec { line } => DeprecatedPackages::replacement(line),
            Self::Editable(target) => DeprecatedPackages::replacement(target),
            _ => None,
        }
    }
}

/// Parses the text of a `requirements.txt` into its entries, in order.
///
/// A leading BOM is ignored, trailing `\` joins lines, ` #` starts a comment (so `#egg=`
/// inside a URL survives) and options after ` --` on a requirement line are dropped with a
/// warning.
pub fn parse_requirements(text: &str) -> Vec<RequirementEntry> {
    requirement_lines(text)
        .into_iter()
        .flat_map(|line| parse_requirement_line(&line))
        .collect()
}

fn requirement_lines(text: &str) -> Vec<String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines = Vec::new();
    let mut pending = String::new();
    // The trailing sentinel flushes a file that ends with a continuation.
    for raw in normalized.split('\n').chain(std::iter::once("")) {
        let line = raw.trim_end();
        if let Some(joined) = line.strip_suffix('\\')
            && !line.trim_start().starts_with('#')
        {
            pending.push_str(joined);
            continue;
        }
        pending.push_str(line);
        let cleaned = strip_comment(&pending).trim();
        if !cleaned.is_empty() {
            lines.push(cleaned.to_owned());
        }
        pending.clear();
    }
    lines
}

/// Cuts the text at the first `#` that starts the line or follows whitespace.
fn strip_comment(text: &str) -> &str {
    let mut previous_is_space = true;
    for (position, c) in text.char_indices() {
        if c == '#' && previous_is_space {
            return &text[..position];
        }
        previous_is_space = c.is_whitespace();
    }
    text
}

fn parse_requirement_line(line: &str) -> Vec<RequirementEntry> {
    if !line.starts_with('-') {
        return parse_spec_line(line);
    }
    // `-rX` is accepted next to `-r X`.
    if let Some(path) = line.strip_prefix("-r")
        && path
            .chars()
            .next()
            .is_some_and(|c| !c.is_whitespace() && c != '=')
    {
        return vec![RequirementEntry::Include(path.trim().to_owned())];
    }
    let (flag, value) = split_option(line);
    let global = |name: &str| RequirementEntry::Global(vec![name.to_owned(), value.to_owned()]);
    let entry = match flag {
        "-r" | "--requirement" if !value.is_empty() => RequirementEntry::Include(value.to_owned()),
        "-c" | "--constraint" if !value.is_empty() => {
            RequirementEntry::Constraint(value.to_owned())
        }
        "-i" | "--index-url" if !value.is_empty() => global("--index-url"),
        "--extra-index-url" if !value.is_empty() => global("--extra-index-url"),
        "-f" | "--find-links" if !value.is_empty() => global("--find-links"),
        "--no-index" if value.is_empty() => RequirementEntry::Global(vec!["--no-index".to_owned()]),
        "--pre" if value.is_empty() => {
            RequirementEntry::Global(vec!["--prerelease=allow".to_owned()])
        }
        "-e" | "--editable" if !value.is_empty() => RequirementEntry::Editable(value.to_owned()),
        _ => RequirementEntry::Warning(format!("Ignoring unsupported requirements option: {line}")),
    };
    vec![entry]
}

/// A requirement line, with a warning when per-requirement options follow it.
fn parse_spec_line(line: &str) -> Vec<RequirementEntry> {
    let option_start = line.char_indices().find_map(|(position, c)| {
        (c.is_whitespace() && line[position + c.len_utf8()..].starts_with("--")).then_some(position)
    });
    let mut entries = Vec::new();
    let spec = match option_start {
        Some(position) => {
            entries.push(RequirementEntry::Warning(format!(
                "Ignoring per-requirement options in: {line}"
            )));
            line[..position].trim()
        }
        None => line,
    };
    entries.push(RequirementEntry::Spec {
        line: spec.to_owned(),
    });
    entries
}

/// Splits an option line into its flag and value: `--index-url=X`, `--index-url X` and
/// `-i X` all give the flag and `X`. A line that does not look like an option is its own flag.
fn split_option(line: &str) -> (&str, &str) {
    let dashes = if line.starts_with("--") { 2 } else { 1 };
    let rest = &line[dashes..];
    if !rest.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) {
        return (line, "");
    }
    let end = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
        .unwrap_or(rest.len());
    let after = &rest[end..];
    let value = after.trim_start().strip_prefix('=').unwrap_or(after);
    (&line[..dashes + end], value.trim())
}

/// The constraints file text that pins `name==version` for each pair.
pub fn constraints_text(pins: &[(String, String)]) -> String {
    pins.iter()
        .map(|(name, version)| format!("{name}=={version}\n"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(list: &[&str]) -> Vec<String> {
        list.iter().map(|text| (*text).to_owned()).collect()
    }

    fn make_job(urls: &[&str]) -> NodeInstallJob {
        NodeInstallJob::new("job", 1_000, strings(urls)).unwrap()
    }

    // --- RepoUrl ---

    #[test]
    fn accepts_github_style_urls() {
        for (input, repository) in [
            ("https://github.com/a/b", "b"),
            ("https://github.com/a/b.git", "b"),
            ("https://github.com/a/b.GIT", "b"),
            ("https://github.com/a/b/", "b"),
            ("https://github.com/a/b.git/", "b"),
            ("HTTPS://GitHub.com/a/ComfyUI-Foo_1.2", "ComfyUI-Foo_1.2"),
            ("https://gitlab.example.com/group/sub/repo.git", "repo"),
            ("https://github.com//a//b", "b"),
            ("https://host:8443/a/b", "b"),
            ("  https://github.com/a/b  ", "b"),
            ("https://github.com/a/.hidden", ".hidden"),
        ] {
            let repo = RepoUrl::parse(input).unwrap_or_else(|e| panic!("{input}: {e}"));
            assert_eq!(repo.repository().as_str(), repository, "{input}");
            assert_eq!(repo.as_str(), input.trim());
            assert!(!repo.is_insecure(), "{input}");
        }
    }

    #[test]
    fn http_is_accepted_and_flagged() {
        let repo = RepoUrl::parse("http://example.com/a/b.git").unwrap();
        assert!(repo.is_insecure());
        assert_eq!(repo.repository().as_str(), "b");
        assert!(
            RepoUrl::parse("HTTP://example.com/a/b")
                .unwrap()
                .is_insecure()
        );
    }

    #[test]
    fn rejects_other_schemes_and_empty_input() {
        for input in [
            "",
            "   ",
            "github.com/a/b",
            "ftp://example.com/a/b",
            "git://example.com/a/b",
            "ssh://git@example.com/a/b",
            "git@github.com:a/b.git",
            "file:///tmp/a/b",
            "https:/example.com/a/b",
            "ünicode://host/a/b",
            "ht",
        ] {
            assert_eq!(
                RepoUrl::parse(input),
                Err(RepoUrlError::Scheme),
                "{input:?}"
            );
        }
        assert_eq!(
            RepoUrlError::Scheme.to_string(),
            "Repository URL must use HTTPS."
        );
    }

    #[test]
    fn rejects_whitespace_and_control_characters_inside() {
        for input in [
            "https://github.com/a/b c",
            "https://github.com/a /b",
            "https://github.com/a/b\tc",
            "https://github.com/a/b\nc",
            "https://github.com/a/b\0",
            "https://github.com/a/b\u{a0}c",
        ] {
            assert_eq!(
                RepoUrl::parse(input),
                Err(RepoUrlError::Whitespace),
                "{input:?}"
            );
        }
    }

    #[test]
    fn rejects_missing_host_and_credentials() {
        for input in ["https:///a/b", "https://", "HTTP://"] {
            assert_eq!(
                RepoUrl::parse(input),
                Err(RepoUrlError::MissingHost),
                "{input}"
            );
        }
        for input in [
            "https://user@github.com/a/b",
            "https://user:pass@github.com/a/b",
            "https://token@github.com",
            "https://@github.com/a/b",
        ] {
            assert_eq!(
                RepoUrl::parse(input),
                Err(RepoUrlError::Credentials),
                "{input}"
            );
        }
        assert_eq!(
            RepoUrlError::Credentials.to_string(),
            "Repository URLs containing credentials are not supported."
        );
        assert_eq!(
            RepoUrlError::MissingHost.to_string(),
            "Repository URL must include a host."
        );
    }

    #[test]
    fn rejects_query_and_fragment_anywhere() {
        for input in [
            "https://github.com/a/b?x=1",
            "https://github.com/a/b#frag",
            "https://github.com/a/b.git?ref=main",
            "https://github.com/a?b/c",
            "https://github.com?x/a/b",
        ] {
            assert_eq!(
                RepoUrl::parse(input),
                Err(RepoUrlError::QueryOrFragment),
                "{input}"
            );
        }
    }

    #[test]
    fn needs_two_path_segments() {
        for input in [
            "https://github.com",
            "https://github.com/",
            "https://github.com/a",
            "https://github.com/a/",
            "https://github.com///a",
        ] {
            assert_eq!(
                RepoUrl::parse(input),
                Err(RepoUrlError::PathSegments),
                "{input}"
            );
        }
    }

    #[test]
    fn rejects_invalid_repository_names() {
        for input in [
            "https://github.com/a/.git",
            "https://github.com/a/..",
            "https://github.com/a/.",
            "https://github.com/a/b%20c",
            "https://github.com/a/b%2e",
            "https://github.com/a/b@v1",
            "https://github.com/a/b:c",
            "https://github.com/a/b\\c",
            "https://github.com/a/b.",
            "https://github.com/a/con",
            "https://github.com/a/NUL.git",
            "https://github.com/a/ไทย",
            "https://github.com/a/b~1",
            "https://github.com/a/b.git.git.",
        ] {
            assert_eq!(
                RepoUrl::parse(input),
                Err(RepoUrlError::RepositoryName),
                "{input}"
            );
        }
        // Only one `.git` is removed.
        assert_eq!(
            RepoUrl::parse("https://github.com/a/b.git.git")
                .unwrap()
                .repository()
                .as_str(),
            "b.git"
        );
    }

    #[test]
    fn error_messages_are_the_failure_texts() {
        assert_eq!(
            RepoUrlError::Whitespace.to_string(),
            "Repository URL must not contain whitespace or control characters."
        );
        assert_eq!(
            RepoUrlError::QueryOrFragment.to_string(),
            "Repository URL must not contain a query or fragment."
        );
        assert_eq!(
            RepoUrlError::PathSegments.to_string(),
            "Repository URL must have at least two path segments."
        );
        assert_eq!(
            RepoUrlError::RepositoryName.to_string(),
            "Repository URL does not contain a valid repository name."
        );
    }

    // --- job creation and the state machine ---

    #[test]
    fn creates_a_queued_job_and_keeps_invalid_urls() {
        let job = make_job(&["https://github.com/a/b.git", "ftp://nope/x/y"]);
        assert_eq!(job.id(), "job");
        assert_eq!(job.status(), NodeJobStatus::Queued);
        assert_eq!(job.message(), "Queued 2 custom node(s) for installation.");
        assert!(!job.restarted());
        assert_eq!(job.created_at_ms(), 1_000);
        assert!(!job.is_finished());
        assert_eq!(job.items().len(), 2);

        let first = &job.items()[0];
        assert_eq!(first.index(), 0);
        assert_eq!(first.url(), "https://github.com/a/b.git");
        assert_eq!(first.repository(), Some("b"));
        assert!(first.repo().is_ok());
        assert_eq!(first.status(), NodeItemStatus::Queued);
        assert_eq!(first.dependency_method(), None);
        assert_eq!(first.message(), "Waiting to install.");
        assert!(first.logs().is_empty());
        assert!(!first.created_dir());

        let second = &job.items()[1];
        assert_eq!(second.index(), 1);
        assert_eq!(second.repository(), None);
        assert_eq!(second.repo().unwrap_err(), &RepoUrlError::Scheme);
        assert_eq!(second.status(), NodeItemStatus::Queued);
        assert_eq!(second.message(), "Waiting to install.");
    }

    #[test]
    fn url_count_is_one_to_one_hundred() {
        assert_eq!(
            NodeInstallJob::new("j", 0, Vec::new()),
            Err(NodeJobError::UrlCount { count: 0 })
        );
        let many = vec!["https://github.com/a/b".to_owned(); 101];
        assert_eq!(
            NodeInstallJob::new("j", 0, many),
            Err(NodeJobError::UrlCount { count: 101 })
        );
        let limit = vec!["https://github.com/a/b".to_owned(); 100];
        assert!(NodeInstallJob::new("j", 0, limit).is_ok());
        assert_eq!(
            NodeJobError::UrlCount { count: 0 }.to_string(),
            "a job needs between 1 and 100 URLs, got 0"
        );
    }

    #[test]
    fn start_moves_queued_to_running_once() {
        let mut job = make_job(&["https://github.com/a/b", "https://github.com/a/c"]);
        job.start().unwrap();
        assert_eq!(job.status(), NodeJobStatus::Running);
        assert_eq!(job.message(), "Installing 2 custom node(s).");
        assert_eq!(
            job.start(),
            Err(NodeJobError::InvalidJobState {
                status: NodeJobStatus::Running
            })
        );
    }

    #[test]
    fn item_follows_queued_installing_terminal() {
        let mut job = make_job(&["https://github.com/a/b"]);
        job.item_installing(0).unwrap();
        assert_eq!(job.items()[0].status(), NodeItemStatus::Installing);
        assert_eq!(job.items()[0].message(), "Installing...");

        job.item_installed(0, DependencyMethod::InstallPy, &[])
            .unwrap();
        let item = &job.items()[0];
        assert_eq!(item.status(), NodeItemStatus::Installed);
        assert_eq!(item.dependency_method(), Some(DependencyMethod::InstallPy));
        assert_eq!(item.message(), "Installed b.");
    }

    #[test]
    fn transitions_outside_the_machine_are_refused() {
        let mut job = make_job(&["https://github.com/a/b"]);
        let queued_to = |to| NodeJobError::InvalidTransition {
            index: 0,
            from: NodeItemStatus::Queued,
            to,
        };
        assert_eq!(
            job.item_already_installed(0),
            Err(queued_to(NodeItemStatus::AlreadyInstalled))
        );
        assert_eq!(
            job.item_installed(0, DependencyMethod::NoDependencies, &[]),
            Err(queued_to(NodeItemStatus::Installed))
        );
        assert_eq!(
            job.item_failed(0, "x"),
            Err(queued_to(NodeItemStatus::Failed))
        );

        job.item_installing(0).unwrap();
        assert_eq!(
            job.item_installing(0),
            Err(NodeJobError::InvalidTransition {
                index: 0,
                from: NodeItemStatus::Installing,
                to: NodeItemStatus::Installing,
            })
        );
        job.item_failed(0, "boom").unwrap();
        assert_eq!(job.items()[0].message(), "boom");
        assert_eq!(job.items()[0].dependency_method(), None);
        for result in [
            job.item_installing(0),
            job.item_already_installed(0),
            job.item_installed(0, DependencyMethod::NoDependencies, &[]),
            job.item_failed(0, "again"),
        ] {
            assert!(matches!(
                result,
                Err(NodeJobError::InvalidTransition {
                    from: NodeItemStatus::Failed,
                    ..
                })
            ));
        }
        assert!(
            NodeJobError::InvalidTransition {
                index: 0,
                from: NodeItemStatus::Failed,
                to: NodeItemStatus::Queued,
            }
            .to_string()
            .contains("cannot move")
        );
    }

    #[test]
    fn unknown_item_is_an_error() {
        let mut job = make_job(&["https://github.com/a/b"]);
        assert_eq!(
            job.item_installing(1),
            Err(NodeJobError::NoSuchItem { index: 1 })
        );
        assert_eq!(
            job.push_log(5, "x"),
            Err(NodeJobError::NoSuchItem { index: 5 })
        );
        assert_eq!(
            job.item_mark_created_dir(9),
            Err(NodeJobError::NoSuchItem { index: 9 })
        );
        assert_eq!(
            NodeJobError::NoSuchItem { index: 9 }.to_string(),
            "the job has no item 9"
        );
    }

    #[test]
    fn already_installed_message_names_the_folder_and_leaves_the_method_unset() {
        let mut job = make_job(&["https://github.com/a/ComfyUI-Foo.git"]);
        job.item_installing(0).unwrap();
        job.item_already_installed(0).unwrap();
        let item = &job.items()[0];
        assert_eq!(item.status(), NodeItemStatus::AlreadyInstalled);
        assert_eq!(item.dependency_method(), None);
        assert_eq!(
            item.message(),
            "Custom node 'ComfyUI-Foo' is already installed."
        );
    }

    #[test]
    fn installed_message_lists_failed_requirements() {
        let mut job = make_job(&["https://github.com/a/b"]);
        job.item_installing(0).unwrap();
        job.item_installed(
            0,
            DependencyMethod::RequirementsTxt,
            &strings(&["one", "two"]),
        )
        .unwrap();
        assert_eq!(
            job.items()[0].message(),
            "Installed b, but 2 requirement(s) failed: one, two"
        );

        let mut job = make_job(&["https://github.com/a/b"]);
        job.item_installing(0).unwrap();
        let seven = strings(&["a", "b", "c", "d", "e", "f", "g"]);
        job.item_installed(0, DependencyMethod::RequirementsTxt, &seven)
            .unwrap();
        assert_eq!(
            job.items()[0].message(),
            "Installed b, but 7 requirement(s) failed: a, b, c, d, e and 2 more"
        );
    }

    #[test]
    fn invalid_url_items_are_labelled_by_url() {
        let mut job = make_job(&["nope"]);
        job.item_installing(0).unwrap();
        job.item_already_installed(0).unwrap();
        assert_eq!(
            job.items()[0].message(),
            "Custom node 'nope' is already installed."
        );
    }

    #[test]
    fn summary_shows_five_lines_then_the_rest() {
        assert_eq!(summarize_requirements(&[]), "");
        assert_eq!(summarize_requirements(&strings(&["a", "b"])), "a, b");
        assert_eq!(
            summarize_requirements(&strings(&["a", "b", "c", "d", "e"])),
            "a, b, c, d, e"
        );
        assert_eq!(
            summarize_requirements(&strings(&["a", "b", "c", "d", "e", "f"])),
            "a, b, c, d, e and 1 more"
        );
    }

    #[test]
    fn logs_keep_the_newest_two_hundred_lines() {
        let mut job = make_job(&["https://github.com/a/b"]);
        for number in 0..250 {
            job.push_log(0, format!("line {number}")).unwrap();
        }
        let logs = job.items()[0].logs();
        assert_eq!(logs.len(), MAX_LOG_LINES);
        assert_eq!(logs.front().unwrap(), "line 50");
        assert_eq!(logs.back().unwrap(), "line 249");
    }

    #[test]
    fn marks_the_created_folder() {
        let mut job = make_job(&["https://github.com/a/b"]);
        job.item_mark_created_dir(0).unwrap();
        assert!(job.items()[0].created_dir());
        job.item_clear_created_dir(0).unwrap();
        assert!(!job.items()[0].created_dir());
        assert_eq!(
            job.item_clear_created_dir(4),
            Err(NodeJobError::NoSuchItem { index: 4 })
        );
    }

    // --- finish ---

    fn run_to_terminal(job: &mut NodeInstallJob, outcomes: &[(NodeItemStatus, &[&str])]) {
        job.start().unwrap();
        for (index, (status, failed)) in (0u32..).zip(outcomes) {
            job.item_installing(index).unwrap();
            match status {
                NodeItemStatus::Installed => job
                    .item_installed(index, DependencyMethod::NoDependencies, &strings(failed))
                    .unwrap(),
                NodeItemStatus::AlreadyInstalled => job.item_already_installed(index).unwrap(),
                NodeItemStatus::Failed => job.item_failed(index, "failed").unwrap(),
                other => panic!("not terminal: {other:?}"),
            }
        }
    }

    const URLS3: [&str; 3] = [
        "https://github.com/a/b",
        "https://github.com/a/c",
        "https://github.com/a/d",
    ];

    #[test]
    fn completes_when_nothing_failed() {
        let mut job = make_job(&URLS3);
        run_to_terminal(
            &mut job,
            &[
                (NodeItemStatus::Installed, &[]),
                (NodeItemStatus::AlreadyInstalled, &[]),
                (NodeItemStatus::Installed, &[]),
            ],
        );
        job.finish(RestartOutcome::NotNeeded).unwrap();
        assert_eq!(job.status(), NodeJobStatus::Completed);
        assert_eq!(
            job.message(),
            "Processed 3 custom node(s): 2 installed, 1 already installed, 0 failed."
        );
        assert!(!job.restarted());
        assert!(job.is_finished());
    }

    #[test]
    fn partial_when_some_failed_and_failed_when_all_failed() {
        let mut partial = make_job(&URLS3);
        run_to_terminal(
            &mut partial,
            &[
                (NodeItemStatus::Installed, &[]),
                (NodeItemStatus::Failed, &[]),
                (NodeItemStatus::AlreadyInstalled, &[]),
            ],
        );
        partial.finish(RestartOutcome::NotNeeded).unwrap();
        assert_eq!(partial.status(), NodeJobStatus::Partial);

        let mut failed = make_job(&URLS3);
        run_to_terminal(
            &mut failed,
            &[
                (NodeItemStatus::Failed, &[]),
                (NodeItemStatus::Failed, &[]),
                (NodeItemStatus::Failed, &[]),
            ],
        );
        failed.finish(RestartOutcome::NotNeeded).unwrap();
        assert_eq!(failed.status(), NodeJobStatus::Failed);
        assert_eq!(
            failed.message(),
            "Processed 3 custom node(s): 0 installed, 0 already installed, 3 failed."
        );
    }

    #[test]
    fn failed_requirements_are_counted_but_do_not_change_the_status() {
        let mut job = make_job(&URLS3[..2]);
        run_to_terminal(
            &mut job,
            &[
                (NodeItemStatus::Installed, &["x"]),
                (NodeItemStatus::Installed, &[]),
            ],
        );
        job.finish(RestartOutcome::NotNeeded).unwrap();
        assert_eq!(job.status(), NodeJobStatus::Completed);
        assert_eq!(
            job.message(),
            "Processed 2 custom node(s): 2 installed, 0 already installed, 0 failed. \
             1 installed node(s) have failed requirements."
        );
    }

    #[test]
    fn restart_outcomes_shape_the_message_and_flag() {
        let make = || {
            let mut job = make_job(&URLS3[..1]);
            run_to_terminal(&mut job, &[(NodeItemStatus::Installed, &[])]);
            job
        };

        let mut restarted = make();
        restarted.finish(RestartOutcome::Restarted).unwrap();
        assert!(restarted.restarted());
        assert_eq!(
            restarted.message(),
            "Processed 1 custom node(s): 1 installed, 0 already installed, 0 failed. \
             ComfyUI was restarted."
        );

        let mut failed = make();
        failed
            .finish(RestartOutcome::Failed("no permit".to_owned()))
            .unwrap();
        assert!(!failed.restarted());
        assert_eq!(
            failed.message(),
            "Processed 1 custom node(s): 1 installed, 0 already installed, 0 failed. \
             ComfyUI restart failed: no permit"
        );
    }

    #[test]
    fn finish_needs_a_running_job_with_terminal_items() {
        let mut queued = make_job(&URLS3[..1]);
        assert_eq!(
            queued.finish(RestartOutcome::NotNeeded),
            Err(NodeJobError::InvalidJobState {
                status: NodeJobStatus::Queued
            })
        );

        let mut waiting = make_job(&URLS3[..2]);
        waiting.start().unwrap();
        waiting.item_installing(0).unwrap();
        waiting.item_failed(0, "x").unwrap();
        assert_eq!(
            waiting.finish(RestartOutcome::NotNeeded),
            Err(NodeJobError::ItemNotFinished { index: 1 })
        );
        assert_eq!(waiting.status(), NodeJobStatus::Running);
        assert_eq!(
            NodeJobError::ItemNotFinished { index: 1 }.to_string(),
            "item 1 has not finished"
        );

        let mut done = make_job(&URLS3[..1]);
        run_to_terminal(&mut done, &[(NodeItemStatus::Failed, &[])]);
        done.finish(RestartOutcome::NotNeeded).unwrap();
        assert!(done.finish(RestartOutcome::NotNeeded).is_err());
        assert!(
            NodeJobError::InvalidJobState {
                status: NodeJobStatus::Failed
            }
            .to_string()
            .contains("Failed")
        );
    }

    // --- restore and recovery ---

    #[test]
    fn restore_rebuilds_items_and_trims_long_logs() {
        let logs: Vec<String> = (0..205).map(|n| format!("l{n}")).collect();
        let item = NodeInstallItem::restore(
            3,
            "https://github.com/a/b".to_owned(),
            NodeItemStatus::Installing,
            Some(DependencyMethod::InstallPy),
            "Installing...".to_owned(),
            logs,
            true,
        );
        assert_eq!(item.index(), 3);
        assert_eq!(item.repository(), Some("b"));
        assert_eq!(item.status(), NodeItemStatus::Installing);
        assert_eq!(item.dependency_method(), Some(DependencyMethod::InstallPy));
        assert!(item.created_dir());
        assert_eq!(item.logs().len(), MAX_LOG_LINES);
        assert_eq!(item.logs().front().unwrap(), "l5");

        let job = NodeInstallJob::restore(
            "j".to_owned(),
            NodeJobStatus::Partial,
            "m".to_owned(),
            true,
            7,
            vec![item],
        );
        assert_eq!(job.id(), "j");
        assert_eq!(job.status(), NodeJobStatus::Partial);
        assert_eq!(job.message(), "m");
        assert!(job.restarted());
        assert_eq!(job.created_at_ms(), 7);
        assert!(job.is_finished());
        assert_eq!(job.items().len(), 1);
    }

    fn restored_running() -> NodeInstallJob {
        let item = |index, url: &str, status, created_dir| {
            NodeInstallItem::restore(
                index,
                url.to_owned(),
                status,
                None,
                "m".to_owned(),
                Vec::new(),
                created_dir,
            )
        };
        NodeInstallJob::restore(
            "j".to_owned(),
            NodeJobStatus::Running,
            "Installing 5 custom node(s).".to_owned(),
            false,
            1,
            vec![
                item(
                    0,
                    "https://github.com/a/done",
                    NodeItemStatus::Installed,
                    true,
                ),
                item(
                    1,
                    "https://github.com/a/busy",
                    NodeItemStatus::Installing,
                    true,
                ),
                item(
                    2,
                    "https://github.com/a/old",
                    NodeItemStatus::Installing,
                    false,
                ),
                item(
                    3,
                    "https://github.com/a/wait",
                    NodeItemStatus::Queued,
                    false,
                ),
                item(4, "nope", NodeItemStatus::Failed, true),
            ],
        )
    }

    #[test]
    fn recovery_fails_a_running_job_and_lists_partial_clones() {
        let mut job = restored_running();
        let partial = job.recover_interrupted();
        assert_eq!(partial, vec![(1, "busy".to_owned())]);
        assert_eq!(job.status(), NodeJobStatus::Failed);
        assert_eq!(job.message(), INTERRUPTED_MESSAGE);
        let statuses: Vec<_> = job.items().iter().map(NodeInstallItem::status).collect();
        assert_eq!(
            statuses,
            [
                NodeItemStatus::Installed,
                NodeItemStatus::Failed,
                NodeItemStatus::Failed,
                NodeItemStatus::Failed,
                NodeItemStatus::Failed,
            ]
        );
        assert_eq!(job.items()[0].message(), "m");
        assert_eq!(job.items()[1].message(), INTERRUPTED_MESSAGE);
        assert_eq!(job.items()[3].message(), INTERRUPTED_MESSAGE);
        assert!(job.is_finished());
    }

    #[test]
    fn recovery_ignores_jobs_that_are_not_running() {
        for status in [
            NodeJobStatus::Queued,
            NodeJobStatus::Completed,
            NodeJobStatus::Partial,
            NodeJobStatus::Failed,
        ] {
            let mut job = restored_running();
            job.status = status;
            assert!(job.recover_interrupted().is_empty());
            assert_eq!(job.status(), status);
            assert_eq!(job.items()[1].status(), NodeItemStatus::Installing);
        }
    }

    // --- pruning ---

    fn jobs_with(statuses: &[NodeJobStatus]) -> Vec<NodeInstallJob> {
        statuses
            .iter()
            .zip(0..)
            .map(|(status, number)| {
                NodeInstallJob::restore(
                    format!("j{number}"),
                    *status,
                    String::new(),
                    false,
                    number,
                    Vec::new(),
                )
            })
            .collect()
    }

    fn ids(jobs: &[NodeInstallJob]) -> Vec<&str> {
        jobs.iter().map(NodeInstallJob::id).collect()
    }

    #[test]
    fn pruning_drops_the_oldest_finished_jobs_only() {
        use NodeJobStatus::{Completed, Failed, Partial, Queued, Running};
        let mut jobs = jobs_with(&[Running, Completed, Failed, Partial, Queued]);
        prune_jobs(&mut jobs, 4);
        assert_eq!(ids(&jobs), ["j0", "j2", "j3", "j4"]);
        prune_jobs(&mut jobs, 2);
        assert_eq!(ids(&jobs), ["j0", "j4"]);
        // Nothing finished is left, so the queue may stay above the limit.
        prune_jobs(&mut jobs, 0);
        assert_eq!(ids(&jobs), ["j0", "j4"]);
    }

    #[test]
    fn pruning_below_the_limit_keeps_everything() {
        use NodeJobStatus::{Completed, Failed};
        let mut jobs = jobs_with(&[Completed, Failed]);
        prune_jobs(&mut jobs, MAX_JOBS);
        assert_eq!(jobs.len(), 2);
    }

    // --- protected packages ---

    #[test]
    fn normalizes_names() {
        for (input, expected) in [
            ("Torch", "torch"),
            ("typing_extensions", "typing-extensions"),
            ("a.b_c-d", "a-b-c-d"),
            ("a__b..c--d", "a-b-c-d"),
            ("NumPy", "numpy"),
        ] {
            assert_eq!(ProtectedPackages::normalize(input), expected);
        }
    }

    #[test]
    fn names_are_sorted_and_found() {
        let mut sorted = ProtectedPackages::NAMES;
        sorted.sort_unstable();
        assert_eq!(sorted, ProtectedPackages::NAMES);
        assert_eq!(ProtectedPackages::find("torch"), Some("torch"));
        assert_eq!(ProtectedPackages::find("torchaudio"), Some("torchaudio"));
        assert_eq!(ProtectedPackages::find("torch-audio"), None);
        assert_eq!(ProtectedPackages::find("six"), None);
    }

    #[test]
    fn reads_the_leading_package_name() {
        for (spec, name) in [
            ("torch", "torch"),
            ("torch>=2.0", "torch"),
            ("Torch==2.0", "torch"),
            ("numpy ; python_version > '3'", "numpy"),
            ("numpy==1.0 ; python_version > \"3\"", "numpy"),
            ("transformers[torch]>=4", "transformers"),
            ("torch(>=2)", "torch"),
            ("torch~=2.0", "torch"),
            ("torch!=2.0", "torch"),
            ("torch,<3", "torch"),
            ("torch<3", "torch"),
            ("typing_extensions", "typing-extensions"),
            ("pkg@https://x/y.zip", "pkg"),
            ("pkg @ https://x/y.zip", "pkg"),
            ("pkg[extra] @ https://x/y.zip", "pkg"),
            ("torch\t>=2", "torch"),
        ] {
            assert_eq!(
                ProtectedPackages::requirement_name(spec).as_deref(),
                Some(name),
                "{spec}"
            );
        }
    }

    #[test]
    fn rejects_specs_without_a_package_name() {
        for spec in [
            "",
            ".",
            "./local",
            "../pkg",
            "https://example.com/pkg.zip",
            "git+https://github.com/a/b.git",
            "-x",
            "pkg*",
            "pkg'",
        ] {
            assert_eq!(ProtectedPackages::requirement_name(spec), None, "{spec:?}");
        }
    }

    #[test]
    fn egg_fragment_wins_over_everything_else() {
        for (spec, name) in [
            ("git+https://github.com/a/b.git#egg=Torch", "torch"),
            ("https://x/y.zip#egg=numpy", "numpy"),
            ("pkg @ git+https://x/y.git#egg=torch", "torch"),
            ("https://x/torch-2.0.whl#egg=six", "six"),
            ("git+https://x/y#egg=my_pkg.v2&subdirectory=z", "my-pkg-v2"),
            ("x #egg=#egg=torch", "torch"),
        ] {
            assert_eq!(
                ProtectedPackages::requirement_name(spec).as_deref(),
                Some(name),
                "{spec}"
            );
        }
        // An unusable fragment is not a name, and `#` ends the leading name unfavorably.
        assert_eq!(ProtectedPackages::requirement_name("torch#egg="), None);
        assert_eq!(
            ProtectedPackages::requirement_name("torch #egg=").as_deref(),
            Some("torch")
        );
    }

    #[test]
    fn wheel_filename_gives_the_package_name() {
        for (spec, name) in [
            ("https://x/torch-2.0.0-cp311-linux_x86_64.whl", "torch"),
            ("https://x/Torch-2.0-py3-none-any.whl?sig=1", "torch"),
            ("https://x/numpy-1.0-py3-none-any.WHL#sha256=ab", "numpy"),
            (
                "./wheels/Typing_Extensions-4.0-py3-none-any.whl",
                "typing-extensions",
            ),
            ("C:\\wheels\\six-1.0-py2.py3-none-any.whl", "six"),
            ("https://x/torch%2Dnightly-1.0.whl", "torch"),
            ("https://x/a%zz-1.0.whl", "a%zz"),
            ("--find x/torchvision-0.1.whl", "torchvision"),
            ("x.whl-y.whl", "x-whl"),
            ("https://x/y/pkg.whl?a-b.whl", "pkg-whl?a"),
        ] {
            assert_eq!(
                ProtectedPackages::requirement_name(spec).as_deref(),
                Some(name),
                "{spec}"
            );
        }
    }

    #[test]
    fn wheel_rule_ignores_other_files_and_direct_references() {
        assert_eq!(
            ProtectedPackages::requirement_name("https://x/torch.whl.zip"),
            None
        );
        assert_eq!(ProtectedPackages::requirement_name("https://x/.whl"), None);
        assert_eq!(
            ProtectedPackages::requirement_name("https://x/y.whlx"),
            None
        );
        // A direct reference keeps its own name even when the URL ends in a wheel.
        assert_eq!(
            ProtectedPackages::requirement_name("six @ https://x/torch-2.0.whl").as_deref(),
            Some("six")
        );
        assert_eq!(
            ProtectedPackages::requirement_name("six[extra] @ https://x/torch-2.0.whl").as_deref(),
            Some("six")
        );
        // An unclosed extras bracket is not a direct reference.
        assert_eq!(
            ProtectedPackages::requirement_name("six[extra https://x/torch-2.0.whl").as_deref(),
            Some("torch")
        );
        // Whitespace that is not ASCII does not confuse the token offsets.
        assert_eq!(
            ProtectedPackages::requirement_name("\u{3000}https://x/numpy-1.0.whl").as_deref(),
            Some("numpy")
        );
    }

    #[test]
    fn protected_name_only_matches_the_five_packages() {
        for (spec, name) in [
            ("torch>=2", Some("torch")),
            ("Torch", Some("torch")),
            ("torchvision", Some("torchvision")),
            ("torchaudio==2.0", Some("torchaudio")),
            ("numpy", Some("numpy")),
            ("transformers>=4.40", Some("transformers")),
            ("https://x/torch-2.0-py3-none-any.whl", Some("torch")),
            ("git+https://x/y#egg=torch", Some("torch")),
            ("six", None),
            ("torch-cluster", None),
            ("pytorch-lightning", None),
            ("https://x/y.zip", None),
        ] {
            assert_eq!(ProtectedPackages::protected_name(spec), name, "{spec}");
        }
    }

    #[test]
    fn deprecated_packages_map_pynvml_to_nvidia_ml_py() {
        let pynvml = Some(PackageReplacement {
            deprecated: "pynvml",
            replacement: "nvidia-ml-py",
        });
        for (spec, replacement) in [
            ("pynvml", pynvml),
            ("PyNVML>=11", pynvml),
            ("pynvml[x]==11.5 ; sys_platform == \"linux\"", pynvml),
            ("pynvml @ https://x/y.zip", pynvml),
            ("https://x/pynvml-11.5.0-py3-none-any.whl", pynvml),
            ("git+https://x/y#egg=pynvml", pynvml),
            ("nvidia-ml-py", None),
            ("nvidia-ml-py3", None),
            ("pynvml-utils", None),
            ("torch", None),
            ("https://x/y.zip", None),
        ] {
            assert_eq!(DeprecatedPackages::replacement(spec), replacement, "{spec}");
        }
    }

    // --- requirements parser ---

    fn spec(line: &str) -> RequirementEntry {
        RequirementEntry::Spec {
            line: line.to_owned(),
        }
    }

    fn warning(text: &str) -> RequirementEntry {
        RequirementEntry::Warning(text.to_owned())
    }

    fn global(args: &[&str]) -> RequirementEntry {
        RequirementEntry::Global(strings(args))
    }

    #[test]
    fn parses_specs_comments_and_blank_lines() {
        let text = "torch>=2\n\n# a comment\nnumpy==1.0 ; python_version > \"3\"\nsix  # trailing\n   \n  pillow  \n";
        assert_eq!(
            parse_requirements(text),
            vec![
                spec("torch>=2"),
                spec("numpy==1.0 ; python_version > \"3\""),
                spec("six"),
                spec("pillow"),
            ]
        );
        assert_eq!(parse_requirements(""), Vec::new());
        assert_eq!(parse_requirements("# only\n\n"), Vec::new());
    }

    #[test]
    fn handles_bom_crlf_cr_and_missing_final_newline() {
        assert_eq!(
            parse_requirements("\u{feff}a\r\nb\rc\nd"),
            vec![spec("a"), spec("b"), spec("c"), spec("d")]
        );
    }

    #[test]
    fn hash_inside_a_url_is_not_a_comment() {
        assert_eq!(
            parse_requirements("git+https://x/y.git#egg=foo\nbar#baz\nqux #comment\n#top\n"),
            vec![
                spec("git+https://x/y.git#egg=foo"),
                spec("bar#baz"),
                spec("qux"),
            ]
        );
    }

    #[test]
    fn joins_continuation_lines() {
        assert_eq!(
            parse_requirements("torch \\\n  >=2 \\\n  ,<3\nsix\n"),
            vec![spec("torch   >=2   ,<3"), spec("six")]
        );
        // A comment line ending in a backslash does not swallow the next line.
        assert_eq!(parse_requirements("# note \\\nsix\n"), vec![spec("six")]);
        // A file ending with a continuation is flushed.
        assert_eq!(parse_requirements("six \\"), vec![spec("six")]);
    }

    #[test]
    fn drops_per_requirement_options_with_a_warning() {
        assert_eq!(
            parse_requirements("six==1.0 --hash=sha256:abc\npkg --global-option=x\n"),
            vec![
                warning("Ignoring per-requirement options in: six==1.0 --hash=sha256:abc"),
                spec("six==1.0"),
                warning("Ignoring per-requirement options in: pkg --global-option=x"),
                spec("pkg"),
            ]
        );
        // `--` without a preceding space is part of the spec.
        assert_eq!(parse_requirements("a--b"), vec![spec("a--b")]);
    }

    #[test]
    fn parses_include_forms() {
        for text in [
            "-r base.txt",
            "--requirement base.txt",
            "--requirement=base.txt",
            "-rbase.txt",
            "-r  base.txt ",
        ] {
            assert_eq!(
                parse_requirements(text),
                vec![RequirementEntry::Include("base.txt".to_owned())],
                "{text}"
            );
        }
        assert_eq!(
            parse_requirements("-r"),
            vec![warning("Ignoring unsupported requirements option: -r")]
        );
    }

    #[test]
    fn parses_constraint_forms() {
        for text in ["-c c.txt", "--constraint c.txt", "--constraint=c.txt"] {
            assert_eq!(
                parse_requirements(text),
                vec![RequirementEntry::Constraint("c.txt".to_owned())],
                "{text}"
            );
        }
        assert_eq!(
            parse_requirements("-c https://x/c.txt"),
            vec![RequirementEntry::Constraint("https://x/c.txt".to_owned())]
        );
        assert_eq!(
            parse_requirements("--constraint"),
            vec![warning(
                "Ignoring unsupported requirements option: --constraint"
            )]
        );
    }

    #[test]
    fn parses_global_options() {
        assert_eq!(
            parse_requirements(
                "-i https://a/simple\n--index-url=https://b/simple\n--extra-index-url https://c\n\
                 -f https://d\n--find-links=https://e\n--no-index\n--pre\n"
            ),
            vec![
                global(&["--index-url", "https://a/simple"]),
                global(&["--index-url", "https://b/simple"]),
                global(&["--extra-index-url", "https://c"]),
                global(&["--find-links", "https://d"]),
                global(&["--find-links", "https://e"]),
                global(&["--no-index"]),
                global(&["--prerelease=allow"]),
            ]
        );
    }

    #[test]
    fn parses_editable_requirements() {
        assert_eq!(
            parse_requirements("-e .\n--editable ./pkg\n-e git+https://x/y#egg=torch"),
            vec![
                RequirementEntry::Editable(".".to_owned()),
                RequirementEntry::Editable("./pkg".to_owned()),
                RequirementEntry::Editable("git+https://x/y#egg=torch".to_owned()),
            ]
        );
    }

    #[test]
    fn warns_about_unsupported_options() {
        for text in [
            "--no-binary :all:",
            "--no-index extra",
            "--pre now",
            "--trusted-host x",
            "-e",
            "-i",
            "--index-url=",
            "--",
            "-",
            "-1",
            "--hash",
            "-x y",
        ] {
            assert_eq!(
                parse_requirements(text),
                vec![warning(&format!(
                    "Ignoring unsupported requirements option: {text}"
                ))],
                "{text}"
            );
        }
    }

    #[test]
    fn entry_helpers_serve_the_installer() {
        let plain = spec("six>=1");
        assert_eq!(plain.line().as_deref(), Some("six>=1"));
        assert_eq!(plain.install_args(), Some(strings(&["six>=1"])));
        assert_eq!(plain.protected_name(), None);
        assert_eq!(plain.replacement(), None);

        let editable = RequirementEntry::Editable("git+https://x/y#egg=torch".to_owned());
        assert_eq!(
            editable.line().as_deref(),
            Some("-e git+https://x/y#egg=torch")
        );
        assert_eq!(
            editable.install_args(),
            Some(strings(&["-e", "git+https://x/y#egg=torch"]))
        );
        assert_eq!(editable.protected_name(), Some("torch"));
        assert_eq!(editable.replacement(), None);
        assert_eq!(spec("Torch>=2").protected_name(), Some("torch"));

        let replaced = RequirementEntry::Editable("git+https://x/y#egg=pynvml".to_owned());
        let nvidia = Some(PackageReplacement {
            deprecated: "pynvml",
            replacement: "nvidia-ml-py",
        });
        assert_eq!(replaced.replacement(), nvidia);
        assert_eq!(spec("pynvml==11.5.0").replacement(), nvidia);
        assert_eq!(spec("pynvml==11.5.0").protected_name(), None);

        for other in [
            RequirementEntry::Include("a".to_owned()),
            RequirementEntry::Constraint("a".to_owned()),
            global(&["--no-index"]),
            warning("w"),
        ] {
            assert_eq!(other.line(), None);
            assert_eq!(other.install_args(), None);
            assert_eq!(other.protected_name(), None);
            assert_eq!(other.replacement(), None);
        }
    }

    #[test]
    fn constraints_file_pins_each_package() {
        assert_eq!(constraints_text(&[]), "");
        assert_eq!(
            constraints_text(&[
                ("numpy".to_owned(), "2.2.6".to_owned()),
                ("torch".to_owned(), "2.10.0+cu130".to_owned()),
            ]),
            "numpy==2.2.6\ntorch==2.10.0+cu130\n"
        );
    }
}
