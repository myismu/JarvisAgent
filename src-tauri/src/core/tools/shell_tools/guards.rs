//! # guards.rs — Shell 命令安全校验函数
//!
//! 包含针对 Windows/Unix 的细粒度命令校验逻辑，如反向 Shell 检测、提权检测等。
//!
//! ## Key Exports
//! - `check_command_safety_windows()`: 检查 Windows 命令安全性
//! - `check_command_safety_unix()`: 检查 Unix 命令安全性
//! - `check_long_running()` / `check_long_running_for()`: 段首长周期开发服务器命令检测
//!
//! ## Dependencies
//! - Internal: `super::lexer`, `super::types::SafetyResult`, `super::regexes`
//! - External: `regex`

use super::lexer::{
    extract_command_basename, extract_shell_wrapper, parse_segments, strip_segment_prefix_words,
    ShellWord, UnwrappedShellCommand, MAX_SHELL_WRAPPER_DEPTH,
};
use super::regexes::*;
use super::types::SafetyResult;
use crate::infra::shell_dialect::ShellDialect;

pub fn check_control_chars(cmd: &str) -> Option<SafetyResult> {
    if control_char_re().is_match(cmd) {
        Some(SafetyResult::Block(
            "命令包含不可见控制字符，可能是注入攻击。".to_string(),
        ))
    } else {
        None
    }
}

pub fn check_reverse_shell(cmd: &str) -> Option<SafetyResult> {
    if reverse_shell_re().is_match(cmd) {
        Some(SafetyResult::Block(
            "检测到反向 Shell 模式（/dev/tcp, mkfifo, nc -e 等），禁止执行。".to_string(),
        ))
    } else {
        None
    }
}

pub fn check_encoding(cmd: &str) -> Option<SafetyResult> {
    if base64_decode_re().is_match(cmd) {
        Some(SafetyResult::Block(
            "检测到 base64 解码或编码混淆操作，可能隐藏恶意命令。如需解码，请告知用户手动操作。"
                .to_string(),
        ))
    } else {
        None
    }
}

pub fn check_dangerous_cmdlet(cmd: &str) -> Option<SafetyResult> {
    if dangerous_ps_cmdlet_re().is_match(cmd) {
        Some(SafetyResult::Block("检测到危险 PowerShell 命令（Invoke-Expression/Invoke-WebRequest/Start-Process/Net.WebClient 等），禁止执行。".to_string()))
    } else {
        None
    }
}

pub fn check_dangerous_variables(cmd: &str) -> Option<SafetyResult> {
    if dangerous_variable_re().is_match(cmd) {
        Some(SafetyResult::Block(
            "检测到危险变量注入（$RANDOM/$PPID/$IFS 等），禁止执行。".to_string(),
        ))
    } else {
        None
    }
}

pub fn check_obfuscated_flags(cmd: &str) -> Option<SafetyResult> {
    if obfuscated_flag_re().is_match(cmd) {
        Some(SafetyResult::Block(
            "检测到混淆标志（ANSI-C 引用或空引号拼接），可能是绕过安全检查的尝试。".to_string(),
        ))
    } else {
        None
    }
}

/// 检查 PowerShell 编码命令（绕过所有安全检查的最危险方式之一）
pub fn check_encoded_command(cmd: &str) -> Option<SafetyResult> {
    if encoded_command_re().is_match(cmd) {
        Some(SafetyResult::Block(
            "检测到 PowerShell -EncodedCommand 参数，这是绕过安全检查的常见手段，禁止执行。"
                .to_string(),
        ))
    } else {
        None
    }
}

/// 检查 Windows 内置下载工具
pub fn check_download_utilities(cmd: &str) -> Option<SafetyResult> {
    if download_utility_re().is_match(cmd) {
        Some(SafetyResult::Block("检测到 Windows 内置下载工具（certutil/bitsadmin/Start-BitsTransfer），可能用于下载恶意载荷，禁止执行。".to_string()))
    } else {
        None
    }
}

