//! # todo_read.rs — GetTodos 只读工具
//!
//! ## 为什么需要这个工具
//!
//! `UpdateTodos` 只负责「写」：模型把清单推给前端，但没有任何途径把清单读回来。
//! 于是两种场景下模型只能靠上下文猜进度：
//!
//! 1. **会话恢复**：冷加载（`load_session_bootstrap`）会把历史未完成的清单重新灌回
//!    内存态 `SessionContext::todos`，模型却看不到这份恢复出来的清单；
//! 2. **接手别人的会话**：用户带着半截任务回来，模型不知道还有哪些条目没做完。
//!
//! 本工具把内存态的清单**原样**读回（分组结构不变），并附上 `total` / `unfinished`
//! 两个条数统计与一句 `note`，让模型先把账对上再决定下一步，而不是凭印象重开一份清单
//! （重开会导致同一批任务出现两份重复清单）。
//!
//! ## 边界
//!
//! - 只读：不写 `SessionContext::todos`，不落库，不发 `todo-update` 事件；
//! - 表格只反映「此刻内存里的状态」，不做任何一致性修复或状态推断。

use crate::core::tools::framework;
use crate::core::tools::framework::registry::ToolDef;
use crate::infra::types::models::{TodoGroup, TodoStatus};
use serde_json::json;

pub(super) fn tool_def() -> ToolDef {
    ToolDef {
        name: "GetTodos",
        description: "读取当前会话的待办清单（含恢复的历史未完成清单）",
        search_hint:
            "get todos read todo list session restored unfinished 待办 清单 读取 恢复 未完成",
        category: "任务管理",
        schema: json!({
            "name": "GetTodos",
            "description": "读取当前会话的待办清单，包含会话恢复（或接手未完成任务）时被还原的历史条目。\n\n返回内容：\n- groups: 清单分组（每组 id + items）。一次 UpdateTodos 调用对应一组，长会话里可能有多组共存。\n- total / unfinished: 全部条目数与未完成条目数（跨组累加）。\n- note: 针对当前状态的一句提示（例如存在中断的进行中条目）。\n\n使用时机：\n- 会话恢复、接手未完成任务、或不确定当前进度时，先调用本工具再动手。\n- 返回后必须先核对实际进度：清单里的 in_progress 若来自恢复，可能已经中断（相关文件/命令可能并未真正完成）。\n- 本工具只读，不会改动清单；要更新状态请调用 UpdateTodos。",
            "input_schema": { "type": "object", "properties": {} }
        }),
        should_defer: true,
        is_read_only: true,
        is_concurrency_safe: true,
        is_enabled: true,
    }
}

/// 清单的条维度统计（跨组累加）。
///
/// 抽成纯结构 + 纯函数，是为了能在没有 `AppHandle` / `SessionManager` 的单测里
/// 直接验证计数口径与提示文案的分支——`todo_read` 本体依赖运行时状态，测不了。
#[derive(Debug, Default, PartialEq)]
struct TodoSummary {
    /// 全部条目数
    total: usize,
    /// 未完成条目数（pending + in_progress）
    unfinished: usize,
    /// 进行中条目数（正常应最多 1 条，恢复态下也可能出现多条，此处不做断言）
    in_progress: usize,
}

fn summarize(groups: &[TodoGroup]) -> TodoSummary {
    let mut summary = TodoSummary::default();
    for item in groups.iter().flat_map(|g| g.items.iter()) {
        summary.total += 1;
        match item.status {
            TodoStatus::Completed => {}
            TodoStatus::InProgress => {
                summary.unfinished += 1;
                summary.in_progress += 1;
            }
            TodoStatus::Pending => summary.unfinished += 1,
        }
    }
    summary
}

