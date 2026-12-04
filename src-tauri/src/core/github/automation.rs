//! # github/automation.rs — GitHub Issues、Actions CI 监控排错与 Release 发版模块
//!
//! 负责第三阶段研发自动化三大云端接口与本地协同编排：
//! 1. Issues 列表（自动过滤 PR 条目）与详情读取、规范开发分支命名推导；
//! 2. GitHub Actions Workflow Runs 查询与失败 Job 尾部错误日志提取；
//! 3. 基于本地 Tag 区间提交记录调用辅助模型生成发版日志（Changelog）并一键发布 GitHub Release。
//!
//! ## Key Exports
//! - `suggest_issue_branch_name()`: 根据 Issue 编号与标签推导规范分支名（`fix/issue-N` 或 `feat/issue-N`）
//! - `list_issues()` / `get_issue_detail()` / `list_repo_labels()` / `create_issue()`: 拉取仓库 Issue 列表、详情、真实标签与一键创建 Issue
//! - `parse_issue_draft_json()` / `generate_issue_draft()`: 调用辅助模型将简短想法扩写为结构化 Issue 草稿
//! - `list_workflow_runs()` / `list_workflow_jobs()` / `cancel_workflow_run()` / `get_failed_job_logs()` / `tail_utf8_lines()`: 查询 CI 运行态、作业步骤明细、取消运行与提取尾部关键报错日志
//! - `generate_release_notes()` / `create_release()` / `parse_release_notes_json()`: AI 起草发版日志与发布 Release
//!
//! ## Dependencies
//! - Internal: `crate::core::git`, `crate::infra::config::config`, `crate::infra::llm::api_client`, `super::client`, `super::oauth`, `super::pr`, `super::types`
//! - External: `reqwest`, `serde`, `serde_json`, `tokio`

use std::path::Path;

use reqwest::header::{ACCEPT, AUTHORIZATION};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};

use crate::core::git;
use crate::infra::llm::api_client;

use super::client::{
    build_github_http_client, format_github_api_error, GITHUB_API_BASE, GITHUB_API_VERSION,
};
use super::oauth;
use super::pr::validate_owner_repo;
use super::types::{
    GitHubFailedJobLog, GitHubIssueDetail, GitHubIssueDraft, GitHubIssueLabel, GitHubIssuePage,
    GitHubIssueSummary, GitHubJobLog, GitHubPrComment, GitHubReleaseNotesDraft,
    GitHubReleaseResult, GitHubWorkflowJob, GitHubWorkflowJobStep, GitHubWorkflowRun,
};

const MAX_RELEASE_LOG_BYTES: usize = 12_000;
const MAX_CI_LOG_TAIL_BYTES: usize = 10_000;
/// 界面原位查看单个 Actions 作业日志的保留上限（256KB，可完整覆盖数千行终端日志）
const MAX_JOB_LOG_VIEW_BYTES: usize = 256 * 1024;

const ISSUE_DRAFT_SYSTEM_PROMPT: &str = "你是资深技术产品经理与研发架构师，请将用户提供的简短问题或需求想法整理为规范、可直接交给工程师或 AI 代理执行的中文 GitHub Issue。\n\
规则：\n\
1. 根据传入的 Issue 起草模板组织清晰的 Markdown 正文：\n\
   - bug（缺陷）：按「## 问题描述」「## 复现步骤」「## 预期与实际行为」「## 验收标准」组织；\n\
   - feature（新功能）：按「## 需求背景」「## 目标方案」「## 验收标准」组织；\n\
   - improvement（优化改进）：按「## 现状与痛点」「## 优化方案」「## 验收标准」组织。\n\
2. 标题简洁明确，必要时可带语义前缀（如 fix: / feat: / refactor:），总长度控制在 60 字以内。\n\
3. 标签推荐：如果输入中提供了「仓库现有标签」，优先从中挑选最贴合的 1 到 3 个标签并保持精确原名；若仓库暂无匹配标签，则可返回空数组或推荐 1 到 2 个通用标签（如 bug、enhancement、documentation）。\n\
4. 严禁编造不存在的文件路径或日志，对用户未提供的细节可留出简明待补充项。\n\
5. 禁止使用任何 emoji 符号，禁止用 Markdown 代码围栏包裹整个输出。\n\
6. 严格输出单个 JSON 对象：\n\
{\n\
  \"title\": \"简明清晰的 Issue 标题\",\n\
  \"body\": \"结构化 Markdown 正文\",\n\
  \"labels\": [\"bug\"]\n\
}";

const RELEASE_NOTES_SYSTEM_PROMPT: &str = "你是资深版本发布经理，请根据两个 Git 标签之间的提交记录与改动统计，撰写清晰、易读的中文 GitHub Release 发版日志（Changelog）。\n\
规则：\n\
1. 按「## 新增功能」「## 问题修复」「## 优化与调整」按需分组（没有该类改动则省略对应分组）。\n\
2. 用面向用户和开发者的清晰语言归纳每条亮点，避免机械复制无意义的临时提交。\n\
3. 禁止使用任何 emoji 符号，禁止用 Markdown 代码围栏包裹整个输出。\n\
4. 严格输出单个 JSON 对象：\n\
{\n\
  \"title\": \"发版标题（例如 v0.9.2 - GitHub 工作台升级）\",\n\
  \"body\": \"Markdown 发版说明正文\"\n\
}";

/// 纯函数：根据 Issue 编号与标签推导规范本地分支名（含 bug/fix/defect 标签用 `fix/issue-N`，否则 `feat/issue-N`）
pub fn suggest_issue_branch_name(number: u64, labels: &[GitHubIssueLabel]) -> String {
    let is_bug = labels.iter().any(|l| {
        let lower = l.name.to_ascii_lowercase();
        lower.contains("bug")
            || lower.contains("fix")
            || lower.contains("defect")
            || lower.contains("hotfix")
            || lower.contains("缺陷")
            || lower.contains("故障")
    });
    if is_bug {
        format!("fix/issue-{}", number)
    } else {
        format!("feat/issue-{}", number)
    }
}

/// 纯函数：安全提取大段 CI 日志的尾部若干字节（按 UTF-8 字符边界与换行对齐，避免截断半个汉字或乱码）
pub fn tail_utf8_lines(raw: &str, max_bytes: usize) -> String {
    let (content, truncated) = slice_job_log_tail(raw, max_bytes);
    if !truncated {
        return content;
    }
    format!("... (日志过长，以下为最后关键输出)\n{}", content)
}