/// 检查 COM 对象创建
pub fn check_com_object(cmd: &str) -> Option<SafetyResult> {
    if com_object_re().is_match(cmd) {
        Some(SafetyResult::Block(
            "检测到 New-Object -ComObject，COM 对象可执行任意系统操作，禁止执行。".to_string(),
        ))
    } else {
        None
    }
}

/// 检查计划任务创建
pub fn check_scheduled_task(cmd: &str) -> Option<SafetyResult> {
    if scheduled_task_re().is_match(cmd) {
        Some(SafetyResult::Block(
            "检测到计划任务创建（Register-ScheduledTask/schtasks），可能用于持久化攻击，禁止执行。"
                .to_string(),
        ))
    } else {
        None
    }
}

/// 检查提权操作
pub fn check_runas(cmd: &str) -> Option<SafetyResult> {
    if runas_re().is_match(cmd) {
        Some(SafetyResult::Block(
            "检测到 Start-Process -Verb RunAs 提权操作，禁止执行。".to_string(),
        ))
    } else {
        None
    }
}

/// 检查 WMI 远程执行
pub fn check_wmi_invoke(cmd: &str) -> Option<SafetyResult> {
    if wmi_invoke_re().is_match(cmd) {
        Some(SafetyResult::Block(
            "检测到 Invoke-WmiMethod/Invoke-CimMethod，WMI 可用于远程执行，禁止执行。".to_string(),
        ))
    } else {
        None
    }
}

/// 检查 UNC 路径（网络路径访问）
pub fn check_unc_path(cmd: &str) -> Option<SafetyResult> {
    if unc_path_re().is_match(cmd) {
        Some(SafetyResult::Block(
            "检测到 UNC 网络路径（\\\\server\\share），禁止访问网络资源。".to_string(),
        ))
    } else {
        None
    }
}

// --- Warn 类检查 ---

/// 检测长周期开发服务器命令（按当前执行方言，仅匹配段首主命令）。
///
/// 为什么不再用整串正则（如旧版 `vite\b`）：
/// 整串正则会把 `node -e "... 'node_modules/vite' ..."`、`cat vite.config.ts`、
/// `rg "npm run dev"`、`vite build` 这类非服务器命令误判为开发服务器并触发多余警示。
pub fn check_long_running(cmd: &str) -> Option<SafetyResult> {
    check_long_running_for(&crate::infra::shell_dialect::current(), cmd)
}

/// 显式指定执行方言的长周期命令检测（纯函数，便于多方言单元测试）。
pub fn check_long_running_for(dialect: &ShellDialect, cmd: &str) -> Option<SafetyResult> {
    if has_long_running_segment(dialect, cmd, 0) {
        Some(SafetyResult::Warn(
            "检测到长周期命令（开发服务器等）。建议使用 `run_in_background: true` 以避免阻塞对话。"
                .to_string(),
        ))
    } else {
        None
    }
}

fn has_long_running_segment(dialect: &ShellDialect, cmd: &str, depth: usize) -> bool {
    if depth > MAX_SHELL_WRAPPER_DEPTH {
        return false;
    }
    for parsed in parse_segments(dialect, cmd) {
        let body = strip_segment_prefix_words(dialect, &parsed.words);
        if body.is_empty() {
            continue;
        }
        if let Some(unwrapped) = extract_shell_wrapper(body) {
            match unwrapped {
                UnwrappedShellCommand::Script {
                    dialect: inner_dialect,
                    command: inner_cmd,
                } => {
                    if has_long_running_segment(&inner_dialect, &inner_cmd, depth + 1) {
                        return true;
                    }
                }
                UnwrappedShellCommand::InlineWords {
                    dialect: inner_dialect,
                    words: inner_words,
                } => {
                    let inner_body = strip_segment_prefix_words(&inner_dialect, &inner_words);
                    if is_long_running_command_words(inner_body, depth + 1) {
                        return true;
                    }
                }
            }
            continue;
        }
        if is_long_running_command_words(body, depth) {
            return true;
        }
    }
    false
}

