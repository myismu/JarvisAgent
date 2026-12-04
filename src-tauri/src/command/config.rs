//! # config.rs — 配置管理与平台余额查询 Tauri 命令
//!
//! 提供前端读取、保存应用配置、获取图片压缩参数以及查询模型平台官方余额的 Tauri 命令。
//!
//! ## 关键导出
//! - `get_config()`: 读取当前 `AppConfig`
//! - `save_config_cmd()`: 保存配置并通知前端刷新
//! - `get_image_compress_config()`: 返回当前激活配置的图片压缩参数
//! - `get_profile_balance()`: 按已保存预设 ID 查询平台官方余额（受全局与单预设双层开关控制）
//! - `query_draft_balance()`: 供设置页未保存草稿即时查询余额与验证 API Key

use crate::infra::config::{app_config, config};
use crate::infra::llm::balance::{
    self, BalanceCacheState, BalanceQueryStatus, ProviderBalanceSnapshot,
};
use crate::infra::types::error::CommandError;
use serde::Serialize;
use tauri::Emitter;

/// 图片压缩参数快照（从 `UiPreferences` 投影，供前端压缩管线直接消费）
#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct ImageCompressConfig {
    pub max_width: u32,
    pub max_height: u32,
    pub quality: f32,
}

/// 读取当前应用配置
#[tauri::command]
pub async fn get_config(
    config_state: tauri::State<'_, config::ConfigState>,
) -> Result<config::AppConfig, CommandError> {
    Ok(config_state.0.lock().await.clone())
}

/// 保存应用配置，更新内存状态并持久化到磁盘
#[tauri::command]
pub async fn save_config_cmd(
    mut new_config: config::AppConfig,
    config_state: tauri::State<'_, config::ConfigState>,
    app: tauri::AppHandle,
) -> Result<(), CommandError> {
    // 校验必填字段并规范化激活三元组（若当前预设被删除，自动回落首个预设并清空旧覆盖项）
    config::validate_config(&new_config).map_err(CommandError::invalid_input)?;
    new_config.normalize_active_selection();
    // 原子写入磁盘
    config::save_config(&new_config).map_err(CommandError::config)?;
    let mut current = config_state.0.lock().await;
    *current = new_config.clone();
    let active = new_config.active_config();
    println!(
        "[配置] 已保存应用配置，当前激活: {} (main_model={}, effort={:?}, context_window={:?})",
        new_config.active_profile_id,
        active.main_model,
        new_config.active_thinking_effort,
        new_config.active_context_window
    );
    let _ = app.emit("config-updated", ());
    Ok(())
}

/// 获取图片压缩配置（最大宽高、质量），从 UiPreferences 读取
#[tauri::command]
pub async fn get_image_compress_config() -> Result<ImageCompressConfig, CommandError> {
    let prefs = app_config::get_ui_preferences();
    Ok(ImageCompressConfig {
        max_width: prefs.image_max_width,
        max_height: prefs.image_max_height,
        quality: prefs.image_quality,
    })
}

/// 按已保存的模型预设 ID 查询平台官方余额（密钥全程留在后端，受全局与单预设双层开关控制）
#[tauri::command]
pub async fn get_profile_balance(
    profile_id: String,
    force_refresh: Option<bool>,
    config_state: tauri::State<'_, config::ConfigState>,
    balance_cache: tauri::State<'_, BalanceCacheState>,
) -> Result<ProviderBalanceSnapshot, CommandError> {
    // 1. 先检查全局总开关：关闭时零网络请求，直接返回 Disabled
    let prefs = app_config::get_ui_preferences();
    if !prefs.show_provider_balance {
        return Ok(balance::build_status_snapshot(
            BalanceQueryStatus::Disabled,
            None,
            None,
        ));
    }

    // 2. 在后端 ConfigState 中查找指定预设（不暴露密钥到前端）
    let profile = {
        let guard = config_state.0.lock().await;
        guard.profiles.iter().find(|p| p.id == profile_id).cloned()
    };

    let Some(profile) = profile else {
        return Ok(balance::build_status_snapshot(
            BalanceQueryStatus::Unsupported,
            None,
            None,
        ));
    };

    // 3. 再检查单预设独立开关
    if !profile.config.balance_query_enabled {
        let target = balance::resolve_balance_target(&profile.config.base_url);
        return Ok(balance::build_status_snapshot(
            BalanceQueryStatus::Disabled,
            target.as_ref(),
            None,
        ));
    }

    Ok(balance::query_balance_by_credentials(
        &profile.config.base_url,
        &profile.config.api_key,
        force_refresh.unwrap_or(false),
        balance_cache.inner(),
    )
    .await)
}

/// 供设置页编辑尚未保存的预设草稿时即时查询平台余额（验证 Key 并查看实时额度）
#[tauri::command]
pub async fn query_draft_balance(
    base_url: String,
    api_key: String,
    force_refresh: Option<bool>,
    balance_cache: tauri::State<'_, BalanceCacheState>,
) -> Result<ProviderBalanceSnapshot, CommandError> {
    let prefs = app_config::get_ui_preferences();
    if !prefs.show_provider_balance {
        let target = balance::resolve_balance_target(&base_url);
        return Ok(balance::build_status_snapshot(
            BalanceQueryStatus::Disabled,
            target.as_ref(),
            None,
        ));
    }

    Ok(balance::query_balance_by_credentials(
        &base_url,
        &api_key,
        force_refresh.unwrap_or(false),
        balance_cache.inner(),
    )
    .await)
}
