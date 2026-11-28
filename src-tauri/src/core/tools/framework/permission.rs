//! # permission.rs — 权限管理模块
//!
//! 路径安全检查、沙箱边界校验、用户权限确认（通过 oneshot channel 阻塞等待前端决策）。
//!
//! ## 关键导出
//! - `is_path_safe()`: 检查路径是否包含 `..` 遍历
//! - `is_within_workspace()`: 检查路径是否在沙箱工作目录内
//! - `ensure_path_permission()`: 写操作路径权限检查（安全 + 沙箱边界硬拦截）
//! - `ensure_read_path_permission()`: 读操作路径安全检查（拦 `..` 遍历，跨目录读取由外层策略层审批）
//! - `request_permission()`: 向前端发送权限确认请求，**无限期等待**用户决策
//! - `PermissionDecision`: 结构化决策结果（允许/会话级允许/明确拒绝/未取得结论）
//!
//! ## 约束
//! - 沙箱会话强制执行路径边界检查
//! - 非沙箱会话不做额外拦截，允许访问最大范围
//! - `AllowSession` 决策会被缓存，后续请求自动放行
//! - **没有超时**：权限等待只被三件事打断——用户给出决策、本轮被取消、权限通道被关闭。
//!   绝不允许"等太久就默认拒绝然后继续跑"：那等于系统替用户做了决定，
//!   模型还会拿着假的"拒绝"继续推理甚至换个写法重试。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use tauri::{Emitter, Manager};
use tokio::sync::oneshot;

use crate::core::runtime::{SessionContext, SessionManager};

/// 权限请求来源：让前端能把"工具调用确认"和"循环续跑确认"区分开
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionKind {
    /// 工具调用的权限确认（如高风险 Shell 命令）
    Tool,
    /// Agent 循环达到上限后的续跑确认
    LoopContinuation,
    /// 方案审批通道（由 ProposePlan 占位，实际决议走产品层状态机）
    PlanApproval,
}

impl PermissionKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            PermissionKind::Tool => "tool",
            PermissionKind::LoopContinuation => "loop_continuation",
            PermissionKind::PlanApproval => "plan_approval",
        }
    }

    /// 是否允许"本次会话始终允许"（只有工具确认才该有会话级授权语义）
    pub fn allows_session_wide_approval(&self) -> bool {
        matches!(self, PermissionKind::Tool)
    }
}

/// 权限决策结果。
///
/// 关键设计：**"用户拒绝"和"没等到结论"必须是两个不同的东西**。
/// 早期实现把两者都折叠成字符串 `"reject"`，于是 30 秒无人应答时系统替用户拒绝，
/// 模型拿着假的拒绝继续跑，前端卡片还挂着 —— 用户点"允许"已经无效。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionDecision {
    /// 用户允许这一次操作（可附带一句给模型的审批附言）
    Allow { feedback: Option<String> },
    /// 用户授权本会话后续同类操作（会话级放行，可附带一句给模型的审批附言）
    AllowSession { feedback: Option<String> },
    /// 用户明确拒绝，可带一句话说明/替代方案（会回灌给模型）
    Reject { feedback: Option<String> },
    /// 没有拿到用户结论：本轮被取消、权限通道被关闭等。**不等于拒绝**
    Interrupted { reason: String },
}

impl PermissionDecision {
    /// 无附言的“允许一次”快捷构造
    pub fn allow() -> Self {
        PermissionDecision::Allow { feedback: None }
    }

    /// 是否放行本次操作
    pub fn is_allowed(&self) -> bool {
        matches!(
            self,
            PermissionDecision::Allow { .. } | PermissionDecision::AllowSession { .. }
        )
    }

    /// 是否为用户明确拒绝
    pub fn is_rejected(&self) -> bool {
        matches!(self, PermissionDecision::Reject { .. })
    }

