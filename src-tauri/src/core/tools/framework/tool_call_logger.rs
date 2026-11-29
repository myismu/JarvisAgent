//! # tool_call_logger.rs — 工具调用审计日志模块
//!
//! 记录每次工具调用的成败、错误类型和纠正轨迹，用于分析 LLM 在元工具架构下的错误模式。
//! 日志以 JSONL 格式 append-only 写入 `data/logs/tool_calls/` 目录，按 session 隔离。
//! 配套 HTML 查看器：`data/logs/log-viewer.html`（统一审计中心）
//!
//! ## Key Exports
//! - `ToolCallLogger`: 全局日志写入器（单例，线程安全）
//! - `DeferredToolCallLog` / `CoreToolCallLog`: 按需与核心工具调用审计入参结构体
//! - `log_deferred_call()`: 记录 ExecuteTool 调用（含校验失败和执行结果）
//! - `log_core_call()`: 记录核心工具直接调用
//! - `flush_session_summary()`: 生成 session 级汇总统计
//!
//! ## Dependencies
//! - Internal: `crate::infra::config::data_paths`
//! - External: `serde`, `serde_json`, `chrono`
//!
//! ## Constraints
//! - append-only 写入，不持有文件句柄（每次写入独立 open/write/close）
//! - per-session 纠正追踪在内存中维护，不持久化
//! - args_summary 仅记录关键字段，不序列化完整参数（避免日志膨胀）

use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

use serde::Serialize;

