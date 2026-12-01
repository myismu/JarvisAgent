//! # command/github.rs — GitHub 账号登录与仓库发布 Tauri 命令薄封装
//!
//! 负责将前端 invoke 参数转发至 `crate::core::github` 并转换为统一结构化 `CommandError`。
//!
//! ## Key Exports
//! - `github_get_auth_state()` / `github_set_client_id()`
//! - `github_start_device_login()` / `github_cancel_device_login()`
//! - `github_refresh_profile()` / `github_logout()`
//! - `github_publish_repo()` / `github_list_repos()` / `github_clone_repo()` / `github_open_url()`
//! - `github_parse_repo_from_dir()` / `github_generate_pr_draft()` / `github_create_pr()`
//! - `github_list_prs()` / `github_get_pr_detail()` / `github_ai_review_pr()` / `github_submit_pr_review()`
//! - `github_list_issues()` / `github_get_issue_detail()` / `github_list_repo_labels()` / `github_generate_issue_draft()` / `github_create_issue()`
//! - `github_list_workflow_runs()` / `github_get_failed_job_logs()`
//! - `github_generate_release_notes()` / `github_create_release()`

use std::path::PathBuf;

use tauri::AppHandle;
use tauri_plugin_opener::OpenerExt;

use crate::core::git::runner::is_github_https_url;
use crate::core::github::{
    self, AiPrReviewResult, GitHubAuthState, GitHubDeviceFlowView, GitHubFailedJobLog,
    GitHubInlineReviewComment, GitHubIssueDetail, GitHubIssueDraft, GitHubIssueLabel,
    GitHubIssueSummary, GitHubPrDetail, GitHubPrDraft, GitHubPrSummary, GitHubPublishResult,
    GitHubReleaseNotesDraft, GitHubReleaseResult, GitHubRepoItem, GitHubRepoRef, GitHubWorkflowRun,
};
use crate::core::session::ProjectMeta;
use crate::infra::types::error::CommandError;

