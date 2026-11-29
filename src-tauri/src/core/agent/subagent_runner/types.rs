//! # subagent_runner/types.rs — 子代理执行引擎公共参数、任务结构与安全截断工具
//!
//! 定义子代理运行入口参数结构体 `SubagentRunParams`、工具批处理数据结构、
//! 空转保护常量以及 UTF-8 字符安全截断辅助函数。
//!
//! ## Key Exports
//! - `SubagentRunParams`: `run_subagent` 的强类型入参结构体（替代 9 个扁平参数）
//! - `SubagentTurnUsage`: 单轮用量记账参数结构体
//! - `SubToolTaskData` / `SubToolTaskResult`: 工具批处理任务与执行结果
//! - `MAX_CONSECUTIVE_FAILED_LOOPS`: 连续全败空转阈值
//! - `truncate_chars()`: 按 Unicode 字符数安全截断字符串

/// 连续多少轮"本轮所有工具调用都失败"就判定结构性受阻、提前收口。
///
/// 取 3 不取 1：单轮失败很常见（参数写错、路径不存在），模型通常下一轮能自行修正；
/// 连续 3 轮全败才说明这条路根本走不通。
pub(super) const MAX_CONSECUTIVE_FAILED_LOOPS: u32 = 3;

/// `run_subagent()` 的强类型入参结构体（对应 Java 中的 Builder/Command Parameter Object）。
pub struct SubagentRunParams {
    pub app: tauri::AppHandle,
    pub prompt: String,
    pub read_only: bool,
    pub session_id: String,
    pub task_id: Option<i32>,
    pub label: Option<String>,
    pub subagent_type: Option<String>,
    pub model_override: Option<String>,
    pub skills: Option<Vec<String>>,
}

/// 子代理单轮请求的用量记账参数。
pub(super) struct SubagentTurnUsage<'a> {
    pub session_id: &'a str,
    pub run_id: &'a str,
    pub loop_count: usize,
    pub model_id: &'a str,
    pub agent_role: &'a str,
    pub task_id: Option<i32>,
    pub result: &'a crate::core::agent::StreamResult,
}

/// 子代理单次待执行工具任务。
pub(super) struct SubToolTaskData {
    pub index: usize,
    pub tool_use_id: String,
    pub name: String,
    pub input: serde_json::Value,
}

/// 子代理单次工具执行结果（含去重拦截与参数解析失败）。
pub(super) struct SubToolTaskResult {
    pub index: usize,
    pub tool_use_id: String,
    pub name: String,
    pub output: String,
    /// 本次调用是否失败。用于空转保护：连续多轮"本轮全部失败"即判定结构性受阻。
    pub is_error: bool,
}

/// 按 Unicode 字符数安全截断文本，避免中文等多字节字符按字节 `len()` 误判触发多余省略号。
pub(super) fn truncate_chars(text: &str, max_chars: usize, suffix: &str) -> String {
    let mut chars = text.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{}{}", prefix, suffix)
    } else {
        prefix
    }
}
