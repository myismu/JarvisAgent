//! # core/github/mod.rs — GitHub 账号认证、公开资料缓存与一键发布编排
//!
//! 汇总 GitHub Device Flow 登录状态机、非敏感资料持久化（`data/github-account.json`）、
//! HTTPS 免密推送令牌供给以及「一键发布本地仓库到 GitHub」完整业务流程。
//!
//! ## Key Exports
//! - `types::*`: 所有 GitHub 跨端 DTO 与事件结构
//! - `get_auth_state()` / `set_client_id()` / `start_device_login()` / `cancel_device_login()`
//! - `refresh_profile()` / `logout()` / `publish_repo()` / `list_repos()`
//! - `clone_manager::*`: 后台异步 Git 克隆任务调度、实时进度流与取消清理
//! - `pr::*`: PR 仓库解析、AI 起草描述、一键创建 PR、PR 列表/详情、AI 代码审查与评论回写
//! - `automation::*`: Issues 列表/详情/创建与 AI 起草、Actions CI 状态与失败日志、AI Release 发版日志与发布
//! - `get_valid_repo_access_token_sync()`: 供 `core::git::runner` 在 HTTPS 推拉 GitHub 仓库时获取有效令牌
//!
//! ## Dependencies
//! - Internal: `crate::core::git`, `crate::core::mcp`, `crate::infra::config::data_paths`, `crate::infra::credentials`
//! - External: `serde`, `tauri`, `tokio`, `tokio_util`

pub mod automation;
pub mod client;
pub mod clone_manager;
pub mod oauth;
pub mod pr;
pub mod types;

use std::fs;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::Mutex as AsyncMutex;
use tokio_util::sync::CancellationToken;

use crate::core::git;
use crate::infra::config::data_paths;

pub use clone_manager::{CloneTaskManager, CloneTaskManagerState, GITHUB_CLONE_PROGRESS_EVENT};
pub use types::{
    AiPrReviewResult, AiReviewFinding, AiReviewSeverity, GitHubAccountProfile,
    GitHubAuthChangedEvent, GitHubAuthState, GitHubClonePhase, GitHubCloneStatus, GitHubCloneTask,
    GitHubDeviceFlowView, GitHubEmailItem, GitHubFailedJobLog, GitHubInlineReviewComment,
    GitHubIssueDetail, GitHubIssueDraft, GitHubIssueLabel, GitHubIssuePage, GitHubIssueSummary,
    GitHubJobLog, GitHubPrComment, GitHubPrDetail, GitHubPrDraft, GitHubPrFile, GitHubPrPage,
    GitHubPrSummary, GitHubPublishResult, GitHubReleaseNotesDraft, GitHubReleaseResult,
    GitHubRepoItem, GitHubRepoRef, GitHubWorkflowJob, GitHubWorkflowJobStep, GitHubWorkflowRun,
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
/// 串行化「凭据已存在但本地资料缓存缺失」时的自动回源拉取（Single-Flight 防并发重复请求）
static PROFILE_HYDRATE_LOCK: OnceLock<AsyncMutex<()>> = OnceLock::new();
/// 自动回源失败冷却时间记录：离线或网络异常时避免每次切换页面都反复等待超时
static PROFILE_HYDRATE_LAST_FAIL: OnceLock<Mutex<Option<Instant>>> = OnceLock::new();

/// 静默自动回源等待上限（避免离线环境下阻塞账号页打开过久）
const AUTO_HYDRATE_TIMEOUT: Duration = Duration::from_secs(6);
/// 自动回源失败后的退避冷却窗口（显式点击「同步资料」不受此限制）
const AUTO_HYDRATE_FAIL_COOLDOWN: Duration = Duration::from_secs(30);

fn meta_lock() -> &'static Mutex<()> {
    META_LOCK.get_or_init(|| Mutex::new(()))
}

fn active_flow_slot() -> &'static Mutex<Option<ActiveDeviceFlow>> {
    ACTIVE_FLOW.get_or_init(|| Mutex::new(None))
}

fn profile_hydrate_lock() -> &'static AsyncMutex<()> {
    PROFILE_HYDRATE_LOCK.get_or_init(|| AsyncMutex::new(()))
}

