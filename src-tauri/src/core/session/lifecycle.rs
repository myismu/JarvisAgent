//! # lifecycle.rs — 会话生命周期编排、撤回、中断恢复与压缩领域服务
//!
//! 集中承载跨命令与 Agent 管线复用的会话级核心编排：
//! - 中断恢复唯一闸门 `ensure_session_recovered()`（原子抢占 + 先落库后盖章）
//! - 进程退出收尾 `finalize_active_runs_on_exit()`
//! - 会话归档与当前会话切走 `switch_away_and_delete_session()` / `switch_away()`
//! - 激活模型选择与当前会话对齐 `align_active_model_selection_to_session()`
//! - 已持执行槽的消息撤回 `recall_message_locked()`
//! - 会话上下文压缩 `compact_session_memory()`
//!
//! ## Key Exports
//! - `ensure_session_recovered()`: 崩溃/中断残留恢复的唯一闸门
//! - `finalize_active_runs_on_exit()`: 应用退出时同步落库并收口活跃 run
//! - `align_active_model_selection_to_session()`: 切会话时将激活模型预设、思考强度、最大上下文对齐到目标会话
//! - `sync_active_profile_id()` / `sync_active_thinking_effort()` / `sync_active_context_window()`: 单项修改时同步落盘激活三元组
//! - `switch_away_and_delete_session()` / `switch_away()`: 归档与切走当前会话
//! - `is_real_user_message()` / `recall_message_locked()`: 真实用户消息判定与持锁撤回
//! - `compact_session_memory()`: 执行单级 LLM 摘要压缩并同步落库
//!
//! ## Dependencies
//! - Internal: `crate::core::session`, `crate::core::orchestration::{agent_run_repository, agent_runs}`, `crate::core::runtime`
//! - External: `tauri`

use crate::core::orchestration::{agent_run_repository, agent_runs};
use crate::core::runtime::{SessionCleanupResult, SessionContext, SessionManager};
use crate::core::session;
use crate::infra::llm::api_client;
use crate::infra::types::models::{
    Content, ContentBlock, InterruptKind, Message, MessageSource, SessionMemory,
};
use tauri::{Emitter, Manager};

/// 将变更后的 `AppConfig` 快照原子落盘并通知前端刷新。
fn persist_and_emit_active_config(
    app: &tauri::AppHandle,
    snapshot: &crate::infra::config::config::AppConfig,
    reason: &str,
) {
    if let Err(e) = crate::infra::config::config::save_config(snapshot) {
        println!("[配置] {}落库失败: {}", reason, e);
        return;
    }
    println!(
        "[配置] {}: profile={}, main_model={}, effort={:?}, context_window={:?}",
        reason,
        snapshot.active_profile_id,
        snapshot.active_config().main_model,
        snapshot.active_thinking_effort,
        snapshot.active_context_window
    );
    // 通知前端刷新（输入栏据此重读模型名、能力与沿用的三项配置）
    let _ = app.emit("config-updated", ());
}

/// 把"当前会话"的模型选择三元组（模型预设 / 思考强度 / 最大上下文）同步到 `AppConfig` 并落库。
///
/// **为什么必须有这个函数**：
/// 1. 模型预设、思考强度、最大上下文是会话级状态（存于 `sessions` 表），但主对话管线及辅助
///    AI 功能每次读取的是 `AppConfig`；
/// 2. 取消“全局默认预设”开关后，新建对话需要直接沿用“刚刚所在的上一个对话”的这三项设置，
///    因此每次切到某个会话时，都需要把它的三元组同步到 `AppConfig` 作为最新激活态。
///
/// 若目标会话未记录 `profile_id`（历史老会话）或其预设已被删除，则保持当前有效的
/// `active_profile_id` 不变，不再强行拉回某个固定预设。
pub async fn align_active_model_selection_to_session(
    app: &tauri::AppHandle,
    config_state: &tauri::State<'_, crate::infra::config::config::ConfigState>,
    profile_id: Option<&str>,
    thinking_effort: Option<String>,
    context_window: Option<u32>,
) {
    let target_effort = crate::infra::config::config::normalize_thinking_effort(thinking_effort);
    let target_window = crate::infra::config::config::normalize_context_window(context_window);

    let snapshot = {
        let mut current = config_state.0.lock().await;
        // 仅当目标会话显式绑定了仍然存在的预设时才切换 active_profile_id；否则保留现有有效预设
        let target_profile = profile_id
            .filter(|pid| current.profiles.iter().any(|p| p.id == *pid))
            .map(str::to_string)
            .unwrap_or_else(|| current.active_profile_id.clone());

        let unchanged = current.active_profile_id == target_profile
            && current.active_thinking_effort == target_effort
            && current.active_context_window == target_window;
        if unchanged {
            return;
        }

        current.active_profile_id = target_profile;
        current.active_thinking_effort = target_effort;
        current.active_context_window = target_window;
        current.normalize_active_selection();
        current.clone()
    };

    persist_and_emit_active_config(app, &snapshot, "已对齐会话模型配置");
}

