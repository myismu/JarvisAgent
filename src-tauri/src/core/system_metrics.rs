//! # core/system_metrics.rs — 应用内存占用多进程归因与聚合计算
//!
//! 将 `infra::system_metrics` 采集到的整机进程快照，与主进程、WebView2 进程组、
//! LSP 语言服务器、MCP 扩展服务、后台任务及 Git 克隆任务的种子 PID 进行进程树展开、
//! 全局去重和分类归因，产出面向前端监控浮层的强类型快照 DTO。
//!
//! ## Key Exports
//! - `MemoryCategoryKind`: 内存归因类别枚举（`rust_main` / `webview` / `lsp` / `mcp` / `background`）
//! - `MemoryCategoryBreakdown`: 单个分类的内存汇总与详情标签
//! - `AppMemorySnapshot`: 应用总内存、宿主机内存占比、分类明细与空闲可释放计数
//! - `MemoryReclaimTarget` / `MemoryReclaimResult`: 空闲资源手动释放目标与结果 DTO
//! - `MemoryAggregationInput` / `aggregate_memory_snapshot()`: 纯内存进程树归类与聚合核心算法
//!
//! ## Dependencies
//! - Internal: `crate::infra::system_metrics`, `crate::core::lsp::LspProcessSeed`, `crate::core::mcp::McpProcessSeed`
//! - External: `serde`, `ts_rs`
//!
//! ## Constraints
//! - 严禁重复统计同一 PID：使用全局 `HashSet<u32>` 按固定优先级认领进程归属

use crate::core::lsp::LspProcessSeed;
use crate::core::mcp::McpProcessSeed;
use crate::infra::system_metrics::{OsMemorySnapshot, OsProcessMemory};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{SystemTime, UNIX_EPOCH};
use ts_rs::TS;

/// 应用内存归因分类标识（前端按固定顺序渲染堆叠条与明细列表）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(rename_all = "snake_case")]
pub enum MemoryCategoryKind {
    /// Rust 后端主进程（Tokio 运行时、SQLite、会话内存缓存等）
    RustMain,
    /// 前端界面引擎（Windows 下为 WebView2 浏览器/渲染/GPU/网络子进程组）
    Webview,
    /// LSP 语言服务器子进程树（如 jdtls / rust-analyzer / tsserver）
    Lsp,
    /// MCP 扩展服务 stdio 子进程树
    Mcp,
    /// 后台命令、Git 克隆与其他未单独归类的主进程直属子进程
    Background,
}

/// 单个归因分类的内存明细条目
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct MemoryCategoryBreakdown {
    pub kind: MemoryCategoryKind,
    /// 该分类汇总的物理内存（字节）
    #[ts(type = "number")]
    pub bytes: u64,
    /// 占应用总内存的百分比（0.0 ~ 100.0）
    pub share_of_app: f64,
    /// 归入该分类的去重进程数
    pub process_count: u32,
    /// 可选详情标签（如活跃 LSP 服务名 `jdtls`、运行中 MCP 服务名等，供浮层副标题展示）
    pub detail_tags: Vec<String>,
}

/// 应用内存占用完整快照（前端微标与浮层共用同一数据源）
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct AppMemorySnapshot {
    /// 应用及其全部托管子进程内存总和（字节）
    #[ts(type = "number")]
    pub app_bytes: u64,
    /// 宿主机总物理内存（字节）
    #[ts(type = "number")]
    pub host_total_bytes: u64,
    /// 宿主机当前已用物理内存（字节）
    #[ts(type = "number")]
    pub host_used_bytes: u64,
    /// 应用占宿主机总物理内存的百分比（0.0 ~ 100.0，保留计算精度）
    pub app_percent: f64,
    /// 宿主机整体内存使用率百分比（0.0 ~ 100.0）
    pub host_percent: f64,
    /// 纳入统计的去重进程总数
    pub process_count: u32,
    /// 底层采样口径标识：`"private_working_set"` | `"pss"` | `"rss"`
    pub metric_kind: String,
    /// 5 个固定维度的分类明细
    pub categories: Vec<MemoryCategoryBreakdown>,
    /// 当前可立即释放的空闲 LSP 实例数（未在后台索引）
    pub idle_lsp_count: u32,
    /// 当前运行中的全部 LSP 实例数
    pub active_lsp_count: u32,
    /// 当前可立即释放的空闲 MCP 服务数（无在途调用）
    pub idle_mcp_count: u32,
    /// 当前运行中的全部 MCP 服务数
    pub active_mcp_count: u32,
    /// 当前可立即释放的冷会话与闲置快照缓存总数
    pub evictable_cache_count: u32,
    /// 采样时间戳（Unix 毫秒）
    #[ts(type = "number")]
    pub sampled_at_ms: u64,
}

