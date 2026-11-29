//! Linux process identity, detached launch and group termination.

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::{
            fs::{MetadataExt, OpenOptionsExt},
            process::{CommandExt, ExitStatusExt},
        },
    },
    path::Path,
    process::{Child, Command, ExitStatus, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    thread,
    time::{Duration, Instant},
};

use application::comfy_runtime::ProcessState;
use domain::comfy_runtime::ProcessIdentity;

use super::RuntimeSettings;

// The stdin handshake prevents ComfyUI from starting before its identity is recorded.
// Bash then disconnects stdin and sends both output streams to container PID 1 and the log.
const LAUNCH: &str = r#"
read -r launch || exit 1
exec </dev/null
exec $CMD > >(tee -a "$PROGRAM_LOG" >/proc/1/fd/1) 2>&1
"#;
const TERM_GRACE: Duration = Duration::from_secs(10);
const KILL_GRACE: Duration = Duration::from_secs(1);
const STOP_POLL: Duration = Duration::from_millis(100);

pub(super) struct Process {
    identity: ProcessIdentity,
    dir: ProcDir,
    child: Option<Child>,
}

impl Process {
    pub(super) fn adopt(path: &Path) -> io::Result<Option<Self>> {
        let Some(record) = read_pid_file(path)? else {
            return Ok(None);
        };
        if let Some(identity) = parse_identity(&record)
            && let Some(dir) = ProcDir::open(identity.pid())?
            && dir
                .stat()?
                .is_some_and(|stat| stat.is_leader(identity) && stat.alive())
        {
            return Ok(Some(Self {
                identity,
                dir,
                child: None,
            }));
        }
        remove_pid_file(path)?;
        Ok(None)
    }

    pub(super) fn launch(settings: &RuntimeSettings, path: &Path) -> io::Result<Self> {
        let mut command = Command::new("bash");
        command
            .args(["-c", LAUNCH])
            .current_dir(&settings.cwd)
            .env("CMD", &settings.command)
            .env("PROGRAM_LOG", &settings.program_log)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // SAFETY: Only the async-signal-safe setsid syscall and errno access run before exec.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() == -1 {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(())
                }
            });
        }
        let mut child = command.spawn()?;
        let pid = i32::try_from(child.id()).expect("Linux returns a positive pid_t");
        let mut recorded = false;
        let setup = (|| {
            let dir = ProcDir::open(pid)?.ok_or_else(missing_process)?;
            let stat = dir.stat()?.ok_or_else(missing_process)?;
            let identity =
                ProcessIdentity::new(pid, stat.start_time).ok_or_else(missing_process)?;
            if !stat.is_leader(identity) || !stat.alive() {
                return Err(missing_process());
            }
            write_pid_file(path, identity)?;
            recorded = true;
            child
                .stdin
                .take()
                .expect("piped stdin")
                .write_all(b"start\n")?;
            Ok((identity, dir))
        })();
        match setup {
            Ok((identity, dir)) => Ok(Self {
                identity,
                dir,
                child: Some(child),
            }),
            Err(error) => {
                // This direct child is still held unreaped, and has not passed the handshake.
                let _ = child.kill();
                let _ = child.wait();
                if recorded {
                    let _ = remove_pid_file(path);
                }
                Err(error)
            }
        }
    }

    pub(super) fn identity(&self) -> ProcessIdentity {
        self.identity
    }

    pub(super) fn inspect(&mut self) -> io::Result<ProcessState> {
        if let Some(child) = self.child.as_mut()
            && let Some(status) = child.try_wait()?
        {
            return Ok(exited(Some(status)));
        }
        match self.dir.stat()? {
            Some(stat) if stat.is_leader(self.identity) && stat.alive() => Ok(ProcessState::Alive),
            Some(stat) if stat.is_leader(self.identity) => {
                let status = match self.child.as_mut() {
                    Some(child) => {
                        // A departing child can be visible in proc before it is waitable.
                        let Some(status) = child.try_wait()? else {
                            return Ok(ProcessState::Alive);
                        };
                        Some(status)
                    }
                    None => stat.exit_status,
                };
                Ok(exited(status))
            }
            _ => Ok(exited(None)),
        }
    }

    pub(super) fn stop(&mut self) -> io::Result<()> {
        let mut group = ProcessGroup::new(self)?;
        group.signal(libc::SIGTERM)?;
        if !group.wait_until_empty(TERM_GRACE)? {
            group.signal(libc::SIGKILL)?;
            if !group.wait_until_empty(KILL_GRACE)? {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "the owned process group is still alive",
                ));
            }
        }
        Ok(())
    }

    fn try_reap(&mut self) -> io::Result<bool> {
        match self.child.as_mut() {
            Some(child) => Ok(child.try_wait()?.is_some()),
            None => Ok(true),
        }
    }
}

