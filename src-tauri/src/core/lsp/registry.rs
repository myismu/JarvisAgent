//! # core/lsp/registry.rs — 支持语言矩阵与三级二进制探测
//!
//! 支持第一期（TypeScript / Rust / Python）与第二期（Java / Go / C++）共 6 种语言，
//! 查找优先级：
//! 1. 用户在设置中显式指定的 `customPath`；
//! 2. 用户本机全局 `PATH` 中的可执行文件；
//! 3. JarvisAgent 受管私有目录 `data/lsp/<lang>/`。
//!
//! 其中 Java（`jdtls`）额外支持：
//! - 独立的 `javaHome` 路径覆盖（系统默认 `JAVA_HOME` 可继续指向 JDK 8/11 跑老项目，`jdtls` 单独用 JDK 17+ 启动）；
//! - 可选 `jvmMaxMemoryMb`（`-Xmx` 上限，默认 1024 MB）；
//! - 按项目路径 SHA-256 哈希隔离 `-data` 索引目录，防止多项目互相污染缓存。

use crate::infra::config::app_config::LspSettings;
use crate::infra::config::data_paths;
use crate::infra::shell_command::NoWindow;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};
use ts_rs::TS;

/// Java (`jdtls`) 默认 JVM 最大堆内存（MB）
pub const DEFAULT_JAVA_JVM_MAX_MEMORY_MB: u32 = 1024;
/// `jdtls` 运行所需的最低 JDK 主版本号
pub const MIN_JDTLS_JDK_MAJOR: u32 = 17;

/// 支持的 LSP 语言枚举
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LspLanguage {
    TypeScript,
    Rust,
    Python,
    Java,
    Go,
    Cpp,
}

/// 二进制探测来源
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BinarySource {
    Custom,
    SystemPath,
    Managed,
}

/// 解析后的可启动 Server 命令
#[derive(Debug, Clone)]
pub struct ResolvedLspServer {
    pub language: LspLanguage,
    pub program: String,
    pub args: Vec<String>,
    pub source: BinarySource,
}

/// 单个语言的环境探测结果（供设置页展示）
#[derive(Debug, Clone)]
pub struct LanguageProbe {
    pub language: LspLanguage,
    pub status: String, // "ready_custom" | "ready_system" | "ready_managed" | "missing" | "missing_runtime"
    pub binary_path: Option<String>,
    pub managed_size_bytes: u64,
    pub runtime_hint: Option<String>,
}

/// 路径实时校验与识别结果（由 `validate_lsp_path` 与 `save_lsp_settings` 共同复用）
#[derive(Debug, Clone, Serialize, TS, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct LspPathValidation {
    /// 是否允许保存（`"ok"` 与 `"warning"` 为 `true`，`"error"` 为 `false`）
    pub valid: bool,
    /// `"ok"` | `"warning"` | `"error"`
    pub level: String,
    /// 面向用户的中文校验说明
    pub message: String,
    /// 可选：从命令行探针或文件结构中识别出的版本/指纹摘要
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub detected_version: Option<String>,
}

impl LspPathValidation {
    fn ok(message: impl Into<String>, detected_version: Option<String>) -> Self {
        Self {
            valid: true,
            level: "ok".to_string(),
            message: message.into(),
            detected_version,
        }
    }

    fn warning(message: impl Into<String>, detected_version: Option<String>) -> Self {
        Self {
            valid: true,
            level: "warning".to_string(),
            message: message.into(),
            detected_version,
        }
    }

    fn error(message: impl Into<String>, detected_version: Option<String>) -> Self {
        Self {
            valid: false,
            level: "error".to_string(),
            message: message.into(),
            detected_version,
        }
    }
}

/// Java 运行时探测结果
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JavaRuntimeProbe {
    /// 找到满足 >= 17 的 JDK
    Ready { java_bin: PathBuf, major: u32 },
    /// 找到 JDK 但版本低于 17
    TooOld { java_bin: PathBuf, major: u32 },
    /// 用户显式填写了 `javaHome` 但路径无效或无法执行
    InvalidCustomPath(String),
    /// 未检测到任何可用 JDK
    Missing,
}

