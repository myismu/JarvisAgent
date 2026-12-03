//! # infra/system_metrics/mod.rs — 跨平台操作系统内存与进程快照采集入口
//!
//! 屏蔽 Windows / Linux / macOS 底层系统调用差异，统一输出宿主机总物理内存与整机进程表（含父子关系与专用内存字节数）。
//! 本模块位于 `infra` 基础设施层，只依赖标准库与 OS 原生 API，绝不反向依赖 `core` 或 `command`。
//!
//! ## Key Exports
//! - `HostMemoryInfo`: 宿主机物理内存总量、可用量与已用量
//! - `OsProcessMemory`: 单个进程的 PID、父 PID、名称与物理内存占用
//! - `OsMemorySnapshot`: 单次采样返回的宿主机与全量进程快照
//! - `capture_os_memory_snapshot()`: 执行一次原生系统内存与进程快照采集
//!
//! ## Dependencies
//! - External: `windows-sys` (Windows), `libc` (Unix)
//!
//! ## Constraints
//! - 属于阻塞式系统调用，异步场景请在 `tokio::task::spawn_blocking` 中调用

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

/// 宿主机物理内存概览（单位：字节）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostMemoryInfo {
    /// 宿主机物理内存总量（字节）
    pub total_bytes: u64,
    /// 宿主机当前可用物理内存（字节）
    pub available_bytes: u64,
    /// 宿主机当前已用物理内存（字节，即 `total - available`）
    pub used_bytes: u64,
}

/// 单个操作系统进程的内存快照条目（类比 Java 中的不可变值对象 VO）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OsProcessMemory {
    /// 进程号（PID）
    pub pid: u32,
    /// 父进程号（PPID），用于构建整棵进程树
    pub ppid: u32,
    /// 该进程当前占用的物理内存（字节；Windows 为 Private Working Set 专用工作集）
    pub memory_bytes: u64,
    /// 进程镜像名称（如 `jarvisagent.exe`、`msedgewebview2.exe`、`java.exe`）
    pub name: String,
}

/// 一次原生系统内存与进程快照采集的完整结果
#[derive(Debug, Clone)]
pub struct OsMemorySnapshot {
    /// 宿主机总物理内存与使用情况
    pub host: HostMemoryInfo,
    /// 全系统活跃进程快照列表
    pub processes: Vec<OsProcessMemory>,
    /// 内存统计口径标识：`"private_working_set"` | `"pss"` | `"rss"`
    pub metric_kind: &'static str,
}

/// 执行一次跨平台原生内存与进程快照采集。
///
/// 注意：内部涉及同步 OS 系统调用（微秒至毫秒级），调用方在 Tokio 异步上下文中应包在
/// `tokio::task::spawn_blocking` 里执行，避免占用异步工作线程。
pub fn capture_os_memory_snapshot() -> Result<OsMemorySnapshot, String> {
    #[cfg(windows)]
    {
        windows::capture_snapshot()
    }
    #[cfg(unix)]
    {
        unix::capture_snapshot()
    }
    #[cfg(not(any(windows, unix)))]
    {
        Err("当前操作系统暂不支持原生内存快照采集".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 冒烟测试：能成功拿到宿主机物理内存，且能在进程快照中查到当前测试进程自身
    #[test]
    fn capture_snapshot_includes_current_process_and_host_memory() {
        let snapshot = capture_os_memory_snapshot().expect("原生内存快照采集不应失败");
        assert!(
            snapshot.host.total_bytes > 0,
            "宿主机总物理内存应大于 0"
        );
        assert!(
            snapshot.host.used_bytes <= snapshot.host.total_bytes,
            "已用内存不应超过总物理内存"
        );

        let self_pid = std::process::id();
        let self_proc = snapshot
            .processes
            .iter()
            .find(|p| p.pid == self_pid)
            .expect("进程快照中必须包含当前进程自身");
        assert!(
            self_proc.memory_bytes > 0,
            "当前进程的内存占用应大于 0，实际为 {}",
            self_proc.memory_bytes
        );
    }
}
