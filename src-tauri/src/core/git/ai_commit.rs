//! # git/ai_commit.rs — AI 一键生成规范 Git 提交信息
//!
//! 采集当前仓库暂存区（若无暂存则采集全部工作区变更与未跟踪文件摘要），跳过锁文件正文噪音并做
//! 字符预算截断，复用现有 `api_client::call_llm_simple` 与当前激活预设的 `utility_model` 生成
//! Conventional Commits（约定式提交）风格的中文提交说明。
//!
//! ## Key Exports
//! - `generate_commit_message()`: 异步采集 Diff 并调用工具模型生成提交草稿
//! - `sanitize_commit_message()`: 清洗大模型输出中的代码块围栏与多余引号（供单测覆盖）
//!
//! ## Dependencies
//! - Internal: `crate::infra::config::config`, `crate::infra::llm::api_client`, `super::runner`, `super::status`, `super::types`

use std::path::Path;

use crate::infra::llm::api_client;

use super::runner::{resolve_repo_root, run_git};
use super::status::get_status;
use super::types::GitCommitMessageDraft;

/// 喂给工具模型的 Diff 上下文最大字节数（平衡语义准确度与响应速度/费用）
const MAX_PROMPT_DIFF_BYTES: usize = 12_000;

/// 单个未跟踪文件读取的最大预览字节数
const MAX_UNTRACKED_PREVIEW_BYTES: usize = 1_600;

/// 噪音锁文件列表：在 `--stat` 保留变更记录，但跳过冗长的机器生成 Diff 正文
const NOISY_LOCK_FILES: &[&str] = &[
    ":(exclude)Cargo.lock",
    ":(exclude)pnpm-lock.yaml",
    ":(exclude)package-lock.json",
    ":(exclude)yarn.lock",
];

const SYSTEM_PROMPT: &str = "你是资深软件工程师，专门根据 Git 变更差异生成清晰、准确的中文提交说明（Commit Message）。\n\
规则：\n\
1. 使用 Conventional Commits（约定式提交）格式：`<type>(<可选范围>): <简洁中文摘要>`，常见 type 包括 feat、fix、refactor、docs、style、test、chore。\n\
2. 首行摘要控制在 50 个汉字以内，准确概括核心改动意图，不要泛泛写“更新代码”或“修改文件”。\n\
3. 若改动涉及多个模块或较复杂逻辑，可空一行后附 2~4 条以 `- ` 开头的精炼要点；若改动简单则仅输出单行。\n\
4. 禁止使用任何 emoji 符号，禁止用 Markdown 代码块（```）包裹，直接输出最终提交信息纯文本。";

/// 按 UTF-8 字符边界安全截断字符串，绝不在多字节汉字中间切开
fn truncate_utf8(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n... (diff 已按长度预算截断)", &text[..end])
}

/// 纯函数：清洗大模型输出，去掉可能误带的 Markdown 代码围栏与包裹引号并规范为 LF
pub fn sanitize_commit_message(raw: &str) -> String {
    let normalized = raw.replace("\r\n", "\n");
    let trimmed = normalized.trim();
    let without_fence = if let Some(rest) = trimmed.strip_prefix("```") {
        // 跳过首行语言标记（如 ```text / ```gitcommit）
        let after_lang = rest.split_once('\n').map(|(_, body)| body).unwrap_or(rest);
        after_lang
            .trim_end()
            .strip_suffix("```")
            .unwrap_or(after_lang)
            .trim()
    } else {
        trimmed
    };
    without_fence
        .trim_matches('"')
        .trim_matches('\'')
        .trim()
        .to_string()
}

