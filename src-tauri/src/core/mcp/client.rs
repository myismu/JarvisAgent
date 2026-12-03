//! # core/mcp/client.rs — rmcp 客户端封装（stdio 本地子进程 + Streamable HTTP）
//!
//! 职责：
//! - 封装 `rmcp 3.11.0` 的 `RunningService<RoleClient, McpClientHandler>`；
//! - Windows stdio 子进程处理：`.cmd`/`.bat` 脚本解析 + 复用 `NoWindow` 消除黑窗 + `stderr` 采集入环形缓冲与日志文件；
//! - Streamable HTTP 传输构造与自定义请求头透传；
//! - 支持调用超时与 `CancellationToken` 中断；
//! - 第一期不声明 `roots` / `sampling` / `elicitation` 能力，监听 `list_changed` 通知。

use crate::core::mcp::config::{
    CachedPromptArgument, CachedPromptInfo, CachedResourceInfo, CachedServerCapabilities,
    CachedToolInfo, McpAuthBridge, McpServerConfig, McpToolHints, McpTransportKind,
};
use crate::infra::config::data_paths;
use crate::infra::shell_command::NoWindow;
use chrono::Utc;
use futures_util::stream::BoxStream;
use http::{HeaderName, HeaderValue};
use rmcp::model::{
    CallToolRequestParams, ClientCapabilities, ClientConfig, ClientJsonRpcMessage,
    ClientNotification, ClientRequest, ContentBlock, GetPromptRequestParams, Implementation,
    PromptMessage, ReadResourceRequestParams, ResourceContents, Role,
};
use rmcp::service::{NotificationContext, RoleClient, RunningService, ServiceExt};
use rmcp::transport::streamable_http_client::{
    SseError, StreamableHttpClient, StreamableHttpClientTransport,
    StreamableHttpClientTransportConfig, StreamableHttpError, StreamableHttpPostResponse,
    StreamableHttpResponseLimits,
};
use rmcp::transport::TokioChildProcess;
use rmcp::ClientHandler;
use serde::{Deserialize, Serialize};
use sse_stream::Sse;
use std::collections::{HashMap, VecDeque};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use thiserror::Error;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use ts_rs::TS;

/// 内存日志环形缓冲上限（行数）
pub const MAX_LOG_RING_LINES: usize = 500;

/// MCP 工具返回文本最大字符数（与现有 tools_runner 50000 字符上限保持同一量级）
pub const MAX_MCP_TOOL_OUTPUT_CHARS: usize = 50_000;

/// MCP 客户端错误类型
#[derive(Debug, Error)]
pub enum McpClientError {
    #[error("配置无效: {0}")]
    InvalidConfig(String),
    #[error("启动子进程失败（请确认命令已安装并在 PATH 中）: {0}")]
    SpawnFailed(String),
    #[error("连接或握手超时（超过 {0} 秒）")]
    ConnectTimeout(u64),
    #[error("连接或握手失败: {0}")]
    ConnectFailed(String),
    #[error("调用超时（超过 {0} 秒）")]
    CallTimeout(u64),
    #[error("调用已被用户取消")]
    Cancelled,
    #[error("MCP 协议调用失败: {0}")]
    ProtocolError(String),
}

/// 服务端主动推送的列表变更事件（交由 McpManager 刷新缓存并推前端）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpListChangedKind {
    Tools,
    Resources,
    Prompts,
}

/// 单个服务的内存日志环形缓冲 + 可选文件落盘
#[derive(Debug, Clone)]
pub struct McpLogRing {
    server_name: String,
    lines: Arc<Mutex<VecDeque<String>>>,
    log_file: Option<PathBuf>,
}

impl McpLogRing {
    pub fn new(server_name: impl Into<String>, persist_to_disk: bool) -> Self {
        let name = server_name.into();
        let log_file = if persist_to_disk && data_paths::try_data_root().is_some() {
            Some(data_paths::mcp_logs_dir().join(format!("{}.log", name)))
        } else {
            None
        };
        Self {
            server_name: name,
            lines: Arc::new(Mutex::new(VecDeque::with_capacity(MAX_LOG_RING_LINES))),
            log_file,
        }
    }

    /// 追加一行日志（自动附带 UTC 时间戳，超出上限时淘汰最旧行）
    pub fn push(&self, line: &str) {
        let ts = Utc::now().format("%Y-%m-%d %H:%M:%S");
        let entry = format!("[{}] {}", ts, line.trim_end());
        if let Ok(mut guard) = self.lines.lock() {
            if guard.len() >= MAX_LOG_RING_LINES {
                guard.pop_front();
            }
            guard.push_back(entry.clone());
        }
        if let Some(ref path) = self.log_file {
            if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
                let _ = writeln!(f, "{}", entry);
            }
        }
    }

    /// 获取全部缓冲行（按时间从旧到新）
    pub fn snapshot(&self) -> Vec<String> {
        self.lines
            .lock()
            .map(|g| g.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// 获取最近 N 行摘要（用于失败状态展示）
    pub fn recent_summary(&self, max_lines: usize) -> String {
        let lines = self.snapshot();
        let start = lines.len().saturating_sub(max_lines);
        lines[start..].join("\n")
    }

    pub fn server_name(&self) -> &str {
        &self.server_name
    }
}

/// 实现 rmcp `ClientHandler`：不声明 roots/sampling/elicitation，转发 list_changed 与日志
#[derive(Clone)]
pub struct McpClientHandler {
    server_name: String,
    logs: McpLogRing,
    notify_tx: Option<mpsc::UnboundedSender<(String, McpListChangedKind)>>,
}

impl McpClientHandler {
    pub fn new(
        server_name: impl Into<String>,
        logs: McpLogRing,
        notify_tx: Option<mpsc::UnboundedSender<(String, McpListChangedKind)>>,
    ) -> Self {
        Self {
            server_name: server_name.into(),
            logs,
            notify_tx,
        }
    }
}

impl ClientHandler for McpClientHandler {
    fn get_info(&self) -> ClientConfig {
        let mut info = ClientConfig::default();
        info.capabilities = ClientCapabilities::default();
        info.client_info = Implementation::new("JarvisAgent", env!("CARGO_PKG_VERSION"));
        info
    }

    async fn on_tool_list_changed(&self, _context: NotificationContext<RoleClient>) {
        self.logs
            .push("[notify] 收到 tools/list_changed，刷新工具缓存");
        if let Some(ref tx) = self.notify_tx {
            let _ = tx.send((self.server_name.clone(), McpListChangedKind::Tools));
        }
    }

    async fn on_resource_list_changed(&self, _context: NotificationContext<RoleClient>) {
        self.logs
            .push("[notify] 收到 resources/list_changed，刷新资源缓存");
        if let Some(ref tx) = self.notify_tx {
            let _ = tx.send((self.server_name.clone(), McpListChangedKind::Resources));
        }
    }

    async fn on_prompt_list_changed(&self, _context: NotificationContext<RoleClient>) {
        self.logs
            .push("[notify] 收到 prompts/list_changed，刷新模板缓存");
        if let Some(ref tx) = self.notify_tx {
            let _ = tx.send((self.server_name.clone(), McpListChangedKind::Prompts));
        }
    }
}

/// 识别待发送的 MCP 客户端消息阶段（仅用于脱敏日志摘要，不打印载荷或凭据）
fn describe_client_message(message: &ClientJsonRpcMessage) -> &'static str {
    match message {
        ClientJsonRpcMessage::Request(req) => match &req.request {
            ClientRequest::InitializeRequest(_) => "initialize",
            ClientRequest::DiscoverRequest(_) => "server/discover",
            _ => "request",
        },
        ClientJsonRpcMessage::Notification(noti) => match &noti.notification {
            ClientNotification::InitializedNotification(_) => "notifications/initialized",
            _ => "notification",
        },
        ClientJsonRpcMessage::Response(_) => "response",
        ClientJsonRpcMessage::Error(_) => "error",
    }
}

