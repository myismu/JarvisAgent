//! # core/tools/lsp_tools/mod.rs — LSP 高阶语义检查工具（`LspInspect`）
//!
//! 作为按需延迟工具（`should_defer: true`）挂入工具目录，不膨胀核心 Prompt Cache：
//! - `operation = "diagnostics"`：获取指定文件的编译器实时诊断（Error / Warning 列表）
//! - `operation = "hover"`：获取指定文件行号与符号的编译器推导类型签名与文档注释

use crate::core::lsp::uri::find_symbol_utf16_col;
use crate::core::lsp::{LspLanguage, LspManagerState};
use crate::core::tools::file_tools::workspace::resolve_exec_path;
use crate::core::tools::framework;
use crate::core::tools::framework::permission::{ensure_read_path_permission, normalize_tool_path};
use crate::core::tools::framework::registry::ToolDef;
use serde_json::json;
use std::path::Path;
use std::time::Duration;
use tauri::Manager;

crate::define_tools! {
    pub fn register_tools(registry) {
        ToolDef {
            name: "LspInspect",
            description: "通过语言服务器（LSP）获取指定文件的实时编译诊断或悬停类型签名与文档",
            search_hint: "lsp diagnostics hover type signature compiler error warning",
            category: "代码语义",
            schema: json!({
                "name": "LspInspect",
                "description": "利用本地语言服务器（LSP）执行编译器级语义检查。支持两种操作：\n- `diagnostics`：获取指定文件的实时编译器 Error/Warning 诊断列表（无需跑全量编译）；\n- `hover`：查询指定文件某行某符号的精确推导类型签名与文档注释。\n仅在已绑定项目的会话且对应语言 LSP 已就绪时可用；若未安装会明确提示。",
                "input_schema": {
                    "type": "object",
                    "properties": {
                        "operation": {
                            "type": "string",
                            "enum": ["diagnostics", "hover"],
                            "description": "操作类型：diagnostics（编译诊断）或 hover（悬停类型与文档）"
                        },
                        "path": {
                            "type": "string",
                            "description": "目标源码文件路径（相对工作区或绝对路径）"
                        },
                        "line": {
                            "type": "integer",
                            "description": "仅 hover 必填：目标符号所在行号（1-based）"
                        },
                        "symbol": {
                            "type": "string",
                            "description": "仅 hover 可选：目标符号名，用于精确定位该行的列偏移"
                        }
                    },
                    "required": ["operation", "path"]
                }
            }),
            should_defer: true,
            is_read_only: true,
            is_concurrency_safe: true,
            is_enabled: true,
        },
    }
}

async fn get_session_workspace(
    app: &tauri::AppHandle,
    session_id: &str,
) -> Option<std::path::PathBuf> {
    let sm = app.try_state::<crate::core::runtime::SessionManager>()?;
    let ctx = sm.get_or_create(session_id).await;
    let ws = ctx.workspace.lock().await.clone();
    ws
}

