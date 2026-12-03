//! # infra/system_metrics/windows.rs — Windows 原生系统内存与专用工作集采集实现
//!
//! 直接通过 Win32 / NT 原生 API 一次系统调用拿到整机进程父子关系与 `WorkingSetPrivateSize`
//! （专用工作集，与 Windows 任务管理器「内存」列默认展示口径完全对齐），避免拉起外部命令或遍历页表。
//!
//! ## Key Exports
//! - `capture_snapshot()`: 采集 Windows 宿主机总物理内存及全量进程专用工作集快照
//!
//! ## Dependencies
//! - External: `windows-sys`, `ntdll.dll`
//!
//! ## Constraints
//! - 仅在 `cfg(windows)` 下编译；不产生控制台黑窗，无子进程派生

use super::{HostMemoryInfo, OsMemorySnapshot, OsProcessMemory};
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::ProcessStatus::{
    K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX,
};
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

/// `NtQuerySystemInformation` 信息类别：SystemProcessInformation (5)
const SYSTEM_PROCESS_INFORMATION_CLASS: u32 = 5;

/// NTSTATUS: 缓冲区长度不足，需要扩容后重试
const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC0000004_u32 as i32;

/// 单次查询缓冲区上限（64 MB），防止异常系统状态下无限扩容导致 OOM
const MAX_NT_BUFFER_BYTES: usize = 64 * 1024 * 1024;

/// Windows NT `UNICODE_STRING` 结构体（UTF-16 编码字符串视图）
#[repr(C)]
struct UnicodeString {
    length: u16,
    maximum_length: u16,
    buffer: *mut u16,
}

/// Windows NT `SYSTEM_PROCESS_INFORMATION` 结构体前缀（与 Windows Vista ~ Windows 11 ABI 一致）。
///
/// 说明：相比逐个进程调用 `OpenProcess + QueryWorkingSetEx` 遍历几十万条页表，
/// `NtQuerySystemInformation(SystemProcessInformation)` 单次调用即可同时拿到：
/// - `working_set_private_size`（专用工作集字节数，即任务管理器“内存”列原值）
/// - `unique_process_id`（进程 PID）
/// - `inherited_from_unique_process_id`（父进程 PPID）
/// - `image_name`（进程镜像名）
#[repr(C)]
struct SystemProcessInformation {
    next_entry_offset: u32,
    number_of_threads: u32,
    working_set_private_size: i64,
    hard_fault_count: u32,
    number_of_threads_high_watermark: u32,
    cycle_time: u64,
    create_time: i64,
    user_time: i64,
    kernel_time: i64,
    image_name: UnicodeString,
    base_priority: i32,
    unique_process_id: *mut c_void,
    inherited_from_unique_process_id: *mut c_void,
    handle_count: u32,
    session_id: u32,
    unique_process_key: usize,
    peak_virtual_size: usize,
    virtual_size: usize,
    page_fault_count: u32,
    peak_working_set_size: usize,
    working_set_size: usize,
    quota_peak_paged_pool_usage: usize,
    quota_paged_pool_usage: usize,
    quota_peak_non_paged_pool_usage: usize,
    quota_non_paged_pool_usage: usize,
    pagefile_usage: usize,
    peak_pagefile_usage: usize,
    private_page_count: usize,
}

#[link(name = "ntdll")]
extern "system" {
    fn NtQuerySystemInformation(
        system_information_class: u32,
        system_information: *mut c_void,
        system_information_length: u32,
        return_length: *mut u32,
    ) -> i32;
}

/// 读取宿主机物理内存总量与可用量（调用 Win32 `GlobalMemoryStatusEx`）。
fn query_host_memory() -> Result<HostMemoryInfo, String> {
    let mut status: MEMORYSTATUSEX = unsafe { zeroed() };
    status.dwLength = size_of::<MEMORYSTATUSEX>() as u32;

    let ok = unsafe { GlobalMemoryStatusEx(&mut status) };
    if ok == 0 {
        return Err("调用 GlobalMemoryStatusEx 获取宿主机内存信息失败".to_string());
    }

    let total_bytes = status.ullTotalPhys;
    let available_bytes = status.ullAvailPhys.min(total_bytes);
    let used_bytes = total_bytes.saturating_sub(available_bytes);

    Ok(HostMemoryInfo {
        total_bytes,
        available_bytes,
        used_bytes,
    })
}

