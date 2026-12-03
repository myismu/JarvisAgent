//! # shell_env.rs — 统一子进程环境与 PATH 刷新层
//!
//! 为前后台 `RunCommand`（及后续其他子进程入口）提供最新、去重、无脏项的 `PATH`，
//! 解决 GUI 进程继承旧环境快照或非登录 Shell 跳过 profile 导致找不到 `cargo` 等工具链的问题。
//!
//! ## Key Exports
//! - `build_subprocess_path()`: 构造合并刷新后的子进程 `PATH`（`OsString`）
//! - `apply_subprocess_env()`: 将最新 `PATH` 注入 `tokio::process::Command`
//! - `subprocess_path_dirs()`: 返回当前可信系统/用户 `PATH` 拆分后的目录列表（供路径分析层复用）
//! - `is_path_in_system_path()`: 判断外部目录或可执行文件是否已位于系统/用户可信 `PATH` 内
//! - `expand_windows_env_vars()`: 展开 Windows 注册表 `REG_EXPAND_SZ` 中的 `%VAR%` 引用
//!
//! ## Dependencies
//! - External: `tokio`, `winreg` (仅 Windows)
//!
//! ## Constraints
//! - Windows 下实时读取 `HKCU` 与 `HKLM` 注册表（毫秒级），安装工具链后无需重启应用即可生效
//! - 非 Windows 下仅在首次调用时通过登录 Shell 探测一次并缓存，且带 2 秒超时兜底，绝不阻塞启动

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// 供 `tokio::process::Command` 挂接的统一入口：注入最新合并的 `PATH`。
///
/// 相当于 Java 中在 `ProcessBuilder.environment().put("PATH", ...)` 前做一层统一刷新，
/// 确保前台（`execution.rs`）和后台（`background.rs`）看到的工具链环境完全一致。
pub fn apply_subprocess_env(cmd: &mut tokio::process::Command) {
    if let Some(path) = build_subprocess_path() {
        cmd.env("PATH", path);
    }
}

/// 构造刷新并去重后的子进程 `PATH`。
///
/// 合并优先级（先出现优先，不抢占用户已有顺序）：
/// 1. 当前进程已有 `PATH`（保留开发终端/调试器临时注入的虚拟环境或工具版本）；
/// 2. Windows 实时读取注册表用户级 `Path` → 系统级 `Path`；非 Windows 读取登录 Shell 探测结果；
/// 3. 常见本机用户级工具链目录末尾兜底（仅当目录实际存在且尚未出现时追加）。
pub fn build_subprocess_path() -> Option<OsString> {
    let dirs = subprocess_path_dirs();
    if dirs.is_empty() {
        return None;
    }
    std::env::join_paths(&dirs).ok()
}

/// 返回当前可信系统/用户 `PATH` 中的全部目录列表（已清洗空项、剥离引号并去重）。
///
/// 同时服务于两处：
/// 1. `build_subprocess_path()` 拼接子进程 `PATH`；
/// 2. `shell_tools::path_analysis` 判断某外部工具链目录/可执行文件是否本就位于系统 `PATH` 内
///    （已在系统 `PATH` 内的目录不扩大攻击面，免除冗余的 `external_toolchain` 确认弹卡）。
pub fn subprocess_path_dirs() -> Vec<PathBuf> {
    let mut raw_sources: Vec<String> = Vec::new();

    // 1. 当前进程环境中的 PATH（优先保留）
    if let Some(current) = std::env::var_os("PATH") {
        raw_sources.push(current.to_string_lossy().into_owned());
    }

    // 2. 平台级最新用户/系统 PATH
    #[cfg(windows)]
    {
        if let Some(user_path) = read_windows_registry_path_user() {
            raw_sources.push(expand_windows_env_vars(&user_path));
        }
        if let Some(machine_path) = read_windows_registry_path_machine() {
            raw_sources.push(expand_windows_env_vars(&machine_path));
        }
    }
    #[cfg(not(windows))]
    {
        if let Some(login_path) = cached_unix_login_path() {
            raw_sources.push(login_path.to_string());
        }
    }

    // 3. 常见用户工具链目录末尾兜底（仅当目录真实存在时参与合并，不抢占前面顺序）
    let fallback_dirs = detect_existing_fallback_toolchain_dirs();
    let sep = if cfg!(windows) { ';' } else { ':' };
    if !fallback_dirs.is_empty() {
        let joined = fallback_dirs
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(&sep.to_string());
        raw_sources.push(joined);
    }

    let refs: Vec<&str> = raw_sources.iter().map(String::as_str).collect();
    merge_path_entries(&refs, sep, cfg!(windows))
        .into_iter()
        .map(PathBuf::from)
        .collect()
}

