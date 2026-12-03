//! # github/pr.rs — GitHub Pull Request 全流程与 AI 代码审查引擎
//!
//! 负责本地仓库 GitHub 远程地址解析、AI 自动起草 PR 标题与描述、一键创建 PR、
//! 当前仓库多视角拉取 PR 列表（全部 / 我创建的 / 待我审查）、PR 详情与逐文件 Diff 查询、
//! 主模型深度 AI 代码审查（结构化按严重级别分级）以及回写 GitHub PR Review 评论。
//!
//! ## Key Exports
//! - `parse_github_remote_url()`: 纯函数解析 HTTPS/SSH GitHub 远程地址为 `(owner, repo)`
//! - `extract_issue_number_from_branch()`: 从分支名提取关联 Issue 编号（如 `fix/issue-42` -> `42`）
//! - `parse_repo_from_dir()`: 解析本地 Git 仓库所属 GitHub 仓库与默认分支
//! - `generate_pr_draft()`: 采集分支提交日志与差异并调用工具模型生成 PR 描述草稿
//! - `create_pr()`: 自动补推分支并调用 GitHub REST API 创建 Pull Request
//! - `list_prs()`: 在指定仓库内按视角（`repo` 全部 / `created` 我创建的 / `review_requested` 待我审查）拉取 PR 列表
//! - `get_pr_detail()`: 拉取 PR 元数据、改动文件补丁及普通/行级评论
//! - `ai_review_pr()`: 调用当前预设主模型输出结构化 AI 审查发现项
//! - `submit_pr_review()`: 将审核通过的评论与评审结论回写到 GitHub PR
//! - `parse_pr_draft_json()` / `parse_ai_review_json()` / `extract_diff_right_lines()`: 纯函数解析器（供单测覆盖）
//!
//! ## Dependencies
//! - Internal: `crate::core::git`, `crate::infra::config::config`, `crate::infra::llm::api_client`, `super::client`, `super::oauth`, `super::types`
//! - External: `reqwest`, `serde`, `serde_json`, `tokio`

use std::collections::HashSet;
use std::path::Path;

use reqwest::header::{ACCEPT, AUTHORIZATION};
use serde::{Deserialize, Serialize};

use crate::core::git;
use crate::infra::llm::api_client;

use super::client::{
    build_github_http_client, format_github_api_error, GITHUB_API_BASE, GITHUB_API_VERSION,
};
use super::oauth;
use super::types::{
    AiPrReviewResult, AiReviewFinding, AiReviewSeverity, GitHubInlineReviewComment,
    GitHubPrComment, GitHubPrDetail, GitHubPrDraft, GitHubPrFile, GitHubPrPage, GitHubPrSummary,
    GitHubRepoRef,
};

const MAX_PR_DRAFT_DIFF_BYTES: usize = 12_000;
const MAX_AI_REVIEW_DIFF_BYTES: usize = 24_000;

const NOISY_LOCK_EXCLUDES: &[&str] = &[
    ":(exclude)Cargo.lock",
    ":(exclude)pnpm-lock.yaml",
    ":(exclude)package-lock.json",
    ":(exclude)yarn.lock",
];

const PR_DRAFT_SYSTEM_PROMPT: &str = "你是资深软件工程师，请根据分支提交记录与代码差异，起草一份清晰、专业的中文 GitHub Pull Request 标题与正文说明。\n\
严格只输出一个 JSON 对象，格式如下（禁止使用 Markdown 代码围栏，禁止输出任何 emoji）：\n\
{\n\
  \"title\": \"简洁清晰的 PR 标题（50字以内）\",\n\
  \"body\": \"Markdown 正文，包含：## 变更背景\\n...\\n\\n## 核心改动\\n- ...\\n\\n## 自测检查\\n- [ ] ...\"\n\
}";

const AI_REVIEW_SYSTEM_PROMPT: &str = "你是资深架构师与安全审计专家，请对以下 GitHub Pull Request 的全部代码变更做深度 Code Review（代码审查）。\n\
重点关注：正确性缺陷、边界条件、并发/竞态、安全隐患（注入/越权/凭据泄露）、错误处理缺失以及可维护性。\n\
规则：\n\
1. 严禁虚构不存在的文件或代码；每条发现必须锚定到具体文件路径，若能定位到新文件行号（diff 右侧行号）请填写整数 `line`，否则填 `null`。\n\
2. 严重等级 `severity` 仅允许三个取值：`\"critical\"`（严重缺陷）、`\"warning\"`（潜在风险）、`\"suggestion\"`（改进建议）。\n\
3. 全部使用简洁准确的中文表述，禁止使用任何 emoji 符号。\n\
4. 严格只输出一个 JSON 对象（禁止用 ```json 围栏包裹）：\n\
{\n\
  \"summary\": \"2~3 句概括本次 PR 整体质量与核心风险\",\n\
  \"findings\": [\n\
    {\n\
      \"severity\": \"warning\",\n\
      \"file\": \"src/example.ts\",\n\
      \"line\": 42,\n\
      \"title\": \"简短问题标题\",\n\
      \"explanation\": \"为什么这里存在风险或问题\",\n\
      \"suggestedFix\": \"具体可落地的修复建议\"\n\
    }\n\
  ]\n\
}";

/// 按 UTF-8 字符边界安全截断文本
fn truncate_utf8(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n... (已按上下文预算截断)", &text[..end])
}

/// 校验路径段（owner / repo）合法性，防止 URL 路径穿越或参数注入
pub(super) fn validate_owner_repo(owner: &str, repo: &str) -> Result<(String, String), String> {
    let o = owner.trim();
    let r = repo.trim();
    let valid_seg = |s: &str| {
        !s.is_empty()
            && s != "."
            && s != ".."
            && s.len() <= 100
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
    };
    if !valid_seg(o) || !valid_seg(r) {
        return Err("非法的 GitHub 仓库标识（owner/repo 格式不正确）".to_string());
    }
    Ok((o.to_string(), r.to_string()))
}

/// 校验动态分支名合法性，拒绝 `-` 开头防 Git 参数注入
fn validate_branch_arg(name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('-')
        || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err("非法的分支名称".to_string());
    }
    Ok(trimmed.to_string())
}

