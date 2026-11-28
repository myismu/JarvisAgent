//! # core/lsp/transport.rs — LSP JSON-RPC 2.0 传输层（Content-Length 分帧）
//!
//! 职责：
//! - 实现标准 LSP `Content-Length: <bytes>\r\n\r\n<JSON>` 帧编解码（严格处理粘包与半包）；
//! - 拆分独立读写异步任务：写任务串行投递请求与通知，读任务按 `id` 分发 Response 并转发 Server Notification；
//! - 支持进程内 `tokio::io::duplex`（供单元测试 Mock LSP Server）与外部子进程 `stdio`（复用 `NoWindow` 消除黑窗）。

use crate::infra::shell_command::NoWindow;
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;
use thiserror::Error;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{mpsc, oneshot, Mutex};
use tokio::task::JoinHandle;

/// LSP 子进程 stderr 环形日志缓冲上限
const MAX_STDERR_LINES: usize = 300;

/// 单帧 JSON 体最大字节数（32 MB，防止畸形头导致 OOM）
const MAX_FRAME_BYTES: usize = 32 * 1024 * 1024;

#[derive(Debug, Error)]
pub enum LspTransportError {
    #[error("启动 LSP 子进程失败: {0}")]
    SpawnFailed(String),
    #[error("LSP 传输通道已关闭")]
    Closed,
    #[error("LSP 请求超时（超过 {0}ms）: {1}")]
    Timeout(u64, String),
    #[error("LSP 服务端返回错误 (code={code}): {message}")]
    RpcError { code: i64, message: String },
    #[error("LSP 帧解析失败: {0}")]
    ProtocolError(String),
}

/// LSP 服务端发来的单向通知（如 `textDocument/publishDiagnostics`、`$/progress`）
#[derive(Debug, Clone)]
pub struct LspNotification {
    pub method: String,
    pub params: Value,
}

/// 活跃的 JSON-RPC 2.0 LSP 传输连接
pub struct LspTransport {
    next_id: AtomicU64,
    outbound_tx: mpsc::UnboundedSender<String>,
    pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, LspTransportError>>>>>,
    alive: Arc<AtomicBool>,
    stderr_lines: Arc<StdMutex<VecDeque<String>>>,
    child: Mutex<Option<Child>>,
    tasks: Mutex<Vec<JoinHandle<()>>>,
}

impl LspTransport {
    /// 启动外部 LSP Server 子进程并建立 JSON-RPC 2.0 传输通道。
    pub fn spawn_process(
        program: &str,
        args: &[String],
        cwd: &Path,
    ) -> Result<(Self, mpsc::UnboundedReceiver<LspNotification>), LspTransportError> {
        let mut cmd = build_lsp_command(program, args, cwd);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let mut child = cmd
            .spawn()
            .map_err(|e| LspTransportError::SpawnFailed(format!("{program}: {e}")))?;

        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| LspTransportError::SpawnFailed("无法获取子进程 stdin".to_string()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| LspTransportError::SpawnFailed("无法获取子进程 stdout".to_string()))?;
        let stderr = child.stderr.take();

        let (transport, notif_rx) = Self::from_io(stdout, stdin, Some(child));

        // 后台采集 stderr 到环形缓冲，避免管道写满阻塞子进程
        if let Some(stderr_pipe) = stderr {
            let ring = transport.stderr_lines.clone();
            let handle = tokio::spawn(async move {
                let mut reader = BufReader::new(stderr_pipe);
                let mut line = String::new();
                while let Ok(n) = reader.read_line(&mut line).await {
                    if n == 0 {
                        break;
                    }
                    let trimmed = line.trim_end().to_string();
                    if !trimmed.is_empty() {
                        if let Ok(mut guard) = ring.lock() {
                            if guard.len() >= MAX_STDERR_LINES {
                                guard.pop_front();
                            }
                            guard.push_back(trimmed);
                        }
                    }
                    line.clear();
                }
            });
            if let Ok(mut guard) = transport.tasks.try_lock() {
                guard.push(handle);
            }
        }

        Ok((transport, notif_rx))
    }

