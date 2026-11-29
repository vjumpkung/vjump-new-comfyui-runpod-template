//! Descriptor-relative access to files beneath an output or model directory.

use std::{
    ffi::{OsStr, OsString},
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};

use crate::fs::PathNotContained;

pub(super) struct FileRoot {
    canonical: PathBuf,
    #[cfg(target_os = "linux")]
    handle: File,
}

impl FileRoot {
    pub(super) fn open(path: &Path) -> io::Result<Self> {
        let canonical = fs::canonicalize(path)?;
        #[cfg(target_os = "linux")]
        let handle = {
            use rustix::fs::{CWD, Mode, OFlags, openat};
            openat(
                CWD,
                &canonical,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
                Mode::empty(),
            )
            .map(File::from)?
        };
        #[cfg(not(target_os = "linux"))]
        if !canonical.is_dir() {
            return Err(io::ErrorKind::NotADirectory.into());
        }
        Ok(Self {
            canonical,
            #[cfg(target_os = "linux")]
            handle,
        })
    }

    pub(super) fn resolve(&self, path: &Path) -> io::Result<PathBuf> {
        let resolved = fs::canonicalize(self.canonical.join(path))?;
        resolved
            .strip_prefix(&self.canonical)
            .map(Path::to_owned)
            .map_err(|_| io::Error::other(PathNotContained))
    }

    pub(super) fn regular_file(&self, resolved: &Path) -> io::Result<File> {
        #[cfg(target_os = "linux")]
        let file = {
            use rustix::fs::{Mode, OFlags, openat};
            let (parent, leaf) = split_leaf(resolved)?;
            openat(
                self.directory(parent)?,
                leaf,
                OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK,
                Mode::empty(),
            )
            .map(File::from)?
        };
        #[cfg(not(target_os = "linux"))]
        let file = File::open(self.checked_path(resolved)?)?;
        if file.metadata()?.is_file() {
            Ok(file)
        } else {
            Err(io::ErrorKind::NotFound.into())
        }
    }

    pub(super) fn entries(&self, resolved: &Path) -> io::Result<Entries> {
        #[cfg(target_os = "linux")]
        {
            Ok(Entries(rustix::fs::Dir::read_from(
                self.directory(resolved)?,
            )?))
        }
        #[cfg(not(target_os = "linux"))]
        {
            Ok(Entries(fs::read_dir(self.checked_path(resolved)?)?))
        }
    }

    pub(super) fn delete(&self, path: &Path, follow_parent: bool) -> io::Result<()> {
        let (parent, leaf) = split_leaf(path)?;
        let resolved = if follow_parent {
            self.resolve(parent)?
        } else {
            parent.to_owned()
        };
        #[cfg(target_os = "linux")]
        {
            rustix::fs::unlinkat(
                self.directory(&resolved)?,
                leaf,
                rustix::fs::AtFlags::empty(),
            )?;
        }
        #[cfg(not(target_os = "linux"))]
        fs::remove_file(self.checked_path(&resolved)?.join(leaf))?;
        Ok(())
    }

    pub(super) fn rename(&self, path: &Path, new_name: &OsStr) -> io::Result<()> {
        let (parent, leaf) = split_leaf(path)?;
        if leaf == new_name {
            return Ok(());
        }
        #[cfg(target_os = "linux")]
        {
            use rustix::{
                fs::{AtFlags, RenameFlags, linkat, renameat_with, unlinkat},
                io::Errno,
            };
            let directory = self.directory(parent)?;
            if let Err(error) = renameat_with(
                &directory,
                leaf,
                &directory,
                new_name,
                RenameFlags::NOREPLACE,
            ) {
                if !matches!(error, Errno::NOSYS | Errno::INVAL | Errno::OPNOTSUPP) {
                    return Err(error.into());
                }
                linkat(&directory, leaf, &directory, new_name, AtFlags::empty())?;
                if let Err(error) = unlinkat(&directory, leaf, AtFlags::empty()) {
                    let _ = unlinkat(&directory, new_name, AtFlags::empty());
                    return Err(error.into());
                }
            }
        }
        #[cfg(not(target_os = "linux"))]
        {
            let directory = self.checked_path(parent)?;
            let source = directory.join(leaf);
            let target = directory.join(new_name);
            fs::hard_link(&source, &target)?;
            if let Err(error) = fs::remove_file(source) {
                let _ = fs::remove_file(target);
                return Err(error);
            }
        }
        Ok(())
    }

    // Resolve in-root symlinks before using this method. Each component is opened
    // without following symlinks, so a concurrent replacement cannot redirect I/O.
    #[cfg(target_os = "linux")]
    fn directory(&self, resolved: &Path) -> io::Result<File> {
        use rustix::fs::{Mode, OFlags, openat};
        use std::path::Component;

        let mut directory = self.handle.try_clone()?;
        for component in resolved.components() {
            let Component::Normal(name) = component else {
                return Err(io::Error::other(PathNotContained));
            };
            directory = openat(
                directory,
                name,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC | OFlags::NOFOLLOW,
                Mode::empty(),
            )
            .map(File::from)?;
        }
        Ok(directory)
    }

    #[cfg(not(target_os = "linux"))]
    fn checked_path(&self, resolved: &Path) -> io::Result<PathBuf> {
        if self.resolve(resolved)? != resolved {
            return Err(io::Error::other(PathNotContained));
        }
        Ok(self.canonical.join(resolved))
    }
}

fn split_leaf(path: &Path) -> io::Result<(&Path, &OsStr)> {
    path.parent()
        .zip(path.file_name())
        .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
}

#[cfg(target_os = "linux")]
pub(super) struct Entries(rustix::fs::Dir);
#[cfg(not(target_os = "linux"))]
pub(super) struct Entries(fs::ReadDir);

pub(super) struct Entry {
    pub(super) name: OsString,
    pub(super) directory: bool,
    pub(super) symlink: bool,
}

impl Iterator for Entries {
    type Item = io::Result<Entry>;

    #[cfg(target_os = "linux")]
    fn next(&mut self) -> Option<Self::Item> {
        use rustix::fs::{AtFlags, FileType, statat};
        use std::os::unix::ffi::OsStrExt;

        self.0.next().map(|entry| {
            let entry = entry?;
            let kind = match entry.file_type() {
                FileType::Unknown => FileType::from_raw_mode(
                    statat(self.0.fd()?, entry.file_name(), AtFlags::SYMLINK_NOFOLLOW)?.st_mode,
                ),
                kind => kind,
            };
            Ok(Entry {
                name: OsStr::from_bytes(entry.file_name().to_bytes()).to_owned(),
                directory: kind == FileType::Directory,
                symlink: kind == FileType::Symlink,
            })
        })
    }

    #[cfg(not(target_os = "linux"))]
    fn next(&mut self) -> Option<Self::Item> {
        self.0.next().map(|entry| {
            let entry = entry?;
            let kind = entry.file_type()?;
            Ok(Entry {
                name: entry.file_name(),
                directory: kind.is_dir(),
                symlink: kind.is_symlink(),
            })
        })
    }
}
