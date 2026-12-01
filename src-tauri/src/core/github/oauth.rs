//! # github/oauth.rs — GitHub OAuth Device Flow（设备流）状态机与令牌静默续期
//!
//! 封装纯桌面端零服务端、零 `client_secret` 泄露的 GitHub OAuth Device Flow（RFC 8628）授权流程，
//! 并实现 `Expire user access tokens` 模式下的 `refresh_token` 并发安全自动轮换续期。
//!
//! ## Key Exports
//! - `DEFAULT_GITHUB_CLIENT_ID` / `GITHUB_OAUTH_SCOPE`: 默认公开 Client ID 与权限范围
//! - `StoredGitHubTokens`: 存入系统原生凭据库（`infra::credentials`）的令牌结构体
//! - `load_tokens()` / `save_tokens()` / `clear_tokens()`: 令牌凭据读写
//! - `request_device_code()` / `poll_device_token_once()` / `refresh_access_token()`: GitHub OAuth 端点调用
//! - `ensure_valid_access_token()`: 带双重检查锁（Double-Checked Locking）的静默令牌续期
//!
//! ## Dependencies
//! - Internal: `crate::infra::credentials`, `super::client`
//! - External: `reqwest`, `serde`, `tokio`
//!
//! ## Constraints
//! - `StoredGitHubTokens` 仅允许读写系统凭据管理器，严禁落盘至普通文件或输出到日志

use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

use reqwest::header::ACCEPT;
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex as AsyncMutex;

use crate::infra::credentials;

use super::client::build_github_http_client;

/// JarvisAgent 内置的公开 GitHub OAuth App Client ID（已开启 Device Flow，不含 Client Secret）
pub const DEFAULT_GITHUB_CLIENT_ID: &str = "Ov23lil6pctEgV4U2X9x";

/// 申请的 OAuth 权限范围：读取用户资料、读取已验证邮箱、读写仓库（支撑一键发布与 HTTPS 免密推拉）
pub const GITHUB_OAUTH_SCOPE: &str = "read:user user:email repo";

const CRED_SERVICE: &str = "github";
const CRED_ACCOUNT: &str = "oauth";
const GITHUB_DEVICE_CODE_URL: &str = "https://github.com/login/device/code";
const GITHUB_ACCESS_TOKEN_URL: &str = "https://github.com/login/oauth/access_token";

/// 令牌距离过期不足 5 分钟时自动触发后台静默刷新
const REFRESH_LEAD_SECS: i64 = 300;

/// 串行化 refresh_token 刷新操作的异步互斥锁：
/// GitHub 的 refresh_token 为单次有效轮换机制，必须防止多个并发请求同时拿同一个旧 refresh_token 刷新导致互踢。
static TOKEN_REFRESH_LOCK: OnceLock<AsyncMutex<()>> = OnceLock::new();

fn refresh_lock() -> &'static AsyncMutex<()> {
    TOKEN_REFRESH_LOCK.get_or_init(|| AsyncMutex::new(()))
}

/// 持久化在操作系统凭据管理器中的敏感令牌载荷
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredGitHubTokens {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    /// `access_token` 过期时间戳（Unix 秒；未开启令牌过期时为 None）
    #[serde(default)]
    pub expires_at: Option<i64>,
    /// `refresh_token` 过期时间戳（Unix 秒）
    #[serde(default)]
    pub refresh_token_expires_at: Option<i64>,
    /// 本次令牌获批的 Scope 列表
    #[serde(default)]
    pub scopes: Vec<String>,
    /// 签发该令牌时使用的 Client ID（静默续期时必须与签发时保持一致）
    pub client_id: String,
}

impl StoredGitHubTokens {
    /// 判断是否包含指定权限范围（如 `"repo"`）
    pub fn has_scope(&self, target: &str) -> bool {
        self.scopes.iter().any(|s| s.eq_ignore_ascii_case(target))
    }

    /// 判断 `access_token` 是否已过期或即将过期（预留 5 分钟安全窗口）
    pub fn needs_refresh(&self, now_secs: i64) -> bool {
        match self.expires_at {
            Some(exp) => now_secs + REFRESH_LEAD_SECS >= exp,
            None => false,
        }
    }
}

/// Device Flow 第一步响应：包含内部轮询用的 `device_code` 与展示给用户的 8 位 `user_code`
#[derive(Debug, Clone, Deserialize)]
pub struct DeviceCodeResponse {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub expires_in: u64,
    #[serde(default = "default_poll_interval")]
    pub interval: u64,
}

fn default_poll_interval() -> u64 {
    5
}

/// Device Flow 轮询单次响应的解析结果
#[derive(Debug)]
pub enum DevicePollOutcome {
    Authorized(StoredGitHubTokens),
    Pending,
    SlowDown(Option<u64>),
    Expired,
    Denied,
    Failed(String),
}

