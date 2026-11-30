use std::{
    fs::{self, File, Metadata},
    io::{self, Read},
    path::{Path, PathBuf},
};

use application::acquisition::{AdapterFailure, ConflictPolicy, DownloadMode, ResolvedDownload};
use domain::{
    acquisition::{DownloadFailure, ExpectedHash, FailureCode, JobId, Verified},
    shared::{MAX_NAME_BYTES, SafeName},
};
use sha2::{Digest, Sha256};

use super::{QueueError, storage::sync_directory};

const FREE_SPACE_RESERVE: u64 = 1 << 30;
pub(crate) const STAGING: &str = ".vjm-staging";

#[derive(Clone)]
pub(super) struct Target {
    pub(super) directory: PathBuf,
    pub(super) name: SafeName,
    pub(super) expected_size: Option<u64>,
    pub(super) expected_hash: Option<ExpectedHash>,
    pub(super) overwrite: bool,
    pub(super) staged_size: Option<u64>,
}

impl Target {
    pub(super) fn final_path(&self) -> PathBuf {
        self.directory.join(self.name.as_str())
    }

    pub(super) fn staging_dir(&self, id: JobId) -> PathBuf {
        self.directory.join(STAGING).join(id.to_string())
    }

    pub(super) fn output_path(&self, id: JobId) -> PathBuf {
        self.staging_dir(id).join(self.name.as_str())
    }

    pub(super) fn check_space(&self, id: JobId, resume: bool) -> Result<(), AdapterFailure> {
        let remaining = self
            .expected_size
            .unwrap_or_default()
            .saturating_sub(if resume {
                regular_file(&self.output_path(id))
                    .map_err(io_failure)?
                    .map_or(0, |file| file.len())
            } else {
                0
            });
        let needed = remaining.saturating_add(FREE_SPACE_RESERVE);
        if fs2::available_space(&self.directory).map_err(io_failure)? < needed {
            return Err(AdapterFailure {
                failure: DownloadFailure::disk_full(needed),
                ..AdapterFailure::permanent(FailureCode::DiskFull)
            });
        }
        Ok(())
    }

    pub(super) fn prepare_staging(&self, id: JobId, resume: bool) -> Result<(), AdapterFailure> {
        if !resume {
            self.clean(id).map_err(io_failure)?;
        }
        create_directory(&self.directory.join(STAGING)).map_err(io_failure)?;
        create_directory(&self.staging_dir(id)).map_err(io_failure)?;
        self.check_space(id, resume)
    }

    pub(super) fn clean(&self, id: JobId) -> io::Result<()> {
        if !check_directory(&self.directory.join(STAGING))? {
            return Ok(());
        }
        let stage = self.staging_dir(id);
        if check_directory(&stage)? {
            fs::remove_dir_all(stage)?;
        }
        Ok(())
    }

    pub(super) fn staged_size(&self, id: JobId) -> Result<u64, AdapterFailure> {
        if !check_directory(&self.directory.join(STAGING)).map_err(io_failure)?
            || !check_directory(&self.staging_dir(id)).map_err(io_failure)?
        {
            return Err(AdapterFailure::permanent(FailureCode::Integrity));
        }
        regular_file(&self.output_path(id))
            .map_err(io_failure)?
            .map(|file| file.len())
            .ok_or(AdapterFailure::permanent(FailureCode::Integrity))
    }

    pub(super) fn finish(&self, id: JobId) -> Result<Verified, AdapterFailure> {
        let staged_path = self.output_path(id);
        let staging_root = self.directory.join(STAGING);
        let staging_dir = self.staging_dir(id);
        let final_path = self.final_path();
        let staged = if check_directory(&staging_root).map_err(io_failure)?
            && check_directory(&staging_dir).map_err(io_failure)?
        {
            regular_file(&staged_path).map_err(io_failure)?
        } else {
            None
        };
        if let Some(staged) = staged {
            let verified = self.verify(&staged_path, staged.len())?;
            fs::OpenOptions::new()
                .write(true)
                .open(&staged_path)
                .and_then(|file| file.sync_all())
                .map_err(io_failure)?;
            if self.overwrite {
                // Reject symlinks and special files even when replacement was requested.
                regular_file(&final_path).map_err(io_failure)?;
                fs::rename(&staged_path, &final_path).map_err(io_failure)?;
            } else {
                rename_new(&staged_path, &final_path).map_err(io_failure)?;
            }
            if sync_directory(&staging_dir).is_err() {
                tracing::warn!("could not sync staged download directory");
            }
            if sync_directory(&self.directory).is_err() {
                tracing::warn!("could not sync completed download directory");
            }
            return Ok(verified);
        }

        // A verifying record with no staged file can be the result of a crash just after rename.
        let final_file = regular_file(&final_path)
            .map_err(io_failure)?
            .ok_or(AdapterFailure::permanent(FailureCode::Integrity))?;
        self.verify(&final_path, final_file.len())
    }

