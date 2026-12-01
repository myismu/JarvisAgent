//! # github/client.rs — GitHub REST API 客户端封装
//!
//! 负责向 GitHub API 发起账号资料读取（`/user`）、已验证邮箱查询（`/user/emails`）、
//! 仓库列表查询（`GET /user/repos`）及远程仓库创建（`POST /user/repos`），统一处理必填请求头、隐私邮箱合成与中文错误翻译。
//!
//! ## Key Exports
//! - `build_github_http_client()`: 构建带超时与规范 `User-Agent` 的共享 HTTP 客户端
//! - `fetch_account_profile()`: 拉取当前令牌对应的 GitHub 用户资料与已验证邮箱列表
//! - `create_repository()`: 在当前登录账号下创建新的 GitHub 公开或私有仓库
//! - `list_repositories()`: 拉取当前账号有权限访问的 GitHub 仓库列表（按最近更新时间倒序）
//! - `validate_repo_name()`: 校验 GitHub 仓库名称合法性
//! - `build_email_list_and_recommended()`: 纯函数组装已验证邮箱与隐私邮箱列表（供单测验证）
//!
//! ## Dependencies
//! - Internal: `super::types`
//! - External: `reqwest`, `serde`

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use reqwest::header::{HeaderMap, HeaderValue, ACCEPT, AUTHORIZATION, USER_AGENT};
use reqwest::StatusCode;
use serde::Deserialize;

use super::types::{GitHubAccountProfile, GitHubEmailItem, GitHubRepoItem};

pub(super) const GITHUB_API_BASE: &str = "https://api.github.com";
pub(super) const GITHUB_API_VERSION: &str = "2022-11-28";

/// 构造统一 HTTP 客户端（自动遵守系统 `HTTP_PROXY` / `HTTPS_PROXY` 环境变量并附加规范请求头）
pub fn build_github_http_client() -> Result<reqwest::Client, String> {
    let ua = format!("JarvisAgent/{}", env!("CARGO_PKG_VERSION"));
    let mut headers = HeaderMap::new();
    headers.insert(
        USER_AGENT,
        HeaderValue::from_str(&ua).unwrap_or_else(|_| HeaderValue::from_static("JarvisAgent")),
    );
    reqwest::Client::builder()
        .default_headers(headers)
        .connect_timeout(Duration::from_secs(12))
        .timeout(Duration::from_secs(25))
        .build()
        .map_err(|e| format!("初始化 GitHub HTTP 客户端失败：{}", e))
}

