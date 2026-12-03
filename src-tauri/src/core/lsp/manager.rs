//! # core/lsp/manager.rs — LSP 进程池管理器（懒启动 + LRU 上限 + 空闲回收）
//!
//! 硬约束：
//! - 严禁在无绑定项目的独立对话中启动 LSP；
//! - 默认最多同时存活 `max_active_servers`（默认 2）个实例，超出按 LRU 淘汰；
//! - 超过 `idle_timeout_secs`（默认 600 秒）未调用的实例由后台巡检自动回收；
//! - 同一 `(workspace, language)` 并发冷启动自动去重；崩溃后冷却 30 秒防止死循环重启。

use crate::core::lsp::client::{LspClient, LspDiagnostic};
use crate::core::lsp::registry::{resolve_server, LspLanguage};
use crate::infra::config::app_config;
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;
use ts_rs::TS;

/// 启动或运行崩溃后的冷却时长（防止坏环境每次工具调用都空等冷启动）
const CRASH_COOLDOWN: Duration = Duration::from_secs(30);

/// 写文件后等待诊断收敛的最大时长（避免拖慢写盘响应）
const SAVE_DIAGNOSTIC_WAIT: Duration = Duration::from_millis(400);

type PoolKey = (PathBuf, LspLanguage);

struct PoolEntry {
    client: Arc<LspClient>,
    last_used: Instant,
    started_at: u64,
}

/// 活跃 LSP 实例视图（供设置页展示当前运行状态）
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct ActiveLspInstanceView {
    pub language: String,
    pub server_name: String,
    pub workspace_root: String,
    pub indexing: bool,
    #[ts(type = "number")]
    pub started_at: u64,
}

/// 活跃 LSP 进程种子信息（供内存监控模块将子进程树精确归类至语言服务类别）
#[derive(Debug, Clone)]
pub struct LspProcessSeed {
    pub language: String,
    pub server_name: String,
    pub workspace_root: String,
    pub pid: Option<u32>,
    pub indexing: bool,
}

/// 挂入 Tauri 全局状态的 LSP 管理器句柄
pub struct LspManagerState(pub Arc<LspManager>);

pub struct LspManager {
    /// 活跃进程池
    pool: Mutex<HashMap<PoolKey, PoolEntry>>,
    /// 并发冷启动串行化锁（避免同一 key 并发拉起两个子进程）
    start_lock: Mutex<()>,
    /// 启动失败冷却表
    failed_cooldown: Mutex<HashMap<PoolKey, Instant>>,
}

impl LspManager {
    pub fn new() -> Self {
        Self {
            pool: Mutex::new(HashMap::new()),
            start_lock: Mutex::new(()),
            failed_cooldown: Mutex::new(HashMap::new()),
        }
    }

    pub fn new_arc() -> Arc<Self> {
        Arc::new(Self::new())
    }