fn exited(status: Option<ExitStatus>) -> ProcessState {
    ProcessState::Exited {
        code: status.and_then(|status| status.code()),
        signal: status.and_then(|status| status.signal()),
    }
}

enum SignalMode {
    ChildGroup,
    GroupFd,
    MemberFds,
}

struct ProcessGroup<'a> {
    leader: &'a mut Process,
    mode: SignalMode,
    members: Vec<ProcDir>,
}

impl<'a> ProcessGroup<'a> {
    fn new(leader: &'a mut Process) -> io::Result<Self> {
        let mode = if leader.child.is_some() {
            SignalMode::ChildGroup
        } else {
            match leader.dir.signal(0, libc::PIDFD_SIGNAL_PROCESS_GROUP) {
                Ok(_) => SignalMode::GroupFd,
                Err(error) if error.raw_os_error() == Some(libc::EINVAL) => SignalMode::MemberFds,
                Err(error) => return Err(error),
            }
        };
        Ok(Self {
            leader,
            mode,
            members: Vec::new(),
        })
    }

    fn signal(&mut self, signal: i32) -> io::Result<()> {
        self.refresh_members()?;
        match self.mode {
            SignalMode::ChildGroup => {
                // SAFETY: the unreaped child pins this positive PGID. It put itself in a
                // separate session before exec, and no other code reaps it during stop.
                signal_result(unsafe { libc::kill(-self.leader.identity.pid(), signal) }.into())
                    .map(|_| ())
            }
            SignalMode::GroupFd => self
                .leader
                .dir
                .signal(signal, libc::PIDFD_SIGNAL_PROCESS_GROUP)
                .map(|_| ()),
            SignalMode::MemberFds => {
                // The group flag arrived in Linux 6.9. On older kernels signal only confirmed
                // members through proc descriptors, never through a potentially recycled PGID.
                for member in &self.members {
                    if member
                        .stat()?
                        .is_some_and(|stat| stat.in_group(self.leader.identity.pid()))
                    {
                        member.signal(signal, 0)?;
                    }
                }
                Ok(())
            }
        }
    }

    fn wait_until_empty(&mut self, timeout: Duration) -> io::Result<bool> {
        let deadline = Instant::now() + timeout;
        loop {
            self.refresh_members()?;
            // Reaping releases the PGID pin for a direct child. Only do it after the group is empty.
            if !self.any_alive()? && self.leader.try_reap()? {
                return Ok(true);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(false);
            }
            thread::sleep(STOP_POLL.min(remaining));
        }
    }

    fn any_alive(&self) -> io::Result<bool> {
        let group = self.leader.identity.pid();
        for member in &self.members {
            if member
                .stat()?
                .is_some_and(|stat| stat.in_group(group) && stat.alive())
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn refresh_members(&mut self) -> io::Result<()> {
        let group = self.leader.identity.pid();
        let mut found = Vec::new();
        for entry in fs::read_dir("/proc")? {
            let entry = entry?;
            let name = entry.file_name();
            if let Some(pid) = name.to_str().and_then(|name| name.parse().ok())
                && let Some(dir) = visible_process(ProcDir::open(pid))?
                && visible_process(dir.stat())?.is_some_and(|stat| stat.in_group(group))
            {
                found.push(dir);
            }
        }

        // Accept the scan only if a previously verified descriptor still pins the session.
        // A proc descriptor never retargets to a new process when its numeric PID is reused.
        if self
            .leader
            .dir
            .stat()?
            .is_some_and(|stat| stat.is_leader(self.leader.identity))
            || matches!(self.mode, SignalMode::GroupFd)
                && self
                    .leader
                    .dir
                    .signal(0, libc::PIDFD_SIGNAL_PROCESS_GROUP)?
        {
            self.members = found;
        } else {
            for member in &self.members {
                if member.stat()?.is_some_and(|stat| stat.session == group) {
                    self.members = found;
                    break;
                }
            }
        }
        Ok(())
    }
}

struct ProcDir(File);

impl ProcDir {
    fn open(pid: i32) -> io::Result<Option<Self>> {
        let dir = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(format!("/proc/{pid}"));
        absent_process(dir).map(|file| file.map(Self))
    }

    fn stat(&self) -> io::Result<Option<ProcStat>> {
        // SAFETY: self owns the directory, the relative name is NUL-terminated and valid.
        let raw = unsafe {
            libc::openat(
                self.0.as_raw_fd(),
                c"stat".as_ptr(),
                libc::O_RDONLY | libc::O_CLOEXEC,
            )
        };
        if raw == -1 {
            return absent_process(Err(io::Error::last_os_error()));
        }
        // SAFETY: openat just returned a new, owned descriptor.
        let mut stat = unsafe { File::from_raw_fd(raw) };
        let mut data = Vec::new();
        if absent_process(stat.read_to_end(&mut data))?.is_none() {
            return Ok(None);
        }
        ProcStat::parse(&data)
            .map(Some)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid proc stat"))
    }

    fn signal(&self, signal: i32, flags: libc::c_uint) -> io::Result<bool> {
        // SAFETY: a Linux /proc/<pid> directory fd is accepted by pidfd_send_signal. Null
        // siginfo asks the kernel to fill in the sender. The fd pins process identity.
        let result = unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                self.0.as_raw_fd(),
                signal,
                std::ptr::null::<libc::siginfo_t>(),
                flags,
            )
        };
        signal_result(result)
    }
}

