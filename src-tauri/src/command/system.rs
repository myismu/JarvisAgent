//! # command/system.rs — 应用内存占用监控与空闲资源联动释放 Tauri 命令
//!
//! 暴露给前端侧边栏内存微标与浮层的薄胶水命令：
//! - `get_app_memory_metrics`: 采集应用及全部托管子进程的精确内存快照（Windows 下覆盖 WebView2 进程组）
//! - `reclaim_idle_memory`: 按目标（LSP / MCP / 缓存 / 全部）一键释放当前未在干活的常驻资源
//!
//! ## Key Exports
//! - `get_app_memory_metrics()`: 查询应用内存快照与分类明细
//! - `reclaim_idle_memory()`: 手动释放空闲 LSP / MCP / 冷会话与快照缓存
//!
//! ## Dependencies
//! - Internal: `crate::core::system_metrics`, `crate::infra::system_metrics`, `crate::core::{lsp, mcp, github, runtime, session}`
//! - External: `tauri`, `tokio`, `webview2-com` (Windows), `windows-core` (Windows)
//!
//! ## Constraints
//! - 遵循命令层错误规范，所有命令统一返回 `Result<_, CommandError>`
//! - WebView2 PID 采样在窗口 UI 线程异步回调并设 500ms 超时保护；OS 系统调用放进 `spawn_blocking`

use crate::core::github::CloneTaskManagerState;
use crate::core::lsp::LspManagerState;
use crate::core::mcp::McpManagerState;
use crate::core::runtime::{SessionManager, SnapshotRegistry};
use crate::core::session;
use crate::core::system_metrics::{
    aggregate_memory_snapshot, AppMemorySnapshot, MemoryAggregationInput, MemoryReclaimResult,
    MemoryReclaimTarget,
};
use crate::infra::background::BackgroundState;
use crate::infra::system_metrics::capture_os_memory_snapshot;
use crate::infra::types::error::CommandError;
use std::collections::HashSet;
use std::time::Duration;
use tauri::{AppHandle, Manager, State};