// ───────────────────────── 枚举定义 ─────────────────────────

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ToolCallStatus {
    Ok,
    Error,
    Blocked,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ErrorType {
    MissingParam,
    ToolNotFound,
    NotDeferred,
    IntentBlocked,
    ModeBlocked,
    ExecutionFailed,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CorrectionStrategy {
    RetryWithFix,
    SwitchTool,
    StepBack,
    GiveUp,
}

// ───────────────────────── 日志记录结构 ─────────────────────────

#[derive(Debug, Clone, Serialize, Default)]
pub struct CorrectionInfo {
    pub is_correction: bool,
    pub corrects_seq: Option<u64>,
    pub attempt: u32,
    pub strategy: Option<CorrectionStrategy>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DiagnosisInfo {
    pub followed_protocol: bool,
    pub searched_before: bool,
    pub schema_read: bool,
}

/// 一次工具调用产生的 token 用量。
///
/// 只有"自己跑独立 Agent Loop"的工具会产生非零值（`RunSubagent`、
/// `RunSubagentsSequentially`），其余工具恒为不适用（0）。
///
/// 刻意做成结构体，而不是给 `log_deferred_call` 再补两个 `u64` 位置参数：
/// 那两个参数类型相同、位置相邻，极容易传反——同批次刚修掉一个同类的传参事故
/// （`tools/mod.rs` 里把变量 `agent_type` 写成了字符串字面量 `"agent_type"`）。
#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct TokenUsage {
    /// 输入 token（该工具自身发起的全部请求之和；不适用时为 0）
    pub input: u64,
    /// 输出 token（同上）
    pub output: u64,
}

impl TokenUsage {
    /// 不产生 token 用量的工具（绝大多数）
    pub const NONE: TokenUsage = TokenUsage {
        input: 0,
        output: 0,
    };

    /// 由工具返回值构造（来源见 `ToolCallResult::with_usage`）
    pub fn new(input: u64, output: u64) -> Self {
        Self { input, output }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ToolCallRecord {
    pub ts: String,
    pub session_id: String,
    /// 调用来源："main"（主 Agent 循环）或 "subagent"
    pub agent_type: String,
    pub seq: u64,
    pub tool: String,
    pub args_summary: serde_json::Value,
    pub intent: String,
    pub work_mode: String,
    pub status: ToolCallStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_type: Option<ErrorType>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_message: Option<String>,
    pub correction: CorrectionInfo,
    pub diagnosis: DiagnosisInfo,
    /// 本次调用的输入 token 用量。
    ///
    /// 字段恒定存在（不适用时写 0），读日志的一方可以直接累加，不必先判字段是否存在
    /// ——缺失在 JS 里会参与运算变成 NaN，比 0 更难排查。
    pub input_tokens: u64,
    /// 本次调用的输出 token 用量（语义同上）
    pub output_tokens: u64,
}

// ───────────────────────── per-session 纠正追踪状态 ─────────────────────────

struct LastError {
    seq: u64,
    tool_name: String,
    error_type: ErrorType,
    correction_attempts: u32,
}

pub struct SessionToolAudit {
    seq: u64,
    /// 本 session 内是否调用过 DiscoverTools（用于 diagnosis.followed_protocol）
    searched_tools_names: Vec<String>,
    /// 最近一次未纠正的错误
    last_error: Option<LastError>,
    /// 统计
    total_calls: u64,
    total_errors: u64,
    total_corrections: u64,
    successful_corrections: u64,
    unresolved_errors: u64,
    error_breakdown: HashMap<String, u64>,
}

impl SessionToolAudit {
    fn new() -> Self {
        Self {
            seq: 0,
            searched_tools_names: Vec::new(),
            last_error: None,
            total_calls: 0,
            total_errors: 0,
            total_corrections: 0,
            successful_corrections: 0,
            unresolved_errors: 0,
            error_breakdown: HashMap::new(),
        }
    }

    fn next_seq(&mut self) -> u64 {
        self.seq += 1;
        self.seq
    }

    fn record_search(&mut self, tool_names: Vec<String>) {
        for name in tool_names {
            if !self.searched_tools_names.contains(&name) {
                self.searched_tools_names.push(name);
            }
        }
    }

    fn record_error(&mut self, seq: u64, tool_name: &str, error_type: &ErrorType) {
        self.total_errors += 1;
        *self
            .error_breakdown
            .entry(format!("{:?}", error_type))
            .or_insert(0) += 1;
        self.last_error = Some(LastError {
            seq,
            tool_name: tool_name.to_string(),
            error_type: error_type.clone(),
            correction_attempts: 0,
        });
    }

    fn build_correction(&mut self, current_tool: &str) -> CorrectionInfo {
        if let Some(ref mut last_err) = self.last_error {
            // 本次调用是对上次错误的纠正尝试
            let is_related = current_tool == last_err.tool_name
                || (last_err.error_type == ErrorType::NotDeferred && current_tool == "ExecuteTool");
            if is_related {
                last_err.correction_attempts += 1;
                self.total_corrections += 1;
                return CorrectionInfo {
                    is_correction: true,
                    corrects_seq: Some(last_err.seq),
                    attempt: last_err.correction_attempts,
                    strategy: Some(infer_strategy(&last_err.error_type, current_tool)),
                };
            }
        }
        CorrectionInfo::default()
    }

    fn clear_error_on_success(&mut self) {
        if self.last_error.is_some() {
            self.successful_corrections += 1;
            self.last_error = None;
        }
    }

    /// 当新调用与上次错误无关时，将上次错误标记为"放弃/未解决"
    fn abandon_unrelated_error(&mut self, current_tool: &str) {
        if let Some(ref last_err) = self.last_error {
            let is_related = current_tool == last_err.tool_name
                || (last_err.error_type == ErrorType::NotDeferred && current_tool == "ExecuteTool");
            if !is_related {
                self.unresolved_errors += 1;
                self.last_error = None;
            }
        }
    }
}

fn infer_strategy(error_type: &ErrorType, current_tool: &str) -> CorrectionStrategy {
    match error_type {
        ErrorType::ToolNotFound => CorrectionStrategy::SwitchTool,
        ErrorType::NotDeferred => {
            if current_tool == "ExecuteTool" {
                CorrectionStrategy::RetryWithFix
            } else {
                CorrectionStrategy::SwitchTool
            }
        }
        ErrorType::MissingParam => CorrectionStrategy::RetryWithFix,
        ErrorType::ModeBlocked | ErrorType::IntentBlocked => CorrectionStrategy::StepBack,
        ErrorType::ExecutionFailed => CorrectionStrategy::RetryWithFix,
    }
}

// ───────────────────────── 全局 Logger ─────────────────────────

pub struct ToolCallLogger {
    log_dir: PathBuf,
    policy: crate::infra::log_maintenance::LogPolicy,
    sessions: Mutex<HashMap<String, SessionToolAudit>>,
}

/// ExecuteTool（按需工具）审计日志入参。
pub struct DeferredToolCallLog<'a> {
    pub session_id: &'a str,
    pub agent_type: &'a str,
    pub tool_name: &'a str,
    pub args: &'a serde_json::Value,
    pub intent: &'a str,
    pub work_mode: &'a str,
    pub status: ToolCallStatus,
    pub error_type: Option<ErrorType>,
    pub error_message: Option<String>,
    pub searched_before: bool,
    pub usage: TokenUsage,
}

/// 核心工具直接调用审计日志入参。
pub struct CoreToolCallLog<'a> {
    pub session_id: &'a str,
    pub agent_type: &'a str,
    pub tool_name: &'a str,
    pub args: &'a serde_json::Value,
    pub intent: &'a str,
    pub work_mode: &'a str,
    pub status: ToolCallStatus,
    pub error_message: Option<String>,
}

impl ToolCallLogger {
    pub fn new() -> Self {
        let log_dir = crate::infra::config::data_paths::logs_dir().join("tool_calls");
        let _ = std::fs::create_dir_all(&log_dir);
        Self {
            log_dir,
            policy: crate::infra::log_maintenance::LogPolicy::from_env(),
            sessions: Mutex::new(HashMap::new()),
        }
    }

    /// 记录 ExecuteTool 调用
    pub fn log_deferred_call(&self, entry: DeferredToolCallLog<'_>) {
        let DeferredToolCallLog {
            session_id,
            agent_type,
            tool_name,
            args,
            intent,
            work_mode,
            status,
            error_type,
            error_message,
            searched_before,
            usage,
        } = entry;
        let mut sessions = self.sessions.lock().unwrap();
        let audit = sessions
            .entry(session_id.to_string())
            .or_insert_with(SessionToolAudit::new);

        // 如果新调用与上次错误无关，将上次错误标记为放弃
        audit.abandon_unrelated_error(tool_name);

        let seq = audit.next_seq();
        let correction = audit.build_correction(tool_name);
        let followed_protocol = searched_before;

        if status == ToolCallStatus::Ok {
            audit.clear_error_on_success();
        } else if let Some(ref et) = error_type {
            audit.record_error(seq, tool_name, et);
        }

        audit.total_calls += 1;

        let record = ToolCallRecord {
            ts: chrono::Utc::now().to_rfc3339(),
            session_id: session_id.to_string(),
            agent_type: agent_type.to_string(),
            seq,
            tool: "ExecuteTool".to_string(),
            args_summary: extract_deferred_args_summary(tool_name, args),
            intent: intent.to_string(),
            work_mode: work_mode.to_string(),
            status,
            error_type,
            error_message,
            correction,
            diagnosis: DiagnosisInfo {
                followed_protocol,
                searched_before,
                schema_read: searched_before,
            },
            input_tokens: usage.input,
            output_tokens: usage.output,
        };

        drop(sessions);
        self.write_record(session_id, &record);
    }

    /// 记录核心工具直接调用
    pub fn log_core_call(&self, entry: CoreToolCallLog<'_>) {
        let CoreToolCallLog {
            session_id,
            agent_type,
            tool_name,
            args,
            intent,
            work_mode,
            status,
            error_message,
        } = entry;
        let mut sessions = self.sessions.lock().unwrap();
        let audit = sessions
            .entry(session_id.to_string())
            .or_insert_with(SessionToolAudit::new);

        // 如果新调用与上次错误无关，将上次错误标记为放弃
        audit.abandon_unrelated_error(tool_name);

        let seq = audit.next_seq();
        audit.total_calls += 1;

        let record = ToolCallRecord {
            ts: chrono::Utc::now().to_rfc3339(),
            session_id: session_id.to_string(),
            agent_type: agent_type.to_string(),
            seq,
            tool: tool_name.to_string(),
            args_summary: extract_core_args_summary(tool_name, args),
            intent: intent.to_string(),
            work_mode: work_mode.to_string(),
            status,
            error_type: None,
            error_message,
            correction: CorrectionInfo::default(),
            diagnosis: DiagnosisInfo {
                followed_protocol: true,
                searched_before: true,
                schema_read: true,
            },
            // 核心工具不产生 token 用量：会产生用量的两个（RunSubagent、
            // RunSubagentsSequentially）都已是按需工具，走 log_deferred_call 那条路
            input_tokens: 0,
            output_tokens: 0,
        };

        drop(sessions);
        self.write_record(session_id, &record);
    }

    /// 检查某工具是否在本 session 内被 DiscoverTools 查询过
    pub fn has_searched(&self, session_id: &str, tool_name: &str) -> bool {
        let sessions = self.sessions.lock().unwrap();
        sessions
            .get(session_id)
            .map(|a| a.searched_tools_names.iter().any(|n| n == tool_name))
            .unwrap_or(false)
    }

    /// 记录 DiscoverTools 调用（更新审计状态）
    pub fn record_search_tools(&self, session_id: &str, matched_names: Vec<String>) {
        let mut sessions = self.sessions.lock().unwrap();
        let audit = sessions
            .entry(session_id.to_string())
            .or_insert_with(SessionToolAudit::new);
        audit.record_search(matched_names);
    }

    /// 生成 session 级汇总统计并写入 summary 文件
    pub fn flush_session_summary(&self, session_id: &str) {
        let mut sessions = self.sessions.lock().unwrap();
        let Some(mut audit) = sessions.remove(session_id) else {
            return;
        };

        // session 结束时，如果 last_error 仍存在，计为未解决
        if audit.last_error.is_some() {
            audit.unresolved_errors += 1;
        }

        let correction_rate = if audit.total_corrections > 0 {
            audit.successful_corrections as f64 / audit.total_corrections as f64
        } else {
            0.0
        };

        let summary = serde_json::json!({
            "session_id": session_id,
            "total_calls": audit.total_calls,
            "total_errors": audit.total_errors,
            "total_corrections": audit.total_corrections,
            "correction_success_rate": correction_rate,
            "unresolved_errors": audit.unresolved_errors,
            "error_breakdown": audit.error_breakdown,
        });

        let path = self.log_dir.join(format!("{}_summary.json", session_id));
        if let Ok(mut file) = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&path)
        {
            let _ = writeln!(
                file,
                "{}",
                serde_json::to_string_pretty(&summary).unwrap_or_default()
            );
        }
    }

    fn write_record(&self, session_id: &str, record: &ToolCallRecord) {
        let date = chrono::Local::now().format("%Y-%m-%d").to_string();
        // 按大小分片：超过阈值自动写 <date>_<session>.2.jsonl、.3.jsonl …
        let filename = crate::infra::log_maintenance::resolve_part_file(
            &self.log_dir,
            &date,
            session_id,
            &self.policy,
        );
        let path = self.log_dir.join(filename);

        // 多个子代理会并发写同一个文件；Windows 上并发 append 会交错，
        // 把两条 JSON 粘成一行导致记录读不出来。这里用进程级锁串行化"打开 + 写一行"。
        static APPEND_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = APPEND_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) {
            if let Ok(line) = serde_json::to_string(record) {
                let _ = writeln!(file, "{}", line);
            }
        }
    }
}

