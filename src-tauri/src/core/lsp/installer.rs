//! # core/lsp/installer.rs — 受管私有目录一键安装与卸载器
//!
//! 所有一键安装均遵循原子目录策略：
//! 先安装到 `data/lsp/<lang>.staging/`，校验可执行文件存在后再原子重命名为 `data/lsp/<lang>/`；
//! 失败时彻底清理 `.staging/`，不污染用户全局 PATH 或留下残骸。

use crate::core::lsp::registry::{
    find_in_path, find_jdtls_launcher_jar, missing_runtime_hint, LspLanguage,
};
use crate::infra::config::app_config::LspSettings;
use crate::infra::config::data_paths;
use crate::infra::shell_command::NoWindow;
use serde::Serialize;
use std::path::Path;
use std::process::Stdio;
use tauri::Emitter;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use ts_rs::TS;

/// `lsp-install-progress` 事件载荷（实时推送安装阶段与日志给设置页）
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct LspInstallProgressEvent {
    pub language: String,
    /// `"started"` | `"log"` | `"completed"` | `"failed"`
    pub stage: String,
    pub message: String,
}

fn emit_progress(
    app: &tauri::AppHandle,
    language: LspLanguage,
    stage: &str,
    message: impl Into<String>,
) {
    let _ = app.emit(
        "lsp-install-progress",
        LspInstallProgressEvent {
            language: language.id().to_string(),
            stage: stage.to_string(),
            message: message.into(),
        },
    );
}

/// 一键安装指定语言的 LSP Server 到受管目录（Rust 优先 `rustup component add`）。
pub async fn install_language(
    app: &tauri::AppHandle,
    language: LspLanguage,
    settings: &LspSettings,
) -> Result<String, String> {
    if let Some(hint) = missing_runtime_hint(language, settings) {
        emit_progress(app, language, "failed", &hint);
        return Err(hint);
    }

    emit_progress(
        app,
        language,
        "started",
        format!(
            "开始安装 {} ({})",
            language.display_name(),
            language.server_name()
        ),
    );

    let result = match language {
        LspLanguage::TypeScript => install_typescript(app).await,
        LspLanguage::Rust => install_rust(app).await,
        LspLanguage::Python => install_python(app).await,
        LspLanguage::Java => install_java(app).await,
        LspLanguage::Go => install_go(app).await,
        LspLanguage::Cpp => install_cpp(app).await,
    };

    match &result {
        Ok(path) => {
            emit_progress(app, language, "completed", format!("安装完成: {}", path));
        }
        Err(err) => {
            emit_progress(app, language, "failed", err.clone());
        }
    }

    result
}

/// 卸载受管目录中的 LSP Server（仅删除 `data/lsp/<lang>/`，绝不动系统全局环境）。
pub fn uninstall_language(language: LspLanguage) -> Result<(), String> {
    let target = data_paths::lsp_dir().join(language.id());
    if target.exists() {
        std::fs::remove_dir_all(&target)
            .map_err(|e| format!("删除受管目录 {} 失败: {}", target.display(), e))?;
    }
    Ok(())
}