/// 纯函数：按字节上限安全截断作业原始日志（统一 LF 换行、UTF-8 边界与行首对齐），返回 `(文本, 是否发生截断)`
pub fn slice_job_log_tail(raw: &str, max_bytes: usize) -> (String, bool) {
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    if normalized.len() <= max_bytes {
        return (normalized.trim_end().to_string(), false);
    }
    let mut start = normalized.len().saturating_sub(max_bytes);
    while start < normalized.len() && !normalized.is_char_boundary(start) {
        start += 1;
    }
    // 尽量对齐到下一行行首，确保首行完整可读
    if let Some(nl) = normalized[start..].find('\n') {
        start = (start + nl + 1).min(normalized.len());
    }
    (normalized[start..].trim_end().to_string(), true)
}

fn validate_tag_arg(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('-')
        || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err("非法的 Git 标签名称".to_string());
    }
    Ok(trimmed.to_string())
}

#[derive(Debug, Deserialize)]
struct RawGhUser {
    login: String,
    #[serde(default)]
    avatar_url: String,
}

#[derive(Debug, Deserialize)]
struct RawGhLabel {
    name: String,
    #[serde(default)]
    color: String,
    #[serde(default)]
    description: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawGhIssue {
    number: u64,
    title: String,
    state: String,
    #[serde(default)]
    body: Option<String>,
    user: Option<RawGhUser>,
    #[serde(default)]
    assignees: Vec<RawGhUser>,
    #[serde(default)]
    labels: Vec<RawGhLabel>,
    #[serde(default)]
    comments: u32,
    html_url: String,
    updated_at: String,
    /// GitHub `/issues` 接口会同时返回 PR，需通过此字段存在与否过滤
    #[serde(default)]
    pull_request: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
struct RawGhIssueComment {
    id: u64,
    user: Option<RawGhUser>,
    #[serde(default)]
    body: String,
    created_at: String,
}

fn map_gh_label(raw: &RawGhLabel) -> GitHubIssueLabel {
    let description = raw
        .description
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    GitHubIssueLabel {
        name: raw.name.clone(),
        color: raw.color.clone(),
        description,
    }
}

fn map_issue_summary(raw: &RawGhIssue) -> GitHubIssueSummary {
    let labels: Vec<GitHubIssueLabel> = raw.labels.iter().map(map_gh_label).collect();
    let suggested_branch = suggest_issue_branch_name(raw.number, &labels);
    GitHubIssueSummary {
        number: raw.number,
        title: raw.title.clone(),
        state: raw.state.clone(),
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
        assignees: raw.assignees.iter().map(|u| u.login.clone()).collect(),
        labels,
        comments_count: raw.comments,
        html_url: raw.html_url.clone(),
        updated_at: raw.updated_at.clone(),
        suggested_branch,
    }
}

/// 分页拉取指定仓库的 GitHub Issues 列表（自动剔除 PR 条目，支持按 state / assignee 筛选与无限滚动续载）
///
/// 若当前页原始数据全部为 PR 导致过滤后为空且远端仍有后续页，自动向前探查最多 3 页，
/// 防止 PR 活跃的大仓首屏出现“假空列表”，并回传实际推进后的末页页码供前端继续滚动加载。
pub async fn list_issues(
    owner: &str,
    repo: &str,
    state: Option<&str>,
    assignee: Option<&str>,
    page: Option<u32>,
    per_page: Option<u32>,
) -> Result<GitHubIssuePage, String> {
    let (owner, repo) = validate_owner_repo(owner, repo)?;
    let clean_state = match state.map(str::trim).unwrap_or("open") {
        "closed" => "closed",
        "all" => "all",
        _ => "open",
    };
    let clean_assignee = assignee
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let start_page = page.unwrap_or(1).max(1);
    let safe_per_page = per_page.unwrap_or(30).clamp(1, 100);

    let mut tokens = oauth::ensure_valid_access_token(false).await?;
    let url = format!("{}/repos/{}/{}/issues", GITHUB_API_BASE, owner, repo);

    let fetch_page = |token: String, target_page: u32| {
        let u = url.clone();
        let st = clean_state.to_string();
        let assig = clean_assignee.clone();
        let pg = target_page.to_string();
        let pp = safe_per_page.to_string();
        async move {
            let client = build_github_http_client()?;
            let mut req = client
                .get(&u)
                .query(&[
                    ("state", st.as_str()),
                    ("sort", "updated"),
                    ("direction", "desc"),
                    ("page", pg.as_str()),
                    ("per_page", pp.as_str()),
                ])
                .header(ACCEPT, "application/vnd.github+json")
                .header("X-GitHub-Api-Version", GITHUB_API_VERSION)
                .header(AUTHORIZATION, format!("Bearer {}", token));
            if let Some(ref a) = assig {
                req = req.query(&[("assignee", a.as_str())]);
            }
            let resp = req
                .send()
                .await
                .map_err(|e| format!("拉取 GitHub Issues 列表失败：{}", e))?;
            let status = resp.status();
            let text = resp
                .text()
                .await
                .map_err(|e| format!("读取 GitHub Issues 响应失败：{}", e))?;
            if !status.is_success() {
                return Err(format_github_api_error(status, &text, "获取 Issues 列表"));
            }
            let raw: Vec<RawGhIssue> = serde_json::from_str(&text)
                .map_err(|e| format!("解析 GitHub Issues 列表失败：{}", e))?;
            // 必须以过滤 PR 前的原始条数判断是否还有下一页，避免某页混入大量 PR 时误判已到底
            let has_more = raw.len() >= safe_per_page as usize;
            let items: Vec<GitHubIssueSummary> = raw
                .iter()
                .filter(|item| item.pull_request.is_none())
                .map(map_issue_summary)
                .collect();
            Ok((items, has_more))
        }
    };

    const MAX_PR_ONLY_SKIPS: u32 = 3;
    let mut current_page = start_page;
    for attempt in 0..MAX_PR_ONLY_SKIPS {
        let (items, has_more) = match fetch_page(tokens.access_token.clone(), current_page).await {
            Ok(res) => res,
            Err(err) if err.contains("已失效") => {
                tokens = oauth::ensure_valid_access_token(true).await?;
                fetch_page(tokens.access_token.clone(), current_page).await?
            }
            Err(err) => return Err(err),
        };
        if !items.is_empty() || !has_more || attempt + 1 >= MAX_PR_ONLY_SKIPS {
            return Ok(GitHubIssuePage {
                items,
                page: current_page,
                per_page: safe_per_page,
                has_more,
            });
        }
        current_page = current_page.saturating_add(1);
    }

    Ok(GitHubIssuePage {
        items: Vec::new(),
        page: current_page,
        per_page: safe_per_page,
        has_more: false,
    })
}

/// 读取单条 GitHub Issue 的完整正文与评论讨论
pub async fn get_issue_detail(
    owner: &str,
    repo: &str,
    number: u64,
) -> Result<GitHubIssueDetail, String> {
    if number == 0 {
        return Err("无效的 Issue 编号".to_string());
    }
    let (owner, repo) = validate_owner_repo(owner, repo)?;
    let mut tokens = oauth::ensure_valid_access_token(false).await?;

    let fetch = |token: String| {
        let o = owner.clone();
        let r = repo.clone();
        async move {
            let client = build_github_http_client()?;
            let auth = format!("Bearer {}", token);
            let issue_url = format!("{}/repos/{}/{}/issues/{}", GITHUB_API_BASE, o, r, number);
            let comments_url = format!(
                "{}/repos/{}/{}/issues/{}/comments?per_page=100",
                GITHUB_API_BASE, o, r, number
            );

            let req_issue = client
                .get(&issue_url)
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

            let (issue_res, comments_res) = tokio::try_join!(req_issue, req_comments)
                .map_err(|e| format!("拉取 Issue 详情失败：{}", e))?;

            let st = issue_res.status();
            let text = issue_res
                .text()
                .await
                .map_err(|e| format!("读取 Issue 详情响应失败：{}", e))?;
            if !st.is_success() {
                return Err(format_github_api_error(st, &text, "获取 Issue 详情"));
            }
            let raw: RawGhIssue =
                serde_json::from_str(&text).map_err(|e| format!("解析 Issue 详情失败：{}", e))?;
            if raw.pull_request.is_some() {
                return Err(format!("#{} 是 Pull Request，请在「审查」分页查看", number));
            }

            let comments = if comments_res.status().is_success() {
                comments_res
                    .text()
                    .await
                    .ok()
                    .and_then(|t| serde_json::from_str::<Vec<RawGhIssueComment>>(&t).ok())
                    .map(|list| {
                        list.into_iter()
                            .map(|c| GitHubPrComment {
                                id: c.id,
                                author_login: c
                                    .user
                                    .as_ref()
                                    .map(|u| u.login.clone())
                                    .unwrap_or_default(),
                                author_avatar: c
                                    .user
                                    .as_ref()
                                    .map(|u| u.avatar_url.clone())
                                    .unwrap_or_default(),
                                body: c.body,
                                created_at: c.created_at,
                                path: None,
                                line: None,
                            })
                            .collect()
                    })
                    .unwrap_or_default()
            } else {
                Vec::new()
            };

            Ok(GitHubIssueDetail {
                summary: map_issue_summary(&raw),
                body: raw.body.unwrap_or_default(),
                comments,
            })
        }
    };

    match fetch(tokens.access_token.clone()).await {
        Ok(detail) => Ok(detail),
        Err(err) if err.contains("已失效") => {
            tokens = oauth::ensure_valid_access_token(true).await?;
            fetch(tokens.access_token.clone()).await
        }
        Err(err) => Err(err),
    }
}

/// 纯函数：解析 GitHub `/repos/{owner}/{repo}/labels` 响应（过滤空白名称并清洗可选说明）
pub(super) fn parse_repo_labels_json(text: &str) -> Result<Vec<GitHubIssueLabel>, String> {
    let raw: Vec<RawGhLabel> =
        serde_json::from_str(text).map_err(|e| format!("解析 GitHub 仓库标签列表失败：{}", e))?;
    Ok(raw
        .iter()
        .filter(|l| !l.name.trim().is_empty())
        .map(map_gh_label)
        .collect())
}

/// 拉取指定 GitHub 仓库当前真实配置的全部标签（含颜色码与说明，401 自动静默续期重试一次）
pub async fn list_repo_labels(owner: &str, repo: &str) -> Result<Vec<GitHubIssueLabel>, String> {
    let (owner, repo) = validate_owner_repo(owner, repo)?;
    let mut tokens = oauth::ensure_valid_access_token(false).await?;
    let url = format!(
        "{}/repos/{}/{}/labels?per_page=100",
        GITHUB_API_BASE, owner, repo
    );

    let fetch = |token: String| {
        let u = url.clone();
        async move {
            let client = build_github_http_client()?;
            let resp = client
                .get(&u)
                .header(ACCEPT, "application/vnd.github+json")
                .header("X-GitHub-Api-Version", GITHUB_API_VERSION)
                .header(AUTHORIZATION, format!("Bearer {}", token))
                .send()
                .await
                .map_err(|e| format!("拉取 GitHub 仓库标签失败：{}", e))?;
            let status = resp.status();
            let text = resp
                .text()
                .await
                .map_err(|e| format!("读取仓库标签响应失败：{}", e))?;
            if !status.is_success() {
                return Err(format_github_api_error(status, &text, "获取仓库标签"));
            }
            parse_repo_labels_json(&text)
        }
    };

    match fetch(tokens.access_token.clone()).await {
        Ok(list) => Ok(list),
        Err(err) if err.contains("已失效") => {
            tokens = oauth::ensure_valid_access_token(true).await?;
            fetch(tokens.access_token.clone()).await
        }
        Err(err) => Err(err),
    }
}

/// 清洗并按忽略大小写去重 Issue 标签列表（保留原始输入顺序并限制上限）
pub(super) fn clean_issue_labels(labels: Vec<String>, max_count: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in labels {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !out.iter().any(|item| item.eq_ignore_ascii_case(trimmed)) {
            out.push(trimmed.to_string());
            if out.len() >= max_count {
                break;
            }
        }
    }
    out
}

fn normalize_issue_kind(kind: &str) -> &'static str {
    match kind.trim().to_ascii_lowercase().as_str() {
        "bug" => "bug",
        "improvement" => "improvement",
        _ => "feature",
    }
}

fn default_labels_for_kind(kind: &str) -> Vec<String> {
    match normalize_issue_kind(kind) {
        "bug" => vec!["bug".to_string()],
        "feature" | "improvement" => vec!["enhancement".to_string()],
        _ => Vec::new(),
    }
}

#[derive(Debug, Deserialize)]
struct RawIssueDraftJson {
    title: Option<String>,
    body: Option<String>,
    labels: Option<Vec<String>>,
}

/// 纯函数：解析大模型返回的 Issue 草稿 JSON（解析失败时回退为兜底标题 + 纯文本正文 + 类型默认标签）
pub fn parse_issue_draft_json(
    raw: &str,
    fallback_title: &str,
    kind: &str,
) -> (String, String, Vec<String>) {
    let trimmed = raw.trim();
    let unfenced = if let Some(rest) = trimmed.strip_prefix("```") {
        let body = rest.split_once('\n').map(|(_, b)| b).unwrap_or(rest);
        body.trim_end().strip_suffix("```").unwrap_or(body).trim()
    } else {
        trimmed
    };

    if let (Some(start), Some(end)) = (unfenced.find('{'), unfenced.rfind('}')) {
        if end > start {
            if let Ok(parsed) = serde_json::from_str::<RawIssueDraftJson>(&unfenced[start..=end]) {
                let title = parsed
                    .title
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| fallback_title.to_string());
                let body = parsed
                    .body
                    .map(|s| s.replace("\r\n", "\n").trim().to_string())
                    .unwrap_or_default();
                let cleaned_labels = clean_issue_labels(parsed.labels.unwrap_or_default(), 5);
                let labels = if cleaned_labels.is_empty() {
                    default_labels_for_kind(kind)
                } else {
                    cleaned_labels
                };
                return (title, body, labels);
            }
        }
    }