/// 纯函数：从 HTTPS / SSH Git 远程地址中解析 GitHub `(owner, repo)`
pub fn parse_github_remote_url(raw_url: &str) -> Option<(String, String)> {
    let trimmed = raw_url.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();

    let path_part = if let Some(rest) = lower.strip_prefix("https://") {
        let orig_rest = &trimmed["https://".len()..];
        // 兼容 https://user@github.com/owner/repo.git
        let host_and_path = match rest.split_once('@') {
            Some((prefix, _)) if !prefix.contains('/') => &orig_rest[prefix.len() + 1..],
            _ => orig_rest,
        };
        let host_lower = host_and_path.to_ascii_lowercase();
        let after_host = host_lower.strip_prefix("github.com/")?;
        &host_and_path[host_and_path.len() - after_host.len()..]
    } else if let Some(rest) = lower.strip_prefix("ssh://") {
        let orig_rest = &trimmed["ssh://".len()..];
        let host_and_path = match rest.split_once('@') {
            Some((prefix, _)) if !prefix.contains('/') => &orig_rest[prefix.len() + 1..],
            _ => orig_rest,
        };
        let host_lower = host_and_path.to_ascii_lowercase();
        let after_host = host_lower.strip_prefix("github.com/")?;
        &host_and_path[host_and_path.len() - after_host.len()..]
    } else if lower.starts_with("git@github.com:") {
        &trimmed["git@github.com:".len()..]
    } else {
        return None;
    };

    let mut segs = path_part.split('/').filter(|s| !s.is_empty());
    let owner = segs.next()?;
    let raw_repo = segs.next()?;
    if segs.next().is_some() {
        return None;
    }
    let repo = raw_repo.strip_suffix(".git").unwrap_or(raw_repo);
    validate_owner_repo(owner, repo).ok()
}

/// 纯函数：从分支名提取关联 Issue 编号（如 `fix/issue-42`、`feat/42-login`、`issue/128`）
pub fn extract_issue_number_from_branch(branch: &str) -> Option<u64> {
    let lower = branch.trim().to_ascii_lowercase();
    for marker in ["issue-", "issue/", "issues/", "fix-", "gh-"] {
        if let Some(pos) = lower.find(marker) {
            let after = &lower[pos + marker.len()..];
            let digits: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
            if let Ok(num) = digits.parse::<u64>() {
                if num > 0 {
                    return Some(num);
                }
            }
        }
    }
    // 兼容 `feat/42-xxx` 或 `fix/42`
    if let Some((_, tail)) = lower.rsplit_once('/') {
        let digits: String = tail.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() {
            let rest = &tail[digits.len()..];
            if rest.is_empty() || rest.starts_with('-') || rest.starts_with('_') {
                if let Ok(num) = digits.parse::<u64>() {
                    if num > 0 {
                        return Some(num);
                    }
                }
            }
        }
    }
    None
}

/// 从本地 Git 仓库解析关联的 GitHub 仓库与默认分支（非 GitHub 仓库返回 `Ok(None)`）
pub fn parse_repo_from_dir(working_dir: &Path) -> Result<Option<GitHubRepoRef>, String> {
    let Some(root) = git::runner::resolve_repo_root(working_dir) else {
        return Ok(None);
    };

    let remotes_raw = git::runner::run_git(&root, &["remote"]).unwrap_or_default();
    let mut remote_names: Vec<String> = remotes_raw
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    if remote_names.is_empty() {
        return Ok(None);
    }

    // 优先检查 origin，其余远程作为回退
    if let Some(pos) = remote_names.iter().position(|r| r == "origin") {
        let origin = remote_names.remove(pos);
        remote_names.insert(0, origin);
    }

    let mut matched: Option<(String, String, String, String)> = None;
    for remote in &remote_names {
        if let Ok(url) = git::runner::run_git(&root, &["remote", "get-url", "--", remote]) {
            let clean_url = url.trim().to_string();
            if let Some((owner, repo)) = parse_github_remote_url(&clean_url) {
                matched = Some((remote.clone(), owner, repo, clean_url));
                break;
            }
        }
    }

    let Some((remote_name, owner, repo, remote_url)) = matched else {
        return Ok(None);
    };

    // 探测默认分支：优先 origin/HEAD 符号引用，其次本地 main/master，最后当前分支或 main
    let head_ref = format!("refs/remotes/{}/HEAD", remote_name);
    let default_branch = git::runner::run_git(&root, &["symbolic-ref", "--short", &head_ref])
        .ok()
        .and_then(|s| {
            let trimmed = s.trim();
            let prefix = format!("{}/", remote_name);
            trimmed.strip_prefix(&prefix).map(str::to_string)
        })
        .filter(|s| !s.is_empty())
        .or_else(|| {
            let refs = git::get_refs(&root).ok()?;
            for candidate in ["main", "master"] {
                if refs.local_branches.iter().any(|b| b.name == candidate) {
                    return Some(candidate.to_string());
                }
            }
            refs.local_branches
                .iter()
                .find(|b| b.is_current)
                .map(|b| b.name.clone())
        })
        .unwrap_or_else(|| "main".to_string());

    let full_name = format!("{}/{}", owner, repo);
    Ok(Some(GitHubRepoRef {
        owner,
        repo,
        full_name,
        default_branch,
        remote_url,
    }))
}

/// 剥离模型可能误带的 Markdown 代码围栏，提取第一个顶层 JSON 对象字符串
fn extract_json_object_str(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    let unfenced = if let Some(rest) = trimmed.strip_prefix("```") {
        let body = rest.split_once('\n').map(|(_, b)| b).unwrap_or(rest);
        body.trim_end().strip_suffix("```").unwrap_or(body).trim()
    } else {
        trimmed
    };
    let start = unfenced.find('{')?;
    let end = unfenced.rfind('}')?;
    if end <= start {
        return None;
    }
    Some(&unfenced[start..=end])
}

#[derive(Debug, Deserialize)]
struct RawPrDraftJson {
    title: Option<String>,
    body: Option<String>,
}

/// 纯函数：解析大模型返回的 PR 草稿 JSON（解析失败时按首行标题+正文兜底）
pub fn parse_pr_draft_json(raw: &str, fallback_title: &str) -> (String, String) {
    if let Some(json_str) = extract_json_object_str(raw) {
        if let Ok(parsed) = serde_json::from_str::<RawPrDraftJson>(json_str) {
            let title = parsed
                .title
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| fallback_title.to_string());
            let body = parsed
                .body
                .map(|s| s.replace("\r\n", "\n").trim().to_string())
                .unwrap_or_default();
            return (title, body);
        }
    }

    let cleaned = raw.replace("\r\n", "\n").trim().to_string();
    let mut lines = cleaned.lines();
    let first = lines
        .next()
        .map(|l| l.trim().trim_start_matches('#').trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| fallback_title.to_string());
    let rest: String = lines.collect::<Vec<_>>().join("\n").trim().to_string();
    (first, rest)
}