async fn install_typescript(app: &tauri::AppHandle) -> Result<String, String> {
    let base = data_paths::lsp_dir();
    let staging = base.join("typescript.staging");
    let target = base.join("typescript");
    prepare_staging_dir(&staging)?;

    // 写入最小 package.json，保证 npm install 在隔离目录内完成
    let pkg = staging.join("package.json");
    std::fs::write(&pkg, r#"{"name":"jarvis-lsp-ts","private":true}"#)
        .map_err(|e| format!("写入 package.json 失败: {e}"))?;

    let npm = find_in_path("npm").ok_or_else(|| "未找到 npm 命令".to_string())?;
    let res = run_logged_command(
        app,
        LspLanguage::TypeScript,
        &npm,
        &[
            "install",
            "--no-audit",
            "--no-fund",
            "typescript-language-server",
            "typescript",
        ],
        &staging,
    )
    .await;

    if let Err(err) = res {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(err);
    }

    commit_staging_dir(app, LspLanguage::TypeScript, &staging, &target).await?;

    LspLanguage::TypeScript
        .managed_binary_candidates()
        .into_iter()
        .find(|p| p.is_file())
        .map(|p| p.to_string_lossy().into_owned())
        .ok_or_else(|| "npm install 完成但未找到 typescript-language-server 可执行文件".to_string())
}

async fn install_rust(app: &tauri::AppHandle) -> Result<String, String> {
    // 1) 若本机 PATH 中有 rustup，优先通过官方工具链组件安装
    if let Some(rustup) = find_in_path("rustup") {
        let cwd = data_paths::lsp_dir();
        if run_logged_command(
            app,
            LspLanguage::Rust,
            &rustup,
            &["component", "add", "rust-analyzer"],
            &cwd,
        )
        .await
        .is_ok()
        {
            if let Some(found) = find_in_path("rust-analyzer") {
                return Ok(found.to_string_lossy().into_owned());
            }
        }
    }

    // 2) 无 rustup（或组件未出现在 PATH）：直接下载官方预编译单文件至 data/lsp/rust/
    let (asset_name, is_zip) = rust_analyzer_release_asset()?;
    let url = format!(
        "https://github.com/rust-lang/rust-analyzer/releases/latest/download/{}",
        asset_name
    );
    emit_progress(
        app,
        LspLanguage::Rust,
        "log",
        format!("未检测到 rustup，正在下载官方预编译包: {}", url),
    );

    let base = data_paths::lsp_dir();
    let staging = base.join("rust.staging");
    let target = base.join("rust");
    prepare_staging_dir(&staging)?;

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(180))
        .build()
        .map_err(|e| format!("创建 HTTP 客户端失败: {e}"))?;
    let resp = client
        .get(&url)
        .header("User-Agent", "JarvisAgent-LSP-Installer")
        .send()
        .await
        .map_err(|e| {
            let _ = std::fs::remove_dir_all(&staging);
            format!("下载 rust-analyzer 失败（请检查网络连接）: {e}")
        })?;
    if !resp.status().is_success() {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(format!(
            "下载 rust-analyzer 失败，HTTP 状态码: {}",
            resp.status()
        ));
    }

    let bytes = resp.bytes().await.map_err(|e| {
        let _ = std::fs::remove_dir_all(&staging);
        format!("读取下载数据失败: {e}")
    })?;
    emit_progress(
        app,
        LspLanguage::Rust,
        "log",
        format!(
            "下载完成（{:.1} MB），正在解压...",
            bytes.len() as f64 / (1024.0 * 1024.0)
        ),
    );

    if is_zip {
        let zip_path = staging.join(asset_name);
        std::fs::write(&zip_path, &bytes).map_err(|e| {
            let _ = std::fs::remove_dir_all(&staging);
            format!("写入压缩包失败: {e}")
        })?;
        extract_windows_zip(&zip_path, &staging)
            .await
            .inspect_err(|_| {
                let _ = std::fs::remove_dir_all(&staging);
            })?;
        let _ = std::fs::remove_file(&zip_path);
    } else {
        use std::io::Read;
        let mut decoder = flate2::read::GzDecoder::new(&bytes[..]);
        let mut bin_bytes = Vec::new();
        decoder.read_to_end(&mut bin_bytes).map_err(|e| {
            let _ = std::fs::remove_dir_all(&staging);
            format!("解压 rust-analyzer .gz 失败: {e}")
        })?;
        let bin_path = staging.join("rust-analyzer");
        std::fs::write(&bin_path, bin_bytes).map_err(|e| {
            let _ = std::fs::remove_dir_all(&staging);
            format!("写入 rust-analyzer 失败: {e}")
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&bin_path, std::fs::Permissions::from_mode(0o755));
        }
    }

    commit_staging_dir(app, LspLanguage::Rust, &staging, &target).await?;

    LspLanguage::Rust
        .managed_binary_candidates()
        .into_iter()
        .find(|p| p.is_file())
        .map(|p| p.to_string_lossy().into_owned())
        .ok_or_else(|| "解压完成但未找到 rust-analyzer 可执行文件".to_string())
}

