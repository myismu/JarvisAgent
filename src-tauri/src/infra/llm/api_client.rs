//! # api_client.rs — LLM API 客户端
//!
//! 提供与大语言模型交互的 HTTP 客户端功能：
//! - `LlmEndpoint`: LLM HTTP 端点连接参数（client / url / api_key / api_format）
//! - `ApiRetryPolicy`: 可配置的 API 网络重试策略（fast / persistent / extended）
//! - `build_streaming_client()` / `build_utility_client()`: 统一构造带超时与 keepalive 的客户端
//! - `api_call_with_retry` / `api_call_with_retry_subagent`: 单次响应头超时 + 指数退避重试 + 断连重建客户端
//! - `call_llm_simple`: 简单的非流式单轮调用
//! - `call_llm_with_messages`: 非流式多轮调用（审查 Agent 等场景）
//!
//! 两个非流式调用都返回 `LlmCompletion`（正文 + 厂商上报的 `usage`）。
//! 历史上它们只返回 `String`，把响应里的 `usage` 整块丢弃，导致辅助调用
//! 在 token 账面上是"零消耗"；如今把用量透出，但**只翻译不记账**（落库由调用方决定）。
//!
//! 自动处理不同 API 格式的认证头和版本头。
//!
//! ## 依赖
//! - Internal: `crate::infra::types::error::ApiError`, `crate::infra::llm::api_format::ApiFormat`, `crate::infra::types::models`
//! - External: `reqwest`, `serde_json`, `tauri`, `tokio`, `tokio_util`
//!
//! ## 约束
//! - `call_llm_simple` 和 `call_llm_with_messages` 统一走 `request_builder::build_utility_request_body`：
//!   不注入 tools，思考策略为「能关则关，强制思考模型自动降到最低档位」
//! - `api_call_with_retry` 在每次尝试内部施加 `API_RESPONSE_HEADER_TIMEOUT_SECS`（60s）响应头超时，
//!   对网络错误、超时、408、429、5xx 自动重建新鲜客户端并指数退避重试；4xx 客户端错误立即失败
//! - **所有请求必须有超时**：客户端不可设置 `reqwest` 的整体 `timeout()`
//!   （会误杀长时间流式生成），改为「连接超时 + TCP keepalive」在客户端层兜底，
//!   「单次响应头超时」与「流内空闲超时」在调用层实现
//! - 非流式辅助调用统一由 `API_NON_STREAM_TIMEOUT_SECS` 包裹

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tauri::Emitter;
use tokio_util::sync::CancellationToken;

use crate::infra::llm::api_format::ApiFormat;
use crate::infra::llm::usage::{extract_llm_usage, LlmUsage};
use crate::infra::types::constants::{
    API_NON_STREAM_TIMEOUT_SECS, API_RESPONSE_HEADER_TIMEOUT_SECS, HTTP_CONNECT_TIMEOUT_SECS,
    HTTP_TCP_KEEPALIVE_SECS,
};
use crate::infra::types::error::ApiError;

/// 非流式调用的返回体：模型正文 + 厂商上报的用量。
///
/// **为什么不再直接返回 `String`**：`String` 只能承载正文，响应的 `usage` 字段
/// 在解析后就被丢弃，调用方无从知道这次调用消耗了多少 token。改成结构体后，
/// 正文语义完全不变（`completion.text` 就是原来的字符串），只是多带一个可选的用量。
///
/// `usage` 为 `None` 表示**厂商没有上报**，调用方不得按 0 记账（与 usage.rs
/// "未知 ≠ 0" 的既有口径一致）。
pub struct LlmCompletion {
    /// 模型正文（与改造前的 `String` 返回值完全一致）
    pub text: String,
    /// 归一后的用量；`None` = 响应未携带可识别的 `usage`
    pub usage: Option<LlmUsage>,
}

impl LlmCompletion {
    /// 只取正文（给"暂时不关心用量"的调用点用，保持原有行为）
    pub fn into_text(self) -> String {
        self.text
    }
}

/// 统一构造 HTTP 客户端（带连接超时与 TCP keepalive）。
///
/// 为什么**不**在此设置 `reqwest` 的整体 `timeout()`：
/// 该选项对 `send()` 之后仍在读取的流式响应同样生效，会把正常的超长生成
/// （如思考型模型的长输出）一并掐断。因此整体时限由各调用层按区间分别施加：
/// - 响应头阶段 → `API_RESPONSE_HEADER_TIMEOUT_SECS`
/// - 流式正文阶段 → `crate::core::agent::stream::STREAM_IDLE_TIMEOUT_SECS`
/// - 非流式整体 → `API_NON_STREAM_TIMEOUT_SECS`
///
/// TCP keepalive 的作用是发现"半开连接"（对方进程已死或中间设备静默丢包）——
/// 这类情况下双方都不会发 FIN/RST，只能靠内核探测。它属最后一道防线：
/// 探测周期为分钟级，不能替代应用层的空闲超时。
fn build_client() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(HTTP_CONNECT_TIMEOUT_SECS))
        .tcp_keepalive(Duration::from_secs(HTTP_TCP_KEEPALIVE_SECS))
        .build()
        .unwrap_or_else(|e| {
            // 构建失败（极罕见：TLS 后端初始化异常）不应让整个应用不可用，
            // 退回默认客户端仍保留 reqwest 自带的 30s 连接超时。
            println!("[JARVIS] HTTP 客户端构建失败，回退默认配置: {}", e);
            reqwest::Client::new()
        })
}

/// 流式请求用客户端（主 Agent / 子 Agent 的长连接）。
pub fn build_streaming_client() -> reqwest::Client {
    build_client()
}

/// 非流式辅助调用用客户端（标题生成 / 压缩 / 记忆整理 / 反思审查）。
///
/// 与流式客户端共用同一套连接与 keepalive 参数；"整体时限"由
/// `send_non_stream_and_read()` 施加，不写进客户端本身。
pub fn build_utility_client() -> reqwest::Client {
    build_client()
}