/// 采集当前分支相对目标基准分支的提交与差异上下文
fn build_pr_diff_context(
    dir: &Path,
    base_branch: &str,
) -> Result<(String, String, String), String> {
    let root = git::runner::resolve_repo_root(dir)
        .ok_or_else(|| "当前目录不是有效的 Git 仓库".to_string())?;
    let summary = git::get_repo_summary(&root)?;
    if summary.is_unborn || summary.detached {
        return Err("当前处于空仓库或游离 HEAD 状态，无法生成 PR 描述".to_string());
    }
    let clean_base = validate_branch_arg(base_branch)?;
    let origin_base = format!("origin/{}", clean_base);
    // 优先使用远程跟踪基线 origin/<base>，若不存在则退回本地 <base>
    let base_ref =
        if git::runner::run_git(&root, &["rev-parse", "--verify", "--quiet", &origin_base]).is_ok()
        {
            origin_base
        } else if git::runner::run_git(&root, &["rev-parse", "--verify", "--quiet", &clean_base])
            .is_ok()
        {
            clean_base.clone()
        } else {
            return Err(format!(
                "未在本地找到基准分支「{}」，请先点击「同步」拉取远程分支后再试",
                clean_base
            ));
        };

    let range_log = format!("{}..HEAD", base_ref);
    let range_diff = format!("{}...HEAD", base_ref);
    let commits_text = git::runner::run_git(
        &root,
        &["log", "--no-merges", "--format=%h %s", &range_log, "--"],
    )
    .unwrap_or_default();
    let stat_text =
        git::runner::run_git(&root, &["diff", "--stat", &range_diff]).unwrap_or_default();

    let mut diff_args = vec!["diff", &range_diff, "--", "."];
    diff_args.extend_from_slice(NOISY_LOCK_EXCLUDES);
    let diff_text = git::runner::run_git(&root, &diff_args).unwrap_or_default();

    if commits_text.trim().is_empty() && stat_text.trim().is_empty() {
        return Err(format!(
            "当前分支「{}」与目标分支「{}」之间没有差异提交",
            summary.branch, clean_base
        ));
    }

    let mut sections = Vec::new();
    sections.push(format!(
        "### 分支流向\n{} -> {}",
        summary.branch, clean_base
    ));
    if !commits_text.trim().is_empty() {
        sections.push(format!("### 提交列表\n{}", commits_text.trim()));
    }
    if !stat_text.trim().is_empty() {
        sections.push(format!("### 变更统计\n{}", stat_text.trim()));
    }
    if !diff_text.trim().is_empty() {
        sections.push(format!("### 代码差异\n{}", diff_text.trim()));
    }

    let fallback_title = commits_text
        .lines()
        .next()
        .and_then(|l| l.split_once(' ').map(|(_, subj)| subj.trim().to_string()))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("Merge {} into {}", summary.branch, clean_base));

    Ok((
        truncate_utf8(&sections.join("\n\n"), MAX_PR_DRAFT_DIFF_BYTES),
        summary.branch,
        fallback_title,
    ))
}

/// 调用工具模型自动生成规范中文 PR 标题与正文草稿（自动追加 `Closes #<issue>`）
pub async fn generate_pr_draft(
    working_dir: &Path,
    base_branch: &str,
) -> Result<GitHubPrDraft, String> {
    let dir_buf = working_dir.to_path_buf();
    let base_owned = base_branch.to_string();
    let (context, head_branch, fallback_title) =
        tokio::task::spawn_blocking(move || build_pr_diff_context(&dir_buf, &base_owned))
            .await
            .map_err(|e| format!("采集 PR 差异任务异常：{}", e))??;

    let cfg = crate::infra::config::config::load_config();
    let agent_cfg = cfg.active_config();
    if agent_cfg.api_key.trim().is_empty() {
        return Err("尚未配置模型 API Key，请先在「设置 -> 模型预设」中配置".to_string());
    }
    let model = if !agent_cfg.utility_model.trim().is_empty() {
        agent_cfg.utility_model.trim().to_string()
    } else if !agent_cfg.main_model.trim().is_empty() {
        agent_cfg.main_model.trim().to_string()
    } else {
        return Err("当前模型预设未配置可用模型".to_string());
    };

    let client = api_client::build_utility_client();
    let endpoint = api_client::LlmEndpoint {
        client: &client,
        url: &agent_cfg.base_url,
        api_key: &agent_cfg.api_key,
        api_format: agent_cfg.api_format_enum(),
    };
    let user_prompt = format!(
        "请根据以下分支提交与代码变更起草 Pull Request：\n\n{}",
        context
    );
    let completion =
        api_client::call_llm_simple(endpoint, &model, PR_DRAFT_SYSTEM_PROMPT, &user_prompt, 900)
            .await
            .map_err(|e| format!("调用模型生成 PR 描述失败：{}", e))?;

    let (title, mut body) = parse_pr_draft_json(&completion.text, &fallback_title);

    // 衔接第三阶段 Issue 闭环：若分支名包含 Issue 编号（如 fix/issue-42），自动附加 Closes #42
    if let Some(issue_num) = extract_issue_number_from_branch(&head_branch) {
        let marker = format!("#{}", issue_num);
        if !body.contains(&marker) {
            if !body.is_empty() {
                body.push_str("\n\n");
            }
            body.push_str(&format!("Closes #{}", issue_num));
        }
    }

    Ok(GitHubPrDraft { title, body, model })
}

#[derive(Debug, Deserialize)]
struct RawGhUserRef {
    login: String,
    #[serde(default)]
    avatar_url: String,
}

#[derive(Debug, Deserialize)]
struct RawGhBranchRef {
    #[serde(rename = "ref")]
    ref_name: String,
}

#[derive(Debug, Deserialize)]
struct RawGhPullRequest {
    number: u64,
    title: String,
    state: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    merged: bool,
    #[serde(default)]
    body: Option<String>,
    user: Option<RawGhUserRef>,
    head: Option<RawGhBranchRef>,
    base: Option<RawGhBranchRef>,
    html_url: String,
    updated_at: String,
    #[serde(default)]
    additions: u32,
    #[serde(default)]
    deletions: u32,
    #[serde(default)]
    changed_files: u32,
}

#[derive(Debug, Deserialize)]
struct RawGhSearchResponse {
    items: Vec<RawGhSearchItem>,
}

#[derive(Debug, Deserialize)]
struct RawGhSearchItem {
    number: u64,
    title: String,
    state: String,
    #[serde(default)]
    draft: bool,
    user: Option<RawGhUserRef>,
    html_url: String,
    repository_url: Option<String>,
    updated_at: String,
}