fn rust_analyzer_release_asset() -> Result<(&'static str, bool), String> {
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        Ok(("rust-analyzer-x86_64-pc-windows-msvc.zip", true))
    }
    #[cfg(all(target_os = "windows", target_arch = "aarch64"))]
    {
        Ok(("rust-analyzer-aarch64-pc-windows-msvc.zip", true))
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        Ok(("rust-analyzer-aarch64-apple-darwin.gz", false))
    }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        Ok(("rust-analyzer-x86_64-apple-darwin.gz", false))
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        Ok(("rust-analyzer-x86_64-unknown-linux-gnu.gz", false))
    }
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    {
        Ok(("rust-analyzer-aarch64-unknown-linux-gnu.gz", false))
    }
    #[cfg(not(any(
        all(target_os = "windows", target_arch = "x86_64"),
        all(target_os = "windows", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "aarch64"),
    )))]
    {
        Err("当前系统架构暂不支持自动下载 rust-analyzer，请手动配置自定义路径".to_string())
    }
}

async fn extract_windows_zip(zip_path: &Path, dest_dir: &Path) -> Result<(), String> {
    let zip_str = zip_path.to_string_lossy().replace('\'', "''");
    let dest_str = dest_dir.to_string_lossy().replace('\'', "''");
    let script = format!(
        "Expand-Archive -LiteralPath '{}' -DestinationPath '{}' -Force",
        zip_str, dest_str
    );
    let mut cmd = Command::new("powershell");
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", &script]);
    #[cfg(windows)]
    cmd.no_window();

    let output = cmd
        .output()
        .await
        .map_err(|e| format!("调用 PowerShell 解压失败: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("解压 rust-analyzer zip 失败: {}", stderr.trim()));
    }
    Ok(())
}

async fn install_python(app: &tauri::AppHandle) -> Result<String, String> {
    // Python venv 会在启动器 exe 中硬编码创建时的绝对路径，不能从 .staging 重命名搬迁；
    // 直接在最终目录 data/lsp/python/venv 内创建安装（失败时清理），同时彻底规避 Windows 重命名权限锁。
    let base = data_paths::lsp_dir();
    let legacy_staging = base.join("python.staging");
    if legacy_staging.exists() {
        let _ = remove_dir_with_retry(&legacy_staging).await;
    }
    let target = base.join("python");
    if target.exists() {
        remove_dir_with_retry(&target).await?;
    }
    std::fs::create_dir_all(&target)
        .map_err(|e| format!("创建安装目录 {} 失败: {}", target.display(), e))?;

    let python = find_in_path("python")
        .or_else(|| find_in_path("python3"))
        .ok_or_else(|| "未找到 python 命令".to_string())?;

    let venv_dir = target.join("venv");
    let venv_str = venv_dir.to_string_lossy().into_owned();
    if let Err(err) = run_logged_command(
        app,
        LspLanguage::Python,
        &python,
        &["-m", "venv", &venv_str],
        &target,
    )
    .await
    {
        let _ = remove_dir_with_retry(&target).await;
        return Err(err);
    }

    #[cfg(windows)]
    let pip = venv_dir.join("Scripts").join("pip.exe");
    #[cfg(not(windows))]
    let pip = venv_dir.join("bin").join("pip");

    if let Err(err) = run_logged_command(
        app,
        LspLanguage::Python,
        &pip,
        &["install", "--disable-pip-version-check", "basedpyright"],
        &target,
    )
    .await
    {
        let _ = remove_dir_with_retry(&target).await;
        return Err(err);
    }

    LspLanguage::Python
        .managed_binary_candidates()
        .into_iter()
        .find(|p| p.is_file())
        .map(|p| p.to_string_lossy().into_owned())
        .ok_or_else(|| "pip install 完成但未找到 basedpyright-langserver 可执行文件".to_string())
}

/// 下载 Eclipse 官方最新 `jdt-language-server` 压缩包并原子解压至 `data/lsp/java/`。
async fn install_java(app: &tauri::AppHandle) -> Result<String, String> {
    const JDTLS_URL: &str =
        "https://download.eclipse.org/jdtls/snapshots/jdt-language-server-latest.tar.gz";
    emit_progress(
        app,
        LspLanguage::Java,
        "log",
        format!("正在下载 Eclipse jdtls 官方包: {}", JDTLS_URL),
    );

    let base = data_paths::lsp_dir();
    let staging = base.join("java.staging");
    let target = base.join("java");
    prepare_staging_dir(&staging)?;

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(300))
        .build()
        .map_err(|e| format!("创建 HTTP 客户端失败: {e}"))?;
    let resp = client
        .get(JDTLS_URL)
        .header("User-Agent", "JarvisAgent-LSP-Installer")
        .send()
        .await
        .map_err(|e| {
            let _ = std::fs::remove_dir_all(&staging);
            format!("下载 jdtls 失败（请检查网络连接）: {e}")
        })?;
    if !resp.status().is_success() {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(format!("下载 jdtls 失败，HTTP 状态码: {}", resp.status()));
    }

    let bytes = resp.bytes().await.map_err(|e| {
        let _ = std::fs::remove_dir_all(&staging);
        format!("读取 jdtls 下载数据失败: {e}")
    })?;
    emit_progress(
        app,
        LspLanguage::Java,
        "log",
        format!(
            "下载完成（{:.1} MB），正在解压 .tar.gz...",
            bytes.len() as f64 / (1024.0 * 1024.0)
        ),
    );

    let archive_path = staging.join("jdt-language-server-latest.tar.gz");
    std::fs::write(&archive_path, &bytes).map_err(|e| {
        let _ = std::fs::remove_dir_all(&staging);
        format!("写入 jdtls 压缩包失败: {e}")
    })?;

    if let Err(err) = extract_tar_gz(&archive_path, &staging).await {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(err);
    }
    let _ = std::fs::remove_file(&archive_path);

    if find_jdtls_launcher_jar(&staging).is_none() {
        let _ = std::fs::remove_dir_all(&staging);
        return Err("解压完成但未找到 org.eclipse.equinox.launcher_*.jar".to_string());
    }

    commit_staging_dir(app, LspLanguage::Java, &staging, &target).await?;

    find_jdtls_launcher_jar(&target)
        .map(|p| p.to_string_lossy().into_owned())
        .ok_or_else(|| "安装完成但未找到 jdtls 启动器 JAR".to_string())
}