/// `LspInspect` 统一执行入口
pub async fn lsp_inspect(
    app: &tauri::AppHandle,
    input: &serde_json::Value,
    session_id: &str,
) -> framework::ToolCallResult {
    let operation = input["operation"].as_str().unwrap_or("").trim();
    let raw_path = input["path"]
        .as_str()
        .or_else(|| input["file_path"].as_str())
        .unwrap_or("")
        .trim();
    if raw_path.is_empty() {
        return framework::ToolCallResult::error("LspInspect 错误: path 不能为空。".to_string());
    }

    let normalized_path = normalize_tool_path(raw_path);
    if let Err(err) = ensure_read_path_permission(&normalized_path) {
        return framework::ToolCallResult::error(err);
    }

    let Some(ws) = get_session_workspace(app, session_id).await else {
        return framework::ToolCallResult::ok(
            "LspInspect 不可用：当前为独立会话（未绑定项目工作区），已按安全策略禁止启动语言服务。"
                .to_string(),
        );
    };

    let exec_path = resolve_exec_path(&normalized_path, Some(&ws));
    let file_path = Path::new(&exec_path);
    if !file_path.exists() {
        return framework::ToolCallResult::error(format!(
            "LspInspect 错误: 文件不存在 —— {}",
            file_path.display()
        ));
    }

    let Some(language) = LspLanguage::from_path(file_path) else {
        return framework::ToolCallResult::ok(format!(
            "LspInspect 暂不支持该文件类型的语言服务: {}",
            file_path.display()
        ));
    };

    let Some(lsp_state) = app.try_state::<LspManagerState>() else {
        return framework::ToolCallResult::ok(
            "LspInspect 不可用：LSP 管理器未初始化。".to_string(),
        );
    };

    let Some(client) = lsp_state.0.get_or_start(&ws, language).await else {
        return framework::ToolCallResult::ok(format!(
            "LspInspect 不可用：未检测到 {} ({})，可在「设置 → 语言服务」中一键安装，或使用常规命令检查。",
            language.display_name(),
            language.server_name()
        ));
    };

    match operation {
        "diagnostics" => match client
            .diagnostics_for_path(file_path, Duration::from_millis(800))
            .await
        {
            Ok(diags) if diags.is_empty() => framework::ToolCallResult::ok(format!(
                "[LSP · {}] {} 当前无编译诊断报错或警告。",
                client.server_name,
                file_path.display()
            )),
            Ok(diags) => {
                let mut out = format!(
                    "[LSP · {}] {} 共检测到 {} 条诊断:\n",
                    client.server_name,
                    file_path.display(),
                    diags.len()
                );
                for diag in diags.iter().take(50) {
                    let code_part = diag
                        .code
                        .as_deref()
                        .map(|c| format!(" [{}]", c))
                        .unwrap_or_default();
                    out.push_str(&format!(
                        "- [{}] 第 {} 行第 {} 列{}: {}\n",
                        diag.severity_label(),
                        diag.line,
                        diag.col,
                        code_part,
                        diag.message
                    ));
                }
                if diags.len() > 50 {
                    out.push_str(&format!(
                        "… 已截断，另有 {} 条诊断未展示。\n",
                        diags.len() - 50
                    ));
                }
                framework::ToolCallResult::ok(out)
            }
            Err(err) => {
                framework::ToolCallResult::error(format!("LspInspect(diagnostics) 失败: {err}"))
            }
        },
        "hover" => {
            let line_1 = input["line"].as_u64().unwrap_or(0);
            if line_1 == 0 {
                return framework::ToolCallResult::error(
                    "LspInspect(hover) 错误: line 必须是 >= 1 的整数行号。".to_string(),
                );
            }
            let content = match tokio::fs::read_to_string(file_path).await {
                Ok(c) => c,
                Err(e) => {
                    return framework::ToolCallResult::error(format!(
                        "LspInspect(hover) 读取文件失败: {e}"
                    ))
                }
            };
            let target_line = content.lines().nth((line_1 - 1) as usize).unwrap_or("");
            let symbol = input["symbol"].as_str().unwrap_or("").trim();
            let col_0 = if !symbol.is_empty() {
                find_symbol_utf16_col(target_line, symbol).unwrap_or(0)
            } else {
                // 未指定 symbol 时取该行第一个非空白字符位置
                let first_non_ws = target_line.find(|c: char| !c.is_whitespace()).unwrap_or(0);
                crate::core::lsp::uri::utf16_col_for_byte_offset(target_line, first_non_ws)
            };

            match client.hover(file_path, (line_1 - 1) as u32, col_0).await {
                Ok(Some(md)) => framework::ToolCallResult::ok(format!(
                    "[LSP · {}] {}:{}\n{}",
                    client.server_name,
                    file_path.display(),
                    line_1,
                    md
                )),
                Ok(None) => framework::ToolCallResult::ok(format!(
                    "[LSP · {}] {}:{} 处无可用的悬停类型或文档信息。",
                    client.server_name,
                    file_path.display(),
                    line_1
                )),
                Err(err) => {
                    framework::ToolCallResult::error(format!("LspInspect(hover) 失败: {err}"))
                }
            }
        }
        _ => framework::ToolCallResult::error(
            "LspInspect 错误: operation 必须是 diagnostics 或 hover。".to_string(),
        ),
    }
}
