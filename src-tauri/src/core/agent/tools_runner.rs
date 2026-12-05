//! # tools_runner.rs — 工具调用并行执行引擎
//!
//! 实现工具调用的三阶段流水线：预处理（串行解析参数）→ 并行执行（tokio::spawn）→ 排序汇总。
//! 支持参数自动修复、取消检查、`RunSubagentsSequentially` 调度器特殊处理等。
//!
//! ## 关键导出
//! - `ToolBatchContext`: 并行工具批处理执行上下文
//! - `execute_tool_calls()`: 执行所有工具调用，返回结果块、手动压缩标记和子 agent token 统计
//!
//! ## 依赖
//! - Internal: `crate::infra::llm::adapters::parse_streamed_tool_input`, `crate::core::orchestration::agent_runs`, `crate::core::orchestration::scheduler::TaskScheduler`, `crate::core::tools`
//! - External: `serde_json`, `tauri`, `tokio`, `futures_util`
//!
//! ## 约束
//! - 工具结果按原始 index 排序，确保与 `tool_use_id` 一一对应
//! - `RunSubagentsSequentially` 工具走独立调度路径，不进入通用并行执行
//! - 传递 work_mode 参数到工具调用链路，支持兜底防护

use tauri::Emitter;

use crate::core::orchestration::scheduler::TaskScheduler;
use crate::core::tools::*;
use crate::infra::llm::adapters::parse_streamed_tool_input;
use crate::infra::types::models::*;

/// 阶段1产出：待并行执行的工具任务数据
struct ToolTaskData {
    index: usize,
    tool_use_id: String,
    name: String,
    input: serde_json::Value,
}

/// 阶段2产出：并行执行完成后的结果
struct ToolTaskResult {
    index: usize,
    tool_use_id: String,
    name: String,
    output: String,
    input_tokens: u64,
    output_tokens: u64,
    /// 前端 UI 可视化 Diff 数据（仅随 agent-step 推送前端，不进入模型上下文）
    ui_diffs: Vec<crate::infra::types::events::FileDiffView>,
}

/// 按 UTF-8 字符数安全截断工具输出，避免按字节切片切坏中文触发 panic。
fn truncate_utf8_output(raw: &str, max_chars: usize) -> String {
    let mut chars = raw.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    let omitted = chars.count();
    if omitted > 0 {
        format!("{}\n\n[输出已截断，省略 {} 字符]", prefix, omitted)
    } else {
        prefix
    }
}

/// 取消时需要"强行中止"的工具名单。
///
/// 收录不会留下磁盘写入中间态的耗时/只读工具：
/// - `RunCommand`：同步 shell 可能跑满超时（默认 120s、最长 600s）。
///   中止后由 `execution.rs` 的子进程树守卫结束整棵进程树（含 npm/cargo 这类孙进程）。
/// - 只读搜索与 LSP 语义工具（`SymbolSearch` / `SearchRepo` / `FindFiles` / `LspInspect` /
///   `ReadFileSkeleton` / `ListDirectory`）：全为只读操作，强制中止绝不破坏磁盘状态，
///   可保证用户点击「停止生成」时立即响应，不再干等扫盘或冷启动结束。
///
/// 写文件类工具与子代理调度刻意不 abort：
/// - 写文件类工具强行 abort 可能把写入留在中间态；
/// - `RunSubagent` / `RunSubagentsSequentially` 已能自行感知取消令牌并优雅收口。
fn is_abortable_on_cancel(name: &str) -> bool {
    matches!(
        name,
        "RunCommand"
            | "CheckBackgroundCommand"
            | "SymbolSearch"
            | "SearchRepo"
            | "FindFiles"
            | "LspInspect"
            | "ReadFileSkeleton"
            | "ListDirectory"
    )
}

/// 并行工具批处理执行上下文（收束运行定位、取消信号及当前意图/工作模式）。
pub struct ToolBatchContext<'a> {
    pub app: &'a tauri::AppHandle,
    pub sid: &'a str,
    pub run_id: &'a str,
    pub loop_count: usize,
    pub cancel_token: &'a tokio_util::sync::CancellationToken,
    pub intent: &'a str,
    pub work_mode: &'a str,
}