impl LspLanguage {
    pub fn all() -> &'static [LspLanguage] {
        &[
            LspLanguage::TypeScript,
            LspLanguage::Rust,
            LspLanguage::Python,
            LspLanguage::Java,
            LspLanguage::Go,
            LspLanguage::Cpp,
        ]
    }

    pub fn id(self) -> &'static str {
        match self {
            LspLanguage::TypeScript => "typescript",
            LspLanguage::Rust => "rust",
            LspLanguage::Python => "python",
            LspLanguage::Java => "java",
            LspLanguage::Go => "go",
            LspLanguage::Cpp => "cpp",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            LspLanguage::TypeScript => "TypeScript / JavaScript",
            LspLanguage::Rust => "Rust",
            LspLanguage::Python => "Python",
            LspLanguage::Java => "Java",
            LspLanguage::Go => "Go",
            LspLanguage::Cpp => "C / C++",
        }
    }

    pub fn server_name(self) -> &'static str {
        match self {
            LspLanguage::TypeScript => "typescript-language-server",
            LspLanguage::Rust => "rust-analyzer",
            LspLanguage::Python => "basedpyright-langserver",
            LspLanguage::Java => "jdtls",
            LspLanguage::Go => "gopls",
            LspLanguage::Cpp => "clangd",
        }
    }

    pub fn lsp_language_id(self, path: &Path) -> &'static str {
        match self {
            LspLanguage::TypeScript => {
                let ext = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                match ext.as_str() {
                    "tsx" => "typescriptreact",
                    "jsx" => "javascriptreact",
                    "js" | "mjs" | "cjs" => "javascript",
                    _ => "typescript",
                }
            }
            LspLanguage::Rust => "rust",
            LspLanguage::Python => "python",
            LspLanguage::Java => "java",
            LspLanguage::Go => "go",
            LspLanguage::Cpp => {
                let ext = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if ext == "c" {
                    "c"
                } else {
                    "cpp"
                }
            }
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        match id.trim().to_ascii_lowercase().as_str() {
            "typescript" | "ts" | "javascript" | "js" => Some(LspLanguage::TypeScript),
            "rust" | "rs" => Some(LspLanguage::Rust),
            "python" | "py" => Some(LspLanguage::Python),
            "java" => Some(LspLanguage::Java),
            "go" | "golang" => Some(LspLanguage::Go),
            "cpp" | "c" | "c++" | "cxx" | "cc" => Some(LspLanguage::Cpp),
            _ => None,
        }
    }

    pub fn from_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "ts" | "tsx" | "mts" | "cts" | "js" | "jsx" | "mjs" | "cjs" => {
                Some(LspLanguage::TypeScript)
            }
            "rs" => Some(LspLanguage::Rust),
            "py" | "pyi" => Some(LspLanguage::Python),
            "java" => Some(LspLanguage::Java),
            "go" => Some(LspLanguage::Go),
            "c" | "h" | "cpp" | "cc" | "cxx" | "hpp" | "hh" | "hxx" => Some(LspLanguage::Cpp),
            _ => None,
        }
    }

    pub fn default_args(self) -> Vec<String> {
        match self {
            LspLanguage::TypeScript => vec!["--stdio".to_string()],
            LspLanguage::Rust => vec![],
            LspLanguage::Python => vec!["--stdio".to_string()],
            LspLanguage::Java => vec![],
            LspLanguage::Go => vec![],
            LspLanguage::Cpp => vec!["--background-index".to_string()],
        }
    }

    /// 受管私有安装目录：`data/lsp/<lang>/`
    pub fn managed_dir(self) -> Option<PathBuf> {
        data_paths::try_data_root().map(|root| root.join(data_paths::DIR_LSP).join(self.id()))
    }

    /// 受管目录中预期的可执行文件路径（Java 受管目录通过 `find_jdtls_launcher_jar` 单独识别）
    pub fn managed_binary_candidates(self) -> Vec<PathBuf> {
        let Some(dir) = self.managed_dir() else {
            return Vec::new();
        };
        match self {
            LspLanguage::TypeScript => {
                #[cfg(windows)]
                {
                    vec![
                        dir.join("node_modules")
                            .join(".bin")
                            .join("typescript-language-server.cmd"),
                        dir.join("node_modules")
                            .join(".bin")
                            .join("typescript-language-server"),
                    ]
                }
                #[cfg(not(windows))]
                {
                    vec![dir
                        .join("node_modules")
                        .join(".bin")
                        .join("typescript-language-server")]
                }
            }
            LspLanguage::Rust => {
                #[cfg(windows)]
                {
                    vec![dir.join("rust-analyzer.exe")]
                }
                #[cfg(not(windows))]
                {
                    vec![dir.join("rust-analyzer")]
                }
            }
            LspLanguage::Python => {
                #[cfg(windows)]
                {
                    vec![
                        dir.join("venv")
                            .join("Scripts")
                            .join("basedpyright-langserver.exe"),
                        dir.join("venv")
                            .join("Scripts")
                            .join("pyright-langserver.exe"),
                    ]
                }
                #[cfg(not(windows))]
                {
                    vec![
                        dir.join("venv").join("bin").join("basedpyright-langserver"),
                        dir.join("venv").join("bin").join("pyright-langserver"),
                    ]
                }
            }
            LspLanguage::Java => find_jdtls_launcher_jar(&dir).into_iter().collect(),
            LspLanguage::Go => {
                #[cfg(windows)]
                {
                    vec![dir.join("gopls.exe")]
                }
                #[cfg(not(windows))]
                {
                    vec![dir.join("gopls")]
                }
            }
            LspLanguage::Cpp => {
                #[cfg(windows)]
                {
                    vec![dir.join("bin").join("clangd.exe"), dir.join("clangd.exe")]
                }
                #[cfg(not(windows))]
                {
                    vec![dir.join("bin").join("clangd"), dir.join("clangd")]
                }
            }
        }
    }

    /// 系统 PATH 中可匹配的候选命令名
    fn system_command_candidates(self) -> &'static [&'static str] {
        match self {
            LspLanguage::TypeScript => &["typescript-language-server"],
            LspLanguage::Rust => &["rust-analyzer"],
            LspLanguage::Python => &["basedpyright-langserver", "pyright-langserver"],
            LspLanguage::Java => &["jdtls"],
            LspLanguage::Go => &["gopls"],
            LspLanguage::Cpp => &["clangd"],
        }
    }
}

/// 在 `jdtls` 安装目录中查找 Eclipse Equinox 启动器 JAR（`plugins/org.eclipse.equinox.launcher_*.jar`）。
pub fn find_jdtls_launcher_jar(java_dir: &Path) -> Option<PathBuf> {
    let plugins = java_dir.join("plugins");
    let entries = std::fs::read_dir(&plugins).ok()?;
    let mut matches: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.file_name().and_then(|n| n.to_str()).is_some_and(|name| {
                    name.starts_with("org.eclipse.equinox.launcher_") && name.ends_with(".jar")
                })
        })
        .collect();
    matches.sort();
    matches.pop()
}

/// 选择对应操作系统的 `jdtls` 配置目录（`config_win` / `config_mac` / `config_linux`）。
fn jdtls_platform_config_dir(java_dir: &Path) -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        java_dir.join("config_win")
    }
    #[cfg(target_os = "macos")]
    {
        #[cfg(target_arch = "aarch64")]
        {
            let arm = java_dir.join("config_mac_arm");
            if arm.is_dir() {
                return arm;
            }
        }
        java_dir.join("config_mac")
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        java_dir.join("config_linux")
    }
}

/// 为指定项目工作区生成独立的 `jdtls -data` 索引缓存目录（按路径 SHA-256 前 16 位哈希隔离）。
pub fn jdtls_workspace_data_dir(base_java_dir: &Path, workspace_root: Option<&Path>) -> PathBuf {
    let ws_key = match workspace_root {
        Some(ws) => {
            let normalized = ws.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
            let mut hasher = Sha256::new();
            hasher.update(normalized.as_bytes());
            let digest = hasher.finalize();
            let mut hex = String::with_capacity(16);
            for byte in digest.iter().take(8) {
                hex.push_str(&format!("{:02x}", byte));
            }
            hex
        }
        None => "default".to_string(),
    };
    base_java_dir.join("workspaces").join(ws_key)
}

