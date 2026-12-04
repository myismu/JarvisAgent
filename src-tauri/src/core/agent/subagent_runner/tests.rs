//! # subagent_runner/tests.rs — 子代理执行引擎单元测试
//!
//! 覆盖子代理执行引擎的核心不变量：
//! - UTF-8 多字节安全截断（杜绝按字节长度误判引发的伪省略号）
//! - 工具入参/结果规则摘要与主 Agent 继承上下文过滤（跳过父级控制类工具）
//! - 系统提示词按技能激活状态与 `LoadSkill` 工具开关双重门控注入
//! - 工具去重计数与大小写无关匹配
//! - 连续全败空转保护状态机（单次成功即清零、连败达阈值即触发）
//! - 轮次上限部分成果提取与超时预算文案区分
//! - 父级 / 自身双取消令牌唤醒

use serde_json::json;
use std::collections::HashMap;
use tokio_util::sync::CancellationToken;

use crate::core::runtime::ToolDedupeCacheEntry;
use crate::core::tools::agent_tools::subagent_budget::BudgetVerdict;
use crate::core::tools::framework::agent_registry::AgentRegistry;
use crate::core::tools::framework::registry::ToolFilter;
use crate::infra::types::models::{Content, ContentBlock, Message, Skill};

use super::context::{
    augment_initial_prompt, build_subagent_system_prompt, extract_latest_assistant_conclusion,
    extract_tool_entries_from_messages, is_dedup_target, summarize_tool_input,
    summarize_tool_result, SubagentPromptInput,
};
use super::guards::{
    build_loop_limit_stop_message, extract_partial_tool_results, format_budget_timeout_message,
    wait_cancel, ConsecutiveFailureGuard,
};
use super::tool_batch::check_and_record_dedup;
use super::types::{truncate_chars, SubToolTaskResult};

fn sample_result(is_error: bool) -> SubToolTaskResult {
    SubToolTaskResult {
        index: 0,
        tool_use_id: "tu_1".to_string(),
        name: "RunCommand".to_string(),
        output: if is_error { "err" } else { "ok" }.to_string(),
        is_error,
    }
}

#[test]
fn truncate_chars_respects_unicode_char_count() {
    // 10 个中文字符占 30 字节，但字符数未超过 10，绝不应附加省略号
    let zh = "十个中文字符长度测试";
    assert_eq!(zh.len(), 30);
    assert_eq!(truncate_chars(zh, 10, "..."), zh);
    assert_eq!(truncate_chars(zh, 4, "..."), "十个中文...");
    assert_eq!(truncate_chars("abcdef", 6, "..."), "abcdef");
    assert_eq!(truncate_chars("abcdefg", 6, "..."), "abcdef...");
}

#[test]
fn summarize_tool_input_and_result_cover_core_tools() {
    assert_eq!(
        summarize_tool_input(
            "ReadFile",
            &json!({"path": "src/main.rs", "start_line": 10, "end_line": 50})
        ),
        "src/main.rs (L10-50)"
    );
    assert_eq!(
        summarize_tool_input(
            "ReadFile",
            &json!({"path": "src/main.rs", "start_line": 10})
        ),
        "src/main.rs (从 L10 起)"
    );
    assert_eq!(
        summarize_tool_input("SearchRepo", &json!({"query": "LspManager"})),
        "\"LspManager\""
    );
    assert_eq!(
        summarize_tool_input(
            "SymbolSearch",
            &json!({"symbol": "run_subagent", "operation": "definition"})
        ),
        "definition run_subagent"
    );

    assert_eq!(
        summarize_tool_result("FindFiles", "No files found"),
        "无匹配"
    );
    assert_eq!(
        summarize_tool_result("FindFiles", "a.rs\nb.rs\nc.rs"),
        "3 个文件"
    );
    assert_eq!(
        summarize_tool_result("RunCommand", "[exit code: 0]\nAll tests passed"),
        "All tests passed"
    );
    assert_eq!(
        summarize_tool_result("RunCommand", "[exit code: 1]\ncompile error"),
        "失败: compile error"
    );
    assert_eq!(
        summarize_tool_result("ListDirectory", "[DIR] src\n[FILE] Cargo.toml"),
        "src, Cargo.toml"
    );
    assert_eq!(
        summarize_tool_result("WriteFile", "成功写入 src/a.rs"),
        "成功"
    );
}