#[derive(Debug, Deserialize)]
struct RawTokenResponse {
    access_token: Option<String>,
    scope: Option<String>,
    expires_in: Option<i64>,
    refresh_token: Option<String>,
    refresh_token_expires_in: Option<i64>,
    error: Option<String>,
    error_description: Option<String>,
    interval: Option<u64>,
}

pub fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// 拆分 GitHub 返回的 scope 字符串（兼容空格或逗号分隔）
pub fn parse_scopes(raw: Option<&str>) -> Vec<String> {
    raw.unwrap_or("")
        .split(|c: char| c.is_whitespace() || c == ',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

pub fn load_tokens() -> Result<Option<StoredGitHubTokens>, String> {
    let Some(raw) = credentials::load_secret(CRED_SERVICE, CRED_ACCOUNT)? else {
        return Ok(None);
    };
    let parsed: StoredGitHubTokens = serde_json::from_str(&raw)
        .map_err(|e| format!("解析系统凭据库中的 GitHub 令牌失败：{}", e))?;
    if parsed.access_token.trim().is_empty() {
        return Ok(None);
    }
    Ok(Some(parsed))
}

pub fn save_tokens(tokens: &StoredGitHubTokens) -> Result<(), String> {
    let serialized =
        serde_json::to_string(tokens).map_err(|e| format!("序列化 GitHub 令牌失败：{}", e))?;
    credentials::save_secret(CRED_SERVICE, CRED_ACCOUNT, &serialized)
}

pub fn clear_tokens() -> Result<(), String> {
    credentials::delete_secret(CRED_SERVICE, CRED_ACCOUNT)
}

/// 将 GitHub Token 响应转换为 `StoredGitHubTokens`
fn into_stored_tokens(
    raw: RawTokenResponse,
    client_id: &str,
    fallback_scopes: &[String],
) -> Option<StoredGitHubTokens> {
    let access_token = raw.access_token?.trim().to_string();
    if access_token.is_empty() {
        return None;
    }
    let now = now_unix_secs();
    let scopes = {
        let parsed = parse_scopes(raw.scope.as_deref());
        if parsed.is_empty() {
            fallback_scopes.to_vec()
        } else {
            parsed
        }
    };
    Some(StoredGitHubTokens {
        access_token,
        refresh_token: raw
            .refresh_token
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        expires_at: raw.expires_in.map(|secs| now + secs),
        refresh_token_expires_at: raw.refresh_token_expires_in.map(|secs| now + secs),
        scopes,
        client_id: client_id.to_string(),
    })
}

/// Device Flow 步骤 1：向 GitHub 申请设备验证码（8 位 `user_code`）
pub async fn request_device_code(client_id: &str) -> Result<DeviceCodeResponse, String> {
    let clean_id = client_id.trim();
    if clean_id.is_empty() {
        return Err("未配置有效的 GitHub OAuth Client ID".to_string());
    }
    let client = build_github_http_client()?;
    let resp = client
        .post(GITHUB_DEVICE_CODE_URL)
        .header(ACCEPT, "application/json")
        .form(&[("client_id", clean_id), ("scope", GITHUB_OAUTH_SCOPE)])
        .send()
        .await
        .map_err(|e| {
            format!(
                "连接 GitHub 发起设备码登录失败，请检查网络或代理设置：{}",
                e
            )
        })?;

    let status = resp.status();
    let body = resp
        .text()
        .await
        .map_err(|e| format!("读取 GitHub 设备码响应失败：{}", e))?;
    if !status.is_success() {
        return Err(format!(
            "GitHub 拒绝了设备码登录请求（HTTP {}），请检查 Client ID 是否正确并开启 Enable Device Flow：{}",
            status.as_u16(),
            body.trim()
        ));
    }

    // 若应用未开启 Device Flow，GitHub 有时返回 200 但 body 内含 error 字段
    if let Ok(err_probe) = serde_json::from_str::<RawTokenResponse>(&body) {
        if let Some(err_code) = err_probe.error {
            let desc = err_probe.error_description.unwrap_or(err_code);
            return Err(format!(
                "发起 GitHub 设备码登录失败：{}（请确认 OAuth App 已勾选 Enable Device Flow）",
                desc
            ));
        }
    }

    serde_json::from_str::<DeviceCodeResponse>(&body)
        .map_err(|e| format!("解析 GitHub 设备码响应失败：{}", e))
}

/// Device Flow 步骤 2：单次轮询检查用户是否已在浏览器完成授权
pub async fn poll_device_token_once(
    client_id: &str,
    device_code: &str,
) -> Result<DevicePollOutcome, String> {
    let client = build_github_http_client()?;
    let resp = client
        .post(GITHUB_ACCESS_TOKEN_URL)
        .header(ACCEPT, "application/json")
        .form(&[
            ("client_id", client_id),
            ("device_code", device_code),
            ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
        ])
        .send()
        .await
        .map_err(|e| format!("轮询 GitHub 授权状态网络异常：{}", e))?;

    let body = resp
        .text()
        .await
        .map_err(|e| format!("读取 GitHub 授权轮询响应失败：{}", e))?;

    let raw: RawTokenResponse =
        serde_json::from_str(&body).map_err(|e| format!("解析 GitHub 授权轮询响应失败：{}", e))?;

    if let Some(tokens) = into_stored_tokens(
        raw.clone_for_tokens(),
        client_id,
        &parse_scopes(Some(GITHUB_OAUTH_SCOPE)),
    ) {
        return Ok(DevicePollOutcome::Authorized(tokens));
    }

    match raw.error.as_deref() {
        Some("authorization_pending") => Ok(DevicePollOutcome::Pending),
        Some("slow_down") => Ok(DevicePollOutcome::SlowDown(raw.interval)),
        Some("expired_token") => Ok(DevicePollOutcome::Expired),
        Some("access_denied") => Ok(DevicePollOutcome::Denied),
        Some(other) => {
            let desc = raw
                .error_description
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| other.to_string());
            Ok(DevicePollOutcome::Failed(desc))
        }
        None => Ok(DevicePollOutcome::Failed(
            "GitHub 未返回有效令牌".to_string(),
        )),
    }
}

impl RawTokenResponse {
    fn clone_for_tokens(&self) -> Self {
        Self {
            access_token: self.access_token.clone(),
            scope: self.scope.clone(),
            expires_in: self.expires_in,
            refresh_token: self.refresh_token.clone(),
            refresh_token_expires_in: self.refresh_token_expires_in,
            error: self.error.clone(),
            error_description: self.error_description.clone(),
            interval: self.interval,
        }
    }
}

/// 使用 `refresh_token` 静默换取新一对令牌（Device Flow 签发的令牌无需 `client_secret`）
pub async fn refresh_access_token(
    current: &StoredGitHubTokens,
) -> Result<StoredGitHubTokens, String> {
    let refresh_tok = current
        .refresh_token
        .as_deref()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "GitHub 令牌已过期且无刷新令牌，请重新登录 GitHub".to_string())?;

    let client = build_github_http_client()?;
    let resp = client
        .post(GITHUB_ACCESS_TOKEN_URL)
        .header(ACCEPT, "application/json")
        .form(&[
            ("client_id", current.client_id.as_str()),
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_tok),
        ])
        .send()
        .await
        .map_err(|e| format!("静默刷新 GitHub 令牌网络失败，请检查网络或代理设置：{}", e))?;

    let body = resp
        .text()
        .await
        .map_err(|e| format!("读取 GitHub 令牌刷新响应失败：{}", e))?;

    let raw: RawTokenResponse =
        serde_json::from_str(&body).map_err(|e| format!("解析 GitHub 令牌刷新响应失败：{}", e))?;

    if let Some(err_code) = raw.error.as_deref() {
        // 刷新令牌已过期、已被吊销或被单次轮换消耗，清理失效凭据引导重新登录
        if matches!(
            err_code,
            "bad_refresh_token"
                | "invalid_grant"
                | "incorrect_client_credentials"
                | "access_denied"
        ) {
            let _ = clear_tokens();
            return Err("GitHub 登录授权已过期或被撤销，请重新登录 GitHub".to_string());
        }
        let desc = raw
            .error_description
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| err_code.to_string());
        return Err(format!("刷新 GitHub 登录令牌失败：{}", desc));
    }

    let next = into_stored_tokens(raw, &current.client_id, &current.scopes)
        .ok_or_else(|| "刷新 GitHub 令牌失败：未收到新的 access_token".to_string())?;
    save_tokens(&next)?;
    Ok(next)
}

