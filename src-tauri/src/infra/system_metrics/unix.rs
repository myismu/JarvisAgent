//! # infra/system_metrics/unix.rs — Linux / macOS 原生系统内存与进程快照采集实现
//!
//! 在类 Unix 平台上通过原生接口读取宿主机总物理内存与活跃进程的内存占用，
//! 与 Windows 端共享同一套 `OsMemorySnapshot` 输出契约。
//!
//! ## Key Exports
//! - `capture_snapshot()`: 采集 Linux / macOS 宿主机总物理内存与进程快照
//!
//! ## Dependencies
//! - External: `libc`
//!
//! ## Constraints
//! - 仅在 `cfg(unix)` 下编译；Linux 优先读取 `Pss`（按比例常驻内存）并在无权限时平滑回落 `Rss`

use super::{HostMemoryInfo, OsMemorySnapshot, OsProcessMemory};

#[cfg(target_os = "linux")]
pub(super) fn capture_snapshot() -> Result<OsMemorySnapshot, String> {
    let host = read_linux_host_memory()?;
    let (processes, used_pss) = read_linux_processes()?;
    Ok(OsMemorySnapshot {
        host,
        processes,
        metric_kind: if used_pss { "pss" } else { "rss" },
    })
}

#[cfg(target_os = "linux")]
fn read_linux_host_memory() -> Result<HostMemoryInfo, String> {
    let content = std::fs::read_to_string("/proc/meminfo")
        .map_err(|e| format!("读取 /proc/meminfo 失败: {}", e))?;

    let mut total_kb: u64 = 0;
    let mut avail_kb: Option<u64> = None;
    let mut free_kb: u64 = 0;

    for line in content.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            total_kb = parse_meminfo_kb(rest);
        } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
            avail_kb = Some(parse_meminfo_kb(rest));
        } else if let Some(rest) = line.strip_prefix("MemFree:") {
            free_kb = parse_meminfo_kb(rest);
        }
    }

    let total_bytes = total_kb.saturating_mul(1024);
    let available_bytes = avail_kb
        .unwrap_or(free_kb)
        .saturating_mul(1024)
        .min(total_bytes);
    let used_bytes = total_bytes.saturating_sub(available_bytes);

    Ok(HostMemoryInfo {
        total_bytes,
        available_bytes,
        used_bytes,
    })
}

#[cfg(target_os = "linux")]
fn parse_meminfo_kb(rest: &str) -> u64 {
    rest.split_whitespace()
        .next()
        .and_then(|num| num.parse::<u64>().ok())
        .unwrap_or(0)
}

#[cfg(target_os = "linux")]
fn read_linux_processes() -> Result<(Vec<OsProcessMemory>, bool), String> {
    let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(4096) as u64;
    let entries = std::fs::read_dir("/proc").map_err(|e| format!("遍历 /proc 目录失败: {}", e))?;
    let mut out = Vec::with_capacity(128);
    let mut any_pss = false;

    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(pid_str) = file_name.to_str() else {
            continue;
        };
        let Ok(pid) = pid_str.parse::<u32>() else {
            continue;
        };

        let proc_dir = entry.path();
        let Ok(stat) = std::fs::read_to_string(proc_dir.join("stat")) else {
            continue;
        };
        let Some((name, ppid, rss_pages)) = parse_linux_proc_stat(&stat) else {
            continue;
        };

        // 优先从 smaps_rollup 取 Pss（按比例分摊共享页，最贴近多进程真实物理开销）
        let pss_bytes = std::fs::read_to_string(proc_dir.join("smaps_rollup"))
            .ok()
            .and_then(|s| parse_linux_smaps_pss(&s));
        let memory_bytes = if let Some(pss) = pss_bytes {
            any_pss = true;
            pss
        } else {
            rss_pages.saturating_mul(page_size)
        };

        out.push(OsProcessMemory {
            pid,
            ppid,
            memory_bytes,
            name,
        });
    }

    Ok((out, any_pss))
}

#[cfg(target_os = "linux")]
fn parse_linux_proc_stat(stat: &str) -> Option<(String, u32, u64)> {
    let open = stat.find('(')?;
    let close = stat.rfind(')')?;
    if close <= open {
        return None;
    }
    let name = stat[open + 1..close].to_string();
    let after = stat.get(close + 2..)?;
    let fields: Vec<&str> = after.split_whitespace().collect();
    // fields[0]=state, fields[1]=ppid, fields[21]=rss(第 24 列)
    let ppid = fields.get(1)?.parse::<u32>().ok()?;
    let rss_pages = fields
        .get(21)
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    Some((name, ppid, rss_pages))
}

#[cfg(target_os = "linux")]
fn parse_linux_smaps_pss(content: &str) -> Option<u64> {
    for line in content.lines() {
        if let Some(rest) = line.strip_prefix("Pss:") {
            let kb = parse_meminfo_kb(rest);
            return Some(kb.saturating_mul(1024));
        }
    }
    None
}

#[cfg(not(target_os = "linux"))]
pub(super) fn capture_snapshot() -> Result<OsMemorySnapshot, String> {
    // macOS / BSD 通用实现：sysconf 获取总物理内存，ps 仅作非 Linux Unix 兜底
    let pages = unsafe { libc::sysconf(libc::_SC_PHYS_PAGES) }.max(0) as u64;
    let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(4096) as u64;
    let total_bytes = pages.saturating_mul(page_size);

    let output = std::process::Command::new("ps")
        .args(["-axo", "pid=,ppid=,rss=,comm="])
        .output()
        .map_err(|e| format!("读取 Unix 进程表失败: {}", e))?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut processes = Vec::new();
    let mut total_rss: u64 = 0;

    for line in stdout.lines() {
        let mut parts = line.split_whitespace();
        let Some(pid) = parts.next().and_then(|s| s.parse::<u32>().ok()) else {
            continue;
        };
        let Some(ppid) = parts.next().and_then(|s| s.parse::<u32>().ok()) else {
            continue;
        };
        let rss_kb = parts
            .next()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        let name = parts.collect::<Vec<_>>().join(" ");
        let memory_bytes = rss_kb.saturating_mul(1024);
        total_rss = total_rss.saturating_add(memory_bytes);
        processes.push(OsProcessMemory {
            pid,
            ppid,
            memory_bytes,
            name,
        });
    }

    let used_bytes = total_rss.min(total_bytes);
    let available_bytes = total_bytes.saturating_sub(used_bytes);

    Ok(OsMemorySnapshot {
        host: HostMemoryInfo {
            total_bytes,
            available_bytes,
            used_bytes,
        },
        processes,
        metric_kind: "rss",
    })
}
