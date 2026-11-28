//! # core/lsp/registry.rs — 支持语言矩阵与三级二进制探测
//!
//! 查找优先级：
//! 1. 用户在设置中显式指定的 `customPath`；
//! 2. 用户本机全局 `PATH` 中的可执行文件；
//! 3. JarvisAgent 受管私有目录 `data/lsp/<lang>/`。

use crate::infra::config::app_config::LspSettings;
use crate::infra::config::data_paths;
use crate::infra::shell_command::NoWindow;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;

/// 第一期支持的 LSP 语言枚举
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LspLanguage {
    TypeScript,
    Rust,
    Python,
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

impl LspLanguage {
    pub fn all() -> &'static [LspLanguage] {
        &[
            LspLanguage::TypeScript,
            LspLanguage::Rust,
            LspLanguage::Python,
        ]
    }

    pub fn id(self) -> &'static str {
        match self {
            LspLanguage::TypeScript => "typescript",
            LspLanguage::Rust => "rust",
            LspLanguage::Python => "python",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            LspLanguage::TypeScript => "TypeScript / JavaScript",
            LspLanguage::Rust => "Rust",
            LspLanguage::Python => "Python",
        }
    }

    pub fn server_name(self) -> &'static str {
        match self {
            LspLanguage::TypeScript => "typescript-language-server",
            LspLanguage::Rust => "rust-analyzer",
            LspLanguage::Python => "basedpyright-langserver",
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
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        match id.trim().to_ascii_lowercase().as_str() {
            "typescript" | "ts" | "javascript" | "js" => Some(LspLanguage::TypeScript),
            "rust" | "rs" => Some(LspLanguage::Rust),
            "python" | "py" => Some(LspLanguage::Python),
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
            _ => None,
        }
    }

    pub fn default_args(self) -> Vec<String> {
        match self {
            LspLanguage::TypeScript => vec!["--stdio".to_string()],
            LspLanguage::Rust => vec![],
            LspLanguage::Python => vec!["--stdio".to_string()],
        }
    }

    /// 受管私有安装目录：`data/lsp/<lang>/`
    pub fn managed_dir(self) -> Option<PathBuf> {
        data_paths::try_data_root().map(|root| root.join(data_paths::DIR_LSP).join(self.id()))
    }

    /// 受管目录中预期的可执行文件路径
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
        }
    }

    /// 系统 PATH 中可匹配的候选命令名
    fn system_command_candidates(self) -> &'static [&'static str] {
        match self {
            LspLanguage::TypeScript => &["typescript-language-server"],
            LspLanguage::Rust => &["rust-analyzer"],
            LspLanguage::Python => &["basedpyright-langserver", "pyright-langserver"],
        }
    }
}

/// 按三级优先级解析指定语言的 LSP Server 命令。
pub fn resolve_server(language: LspLanguage, settings: &LspSettings) -> Option<ResolvedLspServer> {
    if !settings.enabled {
        return None;
    }
    if let Some(ov) = settings.languages.get(language.id()) {
        if !ov.enabled {
            return None;
        }
        if let Some(ref custom) = ov.custom_path {
            let trimmed = custom.trim();
            if !trimmed.is_empty() && Path::new(trimmed).exists() {
                return Some(ResolvedLspServer {
                    language,
                    program: trimmed.to_string(),
                    args: language.default_args(),
                    source: BinarySource::Custom,
                });
            }
        }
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

/// 探测单个语言的服务可用性与前置运行时环境（不考虑启用开关，用于设置页展示）。
pub fn probe_language(language: LspLanguage, settings: &LspSettings) -> LanguageProbe {
    let managed_size_bytes = language
        .managed_dir()
        .filter(|d| d.exists())
        .map(|d| dir_size_bytes(&d))
        .unwrap_or(0);

    // 1) 自定义路径
    if let Some(custom) = settings
        .languages
        .get(language.id())
        .and_then(|ov| ov.custom_path.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if Path::new(custom).exists() {
            return LanguageProbe {
                language,
                status: "ready_custom".to_string(),
                binary_path: Some(custom.to_string()),
                managed_size_bytes,
                runtime_hint: None,
            };
        }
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
    let runtime_hint = missing_runtime_hint(language);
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

/// 检查一键安装所需的前置运行时是否缺失。
pub fn missing_runtime_hint(language: LspLanguage) -> Option<String> {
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
        assert_eq!(LspLanguage::from_path(Path::new("README.md")), None);
    }
}
