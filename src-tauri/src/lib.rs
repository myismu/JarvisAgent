//! # lib.rs — Tauri 应用后端入口与初始化模块
//!
//! ## 三层架构
//! - `infra`: 基础设施层 — 数据模型、LLM 客户端、数据库、配置
//! - `core`: 业务层 — Agent 主循环、调度、会话、回滚、工具
//! - `command`: 命令层 — Tauri invoke handler 胶水

pub mod command;
pub mod core;
pub mod infra;
#[cfg(test)]
mod ts_bindings;

use crate::core::github::{CloneTaskManager, CloneTaskManagerState};
use crate::core::lsp::{LspManager, LspManagerState};
use crate::core::mcp::{McpManager, McpManagerState};
use crate::core::orchestration::subagents::SubAgentMonitorState;
use crate::core::rollback::session_manager::SnapshotManagerRegistry;
use crate::core::runtime::{SessionManager, SnapshotRegistry, WorkspaceState};
use crate::infra::background::{BackgroundState, CompactingState};
use crate::infra::config::config::{load_config, ConfigState};
use crate::infra::llm::balance::BalanceCacheState;
use tauri::Manager;

use std::path::PathBuf;
use std::sync::OnceLock;
use tokio::sync::Mutex;

static AGENT_HOME_DIR: OnceLock<PathBuf> = OnceLock::new();

pub fn get_agent_home() -> &'static PathBuf {
    AGENT_HOME_DIR
        .get()
        .expect("AGENT_HOME_DIR not initialized")
}

/// 非 panic 版：`AGENT_HOME_DIR` 尚未初始化（单测 / 启动极早期）时返回 None。
///
/// 供提示词磁盘覆盖解析等"可选增强"使用——这类场景在数据目录未就绪时
/// 应回落内置默认，而不是像核心路径那样直接 panic。
pub fn try_agent_home() -> Option<&'static PathBuf> {
    AGENT_HOME_DIR.get()
}

/// 解析数据根目录。规则按"运行形态"分档，避免开发版与安装版共用同一份数据：
///
/// 1. `JARVIS_DATA_DIR` 环境变量：测试 / CI / 用隔离数据验证安装包时的最高优先级；
/// 2. 开发构建（debug）：沿用仓库内 `data/`（cwd 探测），保持开发体验，数据可随手删；
/// 3. 便携模式（release + exe 同目录存在 `portable.flag`）：数据放 exe 旁 `data/`，拷走即迁移；
/// 4. 正式安装版（release 默认）：平台标准用户目录（Windows 为 `%LOCALAPPDATA%\com.jarvis.agent`），
///    与安装目录分离——更新与卸载只动程序，用户数据不受影响。
fn detect_data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("JARVIS_DATA_DIR") {
        return PathBuf::from(dir);
    }

    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(PathBuf::from));

    #[cfg(debug_assertions)]
    {
        if cwd.join("src-tauri").join("Cargo.toml").exists() {
            return cwd.join("data");
        }
        if cwd.join("Cargo.toml").exists() && cwd.join("src").join("lib.rs").exists() {
            return cwd
                .parent()
                .map(|p| p.join("data"))
                .unwrap_or_else(|| cwd.join("data"));
        }
        exe_dir
            .map(|d| d.join("data"))
            .unwrap_or_else(|| cwd.join("data"))
    }

    #[cfg(not(debug_assertions))]
    {
        if let Some(ref exe_dir) = exe_dir {
            if exe_dir.join("portable.flag").exists() {
                return exe_dir.join("data");
            }
        }
        if let Some(base) = platform_data_dir() {
            return base.join("com.jarvis.agent");
        }
        exe_dir
            .map(|d| d.join("data"))
            .unwrap_or_else(|| cwd.join("data"))
    }
}