/// Windows 上读取全部已打开 Tauri 窗口（主窗口 + 独立监控窗口）关联的 WebView2 进程 PID 列表。
///
/// 优先通过 `ICoreWebView2Environment8::GetProcessInfos` 获取完整的浏览器/渲染/GPU/网络子进程清单；
/// 若运行环境 WebView2 版本较老不支持 `Environment8`，自动回落保留 `BrowserProcessId`（后续仍会做子进程树展开）。
#[cfg(windows)]
async fn collect_webview_pids(app: &AppHandle) -> Vec<u32> {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2Environment8, ICoreWebView2_2,
    };
    use windows_core::Interface;

    let windows: Vec<_> = app.webview_windows().into_values().collect();
    let mut pid_set: HashSet<u32> = HashSet::new();

    for win in windows {
        let (tx, rx) = tokio::sync::oneshot::channel::<Vec<u32>>();
        let dispatch_res = win.with_webview(move |platform_webview| {
            let mut local_pids = Vec::new();
            unsafe {
                let controller = platform_webview.controller();
                if let Ok(webview) = controller.CoreWebView2() {
                    let mut browser_pid: u32 = 0;
                    if webview.BrowserProcessId(&mut browser_pid).is_ok() && browser_pid > 0 {
                        local_pids.push(browser_pid);
                    }

                    if let Ok(webview2) = webview.cast::<ICoreWebView2_2>() {
                        if let Ok(env) = webview2.Environment() {
                            if let Ok(env8) = env.cast::<ICoreWebView2Environment8>() {
                                if let Ok(infos) = env8.GetProcessInfos() {
                                    let mut count: u32 = 0;
                                    if infos.Count(&mut count).is_ok() {
                                        for idx in 0..count {
                                            if let Ok(info) = infos.GetValueAtIndex(idx) {
                                                let mut proc_id: i32 = 0;
                                                if info.ProcessId(&mut proc_id).is_ok()
                                                    && proc_id > 0
                                                {
                                                    local_pids.push(proc_id as u32);
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            let _ = tx.send(local_pids);
        });

        if dispatch_res.is_ok() {
            if let Ok(Ok(pids)) = tokio::time::timeout(Duration::from_millis(500), rx).await {
                pid_set.extend(pids);
            }
        }
    }

    pid_set.into_iter().collect()
}

/// 非 Windows 平台 WebView 进程通常直接作为主进程子进程存在，由主进程树兜底统计。
#[cfg(not(windows))]
async fn collect_webview_pids(_app: &AppHandle) -> Vec<u32> {
    Vec::new()
}

/// 查询当前应用及全部托管子进程的实时内存占用快照与分类明细。
#[tauri::command]
pub async fn get_app_memory_metrics(
    app: AppHandle,
    lsp_state: State<'_, LspManagerState>,
    mcp_state: State<'_, McpManagerState>,
    bg_state: State<'_, BackgroundState>,
    clone_state: State<'_, CloneTaskManagerState>,
    session_manager: State<'_, SessionManager>,
    snapshot_registry: State<'_, SnapshotRegistry>,
) -> Result<AppMemorySnapshot, CommandError> {
    // 读取当前活跃会话 ID（在清理缓存与统计可驱逐数时保护当前会话）
    let active_session_id = tokio::task::spawn_blocking(session::get_last_active_session_id)
        .await
        .ok()
        .flatten();
    let protect_sid = active_session_id.as_deref();

    // 并发收集各类进程种子、WebView2 PID 与可释放缓存数量
    let (
        webview_pids,
        lsp_seeds,
        mcp_seeds,
        background_pids,
        evictable_sessions,
        evictable_snapshots,
    ) = tokio::join!(
        collect_webview_pids(&app),
        lsp_state.0.list_active_process_seeds(),
        mcp_state.0.list_running_process_seeds(),
        async {
            let guard = bg_state.0.lock().await;
            guard.list_running_pids()
        },
        session_manager.count_evictable_sessions(protect_sid),
        async {
            let guard = snapshot_registry.0.read().await;
            guard.count_evictable(protect_sid).await
        },
    );
    let clone_pids = clone_state.0.list_active_pids();

    let input = MemoryAggregationInput {
        main_pid: std::process::id(),
        webview_pids,
        lsp_seeds,
        mcp_seeds,
        background_pids,
        clone_pids,
        evictable_cache_count: evictable_sessions.saturating_add(evictable_snapshots),
    };

    // 操作系统快照读取与进程树聚合放入阻塞线程池执行，绝不阻塞 Tokio 异步线程
    tokio::task::spawn_blocking(move || {
        let os_snapshot = capture_os_memory_snapshot().map_err(CommandError::internal)?;
        Ok(aggregate_memory_snapshot(&os_snapshot, &input))
    })
    .await
    .map_err(|e| CommandError::internal(format!("采集应用内存快照后台任务异常: {}", e)))?
}

/// 手动释放当前处于空闲态的资源（跳过正在索引的 LSP、在途调用的 MCP、当前活跃会话及被引用快照）。
#[tauri::command]
pub async fn reclaim_idle_memory(
    target: MemoryReclaimTarget,
    lsp_state: State<'_, LspManagerState>,
    mcp_state: State<'_, McpManagerState>,
    session_manager: State<'_, SessionManager>,
    snapshot_registry: State<'_, SnapshotRegistry>,
) -> Result<MemoryReclaimResult, CommandError> {
    let mut result = MemoryReclaimResult::default();

    if matches!(target, MemoryReclaimTarget::Lsp | MemoryReclaimTarget::All) {
        result.stopped_lsp_count = lsp_state.0.shutdown_idle_now().await as u32;
    }

    if matches!(target, MemoryReclaimTarget::Mcp | MemoryReclaimTarget::All) {
        result.stopped_mcp_count = mcp_state.0.stop_idle_now().await as u32;
    }

    if matches!(
        target,
        MemoryReclaimTarget::Cache | MemoryReclaimTarget::All
    ) {
        let active_session_id = tokio::task::spawn_blocking(session::get_last_active_session_id)
            .await
            .ok()
            .flatten();
        let protect_sid = active_session_id.as_deref();
        result.evicted_session_count =
            session_manager.evict_idle_sessions_now(protect_sid).await as u32;
        result.evicted_snapshot_count = {
            let guard = snapshot_registry.0.read().await;
            guard.evict_idle_now(protect_sid).await as u32
        };
    }

    Ok(result)
}