/// 判断是否属于握手关键阶段（仅在握手阶段写入成功摘要，避免常规调用刷屏）
fn is_handshake_stage(label: &str) -> bool {
    matches!(
        label,
        "initialize" | "server/discover" | "notifications/initialized"
    )
}

/// 判断该消息是否无需服务端返回 JSON-RPC 响应体（通知/回包）
fn awaits_no_response(message: &ClientJsonRpcMessage) -> bool {
    matches!(
        message,
        ClientJsonRpcMessage::Notification(_)
            | ClientJsonRpcMessage::Response(_)
            | ClientJsonRpcMessage::Error(_)
    )
}

/// 将 `rmcp` 的 `StreamableHttpError` 格式化为携带完整 HTTP 诊断上下文的可读文本
fn format_streamable_http_error<E>(err: &StreamableHttpError<E>) -> String
where
    E: std::error::Error + Send + Sync + 'static,
{
    match err {
        StreamableHttpError::AuthRequired(e) => {
            format!(
                "HTTP 401 鉴权失败（WWW-Authenticate: {}）",
                e.www_authenticate_header
            )
        }
        StreamableHttpError::InsufficientScope(e) => {
            format!(
                "HTTP 403 权限范围不足（WWW-Authenticate: {}）",
                e.www_authenticate_header
            )
        }
        other => other.to_string(),
    }
}

/// 带握手兼容与真实 HTTP 诊断透传的 Streamable HTTP 客户端包装层
///
/// 解决 `rmcp 3.11.0` 默认客户端的两个痛点：
/// 1. 部分远程 MCP 服务端对 `notifications/initialized` 返回 `200 + text/event-stream`，
///    `rmcp` 默认将其判为 `Sse` 后在 `expect_accepted_or_json()` 处直接中止握手；
///    本包装层对无需响应体的通知/回包将 `Sse` 归一化为 `Accepted`；
/// 2. `rmcp` 在 `notifications/initialized` 阶段遇错会直接退出后台 Worker，
///    导致上层仅看到被遮蔽的 `Transport channel closed`；本包装层将真实底层错误写入
///    `McpLogRing` 与 `last_error`，确保用户和排错日志都能看到真实 HTTP 原因。
#[derive(Clone)]
struct DiagnosticStreamableHttpClient<C> {
    inner: C,
    logs: McpLogRing,
    last_error: Arc<Mutex<Option<String>>>,
    /// 握手阶段探测到服务端不认会话 ID 后置位：后续请求不带会话、不开 SSE 流、不发 DELETE
    stateless: Arc<AtomicBool>,
}

impl<C> DiagnosticStreamableHttpClient<C> {
    fn new(inner: C, logs: McpLogRing, last_error: Arc<Mutex<Option<String>>>) -> Self {
        Self {
            inner,
            logs,
            last_error,
            stateless: Arc::new(AtomicBool::new(false)),
        }
    }

    fn record_error(&self, stage: &str, detail: &str, overwrite: bool) {
        self.logs
            .push(&format!("[http] {} 失败: {}", stage, detail));
        if let Ok(mut guard) = self.last_error.lock() {
            if overwrite || guard.is_none() {
                *guard = Some(format!("{}: {}", stage, detail));
            }
        }
    }
}