/// 依据统计结果给模型的一句提示。
///
/// 分支顺序有讲究：`in_progress` 的核对提示优先级最高——只要存在进行中条目，
/// 它就是模型最需要先处理的不确定性（尤其是会话恢复后那条被中断的条目）。
fn build_note(summary: &TodoSummary) -> &'static str {
    if summary.in_progress > 0 {
        "存在 in_progress（进行中）条目：该条目可能来自会话恢复，恢复后的进行中可能已中断，先核对实际进度，再决定继续还是重新执行。"
    } else if summary.total == 0 {
        "当前会话没有待办清单。需要跟踪多步任务时，可先用 UpdateTodos 建立一组。"
    } else if summary.unfinished == 0 {
        "清单条目已全部完成。若还有新工作，请新建一组待办，不要复用已完成的条目。"
    } else {
        "请从第一个未完成（pending）条目继续；每完成一项立即用 UpdateTodos 更新状态。"
    }
}

pub async fn todo_read(
    app: &tauri::AppHandle,
    _input: &serde_json::Value,
    session_id: &str,
) -> framework::ToolCallResult {
    use tauri::Manager;

    // 会话上下文不可用属于运行时的严重异常：此时静默返回空清单会让模型误判
    // 「没有待办」，反而更糟，所以显式报错。
    let Some(manager) = app.try_state::<crate::core::runtime::SessionManager>() else {
        return framework::ToolCallResult::error(
            json!({
                "success": false,
                "error": "会话上下文不可用，无法读取待办清单。"
            })
            .to_string(),
        );
    };

    let ctx = manager.get_or_create(session_id).await;
    // 锁只在克隆期间持有，避免把异步锁跨出作用域
    let groups: Vec<TodoGroup> = {
        let guard = ctx.todos.lock().await;
        // 显式解引用再克隆：避免把「克隆锁守卫」与「克隆被守卫的 Vec」读混
        (*guard).clone()
    };

    let summary = summarize(&groups);

    framework::ToolCallResult::ok(
        json!({
            "groups": groups,
            "total": summary.total,
            "unfinished": summary.unfinished,
            "note": build_note(&summary),
        })
        .to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infra::types::models::TodoItem;

    fn item(id: &str, status: TodoStatus) -> TodoItem {
        TodoItem {
            id: id.to_string(),
            content: format!("task {}", id),
            active_form: format!("doing {}", id),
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
    fn summarize_counts_across_groups() {
        // 跨组累加：两组的条目都要计入 total / unfinished
        let groups = vec![
            group(
                "g1",
                vec![
                    item("a", TodoStatus::Completed),
                    item("b", TodoStatus::Pending),
                ],
            ),
            group("g2", vec![item("c", TodoStatus::InProgress)]),
        ];

        let summary = summarize(&groups);

        assert_eq!(summary.total, 3);
        assert_eq!(summary.unfinished, 2);
        assert_eq!(summary.in_progress, 1);
    }

    #[test]
    fn summarize_empty_list_is_all_zero() {
        let summary = summarize(&[]);
        assert_eq!(summary, TodoSummary::default());
        assert!(build_note(&summary).contains("没有待办清单"));
    }

    #[test]
    fn note_prioritizes_in_progress_warning() {
        let groups = vec![group(
            "g1",
            vec![
                item("a", TodoStatus::InProgress),
                item("b", TodoStatus::Pending),
            ],
        )];
        let note = build_note(&summarize(&groups));

        assert!(note.contains("恢复后的进行中可能已中断"));
        assert!(note.contains("先核对实际进度"));
    }

    #[test]
    fn note_reports_all_done_when_nothing_unfinished() {
        let groups = vec![group("g1", vec![item("a", TodoStatus::Completed)])];
        let note = build_note(&summarize(&groups));

        assert!(note.contains("已全部完成"));
    }

    #[test]
    fn note_points_to_first_pending_item() {
        let groups = vec![group(
            "g1",
            vec![
                item("a", TodoStatus::Completed),
                item("b", TodoStatus::Pending),
            ],
        )];
        let note = build_note(&summarize(&groups));

        assert!(note.contains("第一个未完成"));
    }
}
