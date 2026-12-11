use super::*;

const GIB: u64 = 1024 * 1024 * 1024;

fn write(root: &Path, path: &str, content: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

/// A 16 GiB host with 12 GiB available.
fn host(root: &Path) {
    write(
        root,
        "proc/meminfo",
        &format!(
            "MemTotal:       {} kB\nMemFree:        1 kB\nMemAvailable:   {} kB\n",
            16 * GIB / 1024,
            12 * GIB / 1024
        ),
    );
}

fn reading(at: Instant, used_secs: u64) -> CpuReading {
    CpuReading {
        at,
        used: Duration::from_secs(used_secs),
    }
}

#[test]
fn cgroup_v2_limit_and_inactive_cache_give_container_ram_and_cpu() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    host(root);
    write(root, "proc/self/cgroup", "0::/\n");
    write(
        root,
        "sys/fs/cgroup/memory.current",
        &format!("{}\n", 3 * GIB),
    );
    write(root, "sys/fs/cgroup/memory.max", &format!("{}\n", 4 * GIB));
    write(
        root,
        "sys/fs/cgroup/memory.stat",
        &format!("anon 1\ninactive_file {}\nactive_file 5\n", GIB),
    );
    write(
        root,
        "sys/fs/cgroup/cpu.stat",
        "usage_usec 2500000\nuser_usec 1\nsystem_usec 1\n",
    );

    assert_eq!(
        probe_memory(root),
        Some(Memory {
            used: 2 * GIB,
            total: 4 * GIB
        })
    );
    assert_eq!(cpu_time(root), Some(Duration::from_millis(2500)));
}

#[test]
fn cgroup_v2_without_a_limit_reports_the_host_total() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    host(root);
    write(root, "proc/self/cgroup", "0::/\n");
    write(
        root,
        "sys/fs/cgroup/memory.current",
        &format!("{}\n", 5 * GIB),
    );
    write(root, "sys/fs/cgroup/memory.max", "max\n");

    assert_eq!(
        probe_memory(root),
        Some(Memory {
            used: 5 * GIB,
            total: 16 * GIB
        })
    );
}

#[test]
fn a_shared_cgroup_namespace_uses_this_containers_own_directory() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    host(root);
    write(root, "proc/self/cgroup", "0::/docker/abc\n");
    // Host figures at the mount must not be shown as the container's.
    write(
        root,
        "sys/fs/cgroup/memory.current",
        &format!("{}\n", 9 * GIB),
    );
    write(root, "sys/fs/cgroup/cpu.stat", "usage_usec 900000000\n");
    let own = "sys/fs/cgroup/docker/abc";
    write(root, &format!("{own}/memory.current"), &format!("{GIB}\n"));
    write(
        root,
        &format!("{own}/memory.max"),
        &format!("{}\n", 2 * GIB),
    );
    write(root, &format!("{own}/cpu.stat"), "usage_usec 1000000\n");

    assert_eq!(
        probe_memory(root),
        Some(Memory {
            used: GIB,
            total: 2 * GIB
        })
    );
    assert_eq!(cpu_time(root), Some(Duration::from_secs(1)));
}

#[test]
fn the_host_root_cgroup_has_no_container_figures() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    host(root);
    write(root, "proc/self/cgroup", "0::/\n");
    // The root cgroup has cpu.stat but no memory.current.
    write(root, "sys/fs/cgroup/cpu.stat", "usage_usec 900000000\n");

    assert_eq!(cpu_time(root), None);
    assert_eq!(
        probe_memory(root),
        Some(Memory {
            used: 4 * GIB,
            total: 16 * GIB
        })
    );
}

#[test]
fn cgroup_v1_resolves_through_the_mount_roots_and_ignores_the_unlimited_value() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    host(root);
    write(
        root,
        "proc/self/cgroup",
        "9:memory:/docker/abc\n8:cpu,cpuacct:/docker/abc\n",
    );
    write(
        root,
        "sys/fs/cgroup/memory/memory.usage_in_bytes",
        &format!("{}\n", 6 * GIB),
    );
    write(
        root,
        "sys/fs/cgroup/memory/memory.limit_in_bytes",
        "9223372036854771712\n",
    );
    write(
        root,
        "sys/fs/cgroup/memory/memory.stat",
        &format!(
            "cache 1\ninactive_file 7\ntotal_inactive_file {}\n",
            2 * GIB
        ),
    );
    write(root, "sys/fs/cgroup/cpuacct/cpuacct.usage", "3000000000\n");

    assert_eq!(
        probe_memory(root),
        Some(Memory {
            used: 4 * GIB,
            total: 16 * GIB
        })
    );
    assert_eq!(cpu_time(root), Some(Duration::from_secs(3)));
}

#[test]
fn cgroup_usage_below_the_cache_and_above_the_limit_is_clamped() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    host(root);
    write(root, "proc/self/cgroup", "0::/\n");
    write(
        root,
        "sys/fs/cgroup/memory.current",
        &format!("{}\n", 3 * GIB),
    );
    write(root, "sys/fs/cgroup/memory.max", &format!("{GIB}\n"));
    assert_eq!(
        probe_memory(root),
        Some(Memory {
            used: GIB,
            total: GIB
        })
    );

    write(
        root,
        "sys/fs/cgroup/memory.stat",
        &format!("inactive_file {}\n", 4 * GIB),
    );
    assert_eq!(
        probe_memory(root),
        Some(Memory {
            used: 0,
            total: GIB
        })
    );
}

#[test]
fn meminfo_alone_reports_the_host_and_an_empty_root_reports_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert_eq!(probe_memory(root), None);
    assert_eq!(cpu_time(root), None);

    host(root);
    assert_eq!(
        probe_memory(root),
        Some(Memory {
            used: 4 * GIB,
            total: 16 * GIB
        })
    );
    assert_eq!(cpu_time(root), None);
}

#[test]
fn cpu_percent_is_relative_to_the_allotment() {
    let at = Instant::now();
    let later = at + Duration::from_secs(1);
    let end = CpuReading {
        at: later,
        used: Duration::from_secs(1),
    };
    assert_eq!(cpu_percent(reading(at, 0), end, 2), Some(50));
    assert_eq!(cpu_percent(reading(at, 0), end, 1), Some(100));
    // Counters and the clock are sampled slightly apart, so overload is capped.
    let busy = CpuReading {
        at: later,
        used: Duration::from_secs(5),
    };
    assert_eq!(cpu_percent(reading(at, 0), busy, 2), Some(100));
}

#[test]
fn cpu_percent_rejects_a_counter_that_went_backwards_and_zero_elapsed_time() {
    let at = Instant::now();
    let later = at + Duration::from_secs(1);
    assert_eq!(cpu_percent(reading(at, 5), reading(later, 4), 2), None);
    assert_eq!(cpu_percent(reading(at, 0), reading(at, 1), 2), None);
}

#[cfg(target_os = "linux")]
#[test]
fn reads_this_hosts_memory() {
    let memory = probe_memory(Path::new("/")).unwrap();
    assert!(memory.used > 0);
    assert!(memory.used <= memory.total);
}