impl<C> StreamableHttpClient for DiagnosticStreamableHttpClient<C>
where
    C: StreamableHttpClient + Sync,
{
    type Error = C::Error;

    async fn post_message(
        &self,
        uri: Arc<str>,
        message: ClientJsonRpcMessage,
        session_id: Option<Arc<str>>,
        auth_header: Option<String>,
        custom_headers: HashMap<HeaderName, HeaderValue>,
    ) -> Result<StreamableHttpPostResponse, StreamableHttpError<Self::Error>> {
        self.post_message_with_response_limits(
            uri,
            message,
            session_id,
            auth_header,
            custom_headers,
            StreamableHttpResponseLimits::default(),
        )
        .await
    }

    async fn post_message_with_max_sse_event_size(
        &self,
        uri: Arc<str>,
        message: ClientJsonRpcMessage,
        session_id: Option<Arc<str>>,
        auth_header: Option<String>,
        custom_headers: HashMap<HeaderName, HeaderValue>,
        max_sse_event_size: usize,
    ) -> Result<StreamableHttpPostResponse, StreamableHttpError<Self::Error>> {
        let mut limits = StreamableHttpResponseLimits::default();
        limits.max_sse_event_size = max_sse_event_size;
        self.post_message_with_response_limits(
            uri,
            message,
            session_id,
            auth_header,
            custom_headers,
            limits,
        )
        .await
    }

    async fn post_message_with_response_limits(
        &self,
        uri: Arc<str>,
        message: ClientJsonRpcMessage,
        session_id: Option<Arc<str>>,
        auth_header: Option<String>,
        custom_headers: HashMap<HeaderName, HeaderValue>,
        limits: StreamableHttpResponseLimits,
    ) -> Result<StreamableHttpPostResponse, StreamableHttpError<Self::Error>> {
        let label = describe_client_message(&message);
        let handshake = is_handshake_stage(label);
        let no_reply_needed = awaits_no_response(&message);
        // 已降级为无状态模式时，所有请求都不再携带会话 ID
        let session_id = if self.stateless.load(Ordering::SeqCst) {
            None
        } else {
            session_id
        };

        // 仅在握手第二步且携带会话 ID 时预留一份无状态重试副本，避免常规调用产生克隆开销
        let stateless_retry_ctx = if label == "notifications/initialized" && session_id.is_some() {
            Some((
                uri.clone(),
                message.clone(),
                auth_header.clone(),
                custom_headers.clone(),
            ))
        } else {
            None
        };

        match self
            .inner
            .post_message_with_response_limits(
                uri,
                message,
                session_id,
                auth_header,
                custom_headers,
                limits,
            )
            .await
        {
            Ok(StreamableHttpPostResponse::Accepted) => {
                if handshake {
                    self.logs
                        .push(&format!("[http] POST {} -> Accepted", label));
                }
                Ok(StreamableHttpPostResponse::Accepted)
            }
            Ok(StreamableHttpPostResponse::Json(msg, sid)) => {
                let clean_sid = sid.filter(|s| !s.trim().is_empty());
                if handshake {
                    let sid_hint = match &clean_sid {
                        Some(s) => format!("已分配会话, len={}", s.len()),
                        None => "无状态".to_string(),
                    };
                    self.logs
                        .push(&format!("[http] POST {} -> JSON（{}）", label, sid_hint));
                }
                Ok(StreamableHttpPostResponse::Json(msg, clean_sid))
            }
            Ok(StreamableHttpPostResponse::Sse(stream, sid)) => {
                let clean_sid = sid.filter(|s| !s.trim().is_empty());
                if no_reply_needed {
                    self.logs.push(&format!(
                        "[http] POST {} 返回 text/event-stream，按通知语义归一化为 Accepted",
                        label
                    ));
                    Ok(StreamableHttpPostResponse::Accepted)
                } else {
                    if handshake {
                        let sid_hint = match &clean_sid {
                            Some(s) => format!("已分配会话, len={}", s.len()),
                            None => "无状态".to_string(),
                        };
                        self.logs
                            .push(&format!("[http] POST {} -> SSE（{}）", label, sid_hint));
                    }
                    Ok(StreamableHttpPostResponse::Sse(stream, clean_sid))
                }
            }
            Ok(other) => Ok(other),
            Err(StreamableHttpError::SessionExpired) if stateless_retry_ctx.is_some() => {
                // 服务端在 initialize 时下发了会话 ID，却在紧随其后的 initialized 通知上回 404：
                // 先实际发一次不带会话 ID 的无状态重试——
                // 1) 若成功，证明服务端按无状态模式工作，自动切换无状态模式并放行后续调用；
                // 2) 若依然失败，reqwest 会在无会话路径下读取真实的 HTTP 404 响应体，彻底暴露根因。
                let (retry_uri, retry_msg, retry_auth, retry_headers) =
                    stateless_retry_ctx.expect("checked is_some above");
                self.logs.push(
                    "[http] POST notifications/initialized 携带会话 ID 返回 HTTP 404，尝试无状态重试",
                );
                match self
                    .inner
                    .post_message_with_response_limits(
                        retry_uri,
                        retry_msg,
                        None,
                        retry_auth,
                        retry_headers,
                        limits,
                    )
                    .await
                {
                    Ok(
                        StreamableHttpPostResponse::Accepted
                        | StreamableHttpPostResponse::Json(..)
                        | StreamableHttpPostResponse::Sse(..),
                    ) => {
                        self.stateless.store(true, Ordering::SeqCst);
                        self.logs.push(
                            "[http] 无状态重试 notifications/initialized 成功，后续请求自动切换无状态模式",
                        );
                        Ok(StreamableHttpPostResponse::Accepted)
                    }
                    Ok(other) => {
                        self.stateless.store(true, Ordering::SeqCst);
                        Ok(other)
                    }
                    Err(retry_err) => {
                        let detail = format_streamable_http_error(&retry_err);
                        self.record_error(
                            "POST notifications/initialized（无状态重试仍失败）",
                            &detail,
                            true,
                        );
                        Err(retry_err)
                    }
                }
            }
            Err(err) => {
                let detail = format_streamable_http_error(&err);
                self.record_error(&format!("POST {}", label), &detail, true);
                Err(err)
            }
        }
    }

    async fn delete_session(
        &self,
        uri: Arc<str>,
        session_id: Arc<str>,
        auth_header: Option<String>,
        custom_headers: HashMap<HeaderName, HeaderValue>,
    ) -> Result<(), StreamableHttpError<Self::Error>> {
        // 无状态模式下服务端没有可清理的会话，直接视为成功
        if self.stateless.load(Ordering::SeqCst) {
            return Ok(());
        }
        self.inner
            .delete_session(uri, session_id, auth_header, custom_headers)
            .await
    }

    async fn get_stream(
        &self,
        uri: Arc<str>,
        session_id: Option<Arc<str>>,
        last_event_id: Option<String>,
        auth_header: Option<String>,
        custom_headers: HashMap<HeaderName, HeaderValue>,
    ) -> Result<BoxStream<'static, Result<Sse, SseError>>, StreamableHttpError<Self::Error>> {
        self.get_stream_with_max_sse_event_size(
            uri,
            session_id,
            last_event_id,
            auth_header,
            custom_headers,
            StreamableHttpResponseLimits::default().max_sse_event_size,
        )
        .await
    }

    async fn get_stream_with_max_sse_event_size(
        &self,
        uri: Arc<str>,
        session_id: Option<Arc<str>>,
        last_event_id: Option<String>,
        auth_header: Option<String>,
        custom_headers: HashMap<HeaderName, HeaderValue>,
        max_sse_event_size: usize,
    ) -> Result<BoxStream<'static, Result<Sse, SseError>>, StreamableHttpError<Self::Error>> {
        // 已降级为无状态模式：服务端不认会话，不再开独立 SSE 事件流（MCP 规范允许）
        if self.stateless.load(Ordering::SeqCst) {
            return Err(StreamableHttpError::ServerDoesNotSupportSse);
        }
        match self
            .inner
            .get_stream_with_max_sse_event_size(
                uri,
                session_id,
                last_event_id,
                auth_header,
                custom_headers,
                max_sse_event_size,
            )
            .await
        {
            Ok(stream) => Ok(stream),
            Err(err) => {
                // 服务端显式返回 405 表示不支持独立 SSE 事件流，属 MCP 规范允许的正常降级
                if !matches!(err, StreamableHttpError::ServerDoesNotSupportSse) {
                    let detail = format_streamable_http_error(&err);
                    self.record_error("GET SSE", &detail, false);
                }
                Err(err)
            }
        }
    }
}

/// 将 `rmcp` 握手失败错误与包装层捕获的真实 HTTP 错误合并，避免被 `Transport channel closed` 遮蔽
fn enrich_http_connect_error(
    err: McpClientError,
    last_error: &Arc<Mutex<Option<String>>>,
    logs: &McpLogRing,
) -> McpClientError {
    match err {
        McpClientError::ConnectFailed(msg) => {
            let captured = last_error.lock().ok().and_then(|g| g.clone());
            let final_msg = match captured {
                Some(detail) if !msg.contains(&detail) => {
                    format!("{}（底层 HTTP 详情: {}）", msg, detail)
                }
                _ => msg,
            };
            logs.push(&format!("[client] MCP 握手失败: {}", final_msg));
            McpClientError::ConnectFailed(final_msg)
        }
        other => {
            logs.push(&format!("[client] MCP 握手失败: {}", other));
            other
        }
    }
}

/// 渲染后的 Prompt 消息条目（供前端展示与填入输入框草稿）
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct RenderedPromptMessage {
    pub role: String,
    pub text: String,
}

/// 单个活跃的 MCP Client 连接会话
pub struct McpClientSession {
    service: RunningService<RoleClient, McpClientHandler>,
    logs: McpLogRing,
    /// stdio 模式下外部 MCP 子进程 PID（HTTP 传输或进程内 Mock 测试为 None）
    child_pid: Option<u32>,
}