#[derive(Debug, Deserialize)]
struct RawGitHubUser {
    id: u64,
    login: String,
    name: Option<String>,
    avatar_url: Option<String>,
    html_url: Option<String>,
    email: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(super) struct RawGitHubEmail {
    pub email: String,
    pub primary: bool,
    pub verified: bool,
}

#[derive(Debug, Deserialize)]
struct RawGitHubErrorBody {
    message: Option<String>,
    errors: Option<Vec<RawGitHubErrorEntry>>,
}

/// GitHub REST API 错误列表项：部分接口返回结构化对象，PR Review 等接口返回纯字符串数组
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum RawGitHubErrorEntry {
    Text(String),
    Obj(RawGitHubErrorItem),
}

#[derive(Debug, Deserialize)]
struct RawGitHubErrorItem {
    message: Option<String>,
    field: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct CreatedGitHubRepo {
    pub full_name: String,
    pub html_url: String,
    pub clone_url: String,
    pub private: bool,
}

/// 纯函数：合并 `/user/emails` 返回的已验证邮箱与 GitHub 官方防泄露隐私邮箱，并计算推荐默认邮箱
pub(super) fn build_email_list_and_recommended(
    user_id: u64,
    login: &str,
    public_email: Option<&str>,
    raw_emails: Vec<RawGitHubEmail>,
) -> (Vec<GitHubEmailItem>, String) {
    let noreply = format!("{}+{}@users.noreply.github.com", user_id, login);
    let mut items: Vec<GitHubEmailItem> = raw_emails
        .into_iter()
        .filter(|e| e.verified && !e.email.trim().is_empty())
        .map(|e| {
            let trimmed = e.email.trim().to_string();
            let is_no_reply = trimmed
                .to_ascii_lowercase()
                .ends_with("@users.noreply.github.com");
            GitHubEmailItem {
                email: trimmed,
                primary: e.primary,
                verified: e.verified,
                is_no_reply,
            }
        })
        .collect();

    // 确保官方隐私邮箱始终出现在可选项中，方便开启 GitHub 邮箱隐私保护的用户一键选用
    let has_noreply = items
        .iter()
        .any(|item| item.email.eq_ignore_ascii_case(&noreply));
    if !has_noreply {
        items.push(GitHubEmailItem {
            email: noreply.clone(),
            primary: false,
            verified: true,
            is_no_reply: true,
        });
    }

    // 排序：主邮箱靠前 -> 隐私邮箱靠前 -> 其余按字母序
    items.sort_by(|a, b| {
        b.primary
            .cmp(&a.primary)
            .then_with(|| b.is_no_reply.cmp(&a.is_no_reply))
            .then_with(|| a.email.cmp(&b.email))
    });

    // 若用户未设置公开邮箱（常见于开启了 GitHub "Keep my email addresses private"），
    // 优先推荐官方 noreply 隐私邮箱，避免触发 GitHub GH007 推送拦截；
    // 否则优先推荐主邮箱。
    let has_public_email = public_email.map(|s| !s.trim().is_empty()).unwrap_or(false);
    let recommended = if !has_public_email {
        items
            .iter()
            .find(|i| i.is_no_reply)
            .or_else(|| items.iter().find(|i| i.primary))
            .or_else(|| items.first())
            .map(|i| i.email.clone())
            .unwrap_or_else(|| noreply.clone())
    } else {
        items
            .iter()
            .find(|i| i.primary)
            .or_else(|| items.first())
            .map(|i| i.email.clone())
            .unwrap_or_else(|| noreply.clone())
    };

    (items, recommended)
}

/// 将 GitHub HTTP 响应错误转换为清晰可读的中文错误信息
pub(super) fn format_github_api_error(status: StatusCode, body: &str, action: &str) -> String {
    if status == StatusCode::UNAUTHORIZED {
        return "GitHub 登录令牌已失效或被撤销，请重新登录 GitHub".to_string();
    }
    if let Ok(parsed) = serde_json::from_str::<RawGitHubErrorBody>(body) {
        if let Some(errs) = parsed.errors {
            for entry in errs {
                let (msg_opt, field_opt) = match entry {
                    RawGitHubErrorEntry::Text(text) => (Some(text), None),
                    RawGitHubErrorEntry::Obj(item) => (item.message, item.field),
                };
                if let Some(msg) = msg_opt
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                {
                    let lower = msg.to_ascii_lowercase();
                    if lower.contains("name already exists") {
                        return "你的 GitHub 账号下已存在同名仓库，请更换仓库名称后重试"
                            .to_string();
                    }
                    if lower.contains("approve your own pull request") {
                        return "GitHub 不允许批准自己创建的 PR，请切换为「仅发表评论（Comment）」"
                            .to_string();
                    }
                    if lower.contains("request changes on your own pull request") {
                        return "GitHub 不允许对自己创建的 PR 发起「请求修改」，请切换为「仅发表评论（Comment）」"
                            .to_string();
                    }
                    let field = field_opt.unwrap_or_default();
                    if field.is_empty() {
                        return format!("{}失败：{}", action, msg);
                    }
                    return format!("{}失败（{}）：{}", action, field, msg);
                }
            }
        }
        if let Some(msg) = parsed.message {
            if status == StatusCode::FORBIDDEN && msg.to_ascii_lowercase().contains("rate limit") {
                return "GitHub API 请求频率受限，请稍后再试".to_string();
            }
            if status == StatusCode::FORBIDDEN {
                return format!(
                    "{}权限不足：{}（请确认已授予 repo 权限或重新登录）",
                    action, msg
                );
            }
            return format!("{}失败：{}", action, msg);
        }
    }
    format!("{}失败（HTTP {}）", action, status.as_u16())
}

/// 拉取当前令牌对应的 GitHub 用户信息与全部已验证邮箱
pub async fn fetch_account_profile(
    access_token: &str,
    scopes: Vec<String>,
) -> Result<GitHubAccountProfile, String> {
    let client = build_github_http_client()?;
    let auth_val = format!("Bearer {}", access_token);

    let user_resp = client
        .get(format!("{}/user", GITHUB_API_BASE))
        .header(ACCEPT, "application/vnd.github+json")
        .header("X-GitHub-Api-Version", GITHUB_API_VERSION)
        .header(AUTHORIZATION, &auth_val)
        .send()
        .await
        .map_err(|e| format!("连接 GitHub 获取用户信息失败，请检查网络或代理设置：{}", e))?;

    let user_status = user_resp.status();
    let user_body = user_resp
        .text()
        .await
        .map_err(|e| format!("读取 GitHub 用户信息响应失败：{}", e))?;
    if !user_status.is_success() {
        return Err(format_github_api_error(
            user_status,
            &user_body,
            "获取 GitHub 用户信息",
        ));
    }

    let user: RawGitHubUser =
        serde_json::from_str(&user_body).map_err(|e| format!("解析 GitHub 用户信息失败：{}", e))?;

    // 同步查询 /user/emails 获取全部已验证邮箱；若因权限不足等原因未返回，仍可使用公开邮箱与隐私邮箱兜底
    let mut raw_emails: Vec<RawGitHubEmail> = Vec::new();
    if let Ok(email_resp) = client
        .get(format!("{}/user/emails", GITHUB_API_BASE))
        .header(ACCEPT, "application/vnd.github+json")
        .header("X-GitHub-Api-Version", GITHUB_API_VERSION)
        .header(AUTHORIZATION, &auth_val)
        .send()
        .await
    {
        if email_resp.status().is_success() {
            if let Ok(text) = email_resp.text().await {
                if let Ok(parsed) = serde_json::from_str::<Vec<RawGitHubEmail>>(&text) {
                    raw_emails = parsed;
                }
            }
        }
    }

    // 若 /user/emails 未返回任何项但 /user 有公开邮箱，将其补入
    if raw_emails.is_empty() {
        if let Some(pub_email) = user
            .email
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            raw_emails.push(RawGitHubEmail {
                email: pub_email.to_string(),
                primary: true,
                verified: true,
            });
        }
    }