#[derive(Debug, Deserialize)]
struct RawGhPrFile {
    filename: String,
    status: String,
    #[serde(default)]
    additions: u32,
    #[serde(default)]
    deletions: u32,
    #[serde(default)]
    patch: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawGhComment {
    id: u64,
    user: Option<RawGhUserRef>,
    #[serde(default)]
    body: String,
    created_at: String,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    line: Option<u32>,
    #[serde(default)]
    original_line: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct RawGhReview {
    id: u64,
    user: Option<RawGhUserRef>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    state: String,
    #[serde(default)]
    submitted_at: Option<String>,
}

/// 将 `/pulls/{number}/reviews` 返回的评审记录转换为可展示的总评条目
///
/// 过滤正文为空的纯壳评审（仅携带行内批注的记录），并为有效总评附带清晰的中文状态前缀。
fn parse_pr_reviews_as_comments(raw_reviews: Vec<RawGhReview>) -> Vec<GitHubPrComment> {
    raw_reviews
        .into_iter()
        .filter_map(|r| {
            let trimmed = r.body.as_deref().map(str::trim).unwrap_or("");
            if trimmed.is_empty() {
                return None;
            }
            let prefix = match r.state.trim().to_ascii_uppercase().as_str() {
                "APPROVED" => "[已批准] ",
                "CHANGES_REQUESTED" => "[请求修改] ",
                "COMMENTED" => "[评审总评] ",
                _ => "",
            };
            Some(GitHubPrComment {
                id: r.id,
                author_login: r.user.as_ref().map(|u| u.login.clone()).unwrap_or_default(),
                author_avatar: r
                    .user
                    .as_ref()
                    .map(|u| u.avatar_url.clone())
                    .unwrap_or_default(),
                body: format!("{}{}", prefix, trimmed),
                created_at: r.submitted_at.unwrap_or_default(),
                path: None,
                line: None,
            })
        })
        .collect()
}

fn map_raw_pr_summary(raw: &RawGhPullRequest, repo_full_name: &str) -> GitHubPrSummary {
    GitHubPrSummary {
        number: raw.number,
        title: raw.title.clone(),
        state: raw.state.clone(),
        draft: raw.draft,
        merged: raw.merged,
        author_login: raw
            .user
            .as_ref()
            .map(|u| u.login.clone())
            .unwrap_or_default(),
        author_avatar: raw
            .user
            .as_ref()
            .map(|u| u.avatar_url.clone())
            .unwrap_or_default(),
        repo_full_name: repo_full_name.to_string(),
        head_branch: raw
            .head
            .as_ref()
            .map(|h| h.ref_name.clone())
            .unwrap_or_default(),
        base_branch: raw
            .base
            .as_ref()
            .map(|b| b.ref_name.clone())
            .unwrap_or_default(),
        html_url: raw.html_url.clone(),
        updated_at: raw.updated_at.clone(),
        additions: raw.additions,
        deletions: raw.deletions,
        changed_files: raw.changed_files,
    }
}

/// 一键发起 GitHub Pull Request（自动确保源分支已推送到 origin，避免远程缺失分支）
pub async fn create_pr(
    working_dir: &Path,
    title: &str,
    body: &str,
    head_branch: &str,
    base_branch: &str,
    draft: bool,
) -> Result<GitHubPrSummary, String> {
    let clean_title = title.trim();
    if clean_title.is_empty() {
        return Err("PR 标题不能为空".to_string());
    }
    let clean_head = validate_branch_arg(head_branch)?;
    let clean_base = validate_branch_arg(base_branch)?;
    if clean_head == clean_base {
        return Err(
            "源分支与目标基准分支不能相同，请先在独立功能分支上开发后再发起 PR".to_string(),
        );
    }

    let dir_buf = working_dir.to_path_buf();
    let repo_ref = tokio::task::spawn_blocking(move || parse_repo_from_dir(&dir_buf))
        .await
        .map_err(|e| format!("解析 GitHub 仓库信息异常：{}", e))??
        .ok_or_else(|| "当前项目未关联 GitHub 远程仓库（origin），无法发起 PR".to_string())?;

    let mut tokens = oauth::ensure_valid_access_token(false).await?;
    if !tokens.has_scope("repo") {
        return Err(
            "当前 GitHub 登录未包含 repo 仓库读写权限，请在设置 -> 账号中重新登录".to_string(),
        );
    }

    // 若本地源分支尚无上游或存在领先提交，自动先通过临时安全凭据推送至 origin
    let dir_for_push = working_dir.to_path_buf();
    let head_for_push = clean_head.clone();
    let token_for_push = tokens.access_token.clone();
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        let root = git::runner::resolve_repo_root(&dir_for_push)
            .ok_or_else(|| "当前目录不是有效的 Git 仓库".to_string())?;
        let summary = git::get_repo_summary(&root)?;
        let need_push =
            summary.branch != head_for_push || summary.upstream.is_none() || summary.ahead > 0;
        if need_push {
            git::runner::run_git_network_with_token(
                &root,
                &["push", "-u", "origin", &head_for_push],
                Some(&token_for_push),
            )?;
        }
        Ok(())
    })
    .await
    .map_err(|e| format!("推送源分支至远程任务异常：{}", e))??;

    #[derive(Serialize)]
    struct CreatePrPayload<'a> {
        title: &'a str,
        body: &'a str,
        head: &'a str,
        base: &'a str,
        draft: bool,
    }

    let payload = CreatePrPayload {
        title: clean_title,
        body: body.trim(),
        head: &clean_head,
        base: &clean_base,
        draft,
    };

    let url = format!(
        "{}/repos/{}/{}/pulls",
        GITHUB_API_BASE, repo_ref.owner, repo_ref.repo
    );

    let call_once = |token: String| {
        let url_c = url.clone();
        let body_json = serde_json::to_value(&payload).unwrap_or_default();
        async move {
            let client = build_github_http_client()?;
            let resp = client
                .post(&url_c)
                .header(ACCEPT, "application/vnd.github+json")
                .header("X-GitHub-Api-Version", GITHUB_API_VERSION)
                .header(AUTHORIZATION, format!("Bearer {}", token))
                .json(&body_json)
                .send()
                .await
                .map_err(|e| format!("连接 GitHub 创建 Pull Request 失败：{}", e))?;

            let status = resp.status();
            let text = resp
                .text()
                .await
                .map_err(|e| format!("读取创建 PR 响应失败：{}", e))?;
            if !status.is_success() {
                return Err(format_github_api_error(status, &text, "创建 Pull Request"));
            }
            let raw: RawGhPullRequest =
                serde_json::from_str(&text).map_err(|e| format!("解析创建 PR 响应失败：{}", e))?;
            Ok(raw)
        }
    };

    let raw = match call_once(tokens.access_token.clone()).await {
        Ok(pr) => pr,
        Err(err) if err.contains("已失效") => {
            tokens = oauth::ensure_valid_access_token(true).await?;
            call_once(tokens.access_token.clone()).await?
        }
        Err(err) => return Err(err),
    };

    Ok(map_raw_pr_summary(&raw, &repo_ref.full_name))
}

/// 解析并校验 `owner/repo` 仓库全名（类似 Java 中的前置参数校验工具方法）
fn parse_repo_full_name(repo_full_name: &str) -> Result<(String, String), String> {
    let trimmed = repo_full_name.trim();
    if trimmed.is_empty() {
        return Err("当前项目未关联 GitHub 仓库".to_string());
    }
    let (owner, repo) = trimmed
        .split_once('/')
        .ok_or_else(|| "无效的仓库全名格式（应为 owner/repo）".to_string())?;
    validate_owner_repo(owner, repo)
}

