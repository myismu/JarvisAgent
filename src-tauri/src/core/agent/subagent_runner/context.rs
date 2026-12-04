//! # subagent_runner/context.rs — 子代理上下文继承、工具摘要与系统提示词拼装
//!
//! 承载与运行时解耦的规则提取逻辑：工具入参/结果摘要、主 Agent 关键操作与结论提取、
//! 系统提示词与已激活技能按权限闸门注入，以及完整继承上下文组装。
//!
//! ## Key Exports
//! - `summarize_tool_input()` / `summarize_tool_result()`: 工具调用与结果规则摘要
//! - `is_dedup_target()`: 判断工具是否纳入去重保护
//! - `build_subagent_system_prompt()`: 拼装子代理角色指令与可用技能提示
//! - `extract_subagent_context()`: 提取项目树、主 Agent 历史摘要、结论与后台任务状态

use std::collections::HashMap;
use std::path::PathBuf;
use tauri::Manager;

use crate::core::agent::prompts::{get_subagent_system_prompt_for, PromptLang};
use crate::core::runtime::SessionManager;
use crate::core::tools::file_tools::generate_repo_map;
use crate::core::tools::framework::agent_registry::AgentDefinition;
use crate::core::tools::framework::registry::ToolFilter;
use crate::infra::types::models::{Content, ContentBlock, Message, Skill};

use super::types::truncate_chars;

/// 提取工具调用的关键输入摘要（规则提取，不调用 LLM）。
pub(super) fn summarize_tool_input(name: &str, input: &serde_json::Value) -> String {
    match name {
        "ReadFile" | "ReadFileSkeleton" | "WriteFile" | "EditFile" | "ApplyPatch" => {
            let path = input["path"].as_str().unwrap_or("?");
            if let Some(start) = input["start_line"].as_u64() {
                if let Some(end) = input["end_line"].as_u64() {
                    format!("{} (L{}-{})", path, start, end)
                } else {
                    format!("{} (从 L{} 起)", path, start)
                }
            } else {
                path.to_string()
            }
        }
        "FindFiles" => input["pattern"].as_str().unwrap_or("?").to_string(),
        "SearchRepo" => {
            let query = input["query"].as_str().unwrap_or("?");
            format!("\"{}\"", query)
        }
        "SymbolSearch" => {
            let sym = input["symbol"].as_str().unwrap_or("?");
            let op = input["operation"].as_str().unwrap_or("?");
            format!("{} {}", op, sym)
        }
        "RunCommand" => {
            let cmd = input["command"].as_str().unwrap_or("?");
            truncate_chars(cmd, 80, "...")
        }
        "ListDirectory" => input["path"].as_str().unwrap_or(".").to_string(),
        "LoadSkill" => input["name"].as_str().unwrap_or("?").to_string(),
        _ => {
            let raw = input.to_string();
            truncate_chars(&raw, 60, "...")
        }
    }
}

/// 提取工具调用结果的摘要（规则提取，不调用 LLM）。
pub(super) fn summarize_tool_result(name: &str, content: &str) -> String {
    match name {
        "ReadFile" | "ReadFileSkeleton" => {
            if let Some(line) = content.lines().find(|l| l.contains("Total:")) {
                line.to_string()
            } else {
                let line_count = content.lines().count();
                if line_count > 5 {
                    format!("{} 行内容", line_count)
                } else {
                    String::new()
                }
            }
        }
        "FindFiles" => {
            if content.contains("No files found") {
                "无匹配".to_string()
            } else {
                let count = content.lines().count();
                if count > 0 {
                    format!("{} 个文件", count)
                } else {
                    String::new()
                }
            }
        }
        "RunCommand" => {
            if content.contains("[exit code: 0") {
                let preview: String = content
                    .lines()
                    .filter(|l| !l.starts_with("[exit code"))
                    .take(3)
                    .collect::<Vec<_>>()
                    .join(" ");
                let truncated = truncate_chars(&preview, 80, "");
                if truncated.is_empty() {
                    "成功".to_string()
                } else {
                    truncated
                }
            } else if content.contains("[exit code:") {
                let err_preview: String = content
                    .lines()
                    .filter(|l| !l.starts_with("[exit code"))
                    .take(2)
                    .collect::<Vec<_>>()
                    .join(" ");
                let truncated = truncate_chars(&err_preview, 80, "");
                format!("失败: {}", truncated)
            } else {
                String::new()
            }
        }
        "WriteFile" | "EditFile" => {
            if content.contains("成功创建")
                || content.contains("成功编辑")
                || content.contains("成功写入")
            {
                "成功".to_string()
            } else if content.contains("失败") || content.contains("编辑失败") {
                let line = content.lines().next().unwrap_or("失败");
                truncate_chars(line, 80, "")
            } else {
                String::new()
            }
        }
        "ListDirectory" => {
            let items: Vec<&str> = content
                .lines()
                .filter(|l| l.starts_with("[FILE]") || l.starts_with("[DIR]"))
                .take(5)
                .collect();
            if items.is_empty() {
                "空目录".to_string()
            } else {
                let names: Vec<&str> = items
                    .iter()
                    .map(|l| l.trim_start_matches("[FILE] ").trim_start_matches("[DIR] "))
                    .collect();
                names.join(", ")
            }
        }
        _ => String::new(),
    }
}

