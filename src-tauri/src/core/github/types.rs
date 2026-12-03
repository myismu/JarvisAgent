//! # github/types.rs — GitHub 账号登录与仓库发布跨端契约类型
//!
//! 定义 GitHub 账号公开资料、已验证邮箱项、Device Flow 设备码视图、认证状态快照、
//! 仓库发布结果及实时推送事件载荷。所有跨端结构体派生 `ts_rs::TS`，绝不包含敏感令牌。
//!
//! ## Key Exports
//! - `GitHubEmailItem` / `GitHubAccountProfile`: GitHub 公开账号与邮箱清单
//! - `GitHubDeviceFlowView`: Device Flow（设备流）进行中视图（不含敏感 `device_code`）
//! - `GitHubAuthState`: 前端展示所需的完整登录态快照
//! - `GitHubRepoItem`: GitHub 仓库列表单条摘要（供一键克隆选择）
//! - `GitHubPublishResult`: 一键发布本地仓库到 GitHub 的回执
//! - `GitHubRepoRef`: 从本地 Git 远程地址解析出的所属 GitHub 仓库定位信息
//! - `GitHubPrDraft` / `GitHubPrSummary` / `GitHubPrFile` / `GitHubPrComment` / `GitHubPrDetail`: Pull Request 全流程视图
//! - `AiReviewSeverity` / `AiReviewFinding` / `AiPrReviewResult` / `GitHubInlineReviewComment`: AI 代码审查与行级评论回写结构
//! - `GitHubIssueLabel` / `GitHubIssueSummary` / `GitHubIssueDetail` / `GitHubIssueDraft`: GitHub Issue 列表、详情与 AI 起草结构
//! - `GitHubWorkflowRun` / `GitHubWorkflowJobStep` / `GitHubWorkflowJob` / `GitHubFailedJobLog`: GitHub Actions CI 状态与失败日志
//! - `GitHubReleaseNotesDraft` / `GitHubReleaseResult`: AI 发版日志草稿与 Release 发布回执
//! - `GitHubCloneStatus` / `GitHubClonePhase` / `GitHubCloneTask`: 后台异步 Git 克隆任务实时快照
//! - `GitHubAuthChangedEvent`: Tauri 事件 `github-auth-changed` 载荷

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::core::git::GitRepoSummary;
use crate::core::session::ProjectMeta;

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

/// GitHub 账号下可克隆的单个远程仓库摘要
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct GitHubRepoItem {
    #[ts(type = "number")]
    pub id: u64,
    /// 仓库短名（如 `JarvisAgent`）
    pub name: String,
    /// 仓库全名（如 `myismu/JarvisAgent`）
    pub full_name: String,
    /// 仓库简介
    pub description: String,
    /// 是否为私有仓库
    pub is_private: bool,
    /// 默认分支名（如 `master` / `main`）
    pub default_branch: String,
    /// HTTPS 克隆地址（不含令牌）
    pub clone_url: String,
    /// GitHub 网页主页地址
    pub html_url: String,
    /// 主要编程语言（可选）
    #[ts(optional = nullable)]
    pub language: Option<String>,
    /// 最近推送/更新时间（ISO 8601 字符串）
    pub updated_at: String,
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

/// 从本地 Git 仓库 `origin` 远程地址解析出的 GitHub 仓库定位信息
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct GitHubRepoRef {
    /// 仓库所有者（用户名或组织名，如 `myismu`）
    pub owner: String,
    /// 仓库名称（如 `JarvisAgent`）
    pub repo: String,
    /// 仓库全名（`owner/repo`）
    pub full_name: String,
    /// 检测到的默认主分支名（如 `main` 或 `master`）
    pub default_branch: String,
    /// 原始远程 URL
    pub remote_url: String,
}

/// AI 生成的 Pull Request 标题与描述草稿
#[derive(Serialize, Deserialize, Debug, Clone, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct GitHubPrDraft {
    /// 推荐 PR 标题
    pub title: String,
    /// 推荐 PR 正文描述（Markdown 格式）
    pub body: String,
    /// 实际调用的模型标识
    pub model: String,
}