/// 判断单个已剥离前导环境变量与包装器的命令段是否为常驻开发服务器命令。
fn is_long_running_command_words(words: &[ShellWord], depth: usize) -> bool {
    if words.is_empty() || depth > MAX_SHELL_WRAPPER_DEPTH {
        return false;
    }

    let head = extract_command_basename(&words[0].value);
    let args = &words[1..];
    let has_info_flag = args.iter().any(|w| {
        matches!(
            w.value.to_ascii_lowercase().as_str(),
            "--help" | "-h" | "--version" | "-v" | "-V"
        )
    });

    match head.as_str() {
        // npx / pnpx / bunx：跳过执行器自身开关，判断真正执行的工具
        "npx" | "pnpx" | "bunx" => {
            let mut idx = 0;
            while idx < args.len() {
                let lower = args[idx].value.to_ascii_lowercase();
                if matches!(lower.as_str(), "-p" | "--package" | "--prefix" | "--cwd") {
                    idx += 2;
                    continue;
                }
                if lower.starts_with('-') {
                    idx += 1;
                    continue;
                }
                let target = extract_command_basename(&args[idx].value);
                if target == "serve" {
                    let target_info_only = args[idx + 1..].iter().any(|w| {
                        matches!(
                            w.value.to_ascii_lowercase().as_str(),
                            "--help" | "-h" | "--version" | "-v"
                        )
                    });
                    return !target_info_only;
                }
                return is_long_running_command_words(&args[idx..], depth + 1);
            }
            false
        }
        // npm / pnpm / yarn / bun：仅匹配段首包管理器的 dev/start/exec 子命令
        "npm" | "pnpm" | "yarn" | "bun" => {
            let pos = collect_pkg_manager_positionals(args);
            let Some(&first_idx) = pos.first() else {
                return false;
            };
            let first = args[first_idx].value.to_ascii_lowercase();
            let second = pos.get(1).map(|&i| args[i].value.to_ascii_lowercase());
            match head.as_str() {
                "npm" => match first.as_str() {
                    "start" => true,
                    "run" => matches!(second.as_deref(), Some("dev" | "start")),
                    "exec" => pos
                        .get(1)
                        .is_some_and(|&i| is_long_running_command_words(&args[i..], depth + 1)),
                    _ => false,
                },
                "pnpm" => match first.as_str() {
                    "dev" | "start" => true,
                    "run" => matches!(second.as_deref(), Some("dev" | "start")),
                    "exec" => pos
                        .get(1)
                        .is_some_and(|&i| is_long_running_command_words(&args[i..], depth + 1)),
                    "vite" | "http-server" | "vue-cli-service" => {
                        is_long_running_command_words(&args[first_idx..], depth + 1)
                    }
                    _ => false,
                },
                "yarn" => match first.as_str() {
                    "dev" | "start" => true,
                    "run" => matches!(second.as_deref(), Some("dev" | "start")),
                    "vite" | "http-server" | "vue-cli-service" => {
                        is_long_running_command_words(&args[first_idx..], depth + 1)
                    }
                    _ => false,
                },
                "bun" => match first.as_str() {
                    "dev" => true,
                    "run" => matches!(second.as_deref(), Some("dev" | "start")),
                    _ => false,
                },
                _ => false,
            }
        }
        // vite：段首为 vite 且不是一次性构建（build / optimize）或版本/帮助查询
        "vite" => {
            if has_info_flag {
                return false;
            }
            let first_sub = first_positional_skipping_flags(
                args,
                &[
                    "--port",
                    "-p",
                    "--host",
                    "--config",
                    "-c",
                    "--mode",
                    "-m",
                    "--base",
                    "--loglevel",
                    "-l",
                ],
            );
            !matches!(
                first_sub.map(|s| s.to_ascii_lowercase()).as_deref(),
                Some("build" | "optimize")
            )
        }
        "vue-cli-service" => first_positional_skipping_flags(args, &[])
            .is_some_and(|sub| sub.eq_ignore_ascii_case("serve")),
        "python" | "python3" | "py" => {
            let mut idx = 0;
            while idx < args.len() {
                let lower = args[idx].value.to_ascii_lowercase();
                if lower == "-m" {
                    let Some(module) = args.get(idx + 1) else {
                        return false;
                    };
                    let mod_lower = module.value.to_ascii_lowercase();
                    if mod_lower == "http.server" {
                        return !has_info_flag;
                    }
                    if matches!(mod_lower.as_str(), "flask" | "uvicorn") {
                        return is_long_running_command_words(&args[idx + 1..], depth + 1);
                    }
                    return false;
                }
                if lower.starts_with('-') {
                    idx += 1;
                    continue;
                }
                // `python manage.py runserver`
                let script_name = args[idx]
                    .value
                    .rsplit(['/', '\\'])
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if script_name == "manage.py" {
                    return args
                        .get(idx + 1)
                        .is_some_and(|sub| sub.value.eq_ignore_ascii_case("runserver"));
                }
                return false;
            }
            false
        }
        "flask" => {
            if has_info_flag {
                return false;
            }
            first_positional_skipping_flags(args, &["--app", "-a", "--env-file", "-e"])
                .is_some_and(|sub| sub.eq_ignore_ascii_case("run"))
        }
        "uvicorn" => {
            if has_info_flag {
                return false;
            }
            // 需要传入 ASGI 应用目标（对齐原 `uvicorn\s` 口径，裸 `uvicorn` 仅打印帮助不常驻）
            first_positional_skipping_flags(
                args,
                &[
                    "--host",
                    "--port",
                    "--workers",
                    "--app-dir",
                    "--env-file",
                    "--log-level",
                    "--root-path",
                ],
            )
            .is_some()
        }
        "http-server" => !has_info_flag,
        _ => false,
    }
}

