//! # command/github.rs — GitHub 账号登录与仓库发布 Tauri 命令薄封装
//!
//! 负责将前端 invoke 参数转发至 `crate::core::github` 并转换为统一结构化 `CommandError`。
//!
//! ## Key Exports
//! - `github_get_auth_state()` / `github_set_client_id()`
//! - `github_start_device_login()` / `github_cancel_device_login()`
//! - `github_refresh_profile()` / `github_logout()`
//! - `github_publish_repo()` / `github_open_url()`

use std::path::PathBuf;

use tauri::AppHandle;
use tauri_plugin_opener::OpenerExt;

use crate::core::git::runner::is_github_https_url;
use crate::core::github::{self, GitHubAuthState, GitHubDeviceFlowView, GitHubPublishResult};
use crate::infra::types::error::CommandError;

#[tauri::command]
pub async fn github_get_auth_state() -> Result<GitHubAuthState, CommandError> {
    tokio::task::spawn_blocking(github::get_auth_state)
        .await
        .map_err(|e| CommandError::internal(format!("读取 GitHub 登录状态异常：{}", e)))?
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn github_set_client_id(
    client_id: Option<String>,
) -> Result<GitHubAuthState, CommandError> {
    tokio::task::spawn_blocking(move || github::set_client_id(client_id.as_deref()))
        .await
        .map_err(|e| CommandError::internal(format!("保存 GitHub Client ID 异常：{}", e)))?
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn github_start_device_login(
    app: AppHandle,
) -> Result<GitHubDeviceFlowView, CommandError> {
    github::start_device_login(app)
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn github_cancel_device_login(app: AppHandle) -> Result<GitHubAuthState, CommandError> {
    github::cancel_device_login(&app).map_err(CommandError::from)
}

#[tauri::command]
pub async fn github_refresh_profile(app: AppHandle) -> Result<GitHubAuthState, CommandError> {
    github::refresh_profile(Some(&app))
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn github_logout(app: AppHandle) -> Result<GitHubAuthState, CommandError> {
    github::logout(&app).map_err(CommandError::from)
}

#[tauri::command]
pub async fn github_publish_repo(
    working_dir: String,
    name: String,
    description: Option<String>,
    is_private: bool,
) -> Result<GitHubPublishResult, CommandError> {
    let dir = PathBuf::from(working_dir);
    github::publish_repo(&dir, &name, description.as_deref(), is_private)
        .await
        .map_err(CommandError::from)
}

/// 通过系统默认浏览器打开 GitHub 网页（白名单仅放行 `https://github.com/...`，防止任意协议注入）
#[tauri::command]
pub async fn github_open_url(app: AppHandle, url: String) -> Result<(), CommandError> {
    let trimmed = url.trim();
    if !is_github_https_url(trimmed) {
        return Err(CommandError::invalid_input(
            "非法的 GitHub 链接：仅允许打开 https://github.com 域名下的网页",
        ));
    }
    app.opener()
        .open_url(trimmed, None::<&str>)
        .map_err(|e| CommandError::internal(format!("打开浏览器失败：{}", e)))
}