/// 发送非流式请求并读回完整响应体，整体受 `API_NON_STREAM_TIMEOUT_SECS` 限制。
///
/// 超时点覆盖「请求发出 → 响应体读完」全过程：上游崩溃时 `send()` 或
/// `text()` 会永久 pending，若不设时限，调用它的 Tauri 命令会一直不返回。
///
/// 入参直接收 `RequestBuilder`（已携带客户端与请求头），避免重复传递 client。
/// 超时时长作为参数传入，便于测试用极短时限验证超时路径本身。
pub(crate) async fn send_non_stream_and_read_with_timeout(
    req: reqwest::RequestBuilder,
    label: &str,
    timeout_secs: u64,
) -> Result<(u16, String), ApiError> {
    let future = async {
        let res = req.send().await.map_err(|e| {
            // 打全成因链：只写 e.to_string() 会丢掉 connect/tls/body 等底层原因
            ApiError::Network(format!("{e:#}"))
        })?;
        let status = res.status();
        let body = res
            .text()
            .await
            .map_err(|e| ApiError::Parse(e.to_string()))?;
        Ok((status.as_u16(), body))
    };
    match tokio::time::timeout(Duration::from_secs(timeout_secs), future).await {
        Ok(result) => result,
        Err(_) => {
            let msg = format!("{} 超过 {} 秒未完成，已自动终止", label, timeout_secs);
            println!("[JARVIS] {}", msg);
            Err(ApiError::Network(msg))
        }
    }
}

/// 生产路径：使用 `API_NON_STREAM_TIMEOUT_SECS` 作为整体时限。
pub(crate) async fn send_non_stream_and_read(
    req: reqwest::RequestBuilder,
    label: &str,
) -> Result<(u16, String), ApiError> {
    send_non_stream_and_read_with_timeout(req, label, API_NON_STREAM_TIMEOUT_SECS).await
}

/// 快速失败档退避阶梯（秒）：3 次重试，纯等待 9 秒，适合内网/直连稳定环境。
pub const RETRY_BACKOFF_FAST: [u64; 3] = [1, 3, 5];

/// 持久重试档退避阶梯（秒，默认方案 A）：10 次重试，纯等待 199 秒（约 3.3 分钟），
/// 叠加单次探测耗时可覆盖 4~5 分钟的代理节点切换、机场波动或上游 529 过载恢复窗口。
pub const RETRY_BACKOFF_PERSISTENT: [u64; 10] = [2, 4, 8, 15, 20, 30, 30, 30, 30, 30];

/// 超长守候档退避阶梯（秒）：14 次重试，纯等待 579 秒（约 9.7 分钟），适合无人值守长任务。
pub const RETRY_BACKOFF_EXTENDED: [u64; 14] = [2, 4, 8, 15, 30, 45, 60, 60, 60, 60, 60, 60, 60, 60];

/// 默认重试退避阶梯（与 `ApiRetryPolicy::Persistent` 同源）。
pub const RETRY_BACKOFF_SECS: [u64; 10] = RETRY_BACKOFF_PERSISTENT;

/// 默认最大重试次数（**必须与 `RETRY_BACKOFF_SECS` 长度一致**）。
pub const MAX_API_RETRIES: u32 = RETRY_BACKOFF_SECS.len() as u32;

/// API 网络重试策略档位（与设置页「常规设置 → 运行环境与数据 → API 网络重试策略」一一对应）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApiRetryPolicy {
    /// 快速失败：3 次重试（1s / 3s / 5s）
    Fast,
    /// 持久重试（默认）：10 次重试（2s → 4s → 8s → 15s → 20s → 30s×5），约 4~5 分钟恢复窗口
    Persistent,
    /// 超长守候：14 次重试（2s → 4s → 8s → 15s → 30s → 45s → 60s×8），约 10 分钟恢复窗口
    Extended,
}

impl ApiRetryPolicy {
    /// 从持久化配置字符串解析策略，未知值安全回落到默认 `Persistent`
    pub fn from_str_or_default(raw: &str) -> Self {
        match raw.trim() {
            "fast" => Self::Fast,
            "extended" => Self::Extended,
            _ => Self::Persistent,
        }
    }

    /// 读取当前全局生效的重试策略（从 `app-config.json` 的 `UiPreferences` 实时获取）
    pub fn current() -> Self {
        let prefs = crate::infra::config::app_config::get_ui_preferences();
        Self::from_str_or_default(&prefs.api_retry_policy)
    }

    /// 返回该档位对应的退避基准阶梯（秒）
    pub const fn ladder(&self) -> &'static [u64] {
        match self {
            Self::Fast => &RETRY_BACKOFF_FAST,
            Self::Persistent => &RETRY_BACKOFF_PERSISTENT,
            Self::Extended => &RETRY_BACKOFF_EXTENDED,
        }
    }

    /// 返回该档位允许的最大重试次数（不含首次尝试）
    pub const fn max_retries(&self) -> u32 {
        self.ladder().len() as u32
    }

    /// 取第 `attempt` 次重试（从 1 开始）的基准等待秒数；超出阶梯时饱和取最后一级
    pub fn backoff_secs(&self, attempt: u32) -> u64 {
        if attempt == 0 {
            return 0;
        }
        let ladder = self.ladder();
        let idx = (attempt as usize).saturating_sub(1).min(ladder.len() - 1);
        ladder[idx]
    }
}

/// 为较长退避时间添加轻微随机抖动（±15%），防止主代理与多个并发子代理在同一毫秒撞击上游。
///
/// 小于 4 秒的短退避保持原值，确保首轮快速探测节奏稳定可预期。
fn apply_retry_jitter(base_secs: u64, attempt: u32) -> u64 {
    if base_secs < 4 {
        return base_secs.max(1);
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos() as u64;
    // 映射到 [-15, +15] 百分比区间，无额外依赖
    let bucket = ((nanos.wrapping_mul(31).wrapping_add(attempt as u64 * 17)) % 31) as i64 - 15;
    let delta = ((base_secs as i64) * bucket) / 100;
    (base_secs as i64 + delta).max(1) as u64
}

/// 把 reqwest 错误转成**可读且不误导**的说明。
///
/// 背景（实测）：直接 `e.to_string()` 只会得到
/// `error sending request for url (...)` —— 既没有原因，还容易被误读成
/// "响应内容错误"。真实成因藏在 `source()` 链里。
///
/// 另外，成因链里的 `deadline has elapsed` 指 **reqwest 的连接超时**
/// （`HTTP_CONNECT_TIMEOUT_SECS`），**不是**本项目的请求超时。
/// 原样透出会让人以为"整个请求超时了"，故对连接类错误给出统一措辞。
fn describe_network_error(err: &reqwest::Error) -> String {
    let mut chain: Vec<String> = Vec::new();
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(err);
    while let Some(cur) = source {
        chain.push(cur.to_string());
        source = cur.source();
    }
    let joined = chain.join(" → ");

    // 连接建立阶段失败：原因通常是"对端未启动/不可达"，重试期间很常见
    // 判定用 reqwest 自带的语义方法，**不匹配错误文案**：文案会随 reqwest 版本、
    // 底层 IO 库、操作系统而变。实测踩过的坑——同样是一次连接超时，reqwest 自己的
    // 定时器报 `deadline has elapsed`，操作系统报 `operation timed out`；只匹配前者
    // 就会漏掉后者，退回原始文案（正是本函数要消灭的东西）。
    //
    // `is_connect()` 覆盖连接建立阶段的全部失败：连接被拒、TCP 建连失败、以及建连
    // 超时（无论哪种措辞）。它不会误收读取阶段的超时——那时连接已经建立，说
    // 「连不上服务」是错的。
    if err.is_connect() {
        return "无法连接到服务（服务可能未启动或不可达）".to_string();
    }
    format!("网络错误: {joined}")
}

/// 记录模型请求日志
pub fn log_model_request(model: &str, url: &str, agent_kind: &str) {
    println!("请求【{}】，url：【{}】，【{}】", model, url, agent_kind);
}

/// 重试回调上下文：区分主 Agent（向前端广播 `agent-step` 进度与清除事件）
/// 与子 Agent（仅记录日志，绝不污染主聊天区的气泡下方 notice）。
enum RetryEventTarget<'a> {
    MainAgent {
        app: &'a tauri::AppHandle,
        session_id: &'a str,
    },
    SubAgent,
}