    (
        fallback_title.to_string(),
        unfenced.replace("\r\n", "\n").trim().to_string(),
        default_labels_for_kind(kind),
    )
}

/// 调用辅助模型将用户的简短想法扩写为结构化 GitHub Issue 标题、正文与推荐标签
pub async fn generate_issue_draft(
    working_dir: Option<&Path>,
    raw_idea: &str,
    kind: &str,
    available_labels: Option<&[String]>,
) -> Result<GitHubIssueDraft, String> {
    let clean_idea = raw_idea.trim();
    if clean_idea.is_empty() {
        return Err("请先输入简短的问题描述或需求想法".to_string());
    }
    let clean_kind = normalize_issue_kind(kind);

    // 可选采集当前仓库与分支上下文（非 Git 目录或无远程时静默忽略，绝不阻断起草）
    let repo_context = if let Some(dir) = working_dir {
        let dir_buf = dir.to_path_buf();
        tokio::task::spawn_blocking(move || {
            let mut lines: Vec<String> = Vec::new();
            if let Ok(Some(repo_ref)) = super::pr::parse_repo_from_dir(&dir_buf) {
                lines.push(format!("目标仓库：{}", repo_ref.full_name));
            }
            if let Ok(summary) = git::get_repo_summary(&dir_buf) {
                if !summary.branch.trim().is_empty() {
                    lines.push(format!("当前本地分支：{}", summary.branch.trim()));
                }
            }
            lines.join("\n")
        })
        .await
        .unwrap_or_default()
    } else {
        String::new()
    };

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

    let kind_label = match clean_kind {
        "bug" => "bug（缺陷）",
        "improvement" => "improvement（优化改进）",
        _ => "feature（新功能）",
    };
    let mut user_sections = vec![format!("### Issue 起草模板\n{}", kind_label)];
    if !repo_context.trim().is_empty() {
        user_sections.push(format!("### 仓库上下文\n{}", repo_context.trim()));
    }
    let cleaned_available = clean_issue_labels(available_labels.unwrap_or_default().to_vec(), 50);
    if !cleaned_available.is_empty() {
        user_sections.push(format!(
            "### 仓库现有标签（请优先从中精确选取）\n{}",
            cleaned_available.join(", ")
        ));
    }
    user_sections.push(format!("### 用户的原始描述\n{}", clean_idea));
    let user_prompt = format!(
        "请根据以下信息起草一条规范的 GitHub Issue：\n\n{}",
        user_sections.join("\n\n")
    );

    let completion = api_client::call_llm_simple(
        endpoint,
        &model,
        ISSUE_DRAFT_SYSTEM_PROMPT,
        &user_prompt,
        1_100,
    )
    .await
    .map_err(|e| format!("调用模型起草 Issue 失败：{}", e))?;

    let fallback_title: String = clean_idea
        .lines()
        .next()
        .unwrap_or("新 Issue")
        .trim()
        .chars()
        .take(60)
        .collect();
    let (title, body, raw_labels) =
        parse_issue_draft_json(&completion.text, &fallback_title, clean_kind);

    // 若已传入当前仓库真实标签，将 AI 推荐标签的大小写对齐到仓库原名（避免重复建出仅大小写不同的标签）
    let suggested_labels = if cleaned_available.is_empty() {
        raw_labels
    } else {
        raw_labels
            .into_iter()
            .map(|lb| {
                cleaned_available
                    .iter()
                    .find(|existing| existing.eq_ignore_ascii_case(&lb))
                    .cloned()
                    .unwrap_or(lb)
            })
            .collect()
    };

    Ok(GitHubIssueDraft {
        title,
        body,
        suggested_labels,
        model,
    })
}