/// 通过本机 `go install` 将 `gopls` 安装到隔离目录 `data/lsp/go/`（自动复用本机 `GOPROXY`）。
async fn install_go(app: &tauri::AppHandle) -> Result<String, String> {
    let base = data_paths::lsp_dir();
    let staging = base.join("go.staging");
    let target = base.join("go");
    prepare_staging_dir(&staging)?;

    let go_bin = find_in_path("go").ok_or_else(|| "未找到 go 命令".to_string())?;
    let gobin_str = staging.to_string_lossy().into_owned();
    let res = run_logged_command_with_env(
        app,
        LspLanguage::Go,
        &go_bin,
        &["install", "golang.org/x/tools/gopls@latest"],
        &staging,
        &[("GOBIN", gobin_str.as_str())],
    )
    .await;

    if let Err(err) = res {
        let _ = remove_dir_with_retry(&staging).await;
        return Err(err);
    }

    commit_staging_dir(app, LspLanguage::Go, &staging, &target).await?;

    LspLanguage::Go
        .managed_binary_candidates()
        .into_iter()
        .find(|p| p.is_file())
        .map(|p| p.to_string_lossy().into_owned())
        .ok_or_else(|| "go install 完成但未找到 gopls 可执行文件".to_string())
}

/// 从 GitHub Releases（`clangd/clangd`）下载最新平台预编译包并规整至 `data/lsp/cpp/`。
async fn install_cpp(app: &tauri::AppHandle) -> Result<String, String> {
    let prefix = clangd_release_asset_prefix()?;
    emit_progress(
        app,
        LspLanguage::Cpp,
        "log",
        "正在查询 clangd 官方最新版本...",
    );

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(300))
        .build()
        .map_err(|e| format!("创建 HTTP 客户端失败: {e}"))?;

    let meta_resp = client
        .get("https://api.github.com/repos/clangd/clangd/releases/latest")
        .header("User-Agent", "JarvisAgent-LSP-Installer")
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| format!("查询 clangd 最新版本失败（请检查网络）: {e}"))?;
    if !meta_resp.status().is_success() {
        return Err(format!(
            "查询 clangd 最新版本失败，HTTP 状态码: {}",
            meta_resp.status()
        ));
    }
    let meta_json: serde_json::Value = meta_resp
        .json()
        .await
        .map_err(|e| format!("解析 clangd Release 元数据失败: {e}"))?;

    let download_url = meta_json["assets"]
        .as_array()
        .and_then(|assets| {
            assets.iter().find_map(|asset| {
                let name = asset["name"].as_str()?;
                if name.starts_with(prefix) && name.ends_with(".zip") {
                    asset["browser_download_url"]
                        .as_str()
                        .map(ToString::to_string)
                } else {
                    None
                }
            })
        })
        .ok_or_else(|| {
            format!(
                "未在 clangd 最新 Release 中找到匹配 {}*.zip 的预编译包",
                prefix
            )
        })?;

    emit_progress(
        app,
        LspLanguage::Cpp,
        "log",
        format!("正在下载 clangd 官方包: {}", download_url),
    );

    let base = data_paths::lsp_dir();
    let staging = base.join("cpp.staging");
    let target = base.join("cpp");
    prepare_staging_dir(&staging)?;

    let resp = client
        .get(&download_url)
        .header("User-Agent", "JarvisAgent-LSP-Installer")
        .send()
        .await
        .map_err(|e| {
            let _ = std::fs::remove_dir_all(&staging);
            format!("下载 clangd 失败: {e}")
        })?;
    if !resp.status().is_success() {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(format!("下载 clangd 失败，HTTP 状态码: {}", resp.status()));
    }

    let bytes = resp.bytes().await.map_err(|e| {
        let _ = std::fs::remove_dir_all(&staging);
        format!("读取 clangd 下载数据失败: {e}")
    })?;
    emit_progress(
        app,
        LspLanguage::Cpp,
        "log",
        format!(
            "下载完成（{:.1} MB），正在解压...",
            bytes.len() as f64 / (1024.0 * 1024.0)
        ),
    );

    let zip_path = staging.join("clangd.zip");
    std::fs::write(&zip_path, &bytes).map_err(|e| {
        let _ = std::fs::remove_dir_all(&staging);
        format!("写入 clangd 压缩包失败: {e}")
    })?;

    if let Err(err) = extract_zip(&zip_path, &staging).await {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(err);
    }
    let _ = std::fs::remove_file(&zip_path);

    // GitHub clangd 压缩包带一层版本目录（如 clangd_19.1.2/bin/clangd.exe），规整后直接提交内层目录
    let extracted_root = find_clangd_extracted_root(&staging).ok_or_else(|| {
        let _ = std::fs::remove_dir_all(&staging);
        "解压完成但未找到 clangd 可执行文件".to_string()
    })?;

    if extracted_root == staging {
        commit_staging_dir(app, LspLanguage::Cpp, &staging, &target).await?;
    } else {
        commit_staging_dir(app, LspLanguage::Cpp, &extracted_root, &target).await?;
        let _ = remove_dir_with_retry(&staging).await;
    }

    LspLanguage::Cpp
        .managed_binary_candidates()
        .into_iter()
        .find(|p| p.is_file())
        .map(|p| p.to_string_lossy().into_owned())
        .ok_or_else(|| "安装完成但未找到 clangd 可执行文件".to_string())
}

