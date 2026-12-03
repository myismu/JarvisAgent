//! # subagent_runner/tool_batch.rs — 子代理工具批处理（预处理、并行执行、排序落盘）
//!
//! 承载单轮子代理工具调用的三阶段流水线：
//! 1. 预处理（串行）：流式参数解析与容错修复、监控状态更新、去重抑制拦截；
//! 2. 并行执行：`JoinSet` + `tokio::select!` 监听父级与自身取消令牌（取消时立即 abort `RunCommand`）；
//! 3. 排序汇总：按原始块下标排序、写入监控与持久化轨迹，构造 `ContentBlock::ToolResult`。
//!
//! ## Key Exports
//! - `SubagentToolBatchContext`: 工具批处理共享只读上下文
//! - `ToolBatchOutcome`: 批处理结果枚举（完成 / 已取消 / 预算超时）
//! - `check_and_record_dedup()`: 工具去重纯函数（可供单测直接验证）
//! - `run_subagent_tool_batch()`: 三阶段工具批处理主入口

use std::collections::HashMap;
use tauri::Emitter;
use tokio_util::sync::CancellationToken;

use crate::core::orchestration::subagents::SubAgentMonitor;
use crate::core::runtime::ToolDedupeCacheEntry;
use crate::core::tools::agent_tools::subagent_budget::{BudgetPhase, SharedSubagentBudget};
use crate::core::tools::handle_tool_call_inner_owned;
use crate::infra::llm::adapters::parse_streamed_tool_input;
use crate::infra::types::models::ContentBlock;

use super::context::{is_dedup_target, summarize_tool_input};
use super::guards::{budget_touch, cancel_requested, check_subagent_budget, wait_cancel};
use super::types::{truncate_chars, SubToolTaskData, SubToolTaskResult};

/// 工具批处理共享上下文（把零散的 10 个引用收束为单一上下文结构体）。
pub(super) struct SubagentToolBatchContext<'a> {
    pub app: &'a tauri::AppHandle,
    pub session_id: &'a str,
    pub run_id: &'a str,
    pub agent_role: &'a str,
    pub model_id: &'a str,
    /// 子代理是否处于只读模式；为 true 时工具分发层同步传入 work_mode="plan" 兜底拦截写操作
    pub read_only: bool,
    pub loop_count: usize,
    pub parent_cancel: Option<&'a CancellationToken>,
    pub budget: &'a SharedSubagentBudget,
    pub sub_input_tokens: u64,
    pub sub_output_tokens: u64,
}

/// 单轮工具批处理的返回形态。
pub(super) enum ToolBatchOutcome {
    Completed {
        tool_results: Vec<ContentBlock>,
        all_failed: bool,
        has_any_result: bool,
    },
    Cancelled,
    BudgetExceeded((String, u64, u64)),
}

/// 纯函数：检查并登记去重目标工具；重复调用时返回抑制提示文案，首次或非去重目标返回 `None`。
pub(super) fn check_and_record_dedup(
    name: &str,
    agent_dedup_state: &mut HashMap<String, ToolDedupeCacheEntry>,
) -> Option<String> {
    if !is_dedup_target(name) {
        return None;
    }
    let dedup_key = name.to_lowercase();
    if let Some(entry) = agent_dedup_state.get_mut(&dedup_key) {
        entry.suppressed_count += 1;
        return Some(format!(
            "重复调用被阻止: 工具 {} 已在本子Agent运行中被调用。请使用已有的结果继续，不要重复调用。 (第{}次抑制)",
            name, entry.suppressed_count
        ));
    }
    agent_dedup_state.insert(
        dedup_key,
        ToolDedupeCacheEntry {
            display: name.to_string(),
            suppressed_count: 0,
            running: false,
        },
    );
    None
}