/// 组装受管 `jdtls` 的 `java` 启动参数（纯函数，便于单元测试校验 `-Xmx` 与 `-data` 隔离）。
pub fn build_jdtls_managed_args(
    java_dir: &Path,
    launcher_jar: &Path,
    workspace_root: Option<&Path>,
    jvm_max_memory_mb: u32,
) -> Vec<String> {
    let mem_mb = jvm_max_memory_mb.clamp(512, 16384);
    let config_dir = jdtls_platform_config_dir(java_dir);
    let data_dir = jdtls_workspace_data_dir(java_dir, workspace_root);
    vec![
        "-Declipse.application=org.eclipse.jdt.ls.core.id1".to_string(),
        "-Dosgi.bundles.defaultStartLevel=4".to_string(),
        "-Declipse.product=org.eclipse.jdt.ls.core.product".to_string(),
        "-Dlog.level=ERROR".to_string(),
        format!("-Xmx{}m", mem_mb),
        "--add-modules=ALL-SYSTEM".to_string(),
        "--add-opens".to_string(),
        "java.base/java.util=ALL-UNNAMED".to_string(),
        "--add-opens".to_string(),
        "java.base/java.lang=ALL-UNNAMED".to_string(),
        "-jar".to_string(),
        launcher_jar.to_string_lossy().into_owned(),
        "-configuration".to_string(),
        config_dir.to_string_lossy().into_owned(),
        "-data".to_string(),
        data_dir.to_string_lossy().into_owned(),
    ]
}

/// 组装外部 `jdtls` 包装脚本（系统 PATH 或自定义脚本）的启动参数。
fn build_jdtls_wrapper_args(workspace_root: Option<&Path>, jvm_max_memory_mb: u32) -> Vec<String> {
    let mem_mb = jvm_max_memory_mb.clamp(512, 16384);
    let mut args = vec![format!("--jvm-arg=-Xmx{}m", mem_mb)];
    if let Some(java_dir) = LspLanguage::Java.managed_dir() {
        let data_dir = jdtls_workspace_data_dir(&java_dir, workspace_root);
        let _ = std::fs::create_dir_all(&data_dir);
        args.push("-data".to_string());
        args.push(data_dir.to_string_lossy().into_owned());
    }
    args
}

/// 从 `java -version` 的输出文本中解析主版本号。
///
/// 兼容新旧两种格式：
/// - 旧版 JDK 8 及以下：`java version "1.8.0_391"` → `Some(8)`
/// - 新版 JDK 9 及以上：`openjdk version "17.0.10"` / `"21.0.2-ea"` / `"23"` → `Some(17)` / `Some(21)` / `Some(23)`
pub fn parse_java_major_version(output: &str) -> Option<u32> {
    for line in output.lines() {
        let Some(first_quote) = line.find('"') else {
            continue;
        };
        let rest = &line[first_quote + 1..];
        let Some(end_quote) = rest.find('"') else {
            continue;
        };
        let ver = rest[..end_quote].trim();
        let mut parts = ver
            .split(|c: char| !c.is_ascii_digit())
            .filter(|s| !s.is_empty());
        let first = parts.next()?.parse::<u32>().ok()?;
        if first == 1 {
            if let Some(second) = parts.next().and_then(|s| s.parse::<u32>().ok()) {
                return Some(second);
            }
        }
        return Some(first);
    }
    None
}

/// 将用户填写的 JDK 根目录、`bin` 目录或 `java(.exe)` 路径规范化为可执行的 `java` 文件路径。
fn normalize_java_binary_path(raw: &str) -> Option<PathBuf> {
    let p = PathBuf::from(raw.trim().trim_matches('"'));
    if p.is_file() {
        return Some(p);
    }
    if p.is_dir() {
        #[cfg(windows)]
        let candidates = [p.join("bin").join("java.exe"), p.join("java.exe")];
        #[cfg(not(windows))]
        let candidates = [p.join("bin").join("java"), p.join("java")];

        for c in candidates {
            if c.is_file() {
                return Some(c);
            }
        }
    }
    None
}

enum ProbeCommandOutcome {
    Exited(Output),
    TimedOut,
    SpawnFailed(String),
}

/// 带超时保护的轻量命令行探测（避免用户误选常驻进程或卡死脚本时永久阻塞）。
fn run_command_output_with_timeout(
    program: &Path,
    args: &[&str],
    timeout: Duration,
) -> ProbeCommandOutcome {
    let mut child = match Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .no_window()
        .spawn()
    {
        Ok(c) => c,
        Err(e) => return ProbeCommandOutcome::SpawnFailed(e.to_string()),
    };

    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_status)) => {
                return match child.wait_with_output() {
                    Ok(out) => ProbeCommandOutcome::Exited(out),
                    Err(e) => ProbeCommandOutcome::SpawnFailed(e.to_string()),
                };
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return ProbeCommandOutcome::TimedOut;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return ProbeCommandOutcome::SpawnFailed(e.to_string());
            }
        }
    }
}

fn query_java_major_version(java_bin: &Path) -> Option<u32> {
    let ProbeCommandOutcome::Exited(output) =
        run_command_output_with_timeout(java_bin, &["-version"], Duration::from_secs(4))
    else {
        return None;
    };
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_java_major_version(&stderr).or_else(|| parse_java_major_version(&stdout))
}

/// 校验文件是否具备当前平台的可执行形态（不拉起进程，供探测与保存共用）。
fn is_runnable_file_for_platform(path: &Path, allow_python_script: bool) -> bool {
    if !path.is_file() {
        return false;
    }
    #[cfg(windows)]
    {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();
        if matches!(ext.as_str(), "exe" | "cmd" | "bat" | "com") {
            return true;
        }
        allow_python_script && ext == "py"
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();
        if matches!(
            ext.as_str(),
            "txt" | "md" | "json" | "yaml" | "yml" | "zip" | "tar" | "gz" | "jar" | "class"
        ) {
            return false;
        }
        if allow_python_script && ext == "py" {
            return true;
        }
        path.metadata()
            .map(|m| m.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
}

/// 快速结构校验（不启动子进程）：判定用户指定的 `customPath` 在磁盘形态上是否合法。
fn validate_custom_path_structure(language: LspLanguage, path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Err(format!("路径不存在（{}）", path.display()));
    }
    if language == LspLanguage::Java {
        if path.is_dir() {
            if find_jdtls_launcher_jar(path).is_none() {
                return Err(
                    "该目录不是有效的 jdtls 解压目录（缺少 plugins/org.eclipse.equinox.launcher_*.jar）"
                        .to_string(),
                );
            }
            let cfg_dir = jdtls_platform_config_dir(path);
            if !cfg_dir.is_dir() {
                let name = cfg_dir
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("config");
                return Err(format!(
                    "该 jdtls 目录缺少当前系统所需的配置目录（{}）",
                    name
                ));
            }
            return Ok(());
        }
        if path.is_file() {
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase())
                .unwrap_or_default();
            if ext == "jar" {
                let is_launcher = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("org.eclipse.equinox.launcher_"));
                if is_launcher {
                    return Err(
                        "检测到 Equinox 启动器 JAR，请改为选择上层 jdtls 解压根目录（包含 plugins 与 config 目录）"
                            .to_string(),
                    );
                }
                return Err(
                    "不能直接指定 .jar 文件，请选择 jdtls 解压根目录或 jdtls 启动脚本".to_string(),
                );
            }
            if !is_runnable_file_for_platform(path, true) {
                return Err(
                    "所选文件不是可执行的 jdtls 启动脚本，请选择 jdtls 解压根目录或可执行脚本"
                        .to_string(),
                );
            }
            return Ok(());
        }
        return Err("路径既不是有效目录也不是有效文件".to_string());
    }

    if path.is_dir() {
        return Err(format!(
            "所选路径是文件夹而非可执行文件，请选择具体的 {} 可执行程序",
            language.server_name()
        ));
    }
    if !is_runnable_file_for_platform(path, false) {
        #[cfg(windows)]
        return Err("所选文件不是 Windows 可执行程序（需为 .exe / .cmd / .bat）".to_string());
        #[cfg(not(windows))]
        return Err("所选文件不具备可执行权限（需 chmod +x）".to_string());
    }
    Ok(())
}