/// 空闲内存手动释放目标
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(rename_all = "snake_case")]
pub enum MemoryReclaimTarget {
    /// 仅停止空闲 LSP 实例
    Lsp,
    /// 仅停止空闲 MCP 服务
    Mcp,
    /// 仅清理冷会话与闲置快照树缓存
    Cache,
    /// 一次性执行上述三项释放
    All,
}

/// 空闲内存释放执行结果
#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct MemoryReclaimResult {
    pub stopped_lsp_count: u32,
    pub stopped_mcp_count: u32,
    pub evicted_session_count: u32,
    pub evicted_snapshot_count: u32,
}

/// 聚合函数输入包（将所有进程种子与计数打包传入，便于纯内存单元测试）
#[derive(Debug, Clone)]
pub struct MemoryAggregationInput {
    pub main_pid: u32,
    pub webview_pids: Vec<u32>,
    pub lsp_seeds: Vec<LspProcessSeed>,
    pub mcp_seeds: Vec<McpProcessSeed>,
    pub background_pids: Vec<u32>,
    pub clone_pids: Vec<u32>,
    pub evictable_cache_count: usize,
}

/// 基于整机进程快照与各类种子 PID，计算应用总内存与分类归因。
///
/// 去重归属优先级：
/// 1. `RustMain`（主进程本身）
/// 2. `Lsp`（活跃 LSP 进程及其所有子孙，如 `jdtls -> java.exe`）
/// 3. `Mcp`（运行中 MCP stdio 进程及其所有子孙，如 `cmd/npx -> node.exe`）
/// 4. `Background`（显式托管的后台任务与 Git 克隆进程及其子孙）
/// 5. `Webview`（WebView2 进程组及其子孙）
/// 6. 兜底：主进程树中尚未被认领的其余子孙进程并入 `Background`，避免临时子进程漏算
pub fn aggregate_memory_snapshot(
    os: &OsMemorySnapshot,
    input: &MemoryAggregationInput,
) -> AppMemorySnapshot {
    // 建索引：pid -> 进程快照，ppid -> 直接子进程列表
    let mut proc_by_pid: HashMap<u32, &OsProcessMemory> =
        HashMap::with_capacity(os.processes.len());
    let mut children_by_ppid: HashMap<u32, Vec<u32>> = HashMap::with_capacity(os.processes.len());
    for p in &os.processes {
        proc_by_pid.insert(p.pid, p);
        if p.ppid > 0 && p.ppid != p.pid {
            children_by_ppid.entry(p.ppid).or_default().push(p.pid);
        }
    }

    // 全局已认领集合：保证任何 PID 最多只计入一个分类，绝不重复累加
    let mut claimed: HashSet<u32> = HashSet::new();

    // 1. Rust 主进程（仅认领主进程自身，不展开其子进程，子进程交由后续专属类别认领）
    let mut rust_bytes = 0u64;
    let mut rust_count = 0u32;
    if input.main_pid > 0 && claimed.insert(input.main_pid) {
        if let Some(p) = proc_by_pid.get(&input.main_pid) {
            rust_bytes = p.memory_bytes;
            rust_count = 1;
        }
    }

    // 2. LSP 语言服务器进程树
    let lsp_root_pids: Vec<u32> = input.lsp_seeds.iter().filter_map(|s| s.pid).collect();
    let (lsp_bytes, lsp_count) = claim_subtree_memory(
        &lsp_root_pids,
        &proc_by_pid,
        &children_by_ppid,
        &mut claimed,
    );
    let mut lsp_tags = Vec::new();
    for seed in &input.lsp_seeds {
        let tag = if seed.indexing {
            format!("{} (索引中)", seed.server_name)
        } else {
            seed.server_name.clone()
        };
        if !lsp_tags.contains(&tag) {
            lsp_tags.push(tag);
        }
    }
    let active_lsp_count = input.lsp_seeds.len() as u32;
    let idle_lsp_count = input.lsp_seeds.iter().filter(|s| !s.indexing).count() as u32;

    // 3. MCP 扩展服务 stdio 进程树
    let mcp_root_pids: Vec<u32> = input.mcp_seeds.iter().filter_map(|s| s.pid).collect();
    let (mcp_bytes, mcp_count) = claim_subtree_memory(
        &mcp_root_pids,
        &proc_by_pid,
        &children_by_ppid,
        &mut claimed,
    );
    let mut mcp_tags = Vec::new();
    for seed in &input.mcp_seeds {
        if !mcp_tags.contains(&seed.server_name) {
            mcp_tags.push(seed.server_name.clone());
        }
    }
    let active_mcp_count = input.mcp_seeds.len() as u32;
    let idle_mcp_count = input.mcp_seeds.iter().filter(|s| s.idle).count() as u32;

    // 4. 后台任务与 Git 克隆进程树
    let mut bg_roots: Vec<u32> =
        Vec::with_capacity(input.background_pids.len() + input.clone_pids.len());
    bg_roots.extend_from_slice(&input.background_pids);
    bg_roots.extend_from_slice(&input.clone_pids);
    let (mut bg_bytes, mut bg_count) =
        claim_subtree_memory(&bg_roots, &proc_by_pid, &children_by_ppid, &mut claimed);

    // 5. WebView2 前端界面进程组（优先在主进程兜底前认领，防止挂在主进程下的 WebView2 误落入 Background）
    let (wv_bytes, wv_count) = claim_subtree_memory(
        &input.webview_pids,
        &proc_by_pid,
        &children_by_ppid,
        &mut claimed,
    );

    // 6. 主进程树兜底：把主进程下尚未认领的其他子孙进程并入 Background，确保临时命令等不被漏算
    let main_direct_children = children_by_ppid
        .get(&input.main_pid)
        .cloned()
        .unwrap_or_default();
    let (extra_bg_bytes, extra_bg_count) = claim_subtree_memory(
        &main_direct_children,
        &proc_by_pid,
        &children_by_ppid,
        &mut claimed,
    );
    bg_bytes = bg_bytes.saturating_add(extra_bg_bytes);
    bg_count = bg_count.saturating_add(extra_bg_count);

    let app_bytes = rust_bytes
        .saturating_add(wv_bytes)
        .saturating_add(lsp_bytes)
        .saturating_add(mcp_bytes)
        .saturating_add(bg_bytes);

    let total_processes = rust_count + wv_count + lsp_count + mcp_count + bg_count;

    let app_percent = calc_percent(app_bytes, os.host.total_bytes);
    let host_percent = calc_percent(os.host.used_bytes, os.host.total_bytes);

    let categories = vec![
        build_category(
            MemoryCategoryKind::Webview,
            wv_bytes,
            app_bytes,
            wv_count,
            Vec::new(),
        ),
        build_category(
            MemoryCategoryKind::Lsp,
            lsp_bytes,
            app_bytes,
            lsp_count,
            lsp_tags,
        ),
        build_category(
            MemoryCategoryKind::Mcp,
            mcp_bytes,
            app_bytes,
            mcp_count,
            mcp_tags,
        ),
        build_category(
            MemoryCategoryKind::RustMain,
            rust_bytes,
            app_bytes,
            rust_count,
            Vec::new(),
        ),
        build_category(
            MemoryCategoryKind::Background,
            bg_bytes,
            app_bytes,
            bg_count,
            Vec::new(),
        ),
    ];

    let sampled_at_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);

    AppMemorySnapshot {
        app_bytes,
        host_total_bytes: os.host.total_bytes,
        host_used_bytes: os.host.used_bytes,
        app_percent,
        host_percent,
        process_count: total_processes,
        metric_kind: os.metric_kind.to_string(),
        categories,
        idle_lsp_count,
        active_lsp_count,
        idle_mcp_count,
        active_mcp_count,
        evictable_cache_count: input.evictable_cache_count as u32,
        sampled_at_ms,
    }
}

