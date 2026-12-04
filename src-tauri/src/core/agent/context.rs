//! # context.rs — 上下文构建与消息注入
//!
//! 负责构建随用户消息一起落库的动态上下文（意图标签、能力边界、项目结构、用户画像），
//! 并将用户消息、图片数据、上下文信息注入到会话历史中。
//!
//! 动态上下文的块顺序（见 `build_dynamic_context()`）：
//! `<context_snapshot>` → `<mode_rules>` → `<intent>` → 能力边界 → `<project_index>` → `<user_profile>`。
//! 注意「能力边界」块不带 XML 标签，它由 `Capabilities::context_block()` 直接生成。
//!
//! 静态规范（探索纪律、审批纪律）与沙箱语义不在这里：它们在 system prompt 中，
//! 因为 system 每轮必发且是缓存前缀，放那里既权威，又不会在每条用户消息里重复一遍。
//!
//! ## 关键导出
//! - `build_dynamic_context()`: 组装动态上下文字符串（模式规则 + 意图标签 + 能力边界
//!   + 项目结构 + 用户画像）
//! - `inject_user_message()`: 将用户消息（含动态上下文块、图片）写入会话历史，
//!   返回 `(消息索引, 落库分配的 message_id)`
//! - `restore_image_data()`: 恢复历史消息中的图片数据（本轮保留 base64，往轮折叠为摘要）
//!
//! ## 依赖
//! - Internal: `crate::core::session::memory`, `crate::infra::types::models`, `crate::core::tools`
//! - External: 无
//!
//! ## 约束
//! - 图片以「本轮用户消息」为界：本轮始终携带 base64，往轮折叠为 `[图片: type]`。
//!   不用「最后一条 Assistant」当界——工具循环中途会插入 Assistant，那样会让本轮图片
//!   在循环第二轮就被折叠，请求前缀中途改变（缓存全失效），模型也再看不到本轮图片
//! - 动态上下文只放「每轮才有效且会变」的内容，格式统一为 XML 标签

use crate::core::agent::prompts::{get_mode_prompt_for, prompt_strings, PromptLang};
use crate::core::session::{append_message, memory::*};
use crate::core::tools::*;
use crate::infra::types::models::*;

/// 构建随用户消息一起落库的动态上下文。
///
/// 只放「每轮才有效、且会随会话变化」的东西：意图标签、能力边界、项目结构、用户画像。
///
/// 静态规范（探索纪律、审批纪律）和沙箱语义都在 system prompt 里，这里不再重复——
/// 之前把「当前模式」写死在这一段里，模式切换后 system prompt 说"规划"、
/// 而历史里冻结着一堆"编辑"，模型会被就近的错误信息带偏。
///
/// 格式统一为 XML 标签：边界明确（模型不会把分隔符当正文），
/// 以后要做程序化裁剪或检索式注入也能直接解析。
pub fn build_dynamic_context(
    intent: &str,
    workspace: &Option<std::path::PathBuf>,
    capabilities: &crate::core::tools::framework::capabilities::Capabilities,
    work_mode: &str,
    snapshot_seq: u64,
) -> String {
    build_dynamic_context_for_lang(
        PromptLang::Zh,
        intent,
        workspace,
        capabilities,
        work_mode,
        snapshot_seq,
        None,
    )
}

