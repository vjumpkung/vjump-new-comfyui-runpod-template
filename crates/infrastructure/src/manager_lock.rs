//! Kernel-managed manager instance lock (NFR-REL-5).

use std::{
    fs::{File, OpenOptions},
    io,
    path::Path,
};

/// Holds the exclusive lock for as long as the manager is serving.
///
/// The file is kept in place between runs so that contenders always lock the same inode.
/// The OS releases the lock even when the process exits without running destructors.
#[derive(Debug)]
pub struct ManagerLock {
    _file: File,
}

impl ManagerLock {
    /// Opens the instance lock and acquires it without waiting.
    pub fn try_acquire(path: &Path) -> io::Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        file.try_lock().map_err(io::Error::from)?;
        Ok(Self { _file: file })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_manager_fails_fast_and_the_stale_file_is_reusable() {
        let fixture = tempfile::tempdir().unwrap();
        let path = fixture.path().join("manager.lock");
        let first = ManagerLock::try_acquire(&path).unwrap();
        let error = ManagerLock::try_acquire(&path).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);

        drop(first);
        assert!(path.is_file());
        assert!(ManagerLock::try_acquire(&path).is_ok());
    }
}