impl McpClientSession {
    /// 根据服务配置建立连接（stdio 或 Streamable HTTP），含启动超时保护
    pub async fn connect(
        server_name: &str,
        config: &McpServerConfig,
        logs: McpLogRing,
        notify_tx: Option<mpsc::UnboundedSender<(String, McpListChangedKind)>>,
    ) -> Result<Self, McpClientError> {
        let kind = config.validate().map_err(McpClientError::InvalidConfig)?;
        let timeout_secs = config.startup_timeout_sec;

        match kind {
            McpTransportKind::Stdio => {
                Self::connect_stdio(server_name, config, logs, notify_tx, timeout_secs).await
            }
            McpTransportKind::StreamableHttp => {
                Self::connect_http(server_name, config, logs, notify_tx, timeout_secs).await
            }
        }
    }

    /// 实时解析 MCP 凭据桥接令牌（绝不落盘、绝不打印至任何日志缓冲）
    async fn resolve_bridged_github_token(
        config: &McpServerConfig,
    ) -> Result<Option<String>, McpClientError> {
        match config.auth_bridge {
            Some(McpAuthBridge::Github) => {
                let tokens = crate::core::github::oauth::ensure_valid_access_token(false)
                    .await
                    .map_err(|_| {
                        McpClientError::InvalidConfig(
                            "该 MCP 服务已启用 GitHub 登录态桥接，请先在「设置 -> 账号」中登录 GitHub"
                                .to_string(),
                        )
                    })?;
                Ok(Some(tokens.access_token))
            }
            None => Ok(None),
        }
    }

    /// 本地 stdio 子进程连接（Windows 上兼容 `.cmd` 脚本并强制 `NoWindow` 消除黑窗）
    async fn connect_stdio(
        server_name: &str,
        config: &McpServerConfig,
        logs: McpLogRing,
        notify_tx: Option<mpsc::UnboundedSender<(String, McpListChangedKind)>>,
        timeout_secs: u64,
    ) -> Result<Self, McpClientError> {
        let raw_cmd = config
            .command
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| McpClientError::InvalidConfig("缺少 command".to_string()))?;

        let bridged_token = Self::resolve_bridged_github_token(config).await?;

        let mut cmd = build_stdio_command(raw_cmd, &config.args);
        cmd.envs(&config.env);
        if let Some(ref token) = bridged_token {
            // 仅在用户未显式手工覆盖时动态注入 GitHub 临时访问令牌，绝不记录到磁盘或日志
            if !config.env.contains_key("GITHUB_PERSONAL_ACCESS_TOKEN") {
                cmd.env("GITHUB_PERSONAL_ACCESS_TOKEN", token);
                logs.push("[auth] 已动态桥接当前 GitHub 登录态令牌（stdio 环境变量）");
            }
        }
        if let Some(ref cwd) = config.cwd {
            if !cwd.trim().is_empty() {
                cmd.current_dir(cwd.trim());
            }
        }
        cmd.kill_on_drop(true);
        cmd.no_window();

        logs.push(&format!(
            "[stdio] 启动进程: {} {}",
            raw_cmd,
            config.args.join(" ")
        ));

