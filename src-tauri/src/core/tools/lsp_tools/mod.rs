//! # core/tools/lsp_tools/mod.rs — LSP 高阶语义检查工具（`LspInspect`）
//!
//! 作为按需延迟工具（`should_defer: true`）挂入工具目录，不膨胀核心 Prompt Cache：
//! - `operation = "diagnostics"`：获取指定文件的编译器实时诊断（Error / Warning 列表）
//! - `operation = "hover"`：获取指定文件行号与符号的编译器推导类型签名与文档注释
//! - `operation = "incoming_calls"`：查询调用链上游（谁调用了目标函数/方法）
//! - `operation = "outgoing_calls"`：查询调用链下游（目标函数/方法内部调用了哪些函数）

use crate::core::lsp::client::LspCallHierarchyEntry;
use crate::core::lsp::transport::LspTransportError;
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

const CALL_HIERARCHY_DEFAULT_LIMIT: usize = 30;
const CALL_HIERARCHY_MAX_LIMIT: usize = 100;

crate::define_tools! {
    pub fn register_tools(registry) {
        ToolDef {
            name: "LspInspect",
            description: "通过语言服务器（LSP）获取编译诊断、悬停类型签名或调用链上下游分析（Call Hierarchy）",
            search_hint: "lsp diagnostics hover type signature compiler error warning call hierarchy incoming outgoing callers callees",
            category: "代码语义",
            schema: json!({
                "name": "LspInspect",
                "description": "利用本地语言服务器（LSP）执行编译器级语义检查。支持四种操作：\n- `diagnostics`：获取指定文件的实时编译器 Error/Warning 诊断列表（无需跑全量编译）；\n- `hover`：查询指定文件某行某符号的精确推导类型签名与文档注释；\n- `incoming_calls`：查询调用链上游（列出哪些方法/函数调用了目标符号）；\n- `outgoing_calls`：查询调用链下游（列出目标符号内部调用了哪些方法/函数）。\n仅在已绑定项目的会话且对应语言 LSP 已就绪时可用；若未安装会明确提示。",
                "input_schema": {
                    "type": "object",
                    "properties": {
                        "operation": {
                            "type": "string",
                            "enum": ["diagnostics", "hover", "incoming_calls", "outgoing_calls"],
                            "description": "操作类型：diagnostics（编译诊断）、hover（悬停类型与文档）、incoming_calls（上游调用方）或 outgoing_calls（下游被调方）"
                        },
                        "path": {
                            "type": "string",
                            "description": "目标源码文件路径（相对工作区或绝对路径）"
                        },
                        "line": {
                            "type": "integer",
                            "description": "hover / incoming_calls / outgoing_calls 必填：目标符号所在行号（1-based）"
                        },
                        "symbol": {
                            "type": "string",
                            "description": "hover / incoming_calls / outgoing_calls 可选：目标符号名，用于精确定位该行的列偏移"
                        },
                        "limit": {
                            "type": "integer",
                            "description": "仅 incoming_calls / outgoing_calls 可选：最大返回条数（默认 30，上限 100）"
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

/// 公共坐标解析：将 1-based `line` 与可选 `symbol` 换算为 LSP 所需的 0-based `(line_0, utf16_col_0)`。
async fn resolve_position_args(
    file_path: &Path,
    input: &serde_json::Value,
    op_name: &str,
) -> Result<(u64, u32, u32), String> {
    let line_1 = input["line"].as_u64().unwrap_or(0);
    if line_1 == 0 {
        return Err(format!(
            "LspInspect({op_name}) 错误: line 必须是 >= 1 的整数行号。"
        ));
    }
    let content = tokio::fs::read_to_string(file_path)
        .await
        .map_err(|e| format!("LspInspect({op_name}) 读取文件失败: {e}"))?;
    let target_line = content.lines().nth((line_1 - 1) as usize).unwrap_or("");
    let symbol = input["symbol"].as_str().unwrap_or("").trim();
    let col_0 = if !symbol.is_empty() {
        find_symbol_utf16_col(target_line, symbol).unwrap_or(0)
    } else {
        let first_non_ws = target_line.find(|c: char| !c.is_whitespace()).unwrap_or(0);
        crate::core::lsp::uri::utf16_col_for_byte_offset(target_line, first_non_ws)
    };
    Ok((line_1, (line_1 - 1) as u32, col_0))
}

fn format_display_path(ws: &Path, path: &Path) -> String {
    path.strip_prefix(ws)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn read_line_preview(path: &Path, line_1: u32) -> Option<String> {
    let content = std::fs::read_to_string(path).ok()?;
    let line = content.lines().nth(line_1.saturating_sub(1) as usize)?;
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut preview = String::new();
    for (idx, ch) in trimmed.chars().enumerate() {
        if idx >= 120 {
            preview.push('…');
            break;
        }
        preview.push(ch);
    }
    Some(preview)
}

fn format_call_hierarchy_output(
    server_name: &str,
    ws: &Path,
    direction_label: &str,
    target_name: &str,
    entries: &[LspCallHierarchyEntry],
    limit: usize,
) -> String {
    if entries.is_empty() {
        return format!(
            "[LSP · {}] 未找到「{}」的{}记录。",
            server_name, target_name, direction_label
        );
    }
    let shown = entries.len().min(limit);
    let mut out = format!(
        "[LSP · {}] 「{}」的{}共 {} 项（展示前 {} 项）:\n",
        server_name,
        target_name,
        direction_label,
        entries.len(),
        shown
    );
    for item in entries.iter().take(limit) {
        let rel = format_display_path(ws, &item.path);
        let detail = item
            .detail
            .as_deref()
            .map(|d| format!(" ({d})"))
            .unwrap_or_default();
        let call_sites = if item.call_lines.is_empty() {
            String::new()
        } else {
            let lines: Vec<String> = item.call_lines.iter().map(|l| format!("L{l}")).collect();
            format!(" · 调用点: {}", lines.join(", "))
        };
        let preview_line = item.call_lines.first().copied().unwrap_or(item.line);
        let preview = read_line_preview(&item.path, preview_line)
            .map(|p| format!("\n    {}", p))
            .unwrap_or_default();
        out.push_str(&format!(
            "- [{}] {}{} — {}:{}{}{}\n",
            item.kind, item.name, detail, rel, item.line, call_sites, preview
        ));
    }
    if entries.len() > limit {
        out.push_str(&format!(
            "… 已截断，另有 {} 项未展示（可增大 limit 参数，上限 {}）。\n",
            entries.len() - limit,
            CALL_HIERARCHY_MAX_LIMIT
        ));
    }
    out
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
            let (line_1, line_0, col_0) = match resolve_position_args(file_path, input, "hover").await
            {
                Ok(pos) => pos,
                Err(msg) => return framework::ToolCallResult::error(msg),
            };
            match client.hover(file_path, line_0, col_0).await {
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
        "incoming_calls" | "outgoing_calls" => {
            let (line_1, line_0, col_0) =
                match resolve_position_args(file_path, input, operation).await {
                    Ok(pos) => pos,
                    Err(msg) => return framework::ToolCallResult::error(msg),
                };
            let limit = input["limit"]
                .as_u64()
                .map(|v| (v as usize).clamp(1, CALL_HIERARCHY_MAX_LIMIT))
                .unwrap_or(CALL_HIERARCHY_DEFAULT_LIMIT);
            let is_incoming = operation == "incoming_calls";
            let direction_label = if is_incoming {
                "上游调用方（incoming）"
            } else {
                "下游被调方（outgoing）"
            };
            let query_res = if is_incoming {
                client.incoming_calls(file_path, line_0, col_0).await
            } else {
                client.outgoing_calls(file_path, line_0, col_0).await
            };
            match query_res {
                Ok(Some((target_name, entries))) => framework::ToolCallResult::ok(
                    format_call_hierarchy_output(
                        &client.server_name,
                        &ws,
                        direction_label,
                        &target_name,
                        &entries,
                        limit,
                    ),
                ),
                Ok(None) => {
                    let warming_hint = if client.is_indexing() {
                        "（当前语言服务器仍在后台建索引，稍后重试或先用 SymbolSearch 查引用）"
                    } else {
                        "（请确认该行/符号指向函数、方法或构造函数定义）"
                    };
                    framework::ToolCallResult::ok(format!(
                        "[LSP · {}] {}:{} 处未解析到可分析的调用链符号{}",
                        client.server_name,
                        format_display_path(&ws, file_path),
                        line_1,
                        warming_hint
                    ))
                }
                Err(LspTransportError::RpcError { code: -32601, .. }) => {
                    framework::ToolCallResult::ok(format!(
                        "[LSP · {}] 当前语言服务器暂不支持 CallHierarchy 调用链协议，可改用 SymbolSearch(operation=\"references\") 排查引用。",
                        client.server_name
                    ))
                }
                Err(err) => framework::ToolCallResult::error(format!(
                    "LspInspect({operation}) 失败: {err}"
                )),
            }
        }
        _ => framework::ToolCallResult::error(
            "LspInspect 错误: operation 必须是 diagnostics、hover、incoming_calls 或 outgoing_calls。"
                .to_string(),
        ),
    }
}