#[test]
fn extract_context_skips_parent_control_tools_and_pairs_results() {
    let msgs = vec![
        Message::Assistant {
            content: Content::Multiple(vec![
                ContentBlock::ToolUse {
                    id: "t1".to_string(),
                    name: "ExecuteTool".to_string(),
                    input: json!({"tool_name": "RunSubagent"}),
                },
                ContentBlock::ToolUse {
                    id: "t2".to_string(),
                    name: "ReadFile".to_string(),
                    input: json!({"path": "src/lib.rs", "start_line": 1, "end_line": 20}),
                },
            ]),
        },
        Message::User {
            content: Content::Multiple(vec![
                ContentBlock::ToolResult {
                    tool_use_id: "t1".to_string(),
                    content: "subagent result".to_string(),
                    ui_diffs: None,
                },
                ContentBlock::ToolResult {
                    tool_use_id: "t2".to_string(),
                    content: "Total: 200 lines\nline1".to_string(),
                    ui_diffs: None,
                },
            ]),
        },
        Message::Assistant {
            content: Content::Multiple(vec![ContentBlock::Text {
                text: "已完成依赖分析，下一步执行重构。".to_string(),
            }]),
        },
    ];

    let entries = extract_tool_entries_from_messages(&msgs, 10);
    assert_eq!(entries.len(), 1);
    assert!(entries[0].contains("ReadFile: src/lib.rs (L1-20)"));
    assert!(entries[0].contains("Total: 200 lines"));

    let conclusion = extract_latest_assistant_conclusion(&msgs, 300);
    assert_eq!(
        conclusion.as_deref(),
        Some("已完成依赖分析，下一步执行重构。")
    );
}

#[test]
fn build_system_prompt_respects_skill_activations_and_load_skill_filter() {
    let agent = AgentRegistry::global().default_agent();
    let skills = vec![
        Skill {
            name: "rust-refactor".to_string(),
            description: "Rust 模块重构规范".to_string(),
            body: String::new(),
            path: "skills/rust.md".to_string(),
        },
        Skill {
            name: "disabled-skill".to_string(),
            description: "已停用技能".to_string(),
            body: String::new(),
            path: "skills/disabled.md".to_string(),
        },
    ];
    let requested = vec!["rust-refactor".to_string(), "disabled-skill".to_string()];
    let mut activations = HashMap::new();
    activations.insert("rust-refactor".to_string(), true);
    activations.insert("disabled-skill".to_string(), false);

    // LoadSkill 开启：只注入已激活技能，排除已停用技能，同时继承项目核心规范
    let allow_all = ToolFilter::allow_all();
    let prompt = build_subagent_system_prompt(&SubagentPromptInput {
        prompt_lang: crate::core::agent::prompts::PromptLang::Zh,
        cwd: "e:/repo",
        ws_str: Some("e:/repo"),
        project_guide: Some("## 开发硬规范\n- 前端样式统一写入 src/styles/tokens.css"),
        agent,
        requested_skills: Some(&requested),
        all_skills: &skills,
        activations: &activations,
        filter: &allow_all,
    });
    assert!(prompt.contains("[Available skills]"));
    assert!(prompt.contains("rust-refactor"));
    assert!(!prompt.contains("disabled-skill"));
    assert!(prompt.contains("项目开发规范"));
    assert!(prompt.contains("src/styles/tokens.css"));

    // 用户关闭 LoadSkill：整段 [Available skills] 必须省略，防止给出必失败的死指引
    let mut disabled_tools = HashMap::new();
    disabled_tools.insert("LoadSkill".to_string(), false);
    let filter_without_load_skill = ToolFilter::from_states(&disabled_tools);
    let prompt_no_skill = build_subagent_system_prompt(&SubagentPromptInput {
        prompt_lang: crate::core::agent::prompts::PromptLang::Zh,
        cwd: "e:/repo",
        ws_str: Some("e:/repo"),
        project_guide: None,
        agent,
        requested_skills: Some(&requested),
        all_skills: &skills,
        activations: &activations,
        filter: &filter_without_load_skill,
    });
    assert!(!prompt_no_skill.contains("[Available skills]"));
}

#[test]
fn augment_initial_prompt_keeps_raw_prompt_when_context_empty() {
    assert_eq!(augment_initial_prompt("", "修复单测"), "修复单测");
    let merged = augment_initial_prompt("【项目结构】\n", "修复单测");
    assert!(merged.contains("【项目结构】"));
    assert!(merged.contains("【委派任务】\n修复单测"));
}

