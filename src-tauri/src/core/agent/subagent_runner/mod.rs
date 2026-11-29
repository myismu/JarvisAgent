//! # subagent_runner/mod.rs — 子代理执行引擎模块入口
//!
//! 按职责拆分为 5 个内聚子模块，消除 1,700+ 行单文件巨无霸并补齐核心单元测试：
//! - `types`: 入参结构体 `SubagentRunParams`、任务结构与 UTF-8 安全截断
//! - `context`: 工具摘要、主 Agent 上下文提取与系统提示词/技能门控拼装
//! - `guards`: 空转状态机、预算判据、双取消令牌与上限部分成果收口
//! - `tool_batch`: 三阶段工具批处理（流式参数解析、去重、可中止并行执行、落盘）
//! - `loop_runner`: `run_subagent()` 主循环编排
//!
//! ## Key Exports
//! - `SubagentRunParams`: `run_subagent()` 的强类型参数结构体
//! - `run_subagent()`: 子代理执行引擎主入口

mod context;
mod guards;
mod loop_runner;
mod tool_batch;
mod types;

#[cfg(test)]
mod tests;

pub use loop_runner::run_subagent;
pub use types::SubagentRunParams;