/// 平台标准的数据根（不含应用标识）。Windows 取 `%LOCALAPPDATA%`，其他平台取 XDG data 目录。
#[cfg(not(debug_assertions))]
fn platform_data_dir() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        if let Some(dir) = std::env::var_os("LOCALAPPDATA") {
            return Some(PathBuf::from(dir));
        }
        std::env::var_os("USERPROFILE")
            .map(|profile| PathBuf::from(profile).join("AppData").join("Local"))
    }
    #[cfg(not(target_os = "windows"))]
    {
        std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local").join("share"))
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let data_dir = detect_data_dir();
    let _ = std::fs::create_dir_all(&data_dir);
    let _ = AGENT_HOME_DIR.set(data_dir.clone());
    println!(
        "[System] Agent data directory locked to: {}",
        data_dir.display()
    );

    infra::config::data_paths::ensure_base_layout();
    // 日志维护：分片由各 logger 写入时处理，这里在后台线程做归档（gzip）+ 保留期清理，不阻塞启动
    if let Err(err) = infra::log_maintenance::spawn_maintenance_loop() {
        eprintln!("[日志维护] 后台线程启动失败: {}", err);
    }
    if let Err(err) = infra::db::init() {
        panic!("初始化 SQLite 数据库失败: {}", err);
    }
    let workspace_file = infra::config::data_paths::workspace_file_path();
    if let Ok(path) = std::fs::read_to_string(workspace_file) {
        let path = path.trim();
        if std::path::Path::new(path).exists() {
            let _ = std::env::set_current_dir(path);
            println!("[System] Restored working directory to: {}", path);
        }
    }

    // Shell 方言必须在任何工具 schema 生成之前定下来：工具描述、只读判定、
    // 提示词注入都以它为唯一口径。这里读配置并写入进程级 OnceLock。
    infra::shell_dialect::init(&infra::config::app_config::get_shell_settings());
    // 启动期自检 Windows 重定向信任策略（RedirectionGuard）：若进程意外由旧版 MSI 安装器或
    // 受限启动器拉起，立即记入启动告警并供后续命令失败时附带根因提示。
    infra::process_mitigation::check_and_log_startup_mitigations();

    let startup_session_id = core::session::get_last_active_session_id()
        .filter(|id| core::session::get_session_meta(id).is_ok());
    if let Some(id) = startup_session_id {
        println!("[System] 启动应用，恢复会话: {}", id);
    } else {
        println!("[System] 启动应用，暂无可恢复会话");
    }

    let mcp_manager = McpManager::new_arc();
    let mcp_manager_setup = mcp_manager.clone();
    let lsp_manager = LspManager::new_arc();
    let clone_manager = CloneTaskManager::new_arc();

    tauri::Builder::default()
        .manage(SessionManager::new())
        .manage(BackgroundState::default())
        .manage(CompactingState::default())
        .manage(SubAgentMonitorState::default())
        .manage(ConfigState(std::sync::Arc::new(Mutex::new(load_config()))))
        .manage(BalanceCacheState::default())
        .manage(WorkspaceState(Mutex::new(None)))
        .manage(SnapshotRegistry(tokio::sync::RwLock::new(
            SnapshotManagerRegistry::new(),
        )))
        .manage(McpManagerState(mcp_manager))
        .manage(LspManagerState(lsp_manager))
        .manage(CloneTaskManagerState(clone_manager))
        .setup(move |app| {
            let handle = app.handle().clone();
            let mgr = mcp_manager_setup.clone();
            tauri::async_runtime::spawn(async move {
                mgr.initialize(handle).await;
            });

            // 后台清理已彻底删除会话遗留的孤儿图片草稿及超期未发送的 __new__ 草稿（不阻塞启动）
            tauri::async_runtime::spawn(async move {
                if let Ok(cleaned) = tokio::task::spawn_blocking(
                    core::session::draft_media::cleanup_orphan_draft_media,
                )
                .await
                {
                    if cleaned > 0 {
                        println!("[System] 已清理孤儿/过期媒体草稿缓存 {} 个", cleaned);
                    }
                }
            });

            // 后台定期回收空闲会话上下文与快照管理器缓存，防止长时运行内存累积
            let handle_for_gc = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let mut ticker = tokio::time::interval(std::time::Duration::from_secs(10 * 60));
                ticker.tick().await;
                loop {
                    ticker.tick().await;
                    if let Some(session_mgr) = handle_for_gc.try_state::<SessionManager>() {
                        let evicted = session_mgr.evict_default_idle_sessions().await;
                        if evicted > 0 {
                            println!("[System] 空闲会话缓存已回收 {} 个", evicted);
                        }
                    }
                    if let Some(snap_reg) = handle_for_gc.try_state::<SnapshotRegistry>() {
                        let evicted = snap_reg.0.read().await.evict_default_idle().await;
                        if evicted > 0 {
                            println!("[System] 空闲快照管理器缓存已回收 {} 个", evicted);
                        }
                    }
                    if let Some(lsp_mgr) = handle_for_gc.try_state::<LspManagerState>() {
                        let evicted = lsp_mgr.0.evict_idle().await;
                        if evicted > 0 {
                            println!("[System] 空闲 LSP 语言服务已回收 {} 个", evicted);
                        }
                    }
                }
            });
            Ok(())
        })
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_window_state::Builder::new().build())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        // 只读自定义协议：让前端 <img> 直接按附件名从 SQLite session_attachments 渲染图片
        .register_uri_scheme_protocol("jarvis-attachment", |_ctx, req| {
            let raw_path = req.uri().path().trim_start_matches('/');
            let valid = core::session::resource_repository::is_safe_attachment_name(raw_path);
            if valid {
                if let Ok(Some((mime, bytes))) =
                    core::session::resource_repository::load_attachment(raw_path)
                {
                    return tauri::http::Response::builder()
                        .status(200)
                        .header("Content-Type", mime)
                        .header("Access-Control-Allow-Origin", "*")
                        .header("Cache-Control", "public, max-age=31536000, immutable")
                        .body(bytes)
                        .unwrap();
                }
            }
            tauri::http::Response::builder()
                .status(404)
                .header("Content-Type", "text/plain; charset=utf-8")
                .body(b"attachment not found".to_vec())
                .unwrap()
        })
        .invoke_handler(tauri::generate_handler![
            core::agent::ask_jarvis,
            core::agent::resume_jarvis,
            command::prompt::list_prompts,
            command::prompt::get_prompt_detail,
            command::prompt::save_prompt,
            command::prompt::reset_prompt,
            command::prompt::get_assembled_system_prompt,
            command::permission::cancel_jarvis,
            command::permission::resolve_permission,
            command::permission::get_permission_state,
            command::permission::get_session_permission_settings,
            command::permission::set_session_approval_mode,
            command::permission::set_agent_read_only,
            command::permission::revoke_session_allowance,
            command::permission::clear_session_allowances,
            command::session::recall_last_message,
            command::session::recall_message,
            command::session::get_active_session_id,
            command::session::clear_active_session_id,
            command::session::set_session_work_mode,
            command::session::get_session_work_mode,
            command::session::list_sessions,
            command::session::create_session,
            command::project::open_project,
            command::project::list_projects,
            command::project::archive_project,
            command::session::restore_sessions,
            command::session::purge_sessions,
            command::session::count_deleted_sessions,
            command::project::rename_project,
            command::session::switch_session,
            command::session::delete_session,
            command::session::list_deleted_sessions,
            command::session::restore_session,
            command::session::purge_session,
            command::session::set_session_pinned,
            command::session::load_draft_media,
            command::session::save_draft_media_item,
            command::session::delete_draft_media_item,
            command::session::clear_draft_media,
            command::session::rename_session,
            command::session::update_session_profile,
            command::session::get_session_meta,
            command::session::get_session_usage_breakdown,
            command::session::get_session_usage,
            command::session::get_session_context_snapshot,
            command::project::get_workspace_dir,
            command::session::list_agent_runs,
            command::session::list_agent_run_events,
            command::session::prepare_resume_agent_run,
            command::session::recover_interrupted_session_messages,
            command::background::get_background_tasks,
            command::background::dismiss_background_task,
            command::background::kill_background_task,
            command::background::clear_session_background_tasks,
            command::background::get_subagent_runs,
            command::background::list_subagents,
            command::background::list_subagent_trace_runs,
            command::background::list_subagent_trace_events,
            command::background::cancel_subagent_run,
            command::background::get_session_todos,
            command::background::dismiss_todo_group,
            command::session::compact_conversation,
            command::session::is_session_compacting,
            command::session::get_session_thinking,
            command::session::get_pending_thinking_enabled,
            command::session::set_session_thinking_enabled,
            command::session::get_session_context_window,
            command::session::set_session_context_window,
            command::session::get_session_thinking_effort,
            command::session::set_session_thinking_effort,
            command::git::git_init_repo,
            command::git::git_repo_summary,
            command::git::git_get_identity,
            command::git::git_set_identity,
            command::git::git_status,
            command::git::git_working_diff,
            command::git::git_refs,
            command::git::git_log,
            command::git::git_commit_detail,
            command::git::git_commit_file_diff,
            command::git::git_stage_files,
            command::git::git_unstage_files,
            command::git::git_stage_all,
            command::git::git_unstage_all,
            command::git::git_discard_file,
            command::git::git_commit,
            command::git::git_generate_commit_message,
            command::git::git_checkout_branch,
            command::git::git_create_branch,
            command::git::git_rename_initial_branch,
            command::git::git_rename_branch,
            command::git::git_delete_branch,
            command::git::git_merge_branch,
            command::git::git_abort_merge,
            command::git::git_stash_list,
            command::git::git_stash_detail,
            command::git::git_stash_file_diff,
            command::git::git_stash_push,
            command::git::git_stash_apply,
            command::git::git_stash_drop,
            command::git::git_create_tag,
            command::git::git_push_tag,
            command::git::git_delete_tag,
            command::git::git_push,
            command::git::git_pull,
            command::git::git_fetch,
            command::git::git_inspect_release_prep,
            command::git::git_execute_release,
            command::github::github_get_auth_state,
            command::github::github_set_client_id,
            command::github::github_start_device_login,
            command::github::github_cancel_device_login,
            command::github::github_refresh_profile,
            command::github::github_logout,
            command::github::github_publish_repo,
            command::github::github_list_repos,
            command::github::github_start_clone,
            command::github::github_cancel_clone,
            command::github::github_list_clone_tasks,
            command::github::github_dismiss_clone_task,
            command::github::github_clear_finished_clone_tasks,
            command::github::github_open_url,
            command::github::github_parse_repo_from_dir,
            command::github::github_generate_pr_draft,
            command::github::github_create_pr,
            command::github::github_list_prs,
            command::github::github_get_pr_detail,
            command::github::github_ai_review_pr,
            command::github::github_submit_pr_review,
            command::github::github_list_issues,
            command::github::github_get_issue_detail,
            command::github::github_list_repo_labels,
            command::github::github_generate_issue_draft,
            command::github::github_create_issue,
            command::github::github_list_workflow_runs,
            command::github::github_list_workflow_jobs,
            command::github::github_cancel_workflow_run,
            command::github::github_get_failed_job_logs,
            command::github::github_get_job_logs,
            command::github::github_generate_release_notes,
            command::github::github_create_release,
            command::config::get_config,
            command::config::save_config_cmd,
            command::config::get_image_compress_config,
            command::config::get_profile_balance,
            command::config::query_draft_balance,
            command::history::get_session_messages,
            command::history::get_session_messages_paged,
            command::checkpoint::list_checkpoints,
            command::checkpoint::get_checkpoint_tree,
            command::checkpoint::rollback_to_checkpoint,
            command::checkpoint::rollback_to_checkpoint_with_recall,
            command::checkpoint::preview_rollback_to_checkpoint_with_recall,
            command::checkpoint::create_branch,
            command::checkpoint::switch_branch,
            command::checkpoint::list_branches,
            command::checkpoint::delete_branch,
            command::checkpoint::get_active_branch,
            command::checkpoint::commit_checkpoint,
            command::checkpoint::clear_pending_operations,
            command::snapshot::snapshot_create,
            command::snapshot::snapshot_get_tree_view,
            command::snapshot::snapshot_get_summaries,
            command::snapshot::snapshot_get_detail,
            command::snapshot::snapshot_create_branch,
            command::snapshot::snapshot_switch_branch,
            command::snapshot::snapshot_delete_branch,
            command::snapshot::snapshot_rollback,
            command::snapshot::snapshot_checkout,
            command::snapshot::snapshot_list,
            command::snapshot::snapshot_list_branches,
            command::snapshot::snapshot_get_current,
            command::app_config::clear_custom_window_states,
            command::app_config::get_custom_window_state,
            command::app_config::list_custom_window_states,
            command::app_config::save_custom_window_state,
            command::app_config::get_ui_preferences,
            command::app_config::save_ui_preferences,
            command::app_config::get_skill_activations,
            command::app_config::set_skill_active,
            command::system::get_app_memory_metrics,
            command::system::reclaim_idle_memory,
            command::sandbox::sandbox_create,
            command::sandbox::sandbox_get,
            command::sandbox::sandbox_list,
            command::sandbox::sandbox_complete,
            command::sandbox::sandbox_abandon,
            command::sandbox::sandbox_publish,
            command::sandbox::sandbox_compare,
            command::merge::merge_preview,
            command::merge::merge_execute,
            command::merge::merge_get_conflicts,
            infra::llm::registry::get_model_capabilities,
            infra::llm::registry::list_model_registry,
            infra::llm::registry::list_provider_presets,
            command::skill::list_skills,
            command::skill::get_skill_detail,
            command::tool::list_tools,
            command::tool::set_tool_active,
            command::shell::get_shell_settings,
            command::shell::save_shell_settings,
            command::permission::resolve_user_question,
            command::permission::get_pending_user_questions,
            command::mcp::mcp_list_servers,
            command::mcp::mcp_save_server,
            command::mcp::mcp_delete_server,
            command::mcp::mcp_import_json,
            command::mcp::mcp_set_server_enabled,
            command::mcp::mcp_set_server_trusted,
            command::mcp::mcp_restart_server,
            command::mcp::mcp_stop_server,
            command::mcp::mcp_test_config,
            command::mcp::mcp_list_tools,
            command::mcp::mcp_set_tool_enabled,
            command::mcp::mcp_list_resources,
            command::mcp::mcp_read_resource,
            command::mcp::mcp_list_prompts,
            command::mcp::mcp_get_prompt,
            command::mcp::mcp_get_server_logs,
            command::lsp::get_lsp_status,
            command::lsp::save_lsp_settings,
            command::lsp::install_lsp_server,
            command::lsp::uninstall_lsp_server,
            command::lsp::restart_lsp_servers,
            command::lsp::start_lsp_server,
            command::lsp::stop_lsp_server,
            command::lsp::validate_lsp_path,
        ])
        .build(tauri::generate_context!())
        .expect("构建失败")
        .run(|handle, event| {
            if let tauri::RunEvent::ExitRequested { .. } = &event {
                if let Some(bg) = handle.try_state::<crate::infra::background::BackgroundState>() {
                    // 用 blocking_lock 确保即使有其他任务持有锁也能等待获取后清理
                    // blocking_lock 不返回 Result，始终能获取锁（可能阻塞等待）
                    let mut guard = bg.0.blocking_lock();
                    guard.kill_all_process_tree();
                    println!("[System] 已清理所有后台任务进程");
                }
                if let Some(mcp) = handle.try_state::<McpManagerState>() {
                    tauri::async_runtime::block_on(mcp.0.shutdown_all());
                    println!("[System] 已清理所有 MCP 服务进程");
                }
                if let Some(lsp) = handle.try_state::<LspManagerState>() {
                    let count = tauri::async_runtime::block_on(lsp.0.shutdown_all());
                    if count > 0 {
                        println!("[System] 已清理 {} 个 LSP 语言服务进程", count);
                    }
                }
                if let Some(clone_mgr) = handle.try_state::<CloneTaskManagerState>() {
                    clone_mgr.0.cancel_all_on_exit();
                }
                // 退出收尾：内存态会话落库 + 活跃 run 标记 Interrupted + 排空异步调试日志队列。
                // 事件驱动检查点没有"进程退出"这一落库时机，此前直接关窗
                // 会导致进度无痕丢失、run 永久停留 Running（三连 user 悬尾的根源之一）。
                crate::core::session::lifecycle::finalize_active_runs_on_exit(handle);
                crate::infra::debug_logger::debug_logger().flush();
            }
        });
}