    fn verify(&self, path: &Path, size: u64) -> Result<Verified, AdapterFailure> {
        let integrity = AdapterFailure::permanent(FailureCode::Integrity);
        if self.staged_size != Some(size)
            || self.expected_size.is_some_and(|expected| expected != size)
        {
            return Err(integrity);
        }
        if let Some(expected) = &self.expected_hash {
            if !hash_matches(path, expected).map_err(io_failure)? {
                return Err(integrity);
            }
            Ok(Verified::Sha256)
        } else if self.expected_size.is_some() {
            Ok(Verified::Size)
        } else {
            Ok(Verified::Unverified)
        }
    }
}

pub(super) struct TargetCheck {
    pub(super) target: Target,
    matched_file: Option<Metadata>,
}

impl TargetCheck {
    pub(super) fn new(
        directory: &Path,
        resolved: &ResolvedDownload,
        custom_name: Option<&SafeName>,
    ) -> Result<Self, QueueError> {
        fs::create_dir_all(directory).map_err(io_failure)?;
        let directory = directory.canonicalize().map_err(io_failure)?;
        let provider_name = Path::new(resolved.file_name.as_str());
        let name = match (
            custom_name,
            provider_name.extension().and_then(|part| part.to_str()),
        ) {
            (Some(custom), Some(ext)) => {
                let own = Path::new(custom.as_str());
                let stem = match (
                    own.file_stem().and_then(|part| part.to_str()),
                    own.extension().and_then(|part| part.to_str()),
                ) {
                    (Some(stem), Some(found)) if found.eq_ignore_ascii_case(ext) => stem,
                    _ => custom.as_str(),
                };
                SafeName::new(format!("{stem}.{ext}"))
                    .map_err(|_| AdapterFailure::permanent(FailureCode::Unsupported))?
            }
            (Some(stem), None) => stem.clone(),
            (None, _) => resolved.file_name.clone(),
        };
        if name.as_str().eq_ignore_ascii_case(STAGING)
            || (cfg!(windows) && name.as_str().contains([':', '<', '>', '"', '|', '?', '*']))
        {
            return Err(AdapterFailure::permanent(FailureCode::Unsupported).into());
        }
        let target = Target {
            directory,
            name,
            expected_hash: resolved.expected_hash.clone(),
            expected_size: resolved.expected_size,
            overwrite: false,
            staged_size: None,
        };
        let path = target.final_path();
        let mut matched_file = None;
        if let Some(file) = regular_file(&path).map_err(io_failure)?
            && let Some(expected) = &target.expected_hash
            && hash_matches(&path, expected).map_err(io_failure)?
        {
            matched_file = Some(file);
        }
        Ok(Self {
            target,
            matched_file,
        })
    }