impl Default for ToolCallLogger {
    fn default() -> Self {
        Self::new()
    }
}

// ───────────────────────── 辅助函数 ─────────────────────────

/// 从 ExecuteTool 的 args 中提取关键字段作为日志摘要（避免序列化完整参数）
fn extract_deferred_args_summary(tool_name: &str, args: &serde_json::Value) -> serde_json::Value {
    let mut summary = serde_json::json!({ "name": tool_name });

    // 优先从 args["args"] 提取（正常调用路径），fallback 到顶层（错误路径）
    let source = args
        .get("args")
        .and_then(|v| v.as_object())
        .or_else(|| args.as_object());

    if let Some(inner_args) = source {
        for key in &[
            "path",
            "command",
            "query",
            "pattern",
            "content",
            "subagent_type",
        ] {
            if let Some(val) = inner_args.get(*key) {
                summary[*key] = val.clone();
            }
        }
    }
    summary
}

/// 从核心工具的 args 中提取关键字段
fn extract_core_args_summary(tool_name: &str, args: &serde_json::Value) -> serde_json::Value {
    let mut summary = serde_json::json!({ "name": tool_name });
    for key in &[
        "path",
        "command",
        "query",
        "pattern",
        "prompt",
        "skill",
        "subagent_type",
    ] {
        if let Some(val) = args.get(*key) {
            summary[*key] = val.clone();
        }
    }
    summary
}

