//! # capabilities.rs — 会话能力清单（单一事实来源）
//!
//! 问题背景：工具定义列表是恒定的（为 prompt cache 命中），写操作类工具都是"按需工具"，
//! 模型必须通过 GetToolCatalog → DiscoverTools → ExecuteTool 才能碰到它们。
//! 只靠运行时拦截（`should_block_write_tool`）意味着：模型要先把发现流程走完，
//! 才会在执行那一步吃到拦截 —— token 和时间已经烧掉了。
//!
//! 设计：把"当前模式能做什么"提升为一等公民，并且**由工具注册表反推**，
//! 而不是另外维护一套规则（两套规则迟早会漂移）。同一个清单同时喂给：
//! 1. 能力冲突快速判定：受限模式下要求了被禁能力 → 直接给确定性回复
//! 2. 第一轮动态上下文：模型一开始就知道自己的能力边界，无需试探
//! 3. 工具目录 / 搜索输出：一次调用就给出确定结论
//! 4. 运行时校验（`ToolRegistry::is_available`）：兜底拒绝
//!
//! 约束：`Capabilities::for_work_mode()` 的每个布尔值都必须通过 `is_available` 探测得出，
//! 任何"手写的能力表"都会与目录/拦截产生第二套真相。

use super::registry::{ToolFilter, ToolRegistry};

/// 会话能力清单。字段名即能力名，探测用的代表工具写在 `for_work_mode()` 里。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capabilities {
    /// 读取文件/代码
    pub read: bool,
    /// 修改文件（WriteFile / EditFile / ApplyPatch / DeleteFile / RenameFile）
    pub write: bool,
    /// 执行命令（RunCommand，含 run_in_background 后台模式）
    pub run_commands: bool,
    /// 任务编排（CreateTask / UpdateTask / DeleteTask / UpdateTodos）
    pub orchestrate: bool,
    /// 派发单个子代理（RunSubagent；规划模式下由后端强制只读）
    pub delegate: bool,
    /// 批量并行调度读写子代理（RunSubagentsSequentially；仅编辑模式可用）
    pub schedule_subagents: bool,
    /// 切换工作模式（SwitchWorkMode）
    pub switch_mode: bool,
}

impl Capabilities {
    /// 按工作模式 + 本会话的用户工具开关计算能力清单。
    ///
    /// 每个能力都通过 `ToolRegistry::is_available(代表工具, PROJECT_ACTION, 模式, filter)`
    /// 探测：能力清单是工具目录的**投影**，不可能与目录/拦截不一致。
    ///
    /// `filter` 必须传真实的会话快照，别图省事用 `ToolFilter::allow_all()` ——
    /// 那会让"能力边界"这段文本对用户关掉的能力说谎：明明关了，却告诉模型可用，
    /// 于是模型反复尝试一个它注定看不见的工具。
    pub fn for_work_mode(work_mode: &str, filter: &ToolFilter) -> Self {
        let allowed = |tool: &str| {
            ToolRegistry::global()
                .get(tool)
                .map(|def| ToolRegistry::is_available(def, "PROJECT_ACTION", work_mode, filter))
                .unwrap_or(false)
        };
        Self {
            read: allowed("ReadFile"),
            write: allowed("WriteFile"),
            run_commands: allowed("RunCommand"),
            orchestrate: allowed("CreateTask"),
            delegate: allowed("RunSubagent"),
            schedule_subagents: allowed("RunSubagentsSequentially"),
            switch_mode: allowed("SwitchWorkMode"),
        }
    }

    /// 单行摘要，用于工具目录/搜索结果的"能力边界"结论。
    pub fn summary_line(&self) -> String {
        let mark = |ok: bool| if ok { "可用" } else { "不可用" };
        let mut parts = vec![
            format!("读取文件 {}", mark(self.read)),
            format!("修改文件 {}", mark(self.write)),
            format!("执行命令 {}", mark(self.run_commands)),
            format!("任务编排 {}", mark(self.orchestrate)),
        ];
        if self.delegate {
            if self.schedule_subagents {
                parts.push("派子代理 可用".to_string());
            } else {
                parts.push("只读子代理探索 可用".to_string());
            }
        }
        parts.push(format!("模式切换 {}", mark(self.switch_mode)));
        parts.join(" / ")
    }

    /// 注入第一轮上下文的完整能力声明（中文默认入口，保留给存量单测）。
    pub fn context_block(&self) -> String {
        self.context_block_for(crate::core::agent::prompts::PromptLang::Zh)
    }

