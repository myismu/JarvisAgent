//! # command/git.rs — Git 可视化 Tauri 命令薄封装
//!
//! 仅负责接收前端 invoke 参数、把同步 Git 子进程调用派发至 `spawn_blocking` 线程池
//! 并转换统一 `CommandError`，具体解析与操作逻辑位于 `crate::core::git`。
//!
//! ## Key Exports
//! - `git_init_repo()` / `git_repo_summary()` / `git_status()` / `git_working_diff()`
//! - `git_get_identity()` / `git_set_identity()`
//! - `git_refs()` / `git_log()` / `git_commit_detail()` / `git_commit_file_diff()`
//! - `git_stage_files()` / `git_unstage_files()` / `git_stage_all()` / `git_unstage_all()`
//! - `git_discard_file()` / `git_commit()` / `git_generate_commit_message()`
//! - `git_checkout_branch()` / `git_create_branch()` / `git_rename_initial_branch()` / `git_rename_branch()` / `git_delete_branch()` / `git_merge_branch()` / `git_abort_merge()`
//! - `git_stash_list()` / `git_stash_detail()` / `git_stash_file_diff()` / `git_stash_push()` / `git_stash_apply()` / `git_stash_drop()`
//! - `git_create_tag()` / `git_push_tag()` / `git_delete_tag()`
//! - `git_push()` / `git_pull()` / `git_fetch()`

use std::path::PathBuf;

use crate::core::git::{
    self, GitCommitDetail, GitCommitMessageDraft, GitDiffResponse, GitExecuteReleaseRequest,
    GitExecuteReleaseResult, GitIdentity, GitIdentityScope, GitLogResponse, GitMergeResult,
    GitOpResult, GitRefsResponse, GitReleasePrepSnapshot, GitRepoSummary, GitStashDetail,
    GitStashItem, GitStatusResponse,
};
use crate::infra::types::error::CommandError;

/// 将同步 Git 操作统一派发到阻塞线程池，避免卡住 Tauri 异步事件循环
async fn run_blocking<T, F>(task: F) -> Result<T, CommandError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    tokio::task::spawn_blocking(task)
        .await
        .map_err(|e| CommandError::internal(format!("Git 后台任务异常：{}", e)))?
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn git_init_repo(working_dir: String) -> Result<GitOpResult, CommandError> {
    let dir = PathBuf::from(working_dir);
    run_blocking(move || git::init_repo(&dir)).await
}

#[tauri::command]
pub async fn git_repo_summary(working_dir: String) -> Result<GitRepoSummary, CommandError> {
    let dir = PathBuf::from(working_dir);
    run_blocking(move || git::get_repo_summary(&dir)).await
}

#[tauri::command]
pub async fn git_get_identity(working_dir: String) -> Result<GitIdentity, CommandError> {
    let dir = PathBuf::from(working_dir);
    run_blocking(move || git::get_identity(&dir)).await
}

#[tauri::command]
pub async fn git_set_identity(
    working_dir: String,
    name: String,
    email: String,
    scope: GitIdentityScope,
) -> Result<GitIdentity, CommandError> {
    let dir = PathBuf::from(working_dir);
    run_blocking(move || git::set_identity(&dir, &name, &email, scope)).await
}

#[tauri::command]
pub async fn git_status(
    working_dir: String,
    limit: Option<u32>,
    offset: Option<u32>,
    search: Option<String>,
) -> Result<GitStatusResponse, CommandError> {
    let dir = PathBuf::from(working_dir);
    let limit_usize = limit.map(|v| v as usize);
    let offset_usize = offset.map(|v| v as usize);
    run_blocking(move || git::get_status_paged(&dir, limit_usize, offset_usize, search.as_deref()))
        .await
}

#[tauri::command]
pub async fn git_working_diff(
    working_dir: String,
    path: String,
    staged: bool,
    untracked: bool,
) -> Result<GitDiffResponse, CommandError> {
    let dir = PathBuf::from(working_dir);
    run_blocking(move || git::get_working_diff(&dir, &path, staged, untracked)).await
}

#[tauri::command]
pub async fn git_refs(
    working_dir: String,
    remote_limit: Option<u32>,
    tag_limit: Option<u32>,
) -> Result<GitRefsResponse, CommandError> {
    let dir = PathBuf::from(working_dir);
    let r_lim = remote_limit.map(|v| v as usize);
    let t_lim = tag_limit.map(|v| v as usize);
    run_blocking(move || git::get_refs_limited(&dir, r_lim, t_lim)).await
}