    /// 回灌给模型的说明文本（允许类若带用户附言则返回附言，否则为空）
    pub fn model_note(&self) -> String {
        match self {
            PermissionDecision::Allow { feedback }
            | PermissionDecision::AllowSession { feedback } => feedback
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .unwrap_or_default(),
            PermissionDecision::Reject { feedback } => {
                let head = "用户明确拒绝了这次操作。";
                let tail = "不要用等价写法重试（换参数、换命令别名、换等价工具都算重试）：\
                            改用不触犯该限制的方案，或向用户说明受阻点并询问下一步。";
                match feedback {
                    Some(text) if !text.trim().is_empty() => {
                        format!("{}\n用户说明：{}\n{}", head, text.trim(), tail)
                    }
                    _ => format!("{}\n{}", head, tail),
                }
            }
            PermissionDecision::Interrupted { reason } => format!(
                "权限确认未完成（{}），本次操作已跳过。这**不是**用户拒绝，\
                 但也不要重复发起同一请求，先向用户说明当前情况。",
                reason
            ),
        }
    }

    /// 审计/调试用的短标签
    pub fn status_label(&self) -> &'static str {
        match self {
            PermissionDecision::Allow { .. } => "allow",
            PermissionDecision::AllowSession { .. } => "allow_session",
            PermissionDecision::Reject { .. } => "reject",
            PermissionDecision::Interrupted { .. } => "interrupted",
        }
    }
}

/// `..` 只有作为**独立路径段**才算目录遍历。
///
/// 反例：`v1..v2.md`、`my..file.txt` 这类文件名里的连续点不是遍历；命令里的
/// `30..42` 也不是。以前用 `contains("..")` 一刀切，把这两类合法输入全拒了。
///
/// 本函数是**唯一口径**：文件工具闸门（`is_path_safe`）与命令路径检查
/// （`shell_tools::check_command_paths`）都调它，避免两处判定漂移。
pub fn has_parent_dir_segment(path: &str) -> bool {
    path.replace('\\', "/").split('/').any(|seg| seg == "..")
}

pub fn is_path_safe(path_str: &str) -> bool {
    !has_parent_dir_segment(path_str)
}

fn normalize_path(path: &Path) -> PathBuf {
    // 剥掉 Windows 长路径前缀 \\?\，否则组件序列不匹配
    let path_str = path.to_string_lossy();
    let path = if let Some(stripped) = path_str.strip_prefix(r"\\?\") {
        Path::new(stripped)
    } else {
        path
    };
    let mut components = Vec::new();
    for comp in path.components() {
        match comp {
            std::path::Component::ParentDir => {
                components.pop();
            }
            std::path::Component::CurDir => {}
            other => components.push(other),
        }
    }
    components.iter().collect()
}

/// 检查路径是否在工作目录沙箱内（解析 `.` 和 `..` 后比较前缀）
/// 统一规范化文件/搜索工具入参路径：
/// 1. 剥离 Windows 扩展长度路径前缀 `\\?\`；
/// 2. 在 Windows 平台上，将 Git Bash / MSYS2 盘符挂载路径（如 `/c/Users/...`、`/e/demo`）
///    转换为 Windows 原生绝对路径（`C:\Users\...`、`E:\demo`），确保权限校验与 `std::fs`
///    执行层看到完全一致的物理路径。
pub fn normalize_tool_path(raw: &str) -> String {
    let stripped = raw.strip_prefix("\\\\?\\").unwrap_or(raw);
    #[cfg(windows)]
    {
        if let Some(converted) = convert_msys_drive_path(stripped) {
            return converted;
        }
    }
    stripped.to_string()
}

/// 将 MSYS2/Git Bash 盘符路径（`/c/...` 或 `/c`）转为 Windows 盘符路径（`C:\...`）。
/// 仅匹配 `/<单个英文字母>` 后紧跟 `/` 或字符串结尾的形态，不误伤 `//server/share` 或 `/usr/bin`。
#[cfg(any(windows, test))]
fn convert_msys_drive_path(path: &str) -> Option<String> {
    let bytes = path.as_bytes();
    if bytes.len() >= 2 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() {
        let drive = (bytes[1] as char).to_ascii_uppercase();
        if bytes.len() == 2 {
            return Some(format!("{}:\\", drive));
        }
        if bytes[2] == b'/' {
            let rest = path[3..].replace('/', "\\");
            return Some(format!("{}:\\{}", drive, rest));
        }
    }
    None
}