/// 执行单轮子代理工具调用三阶段流水线。
pub(super) async fn run_subagent_tool_batch(
    ctx: &SubagentToolBatchContext<'_>,
    current_blocks: &mut [ContentBlock],
    tool_input_buffers: HashMap<usize, String>,
    agent_dedup_state: &mut HashMap<String, ToolDedupeCacheEntry>,
    last_progress: &mut String,
) -> ToolBatchOutcome {
    // 阶段 1：预处理（串行） — 解析参数、emit 事件、去重拦截、收集任务
    if cancel_requested(ctx.app, ctx.run_id, ctx.parent_cancel).await {
        return ToolBatchOutcome::Cancelled;
    }

    let mut spawn_tasks: Vec<SubToolTaskData> = Vec::new();
    let mut immediate_results: Vec<SubToolTaskResult> = Vec::new();

    for (index, buf) in tool_input_buffers {
        let Some(ContentBlock::ToolUse {
            name, input, id, ..
        }) = current_blocks.get_mut(index)
        else {
            continue;
        };

        match parse_streamed_tool_input(&buf) {
            Ok((parsed_input, recovered)) => {
                *input = parsed_input;
                let input_summary = truncate_chars(&input.to_string(), 160, "...");
                SubAgentMonitor::update_tool(
                    ctx.app,
                    ctx.run_id,
                    name,
                    Some(input_summary),
                    ctx.loop_count + 1,
                    ctx.sub_input_tokens,
                    ctx.sub_output_tokens,
                )
                .await;

                if recovered {
                    let _ = ctx.app.emit(
                        "chat-stream",
                        crate::infra::types::events::ChatStreamEvent {
                            content: format!(
                                "\n>   - 子代理自动修复了工具 `{}` 的流式参数格式\n",
                                name
                            ),
                            session_id: ctx.session_id.to_string(),
                            loop_count: None,
                            is_sub_agent: Some(true),
                            seq: crate::infra::types::events::next_timeline_seq(),
                        },
                    );
                }

                // 摘要压成单行，避免内部换行破坏 Markdown `> ` 引用块前缀
                let call_detail = summarize_tool_input(name, input).replace(['\n', '\r'], " ");
                let _ = ctx.app.emit(
                    "chat-stream",
                    crate::infra::types::events::ChatStreamEvent {
                        content: format!("\n>   - 子代理使用工具: `{}` {}\n", name, call_detail),
                        session_id: ctx.session_id.to_string(),
                        loop_count: None,
                        is_sub_agent: Some(true),
                        seq: crate::infra::types::events::next_timeline_seq(),
                    },
                );

                if let Some(blocked) = check_and_record_dedup(name, agent_dedup_state) {
                    SubAgentMonitor::record_tool_result(
                        ctx.app,
                        ctx.run_id,
                        name,
                        Some(truncate_chars(&blocked, 180, "")),
                        ctx.loop_count + 1,
                        ctx.sub_input_tokens,
                        ctx.sub_output_tokens,
                    )
                    .await;
                    immediate_results.push(SubToolTaskResult {
                        index,
                        tool_use_id: id.clone(),
                        name: name.clone(),
                        output: blocked,
                        is_error: true,
                    });
                    continue;
                }

                spawn_tasks.push(SubToolTaskData {
                    index,
                    tool_use_id: id.clone(),
                    name: name.clone(),
                    input: input.clone(),
                });
            }
            Err(err) => {
                let truncated = truncate_chars(&buf, 500, "...(truncated)");
                SubAgentMonitor::update_tool(
                    ctx.app,
                    ctx.run_id,
                    name,
                    Some(truncated.clone()),
                    ctx.loop_count + 1,
                    ctx.sub_input_tokens,
                    ctx.sub_output_tokens,
                )
                .await;
                let failure = format!(
                    "子代理工具 `{}` 参数解析失败：{}\n原始参数片段：{}\n\n{}",
                    name,
                    err,
                    truncated,
                    err.advice()
                );
                crate::jarvis_warn!("SUBAGENT", "[SUBAGENT] {}", failure);
                let _ = ctx.app.emit(
                    "chat-stream",
                    crate::infra::types::events::ChatStreamEvent {
                        content: format!(
                            "\n>   - 子代理工具 `{}` 参数解析失败\n>   错误: `{}`\n",
                            name, err
                        ),
                        session_id: ctx.session_id.to_string(),
                        loop_count: None,
                        is_sub_agent: Some(true),
                        seq: crate::infra::types::events::next_timeline_seq(),
                    },
                );
                SubAgentMonitor::record_tool_result(
                    ctx.app,
                    ctx.run_id,
                    name,
                    Some(truncate_chars(&failure, 180, "")),
                    ctx.loop_count + 1,
                    ctx.sub_input_tokens,
                    ctx.sub_output_tokens,
                )
                .await;
                immediate_results.push(SubToolTaskResult {
                    index,
                    tool_use_id: id.clone(),
                    name: name.clone(),
                    output: failure,
                    is_error: true,
                });
            }
        }
    }

    // 阶段 2：并行执行（JoinSet + select 监听取消，工具阶段只查硬上限）
    let mut all_results = immediate_results;
    budget_touch(ctx.budget);
    *last_progress = format!(
        "第 {} 轮工具执行开始（{} 个工具）",
        ctx.loop_count + 1,
        spawn_tasks.len()
    );
    if let Some(stop) = check_subagent_budget(
        ctx.app,
        ctx.run_id,
        ctx.budget,
        BudgetPhase::RunningTool,
        last_progress,
        ctx.sub_input_tokens,
        ctx.sub_output_tokens,
    )
    .await
    {
        return ToolBatchOutcome::BudgetExceeded(stop);
    }

    if !spawn_tasks.is_empty() && !cancel_requested(ctx.app, ctx.run_id, ctx.parent_cancel).await {
        let mut set = tokio::task::JoinSet::new();
        // 只对同步 shell 命令登记 abort 句柄：取消时立刻终止进程树，文件写操作等待自然完成
        let mut abortable: Vec<tokio::task::AbortHandle> = Vec::new();
        for task in spawn_tasks {
            let app_clone = ctx.app.clone();
            let sid_clone = ctx.session_id.to_string();
            let agent_tag = format!("subagent:{}", ctx.agent_role);
            let subagent_work_mode = if ctx.read_only { "plan" } else { "edit" }.to_string();
            let is_shell = task.name == "RunCommand";
            let handle = set.spawn(async move {
                let (output, is_error) = handle_tool_call_inner_owned(
                    app_clone,
                    task.name.clone(),
                    task.input.clone(),
                    sid_clone,
                    "SUBAGENT".to_string(),
                    subagent_work_mode,
                    agent_tag,
                )
                .await;
                SubToolTaskResult {
                    index: task.index,
                    tool_use_id: task.tool_use_id,
                    name: task.name,
                    output,
                    is_error,
                }
            });
            if is_shell {
                abortable.push(handle);
            }
        }

        let batch_cancel_token = SubAgentMonitor::cancel_token(ctx.app, ctx.run_id).await;
        let batch_cancel_fallback = CancellationToken::new();
        let batch_cancel = batch_cancel_token
            .as_ref()
            .unwrap_or(&batch_cancel_fallback);
        let mut cancelled = false;
        loop {
            tokio::select! {
                biased;
                _ = wait_cancel(ctx.parent_cancel, batch_cancel), if !cancelled => {
                    cancelled = true;
                    for handle in &abortable {
                        handle.abort();
                    }
                }
                joined = set.join_next() => match joined {
                    Some(Ok(result)) => all_results.push(result),
                    Some(Err(_)) => {}
                    None => break,
                }
            }
        }

        if cancelled {
            return ToolBatchOutcome::Cancelled;
        }
    }

    // 预算进展信号 4/4（终）：工具批次结束，阶段切回等待模型
    budget_touch(ctx.budget);
    *last_progress = format!(
        "第 {} 轮工具执行结束（{} 个结果）",
        ctx.loop_count + 1,
        all_results.len()
    );
    if let Some(stop) = check_subagent_budget(
        ctx.app,
        ctx.run_id,
        ctx.budget,
        BudgetPhase::AwaitingModel,
        last_progress,
        ctx.sub_input_tokens,
        ctx.sub_output_tokens,
    )
    .await
    {
        return ToolBatchOutcome::BudgetExceeded(stop);
    }

    // 阶段 3：排序 + 监控/轨迹落盘 + 组装 ContentBlock::ToolResult
    all_results.sort_by_key(|r| r.index);
    let has_any_result = !all_results.is_empty();
    let all_failed = has_any_result && all_results.iter().all(|r| r.is_error);

    let mut tool_results = Vec::with_capacity(all_results.len());
    for result in all_results {
        if cancel_requested(ctx.app, ctx.run_id, ctx.parent_cancel).await {
            return ToolBatchOutcome::Cancelled;
        }

        let output_summary = truncate_chars(&result.output, 180, "...");
        SubAgentMonitor::record_tool_result(
            ctx.app,
            ctx.run_id,
            &result.name,
            Some(output_summary),
            ctx.loop_count + 1,
            ctx.sub_input_tokens,
            ctx.sub_output_tokens,
        )
        .await;

        let trace_result = serde_json::json!({
            "toolUseId": &result.tool_use_id,
            "tool": &result.name,
            "output": &result.output,
            "isError": result.is_error,
        });
        if let Err(err) = SubAgentMonitor::append_trace_event(
            ctx.app,
            crate::core::orchestration::subagents::SubAgentTraceRecord {
                run_id: ctx.run_id,
                loop_index: ctx.loop_count + 1,
                event_type: "tool_result",
                payload: &trace_result,
                model: Some(ctx.model_id),
                input_tokens: Some(ctx.sub_input_tokens),
                output_tokens: Some(ctx.sub_output_tokens),
            },
        )
        .await
        {
            crate::jarvis_warn!("SUBAGENT", "failed to persist tool trace: {}", err);
        }

        tool_results.push(ContentBlock::ToolResult {
            tool_use_id: result.tool_use_id,
            content: result.output,
            ui_diffs: None,
        });
    }

    ToolBatchOutcome::Completed {
        tool_results,
        all_failed,
        has_any_result,
    }
}
