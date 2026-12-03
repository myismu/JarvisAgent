//! # todo_sync.rs — 任务图到 TODO 清单的通用显示投影
//!
//! 设计边界（重要）：
//! - 调度器以 SQLite 里的 `TaskManager` 任务图为**唯一执行事实**（依赖、状态、恢复）；
//! - `TodoPanel` 是用户可见的统一清单视图，承载两类来源：
//!   1. 主 Agent 通过 `UpdateTodos` 维护的轻量待办组（落库到 `session_todo_groups`）；
//!   2. 通过 `CreateTask` / `RunSubagentsSequentially` 驱动的调度任务组（`id = "tasks"`），
//!      **不重复落库**，运行时与冷恢复均直接由 `session_tasks` 任务图投影生成。
//!
//! 这样用户始终只看到一套清单（TodoPanel），不会出现任务看板与待办清单并存割裂。

use std::collections::HashMap;

use tauri::{Emitter, Manager};

use crate::core::runtime::SessionManager;
use crate::infra::types::models::{Task, TaskStatus, TodoGroup, TodoItem, TodoStatus};

/// 调度任务图对应的 TODO 组 id，与模型通过 `UpdateTodos` 生成的普通组区分开。
pub const TASK_GRAPH_GROUP_ID: &str = "tasks";

/// 任务对应的 TODO 条目 id。
fn todo_item_id(task_id: i32) -> String {
    format!("task:{}", task_id)
}

fn map_task_status(status: &TaskStatus) -> TodoStatus {
    match status {
        TaskStatus::Pending => TodoStatus::Pending,
        TaskStatus::InProgress => TodoStatus::InProgress,
        TaskStatus::Completed => TodoStatus::Completed,
    }
}

/// 把任务图映射成 TODO 条目，按任务 id 升序排列。
pub fn todo_items_from_tasks(tasks: &[Task]) -> Vec<TodoItem> {
    let mut ordered: Vec<&Task> = tasks.iter().collect();
    ordered.sort_by_key(|task| task.id);
    ordered
        .into_iter()
        .map(|task| TodoItem {
            id: todo_item_id(task.id),
            content: task.subject.clone(),
            active_form: task
                .active_form
                .clone()
                .unwrap_or_else(|| task.subject.clone()),
            status: map_task_status(&task.status),
            progress: None,
        })
        .collect()
}

/// 幂等写入调度任务图对应的 TODO 组（`id = "tasks"`）。
///
/// - 若任务列表为空则不创建空组；
/// - 若已存在同 id 组，用最新任务列表刷新条目（并以任务图中的状态为准，避免残留已删除任务）。
pub fn upsert_task_group(groups: &mut Vec<TodoGroup>, tasks: &[Task]) {
    if tasks.is_empty() {
        return;
    }

    let previous: HashMap<String, TodoStatus> = groups
        .iter()
        .find(|group| group.id == TASK_GRAPH_GROUP_ID)
        .map(|group| {
            group
                .items
                .iter()
                .map(|item| (item.id.clone(), item.status.clone()))
                .collect()
        })
        .unwrap_or_default();

    let mut items = todo_items_from_tasks(tasks);
    for item in &mut items {
        // 已完成的条目不因外部重复同步被意外回退
        if matches!(previous.get(&item.id), Some(TodoStatus::Completed))
            && item.status == TodoStatus::Pending
        {
            item.status = TodoStatus::Completed;
        }
    }

    match groups
        .iter_mut()
        .find(|group| group.id == TASK_GRAPH_GROUP_ID)
    {
        Some(group) => group.items = items,
        None => groups.push(TodoGroup {
            id: TASK_GRAPH_GROUP_ID.to_string(),
            items,
        }),
    }
}

/// 冷加载恢复：把库里的任务图**重投影**成调度任务组（`id = "tasks"`）。
///
/// ## 为什么是重投影，而不是落库
/// 调度任务组的唯一真值是 `session_tasks` 里的任务图（依赖、状态、续跑都靠它）。
/// 再落一份 todo 组就成了两份真值：只要任何一边漏同步，用户看到的清单就会与调度器
/// 实际状态不一致。所以该组不入 `session_todo_groups`，恢复时现算。
///
/// ## 口径
/// - 任务列表为空，或整组全部为 `Completed` 时不重建（避免重启后被历史已完成任务刷屏）；
/// - 只要还有未完成任务，整组按任务 id 升序投影，保留已完成条目的计数以展示 `done/total`；
/// - 条目 id 统一为 `task:{id}`，确保恢复后调度器 `set_task_status` 精准命中。
pub fn restore_task_group(groups: &mut Vec<TodoGroup>, tasks: &[Task]) {
    if tasks.is_empty()
        || tasks
            .iter()
            .all(|task| task.status == TaskStatus::Completed)
    {
        return;
    }
    upsert_task_group(groups, tasks);
}

/// 更新单个任务对应的 TODO 条目状态。返回是否真的发生了变化。
pub fn set_task_status(groups: &mut [TodoGroup], task_id: i32, status: TodoStatus) -> bool {
    let item_id = todo_item_id(task_id);
    for group in groups.iter_mut() {
        if let Some(item) = group.items.iter_mut().find(|item| item.id == item_id) {
            if item.status == status {
                return false;
            }
            item.status = status;
            return true;
        }
    }
    false
}