/// 构造限定在指定仓库内的 GitHub Search PR 查询表达式（强制拼接 `repo:owner/repo`，杜绝跨仓库串台）
fn build_repo_pr_search_query(
    scope: &str,
    owner: &str,
    repo: &str,
    login: &str,
) -> Result<String, String> {
    let clean_login = login.trim();
    if clean_login.is_empty() {
        return Err("未能获取当前登录的 GitHub 用户名".to_string());
    }
    match scope.trim() {
        "created" => Ok(format!(
            "repo:{}/{} is:pr is:open author:{}",
            owner, repo, clean_login
        )),
        "review_requested" => Ok(format!(
            "repo:{}/{} is:pr is:open review-requested:{}",
            owner, repo, clean_login
        )),
        other => Err(format!("不支持的 PR 筛选范围：{}", other)),
    }
}

/// 在指定仓库内按视角分页拉取开放中 PR 列表：
/// `"repo"`（当前仓库全部开放中 PR）、`"created"`（当前仓库中我创建的）、`"review_requested"`（当前仓库中待我审查的）
pub async fn list_prs(
    scope: &str,
    repo_full_name: &str,
    page: Option<u32>,
    per_page: Option<u32>,
) -> Result<GitHubPrPage, String> {
    // 无论哪种筛选视角，都先强制解析并校验仓库标识，从后端根源防止查出其他仓库的 PR
    let (owner, repo) = parse_repo_full_name(repo_full_name)?;
    let full_owned = format!("{}/{}", owner, repo);

    let safe_page = page.unwrap_or(1).max(1);
    let safe_per_page = per_page.unwrap_or(30).clamp(1, 100);
    let page_str = safe_page.to_string();
    let per_page_str = safe_per_page.to_string();
    let mut tokens = oauth::ensure_valid_access_token(false).await?;

    match scope.trim() {
        "repo" => {
            let url = format!("{}/repos/{}/{}/pulls", GITHUB_API_BASE, owner, repo);

            let fetch = |token: String| {
                let u = url.clone();
                let f = full_owned.clone();
                let pg = page_str.clone();
                let pp = per_page_str.clone();
                async move {
                    let client = build_github_http_client()?;
                    let resp = client
                        .get(&u)
                        .query(&[
                            ("state", "open"),
                            ("sort", "updated"),
                            ("direction", "desc"),
                            ("page", pg.as_str()),
                            ("per_page", pp.as_str()),
                        ])
                        .header(ACCEPT, "application/vnd.github+json")
                        .header("X-GitHub-Api-Version", GITHUB_API_VERSION)
                        .header(AUTHORIZATION, format!("Bearer {}", token))
                        .send()
                        .await
                        .map_err(|e| format!("拉取仓库 PR 列表失败：{}", e))?;
                    let status = resp.status();
                    let text = resp
                        .text()
                        .await
                        .map_err(|e| format!("读取仓库 PR 响应失败：{}", e))?;
                    if !status.is_success() {
                        return Err(format_github_api_error(status, &text, "拉取仓库 PR 列表"));
                    }
                    let raw: Vec<RawGhPullRequest> = serde_json::from_str(&text)
                        .map_err(|e| format!("解析仓库 PR 列表失败：{}", e))?;
                    let has_more = raw.len() >= safe_per_page as usize;
                    let items = raw.iter().map(|r| map_raw_pr_summary(r, &f)).collect();
                    Ok(GitHubPrPage {
                        items,
                        page: safe_page,
                        per_page: safe_per_page,
                        has_more,
                    })
                }
            };

            match fetch(tokens.access_token.clone()).await {
                Ok(res) => Ok(res),
                Err(err) if err.contains("已失效") => {
                    tokens = oauth::ensure_valid_access_token(true).await?;
                    fetch(tokens.access_token.clone()).await
                }
                Err(err) => Err(err),
            }
        }
        "created" | "review_requested" => {
            let login = super::ensure_cached_login().await?;
            let qualifier = build_repo_pr_search_query(scope, &owner, &repo, &login)?;

            let fetch = |token: String| {
                let q = qualifier.clone();
                let fallback_repo = full_owned.clone();
                let pg = page_str.clone();
                let pp = per_page_str.clone();
                async move {
                    let client = build_github_http_client()?;
                    let resp = client
                        .get(format!("{}/search/issues", GITHUB_API_BASE))
                        .query(&[
                            ("q", q.as_str()),
                            ("sort", "updated"),
                            ("order", "desc"),
                            ("page", pg.as_str()),
                            ("per_page", pp.as_str()),
                        ])
                        .header(ACCEPT, "application/vnd.github+json")
                        .header("X-GitHub-Api-Version", GITHUB_API_VERSION)
                        .header(AUTHORIZATION, format!("Bearer {}", token))
                        .send()
                        .await
                        .map_err(|e| format!("检索 GitHub PR 列表失败：{}", e))?;
                    let status = resp.status();
                    let text = resp
                        .text()
                        .await
                        .map_err(|e| format!("读取检索 PR 响应失败：{}", e))?;
                    if !status.is_success() {
                        return Err(format_github_api_error(status, &text, "检索 PR 列表"));
                    }
                    let raw: RawGhSearchResponse = serde_json::from_str(&text)
                        .map_err(|e| format!("解析检索 PR 列表失败：{}", e))?;
                    // GitHub Search API 最多返回前 1000 条结果，避免越界请求导致 422
                    let has_more = raw.items.len() >= safe_per_page as usize
                        && safe_page.saturating_mul(safe_per_page) < 1000;
                    let items = raw
                        .items
                        .into_iter()
                        .map(|item| {
                            let repo_full = item
                                .repository_url
                                .as_deref()
                                .and_then(|u| u.strip_prefix("https://api.github.com/repos/"))
                                .filter(|s| !s.is_empty())
                                .unwrap_or(fallback_repo.as_str())
                                .to_string();
                            GitHubPrSummary {
                                number: item.number,
                                title: item.title,
                                state: item.state,
                                draft: item.draft,
                                merged: false,
                                author_login: item
                                    .user
                                    .as_ref()
                                    .map(|u| u.login.clone())
                                    .unwrap_or_default(),
                                author_avatar: item
                                    .user
                                    .as_ref()
                                    .map(|u| u.avatar_url.clone())
                                    .unwrap_or_default(),
                                repo_full_name: repo_full,
                                head_branch: String::new(),
                                base_branch: String::new(),
                                html_url: item.html_url,
                                updated_at: item.updated_at,
                                additions: 0,
                                deletions: 0,
                                changed_files: 0,
                            }
                        })
                        .collect();
                    Ok(GitHubPrPage {
                        items,
                        page: safe_page,
                        per_page: safe_per_page,
                        has_more,
                    })
                }
            };

            match fetch(tokens.access_token.clone()).await {
                Ok(res) => Ok(res),
                Err(err) if err.contains("已失效") => {
                    tokens = oauth::ensure_valid_access_token(true).await?;
                    fetch(tokens.access_token.clone()).await
                }
                Err(err) => Err(err),
            }
        }
        other => Err(format!("不支持的 PR 筛选范围：{}", other)),
    }
}

