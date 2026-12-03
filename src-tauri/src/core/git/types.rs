//! # git/types.rs — Git 可视化模块跨端数据类型定义
//!
//! 定义工作区摘要、文件变更、Diff 视图、分支/标签树、提交历史与操作回执等结构体。
//! 全部派生 `ts_rs::TS`，与前端 `src/types/generated/contracts.ts` 保持强类型同步。
//!
//! ## Key Exports
//! - `GitRepoSummary` / `GitFileChange` / `GitStatusResponse`: 标题栏与变更页数据结构
//! - `GitDiffResponse` / `GitImageDiff` / `GitImageVersion`: 单文件 unified diff、增删行统计与图片可视化对比载荷
//! - `GitBranchItem` / `GitRefsResponse`: 分支与标签列表数据结构
//! - `GitLogCommit` / `GitLogResponse` / `GitCommitFile` / `GitCommitDetail`: 历史图与提交详情
//! - `GitIdentity` / `GitIdentityScope`: Git 提交者身份配置与作用域
//! - `GitMergeStatus` / `GitMergeResult`: 分支合并结果与冲突文件明细
//! - `GitStashItem` / `GitStashDetail`: 工作区储藏（Stash）摘要与文件详情
//! - `GitCommitMessageDraft`: AI 生成的提交信息草稿
//! - `GitOpResult`: 写操作（提交/切分支/推送等）统一返回体

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// 仓库级轻量摘要（供标题栏 Git 徽标与各操作后状态刷新复用）
#[derive(Serialize, Deserialize, Debug, Clone, Default, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct GitRepoSummary {
    /// 目标目录是否处于有效 Git 仓库内
    pub is_repo: bool,
    /// Git 仓库根目录（非仓库时为空字符串）
    pub repo_root: String,
    /// 当前分支名（游离 HEAD 时显示短哈希）
    pub branch: String,
    /// 是否处于游离 HEAD（detached HEAD）状态
    pub detached: bool,
    /// 当前分支是否处于未诞生状态（空仓库尚未完成首次提交，或孤儿分支尚无提交）
    pub is_unborn: bool,
    /// 关联的远程上游分支名（如 `origin/master`，无上游时为 None）
    #[ts(optional = nullable)]
    pub upstream: Option<String>,
    /// 当前仓库是否已配置至少一个远程仓库（用于判断是否展示「发布到 GitHub」入口）
    pub has_remote: bool,
    /// 主远程仓库 URL（优先 `origin`，否则首个远程；无远程时为 None）
    #[ts(optional = nullable)]
    pub remote_url: Option<String>,
    /// 本地领先上游提交数
    pub ahead: u32,
    /// 本地落后上游提交数
    pub behind: u32,
    /// 已暂存（staged）文件数
    pub staged_count: u32,
    /// 工作区未暂存修改（unstaged）文件数
    pub unstaged_count: u32,
    /// 未跟踪（untracked）新文件数
    pub untracked_count: u32,
    /// 存在合并冲突的文件数
    pub conflict_count: u32,
    /// 未提交文件总数（去重后的条目数）
    pub total_changes: u32,
}

/// 工作区单条文件变更记录
#[derive(Serialize, Deserialize, Debug, Clone, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct GitFileChange {
    /// 相对仓库根目录的文件路径（统一正斜杠）
    pub path: String,
    /// 重命名/复制时的原路径
    #[ts(optional = nullable)]
    pub orig_path: Option<String>,
    /// 规范化状态码："M" | "A" | "D" | "R" | "C" | "U" | "?"
    pub status: String,
    /// 暂存区状态码（如 "M"/"A"/"D"/"R"，无暂存改动时为 None）
    #[ts(optional = nullable)]
    pub staged_status: Option<String>,
    /// 工作区状态码（如 "M"/"D"/"?"，无工作区改动时为 None）
    #[ts(optional = nullable)]
    pub unstaged_status: Option<String>,
    /// 是否在暂存区有改动
    pub staged: bool,
    /// 是否在工作区有未暂存改动
    pub unstaged: bool,
    /// 是否为未跟踪新文件
    pub untracked: bool,
    /// 是否处于合并冲突状态
    pub conflicted: bool,
}

/// 变更页分页快照（仓库摘要 + 当前批次文件变更明细 + 截断/续载元信息）
#[derive(Serialize, Deserialize, Debug, Clone, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct GitStatusResponse {
    pub summary: GitRepoSummary,
    pub files: Vec<GitFileChange>,
    /// 命中当前筛选条件（无筛选时即全部未提交变更）的文件总数
    pub total_matched: u32,
    /// 是否还有后续未加载条目（供前端无限滚动自动续载）
    pub has_more: bool,
}