/// 当个别受限进程在 `NtQuerySystemInformation` 中返回 0 专用工作集时的二级兜底查询。
fn fallback_query_process_memory(pid: u32) -> Option<u64> {
    if pid == 0 {
        return None;
    }
    let handle: HANDLE = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return None;
    }

    let mut counters: PROCESS_MEMORY_COUNTERS_EX = unsafe { zeroed() };
    counters.cb = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;

    let ok = unsafe {
        K32GetProcessMemoryInfo(
            handle,
            (&mut counters as *mut PROCESS_MEMORY_COUNTERS_EX).cast(),
            counters.cb,
        )
    };
    unsafe {
        CloseHandle(handle);
    }

    if ok == 0 {
        return None;
    }

    // 优先取 PrivateUsage（专用提交字节）与 WorkingSetSize（常驻工作集）中较小者，贴近专用物理内存
    let private = counters.PrivateUsage as u64;
    let ws = counters.WorkingSetSize as u64;
    if private > 0 && ws > 0 {
        Some(private.min(ws))
    } else if ws > 0 {
        Some(ws)
    } else {
        Some(private)
    }
}

/// 解码 NT `UNICODE_STRING` 为 UTF-8 字符串（空指针或零长度安全返回空串）。
fn decode_unicode_string(us: &UnicodeString) -> String {
    if us.buffer.is_null() || us.length == 0 {
        return String::new();
    }
    let len_u16 = (us.length as usize) / 2;
    let slice = unsafe { std::slice::from_raw_parts(us.buffer, len_u16) };
    String::from_utf16_lossy(slice)
}

/// 一次性采集整机所有进程的 PID、PPID 与专用工作集。
fn query_all_processes() -> Result<Vec<OsProcessMemory>, String> {
    // 初始预分配 512 KB（常规桌面系统一般 300KB~1MB 即可一次命中，减少重试）
    let mut capacity: usize = 512 * 1024;
    // 使用 Vec<u64> 保证 8 字节自然对齐，满足 `SystemProcessInformation` 的对齐要求
    let mut buffer: Vec<u64>;

    loop {
        let words = capacity.div_ceil(size_of::<u64>());
        buffer = vec![0u64; words];
        let byte_len = (words * size_of::<u64>()) as u32;
        let mut return_len: u32 = 0;

        let status = unsafe {
            NtQuerySystemInformation(
                SYSTEM_PROCESS_INFORMATION_CLASS,
                buffer.as_mut_ptr().cast(),
                byte_len,
                &mut return_len,
            )
        };

        if status >= 0 {
            break;
        }

        if status == STATUS_INFO_LENGTH_MISMATCH {
            // 按内核提示的所需长度额外留出 64 KB 余量，防并发新启进程导致二次溢出
            let next_cap = (return_len as usize)
                .saturating_add(64 * 1024)
                .max(capacity.saturating_mul(2));
            if next_cap > MAX_NT_BUFFER_BYTES {
                return Err("系统进程快照缓冲区超过安全上限".to_string());
            }
            capacity = next_cap;
            continue;
        }

        return Err(format!(
            "NtQuerySystemInformation(SystemProcessInformation) 调用失败: 0x{:08X}",
            status as u32
        ));
    }

    let base_ptr = buffer.as_ptr().cast::<u8>();
    let total_bytes = buffer.len() * size_of::<u64>();
    let struct_size = size_of::<SystemProcessInformation>();
    let mut offset: usize = 0;
    let mut out = Vec::with_capacity(256);

    while offset.saturating_add(struct_size) <= total_bytes {
        let entry = unsafe { &*(base_ptr.add(offset).cast::<SystemProcessInformation>()) };
        let pid = entry.unique_process_id as usize as u32;
        let ppid = entry.inherited_from_unique_process_id as usize as u32;

        if pid > 0 {
            let mut mem_bytes = if entry.working_set_private_size > 0 {
                entry.working_set_private_size as u64
            } else {
                0
            };

            if mem_bytes == 0 {
                // 仅当专用工作集字段返回 0 且存在工作集时尝试轻度兜底
                let fallback = fallback_query_process_memory(pid);
                mem_bytes = fallback.unwrap_or(entry.working_set_size as u64);
            }

            let name = decode_unicode_string(&entry.image_name);
            out.push(OsProcessMemory {
                pid,
                ppid,
                memory_bytes: mem_bytes,
                name,
            });
        }

        if entry.next_entry_offset == 0 {
            break;
        }
        let next = offset.saturating_add(entry.next_entry_offset as usize);
        if next <= offset || next >= total_bytes {
            break;
        }
        offset = next;
    }

    Ok(out)
}

pub(super) fn capture_snapshot() -> Result<OsMemorySnapshot, String> {
    let host = query_host_memory()?;
    let processes = query_all_processes()?;
    Ok(OsMemorySnapshot {
        host,
        processes,
        metric_kind: "private_working_set",
    })
}