    let (emails, recommended_email) =
        build_email_list_and_recommended(user.id, &user.login, user.email.as_deref(), raw_emails);

    let display_name = user
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&user.login)
        .to_string();

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    Ok(GitHubAccountProfile {
        id: user.id,
        login: user.login.clone(),
        name: display_name,
        avatar_url: user.avatar_url.unwrap_or_default(),
        html_url: user
            .html_url
            .unwrap_or_else(|| format!("https://github.com/{}", user.login)),
        emails,
        recommended_email,
        scopes,
        updated_at: now,
    })
}

/// 校验 GitHub 仓库名称合法性（仅允许字母、数字、`-`、`_`、`.`，且长度 1~100、不能为 `.` 或 `..`）
pub fn validate_repo_name(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("仓库名称不能为空".to_string());
    }
    if trimmed.len() > 100 {
        return Err("仓库名称不能超过 100 个字符".to_string());
    }
    if trimmed == "." || trimmed == ".." || trimmed.starts_with('-') {
        return Err(format!("非法的 GitHub 仓库名称「{}」", trimmed));
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err("仓库名称仅支持英文字母、数字、连字符(-)、下划线(_)与点(.)".to_string());
    }
    Ok(trimmed.to_string())
}

/// 在当前登录的 GitHub 账号下新建仓库（`POST /user/repos`）
pub async fn create_repository(
    access_token: &str,
    name: &str,
    description: Option<&str>,
    is_private: bool,
) -> Result<CreatedGitHubRepo, String> {
    let clean_name = validate_repo_name(name)?;
    let clean_desc = description
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("");

    let client = build_github_http_client()?;
    let payload = serde_json::json!({
        "name": clean_name,
        "description": clean_desc,
        "private": is_private,
        "auto_init": false,
    });

    let resp = client
        .post(format!("{}/user/repos", GITHUB_API_BASE))
        .header(ACCEPT, "application/vnd.github+json")
        .header("X-GitHub-Api-Version", GITHUB_API_VERSION)
        .header(AUTHORIZATION, format!("Bearer {}", access_token))
        .json(&payload)
        .send()
        .await
        .map_err(|e| format!("连接 GitHub 创建仓库失败，请检查网络或代理设置：{}", e))?;

    let status = resp.status();
    let body = resp
        .text()
        .await
        .map_err(|e| format!("读取 GitHub 创建仓库响应失败：{}", e))?;

    if !status.is_success() {
        return Err(format_github_api_error(status, &body, "创建 GitHub 仓库"));
    }

    serde_json::from_str::<CreatedGitHubRepo>(&body)
        .map_err(|e| format!("解析 GitHub 仓库创建结果失败：{}", e))
}

