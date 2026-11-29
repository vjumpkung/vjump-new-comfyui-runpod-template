//! Non-Linux supervisor adapter for host-side builds and tests.

use std::{io, path::Path};

use application::comfy_runtime::ProcessState;
use domain::comfy_runtime::ProcessIdentity;

use super::RuntimeSettings;

pub(super) enum Process {}

impl Process {
    pub(super) fn adopt(_: &Path) -> io::Result<Option<Self>> {
        Ok(None)
    }

    pub(super) fn launch(_: &RuntimeSettings, _: &Path) -> io::Result<Self> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "ComfyUI supervision requires Linux",
        ))
    }

    pub(super) fn identity(&self) -> ProcessIdentity {
        match *self {}
    }

    pub(super) fn inspect(&mut self) -> io::Result<ProcessState> {
        match *self {}
    }

    pub(super) fn stop(&mut self) -> io::Result<()> {
        match *self {}
    }
}

pub(super) fn remove_pid_file(_: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_adapter_never_reads_or_removes_the_pid_file() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("process.pid");
        std::fs::write(&pid_file, "test fixture").unwrap();
        let settings = RuntimeSettings {
            cwd: dir.path().to_owned(),
            command: "fixture".to_owned(),
            program_log: dir.path().join("program.log"),
            port: 0,
            ready_timeout: std::time::Duration::from_secs(1),
            autorestart: false,
        };
        assert!(Process::adopt(&pid_file).unwrap().is_none());
        assert!(
            matches!(Process::launch(&settings, &pid_file), Err(e) if e.kind() == io::ErrorKind::Unsupported)
        );
        remove_pid_file(&pid_file).unwrap();
        assert_eq!(std::fs::read_to_string(&pid_file).unwrap(), "test fixture");
    }
}
