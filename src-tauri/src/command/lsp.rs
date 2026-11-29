//! # command/lsp.rs — LSP 语言服务设置与受管安装 Tauri 命令
//!
//! 负责向前端设置页暴露语言服务探测状态、全局配置保存、私有目录一键安装/卸载与进程重启能力。

use crate::core::lsp::{
    install_language, probe_language, uninstall_language, ActiveLspInstanceView, LspLanguage,
    LspManagerState,
};
use crate::infra::config::app_config::{self, LspSettings};
use crate::infra::types::error::CommandError;
use serde::Serialize;
use tauri::State;
use ts_rs::TS;

/// 单个语言的设置页展示状态视图
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct LspLanguageStatusView {
    pub language: String,
    pub display_name: String,
    pub server_name: String,
    pub enabled: bool,
    /// `"ready_custom"` | `"ready_system"` | `"ready_managed"` | `"missing"` | `"missing_runtime"`
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub binary_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub custom_path: Option<String>,
    #[ts(type = "number")]
    pub managed_size_bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub runtime_hint: Option<String>,
}

/// `get_lsp_status` 命令返回的聚合视图
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct LspStatusResponse {
    pub settings: LspSettings,
    pub languages: Vec<LspLanguageStatusView>,
    pub active_instances: Vec<ActiveLspInstanceView>,
}

#[tauri::command]
pub async fn get_lsp_status(
    lsp_state: State<'_, LspManagerState>,
) -> Result<LspStatusResponse, CommandError> {
    let settings = app_config::get_lsp_settings();
    let languages = LspLanguage::all()
        .iter()
        .map(|&lang| {
            let probe = probe_language(lang, &settings);
            let override_cfg = settings.languages.get(lang.id());
            LspLanguageStatusView {
                language: lang.id().to_string(),
                display_name: lang.display_name().to_string(),
                server_name: lang.server_name().to_string(),
                enabled: override_cfg.map(|o| o.enabled).unwrap_or(true),
                status: probe.status,
                binary_path: probe.binary_path,
                custom_path: override_cfg.and_then(|o| o.custom_path.clone()),
                managed_size_bytes: probe.managed_size_bytes,
                runtime_hint: probe.runtime_hint,
            }
        })
        .collect();
    let active_instances = lsp_state.0.list_active().await;

    Ok(LspStatusResponse {
        settings,
        languages,
        active_instances,
    })
}

#[tauri::command]
pub async fn save_lsp_settings(
    settings: LspSettings,
    lsp_state: State<'_, LspManagerState>,
) -> Result<LspStatusResponse, CommandError> {
    let prev = app_config::get_lsp_settings();
    app_config::save_lsp_settings(settings.clone())?;

    // 全局关闭或某语言被禁用/改路径时，及时回收旧进程
    if !settings.enabled {
        lsp_state.0.shutdown_all().await;
    } else {
        for &lang in LspLanguage::all() {
            let prev_ov = prev.languages.get(lang.id());
            let next_ov = settings.languages.get(lang.id());
            let disabled = next_ov.map(|o| !o.enabled).unwrap_or(false);
            let path_changed = prev_ov.and_then(|o| o.custom_path.as_deref())
                != next_ov.and_then(|o| o.custom_path.as_deref());
            if disabled || path_changed {
                lsp_state.0.shutdown_language(lang).await;
            }
        }
    }

    get_lsp_status(lsp_state).await
}

#[tauri::command]
pub async fn install_lsp_server(
    app: tauri::AppHandle,
    language: String,
    lsp_state: State<'_, LspManagerState>,
) -> Result<LspStatusResponse, CommandError> {
    let lang = LspLanguage::from_id(&language)
        .ok_or_else(|| CommandError::invalid_input(format!("暂不支持的语言标识: {language}")))?;
    lsp_state.0.shutdown_language(lang).await;
    install_language(&app, lang).await?;
    get_lsp_status(lsp_state).await
}

#[tauri::command]
pub async fn uninstall_lsp_server(
    language: String,
    lsp_state: State<'_, LspManagerState>,
) -> Result<LspStatusResponse, CommandError> {
    let lang = LspLanguage::from_id(&language)
        .ok_or_else(|| CommandError::invalid_input(format!("暂不支持的语言标识: {language}")))?;
    lsp_state.0.shutdown_language(lang).await;
    uninstall_language(lang)?;
    get_lsp_status(lsp_state).await
}

#[tauri::command]
pub async fn restart_lsp_servers(
    lsp_state: State<'_, LspManagerState>,
) -> Result<LspStatusResponse, CommandError> {
    lsp_state.0.shutdown_all().await;
    get_lsp_status(lsp_state).await
}

#[tauri::command]
pub async fn start_lsp_server(
    language: String,
    workspace_root: String,
    lsp_state: State<'_, LspManagerState>,
) -> Result<LspStatusResponse, CommandError> {
    let lang = LspLanguage::from_id(&language)
        .ok_or_else(|| CommandError::invalid_input(format!("暂不支持的语言标识: {language}")))?;
    let trimmed_ws = workspace_root.trim();
    if trimmed_ws.is_empty() {
        return Err(CommandError::invalid_input(
            "当前为独立会话（未绑定项目目录），请先进入一个项目会话后再启动语言服务",
        ));
    }
    let ws_path = std::path::Path::new(trimmed_ws);
    if !ws_path.is_dir() {
        return Err(CommandError::not_found(format!(
            "项目工作区目录不存在: {}",
            trimmed_ws
        )));
    }
    lsp_state.0.start_explicit(ws_path, lang).await?;
    get_lsp_status(lsp_state).await
}

#[tauri::command]
pub async fn stop_lsp_server(
    language: String,
    workspace_root: Option<String>,
    lsp_state: State<'_, LspManagerState>,
) -> Result<LspStatusResponse, CommandError> {
    let lang = LspLanguage::from_id(&language)
        .ok_or_else(|| CommandError::invalid_input(format!("暂不支持的语言标识: {language}")))?;
    if let Some(ws) = workspace_root
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        lsp_state
            .0
            .shutdown_instance(std::path::Path::new(ws), lang)
            .await;
    } else {
        lsp_state.0.shutdown_language(lang).await;
    }
    get_lsp_status(lsp_state).await
}