/// 读取当前会话的持久化任务图并投影到 TODO 清单，同时广播 `todo-update`。
///
/// 由 `CreateTask`（建图后立即让用户看到进度条）与 `TaskScheduler::run_schedule`（调度启动兜底同步）调用。
pub async fn mirror_session_tasks(app: &tauri::AppHandle, session_id: &str) {
    let Some(manager) = app.try_state::<SessionManager>() else {
        return;
    };
    let tasks = super::tasks::TaskManager::for_session(session_id).get_all_tasks();
    if tasks.is_empty() {
        return;
    }
    let ctx = manager.get_or_create(session_id).await;
    let groups = {
        let mut groups = ctx.todos.lock().await;
        upsert_task_group(&mut groups, &tasks);
        groups.clone()
    };
    emit_todo_update(app, session_id, &groups);
}

/// 调度器更新任务状态后，同步更新对应的 TODO 条目。
pub async fn update_task_status(
    app: &tauri::AppHandle,
    session_id: &str,
    task_id: i32,
    status: TodoStatus,
) {
    let Some(manager) = app.try_state::<SessionManager>() else {
        return;
    };
    let ctx = manager.get_or_create(session_id).await;
    let groups = {
        let mut groups = ctx.todos.lock().await;
        if !set_task_status(&mut groups, task_id, status) {
            return;
        }
        groups.clone()
    };
    emit_todo_update(app, session_id, &groups);
}

/// 向前端广播最新的会话待办分组快照（统一走 `todo-update` 事件，供工具、调度器与关闭命令共用）。
pub(crate) fn emit_todo_update(app: &tauri::AppHandle, session_id: &str, groups: &[TodoGroup]) {
    let flat: Vec<TodoItem> = groups
        .iter()
        .flat_map(|group| group.items.iter().cloned())
        .collect();
    let _ = app.emit(
        "todo-update",
        crate::infra::types::events::TodoUpdateEvent {
            todos: flat,
            groups: groups.to_vec(),
            session_id: session_id.to_string(),
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(id: i32, subject: &str, status: TaskStatus) -> Task {
        Task {
            id,
            subject: subject.to_string(),
            description: String::new(),
            status,
            blocked_by: Vec::new(),
            blocks: Vec::new(),
            owner: String::new(),
            active_form: None,
            metadata: None,
            subagent_type: None,
        }
    }

    #[test]
    fn todo_items_keep_task_id_order_and_status() {
        let tasks = vec![
            task(7, "#2 写接口", TaskStatus::InProgress),
            task(3, "#1 建库", TaskStatus::Pending),
        ];

        let items = todo_items_from_tasks(&tasks);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].id, "task:3");
        assert_eq!(items[1].id, "task:7");
        assert_eq!(items[1].status, TodoStatus::InProgress);
        assert_eq!(items[1].active_form, "#2 写接口");
    }

    /// 重复同步不能把已完成的条目打回 pending。
    #[test]
    fn upsert_preserves_completed_status() {
        let mut groups = Vec::new();
        upsert_task_group(&mut groups, &[task(1, "#1 建库", TaskStatus::Completed)]);
        upsert_task_group(&mut groups, &[task(1, "#1 建库", TaskStatus::Pending)]);

        assert_eq!(groups.len(), 1, "同一会话只能有一个调度任务组");
        assert_eq!(groups[0].id, TASK_GRAPH_GROUP_ID);
        assert_eq!(groups[0].items[0].status, TodoStatus::Completed);
    }

    #[test]
    fn scheduler_status_update_hits_matching_item() {
        let mut groups = Vec::new();
        upsert_task_group(&mut groups, &[task(12, "#3 联调", TaskStatus::Pending)]);

        assert!(set_task_status(&mut groups, 12, TodoStatus::InProgress));
        assert_eq!(groups[0].items[0].status, TodoStatus::InProgress);
        // 状态没变时返回 false，避免重复广播
        assert!(!set_task_status(&mut groups, 12, TodoStatus::InProgress));
        // 不存在的任务不动任何组
        assert!(!set_task_status(&mut groups, 99, TodoStatus::Completed));
    }

    /// 重投影的 id 必须与运行期完全一致：组 `tasks`、条目 `task:{id}`。
    #[test]
    fn restore_rebuilds_same_ids_as_runtime() {
        let mut groups = Vec::new();
        restore_task_group(
            &mut groups,
            &[
                task(5, "#1 建库", TaskStatus::Completed),
                task(8, "#2 写接口", TaskStatus::Pending),
            ],
        );

        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].id, TASK_GRAPH_GROUP_ID);
        assert_eq!(groups[0].items[0].id, "task:5");
        assert_eq!(groups[0].items[1].id, "task:8");
        assert_eq!(groups[0].items[0].status, TodoStatus::Completed);

        // 恢复后的条目必须能被调度器的状态回写命中
        assert!(set_task_status(&mut groups, 8, TodoStatus::InProgress));
        assert_eq!(groups[0].items[1].status, TodoStatus::InProgress);
    }

    /// 整组已完成的任务图不重建（避免重启后刷屏）。
    #[test]
    fn restore_skips_fully_completed_group() {
        let mut groups = Vec::new();
        restore_task_group(
            &mut groups,
            &[
                task(1, "#1 建库", TaskStatus::Completed),
                task(2, "#2 写接口", TaskStatus::Completed),
            ],
        );

        assert!(groups.is_empty());
    }

    /// 重复恢复幂等：不堆出第二个同名组。
    #[test]
    fn restore_is_idempotent() {
        let mut groups = Vec::new();
        let tasks = [
            task(1, "#1 建库", TaskStatus::Completed),
            task(2, "#2 写接口", TaskStatus::Pending),
        ];
        restore_task_group(&mut groups, &tasks);
        restore_task_group(&mut groups, &tasks);

        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].items.len(), 2);
        assert_eq!(groups[0].items[0].status, TodoStatus::Completed);
    }
}
