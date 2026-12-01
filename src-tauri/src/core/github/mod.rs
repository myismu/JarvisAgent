//! # core/github/mod.rs — GitHub 账号认证、公开资料缓存与一键发布编排
//!
//! 汇总 GitHub Device Flow 登录状态机、非敏感资料持久化（`data/github-account.json`）、
//! HTTPS 免密推送令牌供给以及「一键发布本地仓库到 GitHub」完整业务流程。
//!
//! ## Key Exports
//! - `types::*`: 所有 GitHub 跨端 DTO 与事件结构
//! - `get_auth_state()` / `set_client_id()` / `start_device_login()` / `cancel_device_login()`
//! - `refresh_profile()` / `logout()` / `publish_repo()`
//! - `get_valid_repo_access_token_sync()`: 供 `core::git::runner` 在 HTTPS 推拉 GitHub 仓库时获取有效令牌
//!
//! ## Dependencies
//! - Internal: `crate::core::git`, `crate::infra::config::data_paths`, `crate::infra::credentials`
//! - External: `serde`, `tauri`, `tokio`, `tokio_util`

pub mod client;
pub mod oauth;
pub mod types;

use std::fs;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};
use tokio_util::sync::CancellationToken;

use crate::core::git;
use crate::infra::config::data_paths;

pub use types::{
    GitHubAccountProfile, GitHubAuthChangedEvent, GitHubAuthState, GitHubDeviceFlowView,
    GitHubEmailItem, GitHubPublishResult,
};

/// Tauri 事件名：GitHub 登录/轮询/登出状态变更通知
pub const GITHUB_AUTH_CHANGED_EVENT: &str = "github-auth-changed";

/// 持久化到 `data/github-account.json` 的非敏感本地记录（严禁写入任何 Token）
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedGitHubMeta {
    /// 用户可选自定义的公开 OAuth Client ID（为空时回退至环境变量或内置默认值）
    #[serde(default)]
    custom_client_id: Option<String>,
    /// 最近一次拉取的 GitHub 账号公开资料
    #[serde(default)]
    profile: Option<GitHubAccountProfile>,
}

/// 进程内当前活跃的 Device Flow（设备流）轮询句柄，防止并发多次点击登录产生多个孤立轮询任务
struct ActiveDeviceFlow {
    flow_id: u64,
    view: GitHubDeviceFlowView,
    cancel: CancellationToken,
}

static META_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static ACTIVE_FLOW: OnceLock<Mutex<Option<ActiveDeviceFlow>>> = OnceLock::new();
static FLOW_SEQ: OnceLock<std::sync::atomic::AtomicU64> = OnceLock::new();

fn meta_lock() -> &'static Mutex<()> {
    META_LOCK.get_or_init(|| Mutex::new(()))
}

fn active_flow_slot() -> &'static Mutex<Option<ActiveDeviceFlow>> {
    ACTIVE_FLOW.get_or_init(|| Mutex::new(None))
}