/// 收集包管理器命令中的位置参数下标（跳过 `--prefix <dir>` / `--dir <dir>` 等带值选项与纯开关）。
fn collect_pkg_manager_positionals(args: &[ShellWord]) -> Vec<usize> {
    const VALUE_FLAGS: &[&str] = &[
        "--prefix",
        "--dir",
        "--cwd",
        "-c",
        "--filter",
        "-f",
        "--workspace",
        "-w",
    ];
    let mut out = Vec::new();
    let mut idx = 0;
    while idx < args.len() {
        let val = args[idx].value.as_str();
        if val == "--" {
            break;
        }
        let lower = val.to_ascii_lowercase();
        if VALUE_FLAGS.contains(&lower.as_str()) {
            idx += 2;
            continue;
        }
        if val.starts_with('-') {
            idx += 1;
            continue;
        }
        out.push(idx);
        idx += 1;
    }
    out
}

/// 跳过选项开关（含给定带值选项），取第一个位置参数。
fn first_positional_skipping_flags<'a>(
    args: &'a [ShellWord],
    value_flags: &[&str],
) -> Option<&'a str> {
    let mut idx = 0;
    while idx < args.len() {
        let val = args[idx].value.as_str();
        if val == "--" {
            return args.get(idx + 1).map(|w| w.value.as_str());
        }
        let lower = val.to_ascii_lowercase();
        if value_flags.contains(&lower.as_str()) {
            idx += 2;
            continue;
        }
        if val.starts_with('-') {
            idx += 1;
            continue;
        }
        return Some(val);
    }
    None
}

pub fn check_sleep(cmd: &str) -> Option<SafetyResult> {
    if sleep_re().is_match(cmd) {
        Some(SafetyResult::Warn(
            "检测到 sleep 命令。禁止用 shell sleep 盲等后台任务——如需等待后台命令完成，请改用 CheckBackgroundCommand 并传入 wait_seconds 参数。"
                .to_string(),
        ))
    } else {
        None
    }
}

pub fn check_node_modules(cmd: &str) -> Option<SafetyResult> {
    if node_modules_re().is_match(cmd) {
        Some(SafetyResult::Warn("禁止使用 shell 浏览 node_modules 目录（会产生数千行无用输出）。请使用 list_directory 工具或直接假设依赖已安装。".to_string()))
    } else {
        None
    }
}