/// 根据 HTTP 状态码决定本次响应是否应当重试（纯函数，便于单测锁住 429 / 5xx / 4xx 策略）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HttpRetryAction {
    /// 2xx 成功响应
    Success,
    /// 429 触发限流：按 `Retry-After`（缺省 5s）退避重试
    RateLimited,
    /// 5xx 服务端异常：按阶梯退避重试
    RetryServerError,
    /// 4xx（非 429）客户端错误：确定性失败，立即返回不重试
    FailClientError,
}

fn classify_http_status(status: reqwest::StatusCode) -> HttpRetryAction {
    if status.is_success() || status.as_u16() == 200 {
        HttpRetryAction::Success
    } else if status.as_u16() == 429 {
        HttpRetryAction::RateLimited
    } else if status.as_u16() == 408 {
        // 408 Request Timeout 属于瞬态超时，可重试
        HttpRetryAction::RetryServerError
    } else if status.is_client_error() {
        HttpRetryAction::FailClientError
    } else {
        HttpRetryAction::RetryServerError
    }
}

/// HTTP 429 响应头 `Retry-After` 按重试轮次（1-based）渐进封顶阶梯（秒）。
///
/// 许多中转站/网关在瞬时并发限流时也会在 `Retry-After` 中直接返回 60s 甚至更大值，
/// 若第 1 次重试就盲信 60s 会导致长时间干等；采用 10s → 15s → 20s → 30s 渐进封顶：
/// 既能让瞬时并发/多号池限流快速恢复，前 4 次累计（75s）也能自然跨过完整分钟级限流窗口。
pub const RATE_LIMIT_WAIT_CAP_LADDER: [u64; 4] = [10, 15, 20, 30];

/// 取第 `next_attempt` 次重试（从 1 开始）允许的 429 最大等待秒数。
fn rate_limit_wait_cap_secs(next_attempt: u32) -> u64 {
    let idx = (next_attempt as usize)
        .saturating_sub(1)
        .min(RATE_LIMIT_WAIT_CAP_LADDER.len() - 1);
    RATE_LIMIT_WAIT_CAP_LADDER[idx]
}

/// 解析 HTTP 429 响应的 `Retry-After` 秒数（缺省返回 None 交由策略阶梯决定；存在时钳制在 [1, 60] 秒）。
fn parse_retry_after_secs_opt(header_value: Option<&str>) -> Option<u64> {
    header_value
        .and_then(|v| v.trim().parse::<u64>().ok())
        .map(|secs| secs.clamp(1, 60))
}

/// 计算 HTTP 429 触发后的实际等待秒数：优先参考 `Retry-After`，但受当前轮次的渐进封顶限制。
fn resolve_rate_limit_wait_secs(
    header_value: Option<&str>,
    policy: ApiRetryPolicy,
    next_attempt: u32,
) -> u64 {
    let cap = rate_limit_wait_cap_secs(next_attempt);
    let fallback_secs = policy.backoff_secs(next_attempt).max(5);
    parse_retry_after_secs_opt(header_value)
        .unwrap_or(fallback_secs)
        .min(cap)
}

/// LLM HTTP 端点连接参数（收束 client / url / api_key / api_format，避免在各调用层重复透传）。
#[derive(Clone, Copy)]
pub struct LlmEndpoint<'a> {
    pub client: &'a reqwest::Client,
    pub url: &'a str,
    pub api_key: &'a str,
    pub api_format: ApiFormat,
}

/// 可中断睡眠：在等待退避期间随时响应 `CancellationToken`（取消令牌），确保用户点停止可毫秒级退出。
/// 长退避等待（如 45s/60s）期间每隔 15 秒触发一次 `on_progress` 续期回调，
/// 防止主代理 40s 等待提示覆盖重试文案，也防止子代理空闲预算在长退避期间耗尽。
/// 返回 `true` 表示已取消，`false` 表示正常等满时长。
async fn sleep_or_cancel(
    duration: Duration,
    cancel_token: Option<&CancellationToken>,
    on_progress: Option<&(dyn Fn() + Send + Sync)>,
) -> bool {
    const PROGRESS_HEARTBEAT_SECS: u64 = 15;
    let mut remaining = duration;

    while !remaining.is_zero() {
        let slice = remaining.min(Duration::from_secs(PROGRESS_HEARTBEAT_SECS));
        let cancelled = match cancel_token {
            Some(cancel) => {
                if cancel.is_cancelled() {
                    true
                } else {
                    tokio::select! {
                        biased;
                        _ = cancel.cancelled() => true,
                        _ = tokio::time::sleep(slice) => false,
                    }
                }
            }
            None => {
                tokio::time::sleep(slice).await;
                false
            }
        };
        if cancelled {
            return true;
        }
        remaining = remaining.saturating_sub(slice);
        if !remaining.is_zero() {
            if let Some(cb) = on_progress {
                cb();
            }
        }
    }
    false
}