/// Pull Request 列表项与摘要信息
#[derive(Serialize, Deserialize, Debug, Clone, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct GitHubPrSummary {
    /// PR 编号（如 42）
    #[ts(type = "number")]
    pub number: u64,
    /// PR 标题
    pub title: String,
    /// 状态（`"open"` / `"closed"`）
    pub state: String,
    /// 是否为草稿 PR
    pub draft: bool,
    /// 是否已合并
    pub merged: bool,
    /// 发起者登录名
    pub author_login: String,
    /// 发起者头像 URL
    pub author_avatar: String,
    /// 所属仓库全名（`owner/repo`）
    pub repo_full_name: String,
    /// 源分支名（head）
    pub head_branch: String,
    /// 目标分支名（base）
    pub base_branch: String,
    /// GitHub 网页地址
    pub html_url: String,
    /// 最近更新时间（ISO 8601）
    pub updated_at: String,
    /// 新增行数
    pub additions: u32,
    /// 删除行数
    pub deletions: u32,
    /// 变更文件数
    pub changed_files: u32,
}

/// Pull Request 分页列表响应（供前端无限滚动按批续载）
#[derive(Serialize, Deserialize, Debug, Clone, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct GitHubPrPage {
    pub items: Vec<GitHubPrSummary>,
    /// 当前拉取页码（从 1 开始）
    pub page: u32,
    /// 本次生效的单批上限（1..=100）
    pub per_page: u32,
    /// 是否可能存在后续页（供前端无限滚动触发下一页）
    pub has_more: bool,
}

/// PR 中的单个改动文件及 Unified Diff 补丁
#[derive(Serialize, Deserialize, Debug, Clone, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct GitHubPrFile {
    /// 相对仓库根目录的文件路径
    pub filename: String,
    /// 变更类型（`"added"` / `"modified"` / `"removed"` / `"renamed"` 等）
    pub status: String,
    /// 新增行数
    pub additions: u32,
    /// 删除行数
    pub deletions: u32,
    /// GitHub 返回的单文件 unified diff 补丁片段（二进制或超大文件为空）
    pub patch: String,
}

/// PR 讨论区普通评论或行级代码评审评论
#[derive(Serialize, Deserialize, Debug, Clone, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct GitHubPrComment {
    #[ts(type = "number")]
    pub id: u64,
    pub author_login: String,
    pub author_avatar: String,
    pub body: String,
    pub created_at: String,
    /// 行级评审评论关联的文件路径（普通评论为 None）
    #[ts(optional = nullable)]
    pub path: Option<String>,
    /// 行级评审评论关联的新文件行号（普通评论为 None）
    #[ts(optional = nullable)]
    pub line: Option<u32>,
}

/// 完整 Pull Request 详情（元数据、正文、文件 Diff 清单与评论）
#[derive(Serialize, Deserialize, Debug, Clone, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct GitHubPrDetail {
    pub summary: GitHubPrSummary,
    pub body: String,
    pub files: Vec<GitHubPrFile>,
    pub comments: Vec<GitHubPrComment>,
    pub review_comments: Vec<GitHubPrComment>,
}

/// AI 代码审查问题严重等级
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, TS)]
#[serde(rename_all = "lowercase")]
#[ts(rename_all = "lowercase")]
pub enum AiReviewSeverity {
    /// 严重缺陷（安全漏洞、崩溃、数据损坏、核心逻辑错误）
    Critical,
    /// 潜在风险（边界条件、并发隐患、性能退化、错误处理缺失）
    Warning,
    /// 改进建议（可读性、架构解耦、测试补充）
    Suggestion,
}

