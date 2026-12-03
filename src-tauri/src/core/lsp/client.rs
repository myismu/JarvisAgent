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
/// 初始化握手超时（15 秒，给常规语言服务器留出启动时间）
const INIT_TIMEOUT: Duration = Duration::from_secs(15);
/// Java (`jdtls`) JVM 冷启动握手超时（30 秒）
const INIT_TIMEOUT_JAVA: Duration = Duration::from_secs(30);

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

/// 规范化后的调用链上下游条目（用于 `LspInspect` 的 `incoming_calls` / `outgoing_calls`）
#[derive(Debug, Clone)]
pub struct LspCallHierarchyEntry {
    /// 调用方（incoming）或被调用方（outgoing）符号名
    pub name: String,
    /// 符号类别（function / method / constructor 等）
    pub kind: &'static str,
    /// 所属类、模块或签名补充说明
    pub detail: Option<String>,
    /// 所在文件路径
    pub path: PathBuf,
    /// 符号定义所在行号（1-based）
    pub line: u32,
    /// 实际调用点行号列表（1-based，来自 `fromRanges`）
    pub call_lines: Vec<u32>,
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
                    "callHierarchy": { "dynamicRegistration": false },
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
            // 为所有 Rust 工程统一注入面向 AI 编程助手的轻量初始化参数，压低冷启动内存尖峰与空闲常驻内存，
            // 并隔离 cargo.targetDir 避免与并发测试/开发构建争抢 target 文件锁（Tauri 混合布局自动附带 linkedProjects）
            init_params["initializationOptions"] =
                build_rust_analyzer_init_options(&workspace_root);
        }

        let init_timeout = if language == LspLanguage::Java {
            INIT_TIMEOUT_JAVA
        } else {
            INIT_TIMEOUT
        };
        if let Err(err) = transport
            .request("initialize", init_params, init_timeout)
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

    /// 返回底层语言服务器子进程 PID（用于系统内存归因统计）
    pub fn pid(&self) -> Option<u32> {
        self.transport.pid()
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

    /// 两阶段调用链准备：`textDocument/prepareCallHierarchy`，返回首个匹配的原始 `CallHierarchyItem`。
    async fn prepare_call_hierarchy(
        &self,
        path: &Path,
        line_0: u32,
        character_0: u32,
    ) -> Result<Option<Value>, LspTransportError> {
        let uri = self.ensure_document_open(path).await?;
        let res = self
            .transport
            .request(
                "textDocument/prepareCallHierarchy",
                json!({
                    "textDocument": { "uri": uri },
                    "position": { "line": line_0, "character": character_0 }
                }),
                QUERY_TIMEOUT,
            )
            .await?;
        Ok(res
            .as_array()
            .and_then(|arr| arr.first())
            .cloned()
            .filter(|v| v.is_object()))
    }

    /// 查询调用链上游（谁调用了目标函数/方法：`callHierarchy/incomingCalls`）。
    /// 返回 `Ok(None)` 表示该坐标无可用的调用层级符号。
    pub async fn incoming_calls(
        &self,
        path: &Path,
        line_0: u32,
        character_0: u32,
    ) -> Result<Option<(String, Vec<LspCallHierarchyEntry>)>, LspTransportError> {
        let Some(item) = self
            .prepare_call_hierarchy(path, line_0, character_0)
            .await?
        else {
            return Ok(None);
        };
        let target_name = item
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("symbol")
            .to_string();
        let res = self
            .transport
            .request(
                "callHierarchy/incomingCalls",
                json!({ "item": item }),
                QUERY_TIMEOUT,
            )
            .await?;
        Ok(Some((
            target_name,
            parse_call_hierarchy_calls(&res, "from"),
        )))
    }

    /// 查询调用链下游（目标函数/方法内部调用了哪些函数：`callHierarchy/outgoingCalls`）。
    /// 返回 `Ok(None)` 表示该坐标无可用的调用层级符号。
    pub async fn outgoing_calls(
        &self,
        path: &Path,
        line_0: u32,
        character_0: u32,
    ) -> Result<Option<(String, Vec<LspCallHierarchyEntry>)>, LspTransportError> {
        let Some(item) = self
            .prepare_call_hierarchy(path, line_0, character_0)
            .await?
        else {
            return Ok(None);
        };
        let target_name = item
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("symbol")
            .to_string();
        let res = self
            .transport
            .request(
                "callHierarchy/outgoingCalls",
                json!({ "item": item }),
                QUERY_TIMEOUT,
            )
            .await?;
        Ok(Some((target_name, parse_call_hierarchy_calls(&res, "to"))))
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

/// 构造面向 AI 编程助手的 `rust-analyzer` 轻量 `initializationOptions`。
///
/// 设计取舍（与 `rust-analyzer --print-config-schema` 对齐）：
/// - 完整保留 Agent 所需的语义能力：定义跳转、引用查找、符号搜索、悬停、调用链与写盘实时编译诊断（`checkOnSave`）；
/// - 关闭冷启动全工作区暴力预热（`cachePriming.enable = false`）并收紧语法树缓存（`lru.capacity = 32`），显著降低空闲常驻内存；
/// - 限制主引擎工作线程（`numThreads = 2`）与后台 `cargo check` 并行编译数（`--jobs 2`），削平冷启动内存尖峰；
/// - 隔离检查产物目录（`cargo.targetDir = true`，落在 `target/rust-analyzer/`），避免与终端或多 Agent 的 `cargo test` / `tauri dev` 互相抢锁、冲刷增量缓存；
/// - 排除前端依赖、构建产物与运行期数据目录（`files.exclude`），关闭纯人工 IDE 交互项（自动导入补全、CodeLens）。
fn build_rust_analyzer_init_options(workspace_root: &Path) -> Value {
    let mut opts = json!({
        "cachePriming": {
            "enable": false
        },
        "lru": {
            "capacity": 32
        },
        "numThreads": 2,
        "cargo": {
            "targetDir": true,
            "buildScripts": {
                "rebuildOnSave": false
            }
        },
        "check": {
            "extraArgs": ["--jobs", "2"]
        },
        "files": {
            "exclude": [
                "node_modules",
                "dist",
                "data",
                ".git",
                ".screenshots",
                "target",
                "src-tauri/target"
            ]
        },
        "completion": {
            "autoimport": {
                "enable": false
            }
        },
        "lens": {
            "enable": false
        }
    });

    // Tauri 等混合项目的 Cargo.toml 位于子目录 src-tauri/Cargo.toml：
    // 若根目录无 Cargo.toml 但子目录存在，显式声明 linkedProjects 让 rust-analyzer 正常建索引
    if !workspace_root.join("Cargo.toml").is_file() {
        let tauri_manifest = workspace_root.join("src-tauri").join("Cargo.toml");
        if tauri_manifest.is_file() {
            if let Some(map) = opts.as_object_mut() {
                map.insert(
                    "linkedProjects".to_string(),
                    json!([tauri_manifest.to_string_lossy()]),
                );
            }
        }
    }

    opts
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

/// 解析 `callHierarchy/incomingCalls`（`item_field = "from"`）与
/// `callHierarchy/outgoingCalls`（`item_field = "to"`）的返回数组。
fn parse_call_hierarchy_calls(value: &Value, item_field: &str) -> Vec<LspCallHierarchyEntry> {
    let Some(items) = value.as_array() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in items {
        let Some(target) = entry.get(item_field) else {
            continue;
        };
        let Some(name) = target.get("name").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(uri) = target.get("uri").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(path) = file_uri_to_path(uri) else {
            continue;
        };
        let kind = symbol_kind_name(target.get("kind").and_then(|v| v.as_u64()).unwrap_or(0));
        let detail = target
            .get("detail")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        let range = target.get("selectionRange").or_else(|| target.get("range"));
        let line = range
            .and_then(|r| r.get("start"))
            .and_then(|s| s.get("line"))
            .and_then(|l| l.as_u64())
            .unwrap_or(0) as u32
            + 1;
        let mut call_lines: Vec<u32> = entry
            .get("fromRanges")
            .and_then(|v| v.as_array())
            .map(|ranges| {
                ranges
                    .iter()
                    .filter_map(|r| {
                        r.get("start")
                            .and_then(|s| s.get("line"))
                            .and_then(|l| l.as_u64())
                            .map(|l| l as u32 + 1)
                    })
                    .collect()
            })
            .unwrap_or_default();
        call_lines.sort_unstable();
        call_lines.dedup();

        out.push(LspCallHierarchyEntry {
            name: name.to_string(),
            kind,
            detail,
            path,
            line,
            call_lines,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    async fn read_lsp_frame<R: tokio::io::AsyncRead + Unpin>(
        reader: &mut BufReader<R>,
    ) -> Option<Value> {
        let mut content_len: Option<usize> = None;
        let mut header_line = String::new();
        loop {
            header_line.clear();
            let n = reader.read_line(&mut header_line).await.ok()?;
            if n == 0 {
                return None;
            }
            let trimmed = header_line.trim();
            if trimmed.is_empty() {
                break;
            }
            if let Some(rest) = trimmed.strip_prefix("Content-Length:") {
                content_len = rest.trim().parse::<usize>().ok();
            }
        }
        let len = content_len?;
        let mut buf = vec![0u8; len];
        reader.read_exact(&mut buf).await.ok()?;
        serde_json::from_slice(&buf).ok()
    }

    async fn write_lsp_frame<W: tokio::io::AsyncWrite + Unpin>(writer: &mut W, payload: &Value) {
        let body = serde_json::to_string(payload).unwrap();
        let frame = format!("Content-Length: {}\r\n\r\n{}", body.len(), body);
        let _ = writer.write_all(frame.as_bytes()).await;
        let _ = writer.flush().await;
    }

    #[tokio::test]
    async fn call_hierarchy_incoming_and_outgoing_round_trip() {
        let tmp = tempfile::TempDir::new().unwrap();
        let service_file = tmp.path().join("OrderService.java");
        let controller_file = tmp.path().join("OrderController.java");
        let mapper_file = tmp.path().join("OrderMapper.java");
        std::fs::write(&service_file, "class OrderService { void cancel() {} }\n").unwrap();
        std::fs::write(&controller_file, "class OrderController {}\n").unwrap();
        std::fs::write(&mapper_file, "interface OrderMapper {}\n").unwrap();

        let service_uri = path_to_file_uri(&service_file);
        let controller_uri = path_to_file_uri(&controller_file);
        let mapper_uri = path_to_file_uri(&mapper_file);

        let (client_in, server_out) = tokio::io::duplex(64 * 1024);
        let (server_in, client_out) = tokio::io::duplex(64 * 1024);

        let server_task = tokio::spawn(async move {
            let mut reader = BufReader::new(server_in);
            let mut writer = server_out;
            while let Some(msg) = read_lsp_frame(&mut reader).await {
                let Some(id) = msg.get("id").cloned() else {
                    continue;
                };
                let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("");
                let result = match method {
                    "initialize" => json!({ "capabilities": { "callHierarchyProvider": true } }),
                    "textDocument/prepareCallHierarchy" => json!([{
                        "name": "cancel",
                        "kind": 6,
                        "detail": "OrderService",
                        "uri": service_uri,
                        "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 38 } },
                        "selectionRange": { "start": { "line": 0, "character": 26 }, "end": { "line": 0, "character": 32 } }
                    }]),
                    "callHierarchy/incomingCalls" => json!([{
                        "from": {
                            "name": "cancelOrder",
                            "kind": 6,
                            "detail": "OrderController",
                            "uri": controller_uri,
                            "range": { "start": { "line": 10, "character": 0 }, "end": { "line": 15, "character": 1 } },
                            "selectionRange": { "start": { "line": 10, "character": 8 }, "end": { "line": 10, "character": 19 } }
                        },
                        "fromRanges": [
                            { "start": { "line": 12, "character": 8 }, "end": { "line": 12, "character": 14 } }
                        ]
                    }]),
                    "callHierarchy/outgoingCalls" => json!([{
                        "to": {
                            "name": "updateStatus",
                            "kind": 6,
                            "detail": "OrderMapper",
                            "uri": mapper_uri,
                            "range": { "start": { "line": 4, "character": 0 }, "end": { "line": 4, "character": 20 } },
                            "selectionRange": { "start": { "line": 4, "character": 5 }, "end": { "line": 4, "character": 17 } }
                        },
                        "fromRanges": [
                            { "start": { "line": 2, "character": 4 }, "end": { "line": 2, "character": 16 } }
                        ]
                    }]),
                    "shutdown" => Value::Null,
                    _ => Value::Null,
                };
                write_lsp_frame(
                    &mut writer,
                    &json!({ "jsonrpc": "2.0", "id": id, "result": result }),
                )
                .await;
            }
        });

        let (transport, notif_rx) = LspTransport::from_io(client_in, client_out, None);
        let client = LspClient::from_transport(
            LspLanguage::Java,
            tmp.path().to_path_buf(),
            "jdtls".to_string(),
            transport,
            notif_rx,
        )
        .await
        .expect("Mock jdtls 握手应成功");

        let (in_target, incoming) = client
            .incoming_calls(&service_file, 0, 26)
            .await
            .unwrap()
            .expect("应返回上游调用链");
        assert_eq!(in_target, "cancel");
        assert_eq!(incoming.len(), 1);
        assert_eq!(incoming[0].name, "cancelOrder");
        assert_eq!(incoming[0].detail.as_deref(), Some("OrderController"));
        assert_eq!(incoming[0].line, 11);
        assert_eq!(incoming[0].call_lines, vec![13]);

        let (out_target, outgoing) = client
            .outgoing_calls(&service_file, 0, 26)
            .await
            .unwrap()
            .expect("应返回下游调用链");
        assert_eq!(out_target, "cancel");
        assert_eq!(outgoing.len(), 1);
        assert_eq!(outgoing[0].name, "updateStatus");
        assert_eq!(outgoing[0].detail.as_deref(), Some("OrderMapper"));
        assert_eq!(outgoing[0].line, 5);
        assert_eq!(outgoing[0].call_lines, vec![3]);

        client.shutdown().await;
        server_task.abort();
    }

    #[tokio::test]
    async fn call_hierarchy_returns_none_when_prepare_empty() {
        let tmp = tempfile::TempDir::new().unwrap();
        let file = tmp.path().join("main.go");
        std::fs::write(&file, "package main\n").unwrap();

        let (client_in, server_out) = tokio::io::duplex(16 * 1024);
        let (server_in, client_out) = tokio::io::duplex(16 * 1024);

        let server_task = tokio::spawn(async move {
            let mut reader = BufReader::new(server_in);
            let mut writer = server_out;
            while let Some(msg) = read_lsp_frame(&mut reader).await {
                let Some(id) = msg.get("id").cloned() else {
                    continue;
                };
                let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("");
                let result = match method {
                    "initialize" => json!({ "capabilities": {} }),
                    "textDocument/prepareCallHierarchy" => Value::Null,
                    _ => Value::Null,
                };
                write_lsp_frame(
                    &mut writer,
                    &json!({ "jsonrpc": "2.0", "id": id, "result": result }),
                )
                .await;
            }
        });

        let (transport, notif_rx) = LspTransport::from_io(client_in, client_out, None);
        let client = LspClient::from_transport(
            LspLanguage::Go,
            tmp.path().to_path_buf(),
            "gopls".to_string(),
            transport,
            notif_rx,
        )
        .await
        .unwrap();

        assert!(client.incoming_calls(&file, 0, 0).await.unwrap().is_none());
        client.shutdown().await;
        server_task.abort();
    }

    #[test]
    fn rust_analyzer_init_options_applies_memory_tuning_for_standard_crate() {
        let tmp = tempfile::TempDir::new().unwrap();
        std::fs::write(
            tmp.path().join("Cargo.toml"),
            "[package]\nname = \"demo\"\n",
        )
        .unwrap();

        let opts = build_rust_analyzer_init_options(tmp.path());
        assert_eq!(opts["cachePriming"]["enable"], json!(false));
        assert_eq!(opts["lru"]["capacity"], json!(32));
        assert_eq!(opts["numThreads"], json!(2));
        assert_eq!(opts["cargo"]["targetDir"], json!(true));
        assert_eq!(opts["cargo"]["buildScripts"]["rebuildOnSave"], json!(false));
        assert_eq!(opts["check"]["extraArgs"], json!(["--jobs", "2"]));
        assert_eq!(opts["completion"]["autoimport"]["enable"], json!(false));
        assert_eq!(opts["lens"]["enable"], json!(false));
        assert!(opts["files"]["exclude"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "node_modules"));
        assert!(
            opts.get("linkedProjects").is_none(),
            "标准根目录 Cargo.toml 项目不应额外注入 linkedProjects"
        );
    }

    #[test]
    fn rust_analyzer_init_options_adds_linked_projects_for_tauri_layout() {
        let tmp = tempfile::TempDir::new().unwrap();
        let tauri_dir = tmp.path().join("src-tauri");
        std::fs::create_dir_all(&tauri_dir).unwrap();
        let manifest = tauri_dir.join("Cargo.toml");
        std::fs::write(&manifest, "[package]\nname = \"app\"\n").unwrap();

        let opts = build_rust_analyzer_init_options(tmp.path());
        assert_eq!(opts["cachePriming"]["enable"], json!(false));
        assert_eq!(opts["cargo"]["targetDir"], json!(true));
        let linked = opts["linkedProjects"]
            .as_array()
            .expect("Tauri 混合布局应自动附加 linkedProjects");
        assert_eq!(linked.len(), 1);
        assert_eq!(linked[0], json!(manifest.to_string_lossy()));
    }
}