        let (transport, stderr_opt) = TokioChildProcess::builder(cmd)
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| McpClientError::SpawnFailed(format!("{}: {}", raw_cmd, e)))?;
        let child_pid = transport.id();

        // 后台异步读取子进程 stderr，写入环形缓冲和日志文件
        if let Some(stderr) = stderr_opt {
            let log_clone = logs.clone();
            tokio::spawn(async move {
                let mut reader = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = reader.next_line().await {
                    log_clone.push(&format!("[stderr] {}", line));
                }
            });
        }

        let handler = McpClientHandler::new(server_name, logs.clone(), notify_tx);
        Self::serve_with_timeout_inner(handler, transport, logs, timeout_secs, child_pid).await
    }

    /// 远程 Streamable HTTP 连接（透传自定义请求头、显式 User-Agent 与动态桥接的 Bearer 认证）
    async fn connect_http(
        server_name: &str,
        config: &McpServerConfig,
        logs: McpLogRing,
        notify_tx: Option<mpsc::UnboundedSender<(String, McpListChangedKind)>>,
        timeout_secs: u64,
    ) -> Result<Self, McpClientError> {
        let url = config
            .url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| McpClientError::InvalidConfig("缺少 url".to_string()))?;

        let bridged_token = Self::resolve_bridged_github_token(config).await?;

        let mut custom_headers: HashMap<HeaderName, HeaderValue> = HashMap::new();
        for (k, v) in &config.headers {
            let name = HeaderName::from_bytes(k.trim().as_bytes()).map_err(|e| {
                McpClientError::InvalidConfig(format!("非法 HTTP Header 名 '{}': {}", k, e))
            })?;
            let value = HeaderValue::from_str(v).map_err(|e| {
                McpClientError::InvalidConfig(format!("非法 HTTP Header 值 '{}': {}", k, e))
            })?;
            custom_headers.insert(name, value);
        }

        let auth_key = HeaderName::from_static("authorization");
        let has_manual_auth = custom_headers.contains_key(&auth_key);

        let mut transport_cfg = StreamableHttpClientTransportConfig::with_uri(url.to_string())
            .custom_headers(custom_headers);
        if let Some(token) = bridged_token {
            // 优先使用 rmcp 原生 auth_header（若用户未在 headers 中显式手填 Authorization）
            if !has_manual_auth {
                transport_cfg = transport_cfg.auth_header(token);
                logs.push("[auth] 已动态桥接当前 GitHub 登录态令牌（HTTP Bearer 认证）");
            }
        }

        // 保留 HTTP Keep-Alive 连接复用（不强制禁用空闲连接池），减少云端多副本负载均衡下握手跨节点漂移
        let http_client = reqwest_mcp::Client::builder()
            .user_agent(format!("JarvisAgent/{}", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| McpClientError::ConnectFailed(format!("构造 HTTP 客户端失败: {}", e)))?;

        logs.push(&format!("[http] 连接远程服务: {}", url));
        Self::connect_with_streamable_client(
            server_name,
            http_client,
            transport_cfg,
            logs,
            notify_tx,
            timeout_secs,
        )
        .await
    }

    /// 使用任意 `StreamableHttpClient` 实现建立连接（生产路径传入 `reqwest_mcp::Client`，单测可注入 Mock）
    async fn connect_with_streamable_client<C>(
        server_name: &str,
        inner_client: C,
        transport_cfg: StreamableHttpClientTransportConfig,
        logs: McpLogRing,
        notify_tx: Option<mpsc::UnboundedSender<(String, McpListChangedKind)>>,
        timeout_secs: u64,
    ) -> Result<Self, McpClientError>
    where
        C: StreamableHttpClient + Sync,
    {
        let last_error: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let diag_client =
            DiagnosticStreamableHttpClient::new(inner_client, logs.clone(), last_error.clone());
        let transport = StreamableHttpClientTransport::with_client(diag_client, transport_cfg);

        let handler = McpClientHandler::new(server_name, logs.clone(), notify_tx);
        Self::serve_with_timeout(handler, transport, logs.clone(), timeout_secs)
            .await
            .map_err(|err| enrich_http_connect_error(err, &last_error, &logs))
    }

    /// 通用握手入口（带超时；进程内 Mock 测试也可直接调用）
    pub async fn serve_with_timeout<T, E, A>(
        handler: McpClientHandler,
        transport: T,
        logs: McpLogRing,
        timeout_secs: u64,
    ) -> Result<Self, McpClientError>
    where
        T: rmcp::transport::IntoTransport<RoleClient, E, A>,
        E: std::error::Error + Send + Sync + 'static,
    {
        Self::serve_with_timeout_inner(handler, transport, logs, timeout_secs, None).await
    }

    async fn serve_with_timeout_inner<T, E, A>(
        handler: McpClientHandler,
        transport: T,
        logs: McpLogRing,
        timeout_secs: u64,
        child_pid: Option<u32>,
    ) -> Result<Self, McpClientError>
    where
        T: rmcp::transport::IntoTransport<RoleClient, E, A>,
        E: std::error::Error + Send + Sync + 'static,
    {
        let service =
            tokio::time::timeout(Duration::from_secs(timeout_secs), handler.serve(transport))
                .await
                .map_err(|_| McpClientError::ConnectTimeout(timeout_secs))?
                .map_err(|e| McpClientError::ConnectFailed(e.to_string()))?;

        logs.push("[client] MCP 握手成功");
        Ok(Self {
            service,
            logs,
            child_pid,
        })
    }

    /// 返回 stdio 子进程 PID（HTTP 传输或 Mock 连接返回 None）
    pub fn child_pid(&self) -> Option<u32> {
        self.child_pid
    }

    /// 检查底层连接任务是否已结束（用于探测进程意外退出）
    pub fn is_closed(&self) -> bool {
        self.service.is_closed()
    }

    /// 一次性拉取该服务的 tools / resources / prompts 能力列表
    ///
    /// 对未实现 resources 或 prompts 的服务容错返回空列表，不阻断整体握手。
    pub async fn fetch_capabilities(
        &self,
        timeout_secs: u64,
    ) -> Result<CachedServerCapabilities, McpClientError> {
        let timeout = Duration::from_secs(timeout_secs);

        // 1. 工具列表
        let tools_raw = tokio::time::timeout(timeout, self.service.list_all_tools())
            .await
            .map_err(|_| McpClientError::CallTimeout(timeout_secs))?
            .unwrap_or_else(|err| {
                self.logs.push(&format!(
                    "[warn] list_all_tools 失败（视为无工具）: {}",
                    err
                ));
                Vec::new()
            });

        let tools = tools_raw
            .into_iter()
            .map(|t| {
                let hints = t
                    .annotations
                    .as_ref()
                    .map(|a| McpToolHints {
                        read_only_hint: a.read_only_hint,
                        destructive_hint: a.destructive_hint,
                        idempotent_hint: a.idempotent_hint,
                        open_world_hint: a.open_world_hint,
                    })
                    .unwrap_or_default();
                let input_schema = serde_json::Value::Object((*t.input_schema).clone());
                CachedToolInfo {
                    name: t.name.into_owned(),
                    description: t.description.map(|d| d.into_owned()).unwrap_or_default(),
                    input_schema,
                    hints,
                }
            })
            .collect();

        // 2. 资源列表（服务端可能未开启 resources 能力，失败降级为空）
        let resources_raw = tokio::time::timeout(timeout, self.service.list_all_resources())
            .await
            .ok()
            .and_then(|r| r.ok())
            .unwrap_or_default();

        let resources = resources_raw
            .into_iter()
            .map(|r| CachedResourceInfo {
                uri: r.uri.clone(),
                name: r.name.clone(),
                description: r.description.clone(),
                mime_type: r.mime_type.clone(),
            })
            .collect();

        // 3. Prompt 模板列表（服务端可能未开启 prompts 能力，失败降级为空）
        let prompts_raw = tokio::time::timeout(timeout, self.service.list_all_prompts())
            .await
            .ok()
            .and_then(|r| r.ok())
            .unwrap_or_default();

        let prompts = prompts_raw
            .into_iter()
            .map(|p| CachedPromptInfo {
                name: p.name,
                description: p.description,
                arguments: p
                    .arguments
                    .unwrap_or_default()
                    .into_iter()
                    .map(|a| CachedPromptArgument {
                        name: a.name,
                        description: a.description,
                        required: a.required.unwrap_or(false),
                    })
                    .collect(),
            })
            .collect();

        Ok(CachedServerCapabilities {
            tools,
            resources,
            prompts,
            updated_at_ms: Utc::now().timestamp_millis(),
        })
    }

    /// 调用 MCP 工具（支持超时与用户取消令牌，结果超长自动截断；同时返回附带的 base64 图片列表）
    pub async fn call_tool(
        &self,
        original_tool_name: &str,
        args: &serde_json::Value,
        timeout_secs: u64,
        cancel_token: Option<&CancellationToken>,
    ) -> Result<(String, bool, Vec<(String, String)>), McpClientError> {
        let mut params = CallToolRequestParams::new(original_tool_name.to_string());
        if let Some(obj) = args.as_object() {
            params.arguments = Some(obj.clone());
        }

        let fut = self.service.call_tool(params);
        let result = run_with_timeout_and_cancel(fut, timeout_secs, cancel_token).await?;

        let is_error = result.is_error.unwrap_or(false);
        let images = extract_image_blocks(&result.content);
        let mut text = format_content_blocks(&result.content);
        if text.is_empty() {
            if let Some(structured) = result.structured_content {
                text = serde_json::to_string_pretty(&structured).unwrap_or_default();
            }
        }
        if text.is_empty() {
            text = if is_error {
                "MCP 工具返回错误（无详细内容）".to_string()
            } else {
                "（调用成功，无文本输出）".to_string()
            };
        }

        Ok((truncate_output(text), is_error, images))
    }

    /// 读取 MCP 资源（文本直接返回，二进制返回元信息占位）
    pub async fn read_resource(
        &self,
        uri: &str,
        timeout_secs: u64,
        cancel_token: Option<&CancellationToken>,
    ) -> Result<(String, Option<String>, bool), McpClientError> {
        let params = ReadResourceRequestParams::new(uri.to_string());
        let fut = self.service.read_resource(params);
        let result = run_with_timeout_and_cancel(fut, timeout_secs, cancel_token).await?;

        let mut parts = Vec::new();
        let mut first_mime: Option<String> = None;
        let mut has_binary = false;

        for item in result.contents {
            match item {
                ResourceContents::TextResourceContents {
                    mime_type, text, ..
                } => {
                    if first_mime.is_none() {
                        first_mime = mime_type;
                    }
                    parts.push(text);
                }
                ResourceContents::BlobResourceContents {
                    uri: item_uri,
                    mime_type,
                    blob,
                    ..
                } => {
                    has_binary = true;
                    if first_mime.is_none() {
                        first_mime = mime_type.clone();
                    }
                    let approx_bytes = blob.len() * 3 / 4;
                    parts.push(format!(
                        "[二进制资源未读取] uri={}, mime={}, 约 {} 字节",
                        item_uri,
                        mime_type.as_deref().unwrap_or("application/octet-stream"),
                        approx_bytes
                    ));
                }
                _ => {
                    parts.push("[未知资源内容类型]".to_string());
                }
            }
        }

        let combined = truncate_output(parts.join("\n\n"));
        Ok((combined, first_mime, has_binary))
    }

    /// 渲染 MCP Prompt 模板（返回消息列表与拼合草稿）
    pub async fn get_prompt(
        &self,
        name: &str,
        arguments: &HashMap<String, String>,
        timeout_secs: u64,
    ) -> Result<(Option<String>, Vec<RenderedPromptMessage>), McpClientError> {
        let mut params = GetPromptRequestParams::new(name.to_string());
        if !arguments.is_empty() {
            let mut map = serde_json::Map::new();
            for (k, v) in arguments {
                map.insert(k.clone(), serde_json::Value::String(v.clone()));
            }
            params.arguments = Some(map);
        }

        let result =
            run_with_timeout_and_cancel(self.service.get_prompt(params), timeout_secs, None)
                .await?;

        let messages = result
            .messages
            .into_iter()
            .map(render_prompt_message)
            .collect();
        Ok((result.description, messages))
    }

    /// 优雅关闭连接（stdio 下会关闭 stdin 并等待子进程退出，超时强杀）
    pub async fn shutdown(self) {
        self.logs.push("[client] 正在关闭 MCP 连接");
        let _ = tokio::time::timeout(Duration::from_secs(5), self.service.cancel()).await;
    }
}