pub fn is_within_workspace(path_str: &str, workspace_dir: Option<&Path>) -> bool {
    let normalized_input = normalize_tool_path(path_str);
    if !is_path_safe(&normalized_input) {
        return false;
    }
    // 无沙箱限制时直接放行
    let ws = match workspace_dir {
        Some(d) => d,
        None => return true,
    };
    let path = Path::new(&normalized_input);
    // 相对路径基于沙箱目录解析（而非进程 CWD）
    let resolved = if path.is_absolute() {
        normalize_path(path)
    } else {
        normalize_path(&ws.join(path))
    };
    let ws_normalized = normalize_path(ws);
    resolved.starts_with(&ws_normalized)
}

/// 读操作路径安全校验：拦截 `..` 路径遍历，但不再因为路径在项目外而硬拒绝。
///
/// 跨目录读取的审批与持久化放行由外层 `policy_guard::enforce` 统一负责：
/// - 完全批准档自动放行；
/// - 请求审批 / 帮我批准档弹窗确认，并支持「本项目允许」持久化到 `data/permissions/`。
pub fn ensure_read_path_permission(path_str: &str) -> Result<(), String> {
    if !is_path_safe(path_str) {
        return Err("路径不安全：包含 '..' 遍历".to_string());
    }
    Ok(())
}

/// 写操作路径权限校验：安全检查（禁 `..` 遍历）+ 沙箱边界硬拦截。
pub async fn ensure_path_permission(
    _app: &tauri::AppHandle,
    path_str: &str,
    _action: &str,
    workspace_dir: Option<&Path>,
) -> Result<(), String> {
    if !is_path_safe(path_str) {
        return Err("路径不安全：包含 '..' 遍历".to_string());
    }

    // 如果指定了工作目录（即沙箱会话：会话挂了项目），写操作强制锁死在项目目录内
    if let Some(ws) = workspace_dir {
        if !is_within_workspace(path_str, Some(ws)) {
            return Err(format!(
                "沙箱写边界：路径 '{}' 不在会话绑定的项目目录 '{}' 内，禁止写入或修改。\
                 项目会话仅允许只读访问外部路径；如需修改其他目录，请新建不挂项目的会话（非沙箱会话）。",
                path_str,
                ws.display()
            ));
        }
    }

    // 非沙箱会话（workspace_dir 为 None）下，此处不做额外拦截，允许访问最大范围。
    Ok(())
}

/// 向前端发送权限确认请求，通过 oneshot channel **无限期**等待用户决策。
///
/// 返回结构化的 [`PermissionDecision`]，调用方必须区分三种情况：
/// - `is_allowed()` → 放行执行
/// - `Reject` → 本次操作不执行，把 `model_note()` 回灌给模型（loop 继续，让模型换方案）
/// - `Interrupted` → 没拿到用户结论（例如用户点了停止），也不执行，但不能当成"用户拒绝"
///
/// `allowance` 是这次请求对应的"会话级允许"范围键列表 `(操作类别, 范围)`；空列表表示
/// 这次操作不支持会话级允许（例如"循环续跑确认"，照抄这套语义会顺带放行其它工具调用）。
/// 链式命令会有多把键（一段一把），**全部**被允许才算这条请求被覆盖。
///
/// 由于取消了超时，必须保证"等待这件事本身不会被无声丢弃"：
/// 如果调用方的 future 被取消/被打断（例如子代理任务撞上调度器 5 分钟超时被 drop），
/// 这里挂的 [`PendingPermissionGuard`] 会负责把等待条目清掉并通知前端撤卡，
/// 否则界面上会留下一张点了也没反应的僵尸卡片。
pub async fn request_permission(
    app: &tauri::AppHandle,
    session_id: &str,
    message: &str,
    kind: PermissionKind,
    allowance: Vec<(String, String)>,
) -> PermissionDecision {
    request_permission_with_origin(app, session_id, message, kind, allowance, None, None).await
}