/// 各语言服务版本探测参数（除 Java 目录模式外）。
fn version_probe_args(language: LspLanguage) -> &'static [&'static str] {
    match language {
        LspLanguage::Go => &["version"],
        LspLanguage::TypeScript
        | LspLanguage::Rust
        | LspLanguage::Python
        | LspLanguage::Cpp
        | LspLanguage::Java => &["--version"],
    }
}

/// 判断版本输出或文件名是否与目标语言服务特征一致。
fn matches_language_server_signature(
    language: LspLanguage,
    file_name: &str,
    version_line: &str,
) -> bool {
    let fname = file_name.to_ascii_lowercase();
    let out = version_line.to_ascii_lowercase();
    match language {
        LspLanguage::TypeScript => {
            out.contains("typescript")
                || (fname.contains("typescript-language-server")
                    && out.chars().any(|c| c.is_ascii_digit()))
        }
        LspLanguage::Rust => out.contains("rust-analyzer") || fname.contains("rust-analyzer"),
        LspLanguage::Python => {
            out.contains("basedpyright")
                || out.contains("pyright")
                || fname.contains("basedpyright")
                || fname.contains("pyright")
        }
        LspLanguage::Go => out.contains("gopls") || fname.contains("gopls"),
        LspLanguage::Cpp => out.contains("clangd") || fname.contains("clangd"),
        LspLanguage::Java => out.contains("jdtls") || fname.contains("jdtls"),
    }
}

/// 提取命令输出中的首行有效摘要并截断过长文本。
fn first_meaningful_line(output: &Output) -> Option<String> {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    stdout
        .lines()
        .chain(stderr.lines())
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|line| {
            let mut chars = line.chars();
            let prefix: String = chars.by_ref().take(120).collect();
            if chars.next().is_some() {
                format!("{}...", prefix)
            } else {
                prefix
            }
        })
}

/// 对设置页填写或选择的路径执行完整校验与指纹识别（前后端单一真源）。
///
/// - `field == "javaHome"`：校验 JDK 根目录或 `java(.exe)`，执行 `java -version` 并要求 >= JDK 17；
/// - `field == "customPath"`：校验自定义 LSP 路径结构与可执行性，并尝试探测版本信息。
pub fn validate_lsp_path(language: LspLanguage, field: &str, raw_path: &str) -> LspPathValidation {
    let cleaned = raw_path.trim().trim_matches('"').trim();
    if cleaned.is_empty() {
        let hint = if field == "javaHome" {
            "留空将自动探测系统 JAVA_HOME 或 PATH 中的 JDK 17+"
        } else {
            "留空将恢复自动探测系统或受管语言服务"
        };
        return LspPathValidation::ok(hint, None);
    }

    if field == "javaHome" {
        if language != LspLanguage::Java {
            return LspPathValidation::error("仅 Java 语言服务支持配置独立 JDK 路径", None);
        }
        let raw = Path::new(cleaned);
        if !raw.exists() {
            return LspPathValidation::error(
                "路径不存在，请选择有效的 JDK 17+ 根目录或 java.exe",
                None,
            );
        }
        let Some(java_bin) = normalize_java_binary_path(cleaned) else {
            return LspPathValidation::error(
                "未在该路径下找到可执行的 java 程序（请选择 JDK 根目录、bin 目录或直接选择 java.exe）",
                None,
            );
        };
        let Some(major) = query_java_major_version(&java_bin) else {
            return LspPathValidation::error(
                "无法执行 java -version 或解析版本号，请确认所选路径是有效的 JDK",
                None,
            );
        };
        let ver_tag = format!("JDK {}", major);
        if major < MIN_JDTLS_JDK_MAJOR {
            return LspPathValidation::error(
                format!(
                    "检测到 {}，jdtls 需要 JDK {} 及以上运行（不影响项目本身使用 JDK 8/11）",
                    ver_tag, MIN_JDTLS_JDK_MAJOR
                ),
                Some(ver_tag),
            );
        }
        return LspPathValidation::ok(
            format!("已识别有效运行时：{}（{}）", ver_tag, java_bin.display()),
            Some(ver_tag),
        );
    }

    if field != "customPath" {
        return LspPathValidation::error(format!("不支持的校验字段: {}", field), None);
    }

    let path = Path::new(cleaned);
    if let Err(err_msg) = validate_custom_path_structure(language, path) {
        return LspPathValidation::error(err_msg, None);
    }

    // Java 自定义路径：目录模式验证完 launcher JAR 与平台配置即完成；脚本模式检查文件名特征
    if language == LspLanguage::Java {
        if path.is_dir() {
            let jar_name = find_jdtls_launcher_jar(path)
                .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()));
            return LspPathValidation::ok(
                match jar_name.as_deref() {
                    Some(name) => format!("已识别有效 jdtls 目录（{}）", name),
                    None => "已识别有效 jdtls 目录".to_string(),
                },
                jar_name,
            );
        }
        let fname = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        if fname.to_ascii_lowercase().contains("jdtls") {
            return LspPathValidation::ok(
                format!("已识别本地 jdtls 启动脚本（{}）", fname),
                Some(fname.to_string()),
            );
        }
        return LspPathValidation::warning(
            format!(
                "文件存在但名称未包含 jdtls 特征（{}），请确认这是有效的 jdtls 启动脚本后再保存",
                fname
            ),
            None,
        );
    }

    // 非 Java 语言：执行带 3 秒超时的轻量版本探测以确认可执行性与程序身份
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    match run_command_output_with_timeout(path, version_probe_args(language), Duration::from_secs(3))
    {
        ProbeCommandOutcome::SpawnFailed(err) => LspPathValidation::error(
            format!("无法执行所选程序（{}），请确认文件完整且与当前系统匹配", err),
            None,
        ),
        ProbeCommandOutcome::TimedOut => LspPathValidation::warning(
            "文件存在，但版本探测超过 3 秒未返回（部分自定义包装脚本可能不支持版本参数），请确认无误后再保存",
            None,
        ),
        ProbeCommandOutcome::Exited(output) => {
            let line = first_meaningful_line(&output);
            if let Some(ref summary) = line {
                if matches_language_server_signature(language, file_name, summary) {
                    return LspPathValidation::ok(
                        format!("已识别：{}", summary),
                        Some(summary.clone()),
                    );
                }
                return LspPathValidation::warning(
                    format!(
                        "程序可执行，但未匹配到 {} 特征（输出：{}），请确认没有选错程序",
                        language.server_name(),
                        summary
                    ),
                    Some(summary.clone()),
                );
            }
            if output.status.success() {
                return LspPathValidation::warning(
                    format!(
                        "程序可执行但未输出版本信息，请确认该文件对应 {}",
                        language.server_name()
                    ),
                    None,
                );
            }
            LspPathValidation::warning(
                format!(
                    "文件存在但版本探测退出码为 {:?}，若为自定义包装脚本请确认无误后再保存",
                    output.status.code()
                ),
                None,
            )
        }
    }
}