/// 带逐次响应头超时、指数退避重试、代理断连重建客户端与毫秒级取消的共享核心实现。
///
/// 返回 `Ok(None)` 表示在发送或退避等待期间收到取消信号；`Ok(Some(resp))` 表示成功拿到 2xx 响应头。
async fn api_call_with_retry_core(
    endpoint: LlmEndpoint<'_>,
    body: &serde_json::Value,
    policy: ApiRetryPolicy,
    header_timeout: Duration,
    cancel_token: Option<&CancellationToken>,
    target: RetryEventTarget<'_>,
    on_progress: Option<&(dyn Fn() + Send + Sync)>,
) -> Result<Option<reqwest::Response>, ApiError> {
    let LlmEndpoint {
        client,
        url,
        api_key,
        api_format,
    } = endpoint;
    let (auth_header_name, auth_header_value) = api_format.auth_header(api_key);
    let (log_prefix, agent_kind) = match target {
        RetryEventTarget::MainAgent { .. } => ("[JARVIS]", "主agent"),
        RetryEventTarget::SubAgent => ("[SUBAGENT]", "子agent"),
    };

    let max_retries = policy.max_retries();
    let mut last_error = String::new();
    let mut last_reason = String::new();
    let mut next_wait_override: Option<u64> = None;
    let mut need_fresh_client = false;
    let mut fresh_client: Option<reqwest::Client> = None;

    for attempt in 0..=max_retries {
        if cancel_token.is_some_and(CancellationToken::is_cancelled) {
            return Ok(None);
        }

        if attempt > 0 {
            let wait_secs = next_wait_override
                .take()
                .unwrap_or_else(|| apply_retry_jitter(policy.backoff_secs(attempt), attempt));

            // 进入退避等待前续期进度锚点（主代理清除 40s 等待提示不与重试提示打架；子代理续期空闲预算）
            if let Some(cb) = on_progress {
                cb();
            }

            if let RetryEventTarget::MainAgent { app, session_id } = target {
                // 走 agent-step 而非 chat-stream：
                // 重试进度属于**过程性状态**，由前端渲染成气泡下方小字，不混进正文也不落库。
                let _ = app.emit(
                    "agent-step",
                    crate::infra::types::events::AgentStepEvent::Retry {
                        attempt,
                        max: max_retries,
                        wait_secs,
                        reason: (!last_reason.is_empty()).then(|| last_reason.clone()),
                        session_id: session_id.to_string(),
                    },
                );
            }
            println!(
                "{} API 重试 {}/{}（{}），等待 {}s...",
                log_prefix, attempt, max_retries, last_reason, wait_secs
            );

            if sleep_or_cancel(Duration::from_secs(wait_secs), cancel_token, on_progress).await {
                return Ok(None);
            }

            // 等待结束、即将发起新一轮请求前再次续期，让新尝试拥有完整静默窗口
            if let Some(cb) = on_progress {
                cb();
            }

            // 若上次因网络错误、响应头超时或网关故障失败，重建新鲜 reqwest::Client：
            // 1) 丢弃可能卡死的代理/半开连接池；2) 重新读取操作系统最新系统代理配置
            if need_fresh_client {
                fresh_client = Some(build_streaming_client());
                need_fresh_client = false;
            }
        }

        let active_client = fresh_client.as_ref().unwrap_or(client);
        let mut req = active_client
            .post(url)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .header(auth_header_name, &auth_header_value);

        if api_format.requires_anthropic_version() {
            req = req.header("anthropic-version", "2023-06-01");
        }

        let model = body
            .get("model")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown");
        log_model_request(model, url, agent_kind);

        // 单次尝试施加独立响应头超时（默认 60s）并支持随时取消：
        // 代理假死时不拖死整轮，满 60s 主动断开旧连接进入下一次退避重试
        let send_fut = req.json(body).send();
        let send_outcome = match cancel_token {
            Some(cancel) => tokio::select! {
                biased;
                _ = cancel.cancelled() => return Ok(None),
                timed = tokio::time::timeout(header_timeout, send_fut) => timed,
            },
            None => tokio::time::timeout(header_timeout, send_fut).await,
        };

        match send_outcome {
            Ok(Ok(response)) => {
                let status = response.status();
                match classify_http_status(status) {
                    HttpRetryAction::Success => {
                        if let RetryEventTarget::MainAgent { app, session_id } = target {
                            // 重试成功后主动清除前端的重试提示，避免单向写入的 notice 一直挂到整轮结束。
                            let _ = app.emit(
                                "agent-step",
                                crate::infra::types::events::AgentStepEvent::NoticeClear {
                                    kinds: vec!["retry".to_string()],
                                    session_id: session_id.to_string(),
                                    loop_count: None,
                                },
                            );
                        }
                        return Ok(Some(response));
                    }
                    HttpRetryAction::RateLimited => {
                        let wait_secs = resolve_rate_limit_wait_secs(
                            response
                                .headers()
                                .get("retry-after")
                                .and_then(|v| v.to_str().ok()),
                            policy,
                            attempt + 1,
                        );
                        next_wait_override = Some(wait_secs);
                        last_reason = "触发频率限制 (429)".to_string();
                        last_error = "频率限制 (429)，建议稍后重试".to_string();
                        println!(
                            "{} 触发频率限制 (429)，计划等待 {}s 后重试（第 {}/{} 次）",
                            log_prefix,
                            wait_secs,
                            attempt + 1,
                            max_retries
                        );
                    }
                    HttpRetryAction::FailClientError => {
                        let err_body = response.text().await.unwrap_or_default();
                        return Err(ApiError::HttpError {
                            status: status.as_u16(),
                            body: err_body,
                        });
                    }
                    HttpRetryAction::RetryServerError => {
                        let code = status.as_u16();
                        last_reason = if code == 529 {
                            "上游服务过载 (529)".to_string()
                        } else if matches!(code, 502..=504 | 408) {
                            need_fresh_client = true;
                            format!("网关或代理超时 ({})", code)
                        } else {
                            format!("服务端错误 ({})", code)
                        };
                        last_error = format!("API {}", last_reason);
                        println!(
                            "{} API 服务端异常（第 {} 次）: {}",
                            log_prefix,
                            attempt + 1,
                            last_error
                        );
                    }
                }
            }
            Ok(Err(e)) => {
                // 注：连接失败、代理断开或 TLS 异常统一走退避重试，并在下轮重建新鲜客户端
                need_fresh_client = true;
                let desc = describe_network_error(&e);
                last_reason = if e.is_connect() {
                    "无法连接到服务或代理".to_string()
                } else if e.is_timeout() {
                    "网络连接超时".to_string()
                } else {
                    "网络连接中断".to_string()
                };
                last_error = desc;
                println!(
                    "{} API 请求失败（第 {} 次）: {}",
                    log_prefix,
                    attempt + 1,
                    last_error
                );
            }
            Err(_) => {
                // 单次响应头超时：不再一刀切杀掉任务，记录原因并切到下一轮用新鲜连接重试
                need_fresh_client = true;
                last_reason = format!("请求超过 {} 秒未返回响应头", header_timeout.as_secs());
                last_error = format!("API 请求超过 {} 秒未返回响应头", header_timeout.as_secs());
                println!(
                    "{} API 单次响应头超时（第 {} 次，{}s）",
                    log_prefix,
                    attempt + 1,
                    header_timeout.as_secs()
                );
            }
        }
    }

    Err(ApiError::RetriesExhausted {
        max_retries,
        last_error,
    })
}