/// 判断目标路径（目录或可执行文件）是否已落在可信系统/用户 `PATH` 目录集合内。
///
/// 安全约束：刻意采用**精确目录相等**（而不是任意前缀子目录匹配）：
/// - 若 `is_executable_file = false`（例如 `PATH` 赋值中的目录条目）：要求该目录本身与某条 `PATH` 目录相等；
/// - 若 `is_executable_file = true`（例如段首可执行文件 `C:\...\bin\cargo.exe`）：要求其直接父目录与某条 `PATH` 目录相等。
///
/// 这样即便用户的 `PATH` 里意外包含较宽的目录（如 `D:\`），也不会把其下任意深层目录一并当成可信工具链。
pub fn is_path_in_system_path(
    target_path: &Path,
    is_executable_file: bool,
    path_dirs: &[PathBuf],
) -> bool {
    let dir_to_check = if is_executable_file {
        match target_path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent,
            _ => return false,
        }
    } else {
        target_path
    };
    let target_key = normalize_dir_compare_key(dir_to_check, cfg!(windows));
    if target_key.is_empty() {
        return false;
    }
    path_dirs
        .iter()
        .any(|dir| normalize_dir_compare_key(dir, cfg!(windows)) == target_key)
}

/// 合并多份 PATH 字符串：按分隔符拆段、去空白与首尾双引号、去重并保持首次出现顺序。
///
/// 为什么要剥除单段首尾双引号：Windows 注册表偶尔会出现 `"C:\Program Files\..."` 写法，
/// Git Bash（MSYS2）将 Windows `PATH` 转换为 POSIX `PATH` 时，带引号的条目容易导致找不到可执行文件。
pub fn merge_path_entries(sources: &[&str], sep: char, case_insensitive: bool) -> Vec<String> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut merged: Vec<String> = Vec::new();

    for source in sources {
        for raw_entry in source.split(sep) {
            let cleaned = raw_entry.trim().trim_matches('"').trim();
            if cleaned.is_empty() {
                continue;
            }
            let key = normalize_dir_compare_key(Path::new(cleaned), case_insensitive);
            if key.is_empty() {
                continue;
            }
            if seen.insert(key) {
                merged.push(cleaned.to_string());
            }
        }
    }

    merged
}

/// 展开 Windows 风格的 `%VAR%` 环境变量引用（大小写不敏感，未找到时原样保留）。
pub fn expand_windows_env_vars(raw: &str) -> String {
    expand_windows_env_vars_with(raw, lookup_env_case_insensitive)
}

/// 可注入查找器的纯函数版本（方便在任意平台上做单元测试，不依赖真实环境变量）。
pub fn expand_windows_env_vars_with<F>(raw: &str, mut lookup: F) -> String
where
    F: FnMut(&str) -> Option<String>,
{
    let mut out = String::with_capacity(raw.len());
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        if chars[i] == '%' {
            // 向后找配对的闭合 '%'，中间只允许合法环境变量名字符（不允许空白/路径分隔符）
            let mut j = i + 1;
            while j < chars.len()
                && (chars[j].is_ascii_alphanumeric()
                    || matches!(chars[j], '_' | '(' | ')' | '-' | '.'))
            {
                j += 1;
            }
            if j > i + 1 && j < chars.len() && chars[j] == '%' {
                let var_name: String = chars[i + 1..j].iter().collect();
                if let Some(val) = lookup(&var_name) {
                    out.push_str(&val);
                    i = j + 1;
                    continue;
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }

    out
}

/// 大小写不敏感地读取进程环境变量（Windows 注册表常写 `%SystemRoot%` 而进程里是 `SYSTEMROOT`）。
fn lookup_env_case_insensitive(name: &str) -> Option<String> {
    if let Ok(val) = std::env::var(name) {
        return Some(val);
    }
    std::env::vars_os().find_map(|(k, v)| {
        if k.to_string_lossy().eq_ignore_ascii_case(name) {
            Some(v.to_string_lossy().into_owned())
        } else {
            None
        }
    })
}

/// 规范化目录比较键：剥离 `\\?\` 长路径前缀、统一分隔符、去除尾部斜杠（保留盘符根如 `c:/` 与 `/`）。
fn normalize_dir_compare_key(path: &Path, case_insensitive: bool) -> String {
    let raw = path.to_string_lossy();
    let stripped = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
    let unified = stripped.replace('\\', "/");
    let trimmed = unified.trim_end_matches('/');
    let key = if trimmed.is_empty() {
        if unified.starts_with('/') {
            "/".to_string()
        } else {
            String::new()
        }
    } else if trimmed.len() == 2 && trimmed.as_bytes()[1] == b':' {
        // Windows 盘符根（如 `C:/`）不能剥成 `C:`，两者语义不同
        format!("{}/", trimmed)
    } else {
        trimmed.to_string()
    };
    if case_insensitive {
        key.to_lowercase()
    } else {
        key
    }
}

/// 探测本机常见用户级工具链目录（仅返回磁盘上实际存在的目录）。
fn detect_existing_fallback_toolchain_dirs() -> Vec<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    #[cfg(windows)]
    {
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            let home = PathBuf::from(profile);
            candidates.push(home.join(".cargo").join("bin"));
            candidates.push(home.join(".local").join("bin"));
        }
        if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
            candidates.push(PathBuf::from(local_app_data).join("pnpm"));
        }
    }
    #[cfg(not(windows))]
    {
        if let Some(home) = std::env::var_os("HOME") {
            let home = PathBuf::from(home);
            candidates.push(home.join(".cargo").join("bin"));
            candidates.push(home.join(".local").join("bin"));
        }
    }
    candidates.into_iter().filter(|p| p.is_dir()).collect()
}

