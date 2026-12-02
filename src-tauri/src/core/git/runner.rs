//! # git/runner.rs — 本机 Git 进程安全调用封装
//!
//! 统一处理 UTF-8 编码、中文路径不转义、Windows 隐藏控制台窗口以及 Windows 原生 OpenSSH 远程认证。
//!
//! ## Key Exports
//! - `run_git()`: 执行只读或本地写 Git 命令并返回 UTF-8 标准输出
//! - `run_git_optional()`: 执行查询类 Git 命令（退出码 1 且无错误输出时视为空值，如未配置的 config 键）
//! - `run_git_output()`: 执行 Git 命令并返回原始 `Output`（供 `git merge` 等需检查非零退出码的场景）
//! - `run_git_raw()`: 执行 Git 命令并返回原始字节（供 `-z` NUL 分隔输出解析）
//! - `run_git_network()` / `run_git_network_with_token()`: 执行远程网络同步命令，自动适配 Windows 原生 OpenSSH 与 GitHub HTTPS 临时安全凭据
//! - `build_tokio_git_network_command()`: 构造可流式读取 stderr 与中途取消的异步网络 `git` 命令（供后台克隆进度推送使用）
//! - `resolve_repo_root()` / `resolve_primary_remote_url()`: 探测仓库根目录与主远程 URL
//! - `is_github_https_url()` / `build_github_auth_env()`: GitHub HTTPS URL 精确匹配与零落盘环境变量认证构造
//!
//! ## Constraints
//! - Windows 下自动附加 `CREATE_NO_WINDOW` 标志，防止桌面应用闪出黑色控制台窗口

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use base64::Engine as _;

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
                cmd.arg("-c").arg(format!("core.sshCommand={}", native_ssh));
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

/// 执行 Git 命令并返回原始进程 `Output`（不因非零退出码自动报错，供 `git merge` 等区分冲突与异常）
pub fn run_git_output(cwd: &Path, args: &[&str]) -> Result<Output, String> {
    let mut cmd = build_git_command(cwd, false);
    cmd.args(args);
    cmd.output()
        .map_err(|e| format!("无法执行 git 命令（请确认已安装 Git 并加入 PATH）：{}", e))
}

/// 执行查询类 Git 命令：退出码 0 返回 `Ok(Some(stdout))`，
/// 退出码 1 且无 stderr 报错时（例如 `git config --get` 未命中键）返回 `Ok(None)`，其余失败返回 `Err`
pub fn run_git_optional(cwd: &Path, args: &[&str]) -> Result<Option<String>, String> {
    let mut cmd = build_git_command(cwd, false);
    cmd.args(args);
    let output = cmd
        .output()
        .map_err(|e| format!("无法执行 git 命令（请确认已安装 Git 并加入 PATH）：{}", e))?;
    if output.status.success() {
        return Ok(Some(String::from_utf8_lossy(&output.stdout).into_owned()));
    }
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    if output.status.code() == Some(1) && stderr.is_empty() {
        return Ok(None);
    }
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let detail = if !stderr.is_empty() {
        stderr
    } else if !stdout.is_empty() {
        stdout
    } else {
        format!("退出码 {:?}", output.status.code())
    };
    Err(detail)
}

/// 执行 Git 命令并返回原始字节（用于 `--porcelain=v2 -z` 等二进制/NUL 分隔格式）
pub fn run_git_raw(cwd: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let mut cmd = build_git_command(cwd, false);
    cmd.args(args);
    let output = execute_checked(cmd)?;
    Ok(output.stdout)
}

/// 判断远程地址是否为严格的 GitHub HTTPS URL（防域名前缀伪造如 `https://github.com.evil.com/...`）
pub fn is_github_https_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("https://github.com/") || lower == "https://github.com"
}