    /// 懒启动或复用对应 `(workspace_root, language)` 的 LSP 客户端。
    /// 若全局关闭、语言关闭、未安装或处于崩溃冷却期，返回 `None` 供上层无感降级。
    pub async fn get_or_start(
        &self,
        workspace_root: &Path,
        language: LspLanguage,
    ) -> Option<Arc<LspClient>> {
        let settings = app_config::get_lsp_settings();
        let canonical_ws = canonicalize_workspace_key(workspace_root);
        let resolved = resolve_server(language, &settings, Some(&canonical_ws))?;
        let key = (canonical_ws.clone(), language);

        // 1) 快速路径：已在池中且存活
        {
            let mut guard = self.pool.lock().await;
            if let Some(entry) = guard.get_mut(&key) {
                if entry.client.is_alive() {
                    entry.last_used = Instant::now();
                    return Some(entry.client.clone());
                }
                // 进程已意外退出，移除旧条目
                guard.remove(&key);
            }
        }

        // 2) 检查崩溃冷却
        {
            let cooldown = self.failed_cooldown.lock().await;
            if let Some(failed_at) = cooldown.get(&key) {
                if failed_at.elapsed() < CRASH_COOLDOWN {
                    return None;
                }
            }
        }

        // 3) 串行化冷启动（双检防重复启动）
        let _start_guard = self.start_lock.lock().await;
        {
            let mut guard = self.pool.lock().await;
            if let Some(entry) = guard.get_mut(&key) {
                if entry.client.is_alive() {
                    entry.last_used = Instant::now();
                    return Some(entry.client.clone());
                }
                guard.remove(&key);
            }
        }

        // 4) 超出 LRU 上限时先淘汰最久未使用的实例
        let max_servers = settings.max_active_servers.max(1);
        let evicted = {
            let mut guard = self.pool.lock().await;
            let mut to_close = Vec::new();
            while guard.len() >= max_servers {
                let oldest_key = guard
                    .iter()
                    .min_by_key(|(_, entry)| entry.last_used)
                    .map(|(k, _)| k.clone());
                if let Some(k) = oldest_key {
                    if let Some(entry) = guard.remove(&k) {
                        to_close.push(entry.client);
                    }
                } else {
                    break;
                }
            }
            to_close
        };
        for client in evicted {
            client.shutdown().await;
        }

        // 5) 启动新进程并握手
        match LspClient::start_process(
            language,
            canonical_ws.clone(),
            &resolved.program,
            &resolved.args,
        )
        .await
        {
            Ok(client) => {
                let client = Arc::new(client);
                let now_ms = chrono::Utc::now().timestamp_millis().max(0) as u64;
                self.pool.lock().await.insert(
                    key.clone(),
                    PoolEntry {
                        client: client.clone(),
                        last_used: Instant::now(),
                        started_at: now_ms,
                    },
                );
                self.failed_cooldown.lock().await.remove(&key);
                println!(
                    "[LSP] 已启动 {} ({})",
                    client.server_name,
                    canonical_ws.display()
                );
                Some(client)
            }
            Err(err) => {
                eprintln!(
                    "[LSP] 启动 {} 失败（{}）: {}",
                    language.server_name(),
                    canonical_ws.display(),
                    err
                );
                self.failed_cooldown
                    .lock()
                    .await
                    .insert(key, Instant::now());
                None
            }
        }
    }

    /// 设置页手动启动指定工作区与语言的 LSP（跳过冷却并返回明确错误信息，便于排查环境问题）。
    pub async fn start_explicit(
        &self,
        workspace_root: &Path,
        language: LspLanguage,
    ) -> Result<Arc<LspClient>, String> {
        let settings = app_config::get_lsp_settings();
        if !settings.enabled {
            return Err("LSP 全局总开关已关闭，请先开启「启用 LSP 语义增强」".to_string());
        }
        let canonical_ws = canonicalize_workspace_key(workspace_root);
        let resolved =
            resolve_server(language, &settings, Some(&canonical_ws)).ok_or_else(|| {
                format!(
                    "未找到 {} ({}) 可执行文件，或前置环境未就绪/该语言已被禁用",
                    language.display_name(),
                    language.server_name()
                )
            })?;
        let key = (canonical_ws.clone(), language);

        // 手动启动清除之前的失败冷却
        self.failed_cooldown.lock().await.remove(&key);

        let _start_guard = self.start_lock.lock().await;
        {
            let mut guard = self.pool.lock().await;
            if let Some(entry) = guard.get_mut(&key) {
                if entry.client.is_alive() {
                    entry.last_used = Instant::now();
                    return Ok(entry.client.clone());
                }
                guard.remove(&key);
            }
        }

        let max_servers = settings.max_active_servers.max(1);
        let evicted = {
            let mut guard = self.pool.lock().await;
            let mut to_close = Vec::new();
            while guard.len() >= max_servers {
                let oldest_key = guard
                    .iter()
                    .min_by_key(|(_, entry)| entry.last_used)
                    .map(|(k, _)| k.clone());
                if let Some(k) = oldest_key {
                    if let Some(entry) = guard.remove(&k) {
                        to_close.push(entry.client);
                    }
                } else {
                    break;
                }
            }
            to_close
        };
        for client in evicted {
            client.shutdown().await;
        }

        let client = LspClient::start_process(
            language,
            canonical_ws.clone(),
            &resolved.program,
            &resolved.args,
        )
        .await
        .map_err(|e| format!("启动 {} 失败: {}", language.server_name(), e))?;

        let client = Arc::new(client);
        let now_ms = chrono::Utc::now().timestamp_millis().max(0) as u64;
        self.pool.lock().await.insert(
            key,
            PoolEntry {
                client: client.clone(),
                last_used: Instant::now(),
                started_at: now_ms,
            },
        );
        Ok(client)
    }