fn next_flow_id() -> u64 {
    FLOW_SEQ
        .get_or_init(|| std::sync::atomic::AtomicU64::new(1))
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

fn read_meta() -> PersistedGitHubMeta {
    let _guard = meta_lock().lock().unwrap_or_else(|e| e.into_inner());
    let Some(root) = data_paths::try_data_root() else {
        return PersistedGitHubMeta::default();
    };
    let path = root.join("github-account.json");
    let Ok(raw) = fs::read_to_string(&path) else {
        return PersistedGitHubMeta::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

fn write_meta(meta: &PersistedGitHubMeta) -> Result<(), String> {
    let _guard = meta_lock().lock().unwrap_or_else(|e| e.into_inner());
    let path = data_paths::github_account_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建 GitHub 账号缓存目录失败：{}", e))?;
    }
    let content = serde_json::to_string_pretty(meta)
        .map_err(|e| format!("序列化 GitHub 账号缓存失败：{}", e))?;
    fs::write(&path, content.as_bytes()).map_err(|e| format!("写入 GitHub 账号缓存失败：{}", e))
}

/// 解析当前生效的公开 OAuth Client ID（优先级：用户自定义 > 环境变量 > 内置默认值）
fn resolve_client_id(meta: &PersistedGitHubMeta) -> (String, bool) {
    if let Some(custom) = meta
        .custom_client_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return (custom.to_string(), true);
    }
    if let Ok(env_id) = std::env::var("JARVIS_GITHUB_CLIENT_ID") {
        let trimmed = env_id.trim();
        if !trimmed.is_empty() {
            return (trimmed.to_string(), false);
        }
    }
    (oauth::DEFAULT_GITHUB_CLIENT_ID.to_string(), false)
}

fn current_pending_flow_view() -> Option<GitHubDeviceFlowView> {
    let guard = active_flow_slot().lock().unwrap_or_else(|e| e.into_inner());
    guard.as_ref().map(|f| f.view.clone())
}

fn cancel_active_flow_internal() {
    let mut guard = active_flow_slot().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(existing) = guard.take() {
        existing.cancel.cancel();
    }
}

fn emit_auth_changed(app: &AppHandle, status: &str, message: Option<String>) {
    let state = get_auth_state().unwrap_or_default();
    let payload = GitHubAuthChangedEvent {
        status: status.to_string(),
        message,
        state,
    };
    let _ = app.emit(GITHUB_AUTH_CHANGED_EVENT, payload);
}

/// 查询当前 GitHub 账号登录态快照（结合系统凭据库中的令牌存在性与本地公开资料缓存）
pub fn get_auth_state() -> Result<GitHubAuthState, String> {
    let meta = read_meta();
    let (client_id, custom_client_id) = resolve_client_id(&meta);
    let tokens = oauth::load_tokens().ok().flatten();
    let logged_in = tokens.is_some();
    let has_repo_scope = tokens
        .as_ref()
        .map(|t| t.has_scope("repo"))
        .unwrap_or(false);
    let profile = if logged_in { meta.profile } else { None };
    let pending_flow = current_pending_flow_view();

    Ok(GitHubAuthState {
        logged_in,
        profile,
        pending_flow,
        client_id,
        custom_client_id,
        has_repo_scope,
    })
}

/// 设置或重置自定义 GitHub OAuth Client ID（传 None 或空串时恢复为内置默认 Client ID）
pub fn set_client_id(client_id: Option<&str>) -> Result<GitHubAuthState, String> {
    let clean = client_id.map(str::trim).filter(|s| !s.is_empty());
    if let Some(id) = clean {
        if id.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return Err("非法的 Client ID：不能包含空白或控制字符".to_string());
        }
    }
    let mut meta = read_meta();
    meta.custom_client_id = clean.map(str::to_string);
    write_meta(&meta)?;
    get_auth_state()
}