/// 执行带超时和取消令牌的异步协议调用
async fn run_with_timeout_and_cancel<F, T>(
    fut: F,
    timeout_secs: u64,
    cancel_token: Option<&CancellationToken>,
) -> Result<T, McpClientError>
where
    F: std::future::Future<Output = Result<T, rmcp::ServiceError>>,
{
    let timeout = Duration::from_secs(timeout_secs);
    match cancel_token {
        Some(token) => {
            tokio::select! {
                _ = token.cancelled() => Err(McpClientError::Cancelled),
                res = tokio::time::timeout(timeout, fut) => {
                    res.map_err(|_| McpClientError::CallTimeout(timeout_secs))?
                        .map_err(|e| McpClientError::ProtocolError(e.to_string()))
                }
            }
        }
        None => tokio::time::timeout(timeout, fut)
            .await
            .map_err(|_| McpClientError::CallTimeout(timeout_secs))?
            .map_err(|e| McpClientError::ProtocolError(e.to_string())),
    }
}

/// 构造 stdio 子进程命令：Windows 下对 `.cmd`/`.bat` 或 `npx`/`npm`/`pnpm`/`yarn`/`uvx` 经 `cmd /C` 拉起
fn build_stdio_command(raw_cmd: &str, args: &[String]) -> Command {
    #[cfg(target_os = "windows")]
    {
        let lower = raw_cmd.to_ascii_lowercase();
        let needs_cmd_shim = lower.ends_with(".cmd")
            || lower.ends_with(".bat")
            || matches!(
                lower.as_str(),
                "npx" | "npm" | "pnpm" | "pnpx" | "yarn" | "bunx"
            );
        if needs_cmd_shim {
            let mut cmd = Command::new("cmd");
            cmd.arg("/C").arg(raw_cmd).args(args);
            return cmd;
        }
    }

    let mut cmd = Command::new(raw_cmd);
    cmd.args(args);
    cmd
}

/// 提取 MCP 返回块中的图片数据（`(media_type, base64_data)`），供视觉模型原生看图
fn extract_image_blocks(blocks: &[ContentBlock]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for block in blocks {
        if let ContentBlock::Image(img) = block {
            if !img.data.trim().is_empty() {
                out.push((img.mime_type.clone(), img.data.clone()));
            }
        }
    }
    out
}

/// 将 MCP `ContentBlock` 列表格式化为可读文本（图片块由上层统一存入 `session_attachments` 附件表后追加引用）
fn format_content_blocks(blocks: &[ContentBlock]) -> String {
    let mut parts = Vec::new();
    for block in blocks {
        match block {
            ContentBlock::Text(t) => parts.push(t.text.clone()),
            ContentBlock::Image(_) => {
                // 图片数据已通过 extract_image_blocks 提取，由调用方统一存入 session_attachments
            }
            ContentBlock::Audio(audio) => {
                let approx = audio.data.len() * 3 / 4;
                parts.push(format!(
                    "[音频内容] mime={}, 约 {} 字节",
                    audio.mime_type, approx
                ));
            }
            ContentBlock::Resource(res) => match &res.resource {
                ResourceContents::TextResourceContents { uri, text, .. } => {
                    parts.push(format!("[嵌入资源 {}]\n{}", uri, text));
                }
                ResourceContents::BlobResourceContents {
                    uri,
                    mime_type,
                    blob,
                    ..
                } => {
                    parts.push(format!(
                        "[嵌入二进制资源 {}] mime={}, 约 {} 字节",
                        uri,
                        mime_type.as_deref().unwrap_or("application/octet-stream"),
                        blob.len() * 3 / 4
                    ));
                }
                _ => {
                    parts.push("[未知嵌入资源类型]".to_string());
                }
            },
            ContentBlock::ResourceLink(link) => {
                parts.push(format!("[资源链接] {} ({})", link.name, link.uri));
            }
            _ => {
                parts.push("[其他非文本内容]".to_string());
            }
        }
    }
    parts.join("\n")
}

fn render_prompt_message(msg: PromptMessage) -> RenderedPromptMessage {
    let role = match msg.role {
        Role::User => "user",
        Role::Assistant => "assistant",
    }
    .to_string();
    let text = format_content_blocks(&[msg.content]);
    RenderedPromptMessage { role, text }
}