fn clangd_release_asset_prefix() -> Result<&'static str, String> {
    #[cfg(target_os = "windows")]
    {
        Ok("clangd-windows-")
    }
    #[cfg(target_os = "macos")]
    {
        Ok("clangd-mac-")
    }
    #[cfg(target_os = "linux")]
    {
        Ok("clangd-linux-")
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        Err("当前操作系统暂不支持自动下载 clangd，请手动配置自定义路径".to_string())
    }
}

fn find_clangd_extracted_root(staging: &Path) -> Option<std::path::PathBuf> {
    #[cfg(windows)]
    let bin_name = "clangd.exe";
    #[cfg(not(windows))]
    let bin_name = "clangd";

    if staging.join("bin").join(bin_name).is_file() || staging.join(bin_name).is_file() {
        return Some(staging.to_path_buf());
    }
    for entry in std::fs::read_dir(staging).ok()?.flatten() {
        let p = entry.path();
        if p.is_dir() && (p.join("bin").join(bin_name).is_file() || p.join(bin_name).is_file()) {
            return Some(p);
        }
    }
    None
}

async fn extract_tar_gz(archive_path: &Path, dest_dir: &Path) -> Result<(), String> {
    let mut cmd = Command::new("tar");
    cmd.arg("-xzf").arg(archive_path).arg("-C").arg(dest_dir);
    #[cfg(windows)]
    cmd.no_window();

    let output = cmd
        .output()
        .await
        .map_err(|e| format!("调用 tar 解压失败（请确认系统支持 tar 命令）: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("解压 .tar.gz 失败: {}", stderr.trim()));
    }
    Ok(())
}

async fn extract_zip(zip_path: &Path, dest_dir: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        extract_windows_zip(zip_path, dest_dir).await
    }
    #[cfg(not(windows))]
    {
        let output = Command::new("unzip")
            .arg("-o")
            .arg(zip_path)
            .arg("-d")
            .arg(dest_dir)
            .output()
            .await
            .map_err(|e| format!("调用 unzip 解压失败: {e}"))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(format!("解压 zip 失败: {}", stderr.trim()));
        }
        Ok(())
    }
}