/// 从给定根 PID 列表出发执行 BFS 进程树展开，仅累计未被全局 `claimed` 认领过的进程内存。
fn claim_subtree_memory(
    roots: &[u32],
    proc_by_pid: &HashMap<u32, &OsProcessMemory>,
    children_by_ppid: &HashMap<u32, Vec<u32>>,
    claimed: &mut HashSet<u32>,
) -> (u64, u32) {
    let mut queue: VecDeque<u32> = VecDeque::new();
    let mut visited_local: HashSet<u32> = HashSet::new();

    for &pid in roots {
        if pid > 0 && visited_local.insert(pid) {
            queue.push_back(pid);
        }
    }

    let mut total_bytes = 0u64;
    let mut count = 0u32;

    while let Some(pid) = queue.pop_front() {
        // 先入队子节点（即使某中间父进程未在快照中，也要继续检查其已知后代）
        if let Some(children) = children_by_ppid.get(&pid) {
            for &child in children {
                if child > 0 && visited_local.insert(child) {
                    queue.push_back(child);
                }
            }
        }

        if claimed.insert(pid) {
            if let Some(proc_info) = proc_by_pid.get(&pid) {
                total_bytes = total_bytes.saturating_add(proc_info.memory_bytes);
                count = count.saturating_add(1);
            }
        }
    }

    (total_bytes, count)
}