fn profile_hydrate_fail_slot() -> &'static Mutex<Option<Instant>> {
    PROFILE_HYDRATE_LAST_FAIL.get_or_init(|| Mutex::new(None))
}

fn is_auto_hydrate_cooling_down(now: Instant, last_fail: Option<Instant>) -> bool {
    match last_fail {
        Some(prev) => now.saturating_duration_since(prev) < AUTO_HYDRATE_FAIL_COOLDOWN,
        None => false,
    }
}

fn clear_auto_hydrate_cooldown() {
    let mut guard = profile_hydrate_fail_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    *guard = None;
}

fn mark_auto_hydrate_failed() {
    let mut guard = profile_hydrate_fail_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    *guard = Some(Instant::now());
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

/// 查询当前 GitHub 登录态，并在检测到「系统凭据存在但当前数据目录缺少账号资料缓存」时自动回源补齐。
///
/// 典型场景：在开发版（dev）登录过 GitHub 后首次打开正式安装版（或切换便携版 / 清空本地缓存），
/// Windows 凭据管理器里已有有效令牌，但当前 `data_root()/github-account.json` 尚未落盘 `profile`。
/// 此处通过单飞异步锁 + 6 秒超时 + 30 秒失败冷却实现无感自愈，且绝不在离线时卡死界面。
pub async fn get_auth_state_hydrated(app: Option<&AppHandle>) -> Result<GitHubAuthState, String> {
    let initial = tokio::task::spawn_blocking(get_auth_state)
        .await
        .map_err(|e| format!("读取 GitHub 登录状态异常：{}", e))??;

    // 正常快路径：未登录或本地已有资料缓存时零网络开销直接返回
    if !initial.logged_in || initial.profile.is_some() {
        return Ok(initial);
    }

    // 冷却期内不再重复发起静默网络请求，由前端兜底卡片引导用户显式重试
    let cooling_down = {
        let guard = profile_hydrate_fail_slot()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        is_auto_hydrate_cooling_down(Instant::now(), *guard)
    };
    if cooling_down {
        return Ok(initial);
    }

    let _hydrate_guard = profile_hydrate_lock().lock().await;
    // 双重检查：若并发请求中已有先行者补齐了缓存或用户已登出，直接返回最新快照
    let rechecked = tokio::task::spawn_blocking(get_auth_state)
        .await
        .map_err(|e| format!("读取 GitHub 登录状态异常：{}", e))??;
    if !rechecked.logged_in || rechecked.profile.is_some() {
        return Ok(rechecked);
    }

    match tokio::time::timeout(AUTO_HYDRATE_TIMEOUT, refresh_profile(app)).await {
        Ok(Ok(hydrated)) => {
            clear_auto_hydrate_cooldown();
            Ok(hydrated)
        }
        Ok(Err(_)) | Err(_) => {
            mark_auto_hydrate_failed();
            Ok(rechecked)
        }
    }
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
                            clear_auto_hydrate_cooldown();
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
    clear_auto_hydrate_cooldown();

    if let Some(handle) = app {
        emit_auth_changed(handle, "authorized", None);
    }
    get_auth_state()
}

/// 退出 GitHub 登录：取消进行中轮询、清空系统凭据管理器中的令牌、移除本地公开资料缓存，
/// 并自动停止依赖 GitHub 令牌桥接的运行中 MCP 服务实例，确保权限回收即时生效。
pub fn logout(app: &AppHandle) -> Result<GitHubAuthState, String> {
    cancel_active_flow_internal();
    clear_auto_hydrate_cooldown();
    oauth::clear_tokens()?;
    let mut meta = read_meta();
    meta.profile = None;
    write_meta(&meta)?;

    if let Some(mcp_state) = app.try_state::<crate::core::mcp::McpManagerState>() {
        let mgr = std::sync::Arc::clone(&mcp_state.0);
        tauri::async_runtime::spawn(async move {
            let _ = mgr
                .stop_servers_by_auth_bridge(crate::core::mcp::McpAuthBridge::Github)
                .await;
        });
    }

    emit_auth_changed(app, "logged_out", Some("已退出 GitHub 账号".to_string()));
    get_auth_state()
}

/// 读取本地缓存的当前登录 GitHub 用户名（同步快路径）
pub(super) fn get_cached_login() -> Option<String> {
    read_meta()
        .profile
        .map(|p| p.login.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// 确保获取当前已登录 GitHub 账号登录名：优先命中本地缓存，缺失时自动回源拉取并落盘，
/// 供 PR 检索视角（`created` / `review_requested`）与 Issue「指派给我」统一复用。
pub(super) async fn ensure_cached_login() -> Result<String, String> {
    if let Some(login) = get_cached_login() {
        return Ok(login);
    }
    let _hydrate_guard = profile_hydrate_lock().lock().await;
    if let Some(login) = get_cached_login() {
        return Ok(login);
    }
    let state = refresh_profile(None).await?;
    state
        .profile
        .map(|p| p.login.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            "尚未获取到 GitHub 账号登录名，请在设置 -> 账号中点击「同步资料」".to_string()
        })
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

/// 校验待克隆 Git 仓库地址合法性（拒绝 `-` 开头防参数注入，仅允许常见远程协议）
pub fn validate_clone_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("克隆地址不能为空".to_string());
    }
    if trimmed.starts_with('-') || trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("非法的 Git 克隆地址".to_string());
    }
    let lower = trimmed.to_ascii_lowercase();
    let allowed = lower.starts_with("https://")
        || lower.starts_with("http://")
        || lower.starts_with("ssh://")
        || trimmed.starts_with("git@");
    if !allowed {
        return Err("克隆地址仅支持 https://、http://、ssh:// 或 git@ 协议".to_string());
    }
    Ok(trimmed.to_string())
}