/// 单侧图片版本数据（修改前或修改后）
/// 类比 Java 的不可变 DTO，封装图片的内联 Base64 Data URL、MIME 类型与字节大小。
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct GitImageVersion {
    /// 浏览器可直接渲染的内联 Data URL（`data:<mime>;base64,...`）；当 `too_large` 为 true 时为空字符串
    pub data_url: String,
    /// 图片 MIME 类型（如 `image/png`、`image/jpeg`、`image/svg+xml`）
    pub mime_type: String,
    /// 原始文件字节数（即便因超限跳过编码也会返回真实大小，便于前端展示）
    #[ts(type = "number")]
    pub byte_size: u64,
    /// 是否因单图体积超过安全上限（10 MB）而跳过内容编码
    pub too_large: bool,
}

/// 图片与 SVG 可视化对比载荷（供前端渲染并排 / 卷帘 / 洋葱皮叠加对比与灯箱放大）
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct GitImageDiff {
    /// 修改前的图片版本（新增或未跟踪文件时为 None）
    #[ts(optional = nullable)]
    pub old_image: Option<GitImageVersion>,
    /// 修改后的图片版本（已删除文件时为 None）
    #[ts(optional = nullable)]
    pub new_image: Option<GitImageVersion>,
    /// 是否为 SVG 矢量图（前端据此保留文本 Diff，并在顶栏提供「代码 / 预览」切换）
    pub is_svg: bool,
}

/// 单文件 Unified Diff 响应
#[derive(Serialize, Deserialize, Debug, Clone, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct GitDiffResponse {
    pub path: String,
    /// 原始 unified diff 文本
    pub diff: String,
    /// 新增行数
    pub additions: u32,
    /// 删除行数
    pub deletions: u32,
    /// 是否为二进制文件
    pub is_binary: bool,
    /// 是否因体积过大被截断保护
    pub truncated: bool,
    /// 图片与 SVG 可视化对比载荷（普通代码与非图片二进制文件为 None，序列化时自动省略）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub image_diff: Option<GitImageDiff>,
}

/// 单个分支或标签条目
#[derive(Serialize, Deserialize, Debug, Clone, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct GitBranchItem {
    /// 分支或标签名（如 `master`、`origin/master`、`v0.7.1`）
    pub name: String,
    /// 是否为当前检出分支
    pub is_current: bool,
    /// 是否为远程跟踪分支
    pub is_remote: bool,
    /// 是否为尚未产生首次提交的未诞生初始分支（unborn branch）
    pub is_unborn: bool,
    /// 绑定的上游分支名（仅本地分支有效）
    #[ts(optional = nullable)]
    pub upstream: Option<String>,
    /// 领先上游提交数
    pub ahead: u32,
    /// 落后上游提交数
    pub behind: u32,
    /// 指向提交的短哈希
    pub commit_hash: String,
    /// 指向提交的标题摘要
    pub subject: String,
}

/// 仓库引用总览（本地分支全量返回，远程分支与标签按上限保护并附带真实总数）
#[derive(Serialize, Deserialize, Debug, Clone, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct GitRefsResponse {
    pub local_branches: Vec<GitBranchItem>,
    pub remote_branches: Vec<GitBranchItem>,
    pub tags: Vec<GitBranchItem>,
    /// 仓库中远程跟踪分支的真实总数（用于大型开源项目截断提示）
    pub remote_branches_total: u32,
    /// 仓库中标签的真实总数（用于大型开源项目截断提示）
    pub tags_total: u32,
}

/// 提交历史中的单条提交节点（含父哈希列表用于前端绘制 SVG 分支拓扑）
#[derive(Serialize, Deserialize, Debug, Clone, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct GitLogCommit {
    /// 完整 40 位提交哈希
    pub hash: String,
    /// 7 位短哈希
    pub short_hash: String,
    /// 父提交完整哈希列表（0 个=根提交，1 个=普通提交，2+ 个=合并提交）
    pub parents: Vec<String>,
    /// 作者名称
    pub author_name: String,
    /// 提交时间戳（Unix 秒，转 number 兼容前端 Date）
    #[ts(type = "number")]
    pub author_time: i64,
    /// 提交标题（首行）
    pub subject: String,
    /// 提交正文（除首行外的详细说明）
    pub body: String,
    /// 附着在该提交上的引用标签列表（如 `HEAD -> master`、`origin/master`、`tag: v0.7.1`）
    pub refs: Vec<String>,
    /// 是否为当前 HEAD 指向的提交
    pub is_head: bool,
}