#[cfg(test)]
mod architecture_guards {
    //! 三层架构单向依赖守卫（`infra -> core -> command`）：
    //! 防止后续迭代重新引入下层反向依赖上层的循环耦合。

    use std::path::{Path, PathBuf};

    fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
        let entries = std::fs::read_dir(dir)
            .unwrap_or_else(|e| panic!("读取目录 {} 失败: {}", dir.display(), e));
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect_rs_files(&path, out);
            } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
                out.push(path);
            }
        }
    }

    fn find_forbidden_refs(root: &Path, forbidden: &[&str]) -> Vec<String> {
        let mut files = Vec::new();
        collect_rs_files(root, &mut files);
        let mut violations = Vec::new();

        for file in files {
            let content = std::fs::read_to_string(&file)
                .unwrap_or_else(|e| panic!("读取 {} 失败: {}", file.display(), e));
            for (idx, line) in content.lines().enumerate() {
                // 去掉单行注释（含 //! 与 ///），仅检查真实代码引用
                let code = line.split("//").next().unwrap_or("");
                for pattern in forbidden {
                    if code.contains(pattern) {
                        violations.push(format!(
                            "{}:{}: 禁止引用 `{}` -> {}",
                            file.display(),
                            idx + 1,
                            pattern,
                            line.trim()
                        ));
                    }
                }
            }
        }
        violations
    }

    #[test]
    fn infra_layer_never_depends_on_core_or_command() {
        let infra_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("src")
            .join("infra");
        let violations = find_forbidden_refs(&infra_dir, &["crate::core", "crate::command"]);
        assert!(
            violations.is_empty(),
            "检测到 infra 层反向依赖 core/command（违反三层单向边界）：\n{}",
            violations.join("\n")
        );
    }

    #[test]
    fn core_layer_never_depends_on_command() {
        let core_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("src")
            .join("core");
        let violations = find_forbidden_refs(&core_dir, &["crate::command"]);
        assert!(
            violations.is_empty(),
            "检测到 core 层反向依赖 command（违反三层单向边界）：\n{}",
            violations.join("\n")
        );
    }

    #[test]
    fn command_layer_never_returns_raw_string_error() {
        let cmd_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("src")
            .join("command");
        let mut files = Vec::new();
        collect_rs_files(&cmd_dir, &mut files);
        let mut violations = Vec::new();

        for file in files {
            let content = std::fs::read_to_string(&file)
                .unwrap_or_else(|e| panic!("读取 {} 失败: {}", file.display(), e));
            let lines: Vec<&str> = content.lines().collect();
            let mut in_tauri_command_sig = false;
            let mut sig_start_line = 0usize;
            let mut sig_buf = String::new();
            for (idx, line) in lines.iter().enumerate() {
                let code = line.split("//").next().unwrap_or("").trim();
                if code.starts_with("#[tauri::command") {
                    in_tauri_command_sig = true;
                    sig_start_line = idx + 1;
                    sig_buf.clear();
                    continue;
                }
                if in_tauri_command_sig {
                    if !code.is_empty() {
                        if !sig_buf.is_empty() {
                            sig_buf.push(' ');
                        }
                        sig_buf.push_str(code);
                    }
                    if code.contains('{') {
                        let compact = sig_buf.replace(" ", "");
                        if let Some(after_arrow) = compact.split("->").nth(1) {
                            let ret = after_arrow
                                .split('{')
                                .next()
                                .unwrap_or("")
                                .split("where")
                                .next()
                                .unwrap_or("");
                            if ret.starts_with("Result<")
                                && (ret.ends_with(",String>")
                                    || ret.ends_with(",String,>")
                                    || ret.ends_with(",std::string::String>")
                                    || ret.ends_with(",std::string::String,>"))
                            {
                                violations.push(format!(
                                    "{}:{}: Tauri 命令必须返回 Result<_, CommandError>，禁止裸 String 错误 -> {}",
                                    file.display(),
                                    sig_start_line,
                                    sig_buf
                                ));
                            }
                        }
                        in_tauri_command_sig = false;
                        sig_buf.clear();
                    }
                }
            }
        }
        assert!(
            violations.is_empty(),
            "检测到 command 层仍有未迁移到 CommandError 的裸 String 错误命令：\n{}",
            violations.join("\n")
        );
    }
}