async fn fetch_pr_detail_with_token(
    access_token: &str,
    owner: &str,
    repo: &str,
    number: u64,
) -> Result<GitHubPrDetail, String> {
    let client = build_github_http_client()?;
    let auth = format!("Bearer {}", access_token);
    let base = format!("{}/repos/{}/{}", GITHUB_API_BASE, owner, repo);

    let pr_url = format!("{}/pulls/{}", base, number);
    let files_url = format!("{}/pulls/{}/files?per_page=100", base, number);
    let comments_url = format!("{}/issues/{}/comments?per_page=100", base, number);
    let review_comments_url = format!("{}/pulls/{}/comments?per_page=100", base, number);
    let reviews_url = format!("{}/pulls/{}/reviews?per_page=100", base, number);

    let req_pr = client
        .get(&pr_url)
        .header(ACCEPT, "application/vnd.github+json")
        .header("X-GitHub-Api-Version", GITHUB_API_VERSION)
        .header(AUTHORIZATION, &auth)
        .send();
    let req_files = client
        .get(&files_url)
        .header(ACCEPT, "application/vnd.github+json")
        .header("X-GitHub-Api-Version", GITHUB_API_VERSION)
        .header(AUTHORIZATION, &auth)
        .send();
    let req_comments = client
        .get(&comments_url)
        .header(ACCEPT, "application/vnd.github+json")
        .header("X-GitHub-Api-Version", GITHUB_API_VERSION)
        .header(AUTHORIZATION, &auth)
        .send();
    let req_review_comments = client
        .get(&review_comments_url)
        .header(ACCEPT, "application/vnd.github+json")
        .header("X-GitHub-Api-Version", GITHUB_API_VERSION)
        .header(AUTHORIZATION, &auth)
        .send();
    let req_reviews = client
        .get(&reviews_url)
        .header(ACCEPT, "application/vnd.github+json")
        .header("X-GitHub-Api-Version", GITHUB_API_VERSION)
        .header(AUTHORIZATION, &auth)
        .send();

    let (pr_res, files_res, comments_res, rev_res, reviews_res) = tokio::try_join!(
        req_pr,
        req_files,
        req_comments,
        req_review_comments,
        req_reviews
    )
    .map_err(|e| format!("拉取 PR 详情失败，请检查网络连接：{}", e))?;

    let pr_status = pr_res.status();
    let pr_text = pr_res
        .text()
        .await
        .map_err(|e| format!("读取 PR 详情响应失败：{}", e))?;
    if !pr_status.is_success() {
        return Err(format_github_api_error(pr_status, &pr_text, "获取 PR 详情"));
    }
    let raw_pr: RawGhPullRequest =
        serde_json::from_str(&pr_text).map_err(|e| format!("解析 PR 详情失败：{}", e))?;

    let files_status = files_res.status();
    let files_text = files_res
        .text()
        .await
        .map_err(|e| format!("读取 PR 改动文件响应失败：{}", e))?;
    if !files_status.is_success() {
        return Err(format_github_api_error(
            files_status,
            &files_text,
            "获取 PR 改动文件",
        ));
    }
    let raw_files: Vec<RawGhPrFile> =
        serde_json::from_str(&files_text).map_err(|e| format!("解析 PR 改动文件失败：{}", e))?;

    let parse_comments = |raw_list: Vec<RawGhComment>| -> Vec<GitHubPrComment> {
        raw_list
            .into_iter()
            .map(|c| GitHubPrComment {
                id: c.id,
                author_login: c.user.as_ref().map(|u| u.login.clone()).unwrap_or_default(),
                author_avatar: c
                    .user
                    .as_ref()
                    .map(|u| u.avatar_url.clone())
                    .unwrap_or_default(),
                body: c.body,
                created_at: c.created_at,
                path: c.path,
                line: c.line.or(c.original_line),
            })
            .collect()
    };

    let mut comments = if comments_res.status().is_success() {
        comments_res
            .text()
            .await
            .ok()
            .and_then(|t| serde_json::from_str::<Vec<RawGhComment>>(&t).ok())
            .map(parse_comments)
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    // 合并 PR 正式评审总评正文（/pulls/{number}/reviews），按提交时间升序排入主讨论流
    if reviews_res.status().is_success() {
        if let Some(review_summaries) = reviews_res
            .text()
            .await
            .ok()
            .and_then(|t| serde_json::from_str::<Vec<RawGhReview>>(&t).ok())
            .map(parse_pr_reviews_as_comments)
        {
            comments.extend(review_summaries);
            comments.sort_by(|a, b| a.created_at.cmp(&b.created_at));
        }
    }

    let review_comments = if rev_res.status().is_success() {
        rev_res
            .text()
            .await
            .ok()
            .and_then(|t| serde_json::from_str::<Vec<RawGhComment>>(&t).ok())
            .map(parse_comments)
            .unwrap_or_default()
    } else {
        Vec::new()
    };

    let full_name = format!("{}/{}", owner, repo);
    let summary = map_raw_pr_summary(&raw_pr, &full_name);
    let files = raw_files
        .into_iter()
        .map(|f| GitHubPrFile {
            filename: f.filename,
            status: f.status,
            additions: f.additions,
            deletions: f.deletions,
            patch: f.patch.unwrap_or_default(),
        })
        .collect();

    Ok(GitHubPrDetail {
        summary,
        body: raw_pr.body.unwrap_or_default(),
        files,
        comments,
        review_comments,
    })
}

/// 获取指定 GitHub PR 的完整详情（401 自动静默续期重试）
pub async fn get_pr_detail(owner: &str, repo: &str, number: u64) -> Result<GitHubPrDetail, String> {
    if number == 0 {
        return Err("无效的 PR 编号".to_string());
    }
    let (owner, repo) = validate_owner_repo(owner, repo)?;
    let mut tokens = oauth::ensure_valid_access_token(false).await?;
    match fetch_pr_detail_with_token(&tokens.access_token, &owner, &repo, number).await {
        Ok(detail) => Ok(detail),
        Err(err) if err.contains("已失效") => {
            tokens = oauth::ensure_valid_access_token(true).await?;
            fetch_pr_detail_with_token(&tokens.access_token, &owner, &repo, number).await
        }
        Err(err) => Err(err),
    }
}

#[derive(Debug, Deserialize)]
struct RawAiReviewPayload {
    #[serde(default)]
    summary: String,
    #[serde(default)]
    findings: Vec<RawAiReviewFinding>,
}

#[derive(Debug, Deserialize)]
struct RawAiReviewFinding {
    #[serde(default)]
    severity: String,
    #[serde(default)]
    file: String,
    #[serde(default)]
    line: Option<u32>,
    #[serde(default)]
    title: String,
    #[serde(default)]
    explanation: String,
    #[serde(default, alias = "suggested_fix", alias = "suggestedFix")]
    suggested_fix: String,
}

/// 纯函数：解析主模型返回的 AI 代码审查 JSON，并按严重等级排序（critical -> warning -> suggestion）
pub fn parse_ai_review_json(raw: &str) -> (String, Vec<AiReviewFinding>) {
    if let Some(json_str) = extract_json_object_str(raw) {
        if let Ok(parsed) = serde_json::from_str::<RawAiReviewPayload>(json_str) {
            let mut findings: Vec<AiReviewFinding> = parsed
                .findings
                .into_iter()
                .filter(|f| !f.title.trim().is_empty() || !f.explanation.trim().is_empty())
                .map(|f| {
                    let severity = match f.severity.trim().to_ascii_lowercase().as_str() {
                        "critical" | "high" | "error" => AiReviewSeverity::Critical,
                        "warning" | "medium" | "warn" => AiReviewSeverity::Warning,
                        _ => AiReviewSeverity::Suggestion,
                    };
                    AiReviewFinding {
                        severity,
                        file: f.file.trim().to_string(),
                        line: f.line.filter(|n| *n > 0),
                        title: f.title.trim().to_string(),
                        explanation: f.explanation.trim().to_string(),
                        suggested_fix: f.suggested_fix.trim().to_string(),
                    }
                })
                .collect();
            findings.sort_by_key(|f| f.severity);
            let summary = if parsed.summary.trim().is_empty() {
                format!("AI 审查完成，共发现 {} 条值得关注的建议。", findings.len())
            } else {
                parsed.summary.trim().to_string()
            };
            return (summary, findings);
        }
    }

    // 兜底：若模型输出纯文本而非严格 JSON，保留完整结论供用户阅读
    let fallback = raw.replace("\r\n", "\n").trim().to_string();
    (fallback, Vec::new())
}

fn is_noisy_lockfile_path(path: &str) -> bool {
    let base = path.rsplit('/').next().unwrap_or(path);
    matches!(
        base,
        "Cargo.lock" | "pnpm-lock.yaml" | "package-lock.json" | "yarn.lock"
    )
}

/// 调用当前预设主模型（`main_model`）对指定 PR 执行深度 AI 代码审查
pub async fn ai_review_pr(
    owner: &str,
    repo: &str,
    number: u64,
    focus_prompt: Option<&str>,
) -> Result<AiPrReviewResult, String> {
    let detail = get_pr_detail(owner, repo, number).await?;
    if detail.files.is_empty() {
        return Err("该 PR 没有可审查的文件变更".to_string());
    }

    let cfg = crate::infra::config::config::load_config();
    let agent_cfg = cfg.active_config();
    if agent_cfg.api_key.trim().is_empty() {
        return Err("尚未配置模型 API Key，请先在「设置 -> 模型预设」中配置".to_string());
    }
    let model = if !agent_cfg.main_model.trim().is_empty() {
        agent_cfg.main_model.trim().to_string()
    } else if !agent_cfg.utility_model.trim().is_empty() {
        agent_cfg.utility_model.trim().to_string()
    } else {
        return Err("当前模型预设未配置可用主模型".to_string());
    };

    let mut prompt_sections = Vec::new();
    prompt_sections.push(format!(
        "### PR 元信息\n仓库：{}\n编号：#{}\n标题：{}\n分支：{} -> {}\n变更统计：{} 个文件（+{} / -{}）",
        detail.summary.repo_full_name,
        detail.summary.number,
        detail.summary.title,
        detail.summary.head_branch,
        detail.summary.base_branch,
        detail.summary.changed_files,
        detail.summary.additions,
        detail.summary.deletions
    ));
    if !detail.body.trim().is_empty() {
        prompt_sections.push(format!(
            "### PR 描述\n{}",
            truncate_utf8(detail.body.trim(), 2_400)
        ));
    }
    if let Some(focus) = focus_prompt.map(str::trim).filter(|s| !s.is_empty()) {
        prompt_sections.push(format!("### 审查者特别关注点\n{}", focus));
    }

    let file_index: Vec<String> = detail
        .files
        .iter()
        .map(|f| {
            format!(
                "- [{}] {} (+{} / -{})",
                f.status, f.filename, f.additions, f.deletions
            )
        })
        .collect();
    prompt_sections.push(format!("### 变更文件总览\n{}", file_index.join("\n")));

    let mut diffs_buf = String::new();
    for file in &detail.files {
        if is_noisy_lockfile_path(&file.filename) || file.patch.trim().is_empty() {
            continue;
        }
        diffs_buf.push_str(&format!(
            "\n\n--- 文件：{} ({}) ---\n{}",
            file.filename, file.status, file.patch
        ));
    }
    if !diffs_buf.is_empty() {
        prompt_sections.push(format!(
            "### 逐文件代码 Diff\n{}",
            truncate_utf8(&diffs_buf, MAX_AI_REVIEW_DIFF_BYTES)
        ));
    }

    let user_prompt = prompt_sections.join("\n\n");
    let client = api_client::build_utility_client();
    let endpoint = api_client::LlmEndpoint {
        client: &client,
        url: &agent_cfg.base_url,
        api_key: &agent_cfg.api_key,
        api_format: agent_cfg.api_format_enum(),
    };

    let completion = api_client::call_llm_simple(
        endpoint,
        &model,
        AI_REVIEW_SYSTEM_PROMPT,
        &user_prompt,
        2_600,
    )
    .await
    .map_err(|e| format!("调用主模型执行 AI 代码审查失败：{}", e))?;

    let (summary, findings) = parse_ai_review_json(&completion.text);
    Ok(AiPrReviewResult {
        summary,
        findings,
        model,
    })
}

/// 纯函数：从 unified diff 补丁中提取全部右侧（新文件）可锚定行级评论的有效行号集合
pub fn extract_diff_right_lines(patch: &str) -> HashSet<u32> {
    let mut lines = HashSet::new();
    let mut new_num: u32 = 0;
    let mut in_hunk = false;

    for raw_line in patch.lines() {
        if let Some(rest) = raw_line.strip_prefix("@@ ") {
            if let Some((_, after_plus)) = rest.split_once('+') {
                let num_str: String = after_plus
                    .chars()
                    .take_while(|c| c.is_ascii_digit())
                    .collect();
                if let Ok(start) = num_str.parse::<u32>() {
                    new_num = start;
                    in_hunk = true;
                }
            }
            continue;
        }
        if !in_hunk {
            continue;
        }
        if raw_line.starts_with('+') {
            lines.insert(new_num);
            new_num = new_num.saturating_add(1);
        } else if raw_line.starts_with('-') || raw_line.starts_with('\\') {
            // 删除行或无尾换行提示不推进新文件行号
        } else {
            // 上下文行同样存在于右侧文件，可锚定行级评论
            lines.insert(new_num);
            new_num = new_num.saturating_add(1);
        }
    }
    lines
}

/// 向 GitHub Pull Request 提交审查意见（支持 COMMENT / APPROVE / REQUEST_CHANGES 及行级评论）
///
/// 对不在 Diff Hunk 范围内的行级评论，自动降级折叠到 Review 总评正文中，避免触发 GitHub 422 校验失败。
pub async fn submit_pr_review(
    owner: &str,
    repo: &str,
    number: u64,
    event: &str,
    body: &str,
    inline_comments: Vec<GitHubInlineReviewComment>,
) -> Result<(), String> {
    if number == 0 {
        return Err("无效的 PR 编号".to_string());
    }
    let (owner, repo) = validate_owner_repo(owner, repo)?;
    let clean_event = match event.trim().to_ascii_uppercase().as_str() {
        "COMMENT" => "COMMENT",
        "APPROVE" => "APPROVE",
        "REQUEST_CHANGES" => "REQUEST_CHANGES",
        other => return Err(format!("不支持的评审操作类型：{}", other)),
    };

    let mut tokens = oauth::ensure_valid_access_token(false).await?;
    if !tokens.has_scope("repo") {
        return Err("当前 GitHub 登录未包含 repo 仓库读写权限，无法提交 PR 评审".to_string());
    }

    // 若携带行级评论，先比对 PR 文件 Diff 有效行集合，区分可锚定行级评论与需折叠至正文的评论
    let mut valid_inline: Vec<serde_json::Value> = Vec::new();
    let mut folded_notes: Vec<String> = Vec::new();

    if !inline_comments.is_empty() {
        let valid_lines_by_file: std::collections::HashMap<String, HashSet<u32>> =
            match fetch_pr_detail_with_token(&tokens.access_token, &owner, &repo, number).await {
                Ok(detail) => detail
                    .files
                    .into_iter()
                    .map(|f| {
                        let set = extract_diff_right_lines(&f.patch);
                        (f.filename, set)
                    })
                    .collect(),
                Err(_) => std::collections::HashMap::new(),
            };

        for item in inline_comments {
            let clean_path = item.path.trim();
            let clean_body = item.body.trim();
            if clean_body.is_empty() {
                continue;
            }
            let can_anchor = item.line > 0
                && valid_lines_by_file
                    .get(clean_path)
                    .map(|s| s.contains(&item.line))
                    .unwrap_or(false);
            if can_anchor {
                valid_inline.push(serde_json::json!({
                    "path": clean_path,
                    "line": item.line,
                    "side": "RIGHT",
                    "body": clean_body,
                }));
            } else {
                let loc = if !clean_path.is_empty() && item.line > 0 {
                    format!("`{}:{}`", clean_path, item.line)
                } else if !clean_path.is_empty() {
                    format!("`{}`", clean_path)
                } else {
                    "整体改动".to_string()
                };
                folded_notes.push(format!("- **{}**：{}", loc, clean_body));
            }
        }
    }

    let mut final_body = body.trim().to_string();
    if !folded_notes.is_empty() {
        if !final_body.is_empty() {
            final_body.push_str("\n\n");
        }
        final_body.push_str("### 补充文件审查意见\n");
        final_body.push_str(&folded_notes.join("\n"));
    }

    if clean_event != "APPROVE" && final_body.is_empty() && valid_inline.is_empty() {
        return Err("请填写评审意见或至少勾选一条审查发现后再提交".to_string());
    }

    let mut payload = serde_json::json!({
        "event": clean_event,
        "body": final_body,
    });
    if !valid_inline.is_empty() {
        payload["comments"] = serde_json::Value::Array(valid_inline);
    }

    let url = format!(
        "{}/repos/{}/{}/pulls/{}/reviews",
        GITHUB_API_BASE, owner, repo, number
    );

    let post_once = |token: String| {
        let u = url.clone();
        let p = payload.clone();
        async move {
            let client = build_github_http_client()?;
            let resp = client
                .post(&u)
                .header(ACCEPT, "application/vnd.github+json")
                .header("X-GitHub-Api-Version", GITHUB_API_VERSION)
                .header(AUTHORIZATION, format!("Bearer {}", token))
                .json(&p)
                .send()
                .await
                .map_err(|e| format!("提交 GitHub PR 评审失败：{}", e))?;
            let status = resp.status();
            let text = resp
                .text()
                .await
                .map_err(|e| format!("读取 PR 评审响应失败：{}", e))?;
            if !status.is_success() {
                return Err(format_github_api_error(status, &text, "提交 PR 评审"));
            }
            Ok(())
        }
    };

    match post_once(tokens.access_token.clone()).await {
        Ok(()) => Ok(()),
        Err(err) if err.contains("已失效") => {
            tokens = oauth::ensure_valid_access_token(true).await?;
            post_once(tokens.access_token.clone()).await
        }
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_pr_reviews_filters_empty_bodies_and_tags_states() {
        let raw = r#"[
            {"id": 101, "user": {"login": "myismu", "avatar_url": ""}, "body": "   ", "state": "COMMENTED", "submitted_at": "2026-12-02T05:00:00Z"},
            {"id": 102, "user": {"login": "myismu", "avatar_url": ""}, "body": "总体没问题", "state": "COMMENTED", "submitted_at": "2026-12-02T05:10:00Z"},
            {"id": 103, "user": {"login": "reviewer", "avatar_url": ""}, "body": "LGTM", "state": "APPROVED", "submitted_at": "2026-12-02T05:20:00Z"},
            {"id": 104, "user": {"login": "reviewer", "avatar_url": ""}, "body": "请补充单测", "state": "CHANGES_REQUESTED", "submitted_at": "2026-12-02T05:30:00Z"}
        ]"#;
        let parsed: Vec<RawGhReview> = serde_json::from_str(raw).unwrap();
        let items = parse_pr_reviews_as_comments(parsed);
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].body, "[评审总评] 总体没问题");
        assert_eq!(items[1].body, "[已批准] LGTM");
        assert_eq!(items[2].body, "[请求修改] 请补充单测");
        assert_eq!(items[0].created_at, "2026-12-02T05:10:00Z");
        assert!(items.iter().all(|c| c.path.is_none() && c.line.is_none()));
    }

    #[test]
    fn parse_repo_full_name_validates_owner_and_repo() {
        assert_eq!(
            parse_repo_full_name("  myismu/JarvisAgent  ").unwrap(),
            ("myismu".to_string(), "JarvisAgent".to_string())
        );
        assert!(parse_repo_full_name("").is_err());
        assert!(parse_repo_full_name("JarvisAgent").is_err());
        assert!(parse_repo_full_name("../evil/repo").is_err());
        assert!(parse_repo_full_name("myismu/repo with space").is_err());
    }

    #[test]
    fn build_repo_pr_search_query_scopes_to_current_repository() {
        assert_eq!(
            build_repo_pr_search_query("created", "myismu", "JarvisAgent", "myismu").unwrap(),
            "repo:myismu/JarvisAgent is:pr is:open author:myismu"
        );
        assert_eq!(
            build_repo_pr_search_query("review_requested", "myismu", "JarvisAgent", "reviewer")
                .unwrap(),
            "repo:myismu/JarvisAgent is:pr is:open review-requested:reviewer"
        );
        assert!(build_repo_pr_search_query("created", "myismu", "JarvisAgent", "  ").is_err());
        assert!(build_repo_pr_search_query("unknown", "myismu", "JarvisAgent", "myismu").is_err());
    }
}
