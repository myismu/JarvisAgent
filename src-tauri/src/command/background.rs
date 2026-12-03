//! # background.rs — 后台任务、子代理与会话待办查询 Tauri 命令
//!
//! 承载开发者监控面板和聊天侧栏所需的后台进程控制、子代理运行态/轨迹查询、
//! 子代理取消与会话级待办清单读取命令。
//!
//! ## Key Exports
//! - `get_background_tasks()` / `dismiss_background_task()` / `kill_background_task()` / `clear_session_background_tasks()`
//! - `get_subagent_runs()` / `list_subagents()` / `list_subagent_trace_runs()` / `list_subagent_trace_events()` / `cancel_subagent_run()`
//! - `get_session_todos()` / `dismiss_todo_group()`
//!
//! ## Dependencies
//! - Internal: `crate::infra::background`, `crate::core::orchestration::{subagents, todo_sync}`, `crate::core::runtime::SessionManager`
//! - External: `tauri`

use crate::core::orchestration::subagents::{
    SubAgentMonitor, SubAgentMonitorState, SubAgentRun, SubAgentTraceEvent, SubAgentTraceRunSummary,
};
use crate::core::orchestration::todo_sync;
use crate::core::runtime::SessionManager;
use crate::infra::background::{BackgroundManager, BackgroundState, BackgroundTask};
use crate::infra::types::error::CommandError;
use crate::infra::types::models::{TodoGroup, TodoStatus};

#[tauri::command]
pub async fn get_background_tasks(
    session_id: Option<String>,
    bg_state: tauri::State<'_, BackgroundState>,
) -> Result<Vec<BackgroundTask>, CommandError> {
    let bg = bg_state.0.lock().await;
    let tasks: Vec<_> = if let Some(sid) = session_id {
        bg.tasks
            .values()
            .filter(|t| t.session_id.as_deref() == Some(&sid))
            .cloned()
            .collect()
    } else {
        bg.tasks.values().cloned().collect()
    };
    Ok(tasks)
}

#[tauri::command]
pub async fn dismiss_background_task(
    task_id: String,
    app: tauri::AppHandle,
) -> Result<bool, CommandError> {
    Ok(BackgroundManager::dismiss_task(&app, &task_id).await)
}

#[tauri::command]
pub async fn kill_background_task(
    task_id: String,
    app: tauri::AppHandle,
) -> Result<bool, CommandError> {
    Ok(BackgroundManager::kill_task(&app, &task_id).await)
}

#[tauri::command]
pub async fn clear_session_background_tasks(
    session_id: String,
    app: tauri::AppHandle,
) -> Result<usize, CommandError> {
    Ok(BackgroundManager::clear_session_tasks(&app, &session_id).await)
}

#[tauri::command]
pub async fn get_subagent_runs(
    session_id: Option<String>,
    monitor_state: tauri::State<'_, SubAgentMonitorState>,
) -> Result<Vec<SubAgentRun>, CommandError> {
    let mut monitor = monitor_state.0.lock().await;
    Ok(monitor.list(session_id.as_deref()))
}

#[tauri::command]
pub async fn list_subagents(
    session_id: Option<String>,
    monitor_state: tauri::State<'_, SubAgentMonitorState>,
) -> Result<Vec<SubAgentRun>, CommandError> {
    let mut monitor = monitor_state.0.lock().await;
    Ok(monitor.list(session_id.as_deref()))
}