    /// 按指定提示词语言渲染 `<capabilities>` 能力边界声明块（从模板渲染，消灭硬编码中英混杂）。
    pub fn context_block_for(&self, lang: crate::core::agent::prompts::PromptLang) -> String {
        let strings = crate::core::agent::prompts::prompt_strings(lang);
        let mark = |ok: bool| -> &str {
            if ok {
                &strings.cap_available
            } else {
                &strings.cap_unavailable
            }
        };
        let delegate_line = if self.delegate {
            if self.schedule_subagents {
                strings.cap_delegate_full.as_str()
            } else {
                strings.cap_delegate_readonly.as_str()
            }
        } else {
            ""
        };
        crate::core::agent::prompts::embedded_capabilities_template(lang)
            .trim_end()
            .replace("{{read}}", mark(self.read))
            .replace("{{write}}", mark(self.write))
            .replace("{{run_commands}}", mark(self.run_commands))
            .replace("{{orchestrate}}", mark(self.orchestrate))
            .replace("{{delegate_line}}", delegate_line)
            .replace("{{switch_mode}}", mark(self.switch_mode))
    }
}

#[cfg(test)]
mod tests {
    // ToolFilter 是 2026-09-21 给可见性判断加的"会话维度"参数；
    // 这些用例验证的是模式/意图过滤，与用户开关无关，统一传 allow_all()
    use super::{Capabilities, ToolFilter};

    #[test]
    fn edit_mode_has_full_capabilities() {
        let caps = Capabilities::for_work_mode("edit", &ToolFilter::allow_all());
        assert!(caps.read && caps.write && caps.run_commands);
        assert!(caps.orchestrate && caps.delegate && caps.schedule_subagents && caps.switch_mode);
    }

    #[test]
    fn plan_mode_explores_with_readonly_subagent_but_does_not_write() {
        let caps = Capabilities::for_work_mode("plan", &ToolFilter::allow_all());
        assert!(caps.read);
        assert!(!caps.write, "规划模式不能直接改文件");
        assert!(!caps.run_commands, "规划模式不能执行写命令");
        assert!(caps.orchestrate, "规划模式要能建任务清单");
        assert!(caps.delegate, "规划模式允许派发只读子代理并行探索");
        assert!(
            !caps.schedule_subagents,
            "规划模式禁止批量写调度器 RunSubagentsSequentially"
        );
    }

    #[test]
    fn context_block_states_unavailable_capabilities_explicitly() {
        // 规划模式：写操作不可用，提示词必须明确写出来
        let block = Capabilities::for_work_mode("plan", &ToolFilter::allow_all()).context_block();
        assert!(block.contains("不可用（本会话不存在对应工具）"));
        assert!(block.contains("不要调用 GetToolCatalog"));
        assert!(block.contains("修改文件（写入/编辑/删除/重命名）：不可用"));
    }

    /// 规划模式下显式说明只读子代理探索可用，且不得暴露批量写调度器 RunSubagentsSequentially。
    #[test]
    fn plan_mode_lists_readonly_subagent_and_hides_write_scheduler() {
        let caps = Capabilities::for_work_mode("plan", &ToolFilter::allow_all());
        let block = caps.context_block();
        assert!(block.contains("只读子代理探索"));
        assert!(block.contains("RunSubagent"));
        assert!(!block.contains("RunSubagentsSequentially"));
        assert!(caps.summary_line().contains("只读子代理探索 可用"));
    }

    /// 反向锁：edit 模式下完整子代理能力照常列出。
    #[test]
    fn edit_mode_still_lists_subagent_when_available() {
        let caps = Capabilities::for_work_mode("edit", &ToolFilter::allow_all());
        assert!(caps.delegate && caps.schedule_subagents);
        assert!(caps.context_block().contains("派子代理"));
        assert!(caps.summary_line().contains("派子代理 可用"));
    }

    #[test]
    fn english_context_block_renders_cleanly_without_placeholders() {
        use crate::core::agent::prompts::PromptLang;
        let plan_block = Capabilities::for_work_mode("plan", &ToolFilter::allow_all())
            .context_block_for(PromptLang::En);
        assert!(plan_block.contains("[Session Capability Boundaries - System Enforced]"));
        assert!(plan_block.contains("Unavailable (no matching tool exists in this session)"));
        assert!(plan_block.contains("Read-only subagent exploration"));
        assert!(!plan_block.contains("RunSubagentsSequentially"));
        assert!(!plan_block.contains("{{"));

        let edit_block = Capabilities::for_work_mode("edit", &ToolFilter::allow_all())
            .context_block_for(PromptLang::En);
        assert!(edit_block
            .contains("Delegate subagents (RunSubagent / RunSubagentsSequentially): Available"));
        assert!(!edit_block.contains("{{"));
    }
}