/// 启动 GitHub OAuth Device Flow（设备流）登录，立即返回 8 位验证码并在后台异步轮询授权结果
pub async fn start_device_login(app: AppHandle) -> Result<GitHubDeviceFlowView, String> {
    // 若之前有未完成的旧轮询，先取消避免并发串台
    cancel_active_flow_internal();

    let meta = read_meta();
    let (client_id, _) = resolve_client_id(&meta);
    let device = oauth::request_device_code(&client_id).await?;

    let now = oauth::now_unix_secs();
    let interval = device.interval.max(5);
    let expires_at = now + device.expires_in as i64;
    let view = GitHubDeviceFlowView {
        user_code: device.user_code.clone(),
        verification_uri: device.verification_uri.clone(),
        expires_at,
        interval,
    };

    let flow_id = next_flow_id();
    let cancel = CancellationToken::new();
    {
        let mut guard = active_flow_slot().lock().unwrap_or_else(|e| e.into_inner());
        *guard = Some(ActiveDeviceFlow {
            flow_id,
            view: view.clone(),
            cancel: cancel.clone(),
        });
    }

    emit_auth_changed(&app, "pending", None);

    // 启动后台轮询协程：拿到令牌后存入系统凭据库、拉取用户资料并广播完成事件
    let device_code = device.device_code;
    tokio::spawn(async move {
        let mut poll_interval = interval;
        loop {
            if oauth::now_unix_secs() >= expires_at {
                clear_flow_if_matches(flow_id);
                emit_auth_changed(
                    &app,
                    "expired",
                    Some("设备验证码已过期，请重新发起 GitHub 登录".to_string()),
                );
                return;
            }

            tokio::select! {
                _ = cancel.cancelled() => {
                    return;
                }
                _ = tokio::time::sleep(Duration::from_secs(poll_interval)) => {}
            }

            if cancel.is_cancelled() {
                return;
            }

            match oauth::poll_device_token_once(&client_id, &device_code).await {
                Ok(oauth::DevicePollOutcome::Pending) => continue,
                Ok(oauth::DevicePollOutcome::SlowDown(suggested)) => {
                    poll_interval = suggested
                        .unwrap_or(poll_interval + 5)
                        .max(poll_interval + 5);
                }
                Ok(oauth::DevicePollOutcome::Expired) => {
                    clear_flow_if_matches(flow_id);
                    emit_auth_changed(
                        &app,
                        "expired",
                        Some("设备验证码已过期，请重新发起 GitHub 登录".to_string()),
                    );
                    return;
                }
                Ok(oauth::DevicePollOutcome::Denied) => {
                    clear_flow_if_matches(flow_id);
                    emit_auth_changed(
                        &app,
                        "denied",
                        Some("你已取消或拒绝了 GitHub 授权请求".to_string()),
                    );
                    return;
                }
                Ok(oauth::DevicePollOutcome::Failed(reason)) => {
                    clear_flow_if_matches(flow_id);
                    emit_auth_changed(&app, "error", Some(format!("GitHub 授权失败：{}", reason)));
                    return;
                }
                Ok(oauth::DevicePollOutcome::Authorized(tokens)) => {
                    if let Err(err) = oauth::save_tokens(&tokens) {
                        clear_flow_if_matches(flow_id);
                        emit_auth_changed(&app, "error", Some(err));
                        return;
                    }
                    match client::fetch_account_profile(&tokens.access_token, tokens.scopes.clone())
                        .await
                    {
                        Ok(profile) => {
                            let mut meta = read_meta();
                            meta.profile = Some(profile.clone());
                            let _ = write_meta(&meta);
                            clear_flow_if_matches(flow_id);
                            emit_auth_changed(
                                &app,
                                "authorized",
                                Some(format!("已登录 GitHub 账号 @{}", profile.login)),
                            );
                        }
                        Err(err) => {
                            clear_flow_if_matches(flow_id);
                            emit_auth_changed(
                                &app,
                                "error",
                                Some(format!("授权已通过，但拉取账号资料失败：{}", err)),
                            );
                        }
                    }
                    return;
                }
                Err(net_err) => {
                    // 临时网络抖动不立刻中止，适当退避继续等待，直到超时或用户手动取消
                    poll_interval = (poll_interval + 2).min(15);
                    if oauth::now_unix_secs() + poll_interval as i64 >= expires_at {
                        clear_flow_if_matches(flow_id);
                        emit_auth_changed(&app, "error", Some(net_err));
                        return;
                    }
                }
            }
        }
    });

    Ok(view)
}

fn clear_flow_if_matches(flow_id: u64) {
    let mut guard = active_flow_slot().lock().unwrap_or_else(|e| e.into_inner());
    if guard.as_ref().map(|f| f.flow_id) == Some(flow_id) {
        *guard = None;
    }
}

/// 取消正在等待浏览器确认的设备流登录
pub fn cancel_device_login(app: &AppHandle) -> Result<GitHubAuthState, String> {
    cancel_active_flow_internal();
    emit_auth_changed(app, "cancelled", None);
    get_auth_state()
}

/// 使用当前有效令牌刷新 GitHub 用户资料与已验证邮箱列表（若 401 自动尝试静默续期一次）
pub async fn refresh_profile(app: Option<&AppHandle>) -> Result<GitHubAuthState, String> {
    let mut tokens = oauth::ensure_valid_access_token(false).await?;
    let profile_res =
        client::fetch_account_profile(&tokens.access_token, tokens.scopes.clone()).await;

    let profile = match profile_res {
        Ok(p) => p,
        Err(err) if err.contains("已失效") => {
            // 若服务端提前返回 401，强制使用 refresh_token 静默续期后再试一次
            tokens = oauth::ensure_valid_access_token(true).await?;
            client::fetch_account_profile(&tokens.access_token, tokens.scopes.clone()).await?
        }
        Err(err) => return Err(err),
    };

    let mut meta = read_meta();
    meta.profile = Some(profile);
    write_meta(&meta)?;

    if let Some(handle) = app {
        emit_auth_changed(handle, "authorized", None);
    }
    get_auth_state()
}