#[tauri::command]
pub async fn list_subagent_trace_runs(
    session_id: String,
) -> Result<Vec<SubAgentTraceRunSummary>, CommandError> {
    tokio::task::spawn_blocking(move || SubAgentMonitor::list_trace_runs(&session_id))
        .await
        .map_err(|e| CommandError::internal(format!("查询子代理轨迹列表后台任务异常: {}", e)))?
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn list_subagent_trace_events(
    run_id: String,
) -> Result<Vec<SubAgentTraceEvent>, CommandError> {
    tokio::task::spawn_blocking(move || SubAgentMonitor::list_trace_events(&run_id))
        .await
        .map_err(|e| CommandError::internal(format!("查询子代理轨迹事件后台任务异常: {}", e)))?
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn cancel_subagent_run(
    run_id: String,
    app: tauri::AppHandle,
) -> Result<SubAgentRun, CommandError> {
    SubAgentMonitor::cancel_run(&app, &run_id)
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn get_session_todos(
    session_id: String,
    session_manager: tauri::State<'_, SessionManager>,
) -> Result<Vec<TodoGroup>, CommandError> {
    let ctx = session_manager.get_or_create(&session_id).await;
    let todos = ctx.todos.lock().await;
    Ok(todos.clone())
}

/// 判断一个待办分组是否已整组完成（与持久层 `todo_group_needs_persist` 互为补集）。
///
/// 整组完成意味着该分组已不存在于 `session_todo_groups` 数据库表中、仅存在于运行时内存态，
/// 允许用户主动关闭而不触碰任何持久化数据。
fn is_todo_group_completed(group: &TodoGroup) -> bool {
    !group.items.is_empty()
        && group
            .items
            .iter()
            .all(|item| item.status == TodoStatus::Completed)
}

/// 从内存态待办分组列表中移除指定的「已完成」分组。
///
/// 返回值语义：
/// - `Ok(true)`：命中且已从列表中移除；
/// - `Ok(false)`：分组已不存在（幂等处理，例如用户快速连点关闭）；
/// - `Err(CommandError)`：目标分组仍包含未完成项（属于数据库持久化中的活跃清单），拒绝移除。
fn remove_completed_todo_group(
    groups: &mut Vec<TodoGroup>,
    group_id: &str,
) -> Result<bool, CommandError> {
    let Some(idx) = groups.iter().position(|group| group.id == group_id) else {
        return Ok(false);
    };
    if !is_todo_group_completed(&groups[idx]) {
        return Err(CommandError::invalid_input(
            "仅支持关闭已完成的内存态待办清单，进行中或未完成的清单不可关闭",
        ));
    }
    groups.remove(idx);
    Ok(true)
}

/// 关闭指定会话中「已完成（仅内存态）」的待办清单分组。
///
/// 只修改 `SessionContext.todos` 内存快照并广播 `todo-update` 事件，不读写 SQLite 数据库。
#[tauri::command]
pub async fn dismiss_todo_group(
    session_id: String,
    group_id: String,
    app: tauri::AppHandle,
    session_manager: tauri::State<'_, SessionManager>,
) -> Result<Vec<TodoGroup>, CommandError> {
    let sid = session_id.trim();
    let gid = group_id.trim();
    if sid.is_empty() || gid.is_empty() {
        return Err(CommandError::invalid_input(
            "会话 ID 与待办分组 ID 不能为空",
        ));
    }

    let ctx = session_manager.get_or_create(sid).await;
    let (removed, snapshot) = {
        let mut todos = ctx.todos.lock().await;
        let removed = remove_completed_todo_group(&mut todos, gid)?;
        (removed, todos.clone())
    };

    if removed {
        todo_sync::emit_todo_update(&app, sid, &snapshot);
    }

    Ok(snapshot)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infra::types::error::ErrorCode;
    use crate::infra::types::models::TodoItem;

    fn item(id: &str, status: TodoStatus) -> TodoItem {
        TodoItem {
            id: id.to_string(),
            content: format!("任务 {}", id),
            active_form: format!("执行 {}", id),
            status,
            progress: None,
        }
    }

    fn group(id: &str, items: Vec<TodoItem>) -> TodoGroup {
        TodoGroup {
            id: id.to_string(),
            items,
        }
    }

    #[test]
    fn dismiss_removes_only_completed_group_and_keeps_active_group() {
        let mut groups = vec![
            group(
                "g1",
                vec![
                    item("a", TodoStatus::Completed),
                    item("b", TodoStatus::Completed),
                ],
            ),
            group(
                "g2",
                vec![
                    item("c", TodoStatus::Completed),
                    item("d", TodoStatus::InProgress),
                ],
            ),
        ];

        let removed = remove_completed_todo_group(&mut groups, "g1").unwrap();
        assert!(removed);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].id, "g2");
    }

    #[test]
    fn dismiss_rejects_in_progress_or_pending_group() {
        let mut groups = vec![
            group("g_active", vec![item("a", TodoStatus::InProgress)]),
            group("g_pending", vec![item("b", TodoStatus::Pending)]),
        ];

        let err_active = remove_completed_todo_group(&mut groups, "g_active").unwrap_err();
        assert!(matches!(err_active.code, ErrorCode::InvalidInput));

        let err_pending = remove_completed_todo_group(&mut groups, "g_pending").unwrap_err();
        assert!(matches!(err_pending.code, ErrorCode::InvalidInput));

        assert_eq!(groups.len(), 2, "拒绝关闭时不应修改原分组列表");
    }

    #[test]
    fn dismiss_missing_group_is_idempotent() {
        let mut groups = vec![group("g2", vec![item("c", TodoStatus::Pending)])];

        let removed = remove_completed_todo_group(&mut groups, "nonexistent").unwrap();
        assert!(!removed);
        assert_eq!(groups.len(), 1);
    }
}