/// 在指定 GitHub 仓库中创建新 Issue（校验 repo 权限，支持标签与指派给当前登录账号，401 自动续期重试一次）
pub async fn create_issue(
    owner: &str,
    repo: &str,
    title: &str,
    body: &str,
    labels: Vec<String>,
    assign_to_self: bool,
) -> Result<GitHubIssueSummary, String> {
    let (owner, repo) = validate_owner_repo(owner, repo)?;
    let clean_title = title.trim().to_string();
    if clean_title.is_empty() {
        return Err("Issue 标题不能为空".to_string());
    }
    let clean_body = body.replace("\r\n", "\n").trim().to_string();
    let clean_labels = clean_issue_labels(labels, 10);

    let mut tokens = oauth::ensure_valid_access_token(false).await?;
    if !tokens.has_scope("repo") {
        return Err(
            "当前 GitHub 登录未包含 repo 仓库读写权限，无法创建 Issue，请在设置 -> 账号中重新授权"
                .to_string(),
        );
    }

    // 若勾选「指派给我」，优先读取本地缓存的当前用户名，缺失时自动回源并落盘
    let assignees = if assign_to_self {
        super::ensure_cached_login()
            .await
            .ok()
            .into_iter()
            .collect::<Vec<String>>()
    } else {
        Vec::new()
    };

    #[derive(Serialize)]
    struct CreateIssuePayload<'a> {
        title: &'a str,
        body: &'a str,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        labels: &'a Vec<String>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        assignees: &'a Vec<String>,
    }

    let payload = CreateIssuePayload {
        title: &clean_title,
        body: &clean_body,
        labels: &clean_labels,
        assignees: &assignees,
    };
    let url = format!("{}/repos/{}/{}/issues", GITHUB_API_BASE, owner, repo);

    let post_once = |token: String| {
        let u = url.clone();
        let json_val = serde_json::to_value(&payload).unwrap_or_default();
        async move {
            let client = build_github_http_client()?;
            let resp = client
                .post(&u)
                .header(ACCEPT, "application/vnd.github+json")
                .header("X-GitHub-Api-Version", GITHUB_API_VERSION)
                .header(AUTHORIZATION, format!("Bearer {}", token))
                .json(&json_val)
                .send()
                .await
                .map_err(|e| format!("创建 GitHub Issue 失败：{}", e))?;
            let status = resp.status();
            let text = resp
                .text()
                .await
                .map_err(|e| format!("读取创建 Issue 响应失败：{}", e))?;
            if !status.is_success() {
                return Err(format_github_api_error(status, &text, "创建 GitHub Issue"));
            }
            let raw: RawGhIssue = serde_json::from_str(&text)
                .map_err(|e| format!("解析创建 Issue 响应失败：{}", e))?;
            Ok(map_issue_summary(&raw))
        }
    };

    match post_once(tokens.access_token.clone()).await {
        Ok(summary) => Ok(summary),
        Err(err) if err.contains("已失效") => {
            tokens = oauth::ensure_valid_access_token(true).await?;
            post_once(tokens.access_token.clone()).await
        }
        Err(err) => Err(err),
    }
}