/// 采集当前待提交变更上下文（优先仅采集暂存区；无暂存文件时采集工作区全部变更与未跟踪文件）
pub(super) fn build_commit_diff_context(dir: &Path) -> Result<(String, bool), String> {
    let root = resolve_repo_root(dir).ok_or_else(|| "当前目录不是有效的 Git 仓库".to_string())?;
    let status = get_status(&root)?;
    if status.files.is_empty() {
        return Err("当前工作区干净，没有可生成提交说明的更改".to_string());
    }

    let staged_only = status.files.iter().any(|f| f.staged);
    let mut sections: Vec<String> = Vec::new();

    if staged_only {
        let stat = run_git(&root, &["diff", "--cached", "--stat"]).unwrap_or_default();
        if !stat.trim().is_empty() {
            sections.push(format!("### 变更统计（已暂存）\n{}", stat.trim()));
        }
        let mut diff_args = vec!["diff", "--cached", "--", "."];
        diff_args.extend_from_slice(NOISY_LOCK_FILES);
        let diff = run_git(&root, &diff_args).unwrap_or_default();
        if !diff.trim().is_empty() {
            sections.push(format!("### 代码差异\n{}", diff.trim()));
        }
    } else {
        let stat = run_git(&root, &["diff", "--stat"]).unwrap_or_default();
        if !stat.trim().is_empty() {
            sections.push(format!("### 已跟踪文件变更统计\n{}", stat.trim()));
        }
        let mut diff_args = vec!["diff", "--", "."];
        diff_args.extend_from_slice(NOISY_LOCK_FILES);
        let diff = run_git(&root, &diff_args).unwrap_or_default();
        if !diff.trim().is_empty() {
            sections.push(format!("### 已跟踪文件代码差异\n{}", diff.trim()));
        }

        // 采集未跟踪新文件列表及前若干字节文本预览，让 AI 对新增文件也有准确理解
        let untracked: Vec<&str> = status
            .files
            .iter()
            .filter(|f| f.untracked)
            .map(|f| f.path.as_str())
            .collect();
        if !untracked.is_empty() {
            let mut untracked_section = format!(
                "### 新增未跟踪文件（共 {} 个）\n{}",
                untracked.len(),
                untracked.join("\n")
            );
            for rel in untracked.iter().take(6) {
                let target = root.join(rel);
                if let Ok(bytes) = std::fs::read(&target) {
                    let sample = bytes.len().min(MAX_UNTRACKED_PREVIEW_BYTES);
                    if !bytes[..sample].contains(&0) {
                        let preview = String::from_utf8_lossy(&bytes[..sample]);
                        untracked_section
                            .push_str(&format!("\n\n--- 新增文件 {} 片段 ---\n{}", rel, preview));
                    }
                }
            }
            sections.push(untracked_section);
        }
    }

    if sections.is_empty() {
        // 兜底：若全是二进制改动导致文本 diff 为空，至少把文件状态列表交给模型
        let fallback_list: Vec<String> = status
            .files
            .iter()
            .map(|f| format!("{} {}", f.status, f.path))
            .collect();
        sections.push(format!("### 变更文件列表\n{}", fallback_list.join("\n")));
    }

    let combined = truncate_utf8(&sections.join("\n\n"), MAX_PROMPT_DIFF_BYTES);
    Ok((combined, staged_only))
}

/// 异步生成规范中文 Git 提交信息草稿
pub async fn generate_commit_message(dir: &Path) -> Result<GitCommitMessageDraft, String> {
    let dir_buf = dir.to_path_buf();
    let (diff_context, staged_only) =
        tokio::task::spawn_blocking(move || build_commit_diff_context(&dir_buf))
            .await
            .map_err(|e| format!("采集 Git 变更差异任务异常：{}", e))??;

    let cfg = crate::infra::config::config::load_config();
    let agent_cfg = cfg.active_config();
    if agent_cfg.api_key.trim().is_empty() {
        return Err(
            "尚未配置模型 API Key，请先在「设置 -> 模型预设」中配置后再使用 AI 生成提交信息"
                .to_string(),
        );
    }

    let model = if !agent_cfg.utility_model.trim().is_empty() {
        agent_cfg.utility_model.trim().to_string()
    } else if !agent_cfg.main_model.trim().is_empty() {
        agent_cfg.main_model.trim().to_string()
    } else {
        return Err("当前模型预设未配置可用模型，请在「设置 -> 模型预设」中检查".to_string());
    };

    let client = api_client::build_utility_client();
    let endpoint = api_client::LlmEndpoint {
        client: &client,
        url: &agent_cfg.base_url,
        api_key: &agent_cfg.api_key,
        api_format: agent_cfg.api_format_enum(),
    };
    let user_prompt = format!("请根据以下 Git 变更内容生成提交说明：\n\n{}", diff_context);
    let completion =
        api_client::call_llm_simple(endpoint, &model, SYSTEM_PROMPT, &user_prompt, 320)
            .await
            .map_err(|e| format!("调用模型生成提交信息失败：{}", e))?;

    let cleaned = sanitize_commit_message(&completion.text);
    if cleaned.is_empty() {
        return Err("模型未返回有效提交信息，请稍后重试".to_string());
    }

    Ok(GitCommitMessageDraft {
        message: cleaned,
        model,
        staged_only,
    })
}
