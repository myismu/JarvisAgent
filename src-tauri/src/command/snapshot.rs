//! # snapshot.rs — 快照引擎 Tauri 命令
//!
//! 提供文件级快照的创建、查询、树形视图、分支管理、回滚等命令。
//! 快照引擎独立于检查点系统，提供更细粒度的文件版本控制。
//!
//! ## 关键导出
//! - `snapshot_create()`: 基于 patch 创建快照
//! - `snapshot_get_tree_view()` / `snapshot_get_summaries()`: 快照查询
//! - `snapshot_rollback()`: 回滚到指定快照（恢复文件到目标目录）
//! - `snapshot_create_branch()` / `snapshot_switch_branch()`: 快照分支管理
//! - `snapshot_get_current()`: 获取当前分支和快照 ID

use crate::core::rollback::{Patch, Snapshot, SnapshotSummary, SnapshotTreeView, Workspace};
use crate::core::runtime::SnapshotRegistry;
use crate::infra::types::error::CommandError;

/// 基于 patch 列表创建快照
#[tauri::command]
pub async fn snapshot_create(
    session_id: String,
    patches: Vec<Patch>,
    message: Option<String>,
    agent_id: Option<String>,
    workspace_id: Option<String>,
    registry: tauri::State<'_, SnapshotRegistry>,
) -> Result<Snapshot, CommandError> {
    let manager = registry.0.read().await.get_or_create(&session_id).await?;
    manager
        .create_snapshot(patches, message, agent_id, workspace_id, None, None)
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn snapshot_get_tree_view(
    session_id: String,
    registry: tauri::State<'_, SnapshotRegistry>,
) -> Result<SnapshotTreeView, CommandError> {
    let manager = registry.0.read().await.get_or_create(&session_id).await?;
    Ok(manager.get_tree_view().await)
}

#[tauri::command]
pub async fn snapshot_get_summaries(
    session_id: String,
    snapshot_ids: Vec<String>,
    registry: tauri::State<'_, SnapshotRegistry>,
) -> Result<Vec<SnapshotSummary>, CommandError> {
    let manager = registry.0.read().await.get_or_create(&session_id).await?;
    Ok(manager.get_summaries(&snapshot_ids).await)
}

#[tauri::command]
pub async fn snapshot_get_detail(
    session_id: String,
    snapshot_id: String,
    registry: tauri::State<'_, SnapshotRegistry>,
) -> Result<Option<Snapshot>, CommandError> {
    let manager = registry.0.read().await.get_or_create(&session_id).await?;
    manager
        .get_snapshot(&snapshot_id)
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn snapshot_create_branch(
    session_id: String,
    branch_name: String,
    from_snapshot_id: Option<String>,
    agent_id: Option<String>,
    description: Option<String>,
    registry: tauri::State<'_, SnapshotRegistry>,
) -> Result<(), CommandError> {
    let manager = registry.0.read().await.get_or_create(&session_id).await?;
    manager
        .create_branch(branch_name, from_snapshot_id, agent_id, description)
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn snapshot_switch_branch(
    session_id: String,
    branch_name: String,
    registry: tauri::State<'_, SnapshotRegistry>,
) -> Result<(), CommandError> {
    let manager = registry.0.read().await.get_or_create(&session_id).await?;
    manager
        .switch_branch(&branch_name)
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn snapshot_rollback(
    session_id: String,
    snapshot_id: String,
    target_dir: String,
    registry: tauri::State<'_, SnapshotRegistry>,
) -> Result<Workspace, CommandError> {
    let manager = registry.0.read().await.get_or_create(&session_id).await?;
    let target_path = std::path::PathBuf::from(target_dir);
    let (workspace, outcome) = manager.rollback_to(&snapshot_id, &target_path).await?;
    // 本命令的返回契约只是 Workspace（前端 snapshotService 也只用它）；
    // 有对象没能恢复时在这里留一条 stderr，用户可见的提示走检查点回滚那条链路
    // （`rollback_to_checkpoint_with_recall` 的 restoreWarnings）。
    if !outcome.restore_failures.is_empty() {
        eprintln!(
            "[Rollback] 会话 {} 有 {} 个对象未能恢复: {:?}",
            session_id,
            outcome.restore_failures.len(),
            outcome.restore_failures
        );
    }
    Ok(workspace)
}

#[tauri::command]
pub async fn snapshot_list(
    session_id: String,
    branch_name: Option<String>,
    registry: tauri::State<'_, SnapshotRegistry>,
) -> Result<Vec<Snapshot>, CommandError> {
    let manager = registry.0.read().await.get_or_create(&session_id).await?;
    Ok(manager.list_snapshots(branch_name.as_deref()).await)
}

#[tauri::command]
pub async fn snapshot_list_branches(
    session_id: String,
    registry: tauri::State<'_, SnapshotRegistry>,
) -> Result<Vec<crate::core::rollback::snapshot::Branch>, CommandError> {
    let manager = registry.0.read().await.get_or_create(&session_id).await?;
    Ok(manager.list_branches().await)
}

#[tauri::command]
pub async fn snapshot_get_current(
    session_id: String,
    registry: tauri::State<'_, SnapshotRegistry>,
) -> Result<(String, String), CommandError> {
    let manager = registry.0.read().await.get_or_create(&session_id).await?;
    Ok((
        manager.get_current_branch().await,
        manager.get_current_snapshot_id().await,
    ))
}