/// 带"发起来源"的权限请求：工具确认应传 `(工具名, 原始入参)`，切权限档位时的
/// 挂起卡清扫（`policy_guard::sweep_pending_on_mode_change`）据此按新档位重放判定，
/// 自动消化"新档位下根本不用问"的卡；循环续跑确认、方案审批没有档位语义，传 `None`。
///
/// `warning` 是命中"危险命令警示"时的警示文案：随事件与 `get_permission_state`
/// 透传给前端，供卡片把风险行渲染成弱警示样式（琥珀小字）。不参与任何判定。
pub async fn request_permission_with_origin(
    app: &tauri::AppHandle,
    session_id: &str,
    message: &str,
    kind: PermissionKind,
    allowance: Vec<(String, String)>,
    origin: Option<(&str, &serde_json::Value)>,
    warning: Option<&str>,
) -> PermissionDecision {
    let session_manager = app.state::<SessionManager>();
    let ctx = session_manager.get_or_create(session_id).await;

    // 已经被"本会话都允许"覆盖 → 不问用户，直接放行。
    // 这道前置检查还堵住了另一个窗口：调用方刚判定"未命中允许列表"、用户随后就点了
    // "本次会话都允许"，此时再插一张卡进去就是一张永远等不到点击的僵尸卡片。
    // 链式命令多把键：全部被允许才放行（只有一部分被覆盖仍要问）。
    if !allowance.is_empty() && ctx.allowance_covers_all(&allowance).await {
        return PermissionDecision::allow();
    }

    // 生成唯一请求 ID，创建 oneshot channel 等待前端回调
    static REQ_ID: AtomicUsize = AtomicUsize::new(1);
    let id = REQ_ID.fetch_add(1, Ordering::SeqCst).to_string();

    let (tx, rx) = oneshot::channel();
    // 插入前清理"等待方已经不在了"的历史条目
    {
        let mut perms = ctx.pending_permissions.lock().await;
        let now = std::time::Instant::now();
        // 只清理 responder 已被丢弃的历史条目；不再按时间淘汰 pending 请求，
        // 等待多久不由系统替用户决定
        perms.retain(|_, entry| {
            now.duration_since(entry.created_at).as_secs() < 300 && !entry.responder.is_closed()
        });
        perms.insert(
            id.clone(),
            crate::core::runtime::PendingPermission {
                created_at: std::time::Instant::now(),
                message: message.to_string(),
                kind,
                allowance: allowance.clone(),
                origin: origin.map(|(tool, input)| (tool.to_string(), input.clone())),
                warning: warning.map(|w| w.to_string()),
                responder: tx,
            },
        );
    }

    // 兜底清理器：future 被 drop（取消/超时打断）时也能撤掉等待条目与界面卡片
    let _guard = PendingPermissionGuard {
        ctx: ctx.clone(),
        app: app.clone(),
        session_id: session_id.to_string(),
        id: id.clone(),
    };

    // 等待区间：从"卡片即将推给前端"这一刻开始计时，直到拿到结论/被打断。
    //
    // 放在 emit **之前**是刻意的：emit 之后用户可能已经看到卡片并立刻点击，
    // 起点晚于 emit 会漏计这一小段（虽小但白送不用）。
    // 提前返回的"本会话都允许"分支已在上面直接 return，不会开区间。
    let mut wait_guard = WaitIntervalGuard::new(ctx.clone());

    let _ = app.emit(
        "permission-request",
        crate::infra::types::events::PermissionRequestEvent {
            id: id.clone(),
            message: message.to_string(),
            session_id: session_id.to_string(),
            kind: kind.as_str().to_string(),
            // 只有"工具确认"且这条操作**真的有范围键**时，会话级允许才有个明确的含义；
            // 否则按钮点了等于没点（旧实现里这是个会骗人的按钮）
            allow_session: kind.allows_session_wide_approval() && !allowance.is_empty(),
            // 危险警示文案（无则 null）：会话流卡片据此把风险行渲染成弱警示样式
            warning: warning.map(|w| w.to_string()),
        },
    );

    // 无限期等待：只有"用户给出决策""本轮取消""权限通道关闭"能结束等待。
    // 这里刻意不设 tokio::time::timeout —— 超时不是用户的决定，系统不能替用户拒绝。
    let cancel = ctx.current_cancel_token();
    let decision = match cancel {
        Some(token) => tokio::select! {
            result = rx => result.unwrap_or_else(|_| PermissionDecision::Interrupted {
                reason: "权限通道已关闭".to_string(),
            }),
            _ = token.cancelled() => PermissionDecision::Interrupted {
                reason: "本轮执行已被取消".to_string(),
            },
        },
        None => rx
            .await
            .unwrap_or_else(|_| PermissionDecision::Interrupted {
                reason: "权限通道已关闭".to_string(),
            }),
    };

    // 正常路径：显式关闭等待区间（把"人类确认耗时"记进会话，收尾时取并集写 wait_ms）。
    // 异常路径（future 被 drop）由 WaitIntervalGuard::drop 兜底。
    wait_guard.finish();

    // 正常路径下 resolve_permission 已经取走条目并广播了 permission-resolved；
    // 只有取消/通道关闭这类异常路径还留着条目，这里负责清理并通知前端撤卡，
    // 否则界面上会残留一张点不动的权限卡。
    {
        let removed = ctx.pending_permissions.lock().await.remove(&id);
        if removed.is_some() {
            let _ = app.emit(
                "permission-resolved",
                crate::infra::types::events::PermissionResolvedEvent {
                    id: id.clone(),
                    session_id: session_id.to_string(),
                    decision: decision.status_label().to_string(),
                    decision_text: decision.model_note(),
                },
            );
        }
    }

    decision
}