/// 单条 AI 代码审查发现项
#[derive(Serialize, Deserialize, Debug, Clone, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct AiReviewFinding {
    pub severity: AiReviewSeverity,
    /// 问题所在文件路径
    pub file: String,
    /// 问题所在新文件行号（可选）
    #[ts(optional = nullable)]
    pub line: Option<u32>,
    /// 简短问题标题
    pub title: String,
    /// 详细原因与风险说明
    pub explanation: String,
    /// 具体修复建议或示例思路
    pub suggested_fix: String,
}

/// AI PR 代码审查整体返回结果
#[derive(Serialize, Deserialize, Debug, Clone, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct AiPrReviewResult {
    /// 整体审查结论概述
    pub summary: String,
    /// 按严重级别排序的问题清单
    pub findings: Vec<AiReviewFinding>,
    /// 本次执行审查的主模型标识
    pub model: String,
}

/// 前端提交 GitHub PR Review 时携带的单条行级评论载荷
#[derive(Serialize, Deserialize, Debug, Clone, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct GitHubInlineReviewComment {
    pub path: String,
    pub line: u32,
    pub body: String,
}

/// GitHub Issue 标签
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct GitHubIssueLabel {
    pub name: String,
    /// 6 位十六进制颜色码（不含 `#`）
    pub color: String,
    /// 标签用途说明（由 GitHub 仓库标签配置返回，可选）
    #[serde(default)]
    #[ts(optional = nullable)]
    pub description: Option<String>,
}

/// GitHub Issue 列表项摘要（已过滤 PR 条目）
#[derive(Serialize, Deserialize, Debug, Clone, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct GitHubIssueSummary {
    #[ts(type = "number")]
    pub number: u64,
    pub title: String,
    pub state: String,
    pub author_login: String,
    pub author_avatar: String,
    pub assignees: Vec<String>,
    pub labels: Vec<GitHubIssueLabel>,
    pub comments_count: u32,
    pub html_url: String,
    pub updated_at: String,
    /// 根据编号与标签自动推荐的规范本地分支名（如 `fix/issue-42`）
    pub suggested_branch: String,
}

/// GitHub Issues 分页列表响应（自动过滤 PR，按原始返回条数判断是否可继续滚动加载）
#[derive(Serialize, Deserialize, Debug, Clone, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct GitHubIssuePage {
    pub items: Vec<GitHubIssueSummary>,
    /// 实际拉取到的末页页码（若某页全为 PR 而自动向前推进，返回推进后的页码）
    pub page: u32,
    /// 本次生效的单批上限（1..=100）
    pub per_page: u32,
    /// 是否可能存在后续页
    pub has_more: bool,
}

/// GitHub Issue 完整详情（含正文与全部讨论评论）
#[derive(Serialize, Deserialize, Debug, Clone, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct GitHubIssueDetail {
    pub summary: GitHubIssueSummary,
    pub body: String,
    pub comments: Vec<GitHubPrComment>,
}

/// AI 根据用户简短想法起草的结构化 GitHub Issue 草稿
#[derive(Serialize, Deserialize, Debug, Clone, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct GitHubIssueDraft {
    pub title: String,
    pub body: String,
    /// AI 推荐的标签列表（小写标准标签名，如 `bug` / `enhancement`）
    pub suggested_labels: Vec<String>,
    /// 本次执行起草的模型标识
    pub model: String,
}

fn default_run_attempt() -> u32 {
    1
}