#[derive(Debug, Deserialize)]
struct RawWorkflowRunsResp {
    #[serde(default)]
    workflow_runs: Vec<RawWorkflowRun>,
}

#[derive(Debug, Deserialize)]
struct RawWorkflowRun {
    id: u64,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    display_title: Option<String>,
    #[serde(default)]
    head_branch: Option<String>,
    #[serde(default)]
    head_sha: Option<String>,
    #[serde(default)]
    event: Option<String>,
    #[serde(default)]
    actor: Option<RawGhUser>,
    #[serde(default)]
    triggering_actor: Option<RawGhUser>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    conclusion: Option<String>,
    html_url: String,
    created_at: String,
    #[serde(default)]
    run_started_at: Option<String>,
    updated_at: String,
    #[serde(default)]
    run_number: u64,
    #[serde(default)]
    run_attempt: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct RawWorkflowJobsResp {
    #[serde(default)]
    jobs: Vec<RawWorkflowJob>,
}

#[derive(Debug, Deserialize)]
struct RawWorkflowJob {
    id: u64,
    name: String,
    status: String,
    #[serde(default)]
    conclusion: Option<String>,
    html_url: String,
    #[serde(default)]
    started_at: Option<String>,
    #[serde(default)]
    completed_at: Option<String>,
    #[serde(default)]
    labels: Vec<String>,
    #[serde(default)]
    steps: Vec<RawWorkflowJobStep>,
}

#[derive(Debug, Deserialize)]
struct RawWorkflowJobStep {
    name: String,
    status: String,
    #[serde(default)]
    conclusion: Option<String>,
    #[serde(default)]
    number: u32,
    #[serde(default)]
    started_at: Option<String>,
    #[serde(default)]
    completed_at: Option<String>,
}

fn clean_opt_iso(raw: Option<String>) -> Option<String> {
    raw.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// 纯函数：将 GitHub `/actions/runs` 原始 JSON 解析为跨端 `GitHubWorkflowRun` 列表
pub(super) fn parse_workflow_runs_json(text: &str) -> Result<Vec<GitHubWorkflowRun>, String> {
    let parsed: RawWorkflowRunsResp =
        serde_json::from_str(text).map_err(|e| format!("解析 Actions 运行列表失败：{}", e))?;
    Ok(parsed
        .workflow_runs
        .into_iter()
        .map(|r| {
            let name = r
                .name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("Workflow")
                .to_string();
            let display_title = r
                .display_title
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| name.clone());
            // 优先采用 actor（提交/触发人），缺失时回退 triggering_actor（重试触发人）
            let actor = r.actor.or(r.triggering_actor);
            GitHubWorkflowRun {
                id: r.id,
                name,
                display_title,
                head_branch: r.head_branch.unwrap_or_default(),
                head_sha: r.head_sha.unwrap_or_default(),
                event: r.event.unwrap_or_default(),
                actor_login: actor.as_ref().map(|u| u.login.clone()).unwrap_or_default(),
                actor_avatar: actor
                    .as_ref()
                    .map(|u| u.avatar_url.clone())
                    .unwrap_or_default(),
                status: r.status.unwrap_or_else(|| "unknown".to_string()),
                conclusion: clean_opt_iso(r.conclusion),
                html_url: r.html_url,
                created_at: r.created_at,
                run_started_at: clean_opt_iso(r.run_started_at),
                updated_at: r.updated_at,
                run_number: r.run_number,
                run_attempt: r.run_attempt.unwrap_or(1).max(1),
            }
        })
        .collect())
}

/// 纯函数：将 GitHub `/actions/runs/{run_id}/jobs` 原始 JSON 解析为跨端 `GitHubWorkflowJob` 列表
pub(super) fn parse_workflow_jobs_json(text: &str) -> Result<Vec<GitHubWorkflowJob>, String> {
    let parsed: RawWorkflowJobsResp =
        serde_json::from_str(text).map_err(|e| format!("解析 Actions 作业详情失败：{}", e))?;
    Ok(parsed
        .jobs
        .into_iter()
        .map(|j| GitHubWorkflowJob {
            id: j.id,
            name: j.name,
            status: j.status,
            conclusion: clean_opt_iso(j.conclusion),
            html_url: j.html_url,
            started_at: clean_opt_iso(j.started_at),
            completed_at: clean_opt_iso(j.completed_at),
            labels: j
                .labels
                .into_iter()
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty())
                .collect(),
            steps: j
                .steps
                .into_iter()
                .map(|s| GitHubWorkflowJobStep {
                    name: s.name,
                    status: s.status,
                    conclusion: clean_opt_iso(s.conclusion),
                    number: s.number,
                    started_at: clean_opt_iso(s.started_at),
                    completed_at: clean_opt_iso(s.completed_at),
                })
                .collect(),
        })
        .collect())
}

/// 纯函数：根据 GitHub 取消流水线接口的 HTTP 状态码返回清晰中文结果
///
/// - `202 Accepted`（或 2xx）：GitHub 已受理取消请求（异步停止作业）
/// - `409 Conflict`：该运行已结束或当前处于不可取消状态
/// - 其余状态交由统一错误翻译函数处理（含 401 令牌失效触发续期、403 权限不足/限流）
pub(super) fn interpret_cancel_workflow_response(
    status: StatusCode,
    body: &str,
    force: bool,
) -> Result<(), String> {
    if status == StatusCode::ACCEPTED || status.is_success() {
        return Ok(());
    }
    let action = if force {
        "强制停止 Actions 流水线"
    } else {
        "停止 Actions 流水线"
    };
    if status == StatusCode::CONFLICT {
        return Err("该流水线已结束或当前状态不支持取消，请刷新状态查看".to_string());
    }
    Err(format_github_api_error(status, body, action))
}

