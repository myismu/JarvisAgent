//! # todo_sync.rs — 方案任务到 TODO 清单的显示投影
//!
//! 设计边界（重要）：
//! - 调度器仍以 SQLite 里的 `TaskManager` 任务图为**唯一执行事实**（依赖、状态、恢复）；
//! - TODO 只是用户可见的**内存态**清单，关软件即清空；
//! - 方案审批通过时把任务图投影成一个 TODO 组，调度器状态变化时同步更新。
//!
//! 这样用户只看到一套清单（TodoPanel），不会再出现 TASKS 卡片与 TODO 并存。

use std::collections::HashMap;

use tauri::{Emitter, Manager};

use crate::core::runtime::{SessionContext, SessionManager};
use crate::infra::types::models::{Task, TaskStatus, TodoGroup, TodoItem, TodoStatus};

use super::tasks::plan_id_of;

/// 方案对应的 TODO 组 id。`plan:` 前缀避免与模型生成的 todo id 冲突。
pub fn plan_group_id(plan_id: &str) -> String {
    format!("plan:{}", plan_id)
}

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

/// 把任务图映射成 TODO 条目，顺序与任务 id 一致（即建图顺序）。
pub fn plan_items_from_tasks(tasks: &[Task]) -> Vec<TodoItem> {
    tasks
        .iter()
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

/// 幂等写入方案对应的 TODO 组。
///
/// 重复审批时保留已有条目的状态（避免把已经 completed 的任务打回 pending），
/// 同时用最新任务列表覆盖组内条目（方案修订后不会留下旧条目）。
pub fn upsert_plan_group(groups: &mut Vec<TodoGroup>, plan_id: &str, tasks: &[Task]) {
    let group_id = plan_group_id(plan_id);
    let previous: HashMap<String, TodoStatus> = groups
        .iter()
        .find(|group| group.id == group_id)
        .map(|group| {
            group
                .items
                .iter()
                .map(|item| (item.id.clone(), item.status.clone()))
                .collect()
        })
        .unwrap_or_default();

    let mut items = plan_items_from_tasks(tasks);
    for item in &mut items {
        if let Some(status) = previous.get(&item.id) {
            item.status = status.clone();
        }
    }

    match groups.iter_mut().find(|group| group.id == group_id) {
        Some(group) => group.items = items,
        None => groups.push(TodoGroup {
            id: group_id,
            items,
        }),
    }
}

/// 恢复期排序键：任务在方案里的原始序号（建图时写入的 1-based `planIndex`）。
///
/// 缺失（历史数据 / 手工写入）时排到最后，不让它插到方案中间去。
fn plan_index_of(task: &Task) -> i64 {
    task.metadata
        .as_ref()
        .and_then(|meta| meta.get("planIndex"))
        .and_then(|index| index.as_i64())
        .unwrap_or(i64::MAX)
}

/// 冷加载恢复：把库里的任务图**重投影**成 plan 组。
///
/// ## 为什么是重投影，而不是落库
/// plan 组的唯一真值是 `session_tasks` 里的任务图（依赖、状态、续跑都靠它）。
/// 再落一份 todo 组就成了两份真值：只要任何一边漏同步，用户看到的清单就会与调度器
/// 实际状态不一致。所以 plan 组不入 `session_todo_groups`，恢复时现算。
///
/// ## 口径
/// - 按 `task.metadata.planId` 分组；没有 `planId` 的是手工任务，与方案无关，直接忽略；
/// - 组 id 复用 `plan_group_id`、条目复用 `plan_items_from_tasks`（`task:{id}`），
///   **绝不另写一套 id**——否则调度器 `set_task_status` 按 `task:{id}` 找不到条目，
///   状态同步会静默失效（不报错，只是面板再也不动）；
/// - 组内按 `planIndex` 升序，与方案里的呈现顺序一致；
/// - 整组全部 completed 的组不重建：与入库口径（整组完成即消失）保持一致，
///   否则用户重启后会被一堆“早就做完”的旧清单刷屏。
///
/// ## 幂等
/// 同一 planId 重复调用走 `upsert_plan_group`：刷新条目内容、保留组位置与已有条目状态。
pub fn restore_plan_groups(groups: &mut Vec<TodoGroup>, tasks: &[Task]) {
    // 1) 按方案归并任务（顺手过滤手工任务）
    let mut buckets: HashMap<&str, Vec<&Task>> = HashMap::new();
    for task in tasks {
        if let Some(plan_id) = plan_id_of(task) {
            buckets.entry(plan_id).or_default().push(task);
        }
    }

    // 2) 组内按 planIndex 升序；组间按组内最小 planIndex 升序（缺失排最后）。
    //    先排组内再排组间，组间才能按“第一个条目”得到稳定顺序，
    //    不依赖 SQLite 的返回顺序。
    let mut plans: Vec<(&str, Vec<&Task>)> = buckets.into_iter().collect();
    for (_, plan_tasks) in plans.iter_mut() {
        plan_tasks.sort_by_key(|task| plan_index_of(task));
    }
    plans.sort_by(|a, b| {
        let key_a =
            a.1.first()
                .map(|task| plan_index_of(task))
                .unwrap_or(i64::MAX);
        let key_b =
            b.1.first()
                .map(|task| plan_index_of(task))
                .unwrap_or(i64::MAX);
        // 同一序号（历史脏数据）时再按方案 id 兜底，保证排序完全确定
        key_a.cmp(&key_b).then_with(|| a.0.cmp(b.0))
    });

    // 3) 逐个方案投影成组
    for (plan_id, plan_tasks) in plans {
        // 整组完成：不重建（口径同入库层 `todo_group_needs_persist`）
        if plan_tasks
            .iter()
            .all(|task| task.status == TaskStatus::Completed)
        {
            continue;
        }
        // 按 planIndex 排好的顺序交给 upsert_plan_group（它按传入顺序生成条目）
        let ordered: Vec<Task> = plan_tasks.into_iter().cloned().collect();
        upsert_plan_group(groups, plan_id, &ordered);
    }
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

/// 把方案任务图投影到会话的 TODO 组，并广播 `todo-update`。
pub async fn mirror_plan_tasks(
    app: &tauri::AppHandle,
    ctx: &SessionContext,
    session_id: &str,
    plan_id: &str,
    tasks: &[Task],
) {
    let groups = {
        let mut groups = ctx.todos.lock().await;
        upsert_plan_group(&mut groups, plan_id, tasks);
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

fn emit_todo_update(app: &tauri::AppHandle, session_id: &str, groups: &[TodoGroup]) {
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
    fn plan_items_keep_task_order_and_status() {
        let tasks = vec![
            task(3, "#1 建库", TaskStatus::Pending),
            task(7, "#2 写接口", TaskStatus::InProgress),
        ];

        let items = plan_items_from_tasks(&tasks);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].id, "task:3");
        assert_eq!(items[1].id, "task:7");
        assert_eq!(items[1].status, TodoStatus::InProgress);
        assert_eq!(items[1].active_form, "#2 写接口");
    }

    /// 重复审批不能把已完成的条目打回 pending。
    #[test]
    fn upsert_preserves_completed_status() {
        let mut groups = Vec::new();
        upsert_plan_group(
            &mut groups,
            "plan_1",
            &[task(1, "#1 建库", TaskStatus::Completed)],
        );

        upsert_plan_group(
            &mut groups,
            "plan_1",
            &[task(1, "#1 建库", TaskStatus::Pending)],
        );

        assert_eq!(groups.len(), 1, "同一方案只能有一个 TODO 组");
        assert_eq!(groups[0].items[0].status, TodoStatus::Completed);
    }

    #[test]
    fn scheduler_status_update_hits_matching_item() {
        let mut groups = Vec::new();
        upsert_plan_group(
            &mut groups,
            "plan_1",
            &[task(12, "#3 联调", TaskStatus::Pending)],
        );

        assert!(set_task_status(&mut groups, 12, TodoStatus::InProgress));
        assert_eq!(groups[0].items[0].status, TodoStatus::InProgress);
        // 状态没变时返回 false，避免重复广播
        assert!(!set_task_status(&mut groups, 12, TodoStatus::InProgress));
        // 不存在的任务不动任何组
        assert!(!set_task_status(&mut groups, 99, TodoStatus::Completed));
    }

    /// 带方案元数据的任务（`planId` + 1-based `planIndex`），形状与 `plan_tasks_to_specs` 一致
    fn plan_task(id: i32, subject: &str, status: TaskStatus, plan_id: &str, index: i64) -> Task {
        let mut built = task(id, subject, status);
        built.metadata = Some(serde_json::json!({
            "source": "plan",
            "planId": plan_id,
            "planIndex": index,
        }));
        built
    }

    /// 重投影的 id 必须与运行期完全一致：组 `plan:{planId}`、条目 `task:{id}`。
    ///
    /// 这条是恢复链路的地基：id 一旦不一致，调度器 `set_task_status` 就再也找不到条目
    /// （不报错、不广播，面板看着正常但永远不更新）。
    #[test]
    fn restore_rebuilds_same_ids_as_runtime() {
        let mut groups = Vec::new();
        restore_plan_groups(
            &mut groups,
            &[
                plan_task(5, "#1 建库", TaskStatus::Completed, "plan_1", 1),
                plan_task(8, "#2 写接口", TaskStatus::Pending, "plan_1", 2),
            ],
        );

        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].id, plan_group_id("plan_1"));
        assert_eq!(groups[0].items[0].id, "task:5");
        assert_eq!(groups[0].items[1].id, "task:8");
        assert_eq!(groups[0].items[0].status, TodoStatus::Completed);

        // 恢复后的条目必须能被调度器的状态回写命中
        assert!(set_task_status(&mut groups, 8, TodoStatus::InProgress));
        assert_eq!(groups[0].items[1].status, TodoStatus::InProgress);
    }

    /// 整组已完成的方案不重建（与入库口径一致：整组完成 = 自动消失）。
    #[test]
    fn restore_skips_fully_completed_group() {
        let mut groups = Vec::new();
        restore_plan_groups(
            &mut groups,
            &[
                plan_task(1, "#1 建库", TaskStatus::Completed, "plan_done", 1),
                plan_task(2, "#2 写接口", TaskStatus::Completed, "plan_done", 2),
                plan_task(3, "#1 联调", TaskStatus::Pending, "plan_live", 1),
            ],
        );

        assert_eq!(groups.len(), 1, "只有还有未完成条目的方案才重建");
        assert_eq!(groups[0].id, plan_group_id("plan_live"));
    }

    /// 无 `planId` 的手工任务不参与重投影（它们不属于任何方案组）。
    #[test]
    fn restore_ignores_manual_tasks() {
        let mut groups = Vec::new();
        restore_plan_groups(&mut groups, &[task(7, "随手记一件事", TaskStatus::Pending)]);
        assert!(groups.is_empty(), "手工任务不得凭空造出一个 plan 组");
    }

    /// 组内条目按 planIndex（而不是任务 id / 库返回顺序）排序。
    #[test]
    fn restore_orders_items_by_plan_index() {
        let mut groups = Vec::new();
        restore_plan_groups(
            &mut groups,
            &[
                plan_task(9, "#2 写接口", TaskStatus::Pending, "plan_1", 2),
                plan_task(4, "#1 建库", TaskStatus::Pending, "plan_1", 1),
            ],
        );

        let ids: Vec<&str> = groups[0]
            .items
            .iter()
            .map(|item| item.id.as_str())
            .collect();
        assert_eq!(ids, vec!["task:4", "task:9"]);
    }

    /// 重复恢复幂等：不堆出第二个同名组，且不会把已完成条目打回 pending。
    #[test]
    fn restore_is_idempotent() {
        let mut groups = Vec::new();
        let tasks = [
            plan_task(1, "#1 建库", TaskStatus::Completed, "plan_1", 1),
            plan_task(2, "#2 写接口", TaskStatus::Pending, "plan_1", 2),
        ];
        restore_plan_groups(&mut groups, &tasks);
        restore_plan_groups(&mut groups, &tasks);

        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].items.len(), 2);
        assert_eq!(groups[0].items[0].status, TodoStatus::Completed);
    }
}
