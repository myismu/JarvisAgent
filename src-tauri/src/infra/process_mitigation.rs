//! # infra/process_mitigation.rs — Windows 进程安全缓解策略自检模块
//!
//! 在应用启动期探测当前进程是否意外继承了 Windows RedirectionGuard
//! （`ProcessRedirectionTrustPolicy`，进程重定向信任策略）。
//! 典型诱因是由旧版 WiX MSI 安装器（`msiexec.exe`）或受限外部启动器直接拉起本进程，
//! 导致本进程及所有子进程无法穿越普通用户创建的符号链接/junction（错误码 `448` / `UNKNOWN -4094`）。
//!
//! ## Key Exports
//! - `RedirectionTrustStatus`: 当前进程的重定向信任策略状态枚举
//! - `query_redirection_trust_status()`: 直接查询操作系统当前的重定向信任策略状态
//! - `current_redirection_trust_status()`: 获取进程级缓存的重定向信任策略状态
//! - `is_redirection_trust_enforced()`: 判断当前进程是否处于强制拦截用户符号链接的受限态
//! - `redirection_trust_warning_hint()`: 若处于受限态，返回面向用户与 Agent 的根因修复提示
//! - `check_and_log_startup_mitigations()`: 启动入口调用，完成探测并在受限时输出醒目告警日志
//!
//! ## Dependencies
//! - External: `windows-sys` (Windows)
//!
//! ## Constraints
//! - 位于 `infra` 基础设施层，绝不反向依赖 `core` 或 `command`
//! - `EnforceRedirectionTrust` 在 Windows 内核中是单向不可降级锁存，进程运行期间不会自行关闭，
//!   因此使用 `OnceLock`（类比 Java 的线程安全懒加载单例）缓存一次查询结果即可

use std::sync::OnceLock;

/// Windows `PROCESS_MITIGATION_REDIRECTION_TRUST_POLICY.Flags` 位掩码常量：
/// bit 0 (`0x1`) 表示 `EnforceRedirectionTrust`（强制拦截非管理员创建的挂载点/符号链接）。
const ENFORCE_REDIRECTION_TRUST_BIT: u32 = 0x1;

/// bit 1 (`0x2`) 表示 `AuditRedirectionTrust`（仅记录安全审计日志，不阻断路径访问）。
const AUDIT_REDIRECTION_TRUST_BIT: u32 = 0x2;

/// 受限态下的统一中文诊断提示（供启动日志与失败命令输出复用，避免两处文案漂移）。
const ENFORCED_WARNING_HINT: &str = "检测到当前 JarvisAgent 进程启用了 Windows 重定向信任强制策略（ProcessRedirectionTrustPolicy / RedirectionGuard）。\
这通常是因为本次实例由旧版 MSI 安装器（msiexec.exe）更新后自动拉起或由受限启动器派生，\
会导致 pnpm、node、cargo 等工具无法穿越普通用户创建的符号链接/junction（常见表现：os error 448、UNKNOWN -4094、Permission denied）。\
解决方法：请彻底退出 JarvisAgent，再从桌面快捷方式或开始菜单手动重新打开。";

/// 当前进程的 Windows 重定向信任策略（RedirectionGuard）状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RedirectionTrustStatus {
    /// 未启用（正常状态，可自由穿越普通用户创建的符号链接/junction）
    Disabled,
    /// 仅审计模式（仅写系统审计事件，不拦截实际文件访问）
    AuditOnly,
    /// 强制拦截模式（会阻断普通用户创建的符号链接/junction 并返回 Win32 错误 448）
    Enforced,
    /// 非 Windows 平台，或当前系统版本不支持查询该缓解策略
    Unavailable,
}

/// 进程级单次缓存（类比 Java 中的 `private static volatile` 懒加载只读缓存）。
static CACHED_REDIRECTION_TRUST: OnceLock<RedirectionTrustStatus> = OnceLock::new();

/// 将 Win32 `PROCESS_MITIGATION_REDIRECTION_TRUST_POLICY.Flags` 原始位掩码解码为强类型枚举。
///
/// 拆分为纯函数以便在全平台直接做单元测试覆盖所有位组合。
fn decode_redirection_trust_flags(flags: u32) -> RedirectionTrustStatus {
    if (flags & ENFORCE_REDIRECTION_TRUST_BIT) != 0 {
        RedirectionTrustStatus::Enforced
    } else if (flags & AUDIT_REDIRECTION_TRUST_BIT) != 0 {
        RedirectionTrustStatus::AuditOnly
    } else {
        RedirectionTrustStatus::Disabled
    }
}