/// GitHub Actions 流水线单次运行摘要
#[derive(Serialize, Deserialize, Debug, Clone, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct GitHubWorkflowRun {
    #[ts(type = "number")]
    pub id: u64,
    /// 工作流名称（如 `CI`、`Release`）
    pub name: String,
    /// 本次运行的主标题（通常为触发提交标题或工作流运行标题）
    pub display_title: String,
    /// 来源分支或标签名（如 `master`、`v0.13.1`）
    pub head_branch: String,
    /// 触发本次运行的提交完整 SHA（前端通常展示前 7 位短哈希）
    #[serde(default)]
    pub head_sha: String,
    /// 触发事件类型（如 `push`、`pull_request`、`release`、`workflow_dispatch`）
    #[serde(default)]
    pub event: String,
    /// 触发者 GitHub 登录名（如 `myismu`）
    #[serde(default)]
    pub actor_login: String,
    /// 触发者头像 URL（可选）
    #[serde(default)]
    pub actor_avatar: String,
    /// 运行态：`"queued"` / `"in_progress"` / `"waiting"` / `"requested"` / `"pending"` / `"completed"` 等
    pub status: String,
    /// 完成结论：`"success"` / `"failure"` / `"cancelled"` / `"timed_out"` / `"skipped"` / `"action_required"` 等
    #[ts(optional = nullable)]
    pub conclusion: Option<String>,
    pub html_url: String,
    /// 运行创建时间（ISO 8601）
    pub created_at: String,
    /// 本次尝试实际开始执行的时间（ISO 8601，尚未开始执行时为 None）
    #[serde(default)]
    #[ts(optional = nullable)]
    pub run_started_at: Option<String>,
    /// 最近状态更新时间（已完成运行即为结束时间，ISO 8601）
    pub updated_at: String,
    #[ts(type = "number")]
    pub run_number: u64,
    /// 当前运行的尝试次数（首次为 1，重试后递增）
    #[serde(default = "default_run_attempt")]
    pub run_attempt: u32,
}

/// GitHub Actions 单个作业内的步骤状态与起止时间
#[derive(Serialize, Deserialize, Debug, Clone, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct GitHubWorkflowJobStep {
    pub name: String,
    pub status: String,
    #[ts(optional = nullable)]
    pub conclusion: Option<String>,
    pub number: u32,
    /// 步骤开始时间（ISO 8601，未开始时为 None）
    #[serde(default)]
    #[ts(optional = nullable)]
    pub started_at: Option<String>,
    /// 步骤结束时间（ISO 8601，未结束时为 None）
    #[serde(default)]
    #[ts(optional = nullable)]
    pub completed_at: Option<String>,
}

/// GitHub Actions 单个作业详情（含运行器标签、起止时间与步骤列表）
#[derive(Serialize, Deserialize, Debug, Clone, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct GitHubWorkflowJob {
    #[ts(type = "number")]
    pub id: u64,
    pub name: String,
    pub status: String,
    #[ts(optional = nullable)]
    pub conclusion: Option<String>,
    pub html_url: String,
    /// 作业开始时间（ISO 8601，排队中可能为 None）
    #[serde(default)]
    #[ts(optional = nullable)]
    pub started_at: Option<String>,
    /// 作业结束时间（ISO 8601，执行中为 None）
    #[serde(default)]
    #[ts(optional = nullable)]
    pub completed_at: Option<String>,
    /// 运行器环境标签（例如 `["ubuntu-latest"]`、`["windows-latest"]`）
    #[serde(default)]
    pub labels: Vec<String>,
    pub steps: Vec<GitHubWorkflowJobStep>,
}

/// 定位到的失败 Actions 作业尾部关键日志（供一键交给 Jarvis 排错）
#[derive(Serialize, Deserialize, Debug, Clone, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct GitHubFailedJobLog {
    #[ts(type = "number")]
    pub run_id: u64,
    #[ts(type = "number")]
    pub job_id: u64,
    pub job_name: String,
    pub failed_steps: Vec<String>,
    pub log_excerpt: String,
    pub html_url: String,
}

/// 指定 GitHub Actions 作业的原始文本日志（供前端原位终端查看与按步骤检索）
#[derive(Serialize, Deserialize, Debug, Clone, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct GitHubJobLog {
    #[ts(type = "number")]
    pub job_id: u64,
    /// 原始日志文本（已统一 `\n` 换行；超出字节上限时保留末尾并标记 truncated）
    pub content: String,
    /// 是否因日志体积超出上限而仅保留末尾片段
    pub truncated: bool,
    /// 原始日志总字节数（便于界面提示完整规模）
    #[ts(type = "number")]
    pub total_bytes: u64,
}