    pub(super) fn choose(
        self,
        mode: DownloadMode,
        policy: Option<ConflictPolicy>,
        reserved: impl Fn(&Path) -> bool,
    ) -> Result<Option<Target>, QueueError> {
        let mut target = self.target;
        let path = target.final_path();
        let reserved_path = reserved(&path);
        let existing = regular_file(&path).map_err(io_failure)?;
        if !reserved_path && existing.is_none() {
            return Ok(Some(target));
        }

        if !reserved_path && let Some(existing) = existing {
            if target.expected_hash.is_some() {
                if self
                    .matched_file
                    .is_some_and(|matched| same_metadata(&matched, &existing))
                {
                    return Ok(None);
                }
                target.overwrite = true;
                return Ok(Some(target));
            }
            if mode == DownloadMode::Batch {
                if target
                    .expected_size
                    .is_none_or(|expected| expected == existing.len())
                {
                    return Ok(None);
                }
                target.overwrite = true;
                return Ok(Some(target));
            }
        }

        match policy {
            Some(ConflictPolicy::Skip) => Ok(None),
            Some(ConflictPolicy::Overwrite) if !reserved_path => {
                target.overwrite = true;
                Ok(Some(target))
            }
            Some(ConflictPolicy::KeepBoth) => {
                let original = target.name.clone();
                for number in 1..=10_000 {
                    target.name = numbered_name(&original, number)?;
                    let path = target.final_path();
                    if reserved(&path) {
                        continue;
                    }
                    match path.symlink_metadata() {
                        Err(error) if error.kind() == io::ErrorKind::NotFound => {
                            return Ok(Some(target));
                        }
                        Err(error) => return Err(io_failure(error).into()),
                        Ok(_) => {}
                    }
                }
                Err(QueueError::NameConflict)
            }
            _ => Err(QueueError::NameConflict),
        }
    }
}

fn numbered_name(original: &SafeName, number: u32) -> Result<SafeName, QueueError> {
    let path = Path::new(original.as_str());
    let stem = path
        .file_stem()
        .and_then(|part| part.to_str())
        .unwrap_or(original.as_str());
    let suffix = match path.extension().and_then(|part| part.to_str()) {
        Some(extension) => format!(" ({number}).{extension}"),
        None => format!(" ({number})"),
    };
    if suffix.len() >= MAX_NAME_BYTES {
        return Err(QueueError::NameConflict);
    }
    let end = stem.floor_char_boundary((MAX_NAME_BYTES - suffix.len()).min(stem.len()));
    SafeName::new(format!("{}{suffix}", &stem[..end])).map_err(|_| QueueError::NameConflict)
}

fn same_metadata(one: &Metadata, other: &Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if one.dev() != other.dev() || one.ino() != other.ino() {
            return false;
        }
    }
    one.len() == other.len() && one.modified().ok() == other.modified().ok()
}

fn regular_file(path: &Path) -> io::Result<Option<Metadata>> {
    match path.symlink_metadata() {
        Ok(file) if file.is_file() => Ok(Some(file)),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected a regular model file",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn create_directory(path: &Path) -> io::Result<()> {
    match fs::create_dir(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists && check_directory(path)? => {
            Ok(())
        }
        Err(error) => Err(error),
    }
}

fn check_directory(path: &Path) -> io::Result<bool> {
    match path.symlink_metadata() {
        Ok(entry) if entry.is_dir() => Ok(true),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected a staging directory",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn hash_matches(path: &Path, expected: &ExpectedHash) -> io::Result<bool> {
    let mut file = File::open(path)?;
    let mut hash = Sha256::new();
    let mut bytes = vec![0; 128 * 1024];
    loop {
        let len = file.read(&mut bytes)?;
        if len == 0 {
            return Ok(format!("{:x}", hash.finalize()) == expected.as_str());
        }
        hash.update(&bytes[..len]);
    }
}

#[cfg(target_os = "linux")]
fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};

    let source = CString::new(from.as_os_str().as_bytes())?;
    let destination = CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: both paths are NUL-terminated and live for the call.
    let result = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            source.as_ptr(),
            libc::AT_FDCWD,
            destination.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if result == 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    if !matches!(
        error.raw_os_error(),
        Some(libc::ENOSYS | libc::EINVAL | libc::EOPNOTSUPP)
    ) {
        return Err(error);
    }
    link_new(from, to)
}

#[cfg(not(target_os = "linux"))]
fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    link_new(from, to)
}

fn link_new(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(not(unix))]
    fs::hard_link(from, to)?;
    #[cfg(unix)]
    if let Err(error) = fs::hard_link(from, to) {
        if error.kind() == io::ErrorKind::AlreadyExists
            && let (Some(source), Some(destination)) = (regular_file(from)?, regular_file(to)?)
            && same_metadata(&source, &destination)
        {
            return fs::remove_file(from);
        }
        return Err(error);
    }
    fs::remove_file(from)
}

pub(super) fn io_failure(error: io::Error) -> AdapterFailure {
    if error.kind() == io::ErrorKind::StorageFull {
        AdapterFailure::permanent(FailureCode::DiskFull)
    } else {
        AdapterFailure::permanent(FailureCode::Engine)
    }
}