/// 按指定提示词语言构建动态上下文（模式规则 + 意图 + 能力边界 + 项目结构 + 用户画像 + 规范增量）。
pub fn build_dynamic_context_for_lang(
    lang: PromptLang,
    intent: &str,
    workspace: &Option<std::path::PathBuf>,
    capabilities: &crate::core::tools::framework::capabilities::Capabilities,
    work_mode: &str,
    snapshot_seq: u64,
    project_guide_notice: Option<&str>,
) -> String {
    let strings = prompt_strings(lang);
    let mode = if work_mode == "plan" { "plan" } else { "edit" };
    let mut ctx = format!(
        "<context_snapshot seq=\"{}\" mode=\"{}\" />\n{}{}\n",
        snapshot_seq, mode, strings.dynamic_turn_mode_prefix, mode
    );
    ctx.push_str("<mode_rules>\n");
    ctx.push_str(&get_mode_prompt_for(lang, mode));
    ctx.push_str("\n</mode_rules>\n");
    ctx.push_str(&format!("<intent>{}</intent>\n", intent));
    // 能力边界：放在最前面，让模型第一轮就知道"哪些事在本会话根本做不到"，
    // 不必（也不该）靠 GetToolCatalog / DiscoverTools 去试探
    ctx.push_str(&capabilities.context_block_for(lang));
    ctx.push('\n');

    // 项目结构：只有真正绑定了工作区才生成
    if let Some(ref ws_path) = workspace {
        let repo_map = generate_repo_map(ws_path, "", 0, 2);
        if !repo_map.trim().is_empty() {
            ctx.push_str("<project_index>\n");
            ctx.push_str(&repo_map);
            ctx.push_str("\n</project_index>\n");
        }
    }

    // 用户画像：只注入「身份 + 交互偏好」精简画像，完整记忆按需用 ReadMemory 取。
    // 全量注入会让记忆随轮次在历史里累积 N 份，且记忆膨胀后无法收敛。
    // 持锁读，避免读到写入中途的半截内容（并发的 UpdateMemory 会整份覆盖写）
    let global_content = {
        let _guard = lock_memory_file();
        read_memory_file(&get_global_memory_path(), "Global Memory")
    };
    let profile = crate::core::tools::agent_tools::extract_profile(&global_content);
    if !profile.is_empty() {
        ctx.push_str("<user_profile>\n");
        ctx.push_str(&profile);
        ctx.push_str("\n</user_profile>\n");
    }

    if let Some(notice) = project_guide_notice
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        ctx.push_str(notice);
        ctx.push('\n');
    }

    ctx
}

/// 注入结果：`(本轮用户消息在历史中的下标, 落库时分配的 message_id)`。
///
/// 为什么必须把 message_id 带出来：前端发消息时先在本地插一条用户消息占位
/// （那一刻后端还没生成 ID），要拿真实 ID 把它补上，撤回按钮才会立刻出现 ——
/// 否则得等刷新、从数据库重读才渲染得出来（实测 bug）。
pub fn inject_user_message(
    session: &mut SessionMemory,
    msg: &str,
    image_base64_list: &Option<Vec<String>>,
    dynamic_context: &str,
    active_session_id: &mut Option<String>,
) -> (usize, String) {
    let initial_msg_index = session.messages.len();

    let mut blocks: Vec<ContentBlock> = Vec::new();

    // 动态上下文作为独立块放在最前，用户原文紧随其后
    let context = dynamic_context.trim();
    if !context.is_empty() {
        blocks.push(ContentBlock::Context {
            text: context.to_string(),
        });
    }
    if !msg.is_empty() {
        blocks.push(ContentBlock::Text {
            text: msg.to_string(),
        });
    }
    if let Some(images) = image_base64_list {
        for img_base64 in images {
            let media_type = img_base64
                .split(':')
                .nth(1)
                .and_then(|s| s.split(';').next())
                .unwrap_or("image/png")
                .to_string();
            let data = img_base64.split(',').nth(1).unwrap_or("").to_string();
            let session_id_str = active_session_id.clone().unwrap_or_default();
            let file_path = if !data.is_empty() {
                let fp =
                    crate::core::session::save_image_to_file(&session_id_str, &media_type, &data);
                Some(fp)
            } else {
                None
            };
            blocks.push(ContentBlock::Image {
                source: ImageSource {
                    r#type: "base64".to_string(),
                    media_type,
                    data: String::new(),
                    file_path,
                },
            });
        }
    }

    let content = match blocks.len() {
        0 => Content::Single(String::new()),
        1 => match blocks.pop().expect("length checked") {
            ContentBlock::Text { text } => Content::Single(text),
            other => Content::Multiple(vec![other]),
        },
        _ => Content::Multiple(blocks),
    };

    // 用户真实输入 —— `Chat` 是唯一样例同时进模型上下文与界面渲染的来源，
    // 也是 `is_turn_start_message` 认定「轮起点」的依据。
    let message_id = append_message(session, Message::User { content }, MessageSource::Chat);

    (initial_msg_index, message_id)
}