    /// 从任意异步读写流构造 LSP 传输层（供真实子进程与进程内 Mock 测试共用）。
    pub fn from_io<R, W>(
        reader: R,
        mut writer: W,
        child: Option<Child>,
    ) -> (Self, mpsc::UnboundedReceiver<LspNotification>)
    where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let (outbound_tx, mut outbound_rx) = mpsc::unbounded_channel::<String>();
        let (notif_tx, notif_rx) = mpsc::unbounded_channel::<LspNotification>();
        let pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, LspTransportError>>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let alive = Arc::new(AtomicBool::new(true));

        // 写任务：串行按 LSP Content-Length 分帧写入
        let alive_write = alive.clone();
        let write_task = tokio::spawn(async move {
            while let Some(body) = outbound_rx.recv().await {
                let frame = encode_lsp_frame(&body);
                if writer.write_all(frame.as_bytes()).await.is_err() {
                    break;
                }
                if writer.flush().await.is_err() {
                    break;
                }
            }
            alive_write.store(false, Ordering::SeqCst);
        });

        // 读任务：持续解码帧，路由 Response 与 Notification
        let pending_read = pending.clone();
        let alive_read = alive.clone();
        let outbound_for_server_req = outbound_tx.clone();
        let read_task = tokio::spawn(async move {
            let mut buf_reader = BufReader::new(reader);
            loop {
                match read_lsp_frame(&mut buf_reader).await {
                    Ok(Some(msg)) => {
                        let has_id = msg.get("id").is_some() && !msg["id"].is_null();
                        let has_method = msg.get("method").and_then(|m| m.as_str()).is_some();

                        if has_id && !has_method {
                            // Server 对我方 Request 的 Response
                            if let Some(id) = msg["id"].as_u64() {
                                let sender = pending_read.lock().await.remove(&id);
                                if let Some(tx) = sender {
                                    if let Some(err) = msg.get("error") {
                                        let code =
                                            err.get("code").and_then(|c| c.as_i64()).unwrap_or(-1);
                                        let message = err
                                            .get("message")
                                            .and_then(|m| m.as_str())
                                            .unwrap_or("unknown error")
                                            .to_string();
                                        let _ = tx.send(Err(LspTransportError::RpcError {
                                            code,
                                            message,
                                        }));
                                    } else {
                                        let result =
                                            msg.get("result").cloned().unwrap_or(Value::Null);
                                        let _ = tx.send(Ok(result));
                                    }
                                }
                            }
                        } else if has_id && has_method {
                            // Server 反向请求（如 window/workDoneProgress/create、client/registerCapability）
                            // 直接回复 null 成功，防止 Server 阻塞等待
                            let reply = json!({
                                "jsonrpc": "2.0",
                                "id": msg["id"],
                                "result": Value::Null
                            });
                            if let Ok(s) = serde_json::to_string(&reply) {
                                let _ = outbound_for_server_req.send(s);
                            }
                        } else if let Some(method) = msg.get("method").and_then(|m| m.as_str()) {
                            // Server 单向 Notification
                            let params = msg.get("params").cloned().unwrap_or(Value::Null);
                            let _ = notif_tx.send(LspNotification {
                                method: method.to_string(),
                                params,
                            });
                        }
                    }
                    Ok(None) | Err(_) => break,
                }
            }
            alive_read.store(false, Ordering::SeqCst);
            // 唤醒所有仍在等待的请求，避免调用方一直卡到超时
            let mut guard = pending_read.lock().await;
            for (_, tx) in guard.drain() {
                let _ = tx.send(Err(LspTransportError::Closed));
            }
        });

