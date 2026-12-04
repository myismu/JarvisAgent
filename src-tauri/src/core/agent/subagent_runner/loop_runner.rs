//! # subagent_runner/loop_runner.rs — 子代理主循环编排器
//!
//! 承载 `run_subagent()` 顶层编排流程：角色解析、监控注册、系统提示词与上下文装配、
//! 流式请求/重试、工具批处理调度、自动上下文压缩及最终收口汇报。
//!
//! ## Key Exports
//! - `run_subagent()`: 子代理执行引擎主入口
//!
//! ## Dependencies
//! - Internal: `super::{context, guards, tool_batch, types}`, `crate::core::agent::{process_stream, StreamConfig}`, `crate::infra::llm::{api_client, context_budget, request_builder}`
//! - External: `eventsource_stream`, `tauri`, `tokio`

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use eventsource_stream::Eventsource;
use tauri::{Emitter, Manager};
use tokio_util::sync::CancellationToken;

use crate::core::agent::{process_stream, StreamConfig, StreamContext};
use crate::core::orchestration::subagents::{
    SubAgentMonitor, SubAgentPhase, SubAgentStartParams, SubAgentTraceRecord,
};
use crate::core::runtime::{SessionManager, ToolDedupeCacheEntry};
use crate::core::session::memory::{compact_messages, estimate_tokens};
use crate::core::tools::agent_tools::subagent_budget::{
    activity_callback, BudgetPhase, SharedSubagentBudget, SubagentBudget,
};
use crate::core::tools::framework::agent_registry::{normalize_agent_role, AgentRegistry};
use crate::infra::config::config::ConfigState;
use crate::infra::types::models::{Content, ContentBlock, Message};

use super::context::{
    augment_initial_prompt, build_subagent_system_prompt, extract_subagent_context,
    SubagentPromptInput,
};
use super::guards::{
    budget_touch, build_loop_limit_stop_message, cancel_requested, check_subagent_budget,
    record_subagent_turn_usage, wait_cancel, ConsecutiveFailureGuard,
};
use super::tool_batch::{run_subagent_tool_batch, SubagentToolBatchContext, ToolBatchOutcome};
use super::types::{SubagentRunParams, SubagentTurnUsage};