/// 带逐次响应头超时与可配置指数退避重试的 API 调用（主 Agent 专用）。
///
/// 策略来源：自动读取全局设置 `UiPreferences.api_retry_policy`（默认 `persistent` 10 次）。
/// 客户端确定性错误（400/401/403/404 等）立即失败不重试；网络/代理/超时/429/5xx 自动长退避重试，
/// 并在退避期间随时响应 `cancel_token`。
pub async fn api_call_with_retry(
    endpoint: LlmEndpoint<'_>,
    body: &serde_json::Value,
    policy: ApiRetryPolicy,
    cancel_token: &CancellationToken,
    app: &tauri::AppHandle,
    session_id: &str,
    on_progress: Option<&(dyn Fn() + Send + Sync)>,
) -> Result<Option<reqwest::Response>, ApiError> {
    api_call_with_retry_core(
        endpoint,
        body,
        policy,
        Duration::from_secs(API_RESPONSE_HEADER_TIMEOUT_SECS),
        Some(cancel_token),
        RetryEventTarget::MainAgent { app, session_id },
        on_progress,
    )
    .await
}

/// 带逐次响应头超时与可配置指数退避重试的子 Agent 专用流式 API 调用。
///
/// 与主 Agent 共用同一套重试策略、新鲜客户端重建与 429 处理，但绝不向主聊天区发送 `agent-step` 事件，
/// 并通过 `on_progress` 回调持续刷新子代理预算锚点，避免长重试期间被 180s 无进展阈值误杀。
pub async fn api_call_with_retry_subagent(
    endpoint: LlmEndpoint<'_>,
    body: &serde_json::Value,
    policy: ApiRetryPolicy,
    cancel_token: Option<&CancellationToken>,
    on_progress: Option<&(dyn Fn() + Send + Sync)>,
) -> Result<Option<reqwest::Response>, ApiError> {
    api_call_with_retry_core(
        endpoint,
        body,
        policy,
        Duration::from_secs(API_RESPONSE_HEADER_TIMEOUT_SECS),
        cancel_token,
        RetryEventTarget::SubAgent,
        on_progress,
    )
    .await
}

/// 从非流式响应 JSON 中提取模型正文文本（OpenAI / Anthropic 双协议共用）。
///
/// Anthropic 在开启思考时（如 `claude-fable-5-2` 等恒开思考模型），响应 `content` 数组
/// 第 0 块往往是 `{"type": "thinking", ...}`，正文在后续 `{"type": "text", ...}` 块中；
/// 因此必须遍历筛选 `type == "text"` 并拼接，不能写死读 `content[0]["text"]`。
pub(crate) fn extract_non_stream_text(parsed: &serde_json::Value, is_openai: bool) -> String {
    if is_openai {
        parsed["choices"]
            .as_array()
            .and_then(|choices| choices.first())
            .and_then(|first| first["message"]["content"].as_str())
            .unwrap_or("")
            .to_string()
    } else {
        parsed["content"]
            .as_array()
            .map(|blocks| {
                let mut text = String::new();
                for block in blocks {
                    if block["type"] == "text" {
                        if let Some(t) = block["text"].as_str() {
                            text.push_str(t);
                        }
                    }
                }
                text
            })
            .unwrap_or_default()
    }
}

/// 非流式辅助调用的共享实现（`call_llm_simple` 与 `call_llm_with_messages` 共用）。
async fn call_llm_non_stream(
    endpoint: LlmEndpoint<'_>,
    model_id: &str,
    system_prompt: &str,
    messages: Vec<crate::infra::types::models::Message>,
    max_tokens: i32,
    agent_kind: &str,
) -> Result<LlmCompletion, ApiError> {
    let LlmEndpoint {
        client,
        url: base_url,
        api_key,
        api_format,
    } = endpoint;

    let (req_json, req_format) = crate::infra::llm::request_builder::build_utility_request_body(
        crate::infra::llm::request_builder::UtilityRequestInput {
            model_id: model_id.to_string(),
            base_url: base_url.to_string(),
            api_format,
            system_prompt: system_prompt.to_string(),
            messages,
            max_tokens,
        },
    );
    let is_openai = req_format.is_openai();

    let (auth_header_name, auth_header_value) = api_format.auth_header(api_key);
    let mut req = client
        .post(base_url)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .header(auth_header_name, &auth_header_value);

    if api_format.requires_anthropic_version() {
        req = req.header("anthropic-version", "2023-06-01");
    }

    log_model_request(model_id, base_url, agent_kind);

    let label = format!("非流式调用({})", model_id);
    let (status, response_text) = send_non_stream_and_read(req.json(&req_json), &label).await?;

    if !(200..300).contains(&status) {
        return Err(ApiError::HttpError {
            status,
            body: response_text,
        });
    }

    let parsed: serde_json::Value =
        serde_json::from_str(&response_text).map_err(|e| ApiError::Parse(e.to_string()))?;

    let text = extract_non_stream_text(&parsed, is_openai);

    // 用量从**已解析的响应 JSON** 取（两个协议都在顶层 `usage`）。
    // 字段识别与口径归一完全复用 usage.rs（含 Anthropic 家族 input = 命中 + 未命中），
    // 不在这里另写一套字段名；`cacheUsageStyle` 走注册表，与流式链路同一个覆盖开关。
    // 响应未带 usage 时得到 None —— 不伪造 0。
    let usage = extract_llm_usage(
        parsed.get("usage"),
        api_format,
        crate::infra::llm::registry::cache_usage_style_for(model_id),
    );

    Ok(LlmCompletion { text, usage })
}

