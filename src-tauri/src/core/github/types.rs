//! # github/types.rs — GitHub 账号登录与仓库发布跨端契约类型
//!
//! 定义 GitHub 账号公开资料、已验证邮箱项、Device Flow 设备码视图、认证状态快照、
//! 仓库发布结果及实时推送事件载荷。所有跨端结构体派生 `ts_rs::TS`，绝不包含敏感令牌。
//!
//! ## Key Exports
//! - `GitHubEmailItem` / `GitHubAccountProfile`: GitHub 公开账号与邮箱清单
//! - `GitHubDeviceFlowView`: Device Flow（设备流）进行中视图（不含敏感 `device_code`）
//! - `GitHubAuthState`: 前端展示所需的完整登录态快照
//! - `GitHubPublishResult`: 一键发布本地仓库到 GitHub 的回执
//! - `GitHubAuthChangedEvent`: Tauri 事件 `github-auth-changed` 载荷

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::core::git::GitRepoSummary;

/// GitHub 账号下的单条可选提交邮箱（包含已验证真实邮箱与官方隐私邮箱）
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct GitHubEmailItem {
    /// 邮箱地址
    pub email: String,
    /// 是否为 GitHub 主邮箱
    pub primary: bool,
    /// 是否已通过 GitHub 验证
    pub verified: bool,
    /// 是否为 GitHub 官方防隐私泄露邮箱（`<id>+<login>@users.noreply.github.com`）
    pub is_no_reply: bool,
}

/// 已登录 GitHub 账号的非敏感公开资料（持久化至 `data/github-account.json`）
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct GitHubAccountProfile {
    /// GitHub 数字用户 ID（转 number 供前端使用）
    #[ts(type = "number")]
    pub id: u64,
    /// GitHub 登录名（如 `myismu`）
    pub login: String,
    /// GitHub 显示名称（若未填写则回退为 `login`）
    pub name: String,
    /// 头像 URL
    pub avatar_url: String,
    /// 个人主页 URL
    pub html_url: String,
    /// 可用于 Git 提交的已验证邮箱与官方隐私邮箱列表
    pub emails: Vec<GitHubEmailItem>,
    /// 推荐用于 Git `user.email` 的默认邮箱（自动适配 GitHub 邮箱隐私保护设置）
    pub recommended_email: String,
    /// 当前令牌已获授权的 OAuth Scope 列表（如 `["read:user", "user:email", "repo"]`）
    pub scopes: Vec<String>,
    /// 最近一次同步时间戳（Unix 秒）
    #[ts(type = "number")]
    pub updated_at: i64,
}

/// 正在进行的 GitHub Device Flow（设备流）前端展示视图（仅暴露安全公开字段）
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct GitHubDeviceFlowView {
    /// 8 位用户验证码（如 `WDJB-MJHT`），由用户在 GitHub 网页粘贴确认
    pub user_code: String,
    /// GitHub 设备验证页地址（通常为 `https://github.com/login/device`）
    pub verification_uri: String,
    /// 验证码过期时间戳（Unix 秒）
    #[ts(type = "number")]
    pub expires_at: i64,
    /// 当前轮询间隔（秒）
    pub interval: u64,
}

/// GitHub 认证完整状态快照（供设置页「账号」分页与 Git 弹窗共享）
#[derive(Serialize, Deserialize, Debug, Clone, Default, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct GitHubAuthState {
    /// 是否已登录且系统凭据库中存在有效令牌
    pub logged_in: bool,
    /// 已登录账号公开资料
    #[ts(optional = nullable)]
    pub profile: Option<GitHubAccountProfile>,
    /// 若正在等待浏览器设备码确认，返回进行中的设备流视图
    #[ts(optional = nullable)]
    pub pending_flow: Option<GitHubDeviceFlowView>,
    /// 当前生效的公开 OAuth Client ID
    pub client_id: String,
    /// 当前是否使用了用户自定义的 Client ID（false 表示使用内置默认值）
    pub custom_client_id: bool,
    /// 是否具备 `repo` 仓库读写权限（决定能否一键发布仓库与 HTTPS 免密推送）
    pub has_repo_scope: bool,
}

/// 一键发布本地仓库到 GitHub 的回执（显式区分“全部完成”与“已建库绑定但首次推送失败”两种状态）
#[derive(Serialize, Deserialize, Debug, Clone, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct GitHubPublishResult {
    /// 仓库全名（如 `myismu/test`）
    pub full_name: String,
    /// GitHub 网页主页地址
    pub html_url: String,
    /// 绑定为 `origin` 的 HTTPS 克隆地址（不含令牌）
    pub clone_url: String,
    /// 是否为私有仓库
    pub is_private: bool,
    /// 首次推送是否已成功（false 表示远程仓库已创建且已绑定 origin，可直接在弹窗内重试推送）
    pub pushed: bool,
    /// 当 `pushed == false` 时携带的首次推送错误详情
    #[ts(optional = nullable)]
    pub push_error: Option<String>,
    /// 面向用户的状态提示
    pub message: String,
    /// 发布操作完成后的最新本地仓库摘要
    pub summary: GitRepoSummary,
}

/// `github-auth-changed` 推送事件载荷：后台 Device Flow 轮询状态变化或登出时广播给前端
#[derive(Serialize, Deserialize, Debug, Clone, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct GitHubAuthChangedEvent {
    /// 状态类型：`"authorized"` | `"pending"` | `"cancelled"` | `"expired"` | `"denied"` | `"error"` | `"logged_out"`
    pub status: String,
    /// 可选提示或错误详情（如授权被拒、验证码已过期、网络超时）
    #[ts(optional = nullable)]
    pub message: Option<String>,
    /// 最新完整认证状态快照
    pub state: GitHubAuthState,
}