#[test]
fn dedup_suppresses_repeated_control_tools_but_allows_normal_tools() {
    assert!(is_dedup_target("LoadSkill"));
    assert!(!is_dedup_target("ReadFile"));

    let mut state: HashMap<String, ToolDedupeCacheEntry> = HashMap::new();
    assert!(check_and_record_dedup("ReadFile", &mut state).is_none());
    assert!(check_and_record_dedup("ReadFile", &mut state).is_none());

    // 首次允许，后续按大小写无关抑制并递增计数
    assert!(check_and_record_dedup("LoadSkill", &mut state).is_none());
    let first_block = check_and_record_dedup("loadskill", &mut state).expect("第二次调用应被拦截");
    assert!(first_block.contains("第1次抑制"));
    let second_block = check_and_record_dedup("LoadSkill", &mut state).expect("第三次调用应被拦截");
    assert!(second_block.contains("第2次抑制"));
}

#[test]
fn consecutive_failure_guard_trips_at_threshold_and_resets_on_partial_success() {
    let mut guard = ConsecutiveFailureGuard::default();
    guard.record_turn(&[sample_result(true), sample_result(true)]);
    assert!(!guard.is_tripped());

    guard.record_turn(&[sample_result(true)]);
    assert!(!guard.is_tripped());

    // 只要本轮有任一工具成功，连续失败计数立刻清零
    guard.record_turn(&[sample_result(true), sample_result(false)]);
    assert!(!guard.is_tripped());

    // 连续 3 轮全败 → 触发熔断
    for _ in 0..3 {
        guard.record_turn(&[sample_result(true)]);
    }
    assert!(guard.is_tripped());
    let msg = guard.tripped_message(15);
    assert!(msg.contains("连续 3 轮工具调用全部失败"));
    assert!(msg.contains("不要重复委派同一任务"));
}

#[test]
fn loop_limit_stop_message_collects_recent_five_turns_in_order() {
    let mut messages = Vec::new();
    for idx in 1..=7 {
        messages.push(Message::User {
            content: Content::Multiple(vec![ContentBlock::ToolResult {
                tool_use_id: format!("id_{idx}"),
                content: format!("第{}轮中文结果输出", idx),
                ui_diffs: None,
            }]),
        });
    }

    let partial = extract_partial_tool_results(&messages, 5);
    assert_eq!(partial.len(), 5);
    assert_eq!(partial[0], "第3轮中文结果输出");
    assert_eq!(partial[4], "第7轮中文结果输出");

    let (stop_msg, has_partial) = build_loop_limit_stop_message(&messages, 10);
    assert!(has_partial);
    assert!(stop_msg.contains("达到 10 轮上限"));
    assert!(stop_msg.contains("第3轮中文结果输出"));
    assert!(stop_msg.contains("第7轮中文结果输出"));
    // 短中文结果不应出现伪省略号
    assert!(!stop_msg.contains("..."));

    let (empty_msg, has_empty) = build_loop_limit_stop_message(&[], 10);
    assert!(!has_empty);
    assert!(!empty_msg.contains("部分成果"));
}

#[test]
fn budget_timeout_message_distinguishes_idle_and_hard_limits() {
    assert!(format_budget_timeout_message(BudgetVerdict::Running, "第 1 轮开始").is_none());

    let idle = format_budget_timeout_message(
        BudgetVerdict::IdleTimeout { idle_secs: 185 },
        "第 2 轮已收到响应头",
    )
    .expect("应返回静默超时文案");
    assert!(idle.contains("185 秒无进展"));
    assert!(idle.contains("第 2 轮已收到响应头"));

    let hard = format_budget_timeout_message(
        BudgetVerdict::HardTimeout { elapsed_secs: 3600 },
        "任意进展",
    )
    .expect("应返回硬上限超时文案");
    assert!(hard.contains("3600 秒"));
    assert!(hard.contains("硬上限"));
}

#[tokio::test]
async fn wait_cancel_wakes_on_either_parent_or_own_token() {
    let parent = CancellationToken::new();
    let own = CancellationToken::new();
    let parent_trigger = parent.clone();
    tokio::spawn(async move {
        tokio::task::yield_now().await;
        parent_trigger.cancel();
    });
    tokio::time::timeout(
        std::time::Duration::from_secs(2),
        wait_cancel(Some(&parent), &own),
    )
    .await
    .expect("父级取消令牌应立即唤醒 wait_cancel");

    let own2 = CancellationToken::new();
    let own_trigger = own2.clone();
    tokio::spawn(async move {
        tokio::task::yield_now().await;
        own_trigger.cancel();
    });
    tokio::time::timeout(std::time::Duration::from_secs(2), wait_cancel(None, &own2))
        .await
        .expect("自身取消令牌应立即唤醒 wait_cancel");
}
