//! # core/lsp/client.rs — 单个 LSP Server 会话客户端
//!
//! 负责单个 `(workspace_root, language)` 实例的完整协议状态机：
//! - `initialize` / `initialized` 握手；
//! - `$/progress` 后台索引状态追踪（避免冷启动索引期把空结果误当“零引用”）；
//! - `opened_docs` 文档打开状态与版本号维护（`didOpen` / `didChange` / `didSave`）；
//! - `textDocument/publishDiagnostics` 诊断缓存与变更唤醒；
//! - `definition` / `references` / `workspace/symbol` / `documentSymbol` / `hover` 语义查询。

use crate::core::lsp::registry::LspLanguage;
use crate::core::lsp::transport::{LspNotification, LspTransport, LspTransportError};
use crate::core::lsp::uri::{file_uri_to_path, path_to_file_uri};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, Mutex, Notify};
use tokio::task::JoinHandle;

/// 单次普通语义查询超时（8 秒，避免第三方 Server 异常卡死拖住 Agent 主循环）
const QUERY_TIMEOUT: Duration = Duration::from_secs(8);
/// 初始化握手超时（15 秒，给重型语言服务器留出启动时间）
const INIT_TIMEOUT: Duration = Duration::from_secs(15);

/// 规范化后的 LSP 位置（0-based 行列号）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspLocation {
    pub path: PathBuf,
    pub line: u32,
    pub character: u32,
}

/// 规范化后的文档符号（用于 `ReadFileSkeleton`）
#[derive(Debug, Clone)]
pub struct LspDocumentSymbol {
    pub name: String,
    pub kind: &'static str,
    pub start_line: u32, // 1-based
    pub end_line: u32,   // 1-based
    pub detail: Option<String>,
    pub children: Vec<LspDocumentSymbol>,
}

/// 规范化后的工作区符号（用于 `SymbolSearch` 全局定义查找）
#[derive(Debug, Clone)]
pub struct LspWorkspaceSymbol {
    pub name: String,
    pub kind: &'static str,
    pub path: PathBuf,
    pub line: u32, // 1-based
    pub container_name: Option<String>,
}

/// 规范化后的编译器诊断条目（用于 `LspInspect` 与写盘联动）
#[derive(Debug, Clone)]
pub struct LspDiagnostic {
    /// 1 = Error, 2 = Warning, 3 = Information, 4 = Hint
    pub severity: u8,
    pub line: u32, // 1-based
    pub col: u32,  // 1-based
    pub code: Option<String>,
    pub source: Option<String>,
    pub message: String,
}

impl LspDiagnostic {
    pub fn severity_label(&self) -> &'static str {
        match self.severity {
            1 => "Error",
            2 => "Warning",
            3 => "Info",
            _ => "Hint",
        }
    }
}

/// 单个活跃 LSP 会话客户端
pub struct LspClient {
    pub language: LspLanguage,
    pub workspace_root: PathBuf,
    pub server_name: String,
    transport: Arc<LspTransport>,
    /// 已打开文档 URI -> 单调递增版本号
    opened_docs: Mutex<HashMap<String, i32>>,
    /// 服务端推送的最新文件诊断缓存（URI -> Vec<LspDiagnostic>）
    diagnostics: Arc<Mutex<HashMap<String, Vec<LspDiagnostic>>>>,
    /// 诊断更新唤醒器（写盘后短暂等待新诊断收敛）
    diag_notify: Arc<Notify>,
    /// Server 是否正在进行后台索引（由 `$/progress` begin/end 维护）
    indexing: Arc<AtomicBool>,
    notif_task: Mutex<Option<JoinHandle<()>>>,
}

impl LspClient {
    /// 启动外部 LSP 子进程并完成 `initialize` / `initialized` 握手。
    pub async fn start_process(
        language: LspLanguage,
        workspace_root: PathBuf,
        program: &str,
        args: &[String],
    ) -> Result<Self, LspTransportError> {
        let (transport, notif_rx) = LspTransport::spawn_process(program, args, &workspace_root)?;
        Self::from_transport(
            language,
            workspace_root,
            language.server_name().to_string(),
            transport,
            notif_rx,
        )
        .await
    }

