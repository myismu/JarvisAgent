use crate::core::agent::prompts::{review_system_prompt, PromptLang};

/// 按会话提示词语言获取审查者 system prompt（从 `prompts/{zh,en}/internal/review_system.md` 加载）。
pub fn get_review_system_prompt_for(lang: PromptLang) -> &'static str {
    review_system_prompt(lang)
}