    /// 仅获取「已经运行中」的实例（绝不冷启动），用于写盘后的实时诊断联动。
    pub async fn get_running(
        &self,
        workspace_root: &Path,
        language: LspLanguage,
    ) -> Option<Arc<LspClient>> {
        let canonical_ws = canonicalize_workspace_key(workspace_root);
        let key = (canonical_ws, language);
        let mut guard = self.pool.lock().await;
        if let Some(entry) = guard.get_mut(&key) {
            if entry.client.is_alive() {
                entry.last_used = Instant::now();
                return Some(entry.client.clone());
            }
            guard.remove(&key);
        }
        None
    }

    /// 获取指定工作区当前「全部正在运行中」的 LSP 客户端列表（按最近使用倒序），
    /// 供混合语言项目（如 Tauri = TS + Rust）的全局符号搜索依次查询。
    pub async fn running_clients_for_workspace(
        &self,
        workspace_root: &Path,
    ) -> Vec<Arc<LspClient>> {
        let canonical_ws = canonicalize_workspace_key(workspace_root);
        let guard = self.pool.lock().await;
        let mut items: Vec<(Instant, Arc<LspClient>)> = guard
            .iter()
            .filter(|((ws, _), entry)| *ws == canonical_ws && entry.client.is_alive())
            .map(|(_, entry)| (entry.last_used, entry.client.clone()))
            .collect();
        items.sort_by_key(|item| std::cmp::Reverse(item.0));
        items.into_iter().map(|(_, c)| c).collect()
    }

    /// 写文件工具落盘后的诊断联动入口：
    /// 若该工作区对应语言的 LSP 已在运行，推送 `didChange`+`didSave` 并返回 Error 级别诊断列表；
    /// 若未运行则立即返回空列表，绝不拖慢普通写盘。
    pub async fn notify_file_saved(
        &self,
        workspace_root: &Path,
        file_path: &Path,
        new_content: &str,
    ) -> Vec<LspDiagnostic> {
        let Some(language) = LspLanguage::from_path(file_path) else {
            return Vec::new();
        };
        let Some(client) = self.get_running(workspace_root, language).await else {
            return Vec::new();
        };
        match client
            .sync_saved_file(file_path, new_content, SAVE_DIAGNOSTIC_WAIT)
            .await
        {
            Ok(diags) => diags.into_iter().filter(|d| d.severity == 1).collect(),
            Err(_) => Vec::new(),
        }
    }

    /// 定时巡检并回收超过 `idle_timeout_secs` 未使用的空闲 LSP 实例。
    pub async fn evict_idle(&self) -> usize {
        let timeout_secs = app_config::get_lsp_settings().idle_timeout_secs.max(60);
        let timeout = Duration::from_secs(timeout_secs);
        let to_close = {
            let mut guard = self.pool.lock().await;
            let expired_keys: Vec<PoolKey> = guard
                .iter()
                .filter(|(_, entry)| {
                    !entry.client.is_alive() || entry.last_used.elapsed() >= timeout
                })
                .map(|(k, _)| k.clone())
                .collect();
            let mut clients = Vec::new();
            for key in expired_keys {
                if let Some(entry) = guard.remove(&key) {
                    clients.push(entry.client);
                }
            }
            clients
        };
        let count = to_close.len();
        for client in to_close {
            client.shutdown().await;
        }
        count
    }

    /// 精确停止单个 `(workspace_root, language)` 实例（不影响其他项目的同类语言服务）。
    pub async fn shutdown_instance(&self, workspace_root: &Path, language: LspLanguage) {
        let canonical_ws = canonicalize_workspace_key(workspace_root);
        let key = (canonical_ws, language);
        let removed = self.pool.lock().await.remove(&key);
        if let Some(entry) = removed {
            entry.client.shutdown().await;
        }
        self.failed_cooldown.lock().await.remove(&key);
    }

    /// 停止指定语言的全部运行实例（卸载或禁用某语言时调用）。
    pub async fn shutdown_language(&self, language: LspLanguage) {
        let to_close = {
            let mut guard = self.pool.lock().await;
            let keys: Vec<PoolKey> = guard
                .keys()
                .filter(|(_, lang)| *lang == language)
                .cloned()
                .collect();
            let mut clients = Vec::new();
            for key in keys {
                if let Some(entry) = guard.remove(&key) {
                    clients.push(entry.client);
                }
            }
            clients
        };
        for client in to_close {
            client.shutdown().await;
        }
        self.failed_cooldown
            .lock()
            .await
            .retain(|(_, lang), _| *lang != language);
    }