    /// 基于已有传输层完成握手（供真实进程与 Mock 集成测试共用）。
    pub async fn from_transport(
        language: LspLanguage,
        workspace_root: PathBuf,
        server_name: String,
        transport: LspTransport,
        mut notif_rx: mpsc::UnboundedReceiver<LspNotification>,
    ) -> Result<Self, LspTransportError> {
        let transport = Arc::new(transport);
        let diagnostics = Arc::new(Mutex::new(HashMap::new()));
        let diag_notify = Arc::new(Notify::new());
        let indexing = Arc::new(AtomicBool::new(false));

        // 启动后台通知消费者：维护诊断缓存与 `$/progress` 索引状态
        let diag_bg = diagnostics.clone();
        let notify_bg = diag_notify.clone();
        let indexing_bg = indexing.clone();
        let notif_task = tokio::spawn(async move {
            let mut active_tokens: HashSet<String> = HashSet::new();
            while let Some(notif) = notif_rx.recv().await {
                match notif.method.as_str() {
                    "textDocument/publishDiagnostics" => {
                        if let Some(uri) = notif.params.get("uri").and_then(|u| u.as_str()) {
                            let parsed = parse_diagnostics_array(
                                notif.params.get("diagnostics").and_then(|d| d.as_array()),
                            );
                            let canonical_key = normalize_uri_key(uri);
                            diag_bg.lock().await.insert(canonical_key, parsed);
                            notify_bg.notify_waiters();
                        }
                    }
                    "$/progress" => {
                        let token = notif
                            .params
                            .get("token")
                            .map(|t| t.to_string())
                            .unwrap_or_default();
                        let kind = notif
                            .params
                            .get("value")
                            .and_then(|v| v.get("kind"))
                            .and_then(|k| k.as_str())
                            .unwrap_or("");
                        match kind {
                            "begin" => {
                                active_tokens.insert(token);
                                indexing_bg.store(true, Ordering::SeqCst);
                            }
                            "end" => {
                                active_tokens.remove(&token);
                                indexing_bg.store(!active_tokens.is_empty(), Ordering::SeqCst);
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
            }
        });

        let root_uri = path_to_file_uri(&workspace_root);
        let root_name = workspace_root
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("workspace")
            .to_string();

        let mut init_params = json!({
            "processId": std::process::id(),
            "rootUri": root_uri,
            "workspaceFolders": [{ "uri": root_uri, "name": root_name }],
            "clientInfo": { "name": "JarvisAgent", "version": env!("CARGO_PKG_VERSION") },
            "capabilities": {
                "textDocument": {
                    "synchronization": {
                        "didSave": true,
                        "dynamicRegistration": false
                    },
                    "definition": { "linkSupport": true },
                    "references": {},
                    "hover": { "contentFormat": ["markdown", "plaintext"] },
                    "documentSymbol": { "hierarchicalDocumentSymbolSupport": true },
                    "publishDiagnostics": { "relatedInformation": false }
                },
                "workspace": {
                    "workspaceFolders": true,
                    "symbol": {}
                },
                "window": {
                    "workDoneProgress": true
                }
            }
        });

        // TypeScript 语言服务器需要找到 tsserver.js：
        // 优先使用项目自带的 node_modules/typescript，若项目未安装（如纯 JS 或多语言项目）
        // 则自动回落到受管目录 data/lsp/typescript/node_modules/typescript/lib/tsserver.js
        if language == LspLanguage::TypeScript {
            if let Some(tsserver_path) = resolve_tsserver_path(&workspace_root) {
                init_params["initializationOptions"] = json!({
                    "tsserver": {
                        "path": tsserver_path.to_string_lossy()
                    }
                });
            }
        } else if language == LspLanguage::Rust {
            // Tauri 等混合项目的 Cargo.toml 位于子目录 src-tauri/Cargo.toml：
            // 若根目录无 Cargo.toml 但子目录存在，显式声明 linkedProjects 让 rust-analyzer 正常建索引
            if !workspace_root.join("Cargo.toml").is_file() {
                let tauri_manifest = workspace_root.join("src-tauri").join("Cargo.toml");
                if tauri_manifest.is_file() {
                    init_params["initializationOptions"] = json!({
                        "linkedProjects": [tauri_manifest.to_string_lossy()]
                    });
                }
            }
        }

        if let Err(err) = transport
            .request("initialize", init_params, INIT_TIMEOUT)
            .await
        {
            notif_task.abort();
            transport.close().await;
            return Err(err);
        }
        let _ = transport.notify("initialized", json!({}));

        Ok(Self {
            language,
            workspace_root,
            server_name,
            transport,
            opened_docs: Mutex::new(HashMap::new()),
            diagnostics,
            diag_notify,
            indexing,
            notif_task: Mutex::new(Some(notif_task)),
        })
    }

    pub fn is_alive(&self) -> bool {
        self.transport.is_alive()
    }

    pub fn is_indexing(&self) -> bool {
        self.indexing.load(Ordering::SeqCst)
    }

    /// 确保目标文件已通过 `textDocument/didOpen` 同步到 LSP Server。
    pub async fn ensure_document_open(&self, path: &Path) -> Result<String, LspTransportError> {
        let uri = path_to_file_uri(path);
        let key = normalize_uri_key(&uri);
        {
            let guard = self.opened_docs.lock().await;
            if guard.contains_key(&key) {
                return Ok(uri);
            }
        }
        let text = tokio::fs::read_to_string(path).await.unwrap_or_default();
        let lang_id = self.language.lsp_language_id(path);
        self.transport.notify(
            "textDocument/didOpen",
            json!({
                "textDocument": {
                    "uri": uri,
                    "languageId": lang_id,
                    "version": 1,
                    "text": text
                }
            }),
        )?;
        self.opened_docs.lock().await.insert(key, 1);
        Ok(uri)
    }

    /// 文件写盘后同步最新全文到 LSP Server（`didOpen` 或 `didChange` + `didSave`），
    /// 并短暂等待新诊断收敛。
    pub async fn sync_saved_file(
        &self,
        path: &Path,
        new_content: &str,
        wait_timeout: Duration,
    ) -> Result<Vec<LspDiagnostic>, LspTransportError> {
        let uri = path_to_file_uri(path);
        let key = normalize_uri_key(&uri);
        let lang_id = self.language.lsp_language_id(path);

        let notified = self.diag_notify.notified();
        {
            let mut guard = self.opened_docs.lock().await;
            if let Some(ver) = guard.get_mut(&key) {
                *ver += 1;
                let next_ver = *ver;
                self.transport.notify(
                    "textDocument/didChange",
                    json!({
                        "textDocument": { "uri": uri, "version": next_ver },
                        "contentChanges": [{ "text": new_content }]
                    }),
                )?;
            } else {
                self.transport.notify(
                    "textDocument/didOpen",
                    json!({
                        "textDocument": {
                            "uri": uri,
                            "languageId": lang_id,
                            "version": 1,
                            "text": new_content
                        }
                    }),
                )?;
                guard.insert(key.clone(), 1);
            }
        }
        self.transport.notify(
            "textDocument/didSave",
            json!({
                "textDocument": { "uri": uri },
                "text": new_content
            }),
        )?;

        // 短暂等待 Server 推送最新诊断，避免拖慢简单写盘
        let _ = tokio::time::timeout(wait_timeout, notified).await;
        Ok(self
            .diagnostics
            .lock()
            .await
            .get(&key)
            .cloned()
            .unwrap_or_default())
    }

    /// 查询符号定义坐标（`textDocument/definition`）。
    pub async fn definition(
        &self,
        path: &Path,
        line_0: u32,
        character_0: u32,
    ) -> Result<Vec<LspLocation>, LspTransportError> {
        let uri = self.ensure_document_open(path).await?;
        let res = self
            .transport
            .request(
                "textDocument/definition",
                json!({
                    "textDocument": { "uri": uri },
                    "position": { "line": line_0, "character": character_0 }
                }),
                QUERY_TIMEOUT,
            )
            .await?;
        Ok(parse_locations(&res))
    }

    /// 查询符号全部引用坐标（`textDocument/references`）。
    pub async fn references(
        &self,
        path: &Path,
        line_0: u32,
        character_0: u32,
        include_declaration: bool,
    ) -> Result<Vec<LspLocation>, LspTransportError> {
        let uri = self.ensure_document_open(path).await?;
        let res = self
            .transport
            .request(
                "textDocument/references",
                json!({
                    "textDocument": { "uri": uri },
                    "position": { "line": line_0, "character": character_0 },
                    "context": { "includeDeclaration": include_declaration }
                }),
                QUERY_TIMEOUT,
            )
            .await?;
        Ok(parse_locations(&res))
    }

    /// 全工作区模糊/精确符号搜索（`workspace/symbol`）。
    ///
    /// 冷启动后台建索引期间（`is_indexing() == true`）使用更短的超时（2 秒），
    /// 避免调用方干等 8 秒才降级回毫秒级正则引擎，同时仍允许小项目快速返回语义结果。
    pub async fn workspace_symbol(
        &self,
        query: &str,
    ) -> Result<Vec<LspWorkspaceSymbol>, LspTransportError> {
        let timeout = if self.is_indexing() {
            Duration::from_secs(2)
        } else {
            QUERY_TIMEOUT
        };
        let res = self
            .transport
            .request("workspace/symbol", json!({ "query": query }), timeout)
            .await?;
        Ok(parse_workspace_symbols(&res))
    }

    /// 提取单文件层级符号树（`textDocument/documentSymbol`）。
    pub async fn document_symbols(
        &self,
        path: &Path,
    ) -> Result<Vec<LspDocumentSymbol>, LspTransportError> {
        let uri = self.ensure_document_open(path).await?;
        let res = self
            .transport
            .request(
                "textDocument/documentSymbol",
                json!({ "textDocument": { "uri": uri } }),
                QUERY_TIMEOUT,
            )
            .await?;
        Ok(parse_document_symbols(&res))
    }

    /// 查询指定坐标的悬停类型签名与文档注释（`textDocument/hover`）。
    pub async fn hover(
        &self,
        path: &Path,
        line_0: u32,
        character_0: u32,
    ) -> Result<Option<String>, LspTransportError> {
        let uri = self.ensure_document_open(path).await?;
        let res = self
            .transport
            .request(
                "textDocument/hover",
                json!({
                    "textDocument": { "uri": uri },
                    "position": { "line": line_0, "character": character_0 }
                }),
                QUERY_TIMEOUT,
            )
            .await?;
        Ok(parse_hover_markdown(&res))
    }

    /// 获取指定文件的当前编译诊断（若尚未打开则先 didOpen 并短暂等待推送）。
    pub async fn diagnostics_for_path(
        &self,
        path: &Path,
        wait_if_empty: Duration,
    ) -> Result<Vec<LspDiagnostic>, LspTransportError> {
        let uri = self.ensure_document_open(path).await?;
        let key = normalize_uri_key(&uri);
        {
            let guard = self.diagnostics.lock().await;
            if let Some(existing) = guard.get(&key) {
                return Ok(existing.clone());
            }
        }
        let notified = self.diag_notify.notified();
        let _ = tokio::time::timeout(wait_if_empty, notified).await;
        Ok(self
            .diagnostics
            .lock()
            .await
            .get(&key)
            .cloned()
            .unwrap_or_default())
    }

    /// 优雅关闭 LSP Server（`shutdown` -> `exit`，超时强杀）。
    pub async fn shutdown(&self) {
        if self.transport.is_alive() {
            let _ = self
                .transport
                .request("shutdown", Value::Null, Duration::from_secs(2))
                .await;
            let _ = self.transport.notify("exit", Value::Null);
        }
        if let Some(handle) = self.notif_task.lock().await.take() {
            handle.abort();
        }
        self.transport.close().await;
    }
}

fn resolve_tsserver_path(workspace_root: &Path) -> Option<PathBuf> {
    let ws_ts = workspace_root
        .join("node_modules")
        .join("typescript")
        .join("lib")
        .join("tsserver.js");
    if ws_ts.is_file() {
        return Some(ws_ts);
    }
    let managed = LspLanguage::TypeScript
        .managed_dir()?
        .join("node_modules")
        .join("typescript")
        .join("lib")
        .join("tsserver.js");
    if managed.is_file() {
        return Some(managed);
    }
    None
}

fn normalize_uri_key(uri: &str) -> String {
    file_uri_to_path(uri)
        .map(|p| path_to_file_uri(&p))
        .unwrap_or_else(|| uri.to_string())
}

fn parse_locations(value: &Value) -> Vec<LspLocation> {
    let mut out = Vec::new();
    match value {
        Value::Array(items) => {
            for item in items {
                if let Some(loc) = parse_single_location(item) {
                    out.push(loc);
                }
            }
        }
        Value::Object(_) => {
            if let Some(loc) = parse_single_location(value) {
                out.push(loc);
            }
        }
        _ => {}
    }
    out
}

fn parse_single_location(item: &Value) -> Option<LspLocation> {
    // 兼容 Location (`uri` + `range`) 与 LocationLink (`targetUri` + `targetSelectionRange`/`targetRange`)
    let uri = item
        .get("uri")
        .or_else(|| item.get("targetUri"))
        .and_then(|u| u.as_str())?;
    let range = item
        .get("range")
        .or_else(|| item.get("targetSelectionRange"))
        .or_else(|| item.get("targetRange"))?;
    let start = range.get("start")?;
    let line = start.get("line")?.as_u64()? as u32;
    let character = start.get("character")?.as_u64()? as u32;
    let path = file_uri_to_path(uri)?;
    Some(LspLocation {
        path,
        line,
        character,
    })
}

fn symbol_kind_name(code: u64) -> &'static str {
    match code {
        2 => "module",
        3 => "namespace",
        5 => "class",
        6 => "method",
        7 => "property",
        8 => "field",
        9 => "constructor",
        10 => "enum",
        11 => "interface",
        12 => "function",
        13 => "variable",
        14 => "constant",
        22 => "enum_member",
        23 => "struct",
        26 => "type_param",
        _ => "symbol",
    }
}

fn parse_workspace_symbols(value: &Value) -> Vec<LspWorkspaceSymbol> {
    let Some(items) = value.as_array() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        let Some(name) = item.get("name").and_then(|v| v.as_str()) else {
            continue;
        };
        let kind = symbol_kind_name(item.get("kind").and_then(|v| v.as_u64()).unwrap_or(0));
        let Some(loc) = item.get("location").and_then(parse_single_location) else {
            continue;
        };
        let container_name = item
            .get("containerName")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        out.push(LspWorkspaceSymbol {
            name: name.to_string(),
            kind,
            path: loc.path,
            line: loc.line + 1,
            container_name,
        });
    }
    out
}

fn parse_document_symbols(value: &Value) -> Vec<LspDocumentSymbol> {
    let Some(items) = value.as_array() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        if let Some(sym) = parse_single_document_symbol(item) {
            out.push(sym);
        }
    }
    out
}

fn parse_single_document_symbol(item: &Value) -> Option<LspDocumentSymbol> {
    let name = item.get("name")?.as_str()?.to_string();
    let kind = symbol_kind_name(item.get("kind").and_then(|v| v.as_u64()).unwrap_or(0));
    let detail = item
        .get("detail")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(|s| s.trim().to_string());

    // 兼容层级 DocumentSymbol (`range`) 与扁平 SymbolInformation (`location.range`)
    let range = item
        .get("range")
        .or_else(|| item.get("location").and_then(|l| l.get("range")))?;
    let start_line = range.get("start")?.get("line")?.as_u64()? as u32 + 1;
    let end_line = range
        .get("end")
        .and_then(|e| e.get("line"))
        .and_then(|l| l.as_u64())
        .map(|l| l as u32 + 1)
        .unwrap_or(start_line);

    let children = item
        .get("children")
        .and_then(|c| c.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(parse_single_document_symbol)
                .collect()
        })
        .unwrap_or_default();