#[tauri::command]
pub async fn github_get_auth_state() -> Result<GitHubAuthState, CommandError> {
    tokio::task::spawn_blocking(github::get_auth_state)
        .await
        .map_err(|e| CommandError::internal(format!("读取 GitHub 登录状态异常：{}", e)))?
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn github_set_client_id(
    client_id: Option<String>,
) -> Result<GitHubAuthState, CommandError> {
    tokio::task::spawn_blocking(move || github::set_client_id(client_id.as_deref()))
        .await
        .map_err(|e| CommandError::internal(format!("保存 GitHub Client ID 异常：{}", e)))?
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn github_start_device_login(
    app: AppHandle,
) -> Result<GitHubDeviceFlowView, CommandError> {
    github::start_device_login(app)
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn github_cancel_device_login(app: AppHandle) -> Result<GitHubAuthState, CommandError> {
    github::cancel_device_login(&app).map_err(CommandError::from)
}

#[tauri::command]
pub async fn github_refresh_profile(app: AppHandle) -> Result<GitHubAuthState, CommandError> {
    github::refresh_profile(Some(&app))
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn github_logout(app: AppHandle) -> Result<GitHubAuthState, CommandError> {
    github::logout(&app).map_err(CommandError::from)
}

#[tauri::command]
pub async fn github_publish_repo(
    working_dir: String,
    name: String,
    description: Option<String>,
    is_private: bool,
) -> Result<GitHubPublishResult, CommandError> {
    let dir = PathBuf::from(working_dir);
    github::publish_repo(&dir, &name, description.as_deref(), is_private)
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn github_list_repos(
    query: Option<String>,
    page: Option<u32>,
    per_page: Option<u32>,
) -> Result<Vec<GitHubRepoItem>, CommandError> {
    github::list_repos(query.as_deref(), page.unwrap_or(1), per_page.unwrap_or(50))
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn github_clone_repo(
    clone_url: String,
    parent_dir: String,
    folder_name: Option<String>,
) -> Result<ProjectMeta, CommandError> {
    let parent = PathBuf::from(parent_dir);
    let target_dir = github::clone_repo(&clone_url, &parent, folder_name.as_deref())
        .await
        .map_err(CommandError::from)?;
    // 在 command 层完成项目注册入库，保持 infra -> core -> command 严格单向分层
    let target_str = target_dir.to_string_lossy().into_owned();
    crate::command::project::open_project(target_str).await
}

/// 通过系统默认浏览器打开 GitHub 网页（白名单仅放行 `https://github.com/...`，防止任意协议注入）
#[tauri::command]
pub async fn github_open_url(app: AppHandle, url: String) -> Result<(), CommandError> {
    let trimmed = url.trim();
    if !is_github_https_url(trimmed) {
        return Err(CommandError::invalid_input(
            "非法的 GitHub 链接：仅允许打开 https://github.com 域名下的网页",
        ));
    }
    app.opener()
        .open_url(trimmed, None::<&str>)
        .map_err(|e| CommandError::internal(format!("打开浏览器失败：{}", e)))
}

#[tauri::command]
pub async fn github_parse_repo_from_dir(
    working_dir: String,
) -> Result<Option<GitHubRepoRef>, CommandError> {
    let dir = PathBuf::from(working_dir);
    tokio::task::spawn_blocking(move || github::pr::parse_repo_from_dir(&dir))
        .await
        .map_err(|e| CommandError::internal(format!("解析 GitHub 仓库地址异常：{}", e)))?
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn github_generate_pr_draft(
    working_dir: String,
    base_branch: String,
) -> Result<GitHubPrDraft, CommandError> {
    let dir = PathBuf::from(working_dir);
    github::pr::generate_pr_draft(&dir, &base_branch)
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn github_create_pr(
    working_dir: String,
    title: String,
    body: String,
    head_branch: String,
    base_branch: String,
    draft: bool,
) -> Result<GitHubPrSummary, CommandError> {
    let dir = PathBuf::from(working_dir);
    github::pr::create_pr(&dir, &title, &body, &head_branch, &base_branch, draft)
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn github_list_prs(
    scope: String,
    repo_full_name: Option<String>,
) -> Result<Vec<GitHubPrSummary>, CommandError> {
    github::pr::list_prs(&scope, repo_full_name.as_deref())
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn github_get_pr_detail(
    owner: String,
    repo: String,
    number: u64,
) -> Result<GitHubPrDetail, CommandError> {
    github::pr::get_pr_detail(&owner, &repo, number)
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn github_ai_review_pr(
    owner: String,
    repo: String,
    number: u64,
    focus_prompt: Option<String>,
) -> Result<AiPrReviewResult, CommandError> {
    github::pr::ai_review_pr(&owner, &repo, number, focus_prompt.as_deref())
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn github_submit_pr_review(
    owner: String,
    repo: String,
    number: u64,
    event: String,
    body: String,
    inline_comments: Vec<GitHubInlineReviewComment>,
) -> Result<(), CommandError> {
    github::pr::submit_pr_review(&owner, &repo, number, &event, &body, inline_comments)
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn github_list_issues(
    owner: String,
    repo: String,
    state: Option<String>,
    assignee: Option<String>,
) -> Result<Vec<GitHubIssueSummary>, CommandError> {
    github::automation::list_issues(&owner, &repo, state.as_deref(), assignee.as_deref())
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn github_get_issue_detail(
    owner: String,
    repo: String,
    number: u64,
) -> Result<GitHubIssueDetail, CommandError> {
    github::automation::get_issue_detail(&owner, &repo, number)
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn github_list_repo_labels(
    owner: String,
    repo: String,
) -> Result<Vec<GitHubIssueLabel>, CommandError> {
    github::automation::list_repo_labels(&owner, &repo)
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn github_generate_issue_draft(
    working_dir: Option<String>,
    raw_idea: String,
    kind: String,
    available_labels: Option<Vec<String>>,
) -> Result<GitHubIssueDraft, CommandError> {
    let dir = working_dir
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    github::automation::generate_issue_draft(
        dir.as_deref(),
        &raw_idea,
        &kind,
        available_labels.as_deref(),
    )
    .await
    .map_err(CommandError::from)
}

#[tauri::command]
pub async fn github_create_issue(
    owner: String,
    repo: String,
    title: String,
    body: String,
    labels: Vec<String>,
    assign_to_self: bool,
) -> Result<GitHubIssueSummary, CommandError> {
    github::automation::create_issue(&owner, &repo, &title, &body, labels, assign_to_self)
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn github_list_workflow_runs(
    owner: String,
    repo: String,
    branch: Option<String>,
) -> Result<Vec<GitHubWorkflowRun>, CommandError> {
    github::automation::list_workflow_runs(&owner, &repo, branch.as_deref())
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn github_get_failed_job_logs(
    owner: String,
    repo: String,
    run_id: u64,
) -> Result<GitHubFailedJobLog, CommandError> {
    github::automation::get_failed_job_logs(&owner, &repo, run_id)
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn github_generate_release_notes(
    working_dir: String,
    target_tag: String,
    previous_tag: Option<String>,
) -> Result<GitHubReleaseNotesDraft, CommandError> {
    let dir = PathBuf::from(working_dir);
    github::automation::generate_release_notes(&dir, &target_tag, previous_tag.as_deref())
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn github_create_release(
    owner: String,
    repo: String,
    tag_name: String,
    title: String,
    body: String,
    draft: bool,
    prerelease: bool,
) -> Result<GitHubReleaseResult, CommandError> {
    github::automation::create_release(&owner, &repo, &tag_name, &title, &body, draft, prerelease)
        .await
        .map_err(CommandError::from)
}