fn build_category(
    kind: MemoryCategoryKind,
    bytes: u64,
    app_bytes: u64,
    process_count: u32,
    detail_tags: Vec<String>,
) -> MemoryCategoryBreakdown {
    MemoryCategoryBreakdown {
        kind,
        bytes,
        share_of_app: calc_percent(bytes, app_bytes),
        process_count,
        detail_tags,
    }
}

fn calc_percent(part: u64, total: u64) -> f64 {
    if total == 0 {
        return 0.0;
    }
    let raw = (part as f64 / total as f64) * 100.0;
    (raw * 100.0).round() / 100.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infra::system_metrics::HostMemoryInfo;

    fn proc_entry(pid: u32, ppid: u32, mb: u64, name: &str) -> OsProcessMemory {
        OsProcessMemory {
            pid,
            ppid,
            memory_bytes: mb * 1024 * 1024,
            name: name.to_string(),
        }
    }

    #[test]
    fn aggregates_process_trees_by_category_without_double_counting() {
        let mib = 1024 * 1024;
        let os = OsMemorySnapshot {
            host: HostMemoryInfo {
                total_bytes: 16 * 1024 * mib,
                available_bytes: 8 * 1024 * mib,
                used_bytes: 8 * 1024 * mib,
            },
            processes: vec![
                // 主进程
                proc_entry(100, 1, 50, "jarvisagent.exe"),
                // LSP 及其孙进程（wrapper -> java）
                proc_entry(200, 100, 10, "jdtls.cmd"),
                proc_entry(201, 200, 300, "java.exe"),
                // MCP 及其孙进程（cmd -> node）
                proc_entry(300, 100, 5, "cmd.exe"),
                proc_entry(301, 300, 85, "node.exe"),
                // 托管后台任务
                proc_entry(400, 100, 20, "git.exe"),
                proc_entry(401, 400, 15, "git-remote-https.exe"),
                // 独立父链的 WebView2 浏览器主进程与渲染进程
                proc_entry(500, 999, 60, "msedgewebview2.exe"),
                proc_entry(501, 500, 140, "msedgewebview2.exe"),
                // 未单独注册的直属临时子进程（应兜底并入 Background）
                proc_entry(600, 100, 15, "rg.exe"),
                // 系统无关进程（绝不能计入）
                proc_entry(900, 1, 500, "chrome.exe"),
            ],
            metric_kind: "private_working_set",
        };

        let input = MemoryAggregationInput {
            main_pid: 100,
            // 故意重复传入 500 和 501，甚至错误混入已属 LSP 的 201，验证全局去重
            webview_pids: vec![500, 501, 201],
            lsp_seeds: vec![LspProcessSeed {
                language: "java".to_string(),
                server_name: "jdtls".to_string(),
                workspace_root: "E:/demo".to_string(),
                pid: Some(200),
                indexing: false,
            }],
            mcp_seeds: vec![McpProcessSeed {
                server_name: "filesystem".to_string(),
                pid: Some(300),
                idle: true,
            }],
            background_pids: vec![400],
            clone_pids: vec![],
            evictable_cache_count: 3,
        };

        let snap = aggregate_memory_snapshot(&os, &input);

        // 总计 = 50 + (10+300) + (5+85) + (20+15+15) + (60+140) = 700 MiB
        assert_eq!(snap.app_bytes, 700 * mib);
        assert_eq!(snap.process_count, 10);
        assert_eq!(snap.active_lsp_count, 1);
        assert_eq!(snap.idle_lsp_count, 1);
        assert_eq!(snap.active_mcp_count, 1);
        assert_eq!(snap.idle_mcp_count, 1);
        assert_eq!(snap.evictable_cache_count, 3);

        let by_kind: HashMap<MemoryCategoryKind, &MemoryCategoryBreakdown> =
            snap.categories.iter().map(|c| (c.kind, c)).collect();

        assert_eq!(by_kind[&MemoryCategoryKind::RustMain].bytes, 50 * mib);
        assert_eq!(by_kind[&MemoryCategoryKind::Lsp].bytes, 310 * mib);
        assert_eq!(by_kind[&MemoryCategoryKind::Lsp].process_count, 2);
        assert_eq!(by_kind[&MemoryCategoryKind::Mcp].bytes, 90 * mib);
        assert_eq!(by_kind[&MemoryCategoryKind::Mcp].process_count, 2);
        assert_eq!(by_kind[&MemoryCategoryKind::Webview].bytes, 200 * mib);
        assert_eq!(by_kind[&MemoryCategoryKind::Webview].process_count, 2);
        assert_eq!(by_kind[&MemoryCategoryKind::Background].bytes, 50 * mib);
        assert_eq!(by_kind[&MemoryCategoryKind::Background].process_count, 3);
    }
}