fn prepare_staging_dir(staging: &Path) -> Result<(), String> {
    if staging.exists() {
        for attempt in 0..4 {
            match std::fs::remove_dir_all(staging) {
                Ok(()) => break,
                Err(_) if attempt < 3 => {
                    std::thread::sleep(std::time::Duration::from_millis(200));
                }
                Err(e) => {
                    return Err(format!(
                        "清理残留临时安装目录 {} 失败（可能仍被系统安全软件占用，请稍后重试）: {}",
                        staging.display(),
                        e
                    ));
                }
            }
        }
    }
    std::fs::create_dir_all(staging)
        .map_err(|e| format!("创建临时安装目录 {} 失败: {}", staging.display(), e))
}

async fn remove_dir_with_retry(dir: &Path) -> Result<(), String> {
    const DELAYS_MS: &[u64] = &[200, 400, 600, 800, 1000];
    for (idx, delay) in DELAYS_MS.iter().enumerate() {
        match std::fs::remove_dir_all(dir) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(_) if idx + 1 < DELAYS_MS.len() => {
                tokio::time::sleep(std::time::Duration::from_millis(*delay)).await;
            }
            Err(e) => {
                return Err(format!("清理目录 {} 失败: {}", dir.display(), e));
            }
        }
    }
    Ok(())
}

/// 判断目录重命名失败是否属于 Windows 句柄占用 / 权限暂时拒绝（可重试或走共享读复制兜底）。
fn is_retryable_dir_lock_error(err: &std::io::Error) -> bool {
    if err.kind() == std::io::ErrorKind::PermissionDenied {
        return true;
    }
    // Windows: 5 = ERROR_ACCESS_DENIED, 32 = ERROR_SHARING_VIOLATION, 33 = ERROR_LOCK_VIOLATION
    matches!(err.raw_os_error(), Some(5 | 32 | 33))
}

/// 递归复制整个目录树（在 Windows 安全软件持有源目录子文件共享读句柄、阻止 `rename` 时作根治兜底）。
fn copy_dir_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let src_path = entry.path();
        let dst_path = dst.join(entry.file_name());
        let meta = std::fs::symlink_metadata(&src_path)?;
        if meta.file_type().is_symlink() {
            #[cfg(unix)]
            {
                let link_target = std::fs::read_link(&src_path)?;
                std::os::unix::fs::symlink(&link_target, &dst_path)?;
            }
            #[cfg(windows)]
            {
                if src_path.is_dir() {
                    copy_dir_recursive(&src_path, &dst_path)?;
                } else {
                    std::fs::copy(&src_path, &dst_path)?;
                }
            }
        } else if meta.is_dir() {
            copy_dir_recursive(&src_path, &dst_path)?;
        } else {
            std::fs::copy(&src_path, &dst_path)?;
        }
    }
    Ok(())
}