    /// 停止并释放全部活跃 LSP 实例（手动重启或应用退出时调用）。
    pub async fn shutdown_all(&self) -> usize {
        let to_close = {
            let mut guard = self.pool.lock().await;
            guard
                .drain()
                .map(|(_, entry)| entry.client)
                .collect::<Vec<_>>()
        };
        let count = to_close.len();
        for client in to_close {
            client.shutdown().await;
        }
        self.failed_cooldown.lock().await.clear();
        count
    }

    /// 列出当前全部活跃 LSP 实例（供设置页展示）。
    pub async fn list_active(&self) -> Vec<ActiveLspInstanceView> {
        let guard = self.pool.lock().await;
        guard
            .values()
            .filter(|entry| entry.client.is_alive())
            .map(|entry| ActiveLspInstanceView {
                language: entry.client.language.id().to_string(),
                server_name: entry.client.server_name.clone(),
                workspace_root: entry.client.workspace_root.to_string_lossy().into_owned(),
                indexing: entry.client.is_indexing(),
                started_at: entry.started_at,
            })
            .collect()
    }

    /// 导出当前全部活跃 LSP 实例的进程种子（PID 与索引状态），用于系统内存归因。
    pub async fn list_active_process_seeds(&self) -> Vec<LspProcessSeed> {
        let guard = self.pool.lock().await;
        guard
            .values()
            .filter(|entry| entry.client.is_alive())
            .map(|entry| LspProcessSeed {
                language: entry.client.language.id().to_string(),
                server_name: entry.client.server_name.clone(),
                workspace_root: entry.client.workspace_root.to_string_lossy().into_owned(),
                pid: entry.client.pid(),
                indexing: entry.client.is_indexing(),
            })
            .collect()
    }

    /// 立即停止所有当前处于空闲态（未在后台索引）的 LSP 实例，返回释放的实例数量。
    ///
    /// 与定时巡检 `evict_idle()` 不同：本方法面向用户手动触发“释放内存”，
    /// 无需等待 `idle_timeout_secs` 到期，但会跳过仍在索引中的实例以免打断冷启动分析；
    /// 被停掉的语言服务在下次语义工具调用时会按需自动懒启动。
    pub async fn shutdown_idle_now(&self) -> usize {
        let to_close = {
            let mut guard = self.pool.lock().await;
            let keys: Vec<PoolKey> = guard
                .iter()
                .filter(|(_, entry)| !entry.client.is_alive() || !entry.client.is_indexing())
                .map(|(k, _)| k.clone())
                .collect();
            let mut clients = Vec::new();
            for key in keys {
                if let Some(entry) = guard.remove(&key) {
                    clients.push(entry.client);
                }
            }
            clients
        };
        let count = to_close.len();
        for client in to_close {
            client.shutdown().await;
        }
        count
    }
}

impl Default for LspManager {
    fn default() -> Self {
        Self::new()
    }
}

fn canonicalize_workspace_key(path: &Path) -> PathBuf {
    std::fs::canonicalize(path)
        .map(|p| {
            let raw = p.to_string_lossy();
            PathBuf::from(raw.strip_prefix("\\\\?\\").unwrap_or(&raw))
        })
        .unwrap_or_else(|_| path.to_path_buf())
}

/// 格式化 Error 诊断列表为紧凑区块，附加到写文件工具返回值末尾。
pub fn format_inline_error_diagnostics(server_name: &str, errors: &[LspDiagnostic]) -> String {
    if errors.is_empty() {
        return String::new();
    }
    let mut out = format!(
        "\n\n[LSP 实时诊断 · {}] 检测到 {} 处编译错误:",
        server_name,
        errors.len()
    );
    for diag in errors.iter().take(5) {
        let code_part = diag
            .code
            .as_deref()
            .map(|c| format!(" [{}]", c))
            .unwrap_or_default();
        out.push_str(&format!(
            "\n  - 第 {} 行第 {} 列{}: {}",
            diag.line, diag.col, code_part, diag.message
        ));
    }
    if errors.len() > 5 {
        out.push_str(&format!(
            "\n  … 另有 {} 处错误，可调用 LspInspect(operation=\"diagnostics\") 查看全部",
            errors.len() - 5
        ));
    }
    out
}