/// 判断工具是否需要去重（与主 Agent 去重目标一致，大小写不敏感，与 dedup_key 的 lowercase 逻辑对齐）。
pub(super) fn is_dedup_target(name: &str) -> bool {
    const DEDUP_TARGETS: [&str; 4] = [
        "LoadSkill",
        "CompactConversation",
        "ConsolidateMemory",
        "RunSubagent",
    ];
    DEDUP_TARGETS
        .iter()
        .any(|target| name.eq_ignore_ascii_case(target))
}

/// 在继承上下文中应跳过的父代理控制类工具（不把委派/压缩/待办操作当成业务动作喂给子代理）。
fn should_skip_in_inherited_context(name: &str) -> bool {
    matches!(
        name,
        // ExecuteTool 一并跳过：RunSubagent 已是按需工具，父代理的委派现在以
        // ExecuteTool(name="RunSubagent") 的形式出现，避免把委派自身喂回子代理上下文。
        "ExecuteTool"
            | "DiscoverTools"
            | "RunSubagent"
            | "RunSubagentsSequentially"
            | "CompactConversation"
            | "ConsolidateMemory"
            | "UpdateTodos"
    )
}

/// 纯函数：从主 Agent 消息历史中配对提取「工具调用 -> 工具结果」摘要（最多 `max_entries` 条）。
pub(super) fn extract_tool_entries_from_messages(
    msgs: &[Message],
    max_entries: usize,
) -> Vec<String> {
    let mut tool_entries: Vec<String> = Vec::new();
    for window in msgs.windows(2) {
        if let (
            Message::Assistant {
                content: Content::Multiple(assistant_blocks),
            },
            Message::User {
                content: Content::Multiple(user_blocks),
            },
        ) = (&window[0], &window[1])
        {
            for block in assistant_blocks {
                if let ContentBlock::ToolUse {
                    name, input, id, ..
                } = block
                {
                    if should_skip_in_inherited_context(name) {
                        continue;
                    }
                    let call_info = summarize_tool_input(name, input);
                    let result_info = user_blocks
                        .iter()
                        .find_map(|b| {
                            if let ContentBlock::ToolResult {
                                tool_use_id,
                                content,
                                ..
                            } = b
                            {
                                if tool_use_id == id {
                                    Some(summarize_tool_result(name, content))
                                } else {
                                    None
                                }
                            } else {
                                None
                            }
                        })
                        .unwrap_or_default();

                    let entry = if result_info.is_empty() {
                        format!("- {}: {}", name, call_info)
                    } else {
                        format!("- {}: {} → {}", name, call_info, result_info)
                    };
                    tool_entries.push(entry);
                    if tool_entries.len() >= max_entries {
                        return tool_entries;
                    }
                }
            }
        }
    }
    tool_entries
}