/// 同步当前激活的模型预设 ID（在当前活跃会话切换预设时调用）。
pub async fn sync_active_profile_id(
    app: &tauri::AppHandle,
    config_state: &tauri::State<'_, crate::infra::config::config::ConfigState>,
    profile_id: &str,
) {
    let snapshot = {
        let mut current = config_state.0.lock().await;
        if current.active_profile_id == profile_id
            || !current.profiles.iter().any(|p| p.id == profile_id)
        {
            return;
        }
        current.active_profile_id = profile_id.to_string();
        current.normalize_active_selection();
        current.clone()
    };

    persist_and_emit_active_config(app, &snapshot, "已同步激活模型预设");
}

/// 同步当前激活的思考强度覆盖（在当前活跃会话调整思考强度时调用）。
pub async fn sync_active_thinking_effort(
    app: &tauri::AppHandle,
    config_state: &tauri::State<'_, crate::infra::config::config::ConfigState>,
    thinking_effort: Option<String>,
) {
    let normalized = crate::infra::config::config::normalize_thinking_effort(thinking_effort);
    let snapshot = {
        let mut current = config_state.0.lock().await;
        if current.active_thinking_effort == normalized {
            return;
        }
        current.active_thinking_effort = normalized;
        current.clone()
    };

    persist_and_emit_active_config(app, &snapshot, "已同步激活思考强度");
}

/// 同步当前激活的最大上下文窗口覆盖（在当前活跃会话调整上下文窗口时调用）。
pub async fn sync_active_context_window(
    app: &tauri::AppHandle,
    config_state: &tauri::State<'_, crate::infra::config::config::ConfigState>,
    context_window: Option<u32>,
) {
    let normalized = crate::infra::config::config::normalize_context_window(context_window);
    let snapshot = {
        let mut current = config_state.0.lock().await;
        if current.active_context_window == normalized {
            return;
        }
        current.active_context_window = normalized;
        current.clone()
    };

    persist_and_emit_active_config(app, &snapshot, "已同步激活最大上下文");
}

/// 归档一个会话，并处理它是不是"当前会话"。
///
/// **这是单条会话归档路径的收口**（用户点归档 / 回滚后会话变空）。项目归档已把名下会话
/// 在同一事务里整体打上标记，不再走本函数，但"切走"那一段完全复用 [`switch_away`]。
pub async fn switch_away_and_delete_session(
    deleted_session_id: &str,
    app: &tauri::AppHandle,
) -> Result<(), String> {
    // 归档一律只打 `deleted_at` 标记，不再按有没有内容分流；
    // 查询失败（会话已不存在 / 已在归档列表）则跳过删除，只完成"切走"。
    if session::get_session_meta(deleted_session_id).is_ok() {
        session::delete_session(deleted_session_id)?;
    }
    if let Some(manager) = app.try_state::<SessionManager>() {
        manager.remove(deleted_session_id).await;
    }

    switch_away(deleted_session_id, app).await
}