fn signal_result(result: libc::c_long) -> io::Result<bool> {
    if result == -1 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::ESRCH) {
            return Err(error);
        }
        return Ok(false);
    }
    Ok(true)
}

fn absent_process<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if matches!(error.raw_os_error(), Some(libc::ENOENT | libc::ESRCH)) => Ok(None),
        Err(error) => Err(error),
    }
}

fn visible_process<T>(result: io::Result<Option<T>>) -> io::Result<Option<T>> {
    match result {
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => Ok(None),
        result => result,
    }
}

fn missing_process() -> io::Error {
    io::Error::new(
        io::ErrorKind::NotFound,
        "launch process identity is unavailable",
    )
}

struct ProcStat {
    state: u8,
    group: i32,
    session: i32,
    threads: u32,
    start_time: u64,
    exit_status: Option<ExitStatus>,
}

impl ProcStat {
    fn parse(data: &[u8]) -> Option<Self> {
        let text = String::from_utf8_lossy(data);
        // The comm field may contain spaces, parentheses and even newlines.
        let (_, fields) = text.rsplit_once(") ")?;
        let mut fields = fields.split_ascii_whitespace();
        let state = *fields.next()?.as_bytes().first()?;
        let group = fields.nth(1)?.parse().ok()?;
        let session = fields.next()?.parse().ok()?;
        let threads = fields.nth(13)?.parse().ok()?;
        let start_time = fields.nth(1)?.parse().ok()?;
        let exit_status = fields
            .nth(29)
            .and_then(|field| field.parse().ok())
            .map(ExitStatus::from_raw);
        Some(Self {
            state,
            group,
            session,
            threads,
            start_time,
            exit_status,
        })
    }

    fn alive(&self) -> bool {
        // The leader can exit before the last thread, in which case Linux cannot reap it yet.
        self.threads > 1 || !matches!(self.state, b'Z' | b'X' | b'x')
    }

    fn in_group(&self, group: i32) -> bool {
        self.group == group && self.session == group
    }

    fn is_leader(&self, identity: ProcessIdentity) -> bool {
        self.in_group(identity.pid()) && self.start_time == identity.start_time()
    }
}

fn parse_identity(contents: &str) -> Option<ProcessIdentity> {
    let mut fields = contents.split_ascii_whitespace();
    let pid = fields.next()?.parse().ok()?;
    let start_time = fields.next()?.parse().ok()?;
    if fields.next().is_some() {
        return None;
    }
    ProcessIdentity::new(pid, start_time)
}

fn read_pid_file(path: &Path) -> io::Result<Option<String>> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path);
    let Some(file) = absent_process(file)? else {
        return Ok(None);
    };
    let metadata = file.metadata()?;
    // SAFETY: geteuid has no arguments and does not change process state.
    if !metadata.is_file() || metadata.uid() != unsafe { libc::geteuid() } {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "unsafe ComfyUI PID file",
        ));
    }
    let mut bytes = Vec::new();
    file.take(128).read_to_end(&mut bytes)?;
    Ok(Some(if bytes.len() == 128 {
        String::new()
    } else {
        String::from_utf8(bytes).unwrap_or_default()
    }))
}

