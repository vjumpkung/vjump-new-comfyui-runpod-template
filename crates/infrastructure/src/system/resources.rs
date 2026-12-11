//! Container CPU and RAM use from cgroup v2 or v1 files (FR-BE-SYS-7).

#[cfg(test)]
mod tests;

use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use super::Memory;

const CPU_WINDOW: Duration = Duration::from_secs(1);

#[derive(Clone, Copy)]
struct CpuReading {
    at: Instant,
    used: Duration,
}

/// Percent of the container's CPU allotment used over one second, if a container cgroup is visible.
pub(super) async fn probe_cpu(root: &'static Path) -> Option<u8> {
    let start = read_cpu(root).await?;
    tokio::time::sleep(CPU_WINDOW).await;
    let end = read_cpu(root).await?;
    // available_parallelism already accounts for affinity and the cgroup CPU quota.
    cpu_percent(start, end, std::thread::available_parallelism().ok()?.get())
}

async fn read_cpu(root: &'static Path) -> Option<CpuReading> {
    tokio::task::spawn_blocking(move || {
        let used = cpu_time(root)?;
        Some(CpuReading {
            at: Instant::now(),
            used,
        })
    })
    .await
    .ok()?
}

fn cpu_percent(start: CpuReading, end: CpuReading, cores: usize) -> Option<u8> {
    let used = end.used.checked_sub(start.used)?.as_secs_f64();
    let available = end.at.duration_since(start.at).as_secs_f64() * cores as f64;
    (available > 0.0).then(|| (used / available * 100.0).round().min(100.0) as u8)
}

/// Total CPU time the container has used.
fn cpu_time(root: &Path) -> Option<Duration> {
    if let Some(dir) = cgroup(root, "", "memory.current") {
        let stat = fs::read_to_string(dir.join("cpu.stat")).ok()?;
        return field(&stat, "usage_usec").map(Duration::from_micros);
    }
    let dir = cgroup(root, "cpuacct", "cpuacct.usage")?;
    number(&dir.join("cpuacct.usage")).map(Duration::from_nanos)
}

/// The container's RAM use, or the host's when no container cgroup is visible.
pub(super) fn probe_memory(root: &Path) -> Option<Memory> {
    // (controller, usage file, limit file, page cache field in memory.stat)
    const LAYOUTS: [(&str, &str, &str, &str); 2] = [
        ("", "memory.current", "memory.max", "inactive_file"),
        (
            "memory",
            "memory.usage_in_bytes",
            "memory.limit_in_bytes",
            "total_inactive_file",
        ),
    ];
    let meminfo = fs::read_to_string(root.join("proc/meminfo")).ok()?;
    let host_total = field(&meminfo, "MemTotal:")?.checked_mul(1024)?;
    let container = LAYOUTS
        .iter()
        .find_map(|&(controller, usage, limit, cache)| {
            let dir = cgroup(root, controller, usage)?;
            let used = number(&dir.join(usage))?;
            let stat = fs::read_to_string(dir.join("memory.stat")).unwrap_or_default();
            let used = used.saturating_sub(field(&stat, cache).unwrap_or(0));
            // `max` and the v1 "no limit" value both resolve to the host total.
            let total = number(&dir.join(limit)).map_or(host_total, |limit| limit.min(host_total));
            Some(Memory {
                used: used.min(total),
                total,
            })
        });
    container.or_else(|| {
        let available = field(&meminfo, "MemAvailable:")?.checked_mul(1024)?;
        Some(Memory {
            used: host_total.saturating_sub(available),
            total: host_total,
        })
    })
}

/// This container's directory in a hierarchy; `controller` is empty for v2. Our own path comes
/// first, because a shared cgroup namespace mounts the host's whole tree. `marker` is a file
/// the host's root cgroup does not have.
fn cgroup(root: &Path, controller: &str, marker: &str) -> Option<PathBuf> {
    let mount = root.join("sys/fs/cgroup").join(controller);
    let membership = fs::read_to_string(root.join("proc/self/cgroup")).unwrap_or_default();
    let own = membership.lines().find_map(|line| {
        let mut fields = line.splitn(3, ':').skip(1);
        let (controllers, path) = (fields.next()?, fields.next()?);
        controllers
            .split(',')
            .any(|name| name == controller)
            .then(|| mount.join(path.trim_start_matches('/')))
    });
    own.into_iter()
        .chain([mount])
        .find(|dir| dir.join(marker).is_file())
}

/// The second word of the line whose first word is `key`.
fn field(text: &str, key: &str) -> Option<u64> {
    text.lines().find_map(|line| {
        let mut words = line.split_whitespace();
        if words.next()? != key {
            return None;
        }
        words.next()?.parse().ok()
    })
}

fn number(path: &Path) -> Option<u64> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}