/// 归档会话后的"当前会话"处理。
///
/// 口径只看被处理的是不是**当前会话**：
/// - 是当前会话 → 清空会话指针，前端回到新对话欢迎页，并保持当前的模型预设、思考强度与最大上下文不变（沿用刚刚离开的对话配置）；
/// - 不是当前会话 → 当前会话保持不变，只广播事件让前端清理被删会话的缓存。
pub async fn switch_away(deleted_session_id: &str, app: &tauri::AppHandle) -> Result<(), String> {
    let last_active = session::get_last_active_session_id();
    let was_active = last_active.as_deref() == Some(deleted_session_id);
    let next_active_id = if was_active { None } else { last_active };

    if was_active {
        // 指针不留在已归档会话上，否则下次启动会拿一个已删除的 id 去 switch_session
        let _ = session::repository::clear_last_active_session_id();
    }

    let _ = app.emit(
        "active-session-changed",
        SessionCleanupResult {
            deleted_session_id: Some(deleted_session_id.to_string()),
            active_session_id: next_active_id,
        },
    );
    let _ = app.emit("session-updated", ());

    Ok(())
}

/// 这条存储消息是否是"真实用户输入"（不是工具结果 / 后台通知 / 压缩摘要）。
pub fn is_real_user_message(stored: &session::repository::StoredSessionMessage) -> bool {
    if stored.role != "user" || !stored.source.rendered_in_ui() {
        return false;
    }
    if stored.source == MessageSource::Compact {
        return false;
    }
    match &stored.content {
        Message::User { content } => match content {
            Content::Single(text) => !text.trim().is_empty(),
            Content::Multiple(blocks) => blocks.iter().any(|block| match block {
                ContentBlock::Text { text } => !text.trim().is_empty(),
                ContentBlock::Image { .. } => true,
                _ => false,
            }),
        },
        _ => false,
    }
}

/// 持锁消息撤回参数（供 `recall_message_locked` 接收，消除长参数列表）。
pub struct RecallMessageParams<'a> {
    pub session_id: &'a str,
    pub message_id: Option<String>,
    pub user_message_index: Option<usize>,
    pub prune_metadata_cutoff: Option<u64>,
    pub keep_empty_session: bool,
}

/// 消息撤回结果：同时返回被撤回用户消息的纯文本正文与还原后的图片 Data URL 列表。
#[derive(serde::Serialize, Debug, Clone, PartialEq, Eq, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct RecallMessageResult {
    /// 被撤回用户消息的文本正文（纯图片消息时为空字符串）
    pub text: String,
    /// 被撤回用户消息附带的图片列表（格式为 `data:<mime>;base64,...`）
    #[serde(default)]
    pub images: Vec<String>,
}