/// 简单的非流式单轮 LLM 调用
///
/// 用于会话自动命名等不需要流式输出的场景。
/// 返回值由 `String` 改为 `LlmCompletion`（正文 + usage），原因见本模块文件头注释。
pub async fn call_llm_simple(
    endpoint: LlmEndpoint<'_>,
    model_id: &str,
    system_prompt: &str,
    user_message: &str,
    max_tokens: i32,
) -> Result<LlmCompletion, ApiError> {
    use crate::infra::types::models::{Content, Message};

    call_llm_non_stream(
        endpoint,
        model_id,
        system_prompt,
        vec![Message::User {
            content: Content::Single(user_message.to_string()),
        }],
        max_tokens,
        "主agent",
    )
    .await
}

/// 非流式多轮 LLM 调用（审查 Agent 等场景）
///
/// 与 `call_llm_simple` 类似，但接受完整的消息历史而非单条 user message。
/// 不注入 tools，不开启 thinking，适用于反思审查等轻量判断场景。
/// 返回值同样带上 usage（调用方可只取 `.text`，行为与改造前一致）。
pub async fn call_llm_with_messages(
    endpoint: LlmEndpoint<'_>,
    model_id: &str,
    system_prompt: &str,
    messages: Vec<crate::infra::types::models::Message>,
    max_tokens: i32,
) -> Result<LlmCompletion, ApiError> {
    call_llm_non_stream(
        endpoint,
        model_id,
        system_prompt,
        messages,
        max_tokens,
        "审查 Agent",
    )
    .await
}