/// 按状态返回对应的诊断提示文本（纯函数，便于单测验证）。
fn warning_hint_for(status: RedirectionTrustStatus) -> Option<&'static str> {
    match status {
        RedirectionTrustStatus::Enforced => Some(ENFORCED_WARNING_HINT),
        RedirectionTrustStatus::Disabled
        | RedirectionTrustStatus::AuditOnly
        | RedirectionTrustStatus::Unavailable => None,
    }
}

/// 直接调用操作系统 API 查询当前进程的重定向信任策略状态（不经过缓存）。
pub fn query_redirection_trust_status() -> RedirectionTrustStatus {
    #[cfg(windows)]
    {
        use std::ffi::c_void;
        use std::mem::size_of;
        use windows_sys::Win32::System::Threading::{
            GetCurrentProcess, GetProcessMitigationPolicy, ProcessRedirectionTrustPolicy,
        };

        // Win32 `PROCESS_MITIGATION_REDIRECTION_TRUST_POLICY` 结构体本身就是一个 32 位 DWORD 联合体，
        // 直接用 `u32` 接收即可，与 Windows SDK `winnt.h` ABI 严格一致。
        let mut flags: u32 = 0;
        let ok = unsafe {
            GetProcessMitigationPolicy(
                GetCurrentProcess(),
                ProcessRedirectionTrustPolicy,
                (&mut flags as *mut u32).cast::<c_void>(),
                size_of::<u32>(),
            )
        };
        if ok != 0 {
            decode_redirection_trust_flags(flags)
        } else {
            // 旧版 Windows 10（早于 22H2）不认识枚举值 16，API 返回 FALSE，按不支持优雅降级。
            RedirectionTrustStatus::Unavailable
        }
    }

    #[cfg(not(windows))]
    {
        RedirectionTrustStatus::Unavailable
    }
}

/// 获取当前进程缓存的重定向信任策略状态（首次调用时查询 OS，后续零系统调用开销）。
pub fn current_redirection_trust_status() -> RedirectionTrustStatus {
    *CACHED_REDIRECTION_TRUST.get_or_init(query_redirection_trust_status)
}

/// 判断当前进程是否处于强制拦截用户符号链接的受限态（`EnforceRedirectionTrust == 1`）。
pub fn is_redirection_trust_enforced() -> bool {
    current_redirection_trust_status() == RedirectionTrustStatus::Enforced
}

/// 若当前进程处于重定向信任强制拦截态，返回明确的环境根因与修复指引；正常态返回 `None`。
pub fn redirection_trust_warning_hint() -> Option<&'static str> {
    warning_hint_for(current_redirection_trust_status())
}

/// 启动阶段执行一次缓解策略自检：若命中受限态，立即向标准错误输出清晰告警，便于第一时间定位。
pub fn check_and_log_startup_mitigations() -> RedirectionTrustStatus {
    let status = current_redirection_trust_status();
    if let Some(hint) = warning_hint_for(status) {
        eprintln!("[System][WARN] {}", hint);
    }
    status
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_redirection_trust_bitflags_accurately() {
        assert_eq!(
            decode_redirection_trust_flags(0x0000_0000),
            RedirectionTrustStatus::Disabled
        );
        assert_eq!(
            decode_redirection_trust_flags(0x0000_0001),
            RedirectionTrustStatus::Enforced
        );
        assert_eq!(
            decode_redirection_trust_flags(0x0000_0002),
            RedirectionTrustStatus::AuditOnly
        );
        // 同时置位 Enforce 与 Audit 时，拦截语义优先按 Enforced 处理
        assert_eq!(
            decode_redirection_trust_flags(0x0000_0003),
            RedirectionTrustStatus::Enforced
        );
        // 高位保留位不影响判定
        assert_eq!(
            decode_redirection_trust_flags(0xFFFF_FFFC),
            RedirectionTrustStatus::Disabled
        );
    }

    #[test]
    fn warning_hint_is_only_returned_when_enforced() {
        assert!(warning_hint_for(RedirectionTrustStatus::Disabled).is_none());
        assert!(warning_hint_for(RedirectionTrustStatus::AuditOnly).is_none());
        assert!(warning_hint_for(RedirectionTrustStatus::Unavailable).is_none());

        let hint = warning_hint_for(RedirectionTrustStatus::Enforced)
            .expect("Enforced 状态必须返回诊断提示");
        assert!(hint.contains("ProcessRedirectionTrustPolicy"));
        assert!(hint.contains("448"));
        assert!(hint.contains("手动重新打开"));
    }

    #[test]
    fn live_query_and_cache_remain_consistent() {
        let direct = query_redirection_trust_status();
        let cached = current_redirection_trust_status();
        assert_eq!(direct, cached);
        assert_eq!(
            is_redirection_trust_enforced(),
            cached == RedirectionTrustStatus::Enforced
        );
    }
}