/// 将临时安装目录提交到正式目录：
/// 1. 优先使用 `fs::rename` 原子切换，配合约 7.25 秒渐进退避等待 Windows Defender 释放刚解压的大批量 `.jar`/`.exe` 句柄；
/// 2. 若退避后仍因外部只读句柄占用报 `PermissionDenied (os error 5/32)`，自动切换为安全镜像复制 + 清理 `staging`（失败自动回滚半成品 `target`）。
async fn commit_staging_dir_core<F>(
    staging: &Path,
    target: &Path,
    mut on_log: F,
) -> Result<(), String>
where
    F: FnMut(&str),
{
    if target.exists() {
        remove_dir_with_retry(target).await?;
    }

    const RENAME_BACKOFF_MS: &[u64] = &[250, 500, 800, 1000, 1200, 1500, 2000];

    for (attempt, delay_ms) in RENAME_BACKOFF_MS.iter().enumerate() {
        match std::fs::rename(staging, target) {
            Ok(()) => return Ok(()),
            Err(e) if is_retryable_dir_lock_error(&e) => {
                if attempt == 0 {
                    on_log("等待系统安全扫描释放目录句柄，正在自动重试切换安装目录...");
                }
                tokio::time::sleep(std::time::Duration::from_millis(*delay_ms)).await;
            }
            Err(e) => {
                return Err(format!("原子切换安装目录 {} 失败: {}", target.display(), e));
            }
        }
    }

    // 最后再尝试一次 rename（覆盖最后一段退避窗口刚释放的情况）
    let last_rename_err = match std::fs::rename(staging, target) {
        Ok(()) => return Ok(()),
        Err(e) if !is_retryable_dir_lock_error(&e) => {
            return Err(format!("原子切换安装目录 {} 失败: {}", target.display(), e));
        }
        Err(e) => e,
    };

    // 根治兜底：安全软件持有只读共享锁阻止 rename 父目录，但允许读取文件内容 → 镜像复制到 target
    on_log("目录句柄仍被系统占用，自动切换为安全复制模式完成安装...");
    let src_owned = staging.to_path_buf();
    let dst_owned = target.to_path_buf();
    let copy_res = tokio::task::spawn_blocking(move || copy_dir_recursive(&src_owned, &dst_owned))
        .await
        .map_err(|e| format!("复制任务异常中断: {e}"))?;

    if let Err(copy_err) = copy_res {
        let _ = std::fs::remove_dir_all(target);
        return Err(format!(
            "原子切换安装目录 {} 失败（{}），且安全复制兜底失败: {}",
            target.display(),
            last_rename_err,
            copy_err
        ));
    }

    // 目标目录已完整就绪，尽力清理临时目录（即便暂时仍被扫描占用也不阻断本次安装）
    let _ = remove_dir_with_retry(staging).await;
    Ok(())
}

async fn commit_staging_dir(
    app: &tauri::AppHandle,
    language: LspLanguage,
    staging: &Path,
    target: &Path,
) -> Result<(), String> {
    commit_staging_dir_core(staging, target, |msg| {
        emit_progress(app, language, "log", msg);
    })
    .await
}

async fn run_logged_command(
    app: &tauri::AppHandle,
    language: LspLanguage,
    program: &Path,
    args: &[&str],
    cwd: &Path,
) -> Result<(), String> {
    run_logged_command_with_env(app, language, program, args, cwd, &[]).await
}

