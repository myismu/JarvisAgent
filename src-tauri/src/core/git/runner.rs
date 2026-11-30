//! # git/runner.rs — 本机 Git 进程安全调用封装
//!
//! 统一处理 UTF-8 编码、中文路径不转义、Windows 隐藏控制台窗口以及 Windows 原生 OpenSSH 远程认证。
//!
//! ## Key Exports
//! - `run_git()`: 执行只读或本地写 Git 命令并返回 UTF-8 标准输出
//! - `run_git_raw()`: 执行 Git 命令并返回原始字节（供 `-z` NUL 分隔输出解析）
//! - `run_git_network()`: 执行远程网络同步命令（push/pull/fetch），自动适配 Windows 原生 OpenSSH
//! - `resolve_repo_root()`: 探测目录所属 Git 仓库根目录
//!
//! ## Constraints
//! - Windows 下自动附加 `CREATE_NO_WINDOW` 标志，防止桌面应用闪出黑色控制台窗口

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// 构造基础 `git` 命令（类比 Java `ProcessBuilder` 配置工作目录与环境变量）
fn build_git_command(cwd: &Path, use_native_ssh: bool) -> Command {
    let mut cmd = Command::new("git");
    cmd.current_dir(cwd);
    // 禁用八进制转义，确保中文文件名原样输出
    cmd.arg("-c").arg("core.quotepath=false");
    // 统一使用 UTF-8 编码，避免 Windows 默认 GBK 代码页干扰
    cmd.env("LANG", "C.UTF-8");
    cmd.env("LC_ALL", "C.UTF-8");
    // 禁止 Git 在无交互终端里卡死等待输入密码
    cmd.env("GIT_TERMINAL_PROMPT", "0");

    // Windows 含中文用户目录场景下，Git 自带 MSYS2 ssh 常无法定位 known_hosts 与私钥；
    // 远程操作时自动切换为 Windows 原生 OpenSSH（若系统存在该可执行文件）。
    #[cfg(target_os = "windows")]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
        if use_native_ssh {
            let native_ssh = "C:/Windows/System32/OpenSSH/ssh.exe";
            if Path::new(native_ssh).exists() {
                cmd.arg("-c")
                    .arg(format!("core.sshCommand={}", native_ssh));
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    let _ = use_native_ssh;

    cmd
}

/// 统一执行并检查退出码，失败时提取清晰可读的 stderr 错误文本
fn execute_checked(mut cmd: Command) -> Result<Output, String> {
    let output = cmd
        .output()
        .map_err(|e| format!("无法执行 git 命令（请确认已安装 Git 并加入 PATH）：{}", e))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let detail = if !stderr.is_empty() {
            stderr
        } else if !stdout.is_empty() {
            stdout
        } else {
            format!("退出码 {:?}", output.status.code())
        };
        return Err(detail);
    }
    Ok(output)
}

/// 执行 Git 命令并返回 UTF-8 文本输出
pub fn run_git(cwd: &Path, args: &[&str]) -> Result<String, String> {
    let mut cmd = build_git_command(cwd, false);
    cmd.args(args);
    let output = execute_checked(cmd)?;
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// 执行 Git 命令并返回原始字节（用于 `--porcelain=v2 -z` 等二进制/NUL 分隔格式）
pub fn run_git_raw(cwd: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let mut cmd = build_git_command(cwd, false);
    cmd.args(args);
    let output = execute_checked(cmd)?;
    Ok(output.stdout)
}

/// 执行 Git 远程网络命令（push / pull / fetch），返回合并后的提示文本
pub fn run_git_network(cwd: &Path, args: &[&str]) -> Result<String, String> {
    let mut cmd = build_git_command(cwd, true);
    cmd.args(args);
    let output = execute_checked(cmd)?;
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    // Git 的 push / pull 正常进度信息常输出在 stderr，合并返回方便前端 toast 反馈
    if !stdout.is_empty() && !stderr.is_empty() {
        Ok(format!("{}\n{}", stdout, stderr))
    } else if !stdout.is_empty() {
        Ok(stdout)
    } else {
        Ok(stderr)
    }
}

/// 探测指定目录是否属于 Git 仓库，成功时返回仓库根路径
pub fn resolve_repo_root(dir: &Path) -> Option<PathBuf> {
    if !dir.exists() || !dir.is_dir() {
        return None;
    }
    let out = run_git(dir, &["rev-parse", "--show-toplevel"]).ok()?;
    let trimmed = out.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(PathBuf::from(trimmed))
    }
}