/// 退出 GitHub 登录：取消进行中轮询、清空系统凭据管理器中的令牌并移除本地公开资料缓存
pub fn logout(app: &AppHandle) -> Result<GitHubAuthState, String> {
    cancel_active_flow_internal();
    oauth::clear_tokens()?;
    let mut meta = read_meta();
    meta.profile = None;
    write_meta(&meta)?;
    emit_auth_changed(app, "logged_out", Some("已退出 GitHub 账号".to_string()));
    get_auth_state()
}

/// 供 `core::git::runner` 在同步 Git 网络命令中透明获取有效 GitHub Token（仅在已授 `repo` 权限时返回）
pub fn get_valid_repo_access_token_sync() -> Option<String> {
    let tokens = oauth::load_tokens().ok().flatten()?;
    if !tokens.has_scope("repo") {
        return None;
    }
    if !tokens.needs_refresh(oauth::now_unix_secs()) {
        return Some(tokens.access_token);
    }
    // 临近过期时在阻塞线程池中安全借用当前 Tokio runtime 完成静默续期
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        if let Ok(refreshed) = handle.block_on(oauth::ensure_valid_access_token(false)) {
            if refreshed.has_scope("repo") {
                return Some(refreshed.access_token);
            }
        }
    }
    None
}

/// 判断 `git push` 失败是否属于瞬时网络抖动（仅对这类错误做短退避静默重试，不盲目重试权限/冲突错误）
pub(super) fn is_transient_network_push_error(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    lower.contains("failed to connect")
        || lower.contains("could not connect")
        || lower.contains("connection reset")
        || lower.contains("connection timed out")
        || lower.contains("operation timed out")
        || lower.contains("ssl_error_syscall")
        || lower.contains("openssl ssl_connect")
        || lower.contains("recv failure")
        || lower.contains("could not resolve host")
        || lower.contains("the remote end hung up unexpectedly")
}

/// 校验本地仓库是否满足“发布到 GitHub”的前置条件（独立抽离便于单元测试覆盖）
fn validate_publish_local_repo(dir: &Path) -> Result<(std::path::PathBuf, String), String> {
    let root = git::runner::resolve_repo_root(dir)
        .ok_or_else(|| "当前目录不是有效的 Git 仓库".to_string())?;
    let summary = git::get_repo_summary(&root)?;
    if summary.detached {
        return Err("当前处于游离 HEAD 状态，请先切换到具体分支后再发布到 GitHub".to_string());
    }
    if summary.is_unborn {
        return Err(
            "当前仓库尚未完成首次提交，请先在「变更」页提交文件后再发布到 GitHub".to_string(),
        );
    }
    if summary.branch.trim().is_empty() {
        return Err("无法识别当前本地分支名称".to_string());
    }
    // 使用 `git remote` 枚举远程名，避免对纯本地无远程仓执行 `git remote get-url origin` 触发退出码 2 报错
    let remotes_raw = git::runner::run_git(&root, &["remote"])?;
    if remotes_raw.lines().any(|line| line.trim() == "origin") {
        return Err("当前仓库已绑定远程仓库 origin，请直接使用右上角「推送」功能".to_string());
    }
    Ok((root, summary.branch))
}