async fn run_logged_command_with_env(
    app: &tauri::AppHandle,
    language: LspLanguage,
    program: &Path,
    args: &[&str],
    cwd: &Path,
    extra_envs: &[(&str, &str)],
) -> Result<(), String> {
    let prog_str = program.to_string_lossy().into_owned();
    let mut cmd = {
        #[cfg(windows)]
        {
            let lower = prog_str.to_ascii_lowercase();
            let mut c = if lower.ends_with(".cmd") || lower.ends_with(".bat") {
                let mut inner = Command::new("cmd");
                inner.arg("/C").arg(&prog_str).args(args);
                inner
            } else {
                let mut inner = Command::new(&prog_str);
                inner.args(args);
                inner
            };
            c.no_window();
            c
        }
        #[cfg(not(windows))]
        {
            let mut c = Command::new(&prog_str);
            c.args(args);
            c
        }
    };

    cmd.current_dir(cwd)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in extra_envs {
        cmd.env(k, v);
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("启动安装命令 `{}` 失败: {}", prog_str, e))?;

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let app_out = app.clone();
    let out_task = tokio::spawn(async move {
        if let Some(pipe) = stdout {
            let mut reader = BufReader::new(pipe);
            let mut line = String::new();
            while let Ok(n) = reader.read_line(&mut line).await {
                if n == 0 {
                    break;
                }
                let trimmed = line.trim();
                if !trimmed.is_empty() {
                    emit_progress(&app_out, language, "log", trimmed);
                }
                line.clear();
            }
        }
    });

    let app_err = app.clone();
    let err_task = tokio::spawn(async move {
        let mut last_err = String::new();
        if let Some(pipe) = stderr {
            let mut reader = BufReader::new(pipe);
            let mut line = String::new();
            while let Ok(n) = reader.read_line(&mut line).await {
                if n == 0 {
                    break;
                }
                let trimmed = line.trim();
                if !trimmed.is_empty() {
                    last_err = trimmed.to_string();
                    emit_progress(&app_err, language, "log", trimmed);
                }
                line.clear();
            }
        }
        last_err
    });

    let status = child
        .wait()
        .await
        .map_err(|e| format!("等待安装命令结束失败: {e}"))?;
    let _ = out_task.await;
    let last_err = err_task.await.unwrap_or_default();

    if status.success() {
        Ok(())
    } else {
        Err(format!(
            "安装命令退出码非零 ({:?}): {}",
            status.code(),
            if last_err.is_empty() {
                "请检查网络连接或镜像源配置".to_string()
            } else {
                last_err
            }
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn commit_staging_dir_replaces_existing_target_atomically() {
        let dir = tempfile::tempdir().expect("创建临时目录失败");
        let staging = dir.path().join("java.staging");
        let target = dir.path().join("java");

        std::fs::create_dir_all(target.join("plugins")).unwrap();
        std::fs::write(target.join("plugins").join("old.jar"), b"old").unwrap();

        std::fs::create_dir_all(staging.join("plugins")).unwrap();
        std::fs::write(
            staging
                .join("plugins")
                .join("org.eclipse.equinox.launcher_1.6.900.jar"),
            b"new-launcher",
        )
        .unwrap();

        let mut logs = Vec::new();
        commit_staging_dir_core(&staging, &target, |m| logs.push(m.to_string()))
            .await
            .expect("提交安装目录不应失败");

        assert!(!staging.exists(), "rename 成功后 staging 应已迁走");
        assert!(!target.join("plugins").join("old.jar").exists());
        assert_eq!(
            std::fs::read(
                target
                    .join("plugins")
                    .join("org.eclipse.equinox.launcher_1.6.900.jar")
            )
            .unwrap(),
            b"new-launcher"
        );
    }

    #[test]
    fn copy_dir_recursive_mirrors_nested_tree_preserving_contents() {
        let dir = tempfile::tempdir().expect("创建临时目录失败");
        let src = dir.path().join("src_tree");
        let dst = dir.path().join("dst_tree");

        std::fs::create_dir_all(src.join("plugins")).unwrap();
        std::fs::create_dir_all(src.join("config_win")).unwrap();
        std::fs::write(src.join("plugins").join("a.jar"), b"jar-bytes").unwrap();
        std::fs::write(src.join("config_win").join("config.ini"), b"osgi=true").unwrap();

        copy_dir_recursive(&src, &dst).expect("递归复制不应失败");

        assert_eq!(
            std::fs::read(dst.join("plugins").join("a.jar")).unwrap(),
            b"jar-bytes"
        );
        assert_eq!(
            std::fs::read(dst.join("config_win").join("config.ini")).unwrap(),
            b"osgi=true"
        );
    }
}