/// 构造 Git 2.31+ 原生环境变量认证块：
/// - 仅限定 `https://github.com/` 作用域，绝不泄露给其他主机；
/// - 通过子进程私有环境块传入，不落盘 `.git/config`，不出现在命令行参数列表中；
/// - 临时清空 `credential.https://github.com.helper`，防止弹窗与 GitHub 令牌冲突。
pub fn build_github_auth_env(token: &str) -> Vec<(&'static str, String)> {
    let raw = format!("x-access-token:{}", token.trim());
    let encoded = base64::engine::general_purpose::STANDARD.encode(raw.as_bytes());
    vec![
        ("GIT_CONFIG_COUNT", "2".to_string()),
        (
            "GIT_CONFIG_KEY_0",
            "http.https://github.com/.extraheader".to_string(),
        ),
        (
            "GIT_CONFIG_VALUE_0",
            format!("Authorization: Basic {}", encoded),
        ),
        (
            "GIT_CONFIG_KEY_1",
            "credential.https://github.com.helper".to_string(),
        ),
        ("GIT_CONFIG_VALUE_1", String::new()),
    ]
}

/// 读取当前仓库主远程仓库 URL（优先 `origin`，若不存在则取首个配置的远程）
pub fn resolve_primary_remote_url(root: &Path) -> Option<String> {
    let remotes_raw = run_git(root, &["remote"]).ok()?;
    let remotes: Vec<&str> = remotes_raw
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if remotes.is_empty() {
        return None;
    }
    let target = if remotes.contains(&"origin") {
        "origin"
    } else {
        remotes[0]
    };
    let url = run_git(root, &["remote", "get-url", target]).ok()?;
    let trimmed = url.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// 执行 Git 远程网络命令（可显式传入 GitHub HTTPS 临时访问令牌，避免明文落盘与命令行泄露）
pub fn run_git_network_with_token(
    cwd: &Path,
    args: &[&str],
    github_token: Option<&str>,
) -> Result<String, String> {
    let mut cmd = build_git_command(cwd, true);
    if let Some(tok) = github_token.map(str::trim).filter(|s| !s.is_empty()) {
        for (k, v) in build_github_auth_env(tok) {
            cmd.env(k, v);
        }
    }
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

/// 构造支持异步流式读取进度与随时中止的远程网络 `git` 命令（与 `run_git_network_with_token` 共享完全一致的编码、SSH 与临时令牌策略）
pub fn build_tokio_git_network_command(
    cwd: &Path,
    args: &[&str],
    github_token: Option<&str>,
) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new("git");
    cmd.current_dir(cwd);
    cmd.arg("-c").arg("core.quotepath=false");
    cmd.env("LANG", "C.UTF-8");
    cmd.env("LC_ALL", "C.UTF-8");
    cmd.env("GIT_TERMINAL_PROMPT", "0");

    #[cfg(target_os = "windows")]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
        let native_ssh = "C:/Windows/System32/OpenSSH/ssh.exe";
        if Path::new(native_ssh).exists() {
            cmd.arg("-c").arg(format!("core.sshCommand={}", native_ssh));
        }
    }

    if let Some(tok) = github_token.map(str::trim).filter(|s| !s.is_empty()) {
        for (k, v) in build_github_auth_env(tok) {
            cmd.env(k, v);
        }
    }
    cmd.args(args);
    cmd
}

/// 执行 Git 远程网络命令（push / pull / fetch）：
/// 若当前仓库远程地址为 `https://github.com/...` 且本机已登录 GitHub 并具备 `repo` 权限，
/// 自动通过子进程临时环境变量注入短期令牌；SSH 或其他平台远程不受影响。
pub fn run_git_network(cwd: &Path, args: &[&str]) -> Result<String, String> {
    let auto_token = resolve_primary_remote_url(cwd)
        .filter(|url| is_github_https_url(url))
        .and_then(|_| crate::core::github::get_valid_repo_access_token_sync());
    run_git_network_with_token(cwd, args, auto_token.as_deref())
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
