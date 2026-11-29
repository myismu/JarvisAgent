//! # subagent_runner/guards.rs — 子代理预算、空转、取消、用量记账与上限收口守卫
//!
//! 将子代理主循环中的防护逻辑与收尾摘要抽离为可单测的小型组件：
//! - `ConsecutiveFailureGuard`: 连续全败空转检测状态机
//! - `extract_partial_tool_results()` / `build_loop_limit_stop_message()`: 轮次达上限时的部分成果汇总
//! - `format_budget_timeout_message()` / `budget_touch()` / `check_subagent_budget()`: 双轨超时预算守卫
//! - `cancel_requested()` / `wait_cancel()`: 父级与子代理双取消令牌协同
//! - `record_subagent_turn_usage()`: 请求级 token 明细与累计同事务入账

use tokio_util::sync::CancellationToken;

use crate::core::orchestration::subagents::SubAgentMonitor;
use crate::core::session::usage::record_request_usage;
use crate::core::session::{RequestUsageRecord, UsageSource};
use crate::core::tools::agent_tools::subagent_budget::{
    BudgetPhase, BudgetVerdict, SharedSubagentBudget,
};
use crate::infra::types::models::{Content, ContentBlock, Message};

use super::types::{
    truncate_chars, SubToolTaskResult, SubagentTurnUsage, MAX_CONSECUTIVE_FAILED_LOOPS,
};

/// 连续全败空转检测状态机。
///
/// 规则：
/// - 某轮存在工具调用且全部失败（含去重拦截/参数解析失败）→ 计数 +1；
/// - 只要有一个工具成功，或本轮没有工具调用 → 计数清零；
/// - 达到 `max_consecutive`（默认 3）→ 判定结构性受阻，要求提前停止并禁止父代理重复委派。
#[derive(Debug, Clone)]
pub(super) struct ConsecutiveFailureGuard {
    consecutive_failed_loops: u32,
    max_consecutive: u32,
}

impl Default for ConsecutiveFailureGuard {
    fn default() -> Self {
        Self::new(MAX_CONSECUTIVE_FAILED_LOOPS)
    }
}

impl ConsecutiveFailureGuard {
    pub(super) fn new(max_consecutive: u32) -> Self {
        Self {
            consecutive_failed_loops: 0,
            max_consecutive,
        }
    }

    /// 根据本轮工具结果推进状态机。
    pub(super) fn record_turn(&mut self, results: &[SubToolTaskResult]) {
        if !results.is_empty() && results.iter().all(|r| r.is_error) {
            self.consecutive_failed_loops += 1;
        } else {
            self.consecutive_failed_loops = 0;
        }
    }

    pub(super) fn is_tripped(&self) -> bool {
        self.consecutive_failed_loops >= self.max_consecutive
    }

    pub(super) fn tripped_message(&self, max_loops: usize) -> String {
        format!(
            "子代理连续 {} 轮工具调用全部失败，判定为结构性受阻，已提前停止（未耗满 {} 轮上限）。\
             失败原文见上方各轮的工具结果。请换方案，或如实告知用户受阻点；**不要重复委派同一任务**。",
            self.consecutive_failed_loops, max_loops
        )
    }
}

/// 取消检查：父级本轮令牌与子代理自身令牌任一取消，即视为取消。
pub(super) async fn cancel_requested(
    app: &tauri::AppHandle,
    run_id: &str,
    parent: Option<&CancellationToken>,
) -> bool {
    if let Some(token) = parent {
        if token.is_cancelled() {
            return true;
        }
    }
    SubAgentMonitor::is_cancelled(app, run_id).await
}

/// 等待任一取消信号（父级 / 子代理自身），供 `tokio::select!` 的取消分支使用。
pub(super) async fn wait_cancel(parent: Option<&CancellationToken>, own: &CancellationToken) {
    match parent {
        Some(parent) => {
            tokio::select! {
                _ = parent.cancelled() => {}
                _ = own.cancelled() => {}
            }
        }
        None => own.cancelled().await,
    }
}