/// 已持有执行槽时使用的撤回实现。
///
/// 文件回滚与会话截断必须处于同一个执行槽内：否则删完文件后 `recall_message`
/// 才因为"任务仍在运行"失败，会留下工作区已变、历史没变的半截状态。
///
/// `keep_empty_session`：
/// - `false`（普通撤回）：撤回首条用户消息使会话变空时，归档并切离该空会话；
/// - `true`（原地修改首条消息并重发）：保留原会话及其项目绑定/模型预设/工作模式等全部上下文，
///   仅在非手动命名时重置标题为默认态，以便紧接着发送的新首条消息自然刷新标题。
pub async fn recall_message_locked(
    params: RecallMessageParams<'_>,
    ctx: &SessionContext,
    app: &tauri::AppHandle,
) -> Result<RecallMessageResult, String> {
    let RecallMessageParams {
        session_id,
        message_id,
        user_message_index,
        prune_metadata_cutoff,
        keep_empty_session,
    } = params;
    let visible = session::list_visible_session_messages(session_id)?;
    let position = if let Some(message_id) = message_id.filter(|id| !id.trim().is_empty()) {
        visible
            .iter()
            .position(|message| message.message_id == message_id)
            .ok_or_else(|| "撤回消息不存在".to_string())?
    } else if let Some(index) = user_message_index {
        if index >= visible.len() {
            return Err("撤回消息不存在".to_string());
        }
        index
    } else {
        return Err("撤回消息不存在".to_string());
    };

    let stored_target = visible[position].clone();
    if !is_real_user_message(&stored_target) {
        return Err("撤回目标不是用户消息".to_string());
    }
    let (recalled_text, recalled_images) = match &stored_target.content {
        Message::User { content } => (
            message_text_content(content),
            message_image_data_urls(content),
        ),
        _ => return Err("撤回目标不是用户消息".to_string()),
    };
    // 被撤回区间内的所有 message_id：每条都可能触发过 agent_run，逐个清理，
    // 防止崩溃恢复机制把已撤回的内容重新补回（复活）。
    let removed_ids: Vec<String> = visible[position..]
        .iter()
        .map(|message| message.message_id.clone())
        .filter(|id| !id.trim().is_empty())
        .collect();

    let is_empty;
    {
        let mut session = ctx.memory.lock().await;
        // 优先在当前大模型存活上下文（session.message_ids）中按 message_id 定位：
        // - 命中：目标位于未压缩区间（或最近一次压缩之后），直接截断内存前缀即可；
        // - 未命中：目标属于“压缩前”的历史消息（压缩只裁剪大模型上下文，主界面历史仍保留），
        //   此时用目标之前的可见历史 `visible[..position]` 重建内存上下文，
        //   下方的 `delete_session_messages_from_seq` 会一并删掉目标及之后的旧消息与失效压缩摘要。
        if let Some(memory_position) = session
            .message_ids
            .iter()
            .position(|id| id == &stored_target.message_id)
        {
            session.messages.truncate(memory_position);
            session.message_ids.truncate(memory_position);
            session.sources.truncate(memory_position);
            session.interrupt_kinds.truncate(memory_position);
        } else {
            let snapshot_seq = session.snapshot_seq;
            *session = rebuild_memory_from_stored_prefix(&visible[..position], snapshot_seq);
        }
        for message_id in &removed_ids {
            agent_runs::cleanup_by_message_id(message_id);
        }
        let _ = prune_metadata_cutoff;
        is_empty = session.messages.is_empty();
    }

    // 顺序不能反：关联清理的子查询要靠 session_messages 里的 seq 找到 message_id。
    crate::core::rollback::patch_store::delete_checkpoint_user_message_links_from_seq(
        session_id,
        stored_target.seq,
    )?;
    session::delete_session_messages_from_seq(session_id, stored_target.seq)?;

    if is_empty && !keep_empty_session {
        switch_away_and_delete_session(session_id, app).await?;
    } else {
        if is_empty {
            // 原地编辑首条消息保留原会话：若标题非用户手动命名则重置为默认态，
            // 让紧接着发送的新首条消息自然刷新标题并重新触发 LLM 智能命名。
            let _ = session::reset_non_manual_title(session_id);
        }
        {
            let memory = ctx.memory.lock().await.clone();
            session::save_session(session_id, &memory, None);
        }
        // 保存后从 DB 重新加载，确保内存与持久化数据完全一致
        match session::load_session(session_id) {
            Ok(reloaded) => {
                let mut session = ctx.memory.lock().await;
                *session = reloaded;
            }
            Err(e) => {
                eprintln!("[Recall] 撤回后重新加载会话内存失败: {}", e);
            }
        }
        let _ = app.emit("session-updated", ());
        // 撤回会截断消息表：可见条数与最新 seq 同时变化，必须广播
        session::notify_messages_changed(app, session_id, "recall");
    }

    Ok(RecallMessageResult {
        text: recalled_text,
        images: recalled_images,
    })
}

/// 撤回“压缩前”的历史消息时，根据目标之前的持久化可见消息重建大模型上下文内存。
///
/// 仅纳入 `in_llm_context()` 为真的消息（过滤内部填充等不进模型上下文的条目），
/// 保持 `messages / message_ids / sources / interrupt_kinds` 四个平行数组严格对齐。
fn rebuild_memory_from_stored_prefix(
    prefix: &[session::repository::StoredSessionMessage],
    snapshot_seq: u64,
) -> SessionMemory {
    let mut rebuilt = SessionMemory {
        snapshot_seq,
        ..SessionMemory::default()
    };
    for stored in prefix {
        if !stored.source.in_llm_context() {
            continue;
        }
        rebuilt.messages.push(stored.content.clone());
        rebuilt.message_ids.push(stored.message_id.clone());
        rebuilt.sources.push(stored.source);
        rebuilt.interrupt_kinds.push(stored.interrupt_kind.clone());
    }
    rebuilt
}

