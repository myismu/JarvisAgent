//! # command/github.rs — GitHub 账号登录与仓库发布 Tauri 命令薄封装
//!
//! 负责将前端 invoke 参数转发至 `crate::core::github` 并转换为统一结构化 `CommandError`。
//!
//! ## Key Exports
//! - `github_get_auth_state()` / `github_set_client_id()`
//! - `github_start_device_login()` / `github_cancel_device_login()`
//! - `github_refresh_profile()` / `github_logout()`
//! - `github_publish_repo()` / `github_list_repos()` / `github_open_url()`
//! - `github_start_clone()` / `github_cancel_clone()` / `github_list_clone_tasks()` / `github_dismiss_clone_task()` / `github_clear_finished_clone_tasks()`
//! - `github_parse_repo_from_dir()` / `github_generate_pr_draft()` / `github_create_pr()`
//! - `github_list_prs()` / `github_get_pr_detail()` / `github_ai_review_pr()` / `github_submit_pr_review()`
//! - `github_list_issues()` / `github_get_issue_detail()` / `github_list_repo_labels()` / `github_generate_issue_draft()` / `github_create_issue()`
//! - `github_list_workflow_runs()` / `github_list_workflow_jobs()` / `github_cancel_workflow_run()` / `github_get_failed_job_logs()`
//! - `github_generate_release_notes()` / `github_create_release()`

use std::path::PathBuf;

use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;

use crate::core::git::runner::is_github_https_url;
use crate::core::github::{
    self, AiPrReviewResult, CloneTaskManagerState, GitHubAuthState, GitHubCloneTask,
    GitHubDeviceFlowView, GitHubFailedJobLog, GitHubInlineReviewComment, GitHubIssueDetail,
    GitHubIssueDraft, GitHubIssueLabel, GitHubIssuePage, GitHubIssueSummary, GitHubJobLog,
    GitHubPrDetail, GitHubPrDraft, GitHubPrPage, GitHubPrSummary, GitHubPublishResult,
    GitHubReleaseNotesDraft, GitHubReleaseResult, GitHubRepoItem, GitHubRepoRef, GitHubWorkflowJob,
    GitHubWorkflowRun,
};
use crate::infra::types::error::CommandError;

#[tauri::command]
pub async fn github_get_auth_state(app: AppHandle) -> Result<GitHubAuthState, CommandError> {
    github::get_auth_state_hydrated(Some(&app))
        .await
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

/// 启动后台异步 Git 仓库克隆任务（预检通过后立即返回初始快照，进度通过 `github-clone-progress` 推送）
#[tauri::command]
pub async fn github_start_clone(
    app: AppHandle,
    manager: State<'_, CloneTaskManagerState>,
    clone_url: String,
    parent_dir: String,
    folder_name: Option<String>,
    shallow: Option<bool>,
) -> Result<GitHubCloneTask, CommandError> {
    manager
        .0
        .start_clone(
            app,
            clone_url,
            PathBuf::from(parent_dir),
            folder_name,
            shallow.unwrap_or(false),
        )
        .await
        .map_err(CommandError::from)
}

/// 取消指定的后台克隆任务（终止进程树并自动清理未完成的残留目录）
#[tauri::command]
pub async fn github_cancel_clone(
    app: AppHandle,
    manager: State<'_, CloneTaskManagerState>,
    task_id: String,
) -> Result<GitHubCloneTask, CommandError> {
    manager
        .0
        .cancel_clone(&app, &task_id)
        .map_err(CommandError::from)
}

/// 查询当前全部后台克隆任务快照（用于前端初始化或重载时同步实时状态）
#[tauri::command]
pub async fn github_list_clone_tasks(
    manager: State<'_, CloneTaskManagerState>,
) -> Result<Vec<GitHubCloneTask>, CommandError> {
    Ok(manager.0.list_tasks())
}

/// 移除单条已结束的克隆任务记录
#[tauri::command]
pub async fn github_dismiss_clone_task(
    manager: State<'_, CloneTaskManagerState>,
    task_id: String,
) -> Result<bool, CommandError> {
    manager.0.dismiss_task(&task_id).map_err(CommandError::from)
}

/// 清空所有已结束（已完成 / 失败 / 已取消）的克隆任务记录
#[tauri::command]
pub async fn github_clear_finished_clone_tasks(
    manager: State<'_, CloneTaskManagerState>,
) -> Result<u32, CommandError> {
    Ok(manager.0.clear_finished_tasks())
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
    repo_full_name: String,
    page: Option<u32>,
    per_page: Option<u32>,
) -> Result<GitHubPrPage, CommandError> {
    github::pr::list_prs(&scope, &repo_full_name, page, per_page)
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
    page: Option<u32>,
    per_page: Option<u32>,
) -> Result<GitHubIssuePage, CommandError> {
    github::automation::list_issues(
        &owner,
        &repo,
        state.as_deref(),
        assignee.as_deref(),
        page,
        per_page,
    )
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
    per_page: Option<u32>,
) -> Result<Vec<GitHubWorkflowRun>, CommandError> {
    github::automation::list_workflow_runs(&owner, &repo, branch.as_deref(), per_page)
        .await
        .map_err(CommandError::from)
}

/// 查询某次 GitHub Actions 流水线运行下的全部作业（Jobs）与步骤（Steps）明细
#[tauri::command]
pub async fn github_list_workflow_jobs(
    owner: String,
    repo: String,
    run_id: u64,
) -> Result<Vec<GitHubWorkflowJob>, CommandError> {
    github::automation::list_workflow_jobs(&owner, &repo, run_id)
        .await
        .map_err(CommandError::from)
}

/// 请求停止（或强制停止）指定的 GitHub Actions 流水线运行
#[tauri::command]
pub async fn github_cancel_workflow_run(
    owner: String,
    repo: String,
    run_id: u64,
    force: Option<bool>,
) -> Result<(), CommandError> {
    github::automation::cancel_workflow_run(&owner, &repo, run_id, force.unwrap_or(false))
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

/// 按指定作业 ID 拉取 GitHub Actions 原始文本日志（供 Git 界面原位终端展示）
#[tauri::command]
pub async fn github_get_job_logs(
    owner: String,
    repo: String,
    job_id: u64,
) -> Result<GitHubJobLog, CommandError> {
    github::automation::get_job_logs(&owner, &repo, job_id)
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