#[derive(Debug, Deserialize)]
struct RawGitHubRepo {
    id: u64,
    name: String,
    full_name: String,
    description: Option<String>,
    private: bool,
    default_branch: Option<String>,
    clone_url: String,
    html_url: String,
    language: Option<String>,
    pushed_at: Option<String>,
    updated_at: Option<String>,
}

/// 拉取当前登录账号可访问的 GitHub 仓库列表（按最近更新倒序，供一键克隆选择）
pub async fn list_repositories(
    access_token: &str,
    page: u32,
    per_page: u32,
) -> Result<Vec<GitHubRepoItem>, String> {
    let safe_page = page.max(1);
    let safe_per_page = per_page.clamp(1, 100);
    let client = build_github_http_client()?;
    let url = format!(
        "{}/user/repos?sort=updated&direction=desc&affiliation=owner,collaborator,organization_member&page={}&per_page={}",
        GITHUB_API_BASE, safe_page, safe_per_page
    );

    let resp = client
        .get(&url)
        .header(ACCEPT, "application/vnd.github+json")
        .header("X-GitHub-Api-Version", GITHUB_API_VERSION)
        .header(AUTHORIZATION, format!("Bearer {}", access_token))
        .send()
        .await
        .map_err(|e| format!("连接 GitHub 获取仓库列表失败，请检查网络或代理设置：{}", e))?;

    let status = resp.status();
    let body = resp
        .text()
        .await
        .map_err(|e| format!("读取 GitHub 仓库列表响应失败：{}", e))?;

    if !status.is_success() {
        return Err(format_github_api_error(
            status,
            &body,
            "获取 GitHub 仓库列表",
        ));
    }

    let raw_list: Vec<RawGitHubRepo> =
        serde_json::from_str(&body).map_err(|e| format!("解析 GitHub 仓库列表失败：{}", e))?;

    Ok(raw_list
        .into_iter()
        .map(|r| GitHubRepoItem {
            id: r.id,
            name: r.name,
            full_name: r.full_name,
            description: r.description.unwrap_or_default(),
            is_private: r.private,
            default_branch: r.default_branch.unwrap_or_else(|| "main".to_string()),
            clone_url: r.clone_url,
            html_url: r.html_url,
            language: r.language,
            updated_at: r.pushed_at.or(r.updated_at).unwrap_or_default(),
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_github_api_error_handles_string_array_and_own_pr_review() {
        let body = r#"{"message":"Unprocessable Entity","errors":["Can not approve your own pull request"]}"#;
        let msg = format_github_api_error(StatusCode::UNPROCESSABLE_ENTITY, body, "提交 PR 评审");
        assert!(msg.contains("不允许批准自己创建的 PR"), "实际: {}", msg);

        let body_rc = r#"{"message":"Unprocessable Entity","errors":["Can not request changes on your own pull request"]}"#;
        let msg_rc =
            format_github_api_error(StatusCode::UNPROCESSABLE_ENTITY, body_rc, "提交 PR 评审");
        assert!(msg_rc.contains("请求修改"), "实际: {}", msg_rc);

        let body_custom = r#"{"message":"Validation Failed","errors":["Review cannot be blank"]}"#;
        let msg_custom = format_github_api_error(
            StatusCode::UNPROCESSABLE_ENTITY,
            body_custom,
            "提交 PR 评审",
        );
        assert_eq!(msg_custom, "提交 PR 评审失败：Review cannot be blank");
    }

    #[test]
    fn format_github_api_error_handles_object_array_errors() {
        let body = r#"{"message":"Repository creation failed.","errors":[{"field":"name","message":"name already exists on this account"}]}"#;
        let msg = format_github_api_error(StatusCode::UNPROCESSABLE_ENTITY, body, "创建仓库");
        assert!(msg.contains("已存在同名仓库"), "实际: {}", msg);
    }
}