/// 纯函数：提取主 Agent 最近一条非工具 Assistant 消息的文本结论（最多 `max_chars` 字符）。
pub(super) fn extract_latest_assistant_conclusion(
    msgs: &[Message],
    max_chars: usize,
) -> Option<String> {
    for msg in msgs.iter().rev() {
        if let Message::Assistant {
            content: Content::Multiple(blocks),
        } = msg
        {
            let has_tool = blocks
                .iter()
                .any(|b| matches!(b, ContentBlock::ToolUse { .. }));
            if !has_tool {
                let text: String = blocks
                    .iter()
                    .filter_map(|b| {
                        if let ContentBlock::Text { text } = b {
                            Some(text.as_str())
                        } else {
                            None
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(" ");
                if !text.trim().is_empty() {
                    return Some(truncate_chars(&text, max_chars, ""));
                }
                return None;
            }
        }
    }
    None
}

/// 子代理系统提示词拼装入参（将多组上下文收纳为命名字段，避免长位置参数列表误传）。
pub(super) struct SubagentPromptInput<'a> {
    pub prompt_lang: PromptLang,
    pub cwd: &'a str,
    pub ws_str: Option<&'a str>,
    pub project_guide: Option<&'a str>,
    pub agent: &'a AgentDefinition,
    pub requested_skills: Option<&'a [String]>,
    pub all_skills: &'a [Skill],
    pub activations: &'a HashMap<String, bool>,
    pub filter: &'a ToolFilter,
}

/// 纯函数：拼装子代理系统提示词（基础指令 + 角色边界 + 按用户开关过滤后的可用技能清单）。
///
/// 只有同时满足「技能已激活」且「`LoadSkill` 工具未被用户关闭」时才注入 `[Available skills]`，
/// 杜绝"提示词看得见、工具调不动"的死指引。
pub(super) fn build_subagent_system_prompt(input: &SubagentPromptInput<'_>) -> String {
    let mut system_prompt = get_subagent_system_prompt_for(
        input.prompt_lang,
        input.cwd,
        input.ws_str,
        input.project_guide,
    );
    system_prompt.push_str(&format!(
        "\n\n[Subagent type]\n- type: {}\n- when to use: {}\n\n[Role instructions]\n{}\n\n[Tool boundary]\nOnly use the tools provided in this run. Do not attempt to call parent-control tools such as RunSubagent, RunSubagentsSequentially, UpdateTodos, CompactConversation, or ConsolidateMemory.",
        input.agent.agent_role, input.agent.when_to_use, input.agent.system_prompt
    ));

    if let Some(skill_names) = input.requested_skills {
        if !skill_names.is_empty() && input.filter.is_enabled("LoadSkill") {
            let matched: Vec<&Skill> = input
                .all_skills
                .iter()
                .filter(|s| skill_names.iter().any(|name| name == &s.name))
                .filter(|s| input.activations.get(&s.name).copied().unwrap_or(true))
                .collect();
            if !matched.is_empty() {
                system_prompt
                    .push_str("\n\n[Available skills]\nUse LoadSkill tool to load full content.\n");
                for skill in &matched {
                    system_prompt.push_str(&format!("  - {}: {}\n", skill.name, skill.description));
                }
            }
        }
    }

    system_prompt
}

/// 将继承上下文与委派任务拼合为子代理初始用户消息。
pub(super) fn augment_initial_prompt(subagent_context: &str, prompt: &str) -> String {
    if subagent_context.is_empty() {
        prompt.to_string()
    } else {
        format!("{}\n【委派任务】\n{}", subagent_context, prompt)
    }
}

/// 提取主 Agent 上下文供子 Agent 继承（规则提取，不调用 LLM）。
pub(super) async fn extract_subagent_context(
    app: &tauri::AppHandle,
    session_id: &str,
    ws: &Option<PathBuf>,
) -> String {
    let mut ctx = String::new();

    // 1. Repo Map（项目文件树，深度 3）
    let repo_dir = ws
        .clone()
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
    let repo_map = generate_repo_map(&repo_dir, "", 0, 3);
    if !repo_map.trim().is_empty() {
        ctx.push_str("【项目结构（主Agent已探索）】\n```\n");
        ctx.push_str(&repo_map);
        ctx.push_str("```\n\n");
    }

    // 2. 主 Agent 工具调用 + 结果摘要 & 最近分析结论
    if let Some(manager) = app.try_state::<SessionManager>() {
        let session_ctx = manager.get_or_create(session_id).await;
        let memory = session_ctx.memory.lock().await;

        let tool_entries = extract_tool_entries_from_messages(&memory.messages, 10);
        if !tool_entries.is_empty() {
            ctx.push_str("【主Agent已执行的关键操作（无需重复）】\n");
            for entry in &tool_entries {
                ctx.push_str(entry);
                ctx.push('\n');
            }
            ctx.push('\n');
        }

        if let Some(conclusion) = extract_latest_assistant_conclusion(&memory.messages, 300) {
            ctx.push_str(&format!("【主Agent的分析结论】\n{}\n\n", conclusion));
        }
    }

    // 3. 当前会话的后台任务状态（避免子 Agent 重复启动已运行的服务）
    if let Some(bg_state) = app.try_state::<crate::infra::background::BackgroundState>() {
        let bg = bg_state.0.lock().await;
        let session_tasks: Vec<_> = bg
            .tasks
            .iter()
            .filter(|(_, t)| t.session_id.as_deref() == Some(session_id))
            .collect();
        if !session_tasks.is_empty() {
            ctx.push_str("【会话中已在运行的后台任务（绝对不要重复启动！）】\n");
            for (_, task) in &session_tasks {
                let port_info = task.port.map(|p| format!(" :{}", p)).unwrap_or_default();
                ctx.push_str(&format!(
                    "- [{}] {} {}{}\n",
                    task.status,
                    task.command,
                    task.task_type.as_deref().unwrap_or("unknown"),
                    port_info
                ));
            }
            ctx.push_str("如果上述任务已覆盖你要执行的命令，跳过它，不要重复启动。\n\n");
        }
    }

    ctx
}