fn write_pid_file(path: &Path, identity: ProcessIdentity) -> io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let (temp, mut file) = loop {
        let nonce = NEXT.fetch_add(1, Ordering::Relaxed);
        let temp = path.with_extension(format!("pid.{}.{nonce}.tmp", std::process::id()));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp)
        {
            Ok(file) => break (temp, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    let result = writeln!(file, "{} {}", identity.pid(), identity.start_time())
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::rename(&temp, path));
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

pub(super) fn remove_pid_file(path: &Path) -> io::Result<()> {
    absent_process(fs::remove_file(path)).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(dir: &Path, command: &str) -> RuntimeSettings {
        RuntimeSettings {
            cwd: dir.to_owned(),
            command: command.to_owned(),
            program_log: dir.join("fixture.log"),
            port: 0,
            ready_timeout: Duration::from_secs(1),
            autorestart: false,
        }
    }

    fn until<T>(mut observe: impl FnMut() -> Option<T>) -> T {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if let Some(value) = observe() {
                return value;
            }
            assert!(
                Instant::now() < deadline,
                "process fixture did not reach expected state"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn refuses_a_reused_pid_and_an_unreaped_zombie() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("fixture.pid");
        let mut alive = Process::launch(&settings(dir.path(), "sleep 30"), &pid_file).unwrap();
        let identity = alive.identity();
        let stale = ProcessIdentity::new(identity.pid(), identity.start_time() + 1).unwrap();
        write_pid_file(&pid_file, stale).unwrap();
        assert!(Process::adopt(&pid_file).unwrap().is_none());
        assert!(!pid_file.exists());
        assert!(matches!(alive.inspect().unwrap(), ProcessState::Alive));
        alive.stop().unwrap();

        let mut exited = Process::launch(&settings(dir.path(), "false"), &pid_file).unwrap();
        until(|| exited.dir.stat().unwrap().filter(|stat| !stat.alive()));
        assert!(Process::adopt(&pid_file).unwrap().is_none());
        assert!(!pid_file.exists());
        assert!(matches!(
            exited.inspect().unwrap(),
            ProcessState::Exited { code: Some(1), .. }
        ));
    }

    #[test]
    fn stop_waits_for_worker_threads_after_the_leader_exits() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("fixture.pid");
        fs::write(
            dir.path().join("fixture.py"),
            r#"
import ctypes
import os
import signal
import threading
import time

signal.pthread_sigmask(signal.SIG_BLOCK, {signal.SIGTERM})

def finish_on_term():
    signal.sigwait({signal.SIGTERM})
    time.sleep(0.3)
    os._exit(0)

threading.Thread(target=finish_on_term).start()
ctypes.CDLL(None).pthread_exit(None)
"#,
        )
        .unwrap();
        let mut process =
            Process::launch(&settings(dir.path(), "python3 fixture.py"), &pid_file).unwrap();
        until(|| {
            process
                .dir
                .stat()
                .unwrap()
                .filter(|stat| stat.state == b'Z')
        });

        let mut adopted = Process::adopt(&pid_file).unwrap().unwrap();
        assert!(matches!(adopted.inspect().unwrap(), ProcessState::Alive));
        process.stop().unwrap();
        assert!(matches!(
            process.inspect().unwrap(),
            ProcessState::Exited { code: Some(0), .. }
        ));
    }

    #[test]
    fn adopted_group_member_descriptors_support_term_then_kill() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("fixture.pid");
        let child_file = dir.path().join("child.pid");
        fs::write(
            dir.path().join("fixture.sh"),
            "trap '' TERM\nsleep 30 &\nprintf '%s\\n' \"$!\" > child.pid\nwait\n",
        )
        .unwrap();
        let mut original =
            Process::launch(&settings(dir.path(), "bash fixture.sh"), &pid_file).unwrap();
        let child = until(|| {
            fs::read_to_string(&child_file)
                .ok()?
                .trim()
                .parse::<i32>()
                .ok()
        });
        let child = ProcDir::open(child).unwrap().unwrap();
        let mut adopted = Process::adopt(&pid_file).unwrap().unwrap();
        let mut group = ProcessGroup {
            leader: &mut adopted,
            mode: SignalMode::MemberFds,
            members: Vec::new(),
        };
        group.signal(libc::SIGTERM).unwrap();
        assert!(!group.wait_until_empty(Duration::from_millis(100)).unwrap());
        group.signal(libc::SIGKILL).unwrap();
        assert!(group.wait_until_empty(KILL_GRACE).unwrap());
        assert!(child.stat().unwrap().is_none_or(|stat| !stat.alive()));
        until(|| original.try_reap().unwrap().then_some(()));
    }
}