/// 把子 Agent **单次请求**的用量写入明细与会话累计（`source = subagent`）。
///
/// 写失败只记日志、不中断子 Agent：账本问题不应把正在跑的任务打断。
pub(super) fn record_subagent_turn_usage(app: &tauri::AppHandle, usage: SubagentTurnUsage<'_>) {
    if usage.result.input_tokens == 0 && usage.result.output_tokens == 0 {
        return;
    }

    let mut record = RequestUsageRecord::new(usage.session_id.to_string(), UsageSource::Subagent)
        .run(
            usage.run_id.to_string(),
            Some((usage.loop_count + 1) as u32),
        )
        .agent_role(usage.agent_role.to_string())
        .model_id(usage.model_id.to_string())
        .tokens(usage.result.input_tokens, usage.result.output_tokens)
        .cache(
            usage.result.cache_hit_tokens,
            usage.result.cache_miss_tokens,
            usage.result.cache_source,
        );
    if let Some(id) = usage.task_id {
        record = record.task_id(id.to_string());
    }

    if let Err(err) = record_request_usage(app, record) {
        crate::jarvis_warn!("SUBAGENT", "failed to record request usage: {}", err);
    }
}

/// 记录一次「有进展」：推进预算的 idle 锚点（非 async，锁绝不跨 await）。
pub(super) fn budget_touch(budget: &SharedSubagentBudget) {
    let mut guard = budget.lock().expect("子代理预算锁中毒：超时判据已不可信");
    guard.touch();
}

/// 纯函数：将预算裁决格式化为面向调用方与监控面板的超时说明（未超时返回 `None`）。
pub(super) fn format_budget_timeout_message(
    verdict: BudgetVerdict,
    last_progress: &str,
) -> Option<String> {
    match verdict {
        BudgetVerdict::Running => None,
        BudgetVerdict::IdleTimeout { idle_secs } => Some(format!(
            "【子代理超时】连续 {} 秒无进展（最后进展：{}）",
            idle_secs, last_progress
        )),
        BudgetVerdict::HardTimeout { elapsed_secs } => Some(format!(
            "【子代理超时】已运行 {} 秒，达到硬上限",
            elapsed_secs
        )),
    }
}

/// 按指定阶段检查预算；命中终止判据时写入监控失败态并返回可直接 `return` 的结果。
pub(super) async fn check_subagent_budget(
    app: &tauri::AppHandle,
    run_id: &str,
    budget: &SharedSubagentBudget,
    phase: BudgetPhase,
    last_progress: &str,
    sub_input_tokens: u64,
    sub_output_tokens: u64,
) -> Option<(String, u64, u64)> {
    let verdict = {
        let guard = budget.lock().expect("子代理预算锁中毒：超时判据已不可信");
        guard.verdict_in_phase(phase)
    };

    let msg = format_budget_timeout_message(verdict, last_progress)?;
    SubAgentMonitor::fail_run(
        app,
        run_id,
        msg.clone(),
        sub_input_tokens,
        sub_output_tokens,
    )
    .await;
    Some((msg, sub_input_tokens, sub_output_tokens))
}

/// 纯函数：从消息尾部收集最近 `limit` 轮工具输出结果（恢复为时间正序）。
pub(super) fn extract_partial_tool_results(messages: &[Message], limit: usize) -> Vec<String> {
    let mut partial_results: Vec<String> = messages
        .iter()
        .rev()
        .filter_map(|msg| {
            if let Message::User {
                content: Content::Multiple(blocks),
            } = msg
            {
                let summaries: Vec<&str> = blocks
                    .iter()
                    .filter_map(|block| {
                        if let ContentBlock::ToolResult { content, .. } = block {
                            Some(content.as_str())
                        } else {
                            None
                        }
                    })
                    .collect();
                if summaries.is_empty() {
                    None
                } else {
                    Some(summaries.join("\n"))
                }
            } else {
                None
            }
        })
        .take(limit)
        .collect();
    partial_results.reverse();
    partial_results
}

/// 纯函数：拼装子代理达到轮次上限时的收口说明及最近部分成果。
///
/// 返回 `(stop_message, has_partial_results)`，调用方据此决定标记完成还是无成果失败。
pub(super) fn build_loop_limit_stop_message(
    messages: &[Message],
    max_loops: usize,
) -> (String, bool) {
    let partial_results = extract_partial_tool_results(messages, 5);
    let has_partial = !partial_results.is_empty();
    let partial_summary = if has_partial {
        let joined: String = partial_results
            .iter()
            .map(|r| truncate_chars(r, 200, "..."))
            .collect::<Vec<_>>()
            .join("\n---\n");
        format!("\n\n【部分成果（{}轮已达上限）】\n{}", max_loops, joined)
    } else {
        String::new()
    };

    let stop_message = format!(
        "子代理执行达到 {} 轮上限，已停止。{}",
        max_loops, partial_summary
    );
    (stop_message, has_partial)
}