/// AI 基于两个 Tag 之间提交历史起草的 Release 发版日志
#[derive(Serialize, Deserialize, Debug, Clone, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct GitHubReleaseNotesDraft {
    pub title: String,
    pub body: String,
    #[ts(optional = nullable)]
    pub previous_tag: Option<String>,
    pub model: String,
}

/// GitHub Release 发布成功回执
#[derive(Serialize, Deserialize, Debug, Clone, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct GitHubReleaseResult {
    #[ts(type = "number")]
    pub id: u64,
    pub tag_name: String,
    pub name: String,
    pub html_url: String,
    pub draft: bool,
    pub prerelease: bool,
}

/// 后台 Git 仓库克隆任务生命周期状态
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(rename_all = "snake_case")]
pub enum GitHubCloneStatus {
    /// 正在执行克隆
    Running,
    /// 已收到取消指令，正在终止进程树并清理残留目录
    Cancelling,
    /// 克隆完成并已自动注册为项目
    Completed,
    /// 克隆失败（已自动清理半成品目录）
    Failed,
    /// 已被用户主动取消（已自动清理半成品目录）
    Cancelled,
}

/// `git clone --progress` 标准执行阶段
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(rename_all = "snake_case")]
pub enum GitHubClonePhase {
    /// 初始化连接远程仓库
    Preparing,
    /// 统计对象（Enumerating / Counting objects）
    Counting,
    /// 远端压缩对象（Compressing objects）
    Compressing,
    /// 接收对象数据流（Receiving objects）
    Receiving,
    /// 解析增量（Resolving deltas）
    Resolving,
    /// 检出工作区文件（Updating / Checking out files）
    Updating,
    /// 克隆完毕，正在将本地目录注册为项目
    Registering,
    /// 全部完成
    Done,
}

/// 后台 Git 克隆任务实时快照（命令返回值与 `github-clone-progress` 推送事件共享同一契约）
#[derive(Serialize, Deserialize, Debug, Clone, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct GitHubCloneTask {
    /// 任务唯一标识
    pub task_id: String,
    /// 仓库/目标目录显示名（如 `Codewhale`）
    pub repo_name: String,
    /// 远程仓库地址（绝不携带访问令牌）
    pub clone_url: String,
    /// 克隆目标目录完整路径
    pub target_dir: String,
    /// 是否启用了浅克隆（`--depth=1`）
    pub shallow: bool,
    /// 当前任务状态
    pub status: GitHubCloneStatus,
    /// 当前克隆阶段
    pub phase: GitHubClonePhase,
    /// 当前阶段百分比（0..=100），无法确定百分比的阶段为 null
    #[ts(optional = nullable)]
    pub percent: Option<u8>,
    /// 已接收体积文本（如 `42.30 MiB`）
    #[ts(optional = nullable)]
    pub transferred: Option<String>,
    /// 实时下载速率文本（如 `8.15 MiB/s`）
    #[ts(optional = nullable)]
    pub speed: Option<String>,
    /// 最近一行可读进度摘要
    #[ts(optional = nullable)]
    pub detail: Option<String>,
    /// 失败时的错误原因
    #[ts(optional = nullable)]
    pub error: Option<String>,
    /// 克隆成功并入库后的项目元数据
    #[ts(optional = nullable)]
    pub project: Option<ProjectMeta>,
    /// 任务启动时间戳（Unix 毫秒，统一由后端生成）
    #[ts(type = "number")]
    pub started_at: i64,
    /// 最近一次状态更新时间戳（Unix 毫秒）
    #[ts(type = "number")]
    pub updated_at: i64,
}