#[tauri::command]
pub async fn git_log(
    working_dir: String,
    branch: Option<String>,
    search: Option<String>,
    limit: Option<u32>,
    skip: Option<u32>,
) -> Result<GitLogResponse, CommandError> {
    let dir = PathBuf::from(working_dir);
    let limit_usize = limit.unwrap_or(100) as usize;
    let skip_usize = skip.unwrap_or(0) as usize;
    run_blocking(move || {
        git::get_log(
            &dir,
            branch.as_deref(),
            search.as_deref(),
            limit_usize,
            skip_usize,
        )
    })
    .await
}

#[tauri::command]
pub async fn git_commit_detail(
    working_dir: String,
    hash: String,
    file_limit: Option<u32>,
) -> Result<GitCommitDetail, CommandError> {
    let dir = PathBuf::from(working_dir);
    let limit_usize = file_limit.map(|v| v as usize);
    run_blocking(move || git::get_commit_detail_limited(&dir, &hash, limit_usize)).await
}

#[tauri::command]
pub async fn git_commit_file_diff(
    working_dir: String,
    hash: String,
    path: String,
) -> Result<GitDiffResponse, CommandError> {
    let dir = PathBuf::from(working_dir);
    run_blocking(move || git::get_commit_file_diff(&dir, &hash, &path)).await
}

#[tauri::command]
pub async fn git_stage_files(
    working_dir: String,
    paths: Vec<String>,
) -> Result<GitOpResult, CommandError> {
    let dir = PathBuf::from(working_dir);
    run_blocking(move || git::stage_files(&dir, &paths)).await
}

#[tauri::command]
pub async fn git_unstage_files(
    working_dir: String,
    paths: Vec<String>,
) -> Result<GitOpResult, CommandError> {
    let dir = PathBuf::from(working_dir);
    run_blocking(move || git::unstage_files(&dir, &paths)).await
}

#[tauri::command]
pub async fn git_stage_all(working_dir: String) -> Result<GitOpResult, CommandError> {
    let dir = PathBuf::from(working_dir);
    run_blocking(move || git::stage_all(&dir)).await
}

#[tauri::command]
pub async fn git_unstage_all(working_dir: String) -> Result<GitOpResult, CommandError> {
    let dir = PathBuf::from(working_dir);
    run_blocking(move || git::unstage_all(&dir)).await
}

#[tauri::command]
pub async fn git_discard_file(
    working_dir: String,
    path: String,
    untracked: bool,
) -> Result<GitOpResult, CommandError> {
    let dir = PathBuf::from(working_dir);
    run_blocking(move || git::discard_file(&dir, &path, untracked)).await
}

#[tauri::command]
pub async fn git_commit(working_dir: String, message: String) -> Result<GitOpResult, CommandError> {
    let dir = PathBuf::from(working_dir);
    run_blocking(move || git::commit(&dir, &message)).await
}

#[tauri::command]
pub async fn git_generate_commit_message(
    working_dir: String,
) -> Result<GitCommitMessageDraft, CommandError> {
    let dir = PathBuf::from(working_dir);
    git::generate_commit_message(&dir)
        .await
        .map_err(CommandError::from)
}

#[tauri::command]
pub async fn git_checkout_branch(
    working_dir: String,
    branch: String,
    is_remote: bool,
) -> Result<GitOpResult, CommandError> {
    let dir = PathBuf::from(working_dir);
    run_blocking(move || git::checkout_branch(&dir, &branch, is_remote)).await
}

#[tauri::command]
pub async fn git_create_branch(
    working_dir: String,
    name: String,
    start_point: Option<String>,
    checkout: bool,
) -> Result<GitOpResult, CommandError> {
    let dir = PathBuf::from(working_dir);
    run_blocking(move || git::create_branch(&dir, &name, start_point.as_deref(), checkout)).await
}

#[tauri::command]
pub async fn git_rename_initial_branch(
    working_dir: String,
    name: String,
) -> Result<GitOpResult, CommandError> {
    let dir = PathBuf::from(working_dir);
    run_blocking(move || git::rename_initial_branch(&dir, &name)).await
}

#[tauri::command]
pub async fn git_rename_branch(
    working_dir: String,
    old_name: String,
    new_name: String,
) -> Result<GitOpResult, CommandError> {
    let dir = PathBuf::from(working_dir);
    run_blocking(move || git::rename_branch(&dir, &old_name, &new_name)).await
}

#[tauri::command]
pub async fn git_delete_branch(
    working_dir: String,
    name: String,
    force: bool,
    delete_remote: bool,
) -> Result<GitOpResult, CommandError> {
    let dir = PathBuf::from(working_dir);
    run_blocking(move || git::delete_branch(&dir, &name, force, delete_remote)).await
}