/// 从克隆 URL 推导出默认目标文件夹名（如 `https://github.com/myismu/JarvisAgent.git` -> `JarvisAgent`）
pub fn derive_repo_folder_name(clone_url: &str) -> String {
    let trimmed = clone_url.trim().trim_end_matches('/');
    let tail = trimmed.rsplit(['/', ':']).next().unwrap_or("cloned-repo");
    let stripped = tail.strip_suffix(".git").unwrap_or(tail).trim();
    if stripped.is_empty() || stripped == "." || stripped == ".." {
        "cloned-repo".to_string()
    } else {
        stripped.to_string()
    }
}

/// 校验目标文件夹名，防止路径穿越（禁止 `/`、`\`、`..` 及非法文件名字符）
pub(crate) fn validate_folder_name(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return Err("目标文件夹名称不合法".to_string());
    }
    if trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains(':')
        || trimmed.chars().any(|c| c.is_control())
    {
        return Err("目标文件夹名称不能包含路径分隔符或冒号".to_string());
    }
    Ok(trimmed.to_string())
}

/// 拉取当前登录账号可访问的 GitHub 仓库列表（401 自动静默续期重试，支持关键词本地过滤）
pub async fn list_repos(
    query: Option<&str>,
    page: u32,
    per_page: u32,
) -> Result<Vec<GitHubRepoItem>, String> {
    let mut tokens = oauth::ensure_valid_access_token(false).await?;
    let repos = match client::list_repositories(&tokens.access_token, page, per_page).await {
        Ok(list) => list,
        Err(err) if err.contains("已失效") => {
            tokens = oauth::ensure_valid_access_token(true).await?;
            client::list_repositories(&tokens.access_token, page, per_page).await?
        }
        Err(err) => return Err(err),
    };

    let keyword = query
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase());

    if let Some(kw) = keyword {
        Ok(repos
            .into_iter()
            .filter(|r| {
                r.full_name.to_ascii_lowercase().contains(&kw)
                    || r.description.to_ascii_lowercase().contains(&kw)
                    || r.language
                        .as_deref()
                        .map(|l| l.to_ascii_lowercase().contains(&kw))
                        .unwrap_or(false)
            })
            .collect())
    } else {
        Ok(repos)
    }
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

    #[test]
    fn clone_url_validation_and_folder_derivation() {
        use super::{derive_repo_folder_name, validate_clone_url, validate_folder_name};

        assert_eq!(
            validate_clone_url("https://github.com/myismu/JarvisAgent.git").unwrap(),
            "https://github.com/myismu/JarvisAgent.git"
        );
        assert_eq!(
            validate_clone_url("git@github.com:myismu/JarvisAgent.git").unwrap(),
            "git@github.com:myismu/JarvisAgent.git"
        );
        // 拒绝参数注入与不安全协议
        assert!(validate_clone_url("--upload-pack=evil").is_err());
        assert!(validate_clone_url("file:///etc/passwd").is_err());
        assert!(validate_clone_url("https://github.com/a/b extra").is_err());

        assert_eq!(
            derive_repo_folder_name("https://github.com/myismu/JarvisAgent.git"),
            "JarvisAgent"
        );
        assert_eq!(
            derive_repo_folder_name("https://github.com/myismu/demo/"),
            "demo"
        );
        assert_eq!(
            derive_repo_folder_name("git@github.com:myismu/my-app.git"),
            "my-app"
        );

        assert_eq!(validate_folder_name("my-app").unwrap(), "my-app");
        assert!(validate_folder_name("..").is_err());
        assert!(validate_folder_name("a/b").is_err());
        assert!(validate_folder_name("a\\b").is_err());
        assert!(validate_folder_name("C:evil").is_err());
    }

    #[test]
    fn pr_remote_url_and_branch_issue_parsing() {
        use super::pr::{
            extract_issue_number_from_branch, parse_github_remote_url, parse_repo_from_dir,
        };
        use crate::core::git::{init_repo, rename_initial_branch, runner::run_git};
        use std::time::{SystemTime, UNIX_EPOCH};

        assert_eq!(
            parse_github_remote_url("https://github.com/myismu/JarvisAgent.git"),
            Some(("myismu".to_string(), "JarvisAgent".to_string()))
        );
        assert_eq!(
            parse_github_remote_url("https://user@github.com/org/app/"),
            Some(("org".to_string(), "app".to_string()))
        );
        assert_eq!(
            parse_github_remote_url("git@github.com:myismu/test-repo.git"),
            Some(("myismu".to_string(), "test-repo".to_string()))
        );
        assert_eq!(
            parse_github_remote_url("ssh://git@github.com/myismu/demo.git"),
            Some(("myismu".to_string(), "demo".to_string()))
        );
        assert_eq!(
            parse_github_remote_url("https://github.com.evil.com/a/b.git"),
            None
        );
        assert_eq!(
            parse_github_remote_url("https://gitee.com/myismu/demo.git"),
            None
        );

        assert_eq!(extract_issue_number_from_branch("fix/issue-42"), Some(42));
        assert_eq!(
            extract_issue_number_from_branch("feat/108-login"),
            Some(108)
        );
        assert_eq!(extract_issue_number_from_branch("issue/7"), Some(7));
        assert_eq!(extract_issue_number_from_branch("main"), None);

        // 真实临时 Git 仓库远程解析测试
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let work = std::env::temp_dir().join(format!(
            "jarvis_gh_parse_repo_{}_{}",
            std::process::id(),
            stamp
        ));
        std::fs::create_dir_all(&work).unwrap();
        init_repo(&work).unwrap();
        rename_initial_branch(&work, "main").unwrap();
        assert!(parse_repo_from_dir(&work).unwrap().is_none());

        run_git(
            &work,
            &[
                "remote",
                "add",
                "origin",
                "git@github.com:myismu/JarvisAgent.git",
            ],
        )
        .unwrap();
        let parsed = parse_repo_from_dir(&work).unwrap().unwrap();
        assert_eq!(parsed.owner, "myismu");
        assert_eq!(parsed.repo, "JarvisAgent");
        assert_eq!(parsed.full_name, "myismu/JarvisAgent");
        assert_eq!(parsed.default_branch, "main");

        let _ = std::fs::remove_dir_all(&work);
    }

    #[test]
    fn pr_draft_and_ai_review_json_parsing_and_diff_lines() {
        use super::pr::{extract_diff_right_lines, parse_ai_review_json, parse_pr_draft_json};
        use super::AiReviewSeverity;

        let (title, body) = parse_pr_draft_json(
            "```json\n{\"title\": \"feat(pr): 新增代码审查\", \"body\": \"## 背景\\n支持 AI 审查\"}\n```",
            "fallback",
        );
        assert_eq!(title, "feat(pr): 新增代码审查");
        assert!(body.contains("支持 AI 审查"));

        let (summary, findings) = parse_ai_review_json(
            r#"{
              "summary": "整体清晰，但有一处越权风险。",
              "findings": [
                {"severity": "suggestion", "file": "a.ts", "line": 10, "title": "命名优化", "explanation": "可更语义化", "suggestedFix": "重命名"},
                {"severity": "critical", "file": "b.rs", "line": 25, "title": "缺少权限校验", "explanation": "未检查 scope", "suggestedFix": "补加 has_scope"}
              ]
            }"#,
        );
        assert!(summary.contains("越权风险"));
        assert_eq!(findings.len(), 2);
        // 应按严重级别排序：Critical 排在 Suggestion 前面
        assert_eq!(findings[0].severity, AiReviewSeverity::Critical);
        assert_eq!(findings[0].file, "b.rs");
        assert_eq!(findings[0].line, Some(25));
        assert_eq!(findings[1].severity, AiReviewSeverity::Suggestion);

        let patch = "@@ -10,4 +20,5 @@ fn demo() {\n ctx_line\n-old_line\n+new_line_1\n+new_line_2\n tail_ctx\n";
        let right_lines = extract_diff_right_lines(patch);
        assert!(right_lines.contains(&20));
        assert!(right_lines.contains(&21));
        assert!(right_lines.contains(&22));
        assert!(right_lines.contains(&23));
        assert!(!right_lines.contains(&19));
    }

    #[test]
    fn automation_issue_branch_ci_tail_and_release_notes_helpers() {
        use super::automation::{
            parse_release_notes_json, suggest_issue_branch_name, tail_utf8_lines,
        };
        use super::GitHubIssueLabel;

        let bug_labels = vec![GitHubIssueLabel {
            name: "bug".to_string(),
            color: "d73a4a".to_string(),
            description: None,
        }];
        let feat_labels = vec![GitHubIssueLabel {
            name: "enhancement".to_string(),
            color: "a2eeef".to_string(),
            description: None,
        }];
        let cn_bug_labels = vec![GitHubIssueLabel {
            name: "严重缺陷".to_string(),
            color: "ff0000".to_string(),
            description: None,
        }];
        assert_eq!(suggest_issue_branch_name(42, &bug_labels), "fix/issue-42");
        assert_eq!(suggest_issue_branch_name(99, &feat_labels), "feat/issue-99");
        assert_eq!(suggest_issue_branch_name(5, &cn_bug_labels), "fix/issue-5");

        let long_log = format!(
            "{}\nERROR: 测试用例断言失败，位于核心模块第 88 行\n",
            "line-prefix-info\n".repeat(40)
        );
        let tail = tail_utf8_lines(&long_log, 120);
        assert!(tail.contains("最后关键输出"));
        assert!(tail.contains("测试用例断言失败"));

        let (title, body) = parse_release_notes_json(
            "```json\n{\"title\": \"v0.9.2 发布\", \"body\": \"## 新增功能\\n- 支持一键发版\"}\n```",
            "Release v0.9.2",
        );
        assert_eq!(title, "v0.9.2 发布");
        assert!(body.contains("支持一键发版"));
    }

    #[test]
    fn issue_draft_json_parser_and_label_cleaner() {
        use super::automation::{clean_issue_labels, parse_issue_draft_json};

        // 1. 正常带围栏 JSON 解析 + 标签去重与空白清洗
        let (title, body, labels) = parse_issue_draft_json(
            "```json\n{\"title\": \"fix: 修复审查面板讨论区无法滚动\", \"body\": \"## 问题描述\\n长评论被裁剪\", \"labels\": [\" bug \", \"UI\", \"bug\", \"\"]}\n```",
            "兜底标题",
            "bug",
        );
        assert_eq!(title, "fix: 修复审查面板讨论区无法滚动");
        assert!(body.contains("长评论被裁剪"));
        assert_eq!(labels, vec!["bug".to_string(), "UI".to_string()]);

        // 2. JSON 中 labels 为空时按 Issue 类型回填默认标签
        let (title2, _body2, labels2) = parse_issue_draft_json(
            r###"{"title": "feat: 支持工作台直接新建 Issue", "body": "## 需求背景\n减少切网页", "labels": []}"###,
            "兜底标题",
            "feature",
        );
        assert_eq!(title2, "feat: 支持工作台直接新建 Issue");
        assert_eq!(labels2, vec!["enhancement".to_string()]);

        // 3. 模型返回非 JSON 纯文本时优雅退化为兜底标题 + 原文正文 + 类型默认标签
        let (title3, body3, labels3) = parse_issue_draft_json(
            "## 问题描述\n导出按钮点击后没有响应",
            "导出按钮无响应",
            "bug",
        );
        assert_eq!(title3, "导出按钮无响应");
        assert!(body3.contains("导出按钮点击后没有响应"));
        assert_eq!(labels3, vec!["bug".to_string()]);

        // 4. 标签清洗函数限制上限且忽略大小写去重
        let cleaned = clean_issue_labels(
            vec![
                "  Bug ".to_string(),
                "bug".to_string(),
                "".to_string(),
                "enhancement".to_string(),
                "docs".to_string(),
            ],
            2,
        );
        assert_eq!(cleaned, vec!["Bug".to_string(), "enhancement".to_string()]);

        // 5. 仓库标签 JSON 解析：保留颜色与非空说明，过滤空白名称与纯空白说明
        let parsed_labels = super::automation::parse_repo_labels_json(
            r#"[
              {"name": "bug", "color": "d73a4a", "description": "Something isn't working"},
              {"name": "P0", "color": "b60205", "description": "   "},
              {"name": "   ", "color": "ffffff", "description": null}
            ]"#,
        )
        .unwrap();
        assert_eq!(parsed_labels.len(), 2);
        assert_eq!(parsed_labels[0].name, "bug");
        assert_eq!(parsed_labels[0].color, "d73a4a");
        assert_eq!(
            parsed_labels[0].description.as_deref(),
            Some("Something isn't working")
        );
        assert_eq!(parsed_labels[1].name, "P0");
        assert_eq!(parsed_labels[1].description, None);
    }

    #[test]
    fn auto_hydrate_cooldown_respects_window_boundaries() {
        use super::{is_auto_hydrate_cooling_down, AUTO_HYDRATE_FAIL_COOLDOWN};
        use std::time::{Duration, Instant};

        let now = Instant::now();
        assert!(!is_auto_hydrate_cooling_down(now, None));
        assert!(is_auto_hydrate_cooling_down(now, Some(now)));
        let expired = now
            .checked_sub(AUTO_HYDRATE_FAIL_COOLDOWN + Duration::from_secs(1))
            .unwrap();
        assert!(!is_auto_hydrate_cooling_down(now, Some(expired)));
    }

    #[test]
    fn workflow_runs_and_jobs_json_parser_extracts_timing_and_metadata() {
        use super::automation::{
            interpret_cancel_workflow_response, parse_workflow_jobs_json, parse_workflow_runs_json,
        };
        use reqwest::StatusCode;

        let runs_json = r#"{
          "total_count": 2,
          "workflow_runs": [
            {
              "id": 1001,
              "name": "Release",
              "display_title": "chore(release): 发布 v0.13.1",
              "head_branch": "v0.13.1",
              "head_sha": "b0dae1e9876543210",
              "event": "push",
              "actor": { "login": "myismu", "avatar_url": "https://avatars.githubusercontent.com/u/1" },
              "status": "in_progress",
              "conclusion": null,
              "html_url": "https://github.com/myismu/JarvisAgent/actions/runs/1001",
              "created_at": "2026-12-03T06:30:00Z",
              "run_started_at": "2026-12-03T06:30:05Z",
              "updated_at": "2026-12-03T06:32:00Z",
              "run_number": 30,
              "run_attempt": 2
            },
            {
              "id": 1002,
              "name": "CI",
              "display_title": "",
              "head_branch": "master",
              "triggering_actor": { "login": "reviewer", "avatar_url": "" },
              "status": "completed",
              "conclusion": "cancelled",
              "html_url": "https://github.com/myismu/JarvisAgent/actions/runs/1002",
              "created_at": "2026-12-03T06:20:00Z",
              "run_started_at": "   ",
              "updated_at": "2026-12-03T06:21:00Z",
              "run_number": 38
            }
          ]
        }"#;
        let runs = parse_workflow_runs_json(runs_json).unwrap();
        assert_eq!(runs.len(), 2);
        assert_eq!(runs[0].name, "Release");
        assert_eq!(runs[0].display_title, "chore(release): 发布 v0.13.1");
        assert_eq!(runs[0].head_branch, "v0.13.1");
        assert_eq!(runs[0].head_sha, "b0dae1e9876543210");
        assert_eq!(runs[0].event, "push");
        assert_eq!(runs[0].actor_login, "myismu");
        assert_eq!(
            runs[0].run_started_at.as_deref(),
            Some("2026-12-03T06:30:05Z")
        );
        assert_eq!(runs[0].run_attempt, 2);

        // display_title 为空时回退为工作流名，actor 缺失时回退 triggering_actor，空白时间归为 None
        assert_eq!(runs[1].display_title, "CI");
        assert_eq!(runs[1].actor_login, "reviewer");
        assert_eq!(runs[1].run_started_at, None);
        assert_eq!(runs[1].run_attempt, 1);

        let jobs_json = r#"{
          "jobs": [
            {
              "id": 5001,
              "name": "build-windows",
              "status": "completed",
              "conclusion": "success",
              "html_url": "https://github.com/myismu/JarvisAgent/actions/runs/1001/job/5001",
              "started_at": "2026-12-03T06:30:06Z",
              "completed_at": "2026-12-03T06:31:20Z",
              "labels": ["windows-latest", "  "],
              "steps": [
                {
                  "name": "Checkout",
                  "status": "completed",
                  "conclusion": "success",
                  "number": 1,
                  "started_at": "2026-12-03T06:30:06Z",
                  "completed_at": "2026-12-03T06:30:10Z"
                }
              ]
            }
          ]
        }"#;
        let jobs = parse_workflow_jobs_json(jobs_json).unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].labels, vec!["windows-latest".to_string()]);
        assert_eq!(jobs[0].started_at.as_deref(), Some("2026-12-03T06:30:06Z"));
        assert_eq!(
            jobs[0].completed_at.as_deref(),
            Some("2026-12-03T06:31:20Z")
        );
        assert_eq!(jobs[0].steps.len(), 1);
        assert_eq!(
            jobs[0].steps[0].completed_at.as_deref(),
            Some("2026-12-03T06:30:10Z")
        );

        // 取消接口状态码翻译校验：202 成功、409 冲突、401 触发续期、403 权限不足
        assert!(interpret_cancel_workflow_response(StatusCode::ACCEPTED, "", false).is_ok());
        let conflict =
            interpret_cancel_workflow_response(StatusCode::CONFLICT, "", false).unwrap_err();
        assert!(conflict.contains("不支持取消"), "实际: {}", conflict);
        let unauth =
            interpret_cancel_workflow_response(StatusCode::UNAUTHORIZED, "", true).unwrap_err();
        assert!(unauth.contains("已失效"), "实际: {}", unauth);
        let forbidden = interpret_cancel_workflow_response(
            StatusCode::FORBIDDEN,
            r#"{"message":"Must have admin rights to Repository."}"#,
            false,
        )
        .unwrap_err();
        assert!(forbidden.contains("权限不足"), "实际: {}", forbidden);

        // 作业原始日志截断校验：不超限原样返回，超限时按 UTF-8 字符边界与换行对齐保留尾部
        let (full, full_trunc) = super::automation::slice_job_log_tail("line1\r\nline2\r\n", 1024);
        assert!(!full_trunc);
        assert_eq!(full, "line1\nline2");

        let long_raw = "2026-12-03T06:00:01Z 第一行中文输出\n2026-12-03T06:00:02Z 第二行编译日志\n2026-12-03T06:00:03Z failures:\n2026-12-03T06:00:04Z ##[error]Process completed with exit code 1.\n";
        let (tail, tail_trunc) = super::automation::slice_job_log_tail(long_raw, 90);
        assert!(tail_trunc);
        assert!(tail.contains("##[error]Process completed with exit code 1."));
        assert!(!tail.contains("第一行中文输出"));
    }
}