/// 探测可供 `jdtls` 使用的 JDK 17+ 运行时（优先级：设置项 `javaHome` > 环境变量 `JAVA_HOME` > `PATH`）。
pub fn probe_java_runtime(settings: &LspSettings) -> JavaRuntimeProbe {
    // 1) 用户在设置页显式配置了 javaHome：严格以此为准并给出精确校验反馈
    if let Some(custom_java) = settings
        .languages
        .get(LspLanguage::Java.id())
        .and_then(|ov| ov.java_home.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let Some(bin) = normalize_java_binary_path(custom_java) else {
            return JavaRuntimeProbe::InvalidCustomPath(custom_java.to_string());
        };
        let Some(major) = query_java_major_version(&bin) else {
            return JavaRuntimeProbe::InvalidCustomPath(custom_java.to_string());
        };
        return if major >= MIN_JDTLS_JDK_MAJOR {
            JavaRuntimeProbe::Ready {
                java_bin: bin,
                major,
            }
        } else {
            JavaRuntimeProbe::TooOld {
                java_bin: bin,
                major,
            }
        };
    }

    // 2) 自动探测候选：JAVA_HOME 优先，其次 PATH 中的 java
    let mut candidates = Vec::new();
    if let Ok(java_home_env) = std::env::var("JAVA_HOME") {
        if let Some(bin) = normalize_java_binary_path(&java_home_env) {
            candidates.push(bin);
        }
    }
    if let Some(bin) = find_in_path("java") {
        if !candidates.contains(&bin) {
            candidates.push(bin);
        }
    }

    let mut fallback_too_old: Option<(PathBuf, u32)> = None;
    for bin in candidates {
        if let Some(major) = query_java_major_version(&bin) {
            if major >= MIN_JDTLS_JDK_MAJOR {
                return JavaRuntimeProbe::Ready {
                    java_bin: bin,
                    major,
                };
            }
            if fallback_too_old.is_none() {
                fallback_too_old = Some((bin, major));
            }
        }
    }

    match fallback_too_old {
        Some((java_bin, major)) => JavaRuntimeProbe::TooOld { java_bin, major },
        None => JavaRuntimeProbe::Missing,
    }
}

fn configured_java_memory_mb(settings: &LspSettings) -> u32 {
    settings
        .languages
        .get(LspLanguage::Java.id())
        .and_then(|ov| ov.jvm_max_memory_mb)
        .unwrap_or(DEFAULT_JAVA_JVM_MAX_MEMORY_MB)
        .clamp(512, 16384)
}

/// 按三级优先级解析指定语言的 LSP Server 命令。
/// `workspace_root` 用于为 Java (`jdtls`) 生成每个项目独立的 `-data` 索引目录。
pub fn resolve_server(
    language: LspLanguage,
    settings: &LspSettings,
    workspace_root: Option<&Path>,
) -> Option<ResolvedLspServer> {
    if !settings.enabled {
        return None;
    }
    if let Some(ov) = settings.languages.get(language.id()) {
        if !ov.enabled {
            return None;
        }
        if let Some(ref custom) = ov.custom_path {
            let trimmed = custom.trim().trim_matches('"').trim();
            if !trimmed.is_empty()
                && validate_custom_path_structure(language, Path::new(trimmed)).is_ok()
            {
                if language == LspLanguage::Java {
                    return resolve_java_custom_server(
                        Path::new(trimmed),
                        settings,
                        workspace_root,
                    );
                }
                return Some(ResolvedLspServer {
                    language,
                    program: trimmed.to_string(),
                    args: language.default_args(),
                    source: BinarySource::Custom,
                });
            }
        }
    }

    if language == LspLanguage::Java {
        return resolve_java_server(settings, workspace_root);
    }

    // 2) 系统 PATH
    for name in language.system_command_candidates() {
        if let Some(found) = find_in_path(name) {
            return Some(ResolvedLspServer {
                language,
                program: found.to_string_lossy().into_owned(),
                args: language.default_args(),
                source: BinarySource::SystemPath,
            });
        }
    }

    // 3) 受管目录 data/lsp/<lang>/
    for candidate in language.managed_binary_candidates() {
        if candidate.is_file() {
            return Some(ResolvedLspServer {
                language,
                program: candidate.to_string_lossy().into_owned(),
                args: language.default_args(),
                source: BinarySource::Managed,
            });
        }
    }

    None
}