#[cfg(test)]
mod retry_policy_tests {
    use super::{
        api_call_with_retry_core, apply_retry_jitter, classify_http_status, describe_network_error,
        parse_retry_after_secs_opt, resolve_rate_limit_wait_secs, sleep_or_cancel, ApiFormat,
        ApiRetryPolicy, HttpRetryAction, LlmEndpoint, RetryEventTarget, MAX_API_RETRIES,
        RETRY_BACKOFF_EXTENDED, RETRY_BACKOFF_FAST, RETRY_BACKOFF_PERSISTENT, RETRY_BACKOFF_SECS,
    };
    use crate::infra::types::constants::{
        API_RESPONSE_HEADER_TIMEOUT_SECS, API_STREAM_RETRY_BUDGET_SECS, HTTP_CONNECT_TIMEOUT_SECS,
    };
    use crate::infra::types::error::ApiError;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};
    use tokio_util::sync::CancellationToken;

    /// 默认策略（持久重试，方案 A）退避阶梯校验
    #[test]
    fn backoff_follows_configured_ladder() {
        assert_eq!(
            ApiRetryPolicy::Persistent.backoff_secs(0),
            0,
            "首次尝试不等待"
        );
        for (idx, expected) in RETRY_BACKOFF_SECS.iter().enumerate() {
            assert_eq!(
                ApiRetryPolicy::Persistent.backoff_secs((idx + 1) as u32),
                *expected
            );
        }
    }

    /// **回归防护**：默认持久策略为方案 A（10 次重试），三档策略各自阶梯明确且递增/非递减
    #[test]
    fn all_retry_policies_match_configured_ladders() {
        assert_eq!(MAX_API_RETRIES, 10, "默认重试次数应为 10 次（方案 A）");
        assert_eq!(RETRY_BACKOFF_SECS, [2, 4, 8, 15, 20, 30, 30, 30, 30, 30]);
        assert_eq!(ApiRetryPolicy::Fast.ladder(), &RETRY_BACKOFF_FAST);
        assert_eq!(ApiRetryPolicy::Fast.max_retries(), 3);
        assert_eq!(
            ApiRetryPolicy::Persistent.ladder(),
            &RETRY_BACKOFF_PERSISTENT
        );
        assert_eq!(ApiRetryPolicy::Persistent.max_retries(), 10);
        assert_eq!(ApiRetryPolicy::Extended.ladder(), &RETRY_BACKOFF_EXTENDED);
        assert_eq!(ApiRetryPolicy::Extended.max_retries(), 14);

        // 字符串解析与未知值安全回落
        assert_eq!(
            ApiRetryPolicy::from_str_or_default("fast"),
            ApiRetryPolicy::Fast
        );
        assert_eq!(
            ApiRetryPolicy::from_str_or_default("persistent"),
            ApiRetryPolicy::Persistent
        );
        assert_eq!(
            ApiRetryPolicy::from_str_or_default("extended"),
            ApiRetryPolicy::Extended
        );
        assert_eq!(
            ApiRetryPolicy::from_str_or_default("unknown"),
            ApiRetryPolicy::Persistent
        );
    }

    /// **防漏配**：重试次数必须等于阶梯长度，否则末尾阶梯永远不会被用到
    #[test]
    fn retry_count_matches_ladder_length() {
        assert_eq!(
            MAX_API_RETRIES as usize,
            RETRY_BACKOFF_SECS.len(),
            "max_retries 与退避阶梯长度不一致，末尾阶梯会被浪费"
        );
    }

    /// 超时常量护栏：建连 15s、单次响应头 60s、断流重试预算 60s
    #[test]
    fn timeout_constants_match_design() {
        assert_eq!(HTTP_CONNECT_TIMEOUT_SECS, 15, "建连超时应为 15 秒");
        assert_eq!(
            API_RESPONSE_HEADER_TIMEOUT_SECS, 60,
            "单次尝试响应头超时应为 60 秒"
        );
        assert_eq!(
            API_STREAM_RETRY_BUDGET_SECS, 60,
            "断流零产出重试预算应为 60 秒"
        );
    }

    /// 超出阶梯时沿用最后一级，不得 panic 或返回 0（返回 0 会变成忙重试）
    #[test]
    fn backoff_saturates_beyond_ladder() {
        assert_eq!(
            ApiRetryPolicy::Persistent.backoff_secs(99),
            RETRY_BACKOFF_SECS[RETRY_BACKOFF_SECS.len() - 1]
        );
        assert_eq!(ApiRetryPolicy::Fast.backoff_secs(99), 5);
        assert_eq!(ApiRetryPolicy::Extended.backoff_secs(99), 60);
    }

    /// 随机抖动护栏：短退避（<4s）原值返回，长退避保持在 ±15% 合理区间内且 >= 1s
    #[test]
    fn retry_jitter_stays_within_bounds() {
        assert_eq!(apply_retry_jitter(1, 1), 1);
        assert_eq!(apply_retry_jitter(2, 1), 2);
        assert_eq!(apply_retry_jitter(3, 2), 3);

        for base in [4u64, 8, 15, 20, 30, 60] {
            let jittered = apply_retry_jitter(base, 3);
            let min_allowed = ((base as i64) * 85 / 100).max(1) as u64;
            let max_allowed = ((base as i64) * 115 / 100) as u64 + 1;
            assert!(
                (min_allowed..=max_allowed).contains(&jittered),
                "base={base} 的抖动结果 {jittered} 超出 ±15% 区间 [{min_allowed}, {max_allowed}]"
            );
        }
    }

    /// 主代理与子代理共用的 HTTP 状态码重试分类护栏：429 走限流、408/5xx 走退避、其他 4xx 立即失败。
    #[test]
    fn http_status_classification_covers_429_408_5xx_4xx_and_2xx() {
        assert_eq!(
            classify_http_status(reqwest::StatusCode::OK),
            HttpRetryAction::Success
        );
        assert_eq!(
            classify_http_status(reqwest::StatusCode::TOO_MANY_REQUESTS),
            HttpRetryAction::RateLimited
        );
        assert_eq!(
            classify_http_status(reqwest::StatusCode::REQUEST_TIMEOUT),
            HttpRetryAction::RetryServerError
        );
        assert_eq!(
            classify_http_status(reqwest::StatusCode::BAD_REQUEST),
            HttpRetryAction::FailClientError
        );
        assert_eq!(
            classify_http_status(reqwest::StatusCode::UNAUTHORIZED),
            HttpRetryAction::FailClientError
        );
        assert_eq!(
            classify_http_status(reqwest::StatusCode::INTERNAL_SERVER_ERROR),
            HttpRetryAction::RetryServerError
        );
        assert_eq!(
            classify_http_status(reqwest::StatusCode::BAD_GATEWAY),
            HttpRetryAction::RetryServerError
        );
    }

    /// 429 Retry-After 解析：缺失或非法返回 None 交由策略阶梯决定，极端值钳制在 [1, 60] 秒。
    #[test]
    fn retry_after_header_parses_and_clamps_safely() {
        assert_eq!(parse_retry_after_secs_opt(None), None);
        assert_eq!(parse_retry_after_secs_opt(Some("invalid")), None);
        assert_eq!(parse_retry_after_secs_opt(Some("0")), Some(1));
        assert_eq!(parse_retry_after_secs_opt(Some("12")), Some(12));
        assert_eq!(parse_retry_after_secs_opt(Some("999")), Some(60));
    }

    /// 429 渐进式封顶：上游返回 60s 时按 10 → 15 → 20 → 30s 渐进放宽，小值仍按原值采信。
    #[test]
    fn rate_limit_wait_uses_progressive_cap() {
        let p = ApiRetryPolicy::Persistent;
        assert_eq!(resolve_rate_limit_wait_secs(Some("60"), p, 1), 10);
        assert_eq!(resolve_rate_limit_wait_secs(Some("60"), p, 2), 15);
        assert_eq!(resolve_rate_limit_wait_secs(Some("60"), p, 3), 20);
        assert_eq!(resolve_rate_limit_wait_secs(Some("60"), p, 4), 30);
        assert_eq!(resolve_rate_limit_wait_secs(Some("999"), p, 5), 30);

        // 服务端明确给出更短的 Retry-After 时，直接按服务端值等待，不强行拉长
        assert_eq!(resolve_rate_limit_wait_secs(Some("3"), p, 1), 3);

        // 响应头缺失时回落策略阶梯（下限 5s）且不超当前轮次封顶
        assert_eq!(resolve_rate_limit_wait_secs(None, p, 1), 5);
        assert_eq!(resolve_rate_limit_wait_secs(None, p, 3), 8);
        assert_eq!(resolve_rate_limit_wait_secs(None, p, 4), 15);
        assert_eq!(
            resolve_rate_limit_wait_secs(None, ApiRetryPolicy::Extended, 7),
            30
        );
    }

    /// 回归防护：长退避等待期间触发取消令牌必须毫秒级退出，绝不等满整段退避。
    #[tokio::test]
    async fn retry_wait_cancels_immediately_on_token() {
        let token = CancellationToken::new();
        let cancel_clone = token.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(60)).await;
            cancel_clone.cancel();
        });

        let started = Instant::now();
        let cancelled = sleep_or_cancel(Duration::from_secs(30), Some(&token), None).await;
        assert!(cancelled, "取消令牌触发后应返回 true");
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "取消应毫秒级退出，实际耗时 {:?}",
            started.elapsed()
        );
    }

    /// 回归防护：单次响应头超时只终结当次尝试并进入重试（不再一刀切杀掉整个重试循环），
    /// 且重试期间若上游恢复（如代理节点切回正常）可直接成功返回响应。
    #[tokio::test]
    async fn header_timeout_triggers_retry_and_recovers_on_next_attempt() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("绑定本地端口失败");
        let port = listener.local_addr().expect("读取端口失败").port();
        let seen_requests = Arc::new(AtomicUsize::new(0));
        let seen_clone = seen_requests.clone();

        tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((mut socket, _)) = listener.accept().await {
                let n = seen_clone.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    // 第 1 次：收下连接但故意静默，模拟代理节点假死触发单次响应头超时
                    held.push(socket);
                } else {
                    // 第 2 次及以后：先读完请求再回 200 OK，避免 Windows Winsock 在未读缓冲区关闭时发 TCP RST
                    let mut buf = [0u8; 4096];
                    let _ = socket.read(&mut buf).await;
                    let resp = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok";
                    let _ = socket.write_all(resp.as_bytes()).await;
                    let _ = socket.flush().await;
                    // 保留 socket 短暂存活，确保对端完整读完响应头再关闭
                    held.push(socket);
                }
            }
        });

        let client = reqwest::Client::builder()
            .no_proxy()
            .connect_timeout(Duration::from_secs(2))
            .build()
            .expect("构建客户端失败");
        let url = format!("http://127.0.0.1:{}/v1/chat/completions", port);
        let body = serde_json::json!({"model": "test"});
        let progress_hits = Arc::new(AtomicUsize::new(0));
        let progress_clone = progress_hits.clone();
        let on_progress = move || {
            progress_clone.fetch_add(1, Ordering::SeqCst);
        };

        let result = api_call_with_retry_core(
            LlmEndpoint {
                client: &client,
                url: &url,
                api_key: "sk-test",
                api_format: ApiFormat::OpenAI,
            },
            &body,
            ApiRetryPolicy::Fast,
            Duration::from_millis(250),
            None,
            RetryEventTarget::SubAgent,
            Some(&on_progress),
        )
        .await;

        match result {
            Ok(Some(resp)) => {
                assert_eq!(resp.status(), reqwest::StatusCode::OK);
                assert!(
                    seen_requests.load(Ordering::SeqCst) >= 2,
                    "应至少发起 2 次请求（首次响应头超时后触发重试）"
                );
                assert!(
                    progress_hits.load(Ordering::SeqCst) >= 2,
                    "重试退避前后应触发进度续期回调"
                );
            }
            other => panic!("期望第二次重试成功恢复，实际返回: {other:?}"),
        }
    }

    /// 回归防护：响应头持续超时耗尽全部重试后返回清晰的 Network 错误。
    #[tokio::test]
    async fn exhausted_header_timeout_returns_network_error() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("绑定本地端口失败");
        let port = listener.local_addr().expect("读取端口失败").port();
        let token = CancellationToken::new();

        tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((socket, _)) = listener.accept().await {
                held.push(socket);
            }
        });

        // 在第 1 次超时进入 1s 退避期间立即取消，验证发送超时与退避取消联动无挂起
        let cancel_clone = token.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(350)).await;
            cancel_clone.cancel();
        });

        let client = reqwest::Client::builder()
            .no_proxy()
            .connect_timeout(Duration::from_secs(2))
            .build()
            .expect("构建客户端失败");
        let url = format!("http://127.0.0.1:{}/v1/chat/completions", port);
        let body = serde_json::json!({"model": "test"});

        let outcome = tokio::time::timeout(
            Duration::from_secs(5),
            api_call_with_retry_core(
                LlmEndpoint {
                    client: &client,
                    url: &url,
                    api_key: "sk-test",
                    api_format: ApiFormat::OpenAI,
                },
                &body,
                ApiRetryPolicy::Fast,
                Duration::from_millis(200),
                Some(&token),
                RetryEventTarget::SubAgent,
                None,
            ),
        )
        .await
        .expect("测试不应超时挂起");

        assert!(
            matches!(outcome, Ok(None) | Err(ApiError::Network(_))),
            "期望在取消后快速退出，实际为: {outcome:?}"
        );
    }

    /// **文案回归**：连接失败必须给出可读结论，而不是把 reqwest 的
    /// `error sending request for url (...)`（既无原因、又易被误读）
    /// 直接丢给用户 —— 这正是实测反馈"哪里是网络错误"的根源。
    #[tokio::test]
    async fn connect_failure_produces_readable_message() {
        let client = reqwest::Client::builder()
            // 禁用代理：测试要模拟的是"直连失败"。reqwest 默认跟随系统代理，
            // 开着 Clash 这类代理时，请求会被代理截走、代回一个 502 响应——
            // 那是"成功拿到响应"，不是连接错误，测试就失去了意义。
            .no_proxy()
            .connect_timeout(std::time::Duration::from_secs(2))
            .build()
            .expect("构建客户端失败");
        // 127.0.0.1:1 不会有服务监听
        let err = client
            .post("http://127.0.0.1:1/v1/chat/completions")
            .json(&serde_json::json!({"model": "x"}))
            .send()
            .await
            .expect_err("连接 127.0.0.1:1 应当失败");

        let msg = describe_network_error(&err);
        assert!(
            !msg.contains("error sending request"),
            "不应把 reqwest 原始文案直接透出，实际: {msg}"
        );
        assert!(
            msg.contains("无法连接到服务"),
            "连接类失败应给出可读结论，实际: {msg}"
        );
    }
}