/// 超长文本截断保护，避免撑爆大模型上下文
fn truncate_output(text: String) -> String {
    let char_count = text.chars().count();
    if char_count <= MAX_MCP_TOOL_OUTPUT_CHARS {
        return text;
    }
    let truncated: String = text.chars().take(MAX_MCP_TOOL_OUTPUT_CHARS).collect();
    format!(
        "{}\n\n[输出已截断：原始长度 {} 字符，超过 {} 字符上限]",
        truncated, char_count, MAX_MCP_TOOL_OUTPUT_CHARS
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use rmcp::model::{
        CallToolResponse, CallToolResult, GetPromptResponse, GetPromptResult, ListPromptsResult,
        ListResourcesResult, ListToolsResult, PaginatedRequestParams, Prompt, PromptArgument,
        ReadResourceResponse, ReadResourceResult, Resource, ServerCapabilities, ServerConfig, Tool,
    };
    use rmcp::service::{RequestContext, RoleServer};
    use rmcp::{ErrorData as McpError, ServerHandler};
    use std::borrow::Cow;
    use std::sync::Arc;

    /// 进程内 Mock MCP Server：覆盖 tools / resources / prompts 全链路
    #[derive(Clone)]
    struct MockMcpServer;

    impl ServerHandler for MockMcpServer {
        fn get_info(&self) -> ServerConfig {
            let mut info = ServerConfig::default();
            info.capabilities = ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                .enable_prompts()
                .build();
            info.server_info = Implementation::new("mock-mcp", "0.1.0");
            info
        }

        async fn list_tools(
            &self,
            _request: Option<PaginatedRequestParams>,
            _context: RequestContext<RoleServer>,
        ) -> Result<ListToolsResult, McpError> {
            let schema = serde_json::json!({
                "type": "object",
                "properties": {
                    "msg": { "type": "string", "description": "要回显的文本" }
                },
                "required": ["msg"]
            });
            let tool = Tool::new(
                Cow::Borrowed("echo"),
                Cow::Borrowed("回显输入消息"),
                Arc::new(schema.as_object().unwrap().clone()),
            );
            Ok(ListToolsResult::with_all_items(vec![tool]))
        }

        async fn call_tool(
            &self,
            request: CallToolRequestParams,
            _context: RequestContext<RoleServer>,
        ) -> Result<CallToolResponse, McpError> {
            let msg = request
                .arguments
                .as_ref()
                .and_then(|a| a.get("msg"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            Ok(CallToolResponse::Complete(CallToolResult::success(vec![
                ContentBlock::text(format!("ECHO: {}", msg)),
            ])))
        }

        async fn list_resources(
            &self,
            _request: Option<PaginatedRequestParams>,
            _context: RequestContext<RoleServer>,
        ) -> Result<ListResourcesResult, McpError> {
            let res = Resource::new("memo://readme", "readme.md");
            Ok(ListResourcesResult::with_all_items(vec![res]))
        }

        async fn read_resource(
            &self,
            request: ReadResourceRequestParams,
            _context: RequestContext<RoleServer>,
        ) -> Result<ReadResourceResponse, McpError> {
            Ok(ReadResourceResponse::Complete(ReadResourceResult::new(
                vec![ResourceContents::text("Hello MCP Resource", request.uri)],
            )))
        }

        async fn list_prompts(
            &self,
            _request: Option<PaginatedRequestParams>,
            _context: RequestContext<RoleServer>,
        ) -> Result<ListPromptsResult, McpError> {
            let prompt = Prompt::new(
                "code_review",
                Some("代码审查模板"),
                Some(vec![PromptArgument::new("file").with_required(true)]),
            );
            Ok(ListPromptsResult::with_all_items(vec![prompt]))
        }

        async fn get_prompt(
            &self,
            request: GetPromptRequestParams,
            _context: RequestContext<RoleServer>,
        ) -> Result<GetPromptResponse, McpError> {
            let file = request
                .arguments
                .as_ref()
                .and_then(|a| a.get("file"))
                .and_then(|v| v.as_str())
                .unwrap_or("unknown");
            Ok(GetPromptResponse::Complete(
                GetPromptResult::new(vec![PromptMessage::new_text(
                    Role::User,
                    format!("请审查文件 {}", file),
                )])
                .with_description("审查提示"),
            ))
        }
    }

    #[tokio::test]
    async fn in_process_mcp_roundtrip_tools_resources_prompts() {
        let (client_io, server_io) = tokio::io::duplex(64 * 1024);

        let server_task = tokio::spawn(async move {
            let svc = MockMcpServer.serve(server_io).await.unwrap();
            let _ = svc.waiting().await;
        });

        let logs = McpLogRing::new("mock", false);
        let handler = McpClientHandler::new("mock", logs.clone(), None);
        let session = McpClientSession::serve_with_timeout(handler, client_io, logs, 10)
            .await
            .expect("进程内 MCP 握手应成功");

        let caps = session.fetch_capabilities(10).await.unwrap();
        assert_eq!(caps.tools.len(), 1);
        assert_eq!(caps.tools[0].name, "echo");
        assert_eq!(caps.resources.len(), 1);
        assert_eq!(caps.resources[0].uri, "memo://readme");
        assert_eq!(caps.prompts.len(), 1);
        assert_eq!(caps.prompts[0].name, "code_review");

        let (out, is_err, images) = session
            .call_tool("echo", &serde_json::json!({ "msg": "jarvis" }), 10, None)
            .await
            .unwrap();
        assert!(!is_err);
        assert!(images.is_empty());
        assert_eq!(out, "ECHO: jarvis");

        let (res_text, _mime, is_bin) = session
            .read_resource("memo://readme", 10, None)
            .await
            .unwrap();
        assert!(!is_bin);
        assert_eq!(res_text, "Hello MCP Resource");

        let mut prompt_args = HashMap::new();
        prompt_args.insert("file".to_string(), "main.rs".to_string());
        let (desc, msgs) = session
            .get_prompt("code_review", &prompt_args, 10)
            .await
            .unwrap();
        assert_eq!(desc.as_deref(), Some("审查提示"));
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0].text, "请审查文件 main.rs");

        session.shutdown().await;
        server_task.abort();
    }

    #[derive(Debug, thiserror::Error)]
    #[error("mock http error: {0}")]
    struct MockHttpErr(String);

    #[derive(Clone, Copy)]
    enum MockInitializedBehavior {
        /// 模拟部分远程 MCP 服务端对 `notifications/initialized` 返回 `200 + text/event-stream`
        ReturnSse,
        /// 模拟服务端在 `notifications/initialized` 阶段返回 HTTP 401 鉴权挑战
        ReturnAuth401,
        /// 模拟无状态托管服务（如 GitHub 官方远程 MCP）：下发会话 ID 却不认它，携带会话的通知返回 404
        RejectSession,
        /// 模拟真正的路由 404：带会话返回 SessionExpired，无状态重试也返回真实 404 文本体
        Always404,
    }

    /// 进程内 Mock Streamable HTTP 服务端，精确复现握手通知阶段的异常场景
    #[derive(Clone)]
    struct MockStreamableHttpClient {
        behavior: MockInitializedBehavior,
        /// 按顺序记录每次 POST 是否携带了会话 ID
        seen_session_flags: Arc<Mutex<Vec<bool>>>,
    }

    impl MockStreamableHttpClient {
        fn new(behavior: MockInitializedBehavior) -> Self {
            Self {
                behavior,
                seen_session_flags: Arc::new(Mutex::new(Vec::new())),
            }
        }
    }

    impl StreamableHttpClient for MockStreamableHttpClient {
        type Error = MockHttpErr;

        async fn post_message(
            &self,
            _uri: Arc<str>,
            message: ClientJsonRpcMessage,
            session_id: Option<Arc<str>>,
            _auth_header: Option<String>,
            _custom_headers: HashMap<HeaderName, HeaderValue>,
        ) -> Result<StreamableHttpPostResponse, StreamableHttpError<Self::Error>> {
            use rmcp::model::{
                InitializeResult, ProtocolVersion, ServerCapabilities, ServerJsonRpcMessage,
                ServerResult,
            };

            // 记录每次 POST 是否携带会话 ID（用于断言降级后不再携带）
            if let Ok(mut guard) = self.seen_session_flags.lock() {
                guard.push(session_id.is_some());
            }

            match message {
                ClientJsonRpcMessage::Request(req) => match req.request {
                    ClientRequest::InitializeRequest(_) => {
                        let init_res = InitializeResult::new(ServerCapabilities::default())
                            .with_protocol_version(ProtocolVersion::V_2025_03_26)
                            .with_server_info(Implementation::new("mock-remote", "1.0.0"));
                        Ok(StreamableHttpPostResponse::Json(
                            ServerJsonRpcMessage::response(
                                ServerResult::InitializeResult(init_res),
                                req.id,
                            ),
                            Some("mock-session-1".to_string()),
                        ))
                    }
                    _ => Ok(StreamableHttpPostResponse::Json(
                        ServerJsonRpcMessage::response(
                            ServerResult::ListToolsResult(ListToolsResult::default()),
                            req.id,
                        ),
                        Some("mock-session-1".to_string()),
                    )),
                },
                ClientJsonRpcMessage::Notification(_) => match self.behavior {
                    MockInitializedBehavior::ReturnSse => {
                        let empty_stream: BoxStream<'static, Result<Sse, SseError>> =
                            Box::pin(futures_util::stream::empty());
                        Ok(StreamableHttpPostResponse::Sse(empty_stream, None))
                    }
                    MockInitializedBehavior::ReturnAuth401 => Err(StreamableHttpError::AuthRequired(
                        rmcp::transport::streamable_http_client::AuthRequiredError::new(
                            r#"Bearer error="invalid_token", error_description="token rejected""#
                                .to_string(),
                        ),
                    )),
                    // 模拟 GitHub 托管 MCP：携带会话 ID 的通知返回 404，不带会话 ID 则正常接受
                    MockInitializedBehavior::RejectSession => {
                        if session_id.is_some() {
                            Err(StreamableHttpError::SessionExpired)
                        } else {
                            Ok(StreamableHttpPostResponse::Accepted)
                        }
                    }
                    // 模拟真正的路由 404：带会话被 rmcp 归为 SessionExpired，无状态重试则暴露真实响应体
                    MockInitializedBehavior::Always404 => {
                        if session_id.is_some() {
                            Err(StreamableHttpError::SessionExpired)
                        } else {
                            Err(StreamableHttpError::UnexpectedServerResponse(
                                "HTTP 404 Not Found: unknown mcp endpoint".into(),
                            ))
                        }
                    }
                },
                _ => Ok(StreamableHttpPostResponse::Accepted),
            }
        }

        async fn delete_session(
            &self,
            _uri: Arc<str>,
            _session_id: Arc<str>,
            _auth_header: Option<String>,
            _custom_headers: HashMap<HeaderName, HeaderValue>,
        ) -> Result<(), StreamableHttpError<Self::Error>> {
            Ok(())
        }

        async fn get_stream(
            &self,
            _uri: Arc<str>,
            _session_id: Option<Arc<str>>,
            _last_event_id: Option<String>,
            _auth_header: Option<String>,
            _custom_headers: HashMap<HeaderName, HeaderValue>,
        ) -> Result<BoxStream<'static, Result<Sse, SseError>>, StreamableHttpError<Self::Error>>
        {
            Err(StreamableHttpError::ServerDoesNotSupportSse)
        }
    }

    #[tokio::test]
    async fn streamable_http_normalizes_sse_response_on_initialized_notification() {
        let logs = McpLogRing::new("mock-github", false);
        let cfg = StreamableHttpClientTransportConfig::with_uri("https://example.test/mcp/");
        let session = McpClientSession::connect_with_streamable_client(
            "mock-github",
            MockStreamableHttpClient::new(MockInitializedBehavior::ReturnSse),
            cfg,
            logs.clone(),
            None,
            10,
        )
        .await
        .expect("notifications/initialized 返回 SSE 时应归一化为 Accepted 并完成握手");

        let lines = logs.snapshot();
        assert!(
            lines
                .iter()
                .any(|l| l.contains("notifications/initialized") && l.contains("归一化为 Accepted")),
            "日志应记录 SSE 归一化细节: {:?}",
            lines
        );
        session.shutdown().await;
    }

    #[tokio::test]
    async fn streamable_http_surfaces_real_error_behind_transport_channel_closed() {
        let logs = McpLogRing::new("mock-github-401", false);
        let cfg = StreamableHttpClientTransportConfig::with_uri("https://example.test/mcp/");
        let err = match McpClientSession::connect_with_streamable_client(
            "mock-github-401",
            MockStreamableHttpClient::new(MockInitializedBehavior::ReturnAuth401),
            cfg,
            logs.clone(),
            None,
            10,
        )
        .await
        {
            Ok(_) => panic!("401 鉴权失败应返回错误"),
            Err(e) => e,
        };

        let err_text = err.to_string();
        assert!(
            err_text.contains("HTTP 401 鉴权失败") && err_text.contains("invalid_token"),
            "即使 rmcp 抛 Transport channel closed，也应透传真实 HTTP 诊断细节，实际: {}",
            err_text
        );
        let lines = logs.snapshot();
        assert!(
            lines.iter().any(|l| l.contains("HTTP 401 鉴权失败")),
            "日志缓冲应记录真实 HTTP 失败原因: {:?}",
            lines
        );
    }

    #[tokio::test]
    async fn streamable_http_falls_back_to_stateless_when_initialized_session_404() {
        let logs = McpLogRing::new("mock-github-stateless", false);
        let mock = MockStreamableHttpClient::new(MockInitializedBehavior::RejectSession);
        let seen_flags = mock.seen_session_flags.clone();
        let cfg = StreamableHttpClientTransportConfig::with_uri("https://example.test/mcp/");
        let session = McpClientSession::connect_with_streamable_client(
            "mock-github-stateless",
            mock,
            cfg,
            logs.clone(),
            None,
            10,
        )
        .await
        .expect("notifications/initialized 携带会话 404 时应通过无状态重试完成握手");

        // 握手后继续拉取能力列表：应走无状态模式（不携带 session_id）并成功返回
        let caps = session
            .fetch_capabilities(10)
            .await
            .expect("无状态拉取能力应成功");
        assert!(caps.tools.is_empty());

        let flags = seen_flags.lock().unwrap().clone();
        // 顺序：initialize(false) -> initialized带会话(true, 404) -> initialized无状态重试(false, OK) -> 后续请求全为 false
        assert!(
            flags.len() >= 4
                && !flags[0]
                && flags[1]
                && !flags[2]
                && flags[3..].iter().all(|f| !*f),
            "期望降级后所有后续请求都不再携带会话 ID，实际轨迹: {:?}",
            flags
        );
        let lines = logs.snapshot();
        assert!(
            lines.iter().any(|l| l.contains("切换无状态模式")),
            "日志应记录无状态重试切换轨迹: {:?}",
            lines
        );
        session.shutdown().await;
    }

    #[tokio::test]
    async fn streamable_http_surfaces_real_404_body_when_stateless_retry_also_fails() {
        let logs = McpLogRing::new("mock-github-404", false);
        let cfg = StreamableHttpClientTransportConfig::with_uri("https://example.test/mcp/");
        let err = match McpClientSession::connect_with_streamable_client(
            "mock-github-404",
            MockStreamableHttpClient::new(MockInitializedBehavior::Always404),
            cfg,
            logs.clone(),
            None,
            10,
        )
        .await
        {
            Ok(_) => panic!("无状态重试也 404 时必须报错"),
            Err(e) => e,
        };

        let err_text = err.to_string();
        assert!(
            err_text.contains("unknown mcp endpoint"),
            "无状态重试失败时应透出真实的 HTTP 404 响应体而非吞错，实际: {}",
            err_text
        );
    }
}