/// 一键发布本地 Git 仓库到 GitHub（创建公开/私有远程仓库 -> 绑定 origin -> 使用临时安全凭据完成首次推送）
pub async fn publish_repo(
    working_dir: &Path,
    name: &str,
    description: Option<&str>,
    is_private: bool,
) -> Result<GitHubPublishResult, String> {
    let clean_name = client::validate_repo_name(name)?;

    // 1. 前置校验本地仓库状态（必须有效仓库、非游离 HEAD、已完成首次提交、且尚未配置 origin）
    let dir_clone = working_dir.to_path_buf();
    let (repo_root, branch) =
        tokio::task::spawn_blocking(move || validate_publish_local_repo(&dir_clone))
            .await
            .map_err(|e| format!("检查本地仓库状态失败：{}", e))??;

    // 2. 获取具备 repo 权限的有效令牌（临近过期时自动静默刷新）
    let mut tokens = oauth::ensure_valid_access_token(false).await?;
    if !tokens.has_scope("repo") {
        return Err(
            "当前 GitHub 登录授权未包含 repo 仓库读写权限，请在设置 -> 账号中重新登录后再试"
                .to_string(),
        );
    }

    // 3. 调用 GitHub API 创建远程仓库（若 401 自动静默刷新重试一次）
    let created =
        match client::create_repository(&tokens.access_token, &clean_name, description, is_private)
            .await
        {
            Ok(repo) => repo,
            Err(err) if err.contains("已失效") => {
                tokens = oauth::ensure_valid_access_token(true).await?;
                client::create_repository(
                    &tokens.access_token,
                    &clean_name,
                    description,
                    is_private,
                )
                .await?
            }
            Err(err) => return Err(err),
        };

    // 4. 在本地仓库绑定 origin 并通过私有环境变量临时凭据推送当前分支（绝不往 .git/config 写 Token）
    //    若首次推送命中瞬时网络抖动（如国内直连 GitHub 443 偶发 RST），自动静默重试最多 2 次。
    let clone_url = created.clone_url.clone();
    let full_name = created.full_name.clone();
    let access_token = tokens.access_token.clone();
    let branch_for_push = branch.clone();

    let (summary, push_error) = tokio::task::spawn_blocking(
        move || -> Result<(git::GitRepoSummary, Option<String>), String> {
            git::runner::run_git(&repo_root, &["remote", "add", "origin", &clone_url])?;

            const MAX_ATTEMPTS: usize = 3;
            let mut last_err: Option<String> = None;
            for attempt in 1..=MAX_ATTEMPTS {
                match git::runner::run_git_network_with_token(
                    &repo_root,
                    &["push", "-u", "origin", &branch_for_push],
                    Some(&access_token),
                ) {
                    Ok(_) => {
                        last_err = None;
                        break;
                    }
                    Err(err) => {
                        let retryable =
                            attempt < MAX_ATTEMPTS && is_transient_network_push_error(&err);
                        last_err = Some(err);
                        if retryable {
                            std::thread::sleep(Duration::from_secs(attempt as u64));
                        } else {
                            break;
                        }
                    }
                }
            }

            let summary = git::get_repo_summary(&repo_root)?;
            Ok((summary, last_err))
        },
    )
    .await
    .map_err(|e| format!("绑定并推送至 GitHub 失败：{}", e))??;

    let pushed = push_error.is_none();
    let message = if pushed {
        format!("已发布到 GitHub：{}（分支 {} 已推送）", full_name, branch)
    } else {
        format!(
            "GitHub 仓库 {} 已创建并绑定为 origin，但首次推送失败，请点击「重试推送」",
            full_name
        )
    };

    Ok(GitHubPublishResult {
        full_name,
        html_url: created.html_url,
        clone_url: created.clone_url,
        is_private: created.private,
        pushed,
        push_error,
        message,
        summary,
    })
}

#[cfg(test)]
mod tests {
    use super::client::{build_email_list_and_recommended, validate_repo_name, RawGitHubEmail};
    use super::oauth::{parse_scopes, StoredGitHubTokens};

    #[test]
    fn email_builder_prefers_noreply_when_public_email_hidden() {
        let (list, rec) = build_email_list_and_recommended(
            123456,
            "myismu",
            None,
            vec![
                RawGitHubEmail {
                    email: "real@qq.com".to_string(),
                    primary: true,
                    verified: true,
                },
                RawGitHubEmail {
                    email: "unverified@qq.com".to_string(),
                    primary: false,
                    verified: false,
                },
            ],
        );
        assert_eq!(list.len(), 2);
        assert_eq!(rec, "123456+myismu@users.noreply.github.com");
        assert!(list.iter().any(|e| e.email == "real@qq.com" && e.primary));
        assert!(list.iter().any(|e| e.is_no_reply));
    }