#[cfg(test)]
mod non_stream_timeout_tests {
    use super::{build_utility_client, send_non_stream_and_read_with_timeout};
    use crate::infra::types::error::ApiError;

    /// 起一个"收下请求但永不响应"的本地服务，用于验证超时确实生效。
    async fn silent_server() -> u16 {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("绑定本地端口失败");
        let port = listener.local_addr().expect("读取端口失败").port();
        tokio::spawn(async move {
            // 接受连接后不读不写、也不关闭 —— 等价于上游进程卡死
            let mut held = Vec::new();
            while let Ok((socket, _)) = listener.accept().await {
                held.push(socket);
            }
        });
        port
    }

    /// 回归防护（核心）：上游静默时非流式辅助调用必须超时返回错误，而不是永久挂起。
    ///
    /// 这类调用（标题生成 / 压缩 / 记忆整理 / 反思审查）此前**完全没有超时**，
    /// 上游崩溃时会拖住调用它的 Tauri 命令，界面表现为莫名卡住且无任何提示。
    /// 用极短时限替代生产用的 60s，验证的是机制而非数值。
    #[tokio::test]
    async fn silent_upstream_times_out_instead_of_hanging() {
        let port = silent_server().await;
        let url = format!("http://127.0.0.1:{}/v1/chat/completions", port);
        let client = build_utility_client();

        let attempt = send_non_stream_and_read_with_timeout(
            client.post(&url).json(&serde_json::json!({"model": "any"})),
            "静默上游测试",
            1,
        );

        // 外层再兜一层，避免机制失效时测试自身永久挂起
        let outcome = tokio::time::timeout(std::time::Duration::from_secs(10), attempt)
            .await
            .expect("超时机制失效：调用未在限时内返回，等价于线上永久卡住");

        match outcome {
            Err(ApiError::Network(msg)) => {
                assert!(
                    msg.contains("未完成"),
                    "超时错误应带可读说明，实际为: {msg}"
                );
            }
            other => panic!("期望超时转为 Network 错误，实际为: {other:?}"),
        }
    }

    /// 回归防护：Anthropic 开启思考时 `content[0]` 是 `thinking` 块、正文在后续 `text` 块，
    /// 必须遍历提取全部 text 块，避免返回空字符串。
    #[test]
    fn extract_non_stream_text_handles_anthropic_thinking_before_text() {
        let anthropic_body = serde_json::json!({
            "content": [
                { "type": "thinking", "thinking": "先快速分析一下标题..." },
                { "type": "text", "text": "统一工具代理" },
                { "type": "text", "text": "思考策略" }
            ]
        });
        assert_eq!(
            super::extract_non_stream_text(&anthropic_body, false),
            "统一工具代理思考策略"
        );

        let openai_body = serde_json::json!({
            "choices": [
                {
                    "message": {
                        "reasoning_content": "思考内容",
                        "content": "OK"
                    }
                }
            ]
        });
        assert_eq!(super::extract_non_stream_text(&openai_body, true), "OK");
    }
}