/// Windows：读取注册表用户级 `HKCU\Environment\Path`。
#[cfg(windows)]
fn read_windows_registry_path_user() -> Option<String> {
    use winreg::enums::{HKEY_CURRENT_USER, KEY_READ};
    use winreg::RegKey;

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let env = hkcu.open_subkey_with_flags("Environment", KEY_READ).ok()?;
    env.get_value::<String, _>("Path").ok()
}

/// Windows：读取注册表系统级 `HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Environment\Path`。
#[cfg(windows)]
fn read_windows_registry_path_machine() -> Option<String> {
    use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ};
    use winreg::RegKey;

    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    let env = hklm
        .open_subkey_with_flags(
            r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment",
            KEY_READ,
        )
        .ok()?;
    env.get_value::<String, _>("Path").ok()
}

/// 非 Windows：通过登录 Shell 探测一次用户 profile 里的 `PATH` 并缓存在进程级 `OnceLock` 中。
///
/// 为什么加 2 秒超时：某些用户的 `.zshrc`/`.bashrc` 可能在非 TTY 下卡住，不能拖慢工具调用。
#[cfg(not(windows))]
fn cached_unix_login_path() -> Option<&'static str> {
    use std::process::{Command, Stdio};
    use std::sync::OnceLock;
    use std::time::{Duration, Instant};

    static LOGIN_PATH: OnceLock<Option<String>> = OnceLock::new();
    LOGIN_PATH
        .get_or_init(|| {
            let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_string());
            let mut child = Command::new(shell)
                .args(["-lc", "printf '%s' \"$PATH\""])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .ok()?;

            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                match child.try_wait() {
                    Ok(Some(status)) => {
                        if !status.success() {
                            return None;
                        }
                        let output = child.wait_with_output().ok()?;
                        let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
                        return if text.is_empty() { None } else { Some(text) };
                    }
                    Ok(None) => {
                        if Instant::now() >= deadline {
                            let _ = child.kill();
                            let _ = child.wait();
                            return None;
                        }
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    Err(_) => return None,
                }
            }
        })
        .as_deref()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_windows_env_vars_and_keeps_unknown_literal() {
        let expanded = expand_windows_env_vars_with(
            r"%SystemRoot%\system32;%USERPROFILE%\.cargo\bin;%UNKNOWN_VAR%\bin",
            |name| match name.to_ascii_uppercase().as_str() {
                "SYSTEMROOT" => Some(r"C:\Windows".to_string()),
                "USERPROFILE" => Some(r"C:\Users\沐".to_string()),
                _ => None,
            },
        );
        assert_eq!(
            expanded,
            r"C:\Windows\system32;C:\Users\沐\.cargo\bin;%UNKNOWN_VAR%\bin"
        );
    }

    #[test]
    fn merges_and_deduplicates_paths_preserving_order() {
        let merged = merge_path_entries(
            &[
                r#"C:\Users\沐\.cargo\bin;;"C:\Program Files\Git\cmd""#,
                r#"c:\users\沐\.cargo\bin\;C:\Windows\System32;C:\Program Files\Git\cmd\"#,
            ],
            ';',
            true,
        );
        assert_eq!(
            merged,
            vec![
                r"C:\Users\沐\.cargo\bin".to_string(),
                r"C:\Program Files\Git\cmd".to_string(),
                r"C:\Windows\System32".to_string(),
            ]
        );
    }

    #[test]
    fn checks_system_path_with_exact_directory_match() {
        let dirs = vec![
            PathBuf::from(r"C:\Users\沐\.rustup\toolchains\stable\bin"),
            PathBuf::from(r"C:\Windows\System32"),
        ];
        // 目录本身命中
        assert!(is_path_in_system_path(
            Path::new(r"C:\Users\沐\.rustup\toolchains\stable\bin\"),
            false,
            &dirs
        ));
        // 可执行文件的直接父目录命中
        assert!(is_path_in_system_path(
            Path::new(r"C:\Users\沐\.rustup\toolchains\stable\bin\cargo.exe"),
            true,
            &dirs
        ));
        // 更深层子目录不能靠前缀蒙混过关
        assert!(!is_path_in_system_path(
            Path::new(r"C:\Windows\System32\evil\tool.exe"),
            true,
            &dirs
        ));
        // 未在 PATH 中的外部目录返回 false
        assert!(!is_path_in_system_path(
            Path::new(r"E:\CustomTools\bin"),
            false,
            &dirs
        ));
    }

    #[test]
    fn subprocess_path_is_available() {
        let dirs = subprocess_path_dirs();
        assert!(!dirs.is_empty(), "应至少解析出当前进程的系统 PATH 目录");
    }
}
