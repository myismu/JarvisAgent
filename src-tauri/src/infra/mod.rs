//! # infra/mod.rs — 基础设施层入口
//!
//! 基础设施层提供纯技术能力，不包含 Agent 业务语义。
//! 组织并重导出所有子模块和关键类型。
//!
//! ## 子模块
//! - `types`: 数据模型、错误类型、常量
//! - `config`: 配置管理、数据路径
//! - `db`: SQLite 数据库连接
//! - `llm`: LLM 客户端、适配器、注册表
//!
//! ## 关键重导出
//! - `AgentError`, `ApiError`, `ToolError`, `MemoryError`
//! - `AgentConfig`, `ConfigState`, `load_config`, `save_config`

pub mod config;
pub mod db;
pub mod llm;
pub mod types;

pub mod background;
pub mod credentials;
pub mod debug_logger;
pub mod log_maintenance;
pub mod process_mitigation;
pub mod shell_command;
pub mod shell_dialect;
pub mod shell_env;
pub mod system_metrics;

// 重导出常用基础类型
pub use config::data_paths;
pub use types::{
    constants, error,
    models::{self, Content, ContentBlock, Message, SessionMemory, Task, TaskStatus},
};