/// 查询仓库最近的 GitHub Actions 流水线运行状态（可选按分支过滤，默认拉取最近 30 条）
pub async fn list_workflow_runs(
    owner: &str,
    repo: &str,
    branch: Option<&str>,
    per_page: Option<u32>,
) -> Result<Vec<GitHubWorkflowRun>, String> {
    let (owner, repo) = validate_owner_repo(owner, repo)?;
    let clean_branch = branch
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let safe_per_page = per_page.unwrap_or(30).clamp(1, 100);
    let mut tokens = oauth::ensure_valid_access_token(false).await?;
    let url = format!("{}/repos/{}/{}/actions/runs", GITHUB_API_BASE, owner, repo);

    let fetch = |token: String| {
        let u = url.clone();
        let br = clean_branch.clone();
        let pp = safe_per_page.to_string();
        async move {
            let client = build_github_http_client()?;
            let mut req = client
                .get(&u)
                .query(&[("per_page", pp.as_str())])
                .header(ACCEPT, "application/vnd.github+json")
                .header("X-GitHub-Api-Version", GITHUB_API_VERSION)
                .header(AUTHORIZATION, format!("Bearer {}", token));
            if let Some(ref b) = br {
                req = req.query(&[("branch", b.as_str())]);
            }
            let resp = req
                .send()
                .await
                .map_err(|e| format!("拉取 GitHub Actions 运行状态失败：{}", e))?;
            let status = resp.status();
            let text = resp
                .text()
                .await
                .map_err(|e| format!("读取 Actions 运行状态响应失败：{}", e))?;
            if !status.is_success() {
                return Err(format_github_api_error(
                    status,
                    &text,
                    "获取 Actions 流水线状态",
                ));
            }
            parse_workflow_runs_json(&text)
        }
    };

    match fetch(tokens.access_token.clone()).await {
        Ok(runs) => Ok(runs),
        Err(err) if err.contains("已失效") => {
            tokens = oauth::ensure_valid_access_token(true).await?;
            fetch(tokens.access_token.clone()).await
        }
        Err(err) => Err(err),
    }
}

/// 内部公共函数：使用指定访问令牌拉取某次 Actions 运行最新一次尝试下的全部 Jobs（作业）与 Steps（步骤）
async fn fetch_workflow_jobs_with_token(
    client: &reqwest::Client,
    token: &str,
    owner: &str,
    repo: &str,
    run_id: u64,
) -> Result<Vec<GitHubWorkflowJob>, String> {
    let jobs_url = format!(
        "{}/repos/{}/{}/actions/runs/{}/jobs?filter=latest&per_page=100",
        GITHUB_API_BASE, owner, repo, run_id
    );
    let jobs_res = client
        .get(&jobs_url)
        .header(ACCEPT, "application/vnd.github+json")
        .header("X-GitHub-Api-Version", GITHUB_API_VERSION)
        .header(AUTHORIZATION, format!("Bearer {}", token))
        .send()
        .await
        .map_err(|e| format!("拉取 Actions 作业详情失败：{}", e))?;
    let status = jobs_res.status();
    let text = jobs_res
        .text()
        .await
        .map_err(|e| format!("读取 Actions 作业响应失败：{}", e))?;
    if !status.is_success() {
        return Err(format_github_api_error(status, &text, "获取 Actions 作业"));
    }
    parse_workflow_jobs_json(&text)
}

/// 查询某次 GitHub Actions 运行下的全部作业（Jobs）与步骤（Steps）明细（401 自动续期重试一次）
pub async fn list_workflow_jobs(
    owner: &str,
    repo: &str,
    run_id: u64,
) -> Result<Vec<GitHubWorkflowJob>, String> {
    if run_id == 0 {
        return Err("无效的流水线运行 ID".to_string());
    }
    let (owner, repo) = validate_owner_repo(owner, repo)?;
    let mut tokens = oauth::ensure_valid_access_token(false).await?;

    let fetch = |token: String| {
        let o = owner.clone();
        let r = repo.clone();
        async move {
            let client = build_github_http_client()?;
            fetch_workflow_jobs_with_token(&client, &token, &o, &r, run_id).await
        }
    };

    match fetch(tokens.access_token.clone()).await {
        Ok(jobs) => Ok(jobs),
        Err(err) if err.contains("已失效") => {
            tokens = oauth::ensure_valid_access_token(true).await?;
            fetch(tokens.access_token.clone()).await
        }
        Err(err) => Err(err),
    }
}