fn resolve_java_custom_server(
    custom: &Path,
    settings: &LspSettings,
    workspace_root: Option<&Path>,
) -> Option<ResolvedLspServer> {
    let mem_mb = configured_java_memory_mb(settings);
    // 若用户将自定义路径指向 jdtls 解压根目录（内含 plugins/org.eclipse.equinox.launcher_*.jar）
    if custom.is_dir() {
        let launcher_jar = find_jdtls_launcher_jar(custom)?;
        let JavaRuntimeProbe::Ready { java_bin, .. } = probe_java_runtime(settings) else {
            return None;
        };
        let data_dir = jdtls_workspace_data_dir(custom, workspace_root);
        let _ = std::fs::create_dir_all(&data_dir);
        return Some(ResolvedLspServer {
            language: LspLanguage::Java,
            program: java_bin.to_string_lossy().into_owned(),
            args: build_jdtls_managed_args(custom, &launcher_jar, workspace_root, mem_mb),
            source: BinarySource::Custom,
        });
    }
    // 否则按可执行脚本/包装命令（如 jdtls / jdtls.bat）启动
    Some(ResolvedLspServer {
        language: LspLanguage::Java,
        program: custom.to_string_lossy().into_owned(),
        args: build_jdtls_wrapper_args(workspace_root, mem_mb),
        source: BinarySource::Custom,
    })
}

fn resolve_java_server(
    settings: &LspSettings,
    workspace_root: Option<&Path>,
) -> Option<ResolvedLspServer> {
    let mem_mb = configured_java_memory_mb(settings);

    // 2) 系统 PATH 中的 jdtls 包装命令
    if let Some(found) = find_in_path("jdtls") {
        if matches!(probe_java_runtime(settings), JavaRuntimeProbe::Ready { .. }) {
            return Some(ResolvedLspServer {
                language: LspLanguage::Java,
                program: found.to_string_lossy().into_owned(),
                args: build_jdtls_wrapper_args(workspace_root, mem_mb),
                source: BinarySource::SystemPath,
            });
        }
    }

    // 3) 受管目录 data/lsp/java/ + JDK 17+
    let java_dir = LspLanguage::Java.managed_dir()?;
    let launcher_jar = find_jdtls_launcher_jar(&java_dir)?;
    let JavaRuntimeProbe::Ready { java_bin, .. } = probe_java_runtime(settings) else {
        return None;
    };
    let data_dir = jdtls_workspace_data_dir(&java_dir, workspace_root);
    let _ = std::fs::create_dir_all(&data_dir);
    Some(ResolvedLspServer {
        language: LspLanguage::Java,
        program: java_bin.to_string_lossy().into_owned(),
        args: build_jdtls_managed_args(&java_dir, &launcher_jar, workspace_root, mem_mb),
        source: BinarySource::Managed,
    })
}

/// 探测单个语言的服务可用性与前置运行时环境（不考虑启用开关，用于设置页展示）。
pub fn probe_language(language: LspLanguage, settings: &LspSettings) -> LanguageProbe {
    let managed_size_bytes = language
        .managed_dir()
        .filter(|d| d.exists())
        .map(|d| dir_size_bytes(&d))
        .unwrap_or(0);

    // Java 特殊性：即便 jdtls 已下载到受管目录或位于系统 PATH，缺少 JDK 17+ 仍无法启动
    if language == LspLanguage::Java {
        let java_hint = missing_runtime_hint(LspLanguage::Java, settings);
        // 1) 自定义路径
        if let Some(custom) = settings
            .languages
            .get(language.id())
            .and_then(|ov| ov.custom_path.as_deref())
            .map(|s| s.trim().trim_matches('"').trim())
            .filter(|s| !s.is_empty())
        {
            if let Err(err_msg) = validate_custom_path_structure(language, Path::new(custom)) {
                return LanguageProbe {
                    language,
                    status: "missing_runtime".to_string(),
                    binary_path: Some(custom.to_string()),
                    managed_size_bytes,
                    runtime_hint: Some(format!("自定义路径无效：{}", err_msg)),
                };
            }
            if let Some(hint) = java_hint {
                return LanguageProbe {
                    language,
                    status: "missing_runtime".to_string(),
                    binary_path: Some(custom.to_string()),
                    managed_size_bytes,
                    runtime_hint: Some(hint),
                };
            }
            return LanguageProbe {
                language,
                status: "ready_custom".to_string(),
                binary_path: Some(custom.to_string()),
                managed_size_bytes,
                runtime_hint: None,
            };
        }

        // 2) 系统 PATH
        if let Some(found) = find_in_path("jdtls") {
            if let Some(hint) = java_hint {
                return LanguageProbe {
                    language,
                    status: "missing_runtime".to_string(),
                    binary_path: Some(found.to_string_lossy().into_owned()),
                    managed_size_bytes,
                    runtime_hint: Some(hint),
                };
            }
            return LanguageProbe {
                language,
                status: "ready_system".to_string(),
                binary_path: Some(found.to_string_lossy().into_owned()),
                managed_size_bytes,
                runtime_hint: None,
            };
        }

        // 3) 受管目录 data/lsp/java/
        if let Some(launcher) = language
            .managed_binary_candidates()
            .into_iter()
            .find(|p| p.is_file())
        {
            if let Some(hint) = java_hint {
                return LanguageProbe {
                    language,
                    status: "missing_runtime".to_string(),
                    binary_path: Some(launcher.to_string_lossy().into_owned()),
                    managed_size_bytes,
                    runtime_hint: Some(hint),
                };
            }
            return LanguageProbe {
                language,
                status: "ready_managed".to_string(),
                binary_path: Some(launcher.to_string_lossy().into_owned()),
                managed_size_bytes,
                runtime_hint: None,
            };
        }

        return LanguageProbe {
            language,
            status: if java_hint.is_some() {
                "missing_runtime".to_string()
            } else {
                "missing".to_string()
            },
            binary_path: None,
            managed_size_bytes,
            runtime_hint: java_hint,
        };
    }

    // 1) 自定义路径
    if let Some(custom) = settings
        .languages
        .get(language.id())
        .and_then(|ov| ov.custom_path.as_deref())
        .map(|s| s.trim().trim_matches('"').trim())
        .filter(|s| !s.is_empty())
    {
        if let Err(err_msg) = validate_custom_path_structure(language, Path::new(custom)) {
            return LanguageProbe {
                language,
                status: "missing_runtime".to_string(),
                binary_path: Some(custom.to_string()),
                managed_size_bytes,
                runtime_hint: Some(format!("自定义路径无效：{}", err_msg)),
            };
        }
        return LanguageProbe {
            language,
            status: "ready_custom".to_string(),
            binary_path: Some(custom.to_string()),
            managed_size_bytes,
            runtime_hint: None,
        };
    }

    // 2) 系统 PATH
    for name in language.system_command_candidates() {
        if let Some(found) = find_in_path(name) {
            return LanguageProbe {
                language,
                status: "ready_system".to_string(),
                binary_path: Some(found.to_string_lossy().into_owned()),
                managed_size_bytes,
                runtime_hint: None,
            };
        }
    }

    // 3) 受管目录
    for candidate in language.managed_binary_candidates() {
        if candidate.is_file() {
            return LanguageProbe {
                language,
                status: "ready_managed".to_string(),
                binary_path: Some(candidate.to_string_lossy().into_owned()),
                managed_size_bytes,
                runtime_hint: None,
            };
        }
    }

    // 未安装：检查前置运行时是否具备一键安装条件
    let runtime_hint = missing_runtime_hint(language, settings);
    LanguageProbe {
        language,
        status: if runtime_hint.is_some() {
            "missing_runtime".to_string()
        } else {
            "missing".to_string()
        },
        binary_path: None,
        managed_size_bytes,
        runtime_hint,
    }
}

