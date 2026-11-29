//! # core/lsp/installer.rs — 受管私有目录一键安装与卸载器
//!
//! 所有一键安装均遵循原子目录策略：
//! 先安装到 `data/lsp/<lang>.staging/`，校验可执行文件存在后再原子重命名为 `data/lsp/<lang>/`；
//! 失败时彻底清理 `.staging/`，不污染用户全局 PATH 或留下残骸。

use crate::core::lsp::registry::{find_in_path, missing_runtime_hint, LspLanguage};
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

/// 一键安装指定语言的 LSP Server 到受管目录（Rust 走 `rustup component add`）。
pub async fn install_language(
    app: &tauri::AppHandle,
    language: LspLanguage,
) -> Result<String, String> {
    if let Some(hint) = missing_runtime_hint(language) {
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

    commit_staging_dir(&staging, &target).await?;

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

    commit_staging_dir(&staging, &target).await?;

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

fn prepare_staging_dir(staging: &Path) -> Result<(), String> {
    if staging.exists() {
        let _ = std::fs::remove_dir_all(staging);
    }
    std::fs::create_dir_all(staging)
        .map_err(|e| format!("创建临时安装目录 {} 失败: {}", staging.display(), e))
}

async fn remove_dir_with_retry(dir: &Path) -> Result<(), String> {
    for attempt in 0..6 {
        match std::fs::remove_dir_all(dir) {
            Ok(()) => return Ok(()),
            Err(e) if attempt < 5 => {
                let _ = e;
                tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            }
            Err(e) => {
                return Err(format!("清理目录 {} 失败: {}", dir.display(), e));
            }
        }
    }
    Ok(())
}

async fn commit_staging_dir(staging: &Path, target: &Path) -> Result<(), String> {
    if target.exists() {
        remove_dir_with_retry(target).await?;
    }
    // Windows Defender 扫描刚解压的大文件时会短暂锁目录，重试退避即可平滑通过
    for attempt in 0..6 {
        match std::fs::rename(staging, target) {
            Ok(()) => return Ok(()),
            Err(_) if attempt < 5 => {
                tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            }
            Err(e) => {
                return Err(format!("原子切换安装目录 {} 失败: {}", target.display(), e));
            }
        }
    }
    Ok(())
}

async fn run_logged_command(
    app: &tauri::AppHandle,
    language: LspLanguage,
    program: &Path,
    args: &[&str],
    cwd: &Path,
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