// ───────────────────────── 全局单例 ─────────────────────────

use std::sync::OnceLock;

static LOGGER: OnceLock<ToolCallLogger> = OnceLock::new();

pub fn tool_call_logger() -> &'static ToolCallLogger {
    LOGGER.get_or_init(ToolCallLogger::new)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 并发写入不能把两行粘成一行（与权限观察日志同一个问题，同样的修法）
    #[test]
    fn concurrent_writes_never_corrupt_jsonl_lines() {
        let home = std::env::temp_dir().join("jarvisagent-audit-concurrency-test");
        let _ = std::fs::create_dir_all(&home);
        let _ = crate::AGENT_HOME_DIR.set(home);

        let logger = ToolCallLogger::new();
        let dir = logger.log_dir.clone();
        let session = "sess-audit-concurrent";

        // 清掉上次跑留下的文件，保证可重复执行
        let date = chrono::Local::now().format("%Y-%m-%d").to_string();
        let path = dir.join(format!("{}_{}.jsonl", date, session));
        let _ = std::fs::remove_file(&path);

        let base = ToolCallRecord {
            ts: "2026-09-13T00:00:00Z".to_string(),
            session_id: session.to_string(),
            agent_type: "subagent".to_string(),
            seq: 1,
            tool: "ReadFile".to_string(),
            args_summary: serde_json::json!({"name": "ReadFile"}),
            intent: "ACTION".to_string(),
            work_mode: "edit".to_string(),
            status: ToolCallStatus::Ok,
            error_type: None,
            error_message: None,
            correction: CorrectionInfo::default(),
            diagnosis: DiagnosisInfo {
                followed_protocol: true,
                searched_before: true,
                schema_read: true,
            },
            input_tokens: 0,
            output_tokens: 0,
        };

        std::thread::scope(|scope| {
            for _ in 0..8 {
                let logger = &logger;
                let record = base.clone();
                scope.spawn(move || {
                    for _ in 0..25 {
                        logger.write_record(session, &record);
                    }
                });
            }
        });

        let content = std::fs::read_to_string(&path).expect("审计日志应落盘");
        let lines: Vec<&str> = content.lines().filter(|l| !l.trim().is_empty()).collect();
        assert_eq!(lines.len(), 200, "8 线程 × 25 条应完整写入");
        for (index, line) in lines.iter().enumerate() {
            assert!(
                serde_json::from_str::<serde_json::Value>(line).is_ok(),
                "第 {} 行被写坏了",
                index + 1
            );
        }
    }

    #[test]
    fn test_correction_tracking() {
        let mut audit = SessionToolAudit::new();
        // 模拟一次错误
        let seq = audit.next_seq();
        audit.record_error(seq, "WriteFile", &ErrorType::ModeBlocked);
        assert_eq!(audit.total_errors, 1);

        // 模拟纠正尝试
        let correction = audit.build_correction("WriteFile");
        assert!(correction.is_correction);
        assert_eq!(correction.corrects_seq, Some(1));
        assert_eq!(correction.attempt, 1);

        // 纠正成功
        audit.clear_error_on_success();
        assert_eq!(audit.successful_corrections, 1);
        assert!(audit.last_error.is_none());
    }

    #[test]
    fn test_deferred_args_summary() {
        let args = serde_json::json!({
            "name": "WriteFile",
            "args": {
                "path": "src/main.rs",
                "content": "fn main() {}",
                "extra_field": "ignored"
            }
        });
        let summary = extract_deferred_args_summary("WriteFile", &args);
        assert_eq!(summary["name"], "WriteFile");
        assert_eq!(summary["path"], "src/main.rs");
        // content 超过 200 字符时会被截断，这里不会
        assert!(summary.get("extra_field").is_none());
    }
}