/// 等待条目的生命周期守卫。
///
/// 正常情况下 `request_permission` 会在返回前自己把条目取走，守卫 drop 时已无事可做；
/// 只有"调用方被打断"（子代理任务超时被 drop、任务取消等）才会由守卫完成清理。
struct PendingPermissionGuard {
    ctx: Arc<SessionContext>,
    app: tauri::AppHandle,
    session_id: String,
    id: String,
}

impl Drop for PendingPermissionGuard {
    fn drop(&mut self) {
        let ctx = self.ctx.clone();
        let app = self.app.clone();
        let session_id = self.session_id.clone();
        let id = self.id.clone();

        let cleanup = async move {
            let removed = ctx.pending_permissions.lock().await.remove(&id);
            if removed.is_some() {
                let _ = app.emit(
                    "permission-resolved",
                    crate::infra::types::events::PermissionResolvedEvent {
                        id,
                        session_id,
                        decision: "interrupted".to_string(),
                        decision_text: "权限确认未完成：本轮执行已被中断".to_string(),
                    },
                );
            }
        };

        match tokio::runtime::Handle::try_current() {
            Ok(handle) => {
                handle.spawn(cleanup);
            }
            Err(_) => {
                // 没有异步运行时（进程收尾阶段）：同步尽力清理，至少不留脏条目
                if let Ok(mut perms) = self.ctx.pending_permissions.try_lock() {
                    perms.remove(&self.id);
                }
            }
        }
    }
}

/// "等用户做决策"的时间区间守卫：持有起点，`finish()` 或 `Drop` 时把区间写进会话。
///
/// ## 为什么必须用 Drop 兜底
///
/// 权限等待是**没有超时**的（见模块头注释）。能结束它的只有三件事，其中一件
/// 根本不会走到函数体后面的代码：
/// - 用户点击 → 走到 `select!` 分支 → `finish()`；
/// - 本轮取消 → 同上；
/// - **调用方的 future 被整个 drop**（子代理任务撞上调度器超时、任务被撤、线程退出）
///   → 栈展开时只有 `Drop` 会执行。
///
/// 漏关的区间会让 `agent_runs.wait_ms` 少算，所以宁可重复关闭也要兜底——
/// `closed` 标志保证"显式关闭"与"Drop 兜底"只生效一次（区间不能计两遍）。
pub(crate) struct WaitIntervalGuard {
    /// 会话上下文：区间表挂在它上面（`run_wait_intervals`，同步锁）
    ctx: Arc<SessionContext>,
    /// 区间起点（弹卡时刻）
    start: std::time::Instant,
    /// 是否已关闭（幂等标志）
    closed: bool,
}

impl WaitIntervalGuard {
    pub(crate) fn new(ctx: Arc<SessionContext>) -> Self {
        Self {
            ctx,
            start: std::time::Instant::now(),
            closed: false,
        }
    }

    /// 显式关闭区间（拿到结论 / 被打断的正常路径）。重复调用无害。
    pub(crate) fn finish(&mut self) {
        if self.closed {
            return;
        }
        self.closed = true;
        // 同步锁直接写入：即使处在 Drop 里（无异步运行时）也能落区间
        self.ctx
            .push_wait_interval(self.start, std::time::Instant::now());
    }
}

impl Drop for WaitIntervalGuard {
    fn drop(&mut self) {
        // 幂等：正常路径已经 finish 过，这里什么都不做
        self.finish();
    }
}

