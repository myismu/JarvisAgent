//! Runtime data layout helpers.
//!
//! Persistent session data lives in SQLite (`jarvis.sqlite3`). This module only
//! creates non-session runtime directories such as global config, logs, cache,
//! and temporary workspaces.

use crate::get_agent_home;
use crate::infra::types::constants;
use std::fs;
use std::path::PathBuf;

pub const DATA_LAYOUT_VERSION: u32 = 2;

pub const DIR_GLOBAL: &str = "global";
pub const DIR_LOGS: &str = "logs";
pub const DIR_CACHE: &str = "cache";
pub const DIR_TMP: &str = "tmp";
pub const DIR_LSP: &str = "lsp";

pub fn data_root() -> PathBuf {
    get_agent_home().clone()
}

/// 非 panic 版 data_root：`AGENT_HOME_DIR` 未初始化（单测 / 启动极早期）时返回 None。
pub fn try_data_root() -> Option<&'static PathBuf> {
    crate::try_agent_home()
}

pub fn global_dir() -> PathBuf {
    ensure_dir(data_root().join(DIR_GLOBAL))
}

pub fn logs_dir() -> PathBuf {
    ensure_dir(data_root().join(DIR_LOGS))
}

pub fn cache_dir() -> PathBuf {
    ensure_dir(data_root().join(DIR_CACHE))
}

pub fn tmp_dir() -> PathBuf {
    ensure_dir(data_root().join(DIR_TMP))
}

pub fn config_path() -> PathBuf {
    global_dir().join(constants::FILE_CONFIG)
}

/// 应用本地配置文件路径（`data/app-config.json`，存窗口状态、UI 偏好、技能/工具开关与 Shell 方言）
pub fn app_config_path() -> PathBuf {
    data_root().join("app-config.json")
}

/// GitHub 账号公开资料缓存路径（`data/github-account.json`，仅存头像/用户名/邮箱等非敏感信息与可选自定义 Client ID）
pub fn github_account_path() -> PathBuf {
    data_root().join("github-account.json")
}

pub fn sqlite_db_path() -> PathBuf {
    data_root().join("jarvis.sqlite3")
}

pub fn workspace_file_path() -> PathBuf {
    global_dir().join(constants::FILE_WORKSPACE)
}

pub fn global_memory_path() -> PathBuf {
    global_dir().join(constants::FILE_GLOBAL_MEMORY)
}

/// MCP 服务配置文件路径（`data/mcp-servers.json`，全局配置）
pub fn mcp_servers_path() -> PathBuf {
    data_root().join("mcp-servers.json")
}

/// MCP 能力元数据本地缓存路径（`data/mcp-cache.json`，支撑懒启动下展示工具目录）
pub fn mcp_cache_path() -> PathBuf {
    data_root().join("mcp-cache.json")
}

/// MCP 子进程日志目录（`data/logs/mcp/`）
pub fn mcp_logs_dir() -> PathBuf {
    ensure_dir(logs_dir().join("mcp"))
}

/// 受管 LSP Server 安装根目录（`data/lsp/`）
pub fn lsp_dir() -> PathBuf {
    ensure_dir(data_root().join(DIR_LSP))
}

/// LSP 子进程日志目录（`data/logs/lsp/`）
pub fn lsp_logs_dir() -> PathBuf {
    ensure_dir(logs_dir().join("lsp"))
}

pub fn ensure_base_layout() {
    ensure_dir(data_root());
    ensure_dir(global_dir());
    ensure_dir(logs_dir());
    ensure_dir(cache_dir());
    ensure_dir(tmp_dir());
}

pub fn ensure_dir(path: PathBuf) -> PathBuf {
    let _ = fs::create_dir_all(&path);
    path
}

pub fn refresh_session_manifest(
    session_id: &str,
    title: Option<String>,
    created_at: Option<u64>,
    updated_at: Option<u64>,
) {
    let _ = (&session_id, &title, &created_at, &updated_at);
}