/// 检查一键安装或运行所需的前置运行时是否缺失。
pub fn missing_runtime_hint(language: LspLanguage, settings: &LspSettings) -> Option<String> {
    match language {
        LspLanguage::TypeScript => {
            if find_in_path("npm").is_none() || find_in_path("node").is_none() {
                Some("需要本机已安装 Node.js 与 npm 才能一键安装 TypeScript 语言服务".to_string())
            } else {
                None
            }
        }
        LspLanguage::Rust => {
            // 优先走 rustup component add；无 rustup 时直接下载官方单文件 rust-analyzer 到 data/lsp/rust/，无需前置工具
            None
        }
        LspLanguage::Python => {
            if find_in_path("python").is_none() && find_in_path("python3").is_none() {
                Some("需要本机已安装 Python 3 才能一键安装 basedpyright 语言服务".to_string())
            } else {
                None
            }
        }
        LspLanguage::Java => match probe_java_runtime(settings) {
            JavaRuntimeProbe::Ready { .. } => None,
            JavaRuntimeProbe::InvalidCustomPath(path) => Some(format!(
                "自定义的 JDK 路径无效或无法执行 java（{}），请检查后重新保存",
                path
            )),
            JavaRuntimeProbe::TooOld { major, .. } => Some(format!(
                "当前检测到 JDK {}，jdtls 需要 JDK {} 及以上运行（不影响项目本身使用 JDK 8/11）；可点击「Java 配置」单独指定 JDK 17+ 路径",
                major, MIN_JDTLS_JDK_MAJOR
            )),
            JavaRuntimeProbe::Missing => Some(format!(
                "未检测到 JDK {}+ 运行环境，请安装 JDK 17 及以上，或点击「Java 配置」单独指定 JDK 17+ 路径",
                MIN_JDTLS_JDK_MAJOR
            )),
        },
        LspLanguage::Go => {
            if find_in_path("go").is_none() {
                Some("需要本机已安装 Go SDK（go 命令）才能一键安装 gopls 语言服务".to_string())
            } else {
                None
            }
        }
        LspLanguage::Cpp => {
            // clangd 为独立原生预编译二进制，从官方 Release 下载解压即可运行，无需前置运行时
            None
        }
    }
}