/// 子代理执行引擎：独立 Agent Loop，支持只读/读写模式，返回 `(结果, 输入token, 输出token)`。
///
/// ## 返回的 token 语义
/// 返回的是本次子代理全部轮次的累计输入/输出总量，仅用于监控面板与工具展示链路；
/// 会话账本（`sessions.total_*`）已由每轮的 `record_subagent_turn_usage` 同事务直写，
/// 调用方不得再将返回值当增量二次入账。
pub async fn run_subagent(params: SubagentRunParams) -> (String, u64, u64) {
    let SubagentRunParams {
        app,
        prompt,
        read_only,
        session_id,
        task_id,
        label,
        subagent_type,
        model_override,
        skills,
    } = params;

    let agent_registry = AgentRegistry::global();
    let requested_agent_role = normalize_agent_role(subagent_type.as_deref());
    let agent = agent_registry
        .get(requested_agent_role)
        .unwrap_or_else(|| agent_registry.default_agent());
    let agent_role = agent.agent_role.to_string();
    let max_loops = agent
        .max_turns
        .unwrap_or(crate::infra::types::constants::MAX_AGENT_LOOP_BEFORE_CONFIRM);

    let (parent_run_id, parent_cancel) = if let Some(manager) = app.try_state::<SessionManager>() {
        let ctx = manager.get_or_create(&session_id).await;
        let run_id = ctx.active_run_id.lock().await.clone();
        let cancel = ctx.current_cancel_token();
        (run_id, cancel)
    } else {
        (None, None)
    };

    // 注册子代理运行记录
    let run_id = SubAgentMonitor::start_run(
        &app,
        SubAgentStartParams {
            session_id: &session_id,
            prompt: &prompt,
            read_only,
            task_id,
            label,
            agent_role: agent_role.clone(),
            max_loops,
            parent_run_id,
        },
    )
    .await;

    // 竞态兜底：注册前父级就已取消 → 不再发起任何上游请求
    if parent_cancel
        .as_ref()
        .map(|token| token.is_cancelled())
        .unwrap_or(false)
    {
        println!("[SUBAGENT] 父级已取消，子代理 {} 不再启动", run_id);
        let _ = SubAgentMonitor::cancel_run(&app, &run_id).await;
        SubAgentMonitor::acknowledge_cancelled(&app, &run_id).await;
        return ("子代理已取消。".to_string(), 0, 0);
    }

    let budget: SharedSubagentBudget = Arc::new(Mutex::new(SubagentBudget::from_defaults()));
    let mut last_progress: String;

    let app_cfg = app.state::<ConfigState>().0.lock().await.clone();
    let cfg = app_cfg.active_config();
    if cfg.api_key.is_empty() {
        SubAgentMonitor::fail_run(&app, &run_id, "Missing API key".to_string(), 0, 0).await;
        return ("子代理启动失败：未配置 API Key".to_string(), 0, 0);
    }
    let api_format_enum = cfg.api_format_enum();
    let api_key = cfg.api_key;
    let base_url = cfg.base_url;
    let model_id = model_override
        .filter(|model| !model.trim().is_empty())
        .or_else(|| agent.model.map(|model| model.to_string()))
        .unwrap_or(cfg.main_model);

    let client = crate::infra::llm::api_client::build_streaming_client();
    let ws = crate::core::runtime::effective_workspace(&app, &session_id).await;
    let project_id = crate::core::runtime::effective_project_id(&app, &session_id).await;
    let prompt_lang = crate::core::runtime::effective_prompt_lang(&app, &session_id).await;
    let project_guide = project_id
        .as_deref()
        .and_then(crate::core::session::project_knowledge::read_project_guide);
    let cwd = ws
        .as_ref()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_else(|| "No session workspace is configured".to_string());
    let ws_str = ws.as_ref().map(|p| p.to_string_lossy().to_string());

    let filter = crate::core::tools::tool_filter_for(&app, &session_id).await;
    let (all_skills, project_skill_names) = if skills.as_ref().is_some_and(|s| !s.is_empty()) {
        crate::core::tools::load_skills_for_project(project_id.as_deref())
    } else {
        (Vec::new(), std::collections::HashSet::new())
    };
    let mut activations = if all_skills.is_empty() {
        HashMap::new()
    } else {
        crate::infra::config::app_config::get_all_skill_activations()
    };
    // 项目专属技能默认激活，不受全局技能停用表误伤
    for name in project_skill_names {
        activations.insert(name, true);
    }
    let system_prompt = build_subagent_system_prompt(&SubagentPromptInput {
        prompt_lang,
        cwd: &cwd,
        ws_str: ws_str.as_deref(),
        project_guide: project_guide.as_deref(),
        agent,
        requested_skills: skills.as_deref(),
        all_skills: &all_skills,
        activations: &activations,
        filter: &filter,
    });

    let subagent_context = extract_subagent_context(&app, &session_id, &ws).await;
    let augmented_prompt = augment_initial_prompt(&subagent_context, &prompt);
    let mut messages = vec![Message::User {
        content: Content::Single(augmented_prompt),
    }];

    let mut loop_count = 0;
    let mut failure_guard = ConsecutiveFailureGuard::default();
    let mut final_answer = String::new();
    let mut sub_input_tokens: u64 = 0;
    let mut sub_output_tokens: u64 = 0;
    let mut agent_dedup_state: HashMap<String, ToolDedupeCacheEntry> = HashMap::new();

    let tools = agent_registry.resolve_tools(agent, read_only, &filter);
    if tools.is_empty() {
        let msg = format!(
            "Subagent '{}' has no available tools after permission filtering.",
            agent.agent_role
        );
        SubAgentMonitor::fail_run(&app, &run_id, msg.clone(), 0, 0).await;
        return (msg, 0, 0);
    }

    let fixed_overhead_tokens = {
        let tools_json = serde_json::to_string(&tools).unwrap_or_default();
        crate::infra::llm::token_count::count_text("gpt-4", &system_prompt).tokens
            + crate::infra::llm::token_count::count_text("gpt-4", &tools_json).tokens
    };

    let mode_str = if read_only {
        "只读模式"
    } else {
        "读写模式"
    };
    let _ = app.emit(
        "chat-stream",
        crate::infra::types::events::ChatStreamEvent {
            content: format!(
                "\n> **[启动子代理]** ({}, {}) 任务: `{}`\n",
                agent_role, mode_str, prompt
            ),
            session_id: session_id.clone(),
            loop_count: None,
            is_sub_agent: Some(true),
            seq: crate::infra::types::events::next_timeline_seq(),
        },
    );
    let _ = app.emit(
        "agent-step",
        crate::infra::types::events::AgentStepEvent::SubagentStart {
            task: format!(
                "{} {} - {}",
                agent_role,
                mode_str,
                prompt.chars().take(100).collect::<String>()
            ),
            session_id: session_id.clone(),
            is_sub_agent: true,
        },
    );

    let should_think = {
        let ctx = app
            .state::<SessionManager>()
            .get_or_create(&session_id)
            .await;
        let inherited = *ctx.turn_think.lock().await;
        match inherited {
            Some(value) => value,
            None => {
                let session_mode =
                    crate::core::session::thinking::ThinkingMode(*ctx.thinking_mode.lock().await);
                let caps = crate::infra::llm::registry::query_capabilities(&model_id);
                crate::core::session::thinking::decide(None, session_mode, caps.as_ref()).enabled
            }
        }
    };

    while loop_count < max_loops {
        budget_touch(&budget);
        last_progress = format!("第 {} 轮开始", loop_count + 1);
        if let Some(stop) = check_subagent_budget(
            &app,
            &run_id,
            &budget,
            BudgetPhase::AwaitingModel,
            &last_progress,
            sub_input_tokens,
            sub_output_tokens,
        )
        .await
        {
            return stop;
        }

        if failure_guard.is_tripped() {
            let msg = failure_guard.tripped_message(max_loops);
            SubAgentMonitor::complete_run(
                &app,
                &run_id,
                sub_input_tokens,
                sub_output_tokens,
                Some(msg.clone()),
            )
            .await;
            return (msg, sub_input_tokens, sub_output_tokens);
        }

        if cancel_requested(&app, &run_id, parent_cancel.as_ref()).await {
            SubAgentMonitor::acknowledge_cancelled(&app, &run_id).await;
            return (
                "子代理已取消。".to_string(),
                sub_input_tokens,
                sub_output_tokens,
            );
        }

        SubAgentMonitor::update_phase(
            &app,
            &run_id,
            SubAgentPhase::WaitingModel,
            loop_count + 1,
            sub_input_tokens,
            sub_output_tokens,
        )
        .await;

        let est_before_request = estimate_tokens(&messages) + fixed_overhead_tokens;
        let max_tokens =
            crate::infra::llm::context_budget::resolve_output_budget(&model_id, cfg.max_tokens)
                as i32;

        let (req_json, req_api_format) = crate::infra::llm::request_builder::build_request_body(
            crate::infra::llm::request_builder::LlmRequestInput {
                model_id: model_id.clone(),
                base_url: base_url.clone(),
                api_format: api_format_enum,
                system_prompt: system_prompt.clone(),
                messages: messages.clone(),
                tools: tools.clone(),
                max_tokens,
                should_think,
                thinking_effort: cfg.thinking_effort.clone(),
                temperature: cfg.temperature,
                top_p: cfg.top_p,
                top_k: cfg.top_k,
            },
        );

        println!(
            "[SUB AGENT] loop {} request ({} bytes)",
            loop_count + 1,
            crate::infra::debug_logger::json_serialized_len(&req_json)
        );
        if let Err(err) = SubAgentMonitor::append_trace_event(
            &app,
            SubAgentTraceRecord {
                run_id: &run_id,
                loop_index: loop_count + 1,
                event_type: "request",
                payload: &req_json,
                model: Some(&model_id),
                input_tokens: None,
                output_tokens: None,
            },
        )
        .await
        {
            crate::jarvis_warn!("SUBAGENT", "failed to persist request trace: {}", err);
        }
        crate::infra::debug_logger::debug_logger().log_request(
            &session_id,
            "SUB",
            loop_count + 1,
            &req_json,
        );

        let header_cancel_token = SubAgentMonitor::cancel_token(&app, &run_id).await;
        let header_cancel_fallback = CancellationToken::new();
        let header_cancel = header_cancel_token
            .as_ref()
            .unwrap_or(&header_cancel_fallback);
        let header_timeout = std::time::Duration::from_secs(
            crate::infra::types::constants::API_RESPONSE_HEADER_TIMEOUT_SECS,
        );
        let api_request = crate::infra::llm::api_client::api_call_with_retry_subagent(
            crate::infra::llm::api_client::LlmEndpoint {
                client: &client,
                url: &base_url,
                api_key: &api_key,
                api_format: req_api_format,
            },
            &req_json,
            crate::infra::llm::api_client::MAX_API_RETRIES,
        );
        let response_res = tokio::select! {
            biased;
            _ = wait_cancel(parent_cancel.as_ref(), header_cancel) => {
                SubAgentMonitor::acknowledge_cancelled(&app, &run_id).await;
                return (
                    "子代理已取消。".to_string(),
                    sub_input_tokens,
                    sub_output_tokens,
                );
            }
            timed = tokio::time::timeout(header_timeout, api_request) => {
                match timed {
                    Ok(res) => res,
                    Err(_) => {
                        let msg = format!(
                            "Subagent request timed out: no response headers within {}s",
                            crate::infra::types::constants::API_RESPONSE_HEADER_TIMEOUT_SECS
                        );
                        SubAgentMonitor::fail_run(
                            &app,
                            &run_id,
                            msg.clone(),
                            sub_input_tokens,
                            sub_output_tokens,
                        )
                        .await;
                        return (
                            format!("子代理请求失败: {}", msg),
                            sub_input_tokens,
                            sub_output_tokens,
                        );
                    }
                }
            }
        };

        if cancel_requested(&app, &run_id, parent_cancel.as_ref()).await {
            SubAgentMonitor::acknowledge_cancelled(&app, &run_id).await;
            return (
                "子代理已取消。".to_string(),
                sub_input_tokens,
                sub_output_tokens,
            );
        }

        let response = match response_res {
            Ok(r) => r,
            Err(e) => {
                SubAgentMonitor::fail_run(
                    &app,
                    &run_id,
                    format!("Subagent request failed: {}", e),
                    sub_input_tokens,
                    sub_output_tokens,
                )
                .await;
                return (
                    format!("子代理请求失败: {}", e),
                    sub_input_tokens,
                    sub_output_tokens,
                );
            }
        };

        SubAgentMonitor::update_phase(
            &app,
            &run_id,
            SubAgentPhase::Streaming,
            loop_count + 1,
            sub_input_tokens,
            sub_output_tokens,
        )
        .await;

        budget_touch(&budget);
        last_progress = format!("第 {} 轮已收到响应头", loop_count + 1);
        if let Some(stop) = check_subagent_budget(
            &app,
            &run_id,
            &budget,
            BudgetPhase::AwaitingModel,
            &last_progress,
            sub_input_tokens,
            sub_output_tokens,
        )
        .await
        {
            return stop;
        }

        let mut stream = response.bytes_stream().eventsource();
        let sub_cancel_token = SubAgentMonitor::cancel_token(&app, &run_id).await;
        let default_cancel = CancellationToken::new();
        let cancel_ref = sub_cancel_token.as_ref().unwrap_or(&default_cancel);

        let stream_result = process_stream(
            &mut stream,
            req_api_format,
            StreamContext {
                app: &app,
                sid: &session_id,
                run_id: &run_id,
                loop_count: loop_count + 1,
                cancel_token: cancel_ref,
            },
            StreamConfig {
                is_subagent: true,
                cache_usage_style: crate::infra::llm::registry::cache_usage_style_for(&model_id),
                on_frame: Some(activity_callback(budget.clone())),
                model_id: Some(model_id.clone()),
                crash_protection: false,
            },
        )
        .await;

        budget_touch(&budget);
        last_progress = format!("第 {} 轮流式响应结束", loop_count + 1);

        // 请求级入账 + 立即累加总用量：确保流中取消时返回的总量也包含前面所有轮次与本轮已消耗 token
        record_subagent_turn_usage(
            &app,
            SubagentTurnUsage {
                session_id: &session_id,
                run_id: &run_id,
                loop_count,
                model_id: &model_id,
                agent_role: &agent_role,
                task_id,
                result: &stream_result,
            },
        );
        let request_input_tokens = stream_result.input_tokens;
        sub_input_tokens += stream_result.input_tokens;
        sub_output_tokens += stream_result.output_tokens;

        if cancel_requested(&app, &run_id, parent_cancel.as_ref()).await {
            SubAgentMonitor::acknowledge_cancelled(&app, &run_id).await;
            return (
                "子代理已取消。".to_string(),
                sub_input_tokens,
                sub_output_tokens,
            );
        }

        if !stream_result.thinking.is_empty() {
            SubAgentMonitor::update_phase(
                &app,
                &run_id,
                SubAgentPhase::Thinking,
                loop_count + 1,
                sub_input_tokens,
                sub_output_tokens,
            )
            .await;
        }

        if let Some(stop) = check_subagent_budget(
            &app,
            &run_id,
            &budget,
            BudgetPhase::AwaitingModel,
            &last_progress,
            sub_input_tokens,
            sub_output_tokens,
        )
        .await
        {
            return stop;
        }

        let mut current_blocks = stream_result.blocks;
        let tool_input_buffers = stream_result.tool_input_buffers;
        let current_text_this_turn = stream_result.text;
        let current_thinking_this_turn = stream_result.thinking;

        let response_payload = serde_json::json!({
            "blocks": &current_blocks,
            "text": &current_text_this_turn,
            "thinking": &current_thinking_this_turn,
            "stopReason": &stream_result.stop_reason,
        });
        if let Err(err) = SubAgentMonitor::append_trace_event(
            &app,
            SubAgentTraceRecord {
                run_id: &run_id,
                loop_index: loop_count + 1,
                event_type: "response",
                payload: &response_payload,
                model: Some(&model_id),
                input_tokens: Some(stream_result.input_tokens),
                output_tokens: Some(stream_result.output_tokens),
            },
        )
        .await
        {
            crate::jarvis_warn!("SUBAGENT", "failed to persist response trace: {}", err);
        }

        let tool_calls: Vec<(String, String)> = tool_input_buffers
            .iter()
            .filter_map(|(idx, buf)| {
                if let Some(ContentBlock::ToolUse { name, .. }) = current_blocks.get(*idx) {
                    Some((name.clone(), buf.clone()))
                } else {
                    None
                }
            })
            .collect();
        crate::infra::debug_logger::debug_logger().log_thoughts(
            crate::infra::debug_logger::DebugThoughtsLog {
                session_id: &session_id,
                agent_type: "SUB",
                loop_count: loop_count + 1,
                thinking: &current_thinking_this_turn,
                response_text: &current_text_this_turn,
                tool_calls: &tool_calls,
                input_tokens: sub_input_tokens,
                output_tokens: sub_output_tokens,
            },
        );

        let batch_ctx = SubagentToolBatchContext {
            app: &app,
            session_id: &session_id,
            run_id: &run_id,
            agent_role: &agent_role,
            model_id: &model_id,
            read_only,
            loop_count,
            parent_cancel: parent_cancel.as_ref(),
            budget: &budget,
            sub_input_tokens,
            sub_output_tokens,
        };
        let tool_results = match run_subagent_tool_batch(
            &batch_ctx,
            &mut current_blocks,
            tool_input_buffers,
            &mut agent_dedup_state,
            &mut last_progress,
        )
        .await
        {
            ToolBatchOutcome::Cancelled => {
                SubAgentMonitor::acknowledge_cancelled(&app, &run_id).await;
                return (
                    "子代理已取消。".to_string(),
                    sub_input_tokens,
                    sub_output_tokens,
                );
            }
            ToolBatchOutcome::BudgetExceeded(stop) => return stop,
            ToolBatchOutcome::Completed {
                tool_results,
                all_failed,
                has_any_result,
            } => {
                // 用单轮全败摘要推进空转保护状态机（避免直接暴露原始结果切片）
                let probe_results = if has_any_result {
                    vec![super::types::SubToolTaskResult {
                        index: 0,
                        tool_use_id: String::new(),
                        name: String::new(),
                        output: String::new(),
                        is_error: all_failed,
                    }]
                } else {
                    Vec::new()
                };
                failure_guard.record_turn(&probe_results);
                tool_results
            }
        };

        messages.push(Message::Assistant {
            content: Content::Multiple(current_blocks),
        });

        if tool_results.is_empty() {
            final_answer = current_text_this_turn;
            break;
        } else {
            messages.push(Message::User {
                content: Content::Multiple(tool_results),
            });
            let window = crate::infra::llm::context_budget::resolve_context_window(&model_id, None);
            let output_budget =
                crate::infra::llm::context_budget::resolve_output_budget(&model_id, cfg.max_tokens);
            let trigger =
                crate::infra::llm::context_budget::compact_trigger_tokens(window, output_budget);
            let est_now = estimate_tokens(&messages) + fixed_overhead_tokens;
            let context_tokens = crate::infra::llm::context_budget::calibrated_context_tokens(
                Some(request_input_tokens),
                Some(est_before_request),
                est_now,
            );
            if crate::infra::llm::context_budget::should_compact(context_tokens, trigger) {
                println!(
                    "[SUBAGENT] 上下文占用 {} > {}% 可用窗口（窗口 {} − 输出预算 {} = {}, 本地估算 {}, 本轮实测 {}），触发自动压缩",
                    context_tokens,
                    crate::infra::llm::context_budget::COMPACT_TRIGGER_PERCENT,
                    window,
                    output_budget,
                    window.saturating_sub(output_budget),
                    est_now,
                    request_input_tokens
                );
                let mut temp_memory = crate::infra::types::models::SessionMemory {
                    messages: std::mem::take(&mut messages),
                    ..Default::default()
                };
                temp_memory.sources = temp_memory
                    .messages
                    .iter()
                    .map(|_| crate::infra::types::models::MessageSource::Chat)
                    .collect();
                let compact_cancel_token = SubAgentMonitor::cancel_token(&app, &run_id).await;
                let compact_cancel_fallback = CancellationToken::new();
                let compact_cancel = compact_cancel_token
                    .as_ref()
                    .unwrap_or(&compact_cancel_fallback);
                let cancelled_during_compact = tokio::select! {
                    biased;
                    _ = wait_cancel(parent_cancel.as_ref(), compact_cancel) => true,
                    _ = compact_messages(
                        &mut temp_memory,
                        &client,
                        &api_key,
                        &base_url,
                        &cfg.utility_model,
                        api_format_enum,
                    ) => false,
                };
                if cancelled_during_compact {
                    SubAgentMonitor::acknowledge_cancelled(&app, &run_id).await;
                    return (
                        "子代理已取消。".to_string(),
                        sub_input_tokens,
                        sub_output_tokens,
                    );
                }
                messages = temp_memory.messages;
            }
        }

        if let Some(stop) = check_subagent_budget(
            &app,
            &run_id,
            &budget,
            BudgetPhase::AwaitingModel,
            &last_progress,
            sub_input_tokens,
            sub_output_tokens,
        )
        .await
        {
            return stop;
        }

        loop_count += 1;
    }

    let _ = app.emit(
        "chat-stream",
        crate::infra::types::events::ChatStreamEvent {
            content: "\n> **[子代理执行完毕]**\n".to_string(),
            session_id: session_id.clone(),
            loop_count: None,
            is_sub_agent: Some(true),
            seq: crate::infra::types::events::next_timeline_seq(),
        },
    );
    let _ = app.emit(
        "agent-step",
        crate::infra::types::events::AgentStepEvent::SubagentEnd {
            session_id: session_id.clone(),
            is_sub_agent: true,
        },
    );

    if loop_count >= max_loops {
        let (stop_message, has_partial) = build_loop_limit_stop_message(&messages, max_loops);
        if final_answer.is_empty() && !has_partial {
            SubAgentMonitor::fail_run(
                &app,
                &run_id,
                "Subagent reached loop limit with no results".to_string(),
                sub_input_tokens,
                sub_output_tokens,
            )
            .await;
        } else {
            SubAgentMonitor::complete_run(
                &app,
                &run_id,
                sub_input_tokens,
                sub_output_tokens,
                Some(stop_message.clone()),
            )
            .await;
        }
        (stop_message, sub_input_tokens, sub_output_tokens)
    } else {
        SubAgentMonitor::complete_run(
            &app,
            &run_id,
            sub_input_tokens,
            sub_output_tokens,
            Some(final_answer.clone()),
        )
        .await;
        (final_answer, sub_input_tokens, sub_output_tokens)
    }
}