/// 请求停止（或强制停止）指定的 GitHub Actions 流水线运行
///
/// - 标准取消：`POST /repos/{owner}/{repo}/actions/runs/{run_id}/cancel`
/// - 强制取消：`POST /repos/{owner}/{repo}/actions/runs/{run_id}/force-cancel`（用于标准取消长时间无响应时兜底）
/// - 权限要求：OAuth Token 需具备 `repo` 权限（与现有登录授权一致）
pub async fn cancel_workflow_run(
    owner: &str,
    repo: &str,
    run_id: u64,
    force: bool,
) -> Result<(), String> {
    if run_id == 0 {
        return Err("无效的流水线运行 ID".to_string());
    }
    let (owner, repo) = validate_owner_repo(owner, repo)?;
    let mut tokens = oauth::ensure_valid_access_token(false).await?;
    if !tokens.has_scope("repo") {
        return Err(
            "当前 GitHub 登录未包含 repo 仓库读写权限，无法停止流水线，请在设置 -> 账号中重新授权"
                .to_string(),
        );
    }

    let suffix = if force { "force-cancel" } else { "cancel" };
    let url = format!(
        "{}/repos/{}/{}/actions/runs/{}/{}",
        GITHUB_API_BASE, owner, repo, run_id, suffix
    );

    let post_once = |token: String| {
        let u = url.clone();
        async move {
            let client = build_github_http_client()?;
            let resp = client
                .post(&u)
                .header(ACCEPT, "application/vnd.github+json")
                .header("X-GitHub-Api-Version", GITHUB_API_VERSION)
                .header(AUTHORIZATION, format!("Bearer {}", token))
                .send()
                .await
                .map_err(|e| format!("请求停止 Actions 流水线失败：{}", e))?;
            let status = resp.status();
            let text = resp
                .text()
                .await
                .map_err(|e| format!("读取停止 Actions 流水线响应失败：{}", e))?;
            interpret_cancel_workflow_response(status, &text, force)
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

/// 定位某次 Actions 运行中失败的作业并拉取尾部关键错误日志（供一键交给 Jarvis 排错）
pub async fn get_failed_job_logs(
    owner: &str,
    repo: &str,
    run_id: u64,
) -> Result<GitHubFailedJobLog, String> {
    if run_id == 0 {
        return Err("无效的流水线运行 ID".to_string());
    }
    let (owner, repo) = validate_owner_repo(owner, repo)?;
    let mut tokens = oauth::ensure_valid_access_token(false).await?;

    let fetch = |token: String| {
        let o = owner.clone();
        let r = repo.clone();
        async move {
            let client = build_github_http_client()?;
            let auth = format!("Bearer {}", token);
            let jobs = fetch_workflow_jobs_with_token(&client, &token, &o, &r, run_id).await?;

            let target_job = jobs
                .iter()
                .find(|j| {
                    matches!(
                        j.conclusion.as_deref(),
                        Some("failure") | Some("timed_out") | Some("cancelled")
                    )
                })
                .or_else(|| jobs.first())
                .ok_or_else(|| "本次 Actions 运行中未找到作业记录".to_string())?;

            let failed_steps: Vec<String> = target_job
                .steps
                .iter()
                .filter(|s| {
                    matches!(
                        s.conclusion.as_deref(),
                        Some("failure") | Some("timed_out") | Some("cancelled")
                    )
                })
                .map(|s| format!("#{}: {}", s.number, s.name))
                .collect();

            // 拉取该失败 Job 的原始日志（reqwest 跨主机跟随 302 到 Azure Blob 时会自动剥离 Authorization 头）
            let log_url = format!(
                "{}/repos/{}/{}/actions/jobs/{}/logs",
                GITHUB_API_BASE, o, r, target_job.id
            );
            let log_excerpt = match client
                .get(&log_url)
                .header(ACCEPT, "application/vnd.github+json")
                .header("X-GitHub-Api-Version", GITHUB_API_VERSION)
                .header(AUTHORIZATION, &auth)
                .send()
                .await
            {
                Ok(resp) if resp.status().is_success() => {
                    let raw = resp.text().await.unwrap_or_default();
                    tail_utf8_lines(&raw, MAX_CI_LOG_TAIL_BYTES)
                }
                Ok(resp) => format!(
                    "无法下载原始日志（HTTP {}），失败步骤：{}",
                    resp.status().as_u16(),
                    if failed_steps.is_empty() {
                        "无".to_string()
                    } else {
                        failed_steps.join("、")
                    }
                ),
                Err(e) => format!("拉取原始日志网络异常：{}", e),
            };

            Ok::<GitHubFailedJobLog, String>(GitHubFailedJobLog {
                run_id,
                job_id: target_job.id,
                job_name: target_job.name.clone(),
                failed_steps,
                log_excerpt,
                html_url: target_job.html_url.clone(),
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

/// 按指定作业 ID 拉取 GitHub Actions 原始文本日志（用于 Git 界面原位终端查看）
pub async fn get_job_logs(owner: &str, repo: &str, job_id: u64) -> Result<GitHubJobLog, String> {
    if job_id == 0 {
        return Err("无效的作业 ID".to_string());
    }
    let (owner, repo) = validate_owner_repo(owner, repo)?;
    let mut tokens = oauth::ensure_valid_access_token(false).await?;

    let fetch = |token: String| {
        let o = owner.clone();
        let r = repo.clone();
        async move {
            let client = build_github_http_client()?;
            let auth = format!("Bearer {}", token);
            // reqwest 跟随 302 重定向到 Azure Blob 签名地址时会自动剥离 Authorization 头
            let log_url = format!(
                "{}/repos/{}/{}/actions/jobs/{}/logs",
                GITHUB_API_BASE, o, r, job_id
            );
            let resp = client
                .get(&log_url)
                .header(ACCEPT, "application/vnd.github+json")
                .header("X-GitHub-Api-Version", GITHUB_API_VERSION)
                .header(AUTHORIZATION, &auth)
                .send()
                .await
                .map_err(|e| format!("拉取作业日志网络异常：{}", e))?;

            let status = resp.status();
            if status == StatusCode::NOT_FOUND {
                return Err(
                    "该作业日志暂不可用（作业可能仍在运行尚未生成归档日志，或缺少 actions 权限）"
                        .to_string(),
                );
            }
            if status == StatusCode::GONE {
                return Err("该作业日志已超过 GitHub 保留期并已过期清理".to_string());
            }
            if !status.is_success() {
                let text = resp.text().await.unwrap_or_default();
                return Err(format_github_api_error(status, &text, "拉取作业日志"));
            }

            let raw = resp
                .text()
                .await
                .map_err(|e| format!("读取作业日志响应失败：{}", e))?;
            let total_bytes = raw.len() as u64;
            let (content, truncated) = slice_job_log_tail(&raw, MAX_JOB_LOG_VIEW_BYTES);

            Ok::<GitHubJobLog, String>(GitHubJobLog {
                job_id,
                content,
                truncated,
                total_bytes,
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

#[derive(Debug, Deserialize)]
struct RawReleaseNotesJson {
    title: Option<String>,
    body: Option<String>,
}

/// 纯函数：解析大模型生成的发版日志 JSON（失败时退化为纯文本正文）
pub fn parse_release_notes_json(raw: &str, fallback_title: &str) -> (String, String) {
    let trimmed = raw.trim();
    let unfenced = if let Some(rest) = trimmed.strip_prefix("```") {
        let body = rest.split_once('\n').map(|(_, b)| b).unwrap_or(rest);
        body.trim_end().strip_suffix("```").unwrap_or(body).trim()
    } else {
        trimmed
    };
    if let (Some(start), Some(end)) = (unfenced.find('{'), unfenced.rfind('}')) {
        if end > start {
            if let Ok(parsed) = serde_json::from_str::<RawReleaseNotesJson>(&unfenced[start..=end])
            {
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
    }
    (
        fallback_title.to_string(),
        unfenced.replace("\r\n", "\n").trim().to_string(),
    )
}

fn build_release_changelog_context(
    working_dir: &Path,
    target_tag: &str,
    previous_tag: Option<&str>,
) -> Result<(String, Option<String>), String> {
    let root = git::runner::resolve_repo_root(working_dir)
        .ok_or_else(|| "当前目录不是有效的 Git 仓库".to_string())?;
    let clean_target = validate_tag_arg(target_tag)?;
    let target_ref = format!("refs/tags/{}", clean_target);
    // 若目标标签已存在则以该标签为终点（兼容已有标签发 Release）；
    // 若尚未打标签（发版向导准备阶段），自动以 HEAD 为对比终点起草本版公告
    let tag_exists =
        git::runner::run_git(&root, &["rev-parse", "--verify", "--quiet", &target_ref]).is_ok();
    let end_rev = if tag_exists {
        clean_target.clone()
    } else {
        "HEAD".to_string()
    };

    let resolved_prev = match previous_tag.map(str::trim).filter(|s| !s.is_empty()) {
        Some(prev) => Some(validate_tag_arg(prev)?),
        None => {
            let describe_base = if tag_exists {
                format!("{}^", clean_target)
            } else {
                "HEAD".to_string()
            };
            git::runner::run_git(&root, &["describe", "--tags", "--abbrev=0", &describe_base])
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty() && s != &clean_target)
        }
    };

    let range = match resolved_prev {
        Some(ref prev) => format!("{}..{}", prev, end_rev),
        None => end_rev.clone(),
    };
    let commits = git::runner::run_git(
        &root,
        &[
            "log",
            "--no-merges",
            "--max-count=80",
            "--format=- %h %s (%an)",
            &range,
            "--",
        ],
    )
    .unwrap_or_default();

    let stat = if let Some(ref prev) = resolved_prev {
        git::runner::run_git(&root, &["diff", "--shortstat", prev, &end_rev]).unwrap_or_default()
    } else {
        String::new()
    };

    if commits.trim().is_empty() {
        return Err(format!(
            "标签区间「{}」内没有找到可用于生成发版日志的提交记录",
            range
        ));
    }

    let mut sections = vec![format!("### 发版目标标签\n{}", clean_target)];
    if let Some(ref prev) = resolved_prev {
        sections.push(format!("### 上一版本标签\n{}", prev));
    }
    if !stat.trim().is_empty() {
        sections.push(format!("### 变更统计\n{}", stat.trim()));
    }
    sections.push(format!("### 提交历史\n{}", commits.trim()));

    let combined = tail_utf8_lines(&sections.join("\n\n"), MAX_RELEASE_LOG_BYTES);
    Ok((combined, resolved_prev))
}

/// 调用辅助模型生成规范中文 Release 发版日志草稿
pub async fn generate_release_notes(
    working_dir: &Path,
    target_tag: &str,
    previous_tag: Option<&str>,
) -> Result<GitHubReleaseNotesDraft, String> {
    let dir_buf = working_dir.to_path_buf();
    let target_owned = target_tag.to_string();
    let prev_owned = previous_tag.map(str::to_string);

    let (context, resolved_prev) = tokio::task::spawn_blocking(move || {
        build_release_changelog_context(&dir_buf, &target_owned, prev_owned.as_deref())
    })
    .await
    .map_err(|e| format!("采集发版提交记录任务异常：{}", e))??;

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
    let user_prompt = format!("请根据以下标签区间变更撰写发版日志：\n\n{}", context);
    let completion = api_client::call_llm_simple(
        endpoint,
        &model,
        RELEASE_NOTES_SYSTEM_PROMPT,
        &user_prompt,
        1_100,
    )
    .await
    .map_err(|e| format!("调用模型生成发版日志失败：{}", e))?;

    let fallback_title = format!("Release {}", target_tag.trim());
    let (title, body) = parse_release_notes_json(&completion.text, &fallback_title);

    Ok(GitHubReleaseNotesDraft {
        title,
        body,
        previous_tag: resolved_prev,
        model,
    })
}

/// 一键创建 GitHub Release（正式版 / 草稿 / 预发布）
pub async fn create_release(
    owner: &str,
    repo: &str,
    tag_name: &str,
    title: &str,
    body: &str,
    draft: bool,
    prerelease: bool,
) -> Result<GitHubReleaseResult, String> {
    let (owner, repo) = validate_owner_repo(owner, repo)?;
    let clean_tag = validate_tag_arg(tag_name)?;
    let clean_title = if title.trim().is_empty() {
        clean_tag.clone()
    } else {
        title.trim().to_string()
    };

    let mut tokens = oauth::ensure_valid_access_token(false).await?;
    if !tokens.has_scope("repo") {
        return Err("当前 GitHub 登录未包含 repo 仓库读写权限，无法发布 Release".to_string());
    }

    #[derive(Serialize)]
    struct CreateReleasePayload<'a> {
        tag_name: &'a str,
        name: &'a str,
        body: &'a str,
        draft: bool,
        prerelease: bool,
    }

    #[derive(Deserialize)]
    struct RawReleaseResp {
        id: u64,
        tag_name: String,
        #[serde(default)]
        name: Option<String>,
        html_url: String,
        #[serde(default)]
        draft: bool,
        #[serde(default)]
        prerelease: bool,
    }

    let payload = CreateReleasePayload {
        tag_name: &clean_tag,
        name: &clean_title,
        body: body.trim(),
        draft,
        prerelease,
    };
    let url = format!("{}/repos/{}/{}/releases", GITHUB_API_BASE, owner, repo);

    let post_once = |token: String| {
        let u = url.clone();
        let json_val = serde_json::to_value(&payload).unwrap_or_default();
        async move {
            let client = build_github_http_client()?;
            let resp = client
                .post(&u)
                .header(ACCEPT, "application/vnd.github+json")
                .header("X-GitHub-Api-Version", GITHUB_API_VERSION)
                .header(AUTHORIZATION, format!("Bearer {}", token))
                .json(&json_val)
                .send()
                .await
                .map_err(|e| format!("发布 GitHub Release 失败：{}", e))?;
            let status = resp.status();
            let text = resp
                .text()
                .await
                .map_err(|e| format!("读取 Release 响应失败：{}", e))?;
            if !status.is_success() {
                return Err(format_github_api_error(
                    status,
                    &text,
                    "发布 GitHub Release",
                ));
            }
            let raw: RawReleaseResp =
                serde_json::from_str(&text).map_err(|e| format!("解析 Release 响应失败：{}", e))?;
            Ok(GitHubReleaseResult {
                id: raw.id,
                tag_name: raw.tag_name.clone(),
                name: raw.name.unwrap_or(raw.tag_name),
                html_url: raw.html_url,
                draft: raw.draft,
                prerelease: raw.prerelease,
            })
        }
    };

    match post_once(tokens.access_token.clone()).await {
        Ok(res) => Ok(res),
        Err(err) if err.contains("已失效") => {
            tokens = oauth::ensure_valid_access_token(true).await?;
            post_once(tokens.access_token.clone()).await
        }
        Err(err) => Err(err),
    }
}