#[tauri::command]
pub async fn git_merge_branch(
    working_dir: String,
    source_branch: String,
    no_ff: bool,
) -> Result<GitMergeResult, CommandError> {
    let dir = PathBuf::from(working_dir);
    run_blocking(move || git::merge_branch(&dir, &source_branch, no_ff)).await
}

#[tauri::command]
pub async fn git_abort_merge(working_dir: String) -> Result<GitOpResult, CommandError> {
    let dir = PathBuf::from(working_dir);
    run_blocking(move || git::abort_merge(&dir)).await
}

#[tauri::command]
pub async fn git_stash_list(working_dir: String) -> Result<Vec<GitStashItem>, CommandError> {
    let dir = PathBuf::from(working_dir);
    run_blocking(move || git::list_stashes(&dir)).await
}

#[tauri::command]
pub async fn git_stash_detail(
    working_dir: String,
    index: u32,
) -> Result<GitStashDetail, CommandError> {
    let dir = PathBuf::from(working_dir);
    run_blocking(move || git::get_stash_detail(&dir, index)).await
}

#[tauri::command]
pub async fn git_stash_file_diff(
    working_dir: String,
    index: u32,
    path: String,
) -> Result<GitDiffResponse, CommandError> {
    let dir = PathBuf::from(working_dir);
    run_blocking(move || git::get_stash_file_diff(&dir, index, &path)).await
}

#[tauri::command]
pub async fn git_stash_push(
    working_dir: String,
    message: Option<String>,
    include_untracked: bool,
) -> Result<GitOpResult, CommandError> {
    let dir = PathBuf::from(working_dir);
    run_blocking(move || git::push_stash(&dir, message.as_deref(), include_untracked)).await
}

#[tauri::command]
pub async fn git_stash_apply(
    working_dir: String,
    index: u32,
    drop_after: bool,
) -> Result<GitOpResult, CommandError> {
    let dir = PathBuf::from(working_dir);
    run_blocking(move || git::apply_stash(&dir, index, drop_after)).await
}

#[tauri::command]
pub async fn git_stash_drop(working_dir: String, index: u32) -> Result<GitOpResult, CommandError> {
    let dir = PathBuf::from(working_dir);
    run_blocking(move || git::drop_stash(&dir, index)).await
}

#[tauri::command]
pub async fn git_create_tag(
    working_dir: String,
    name: String,
    target: Option<String>,
    message: Option<String>,
) -> Result<GitOpResult, CommandError> {
    let dir = PathBuf::from(working_dir);
    run_blocking(move || git::create_tag(&dir, &name, target.as_deref(), message.as_deref())).await
}

#[tauri::command]
pub async fn git_push_tag(working_dir: String, name: String) -> Result<GitOpResult, CommandError> {
    let dir = PathBuf::from(working_dir);
    run_blocking(move || git::push_tag(&dir, &name)).await
}

#[tauri::command]
pub async fn git_delete_tag(
    working_dir: String,
    name: String,
) -> Result<GitOpResult, CommandError> {
    let dir = PathBuf::from(working_dir);
    run_blocking(move || git::delete_tag(&dir, &name)).await
}

#[tauri::command]
pub async fn git_push(working_dir: String) -> Result<GitOpResult, CommandError> {
    let dir = PathBuf::from(working_dir);
    run_blocking(move || git::push(&dir)).await
}

#[tauri::command]
pub async fn git_pull(working_dir: String) -> Result<GitOpResult, CommandError> {
    let dir = PathBuf::from(working_dir);
    run_blocking(move || git::pull(&dir)).await
}

#[tauri::command]
pub async fn git_fetch(working_dir: String) -> Result<GitOpResult, CommandError> {
    let dir = PathBuf::from(working_dir);
    run_blocking(move || git::fetch(&dir)).await
}

/// 扫描当前仓库的版本声明文件、公告配置、最新标签与推荐版本号（一键发版向导前置探测）
#[tauri::command]
pub async fn git_inspect_release_prep(
    working_dir: String,
) -> Result<GitReleasePrepSnapshot, CommandError> {
    let dir = PathBuf::from(working_dir);
    run_blocking(move || git::inspect_release_prep(&dir)).await
}

/// 执行一键发版闭环：无损改版号、同步 Cargo.lock、写入公告、提交、打附注标签并可选推送
#[tauri::command]
pub async fn git_execute_release(
    working_dir: String,
    request: GitExecuteReleaseRequest,
) -> Result<GitExecuteReleaseResult, CommandError> {
    let dir = PathBuf::from(working_dir);
    run_blocking(move || git::execute_release(&dir, request)).await
}