#[cfg(test)]
mod decision_tests {
    use super::PermissionDecision;

    #[test]
    fn allow_variants_are_allowed() {
        assert!(PermissionDecision::allow().is_allowed());
        assert!(PermissionDecision::AllowSession { feedback: None }.is_allowed());
        assert!(!PermissionDecision::allow().is_rejected());
        assert_eq!(PermissionDecision::allow().model_note(), "");
    }

    #[test]
    fn allow_with_feedback_returns_trimmed_note() {
        let allow_with_note = PermissionDecision::Allow {
            feedback: Some("  删完顺便清一下引用  ".to_string()),
        };
        assert!(allow_with_note.is_allowed());
        assert_eq!(allow_with_note.model_note(), "删完顺便清一下引用");

        let allow_session_with_note = PermissionDecision::AllowSession {
            feedback: Some("本会话放行，注意只改当前模块".to_string()),
        };
        assert_eq!(
            allow_session_with_note.model_note(),
            "本会话放行，注意只改当前模块"
        );

        let allow_blank = PermissionDecision::Allow {
            feedback: Some("   ".to_string()),
        };
        assert_eq!(allow_blank.model_note(), "");
    }

    #[test]
    fn reject_and_interrupted_are_not_allowed() {
        let rejected = PermissionDecision::Reject { feedback: None };
        let interrupted = PermissionDecision::Interrupted {
            reason: "本轮执行已被取消".to_string(),
        };
        assert!(!rejected.is_allowed());
        assert!(rejected.is_rejected());

        // 关键回归点：中断 ≠ 用户拒绝，不能被当成"用户拒绝了，换个写法继续"
        assert!(!interrupted.is_allowed());
        assert!(!interrupted.is_rejected());
        assert!(interrupted.model_note().contains("不是"));
    }

    #[test]
    fn reject_note_forbids_equivalent_retry() {
        let with_feedback = PermissionDecision::Reject {
            feedback: Some("这个文件保留".to_string()),
        };
        let note = with_feedback.model_note();
        assert!(note.contains("这个文件保留"));
        assert!(note.contains("不要用等价写法重试"));
        assert!(note.contains("改用不触犯该限制的方案"));
    }

    #[test]
    fn dotted_file_names_are_not_traversal() {
        // 文件名里的连续点不是路径遍历（以前 contains("..") 会把它们全拒）
        for path in ["v1..v2.md", "my..file.txt", "E:\\proj\\a..b"] {
            assert!(super::is_path_safe(path), "不该判定为不安全：{}", path);
        }
    }

    #[test]
    fn parent_segments_are_still_rejected() {
        for path in ["../x", "a/../../b", "E:\\proj\\..\\outside", ".."] {
            assert!(!super::is_path_safe(path), "应判定为不安全：{}", path);
        }
    }

    #[test]
    fn status_labels_are_stable_for_audit() {
        assert_eq!(PermissionDecision::allow().status_label(), "allow");
        assert_eq!(
            PermissionDecision::AllowSession { feedback: None }.status_label(),
            "allow_session"
        );
        assert_eq!(
            PermissionDecision::Reject { feedback: None }.status_label(),
            "reject"
        );
        assert_eq!(
            PermissionDecision::Interrupted {
                reason: "x".to_string()
            }
            .status_label(),
            "interrupted"
        );
    }

    #[test]
    fn converts_msys_drive_paths_only_when_single_letter_drive() {
        assert_eq!(
            super::convert_msys_drive_path("/c/Users/沐/Desktop/hello.txt"),
            Some("C:\\Users\\沐\\Desktop\\hello.txt".to_string())
        );
        assert_eq!(
            super::convert_msys_drive_path("/e/demo"),
            Some("E:\\demo".to_string())
        );
        assert_eq!(
            super::convert_msys_drive_path("/d"),
            Some("D:\\".to_string())
        );
        // UNC 路径与普通 POSIX 多字符根目录不误伤
        assert_eq!(super::convert_msys_drive_path("//server/share"), None);
        assert_eq!(super::convert_msys_drive_path("/usr/bin/env"), None);
        assert_eq!(super::convert_msys_drive_path("src/main.rs"), None);
    }
}