    #[test]
    fn email_builder_prefers_primary_when_public_email_set() {
        let (_list, rec) = build_email_list_and_recommended(
            123456,
            "myismu",
            Some("real@qq.com"),
            vec![RawGitHubEmail {
                email: "real@qq.com".to_string(),
                primary: true,
                verified: true,
            }],
        );
        assert_eq!(rec, "real@qq.com");
    }

    #[test]
    fn repo_name_validator_accepts_valid_and_rejects_invalid() {
        assert_eq!(
            validate_repo_name("Jarvis-Agent_v1.0").unwrap(),
            "Jarvis-Agent_v1.0"
        );
        assert!(validate_repo_name("").is_err());
        assert!(validate_repo_name("..").is_err());
        assert!(validate_repo_name("-bad").is_err());
        assert!(validate_repo_name("中文仓库").is_err());
        assert!(validate_repo_name("bad name").is_err());
    }

    #[test]
    fn stored_tokens_scope_and_refresh_window_logic() {
        let scopes = parse_scopes(Some("read:user,user:email repo"));
        let tokens = StoredGitHubTokens {
            access_token: "tok".to_string(),
            refresh_token: Some("ref".to_string()),
            expires_at: Some(1000),
            refresh_token_expires_at: Some(9000),
            scopes,
            client_id: "Ov23test".to_string(),
        };
        assert!(tokens.has_scope("repo"));
        assert!(tokens.has_scope("user:email"));
        assert!(!tokens.has_scope("admin:org"));
        // 距离过期 > 300s 无需刷新；<= 300s 触发静默刷新
        assert!(!tokens.needs_refresh(600));
        assert!(tokens.needs_refresh(700));
        assert!(tokens.needs_refresh(1001));
    }

    #[test]
    fn publish_local_repo_precondition_handles_no_origin_and_existing_origin() {
        use super::validate_publish_local_repo;
        use crate::core::git::{
            commit, init_repo, rename_initial_branch, runner::run_git, set_identity,
            GitIdentityScope,
        };
        use std::time::{SystemTime, UNIX_EPOCH};

        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let work = std::env::temp_dir().join(format!(
            "jarvis_github_publish_check_{}_{}",
            std::process::id(),
            stamp
        ));
        std::fs::create_dir_all(&work).unwrap();

        init_repo(&work).unwrap();
        rename_initial_branch(&work, "main").unwrap();
        // 1. 0 次提交空仓应被拦截提示先首次提交
        let unborn_err = validate_publish_local_repo(&work).unwrap_err();
        assert!(unborn_err.contains("首次提交"));

        // 2. 首次提交后、无 origin 远程时应正常通过，绝不能报 No such remote 'origin'
        set_identity(
            &work,
            "JarvisTest",
            "test@jarvis.local",
            GitIdentityScope::Local,
        )
        .unwrap();
        std::fs::write(work.join("README.md"), b"hello\n").unwrap();
        run_git(&work, &["add", "README.md"]).unwrap();
        commit(&work, "init: 首次提交").unwrap();

        let (_root, branch) = validate_publish_local_repo(&work).unwrap();
        assert_eq!(branch, "main");

        // 3. 绑定 origin 后再校验应清晰提示已绑定 origin
        run_git(
            &work,
            &[
                "remote",
                "add",
                "origin",
                "https://github.com/myismu/demo.git",
            ],
        )
        .unwrap();
        let origin_err = validate_publish_local_repo(&work).unwrap_err();
        assert!(origin_err.contains("已绑定远程仓库 origin"));

        let _ = std::fs::remove_dir_all(&work);
    }

    #[test]
    fn transient_network_push_error_classifier() {
        use super::is_transient_network_push_error;

        assert!(is_transient_network_push_error(
            "fatal: unable to access 'https://github.com/myismu/test.git/': Failed to connect to github.com:443 after 28 ms: Could not connect to server"
        ));
        assert!(is_transient_network_push_error(
            "fatal: unable to access '...': Recv failure: Connection reset by peer"
        ));
        assert!(!is_transient_network_push_error(
            "remote: Permission to myismu/test.git denied to other."
        ));
        assert!(!is_transient_network_push_error(
            "! [rejected] main -> main (non-fast-forward)"
        ));
    }
}