/// 分页提交历史响应
#[derive(Serialize, Deserialize, Debug, Clone, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct GitLogResponse {
    pub commits: Vec<GitLogCommit>,
    pub has_more: bool,
}

/// 某次提交中单个变更文件摘要
#[derive(Serialize, Deserialize, Debug, Clone, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct GitCommitFile {
    pub path: String,
    #[ts(optional = nullable)]
    pub orig_path: Option<String>,
    /// 状态码："M" | "A" | "D" | "R" | "C"
    pub status: String,
    pub additions: u32,
    pub deletions: u32,
}

/// 单次提交完整详情（元信息 + 受上限保护的改动文件列表）
#[derive(Serialize, Deserialize, Debug, Clone, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct GitCommitDetail {
    pub commit: GitLogCommit,
    pub files: Vec<GitCommitFile>,
    /// 该次提交实际涉及的改动文件总数
    pub total_files: u32,
    /// 是否因单次大提交文件数超过上限而做了截断保护
    pub files_truncated: bool,
}

/// Git 提交者身份写入作用域（全局默认或仅当前仓库）
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub enum GitIdentityScope {
    /// 写入用户全局配置（`git config --global`，对本机所有仓库生效）
    Global,
    /// 写入当前仓库配置（`git config --local`，仅当前项目生效）
    Local,
}

/// 当前仓库生效的 Git 提交者身份快照（`user.name` 与 `user.email`）
#[derive(Serialize, Deserialize, Debug, Clone, Default, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct GitIdentity {
    /// 当前生效的提交者姓名（未配置为空字符串）
    pub name: String,
    /// 当前生效的提交者邮箱（未配置为空字符串）
    pub email: String,
    /// `user.name` 的配置来源作用域（`"local"` / `"global"` / `"system"`，未配置时为 None）
    #[ts(optional = nullable)]
    pub name_scope: Option<String>,
    /// `user.email` 的配置来源作用域（`"local"` / `"global"` / `"system"`，未配置时为 None）
    #[ts(optional = nullable)]
    pub email_scope: Option<String>,
    /// 姓名与邮箱是否均已完整配置（仅两者都非空时为 true）
    pub configured: bool,
}

/// Git 写操作统一回执（附带刷新后的最新仓库摘要）
#[derive(Serialize, Deserialize, Debug, Clone, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct GitOpResult {
    pub message: String,
    pub summary: GitRepoSummary,
}

/// 分支合并执行结果状态
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub enum GitMergeStatus {
    /// 已成功合并（含快进合并与三路合并）
    Merged,
    /// 当前分支已包含目标分支全部提交，无需合并
    UpToDate,
    /// 合并产生冲突，需解决冲突或放弃合并
    Conflicted,
}

/// 分支合并结果回执（含冲突文件清单与最新仓库摘要）
#[derive(Serialize, Deserialize, Debug, Clone, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct GitMergeResult {
    pub status: GitMergeStatus,
    pub message: String,
    pub conflicted_files: Vec<String>,
    pub summary: GitRepoSummary,
}

/// 单条工作区储藏（`git stash`）条目
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct GitStashItem {
    /// 储藏索引号（对应 `stash@{index}`）
    pub index: u32,
    /// 完整引用名（如 `stash@{0}`）
    pub ref_name: String,
    /// 创建该储藏时所在的分支名
    pub branch: String,
    /// 储藏说明摘要
    pub message: String,
    /// 创建时间戳（Unix 秒）
    #[ts(type = "number")]
    pub timestamp: i64,
    /// 储藏中包含的改动文件总数（含 `-u` 未跟踪新文件）
    pub file_count: u32,
    /// 储藏内总新增行数
    pub additions: u32,
    /// 储藏内总删除行数
    pub deletions: u32,
    /// 前若干个代表性改动文件路径（用于列表卡片快速辨认）
    pub sample_files: Vec<String>,
}

/// 单条工作区储藏完整详情（元数据 + 全部改动文件清单，含 `-u` 未跟踪新文件）
#[derive(Serialize, Deserialize, Debug, Clone, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct GitStashDetail {
    pub stash: GitStashItem,
    pub files: Vec<GitCommitFile>,
}

/// AI 生成的 Git 提交信息草稿
#[derive(Serialize, Deserialize, Debug, Clone, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct GitCommitMessageDraft {
    /// 生成的规范提交信息全文
    pub message: String,
    /// 本次实际调用的模型标识
    pub model: String,
    /// 是否仅基于暂存区变更生成（false 表示基于工作区全部未提交改动）
    pub staged_only: bool,
}