/// 折叠/恢复历史快照里的图片。
///
/// `current_turn_start` = 本轮用户消息在快照中的下标：
/// - 下标 `< current_turn_start`：往轮消息，图片折叠为 `[图片: media_type]` 省 token；
/// - 下标 `>= current_turn_start`：本轮消息，恢复 base64（模型必须真正看到图）。
///
/// 边界不能用「最后一条 Assistant 的位置」：一次工具循环会插入多条 Assistant，
/// 那样本轮图片在循环第二轮就被折叠，请求前缀中途改变导致缓存全失效，
/// 模型在后续轮次也再也看不到本轮图片。
pub fn restore_image_data(history_snapshot: &mut [Message], current_turn_start: usize) {
    // 往轮：折叠为文本摘要
    for msg in history_snapshot.iter_mut().take(current_turn_start) {
        if let Message::User {
            content: Content::Multiple(blocks),
        } = msg
        {
            let mut new_blocks = Vec::with_capacity(blocks.len());
            for block in blocks.drain(..) {
                match block {
                    ContentBlock::Image { source } => {
                        let summary = match source.file_path.as_deref().filter(|s| !s.is_empty()) {
                            Some(fp) => format!("[图片: {} | filename={}]", source.media_type, fp),
                            None => format!("[图片: {}]", source.media_type),
                        };
                        new_blocks.push(ContentBlock::Text { text: summary });
                    }
                    other => new_blocks.push(other),
                }
            }
            *blocks = new_blocks;
        }
    }

    // 本轮及之后：按需从磁盘恢复 base64
    for msg in history_snapshot.iter_mut().skip(current_turn_start) {
        if let Message::User {
            content: Content::Multiple(blocks),
        } = msg
        {
            for block in blocks.iter_mut() {
                if let ContentBlock::Image { source } = block {
                    if source.data.is_empty() {
                        if let Some(ref fp) = source.file_path {
                            if let Some(data) = crate::core::session::load_image_data(fp) {
                                source.data = data;
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_session() -> SessionMemory {
        SessionMemory::default()
    }

    #[test]
    fn inject_user_message_plain_text() {
        let mut session = make_session();
        let msg = "Hello, world!";
        let images: Option<Vec<String>> = None;
        let mut sid = Some("test-session".to_string());

        let (idx, message_id) = inject_user_message(&mut session, msg, &images, "", &mut sid);
        assert_eq!(idx, 0);
        assert!(
            !message_id.is_empty(),
            "落库应同时分配一个非空 message_id（前端据此关联撤回按钮）"
        );
        assert_eq!(session.messages.len(), 1);
        match &session.messages[0] {
            Message::User { content } => match content {
                Content::Single(text) => assert_eq!(text, msg),
                _ => panic!("Expected single text content"),
            },
            _ => panic!("Expected user message"),
        }
    }

    #[test]
    fn inject_user_message_with_empty_images() {
        let mut session = make_session();
        let msg = "Test message";
        let images = Some(vec![]);
        let mut sid = Some("test-session".to_string());

        inject_user_message(&mut session, msg, &images, "", &mut sid);
        assert_eq!(session.messages.len(), 1);
        match &session.messages[0] {
            Message::User { content } => match content {
                Content::Single(text) => assert_eq!(text, msg),
                _ => panic!("Expected single text content"),
            },
            _ => panic!("Expected user message"),
        }
    }

    #[test]
    fn inject_user_message_puts_context_block_before_user_text() {
        let mut session = make_session();
        let images: Option<Vec<String>> = None;
        let mut sid = Some("test-session".to_string());

        inject_user_message(
            &mut session,
            "看看这个 bug",
            &images,
            "<intent>ACTION</intent>\n<global_memory>\n偏好简洁\n</global_memory>",
            &mut sid,
        );

        match &session.messages[0] {
            Message::User {
                content: Content::Multiple(blocks),
            } => {
                assert_eq!(blocks.len(), 2, "应该是 context + text 两个块");
                match &blocks[0] {
                    ContentBlock::Context { text } => assert!(text.contains("<intent>ACTION")),
                    other => panic!("第一个块应为 Context，实际: {:?}", other),
                }
                match &blocks[1] {
                    ContentBlock::Text { text } => assert_eq!(text, "看看这个 bug"),
                    other => panic!("第二个块应为 Text，实际: {:?}", other),
                }
            }
            other => panic!("Expected multiple content, got {:?}", other),
        }
    }

    #[test]
    fn inject_user_message_skips_empty_context() {
        let mut session = make_session();
        let images: Option<Vec<String>> = None;
        let mut sid = Some("test-session".to_string());

        // 空 ctx 不应产生 Context 块，保持单文本形态。
        // 防御性用例：`build_dynamic_context` 现在恒返回非空（至少含快照与模式规则），
        // 但本函数的契约不依赖调用方一定传非空。
        inject_user_message(&mut session, "你好", &images, "", &mut sid);
        match &session.messages[0] {
            Message::User { content } => match content {
                Content::Single(text) => assert_eq!(text, "你好"),
                other => panic!("空 ctx 时应保持 Single，实际: {:?}", other),
            },
            _ => panic!("Expected user message"),
        }
    }

    fn image_source(data: &str) -> ImageSource {
        ImageSource {
            r#type: "base64".to_string(),
            media_type: "image/png".to_string(),
            data: data.to_string(),
            file_path: None,
        }
    }

    fn user_with_image(data: &str) -> Message {
        Message::User {
            content: Content::Multiple(vec![ContentBlock::Image {
                source: image_source(data),
            }]),
        }
    }

    fn first_block(msg: &Message) -> &ContentBlock {
        match msg {
            Message::User {
                content: Content::Multiple(blocks),
            } => blocks.first().expect("empty blocks"),
            other => panic!("not a multi-block user message: {:?}", other),
        }
    }

    #[test]
    fn restore_image_data_collapses_previous_turns_only() {
        let mut history = vec![
            user_with_image("OLD"),
            Message::Assistant {
                content: Content::Single("ok".to_string()),
            },
            user_with_image("NEW"),
        ];

        // 本轮用户消息是下标 2
        restore_image_data(&mut history, 2);

        match first_block(&history[0]) {
            ContentBlock::Text { text } => assert_eq!(text, "[图片: image/png]"),
            other => panic!("往轮图片应折叠为文本，实际: {:?}", other),
        }
        match first_block(&history[2]) {
            ContentBlock::Image { source } => assert_eq!(source.data, "NEW"),
            other => panic!("本轮图片应保留 base64，实际: {:?}", other),
        }
    }

    #[test]
    fn restore_image_data_keeps_current_turn_image_during_tool_loop() {
        // 工具循环中途：User(图) → Assistant(tool_use) → User(tool_result)
        // 旧实现用「最后一条 Assistant 的位置」当界，会在这一轮就把图片折叠掉
        let mut history = vec![
            user_with_image("CURRENT"),
            Message::Assistant {
                content: Content::Single("calling tool".to_string()),
            },
            Message::User {
                content: Content::Single("tool result".to_string()),
            },
        ];

        restore_image_data(&mut history, 0);

        match first_block(&history[0]) {
            ContentBlock::Image { source } => assert_eq!(source.data, "CURRENT"),
            other => panic!("本轮图片不应在工具循环中被折叠，实际: {:?}", other),
        }
    }

    #[test]
    fn restore_image_data_fallback_collapses_everything() {
        // 兜底边界（本轮消息没找到）时把所有图片当往轮，不会 panic
        let mut history = vec![user_with_image("X")];
        restore_image_data(&mut history, 1);
        match first_block(&history[0]) {
            ContentBlock::Text { text } => assert_eq!(text, "[图片: image/png]"),
            other => panic!("应折叠为文本，实际: {:?}", other),
        }
    }

    #[test]
    fn restore_image_data_preserves_filename_in_folded_placeholder() {
        let mut history = vec![
            Message::User {
                content: Content::Multiple(vec![
                    ContentBlock::Image {
                        source: ImageSource {
                            r#type: "base64".to_string(),
                            media_type: "image/jpeg".to_string(),
                            data: "OLD_WITH_FILE".to_string(),
                            file_path: Some("45dc870d_148726fc.jpg".to_string()),
                        },
                    },
                    ContentBlock::Image {
                        source: image_source("OLD_NO_FILE"),
                    },
                ]),
            },
            Message::Assistant {
                content: Content::Single("done".to_string()),
            },
            user_with_image("CURRENT"),
        ];

        restore_image_data(&mut history, 2);

        match &history[0] {
            Message::User {
                content: Content::Multiple(blocks),
            } => {
                match &blocks[0] {
                    ContentBlock::Text { text } => {
                        assert_eq!(text, "[图片: image/jpeg | filename=45dc870d_148726fc.jpg]");
                    }
                    other => panic!(
                        "带 file_path 的往轮图片应折叠并保留 filename=，实际: {:?}",
                        other
                    ),
                }
                match &blocks[1] {
                    ContentBlock::Text { text } => assert_eq!(text, "[图片: image/png]"),
                    other => panic!("无 file_path 的往轮图片应折叠为普通占位，实际: {:?}", other),
                }
            }
            other => panic!("期望多块用户消息，实际: {:?}", other),
        }

        match first_block(&history[2]) {
            ContentBlock::Image { source } => assert_eq!(source.data, "CURRENT"),
            other => panic!("本轮图片不应被折叠，实际: {:?}", other),
        }
    }
}