/// 在环境变量 `PATH` 中查找可执行文件（Windows 自动补全 `.exe`/`.cmd`/`.bat`）。
pub fn find_in_path(name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        #[cfg(windows)]
        {
            for ext in ["exe", "cmd", "bat"] {
                let candidate = dir.join(format!("{name}.{ext}"));
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
        let plain = dir.join(name);
        if plain.is_file() {
            return Some(plain);
        }
    }
    // 兜底：部分工具（如 rustup 代理）可通过 where / which 查到
    #[cfg(windows)]
    {
        if let Ok(output) = Command::new("where").arg(name).no_window().output() {
            if output.status.success() {
                let stdout = String::from_utf8_lossy(&output.stdout);
                if let Some(first) = stdout.lines().map(str::trim).find(|l| !l.is_empty()) {
                    let p = PathBuf::from(first);
                    if p.is_file() {
                        return Some(p);
                    }
                }
            }
        }
    }
    None
}

/// 递归统计目录占用字节数（用于设置页展示受管目录体积）。
pub fn dir_size_bytes(dir: &Path) -> u64 {
    let mut total = 0u64;
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            total = total.saturating_add(dir_size_bytes(&path));
        } else if let Ok(meta) = entry.metadata() {
            total = total.saturating_add(meta.len());
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_extensions_to_languages() {
        assert_eq!(
            LspLanguage::from_path(Path::new("src/App.ts")),
            Some(LspLanguage::TypeScript)
        );
        assert_eq!(
            LspLanguage::from_path(Path::new("src/main.rs")),
            Some(LspLanguage::Rust)
        );
        assert_eq!(
            LspLanguage::from_path(Path::new("script.py")),
            Some(LspLanguage::Python)
        );
        assert_eq!(
            LspLanguage::from_path(Path::new("src/OrderService.java")),
            Some(LspLanguage::Java)
        );
        assert_eq!(
            LspLanguage::from_path(Path::new("cmd/server/main.go")),
            Some(LspLanguage::Go)
        );
        assert_eq!(
            LspLanguage::from_path(Path::new("engine/core.cpp")),
            Some(LspLanguage::Cpp)
        );
        assert_eq!(
            LspLanguage::from_path(Path::new("include/util.hpp")),
            Some(LspLanguage::Cpp)
        );
        assert_eq!(
            LspLanguage::from_path(Path::new("legacy.c")),
            Some(LspLanguage::Cpp)
        );
        assert_eq!(LspLanguage::Cpp.lsp_language_id(Path::new("legacy.c")), "c");
        assert_eq!(
            LspLanguage::Cpp.lsp_language_id(Path::new("core.cpp")),
            "cpp"
        );
        assert_eq!(LspLanguage::from_path(Path::new("README.md")), None);
    }

    #[test]
    fn parses_legacy_and_modern_java_versions() {
        assert_eq!(
            parse_java_major_version("java version \"1.8.0_391\"\nJava(TM) SE Runtime Environment"),
            Some(8)
        );
        assert_eq!(
            parse_java_major_version("openjdk version \"11.0.22\" 2024-01-16"),
            Some(11)
        );
        assert_eq!(
            parse_java_major_version("openjdk version \"17.0.10\" 2024-01-16 LTS"),
            Some(17)
        );
        assert_eq!(
            parse_java_major_version("openjdk version \"21.0.2-ea\" 2024-01-16"),
            Some(21)
        );
        assert_eq!(parse_java_major_version("openjdk version \"23\""), Some(23));
        assert_eq!(parse_java_major_version("no version here"), None);
    }

    #[test]
    fn builds_isolated_jdtls_workspace_args_with_memory_tier() {
        let java_dir = Path::new("/data/lsp/java");
        let jar = Path::new("/data/lsp/java/plugins/org.eclipse.equinox.launcher_1.6.900.jar");
        let ws_a = Path::new("E:/demo/project-a");
        let ws_b = Path::new("E:/demo/project-b");

        let args_a = build_jdtls_managed_args(java_dir, jar, Some(ws_a), 2048);
        let args_b = build_jdtls_managed_args(java_dir, jar, Some(ws_b), 4096);

        assert!(args_a.contains(&"-Xmx2048m".to_string()));
        assert!(args_b.contains(&"-Xmx4096m".to_string()));

        let data_a = args_a
            .iter()
            .position(|a| a == "-data")
            .and_then(|i| args_a.get(i + 1))
            .expect("应包含 -data 参数");
        let data_b = args_b
            .iter()
            .position(|a| a == "-data")
            .and_then(|i| args_b.get(i + 1))
            .expect("应包含 -data 参数");
        assert_ne!(
            data_a, data_b,
            "不同项目必须分配独立的 jdtls -data 缓存目录"
        );
    }

    #[test]
    fn validates_custom_path_rejects_missing_dir_and_bad_ext() {
        let dir = tempfile::tempdir().expect("创建临时目录失败");

        // 1) 留空视为合法（恢复自动探测）
        let empty_res = validate_lsp_path(LspLanguage::Rust, "customPath", "   ");
        assert!(empty_res.valid);
        assert_eq!(empty_res.level, "ok");

        // 2) 路径不存在
        let missing = dir.path().join("nope-analyzer.exe");
        let missing_res =
            validate_lsp_path(LspLanguage::Rust, "customPath", &missing.to_string_lossy());
        assert!(!missing_res.valid);
        assert_eq!(missing_res.level, "error");
        assert!(missing_res.message.contains("不存在"));

        // 3) 非 Java 语言选择文件夹直接拒绝
        let dir_res =
            validate_lsp_path(LspLanguage::Go, "customPath", &dir.path().to_string_lossy());
        assert!(!dir_res.valid);
        assert_eq!(dir_res.level, "error");
        assert!(dir_res.message.contains("文件夹"));

        // 4) 非可执行文件（.txt）直接拒绝
        let txt = dir.path().join("readme.txt");
        std::fs::write(&txt, "hello").unwrap();
        let txt_res = validate_lsp_path(LspLanguage::Cpp, "customPath", &txt.to_string_lossy());
        assert!(!txt_res.valid);
        assert_eq!(txt_res.level, "error");
    }

    #[test]
    fn validates_java_jdtls_dir_structure_and_launcher_jar_redirect() {
        let dir = tempfile::tempdir().expect("创建临时目录失败");

        // 空目录缺少 launcher jar -> error
        let bad_dir = dir.path().join("empty_jdtls");
        std::fs::create_dir_all(&bad_dir).unwrap();
        let res_empty =
            validate_lsp_path(LspLanguage::Java, "customPath", &bad_dir.to_string_lossy());
        assert!(!res_empty.valid);
        assert!(res_empty.message.contains("launcher"));

        // 合法目录结构（plugins/launcher jar + 平台 config 目录）-> ok
        let good_dir = dir.path().join("valid_jdtls");
        let plugins_dir = good_dir.join("plugins");
        let cfg_dir = jdtls_platform_config_dir(&good_dir);
        std::fs::create_dir_all(&plugins_dir).unwrap();
        std::fs::create_dir_all(&cfg_dir).unwrap();
        let jar_path = plugins_dir.join("org.eclipse.equinox.launcher_1.6.900.jar");
        std::fs::write(&jar_path, b"PK").unwrap();

        let res_good =
            validate_lsp_path(LspLanguage::Java, "customPath", &good_dir.to_string_lossy());
        assert!(res_good.valid);
        assert_eq!(res_good.level, "ok");
        assert_eq!(
            res_good.detected_version.as_deref(),
            Some("org.eclipse.equinox.launcher_1.6.900.jar")
        );

        // 用户直接选中 launcher jar -> 给出明确引导报错，请选上层目录
        let res_jar =
            validate_lsp_path(LspLanguage::Java, "customPath", &jar_path.to_string_lossy());
        assert!(!res_jar.valid);
        assert!(res_jar.message.contains("上层 jdtls 解压根目录"));
    }

    #[test]
    fn probe_language_surfaces_invalid_custom_path_instead_of_false_ready() {
        let dir = tempfile::tempdir().expect("创建临时目录失败");
        let mut settings = LspSettings::default();
        settings.languages.insert(
            "rust".to_string(),
            crate::infra::config::app_config::LspLanguageOverride {
                enabled: true,
                // 指向一个目录而非可执行文件
                custom_path: Some(dir.path().to_string_lossy().into_owned()),
                java_home: None,
                jvm_max_memory_mb: None,
            },
        );

        let probe = probe_language(LspLanguage::Rust, &settings);
        assert_eq!(probe.status, "missing_runtime");
        assert!(probe
            .runtime_hint
            .as_deref()
            .is_some_and(|h| h.contains("自定义路径无效")));
    }

    #[test]
    fn matches_server_version_signatures() {
        assert!(matches_language_server_signature(
            LspLanguage::Rust,
            "rust-analyzer.exe",
            "rust-analyzer 1.85.0 (4d91de4e48 2025-02-17)"
        ));
        assert!(matches_language_server_signature(
            LspLanguage::Go,
            "gopls.exe",
            "golang.org/x/tools/gopls v0.18.1"
        ));
        assert!(matches_language_server_signature(
            LspLanguage::Cpp,
            "clangd.exe",
            "clangd version 19.1.7"
        ));
        assert!(matches_language_server_signature(
            LspLanguage::TypeScript,
            "typescript-language-server.cmd",
            "4.3.3"
        ));
        assert!(!matches_language_server_signature(
            LspLanguage::Go,
            "clangd.exe",
            "clangd version 19.1.7"
        ));
    }
}