/// 并行工具批处理执行结果（供主循环落库、用量汇总及连续失败守卫使用）。
pub struct ToolBatchOutcome {
    /// 组装好的工具返回块列表（写回会话历史）
    pub tool_results: Vec<ContentBlock>,
    /// 本轮是否触发了手动压缩工具 `CompactConversation`
    pub manual_compact: bool,
    /// 本轮内嵌子代理消耗的输入 token（仅供展示/诊断）
    pub sub_input_tokens: u64,
    /// 本轮内嵌子代理消耗的输出 token（仅供展示/诊断）
    pub sub_output_tokens: u64,
    /// 本轮实际处理的工具调用总数（含参数解析失败）
    pub tool_count: usize,
    /// 本轮判定为失败的工具调用数量（参数解析失败或执行返回 error）
    pub failed_tool_count: usize,
}

/// 执行所有工具调用（并行模式）
///
/// 三阶段流水线：
/// 1. 预处理（串行）：解析参数、emit "running" 事件、收集 ToolTaskData
/// 2. 并行执行：tokio::spawn 每个工具调用，join_all 收集结果
/// 3. 排序汇总：按原始 index 排序，emit "completed" 事件，组装返回
pub async fn execute_tool_calls(
    current_blocks: &mut [ContentBlock],
    tool_input_buffers: std::collections::HashMap<usize, String>,
    ctx: ToolBatchContext<'_>,
) -> ToolBatchOutcome {
    let ToolBatchContext {
        app,
        sid,
        run_id,
        loop_count,
        cancel_token,
        intent,
        work_mode,
    } = ctx;
    let mut manual_compact = false;

    // ========== 阶段 1：预处理（串行） ==========
    // 解析参数、emit "running" 事件、收集待执行任务
    let mut spawn_tasks: Vec<ToolTaskData> = Vec::new();
    let mut immediate_results: Vec<ToolTaskResult> = Vec::new();

    for (index, buf) in tool_input_buffers {
        if cancel_token.is_cancelled() {
            break;
        }
        if let Some(ContentBlock::ToolUse {
            name, input, id, ..
        }) = current_blocks.get_mut(index)
        {
            match parse_streamed_tool_input(&buf) {
                Ok((parsed_input, recovered)) => {
                    *input = parsed_input;
                    if name == "CompactConversation" {
                        manual_compact = true;
                    }
                    if recovered {
                        let _ = app.emit(
                            "chat-tool-debug",
                            crate::infra::types::events::ChatToolDebugEvent {
                                kind: None,
                                status: None,
                                tool: None,
                                tool_call_id: None,
                                content: Some(format!("\n> ↻ 参数已自动修复: `{}`\n", name)),
                                session_id: sid.to_string(),
                                loop_count,
                                seq: crate::infra::types::events::next_timeline_seq(),
                            },
                        );
                    }

                    // emit "running" 状态事件
                    let _ = app.emit(
                        "chat-tool-debug",
                        crate::infra::types::events::ChatToolDebugEvent {
                            kind: Some("tool_status".to_string()),
                            status: Some("running".to_string()),
                            tool: Some(name.clone()),
                            tool_call_id: Some(id.clone()),
                            content: None,
                            session_id: sid.to_string(),
                            loop_count,
                            seq: crate::infra::types::events::next_timeline_seq(),
                        },
                    );
                    let _ = app.emit(
                        "agent-step",
                        crate::infra::types::events::AgentStepEvent::ToolCall {
                            tool: name.clone(),
                            tool_call_id: id.clone(),
                            content: input.to_string(),
                            session_id: sid.to_string(),
                            loop_count,
                            seq: crate::infra::types::events::next_timeline_seq(),
                        },
                    );

                    // RunSubagentsSequentially 工具特殊处理：直接调用 TaskScheduler（内部已有并行机制）
                    if name == "RunSubagentsSequentially" {
                        println!("[JARVIS] 检测到 RunSubagentsSequentially，启动任务调度器");
                        let (output, si, so) =
                            TaskScheduler::run_schedule(app, sid, run_id, cancel_token).await;
                        immediate_results.push(ToolTaskResult {
                            index,
                            tool_use_id: id.clone(),
                            name: name.clone(),
                            output,
                            input_tokens: si,
                            output_tokens: so,
                            ui_diffs: Vec::new(),
                        });
                        continue;
                    }

                    // 收集到待执行列表
                    spawn_tasks.push(ToolTaskData {
                        index,
                        tool_use_id: id.clone(),
                        name: name.clone(),
                        input: input.clone(),
                    });
                }
                Err(err) => {
                    // 参数解析失败 → 直接进 immediate_results，不 spawn
                    let preview: String = buf.chars().take(500).collect();
                    let truncated = if buf.chars().count() > 500 {
                        format!("{}...(truncated)", preview)
                    } else {
                        preview
                    };
                    // 追加**分类化**处置建议：让模型知道该缩短内容（截断）、
                    // 还是该检查括号配对（闭合后多余字符），而不是拿着英文
                    // 报错去猜——后者会把"多余一个 `}`"误当成长度问题（2026-09-21）。
                    let failure = format!(
                        "工具 `{}` 参数解析失败：{}\n原始参数片段：{}\n\n{}",
                        name,
                        err,
                        truncated,
                        err.advice()
                    );
                    println!("[JARVIS] {}", failure);
                    let _ = app.emit(
                        "chat-tool-debug",
                        crate::infra::types::events::ChatToolDebugEvent {
                            kind: Some("tool_status".to_string()),
                            status: Some("error".to_string()),
                            tool: Some(name.clone()),
                            tool_call_id: Some(id.clone()),
                            content: Some(format!(
                                "\n> **[工具错误]** 参数解析失败: `{}` - {}\n",
                                name, err
                            )),
                            session_id: sid.to_string(),
                            loop_count,
                            seq: crate::infra::types::events::next_timeline_seq(),
                        },
                    );
                    let _ = app.emit(
                        "agent-step",
                        crate::infra::types::events::AgentStepEvent::ToolError {
                            tool: name.clone(),
                            // 事件必须带调用 id：前端按 id 精确寻址工具调用，
                            // 仅靠工具名会让同一轮内的同名工具互相覆盖（2026-11 真实事故）。
                            tool_call_id: id.clone(),
                            error: Some(format!("{}", err)),
                            content: failure.clone(),
                            output_summary: Some(format!("参数解析失败: {}", err)),
                            session_id: sid.to_string(),
                            loop_count,
                        },
                    );
                    immediate_results.push(ToolTaskResult {
                        index,
                        tool_use_id: id.clone(),
                        name: name.clone(),
                        output: failure,
                        input_tokens: 0,
                        output_tokens: 0,
                        ui_diffs: Vec::new(),
                    });
                }
            }
        }
    }

    // ========== 阶段 2：并行执行 ==========
    //
    // 2026-11 改造：从「spawn + join_all 死等」改为「JoinSet + select 监听取消」。
    // 旧实现里取消令牌只在任务启动前看一眼：一旦工具开始执行（典型：RunCommand
    // 可能跑满 120~600 秒、RunSubagent 在等子代理），用户点停止后主循环仍要等
    // 全部工具返回才轮到下一轮开头的取消检查，观感就是"点了停止没反应"。
    let mut all_results = immediate_results;

    if !spawn_tasks.is_empty() {
        if cancel_token.is_cancelled() {
            // 进入并行阶段前取消已到达：不再启动任何工具，直接补"已取消"结果。
            // 必须补结果而不是丢弃：Assistant(ToolUse) 与 ToolResult 要成对落库，
            // 否则下一轮请求会因残缺工具配对被上游拒绝。
            for task in spawn_tasks {
                all_results.push(ToolTaskResult {
                    index: task.index,
                    tool_use_id: task.tool_use_id,
                    name: task.name,
                    output: "已取消（用户停止本轮执行）".to_string(),
                    input_tokens: 0,
                    output_tokens: 0,
                    ui_diffs: Vec::new(),
                });
            }
        } else {
            // 任务元数据用于取消后补结果：被 abort 的任务不会返回任何数据，
            // 需要按 index/tool_use_id 找回它是谁。
            let task_metas: Vec<(usize, String, String)> = spawn_tasks
                .iter()
                .map(|task| (task.index, task.tool_use_id.clone(), task.name.clone()))
                .collect();

            let mut set = tokio::task::JoinSet::new();
            // 只登记"取消时需要强行中止"的工具句柄（见 is_abortable_on_cancel）
            let mut abortable: Vec<tokio::task::AbortHandle> = Vec::new();
            for task in spawn_tasks {
                let app_clone = app.clone();
                let sid_clone = sid.to_string();
                let intent_clone = intent.to_string();
                let work_mode_clone = work_mode.to_string();
                let cancel = cancel_token.clone();
                let can_abort = is_abortable_on_cancel(&task.name);
                let handle = set.spawn(async move {
                    // spawn 后立即检查取消
                    if cancel.is_cancelled() {
                        return ToolTaskResult {
                            index: task.index,
                            tool_use_id: task.tool_use_id,
                            name: task.name,
                            output: "已取消".to_string(),
                            input_tokens: 0,
                            output_tokens: 0,
                            ui_diffs: Vec::new(),
                        };
                    }
                    let (output, si, so, ui_diffs) = handle_tool_call_owned(
                        app_clone,
                        task.name.clone(),
                        task.input.clone(),
                        sid_clone,
                        intent_clone,
                        work_mode_clone,
                    )
                    .await;
                    ToolTaskResult {
                        index: task.index,
                        tool_use_id: task.tool_use_id,
                        name: task.name,
                        output,
                        input_tokens: si,
                        output_tokens: so,
                        ui_diffs,
                    }
                });
                if can_abort {
                    abortable.push(handle);
                }
            }

            let mut cancelled = false;
            loop {
                tokio::select! {
                    biased;
                    // 取消分支只在首次触发时执行：abort 之后不再监听，
                    // 否则已取消的令牌会让 select 每轮都命中、变成忙循环。
                    _ = cancel_token.cancelled(), if !cancelled => {
                        cancelled = true;
                        // 仅中止长时间等待型工具：文件类工具毫秒级完成，
                        // 强行 abort 可能把一次写入留在中间态，而且它们的结果
                        // 必须等到并落库；shell 命令中止后由 exec 层的
                        // 子进程树守卫结束整棵进程树。
                        for handle in &abortable {
                            handle.abort();
                        }
                    }
                    joined = set.join_next() => match joined {
                        Some(Ok(result)) => all_results.push(result),
                        // 任务 panic 或被 abort：结果缺失，下面按元数据补"已取消"
                        Some(Err(_)) => {}
                        None => break,
                    }
                }
            }

            // 被中止的工具不会返回结果：补一条"已取消"，保持工具配对完整
            if cancelled {
                let seen: std::collections::HashSet<usize> =
                    all_results.iter().map(|result| result.index).collect();
                for (index, tool_use_id, name) in task_metas {
                    if !seen.contains(&index) {
                        all_results.push(ToolTaskResult {
                            index,
                            tool_use_id,
                            name,
                            output: "已取消（用户停止本轮执行）".to_string(),
                            input_tokens: 0,
                            output_tokens: 0,
                            ui_diffs: Vec::new(),
                        });
                    }
                }
            }
        }
    }

    // ========== 阶段 3：排序 + 汇总 ==========
    // 按原始 index 排序，保证 tool_results 顺序与 tool_use_id 对应
    all_results.sort_by_key(|r| r.index);

    let mut tool_results = Vec::new();
    // 子代理用量**仅供参考**：它会被 `pipeline` 汇总进 `req_*_tokens`，
    // 用于 `JarvisResult` / `agent_runs` 的展示（“这一轮花了多少”）。
    // 会话账本不靠它：子代理自己每一轮都经 `record_request_usage` 直写了
    // `request_usage` 与 `sessions.total_*`，这里再交一次就是重复计数。
    let mut sub_in: u64 = 0;
    let mut sub_out: u64 = 0;
    let tool_count = all_results.len();
    let mut failed_tool_count: usize = 0;

    for result in all_results {
        sub_in += result.input_tokens;
        sub_out += result.output_tokens;

        // emit "completed" 或 "error" 事件
        // 从 session context 读取 dispatch_tool_call 写入的结构化标志
        let tool_flags = {
            use tauri::Manager;
            let sm = app.state::<crate::core::runtime::SessionManager>();
            let ctx = sm.get_or_create(sid).await;
            let mut flags = ctx.tool_result_flags.lock().await;
            flags.remove(&result.name).unwrap_or((false, false))
        };
        let is_parse_error =
            result.output.starts_with("工具 `") && result.output.contains("参数解析失败");
        let status = if is_parse_error || tool_flags.1 {
            "error"
        } else {
            "completed"
        };
        let _ = app.emit(
            "chat-tool-debug",
            crate::infra::types::events::ChatToolDebugEvent {
                kind: Some("tool_status".to_string()),
                status: Some(status.to_string()),
                tool: Some(result.name.clone()),
                tool_call_id: Some(result.tool_use_id.clone()),
                content: None,
                session_id: sid.to_string(),
                loop_count,
                seq: crate::infra::types::events::next_timeline_seq(),
            },
        );

        // 先按 UTF-8 字符边界安全截断，再分别推送给前端 UI 和大模型上下文：
        // - 防止单次工具返回几十 MB 原始文本（如大日志/压缩产物）通过 agent-step 撑爆 WebView2；
        // - 按字符边界截断，杜绝原 `&output[..50000]` 切在多字节中文字符中间触发 panic。
        const MAX_TOOL_RESULT_CHARS: usize = 50000;
        const MAX_UI_TOOL_OUTPUT_CHARS: usize = 16000;
        let output = truncate_utf8_output(&result.output, MAX_TOOL_RESULT_CHARS);
        let ui_output = truncate_utf8_output(&output, MAX_UI_TOOL_OUTPUT_CHARS);

        let ui_diffs_opt = if result.ui_diffs.is_empty() {
            None
        } else {
            Some(result.ui_diffs)
        };
        let is_error = status == "error";
        if is_error {
            failed_tool_count += 1;
        }
        // 事件必须带调用 id，否则前端只能按工具名匹配，同一轮内同名工具会互相覆盖（2026-11 真实事故）。
        let step_event = if is_error {
            crate::infra::types::events::AgentStepEvent::ToolError {
                tool: result.name.clone(),
                tool_call_id: result.tool_use_id.clone(),
                content: ui_output.clone(),
                error: Some(ui_output),
                output_summary: None,
                session_id: sid.to_string(),
                loop_count,
            }
        } else {
            crate::infra::types::events::AgentStepEvent::ToolResult {
                tool: result.name.clone(),
                tool_call_id: result.tool_use_id.clone(),
                content: ui_output,
                error: None,
                diffs: ui_diffs_opt.clone(),
                session_id: sid.to_string(),
                loop_count,
            }
        };
        let _ = app.emit("agent-step", step_event);

        // ui_diffs 随消息持久化到 session_messages.content_json（零改库），
        // 并在出网发给大模型前由 materialize_context_blocks_for_wire 强制剥离。
        tool_results.push(ContentBlock::ToolResult {
            tool_use_id: result.tool_use_id,
            content: output,
            ui_diffs: if is_error { None } else { ui_diffs_opt },
        });
    }

    println!(
        "[JARVIS] execute_tool_calls 完成: tool_results 数量={}",
        tool_results.len()
    );
    for (i, tr) in tool_results.iter().enumerate() {
        if let ContentBlock::ToolResult { content, .. } = tr {
            println!(
                "[JARVIS]   tool_results[{}]: {}...",
                i,
                content.chars().take(100).collect::<String>()
            );
        }
    }

    ToolBatchOutcome {
        tool_results,
        manual_compact,
        sub_input_tokens: sub_in,
        sub_output_tokens: sub_out,
        tool_count,
        failed_tool_count,
    }
}