        let transport = Self {
            next_id: AtomicU64::new(1),
            outbound_tx,
            pending,
            alive,
            stderr_lines: Arc::new(StdMutex::new(VecDeque::with_capacity(MAX_STDERR_LINES))),
            child: Mutex::new(child),
            tasks: Mutex::new(vec![write_task, read_task]),
        };

        (transport, notif_rx)
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    /// 发送 JSON-RPC Request 并带超时等待 Response。
    pub async fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, LspTransportError> {
        if !self.is_alive() {
            return Err(LspTransportError::Closed);
        }
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let payload = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        });
        let body = serde_json::to_string(&payload)
            .map_err(|e| LspTransportError::ProtocolError(e.to_string()))?;

        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id, tx);

        if self.outbound_tx.send(body).is_err() {
            self.pending.lock().await.remove(&id);
            return Err(LspTransportError::Closed);
        }

        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(LspTransportError::Closed),
            Err(_) => {
                self.pending.lock().await.remove(&id);
                Err(LspTransportError::Timeout(
                    timeout.as_millis() as u64,
                    method.to_string(),
                ))
            }
        }
    }

    /// 发送无需回复的 JSON-RPC Notification。
    pub fn notify(&self, method: &str, params: Value) -> Result<(), LspTransportError> {
        if !self.is_alive() {
            return Err(LspTransportError::Closed);
        }
        let payload = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params
        });
        let body = serde_json::to_string(&payload)
            .map_err(|e| LspTransportError::ProtocolError(e.to_string()))?;
        self.outbound_tx
            .send(body)
            .map_err(|_| LspTransportError::Closed)
    }

    /// 获取最近采集到的 stderr 日志（用于故障排查）。
    pub fn recent_stderr(&self) -> Vec<String> {
        self.stderr_lines
            .lock()
            .map(|g| g.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// 终止底层子进程与读写后台任务。
    pub async fn close(&self) {
        self.alive.store(false, Ordering::SeqCst);
        if let Some(mut child) = self.child.lock().await.take() {
            let _ = child.kill().await;
            let _ = child.wait().await;
        }
        let mut tasks = self.tasks.lock().await;
        for handle in tasks.drain(..) {
            handle.abort();
        }
    }
}

/// 编码标准 LSP 帧。
pub fn encode_lsp_frame(json_body: &str) -> String {
    format!(
        "Content-Length: {}\r\n\r\n{}",
        json_body.len(),
        json_body
    )
}

/// 从缓冲流中解码一帧完整的 LSP JSON-RPC 消息（正确处理粘包、半包及可选头部）。
pub async fn read_lsp_frame<R: AsyncRead + Unpin>(
    reader: &mut BufReader<R>,
) -> Result<Option<Value>, LspTransportError> {
    let mut content_length: Option<usize> = None;
    let mut line = String::new();

    loop {
        line.clear();
        let n = reader
            .read_line(&mut line)
            .await
            .map_err(|e| LspTransportError::ProtocolError(e.to_string()))?;
        if n == 0 {
            return Ok(None);
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            if content_length.is_some() {
                break;
            }
            // 忽略帧之间的多余空行
            continue;
        }
        if let Some((key, val)) = trimmed.split_once(':') {
            if key.trim().eq_ignore_ascii_case("content-length") {
                let parsed = val.trim().parse::<usize>().map_err(|e| {
                    LspTransportError::ProtocolError(format!("无效 Content-Length: {e}"))
                })?;
                if parsed > MAX_FRAME_BYTES {
                    return Err(LspTransportError::ProtocolError(format!(
                        "帧体积过大: {parsed} bytes"
                    )));
                }
                content_length = Some(parsed);
            }
        }
    }

    let len = content_length.ok_or_else(|| {
        LspTransportError::ProtocolError("缺少 Content-Length 头".to_string())
    })?;
    let mut body = vec![0u8; len];
    reader
        .read_exact(&mut body)
        .await
        .map_err(|e| LspTransportError::ProtocolError(format!("读取帧体失败: {e}")))?;

    let val: Value = serde_json::from_slice(&body)
        .map_err(|e| LspTransportError::ProtocolError(format!("JSON 解析失败: {e}")))?;
    Ok(Some(val))
}

/// 构造跨平台子进程启动命令（Windows 兼容 `.cmd`/`.bat` 并消除黑窗）。
fn build_lsp_command(program: &str, args: &[String], cwd: &Path) -> Command {
    #[cfg(windows)]
    {
        let lower = program.to_ascii_lowercase();
        let mut cmd = if lower.ends_with(".cmd") || lower.ends_with(".bat") {
            let mut c = Command::new("cmd");
            c.arg("/C").arg(program).args(args);
            c
        } else {
            let mut c = Command::new(program);
            c.args(args);
            c
        };
        cmd.current_dir(cwd).no_window();
        cmd
    }
    #[cfg(not(windows))]
    {
        let mut cmd = Command::new(program);
        cmd.args(args).current_dir(cwd);
        cmd
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncWriteExt;

    #[tokio::test]
    async fn decodes_sticky_and_partial_lsp_frames() {
        let (mut client_w, server_r) = tokio::io::duplex(256);
        let msg1 = encode_lsp_frame(r#"{"jsonrpc":"2.0","id":1,"result":{"ok":true}}"#);
        let msg2 = encode_lsp_frame(r#"{"jsonrpc":"2.0","method":"$/progress","params":{"v":2}}"#);
        let combined = format!("{msg1}{msg2}");

        // 模拟半包 + 粘包分片写入
        tokio::spawn(async move {
            let split = 12;
            client_w.write_all(&combined.as_bytes()[..split]).await.unwrap();
            client_w.flush().await.unwrap();
            tokio::time::sleep(Duration::from_millis(10)).await;
            client_w.write_all(&combined.as_bytes()[split..]).await.unwrap();
            client_w.flush().await.unwrap();
        });

        let mut reader = BufReader::new(server_r);
        let first = read_lsp_frame(&mut reader).await.unwrap().unwrap();
        let second = read_lsp_frame(&mut reader).await.unwrap().unwrap();
        assert_eq!(first["id"], 1);
        assert_eq!(first["result"]["ok"], true);
        assert_eq!(second["method"], "$/progress");
        assert_eq!(second["params"]["v"], 2);
    }

    #[tokio::test]
    async fn request_response_and_notification_roundtrip() {
        let (client_io, server_io) = tokio::io::duplex(4096);
        let (c_read, c_write) = tokio::io::split(client_io);
        let (s_read, mut s_write) = tokio::io::split(server_io);

        // 进程内 Mock Server：收到请求回复 ok，并主动推一条通知
        tokio::spawn(async move {
            let mut reader = BufReader::new(s_read);
            if let Ok(Some(req)) = read_lsp_frame(&mut reader).await {
                let id = req["id"].clone();
                let resp = encode_lsp_frame(
                    &json!({"jsonrpc": "2.0", "id": id, "result": {"echo": req["method"]}})
                        .to_string(),
                );
                let notif = encode_lsp_frame(
                    &json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {"uri": "file:///a.rs", "diagnostics": []}})
                        .to_string(),
                );
                let _ = s_write.write_all(resp.as_bytes()).await;
                let _ = s_write.write_all(notif.as_bytes()).await;
                let _ = s_write.flush().await;
            }
        });

        let (transport, mut notif_rx) = LspTransport::from_io(c_read, c_write, None);
        let res = transport
            .request("initialize", json!({}), Duration::from_secs(2))
            .await
            .expect("Mock LSP 应返回成功");
        assert_eq!(res["echo"], "initialize");

        let notif = tokio::time::timeout(Duration::from_secs(2), notif_rx.recv())
            .await
            .unwrap()
            .expect("应收到服务端推送的通知");
        assert_eq!(notif.method, "textDocument/publishDiagnostics");
        transport.close().await;
    }
}