/// 获取当前有效的 GitHub 令牌（采用双重检查锁，临近过期时自动静默刷新并原子更新凭据库）
pub async fn ensure_valid_access_token(force_refresh: bool) -> Result<StoredGitHubTokens, String> {
    let now = now_unix_secs();
    let initial = load_tokens()?.ok_or_else(|| "尚未登录 GitHub 账号，请先完成登录".to_string())?;
    if !force_refresh && !initial.needs_refresh(now) {
        return Ok(initial);
    }

    let _guard = refresh_lock().lock().await;
    // 拿到锁后二次检查：可能前一个并发请求刚刚已经刷新成功并写入了新令牌
    let latest = load_tokens()?.ok_or_else(|| "尚未登录 GitHub 账号，请先完成登录".to_string())?;
    let now_after = now_unix_secs();
    if !force_refresh && !latest.needs_refresh(now_after) {
        return Ok(latest);
    }

    if latest.refresh_token.is_none() {
        // 未启用令牌过期的旧令牌若未强制刷新则直接返回；强制刷新时说明服务端已 401，要求重登
        if force_refresh {
            let _ = clear_tokens();
            return Err("GitHub 登录令牌已失效，请重新登录 GitHub".to_string());
        }
        return Ok(latest);
    }

    refresh_access_token(&latest).await
}