    Some(LspDocumentSymbol {
        name,
        kind,
        start_line,
        end_line,
        detail,
        children,
    })
}

fn parse_hover_markdown(value: &Value) -> Option<String> {
    if value.is_null() {
        return None;
    }
    let contents = value.get("contents")?;
    let text = extract_markup_text(contents);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn extract_markup_text(val: &Value) -> String {
    match val {
        Value::String(s) => s.clone(),
        Value::Object(map) => {
            if let Some(v) = map.get("value").and_then(|v| v.as_str()) {
                if let Some(lang) = map.get("language").and_then(|l| l.as_str()) {
                    return format!("```{}\n{}\n```", lang, v);
                }
                return v.to_string();
            }
            String::new()
        }
        Value::Array(arr) => arr
            .iter()
            .map(extract_markup_text)
            .filter(|s| !s.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n\n"),
        _ => String::new(),
    }
}

fn parse_diagnostics_array(arr: Option<&Vec<Value>>) -> Vec<LspDiagnostic> {
    let Some(items) = arr else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        let severity = item.get("severity").and_then(|s| s.as_u64()).unwrap_or(1) as u8;
        let start = item.get("range").and_then(|r| r.get("start"));
        let line = start
            .and_then(|s| s.get("line"))
            .and_then(|l| l.as_u64())
            .unwrap_or(0) as u32
            + 1;
        let col = start
            .and_then(|s| s.get("character"))
            .and_then(|c| c.as_u64())
            .unwrap_or(0) as u32
            + 1;
        let code = item.get("code").and_then(|c| match c {
            Value::String(s) => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        });
        let source = item
            .get("source")
            .and_then(|s| s.as_str())
            .map(ToString::to_string);
        let message = item
            .get("message")
            .and_then(|m| m.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if !message.is_empty() {
            out.push(LspDiagnostic {
                severity,
                line,
                col,
                code,
                source,
                message,
            });
        }
    }
    out
}
