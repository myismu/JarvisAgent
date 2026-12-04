//! # mod.rs — Shell 工具模块入口
//!
//! 导出 Shell 和后台任务管理工具定义，统筹模块内部的各个安全与执行组件。
//! （git 不再有专用工具：读写统一走 RunCommand，权限与拦截系统分层管控。）
//!
//! ## Key Exports
//! - `register_tools()`: 注册 shell 相关的 ToolDef
//!
//! ## Dependencies
//! - Internal: crate::core::tools::framework::registry::ToolDef
//! - External: serde_json

pub mod background;
pub mod dialect_guard;
pub mod execution;
pub mod guards;
pub mod lexer;
pub mod path_analysis;
pub mod readonly;
pub mod regexes;
pub mod security;
pub mod types;
pub mod utils;

pub use background::{check_background, stop_background};
pub use execution::run_shell;

use crate::core::tools::framework::registry::ToolDef;
use serde_json::json;
use utils::{
    dir_param_description, shell_command_param_description, shell_tool_description,
    shell_tool_short_description,
};

// --- 工具注册 ---
crate::define_tools! {
    pub fn register_tools(registry) {
        ToolDef {
            name: "RunCommand",
            description: shell_tool_short_description(),
            search_hint: "shell powershell bash command execute run background",
            category: "命令执行",
            schema: json!({
                "name": "RunCommand",
                "description": shell_tool_description(),
                "input_schema": {
                    "type": "object",
                    "properties": {
                        "command": {"type": "string", "description": shell_command_param_description()},
                        "description": {"type": "string", "description": "一句话说明命令用途（显示在权限确认中）"},
                        // dir 于 2026-09-21 补齐，前台与后台模式共用同一套解析与沙箱校验。
                        // 2026-11-20 起 StartBackgroundCommand 并入本工具：长周期服务统一用
                        // run_in_background=true + dir，不再有第二个后台入口。
                        "dir": {"type": "string", "description": dir_param_description()},
                        "timeout": {"type": "integer", "description": "前台等待秒数。主 Agent 默认 60（范围 5-300）：窗口内完成直接返回，超时不杀进程而是自动无损转入后台并返回 task_id 与实时日志尾部；子代理默认 120（范围 5-600），超时终止进程。"},
                        "run_in_background": {"type": "boolean", "description": "是否立即后台执行。永不退出的常驻服务（如 dev server、watch 进程）必须设为 true；普通一次性编译/测试/安装直接走默认前台即可，超时会自动无损转后台。"}
                    },
                    "required": ["command", "description"]
                }
            }),
            should_defer: false,
            is_read_only: false,
            is_concurrency_safe: false,
            is_enabled: true,
        },
        ToolDef {
            name: "CheckBackgroundCommand",
            description: "检查或等待后台任务的执行状态与实时输出",
            search_hint: "check wait background task status output live log",
            category: "命令执行",
            schema: json!({
                "name": "CheckBackgroundCommand",
                "description": "检查后台任务的执行状态和输出（运行中可查看最新尾部实时日志），并支持事件驱动阻塞等待。使用时机：1) 需要等待后台或自动转后台的长任务完成时，传入 task_id 与 wait_seconds（如 60~120），任务完成瞬间即返回，超时返回当前实时日志快照；2) 用户主动询问后台任务状态或排查失败提醒时。若从实时日志判断任务已卡死，可调用 StopBackgroundCommand 终止。严禁不带 wait_seconds 高频轮询，也严禁用 shell sleep/Start-Sleep 盲等！",
                "input_schema": {
                    "type": "object",
                    "properties": {
                        "task_id": {"type": "string", "description": "后台任务 ID。如果留空则返回所有任务状态快照。"},
                        "wait_seconds": {"type": "integer", "description": "可选：阻塞等待指定 task_id 完成的最多秒数（范围 0-120，默认 0 立即返回快照与实时日志）。传入正整数时，任务完成瞬间立即返回结果；超时则返回当前实时日志快照，不会杀进程。仅在提供 task_id 时生效。"}
                    }
                }
            }),
            should_defer: false,
            is_read_only: true,
            is_concurrency_safe: true,
            is_enabled: true,
        },
        ToolDef {
            name: "StopBackgroundCommand",
            description: "终止当前会话中仍在运行的后台任务及其子进程树",
            search_hint: "stop kill terminate background task process",
            category: "命令执行",
            schema: json!({
                "name": "StopBackgroundCommand",
                "description": "终止当前会话中仍在运行的指定后台任务及其整棵子进程树（仅主 Agent 可用，禁止跨会话终止）。适用于：从 CheckBackgroundCommand 的实时日志判断任务已卡死（如等待交互输入、端口冲突）、用户要求停止某个开发服务，或需要释放端口重启服务。",
                "input_schema": {
                    "type": "object",
                    "properties": {
                        "task_id": {"type": "string", "description": "要终止的后台任务 ID（必须属于当前会话）"}
                    },
                    "required": ["task_id"]
                }
            }),
            should_defer: false,
            is_read_only: false,
            is_concurrency_safe: false,
            is_enabled: true,
        }
    }
}