pub fn check_command_substitution(cmd: &str) -> Option<SafetyResult> {
    if command_substitution_re().is_match(cmd) {
        Some(SafetyResult::Warn(
            "命令包含 $() 子表达式。请确认子命令安全。".to_string(),
        ))
    } else {
        None
    }
}

/// 检查模块加载/安装
pub fn check_module_loading(cmd: &str) -> Option<SafetyResult> {
    if module_loading_re().is_match(cmd) {
        Some(SafetyResult::Warn(
            "检测到 PowerShell 模块操作（Import-Module/Install-Module）。请确认模块来源可信。"
                .to_string(),
        ))
    } else {
        None
    }
}

/// 检查 .NET 静态方法调用
pub fn check_dotnet_method(cmd: &str) -> Option<SafetyResult> {
    if dotnet_method_re().is_match(cmd) {
        Some(SafetyResult::Warn(
            "命令包含 .NET 静态方法调用 [Type]::Method()。请确认调用安全。".to_string(),
        ))
    } else {
        None
    }
}

/// 检查别名操作
pub fn check_alias_manipulation(cmd: &str) -> Option<SafetyResult> {
    if alias_manipulation_re().is_match(cmd) {
        Some(SafetyResult::Warn(
            "检测到别名操作（Set-Alias/New-Alias），修改别名可能劫持后续命令。".to_string(),
        ))
    } else {
        None
    }
}

/// 检查 New-Object -TypeName（非 COM）
pub fn check_new_object_typename(cmd: &str) -> Option<SafetyResult> {
    if new_object_typename_re().is_match(cmd) && !com_object_re().is_match(cmd) {
        Some(SafetyResult::Warn(
            "检测到 New-Object -TypeName，创建 .NET 对象。请确认类型安全。".to_string(),
        ))
    } else {
        None
    }
}

// --- 只读命令检测 ---

/// 提取命令的第一个 token（cmdlet/命令名），处理管道和分号
pub fn extract_command_name(cmd: &str) -> String {
    let trimmed = cmd.trim();
    // 取第一个非空 token
    trimmed
        .split_whitespace()
        .next()
        .unwrap_or("")
        .trim_matches('"')
        .trim_matches('\'')
        .to_lowercase()
}

/// 检查命令是否为只读操作（可跳过危险命令权限确认）
///
/// 安全约束：
/// - 包含 $()、@、赋值 =、重定向 > 的命令不算只读
///
/// 检查 eval/source（Unix 特定高危）
pub fn check_eval(cmd: &str) -> Option<SafetyResult> {
    if eval_re().is_match(cmd) {
        Some(SafetyResult::Block(
            "检测到 eval/source 命令，可能执行任意代码，禁止执行。".to_string(),
        ))
    } else {
        None
    }
}

/// 检查 sudo（Unix 特定）
pub fn check_sudo(cmd: &str) -> Option<SafetyResult> {
    if sudo_re().is_match(cmd) {
        Some(SafetyResult::Warn(
            "检测到 sudo 命令。请确认是否需要管理员权限。".to_string(),
        ))
    } else {
        None
    }
}

/// 检查包管理器安装（Unix 特定）
pub fn check_package_install(cmd: &str) -> Option<SafetyResult> {
    if package_install_re().is_match(cmd) {
        Some(SafetyResult::Warn(
            "检测到包管理器安装命令。请确认安装来源可信。".to_string(),
        ))
    } else {
        None
    }
}