fn message_text_content(content: &Content) -> String {
    match content {
        Content::Single(s) => s.clone(),
        Content::Multiple(blocks) => blocks
            .iter()
            .filter_map(|b| {
                if let ContentBlock::Text { text } = b {
                    Some(text.as_str())
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
            .join(" "),
    }
}

/// 从用户消息内容中提取全部图片并组装为 `data:<mime>;base64,...` 供前端撤回回填到输入框。
fn message_image_data_urls(content: &Content) -> Vec<String> {
    // 直接传入函数项而非包一层闭包，避免 clippy::redundant_closure
    message_image_data_urls_with_loader(content, session::load_image_data)
}

/// 可注入图片读取器的纯逻辑版本（便于单元测试不依赖全局 SQLite 单例）。
fn message_image_data_urls_with_loader<F>(content: &Content, mut loader: F) -> Vec<String>
where
    F: FnMut(&str) -> Option<String>,
{
    let Content::Multiple(blocks) = content else {
        return Vec::new();
    };
    let mut urls = Vec::new();
    for block in blocks {
        if let ContentBlock::Image { source } = block {
            let raw_b64 = if !source.data.trim().is_empty() {
                source.data.trim().to_string()
            } else if let Some(ref fp) = source.file_path {
                loader(fp).unwrap_or_default()
            } else {
                String::new()
            };
            if raw_b64.is_empty() {
                continue;
            }
            if raw_b64.starts_with("data:") {
                urls.push(raw_b64);
            } else {
                let mime = if source.media_type.trim().is_empty() {
                    "image/png"
                } else {
                    source.media_type.trim()
                };
                urls.push(format!("data:{};base64,{}", mime, raw_b64));
            }
        }
    }
    urls
}

/// 应用退出（ExitRequested）收尾：把内存态会话整仓落库，并把所有仍为
/// Running 的 run 标记为 Interrupted。
pub fn finalize_active_runs_on_exit(handle: &tauri::AppHandle) {
    if let Some(sm) = handle.try_state::<SessionManager>() {
        // 先收集再落库：锁只覆盖 clone 的瞬间即释放，不与 pipeline 的短锁长持竞争
        let snapshots = sm.snapshot_all_memories_blocking();
        for (sid, memory) in &snapshots {
            let _ = session::save_session(sid, memory, None);
        }
    }
    agent_runs::mark_running_interrupted_on_exit();
}

/// 中断恢复**唯一闸门**（门卫）。
///
/// 全系统所有"把中断/崩溃遗留的消息补回会话"的路径（历史命令、全量/分页消息命令、
/// 恢复命令、发消息的前端前置与后端 pre_loop）都必须经过本函数，禁止各自实现恢复链。
///
/// 流程（锁 → 干活 → 先落库后盖章）：
/// 1. **活跃闸门**：本会话存在进程内活跃 run（`ctx.active_run_id`）→ 直接返回；
/// 2. **遗留发现**：`find_interrupted_run`（interrupted / running+STALE / recovering+超时）；
/// 3. **原子抢占（锁）**：`try_claim_run_for_recovery` 单条条件 UPDATE 置为 `recovering`；
/// 4. **重放增量**：从 `agent_run_events` 重建 + `diff_tail`，只补缺的部分；
/// 5. **先落库后盖章**：append 后 `save_session`，成功才 `mark_run_recovered`。
///
/// 返回是否补回了消息（调用方据此刷新界面状态）。
pub fn ensure_session_recovered(
    session_id: &str,
    memory: &mut SessionMemory,
    active_run_id: Option<&str>,
) -> bool {
    session::normalize_message_ids(memory);

    // 闸门 1：会话内有 run 正在跑 → 不做任何恢复
    if active_run_id.is_some() {
        return false;
    }

    // 闸门 2：发现遗留 run（无可恢复属正常路径，绝大多数加载走这里，不打日志）
    let Some(run) = agent_runs::find_interrupted_run(session_id) else {
        return false;
    };

    // 闸门 3：原子抢占。stale_cutoff 同时承担两个职责：
    // running 遗留的 STALE 判定 + recovering 半途而废的接管判定
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64;
    let stale_cutoff = now_ms.saturating_sub(agent_runs::RUN_STALE_MS as i64);
    match agent_run_repository::try_claim_run_for_recovery(&run.run_id, stale_cutoff) {
        Ok(true) => {}
        Ok(false) => return false, // 被其它入口/实例抢走：它们正在恢复，直接退出
        Err(e) => {
            eprintln!("[JARVIS][恢复] 抢占 run {} 失败：{}", run.run_id, e);
            return false;
        }
    }

    // 干活：从 events 重放 + diff 增量（纯计算，状态已由抢占闸门保证独占）
    let current_messages = memory.messages.clone();
    match agent_runs::recover_outcome_for_run(&run, &current_messages) {
        agent_runs::RecoveryOutcome::None => {
            if let Err(e) = agent_runs::mark_run_recovered(&run.run_id) {
                eprintln!(
                    "[JARVIS][恢复] 收口：标记 run {} 为已恢复失败：{}（停留 recovering，待超时接管）",
                    run.run_id, e
                );
            }
            false
        }
        agent_runs::RecoveryOutcome::Content { messages } => {
            println!(
                "[JARVIS][恢复] 抢占 run {} 成功，从 events 重放出 {} 条消息（session {}）",
                run.run_id,
                messages.len(),
                session_id
            );
            for message in messages {
                session::append_message(memory, message, MessageSource::Chat);
            }
            finish_recovery(session_id, memory, &run.run_id)
        }
        agent_runs::RecoveryOutcome::NeedsClosure => {
            println!(
                "[JARVIS][恢复] run {} 无内容可补，补中断占位收口（session {}）",
                run.run_id, session_id
            );
            session::append_message_with_kind(
                memory,
                Message::Assistant {
                    content: Content::Single(String::new()),
                },
                MessageSource::Interrupted,
                Some(InterruptKind::AppClosed.as_str()),
            );
            finish_recovery(session_id, memory, &run.run_id)
        }
    }
}

/// 恢复收尾：**先落库，后盖章；盖章失败必须记录日志**。
fn finish_recovery(session_id: &str, memory: &SessionMemory, run_id: &str) -> bool {
    session::save_session(session_id, memory, None);
    if let Err(e) = agent_runs::mark_run_recovered(run_id) {
        eprintln!(
            "[JARVIS][恢复] 严重：session {} 落库完成，但标记 run {} 为已恢复失败：{}（run 停留 recovering，待超时接管重试）",
            session_id, run_id, e
        );
    }
    true
}

/// 对指定会话执行单级 LLM 摘要压缩并同步落库与广播。
pub async fn compact_session_memory(
    session_id: &str,
    session_manager: &SessionManager,
    app: &tauri::AppHandle,
) -> Result<String, String> {
    let ctx = session_manager.get_or_create(session_id).await;
    let mut memory = ctx.memory.lock().await;
    let keep = crate::infra::types::constants::COMPACT_MIN_MESSAGES;
    if memory.messages.len() <= keep {
        return Ok(format!(
            "消息不足（仅有 {} 条，下限 {} 条），无需压缩。",
            memory.messages.len(),
            keep
        ));
    }
    // 辅助调用统一走带超时的客户端
    let client = api_client::build_utility_client();
    let cfg = {
        let config = crate::infra::config::config::load_config();
        config.active_config().clone()
    };
    session::memory::compact_messages(
        &mut memory,
        &client,
        &cfg.api_key,
        &cfg.base_url,
        &cfg.utility_model,
        cfg.api_format_enum(),
    )
    .await
    .map_err(|e| format!("压缩失败: {}", e))?;

    // 从 DB 中删除刚才被压缩剔除的 Placeholder 填充消息行
    if let Err(e) = session::repository::delete_session_messages_by_source(
        session_id,
        &[MessageSource::Placeholder],
    ) {
        println!("[compact] 清理内部填充消息失败: {}", e);
    }

    let ids: Vec<String> = (0..memory.messages.len())
        .map(|i| format!("compact:{}:{}", i, uuid::Uuid::new_v4().simple()))
        .collect();
    memory.message_ids = ids;
    let cloned = memory.clone();
    drop(memory);
    // 手动压缩清空前缀缓存后，顺手重置 system_prompt 缓存，下轮自动收编最新版项目规范
    ctx.invalidate_system_prompt_cache().await;
    *ctx.injected_project_guide.lock().await = None;
    drop(ctx);

    let _ = session::save_session(session_id, &cloned, None);
    // 压缩只裁剪大模型上下文，不隐藏主界面历史；仍广播一次让前端同步上下文统计状态
    session::notify_messages_changed(app, session_id, "compaction");
    Ok("上下文已压缩。".to_string())
}

#[cfg(test)]
mod tests {
    use super::{
        message_image_data_urls_with_loader, message_text_content,
        rebuild_memory_from_stored_prefix,
    };
    use crate::core::session::repository::StoredSessionMessage;
    use crate::infra::types::models::{Content, ContentBlock, Message, MessageSource};

    fn stored_msg(
        id: &str,
        seq: usize,
        msg: Message,
        source: MessageSource,
        interrupt_kind: Option<&str>,
    ) -> StoredSessionMessage {
        let role = match &msg {
            Message::User { .. } => "user",
            Message::Assistant { .. } => "assistant",
        }
        .to_string();
        StoredSessionMessage {
            message_id: id.to_string(),
            seq,
            role,
            content: msg,
            created_at: 1000,
            updated_at: Some(1000),
            recalled_at: None,
            hidden_at: None,
            source,
            interrupt_kind: interrupt_kind.map(str::to_string),
        }
    }

    #[test]
    fn rebuild_memory_from_stored_prefix_filters_non_llm_entries_and_preserves_order() {
        let prefix = vec![
            stored_msg(
                "m0",
                0,
                Message::User {
                    content: Content::Single("first".to_string()),
                },
                MessageSource::Chat,
                None,
            ),
            stored_msg(
                "m1",
                1,
                Message::Assistant {
                    content: Content::Single("Context compressed.".to_string()),
                },
                MessageSource::Placeholder,
                None,
            ),
            stored_msg(
                "m2",
                2,
                Message::Assistant {
                    content: Content::Single("partial".to_string()),
                },
                MessageSource::Interrupted,
                Some("user_abort"),
            ),
        ];

        let rebuilt = rebuild_memory_from_stored_prefix(&prefix, 7);
        assert_eq!(rebuilt.snapshot_seq, 7);
        assert_eq!(rebuilt.message_ids, vec!["m0", "m2"]);
        assert_eq!(rebuilt.messages.len(), 2);
        assert_eq!(
            rebuilt.sources,
            vec![MessageSource::Chat, MessageSource::Interrupted]
        );
        assert_eq!(
            rebuilt.interrupt_kinds,
            vec![None, Some("user_abort".to_string())]
        );
    }

    #[test]
    fn extracts_inline_and_attachment_images_for_recalled_user_message() {
        use crate::infra::types::models::ImageSource;

        let content = Content::Multiple(vec![
            ContentBlock::Text {
                text: "帮我看这两张图".to_string(),
            },
            ContentBlock::Image {
                source: ImageSource {
                    r#type: "base64".to_string(),
                    media_type: "image/png".to_string(),
                    data: "INLINE_B64".to_string(),
                    file_path: None,
                },
            },
            ContentBlock::Image {
                source: ImageSource {
                    r#type: "base64".to_string(),
                    media_type: "image/jpeg".to_string(),
                    data: String::new(),
                    file_path: Some("sess_1_img.jpg".to_string()),
                },
            },
            ContentBlock::Image {
                source: ImageSource {
                    r#type: "base64".to_string(),
                    media_type: "image/webp".to_string(),
                    data: String::new(),
                    file_path: Some("missing.webp".to_string()),
                },
            },
        ]);

        assert_eq!(message_text_content(&content), "帮我看这两张图");
        let urls = message_image_data_urls_with_loader(&content, |fp| {
            if fp == "sess_1_img.jpg" {
                Some("LOADED_JPG_B64".to_string())
            } else {
                None
            }
        });
        assert_eq!(
            urls,
            vec![
                "data:image/png;base64,INLINE_B64".to_string(),
                "data:image/jpeg;base64,LOADED_JPG_B64".to_string(),
            ]
        );
    }
}