/// Unix/bash 安全检查（参考 bashSecurity.ts）
pub fn check_command_safety_unix(cmd: &str) -> SafetyResult {
    let trimmed = cmd.trim();

    if trimmed.is_empty() {
        return SafetyResult::Block("命令为空。".to_string());
    }

    // Block 类（Unix 特定 + 通用）
    let block_checks: &[fn(&str) -> Option<SafetyResult>] = &[
        check_control_chars,
        check_reverse_shell,
        check_encoding,
        check_eval,     // Unix 特定：eval/source
        check_unc_path, // 通用
        check_dangerous_variables,
        check_obfuscated_flags,
    ];

    for check in block_checks {
        if let Some(result) = check(trimmed) {
            return result;
        }
    }

    // Warn 类（Unix 特定 + 通用）
    let warn_checks: &[fn(&str) -> Option<SafetyResult>] = &[
        check_long_running,
        check_sleep,
        check_node_modules,
        check_command_substitution,
        check_sudo,            // Unix 特定
        check_package_install, // Unix 特定
    ];

    let mut warnings = Vec::new();
    for check in warn_checks {
        if let Some(SafetyResult::Warn(msg)) = check(trimmed) {
            warnings.push(msg);
        }
    }

    if !warnings.is_empty() {
        SafetyResult::Warn(warnings.join("\n"))
    } else {
        SafetyResult::Safe
    }
}

/// Windows/PowerShell 安全检查
pub fn check_command_safety_windows(cmd: &str) -> SafetyResult {
    let trimmed = cmd.trim();

    if trimmed.is_empty() {
        return SafetyResult::Block("命令为空。".to_string());
    }

    // Block 类（Windows 特定 + 通用）
    let block_checks: &[fn(&str) -> Option<SafetyResult>] = &[
        check_control_chars,
        check_reverse_shell,
        check_encoding,
        check_encoded_command,
        check_download_utilities,
        check_com_object,
        check_scheduled_task,
        check_runas,
        check_wmi_invoke,
        check_unc_path,
        check_dangerous_cmdlet,
        check_dangerous_variables,
        check_obfuscated_flags,
    ];

    for check in block_checks {
        if let Some(result) = check(trimmed) {
            return result;
        }
    }

    // Warn 类（Windows 特定 + 通用）
    let warn_checks: &[fn(&str) -> Option<SafetyResult>] = &[
        check_long_running,
        check_sleep,
        check_node_modules,
        check_command_substitution,
        check_module_loading,
        check_dotnet_method,
        check_alias_manipulation,
        check_new_object_typename,
    ];

    let mut warnings = Vec::new();
    for check in warn_checks {
        if let Some(SafetyResult::Warn(msg)) = check(trimmed) {
            warnings.push(msg);
        }
    }

    if !warnings.is_empty() {
        SafetyResult::Warn(warnings.join("\n"))
    } else {
        SafetyResult::Safe
    }
}

// --- Unix/bash 只读命令白名单 ---

pub const READONLY_UNIX_COMMANDS: &[&str] = &[
    // 文件系统读取
    "ls",
    "cat",
    "head",
    "tail",
    "less",
    "more",
    "file",
    "stat",
    "wc",
    "realpath",
    "readlink",
    "basename",
    "dirname",
    // 文本处理（只读）
    "grep",
    "egrep",
    "fgrep",
    "rg",
    "awk",
    "sed",
    "cut",
    "sort",
    "uniq",
    "tr",
    "tee",
    "xargs",
    // 系统信息
    "echo",
    "printf",
    "pwd",
    "env",
    "printenv",
    "which",
    "whereis",
    "whoami",
    "id",
    "uname",
    "date",
    "cal",
    "uptime",
    "df",
    "du",
    "free",
    "ps",
    "top",
    "htop",
    "lsof",
    "fuser",
    "hostname",
    "arch",
    "nproc",
    // 网络信息（只读）
    "ifconfig",
    "ip",
    "ss",
    "netstat",
    "ping",
    "traceroute",
    "dig",
    "nslookup",
    "host",
    "curl",
    "wget",
    // 版本控制（只读）
    "git",
    "gh",
    // 其他只读
    "tree",
    "find",
    "locate",
    "man",
    "info",
    "help",
    "diff",
    "cmp",
    "md5sum",
    "sha256sum",
    "tar",
    "gzip",
    "gunzip",
    "zip",
    "unzip",
];
