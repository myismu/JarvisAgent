//! # agent_tools — Agent 专用工具模块
//!
//! 包含子代理执行引擎、技能加载、上下文压缩、记忆整理、方案审批等工具。
//!
//! ## 子模块
//! - `subagent`: 子代理执行引擎（独立 Agent Loop，支持只读/读写模式）
//! - `subagent_budget`: 子代理执行预算判据（无进展超时 / 硬上限，纯函数可单测）
//! - `skill`: 技能加载
//! - `compact`: 上下文压缩
//! - `plan`: 方案审批工具
//!
//! ## 关键导出
//! - `run_subagent()`: 子代理执行引擎
//! - `subagent_budget::SubagentBudget` / `judge()`: 子代理预算判据（无进展 / 硬上限）
//! - `load_skill()`: 按名称加载技能知识
//! - `compact()`: 手动触发上下文压缩
//! - `memory`: 全局记忆读写（ReadMemory / UpdateMemory / ConsolidateMemory）
//! - `propose_plan()`: 方案审批工具，推送方案到前端并阻塞等待用户决策

mod ask_user;
mod compact;
mod mcp_resource;
mod memory;
mod plan;
mod session_image;
mod skill;
mod subagent;
// 子代理执行预算判据（无进展超时 / 硬上限）：纯函数判据 + 时间锚点状态，
// 供 subagent 的 Agent Loop 在"等模型"与"跑工具"两种阶段下分别判定。
pub mod subagent_budget;
mod switch_mode;

pub use ask_user::ask_user;
pub use compact::compact;
pub use mcp_resource::{connect_mcp_server, list_mcp_resources, read_mcp_resource};
pub use memory::{
    consolidate_memory, extract_profile, read_memory, update_memory, MEMORY_BUDGET_CHARS,
    MEMORY_CONSOLIDATE_THRESHOLD_CHARS, MEMORY_SECTIONS, PROFILE_SECTIONS,
};
pub use plan::propose_plan;
pub use session_image::view_session_image;
pub use skill::load_skill;
pub use subagent::{run_subagent, SubagentRunParams};
pub use switch_mode::switch_work_mode;

use super::framework::agent_registry::AgentRegistry;
use super::framework::registry::ToolRegistry;
use crate::core::tools::framework;

/// GetToolCatalog 处理函数：从 ToolRegistry 获取按需工具列表 + 从 skills 目录获取技能列表
pub async fn get_tool_catalog(
    app: &tauri::AppHandle,
    _input: &serde_json::Value,
    session_id: &str,
    intent: &str,
    work_mode: &str,
) -> framework::ToolCallResult {
    // 用户关掉的工具不能出现在目录里：否则"关掉"只是让它多走一步才被拒，
    // 而模型的发现流程已经烧掉了 token 和时间 —— 本模块开头那段注释讲的正是这个。
    let filter = crate::core::tools::tool_filter_for(app, session_id).await;
    let mut out = String::new();

    // 能力边界先行：一次调用就给出确定结论，避免模型反复搜索被禁用的能力
    let caps = framework::capabilities::Capabilities::for_work_mode(work_mode, &filter);
    out.push_str("【本会话能力边界 · 系统强制】\n");
    out.push_str(&format!("- {}\n", caps.summary_line()));
    if !caps.write {
        out.push_str("- 修改文件 / 执行命令类工具在本模式下不存在，不要搜索或尝试调用它们\n");
    }
    out.push('\n');

    // 按需工具列表
    let groups = ToolRegistry::global().get_deferred_by_category(intent, work_mode, &filter);
    if !groups.is_empty() {
        // 面向模型的叫法："按需工具" —— 描述用途（用时才取），而不是机制（首次不注入）。
        // 代码里的 `should_defer` / "延迟" 是准确的内部术语，两者刻意不一致，见 ToolDef 的注释。
        out.push_str("【按需工具】（需通过 ExecuteTool 执行）:\n");
        for (category, names) in &groups {
            out.push_str(&format!("- {}: {}\n", category, names.join(", ")));
        }
    }

    // 技能列表：**只在 LoadSkill 本身可用时才列**。
    //
    // 用户可能在设置里关掉了 LoadSkill —— 那时这段"（通过 LoadSkill 加载）"就是一句
    // 调不通的指引，模型会照着它去试、然后失败。这正是本项目反复批判的两套真相：
    // 工具开关把 LoadSkill 从 tools 参数里拿掉了，文案却还在推荐它。
    //
    // 实测（2026-09-21）：用户关掉 LoadSkill 后问"你有这个工具吗"，模型照 GetToolCatalog
    // 的输出回答"有" —— 因为那两段文案里到处是它。
    let load_skill_available = framework::registry::ToolRegistry::global()
        .get("LoadSkill")
        .map(|def| framework::registry::ToolRegistry::is_available(def, intent, work_mode, &filter))
        .unwrap_or(false);

    if load_skill_available {
        let skills = super::load_all_skills();
        let activations = crate::infra::config::app_config::get_all_skill_activations();
        let active_skills: Vec<String> = skills
            .iter()
            .filter(|s| activations.get(&s.name).copied().unwrap_or(true))
            .map(|s| s.name.to_string())
            .collect();
        if !active_skills.is_empty() {
            out.push_str(&format!(
                "\n【可用技能】（通过 LoadSkill 加载）:\n- {}\n",
                active_skills.join(", ")
            ));
        }
    }

    // MCP 外部工具列表（由 catalog 统一按模式/意图/启用状态过滤）
    {
        use tauri::Manager;
        if let Some(mcp_state) = app.try_state::<crate::core::mcp::McpManagerState>() {
            if let Some(mcp_section) =
                crate::core::mcp::format_mcp_catalog_section(&mcp_state.0, intent, work_mode).await
            {
                out.push_str(&mcp_section);
            }
        }
    }

    if out.is_empty() {
        return framework::ToolCallResult::error(
            "当前意图下没有可用的按需工具或技能。".to_string(),
        );
    }

    out.push_str("\n使用方式:\n- 按需工具: 先 DiscoverTools 查询参数，再 ExecuteTool(name=\"工具名\", args={...}) 执行");
    if load_skill_available {
        out.push_str("\n- 技能: 直接 LoadSkill(name=\"技能名\") 加载");
    }
    framework::ToolCallResult::ok(out)
}

// --- 工具注册 ---
crate::define_tools! {
    pub fn register_tools(registry) {
        crate::tool_def!(
            "LoadSkill",
            desc: "按名称加载专业技能知识",
            hint: "load skill knowledge domain",
            schema_desc: "按名称加载专业技能知识。在你需要处理特定领域（如查阅API、审查代码）的不熟悉知识时使用。",
            props: {
                name: string => "要加载的技能名称",
            },
            required: ["name"],
            category: "系统",
            read_only: true,
            concurrency_safe: true,
        ),
        crate::tool_def!(
            "GetToolCatalog",
            desc: "获取可用工具和技能目录",
            hint: "get tool catalog available tools skills mcp discover",
            // 末端原写"技能通过 LoadSkill 直接加载"，已删（2026-09-21）：
            // 那是 LoadSkill **自己**的用法说明，该在它的 schema 里（见 LoadSkill 的
            // schema_desc）。写在这里等于无条件推荐一个用户可能已经关掉的工具。
            schema_desc: "获取当前可用的按需工具列表（按分类分组）、MCP 外部工具列表和技能列表。当你需要使用非核心工具（如 WriteFile、EditFile 等写文件工具、MCP 外部工具）或加载技能时，必须先调用此工具获取可用资源目录。按需工具与 MCP 外部工具均通过 DiscoverTools + ExecuteTool 两步执行。",
            category: "系统",
            read_only: true,
            concurrency_safe: true,
        ),
        crate::tool_def!(
            "ConnectMcpServer",
            desc: "连接待首次初始化或已断开的已启用 MCP 服务并获取工具列表",
            hint: "mcp connect start init server tools",
            schema_desc: "连接一个已启用但尚无工具缓存（或连接已断开）的 MCP 服务，完成握手并返回它暴露的可用工具列表。注意：如果 GetToolCatalog 已经列出了该服务的具体工具名，无需调用本工具，直接通过 DiscoverTools + ExecuteTool 执行即可（待机服务会自动懒启动）。",
            props: {
                server: string => "要连接的已启用 MCP 服务名称（来自 GetToolCatalog 的待连接列表）",
            },
            required: ["server"],
            category: "MCP 扩展",
            defer: true,
            read_only: false,
            concurrency_safe: false,
        ),
        crate::tool_def!(
            "ListMcpResources",
            desc: "列出已启用 MCP 服务提供的外部资源",
            hint: "mcp resource list external data uri",
            schema_desc: "列出已启用 MCP 服务提供的外部资源（URI、名称、MIME 类型与描述）。可选按 server 参数过滤指定服务。",
            props: {
                server: string => "可选：只列出指定 MCP 服务名的资源，省略则列出全部已启用服务的资源",
            },
            category: "MCP 扩展",
            defer: true,
            read_only: true,
            concurrency_safe: false,
        ),
        crate::tool_def!(
            "ReadMcpResource",
            desc: "读取指定 MCP 服务的资源内容",
            hint: "mcp resource read fetch uri external",
            schema_desc: "读取指定 MCP 服务的外部资源内容（文本直接返回，二进制返回元信息占位）。请先通过 ListMcpResources 获取有效的 server 与 uri。",
            props: {
                server: string => "MCP 服务名称",
                uri: string => "要读取的资源 URI",
            },
            required: ["server", "uri"],
            category: "MCP 扩展",
            defer: true,
            read_only: true,
            concurrency_safe: false,
        ),
        crate::tool_def!(
            "ViewSessionImage",
            desc: "重新查看当前会话中已被折叠的历史图片（仅限本会话）",
            hint: "view image attachment screenshot history recall vision",
            schema_desc: "重新加载当前会话中已被折叠的历史图片到本轮视觉上下文（系统自动限定当前会话 ID，无法跨会话查询）。支持传入历史占位中的 filename 或 attachment://<filename>；省略 filename 时返回当前会话所有可回看的图片列表。",
            props: {
                filename: string => "可选：要回看的图片附件名（如历史占位中的 filename）；省略则返回本会话全部图片列表",
            },
            category: "系统",
            defer: true,
            read_only: true,
            concurrency_safe: true,
        ),
        crate::tool_def!(
            "CompactConversation",
            desc: "手动触发对话上下文压缩",
            hint: "compact context compress summarize",
            schema_desc: "手动触发对话上下文压缩。当对话上下文过长觉得需要清理或重置记忆时使用该工具。",
            props: {
                focus: string => "摘要时需要特别保留的重点方向",
            },
            category: "系统",
            defer: true,
        ),
        crate::tool_def!(
            "ReadMemory",
            desc: "读取全局记忆（跨会话用户档案）",
            hint: "read memory profile user preference global recall",
            schema_desc: "读取全局记忆的完整内容。每轮上下文里已带精简画像（身份 + 交互偏好），当你需要更细的信息（工程偏好、审美偏好、环境），或要在修改前确认原文时再调用。",
            props: {
                section: string => "可选：只读取某一个小节（身份/交互偏好/工程偏好/审美偏好/环境），省略则返回全文",
            },
            category: "系统",
            read_only: true,
            concurrency_safe: true,
        ),
        crate::tool_def!(
            "UpdateMemory",
            desc: "增改删全局记忆中的单条条目",
            hint: "update memory remember user preference forget",
            schema_desc: "维护跨会话的全局记忆（用户档案）。只在信息同时满足三条时才写：跨会话依然成立、跨项目依然成立、会影响之后怎么配合用户；用户明确说「记住…」时直接写（年龄、籍贯、学历、所在地、经历、求职或学习方向等档案信息），不受第三条限制。不要记录当前任务/项目状态、临时决定、会过期的配置（模型名、端口、版本号、API 提供商）、具体文件路径。一次记多条用 items 数组；单条增改删用 action/content；整体重写用 ConsolidateMemory。",
            props: {
                action: string enum expr ["add", "replace", "remove"] => "操作类型",
                section: string => "目标小节：身份 / 交互偏好 / 工程偏好 / 审美偏好 / 环境",
                content: string => "条目的新内容（一行，add/replace 必填）",
                match: string => "定位已有条目的关键词（replace/remove 必填）",
                items: array items {"type": "string"} => "一次新增多条条目（与 content 二选一，仅 add 用；比多次并发调用更安全）",
            },
            required: ["action", "section"],
            category: "系统",
        ),
        crate::tool_def!(
            "ConsolidateMemory",
            desc: "主动触发全局记忆整理",
            hint: "memory organize consolidate compact remember",
            schema_desc: "主动触发全局记忆整理：把当前记忆全文交给记忆整理者重写——合并同类项、删除过期与不合格条目、压缩冗余表述，不新增没有依据的事实。适合记忆出现重复/冗余，或结构损坏需要重建时使用。",
            category: "系统",
            defer: true,
        ),
        crate::tool_def!(
            "AskUser",
            desc: "运行期间向用户发起结构化选择题咨询并即时获取回复",
            hint: "ask user question clarify choice options interactive",
            schema_desc: "【运行期咨询工具】当执行或规划中遇到真实需求歧义、多方案分叉或缺少必要业务参数时调用，前端会弹出选择题咨询框（默认附带「其他」自填项）并暂停等待用户即时回复，拿到结果后在当前循环中继续执行。单次最多打包 1~5 道题，每题 2~6 个选项。注意：不替代 ProposePlan（整套复杂方案审批仍用 ProposePlan），也不要把能自行推断的小事拿来打扰用户。",
            props: {
                title: string => "可选：本次咨询卡片的简短标题（如「确认架构选型」）",
                questions: array items {
                    "type": "object",
                    "properties": {
                        "id": {"type": "string", "description": "可选：题目唯一标识（省略自动按 q1/q2 编号）"},
                        "header": {"type": "string", "description": "可选：短标签（2~6 字，多题时用于顶部切换标签）"},
                        "question": {"type": "string", "description": "必填：清晰的问题描述"},
                        "multi_select": {"type": "boolean", "description": "是否允许用户多选（默认 false 单选）"},
                        "allow_custom": {"type": "boolean", "description": "是否提供「其他」自填输入框（默认 true）"},
                        "options": {
                            "type": "array",
                            "description": "2~6 个候选项，可传对象 {label, description?, recommended?} 或纯字符串",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "label": {"type": "string", "description": "选项主文案"},
                                    "description": {"type": "string", "description": "可选：选项优缺点或补充说明"},
                                    "recommended": {"type": "boolean", "description": "是否为推荐选项"}
                                },
                                "required": ["label"]
                            }
                        }
                    },
                    "required": ["question", "options"]
                } => "必填：1~5 道结构化咨询问题",
            },
            required: ["questions"],
            category: "Agent 调度",
            defer: true,
            read_only: true,
            concurrency_safe: false,
        ),
        crate::tool_def!(
            "ProposePlan",
            desc: "提交复杂任务实施方案给用户审阅",
            hint: "propose plan review approval",
            schema_desc: "【方案审批工具】将实施方案提交给用户审阅。当面对复杂任务（涉及多步骤修改、架构变更等），必须使用此工具提交方案文档，等待用户确认后才能继续执行。方案内容使用 Markdown 格式。前端会以专门的预览面板展示方案，用户可以选择同意或拒绝。task_breakdown 字段用于结构化任务分解，每项包含 subject（任务名）、description（详情）、depends_on（前置任务序号数组，从1开始）、can_parallel_with（可并行任务序号数组）。",
            // 内容规范（必填项 / 推荐补充 / 字段格式）统一下沉到这里，提示词那边不再重复：
            // 从提示词搬来合并（2026-09-21）—— 原先提示词要求写 3 项、schema 要求写 7 项，
            // 模型看两处会得到两套冲突的要求。现取并集，以此处为唯一口径。
            props: {
                title: string => "方案标题",
                content: string => "方案正文（Markdown 格式）。必填：需求理解、变更范围、目录结构（新增/修改的文件，树形展示）、具体实现步骤、风险评估、任务拆分统计（任务数、阶段划分、预计耗时）、依赖关系图、并行执行策略。推荐补充（有则更好）：技术栈、API 设计、UI 路由结构、各任务的预计耗时/新增行数/复杂度、分波执行建议、并行收益估算、失败处理策略",
                task_breakdown: array items {
                    "type": "object",
                    "properties": {
                        "subject": {"type": "string", "description": "任务名。格式：#序号 任务描述。"},
                        "description": {"type": "string", "description": "任务详情，含验收口径；预计耗时如【5 min】建议写上。"},
                        "depends_on": {"type": "array", "items": {"type": "integer"}, "description": "前置任务序号数组（1-based），无则空数组。"},
                        "can_parallel_with": {"type": "array", "items": {"type": "integer"}, "description": "可并行任务序号数组（1-based），调度器无强依赖时可由 depends_on 推导。"}
                    },
                    "required": ["subject"]
                } => "【必填】结构化任务分解列表。审批通过后系统会据此自动创建任务图并驱动子 Agent 执行，不能省略——重点是拆得可执行、依赖清晰。",
            },
            required: ["title", "content", "task_breakdown"],
            category: "Agent 调度",
            defer: true,
        ),
        crate::tool_def!(
            "SwitchWorkMode",
            desc: "切换 Agent 工作模式",
            hint: "switch work mode edit plan",
            schema_desc: "切换 Agent 的工作模式，只支持 edit（编辑）和 plan（规划）。编辑模式下遇到复杂任务时，可切换到计划模式进行深度规划；规划完成后切回编辑模式执行。注意：权限档位（请求审批 / 帮我批准）由用户在界面上控制，不由本工具切换。此工具不影响用户类型（user/developer）。",
            props: {
                mode: string => "目标工作模式：edit（编辑）、plan（规划）",
                reason: string => "切换原因，会展示给用户",
            },
            required: ["mode", "reason"],
            category: "系统",
            defer: true,
            read_only: true,
            concurrency_safe: true,
        ),
        crate::tool_def!(
            "RunSubagent",
            desc: "产生具有干净上下文的子代理执行具体操作",
            hint: "task subagent delegate spawn worker",
            schema_desc: format!("【真正执行】产生一个具有干净上下文环境的子代理 (Subagent) 去实际执行探索或具体操作任务。适合单个临时委派；复杂任务应优先使用 CreateTask/UpdateTask 构建依赖图，再调用 RunSubagentsSequentially 统一调度，避免手动连续 RunSubagent 串行执行。使用 description 提供短活动标签，使用 prompt 提供完整任务说明，使用 subagent_type 选择专用代理。与父进程共享文件系统但不共享对话历史。可用 subagent_type:\n{}", AgentRegistry::global().prompt_listing()),
            props: {
                prompt: string => "要子代理完成的任务说明，越详细越好。包括你想要子代理返回什么数据。",
                description: string => "Short 3-8 word activity label shown in the UI, e.g. 'Review notebook edits'.",
                subagent_type: string enum expr AgentRegistry::global().available_types() => format!("Specialized agent profile. If omitted, uses general. Available profiles:\n{}", AgentRegistry::global().prompt_listing()),
                model: string => "Optional model id override for this subagent. If omitted, inherits the active main model or the agent definition default.",
                task_id: integer => "Optional persistent task id for scheduler/board integration.",
                label: string => "Deprecated alias for description; prefer description.",
                // 末句从提示词搬来（2026-09-21）：general 的 read_only_default 是 true，
                // 所以直调的通用子代理默认拿不到写工具 —— 想让它写文件/跑命令必须显式放权。
                // 这条不说清楚，模型会派一个"只读"子代理去改代码，然后困惑于它什么都改不了。
                read_only: boolean => "Optional permission override. If omitted, the selected subagent_type default is used. true filters out every tool whose registry metadata is not read-only; false still respects the selected agent allowlist/denylist. NOTE: the general profile defaults to read-only — if the subagent needs to write files or run commands, you must pass read_only: false explicitly.",
                skills: array items {"type": "string"} => "Optional list of skill names to make available to this subagent. Only specified skills will be injected into the subagent's context. If omitted, no skills are injected. Use GetToolCatalog to discover available skill names.",
            },
            required: ["prompt"],
            category: "Agent 调度",
            // 按需工具。曾长期是核心工具，理由是"run_subagent 的 future 不满足 Send，
            // 进 dispatch_tool_call 会编译失败（E0277）"（2026-09-20 的排查结论）——
            // 该结论是错的：本工程多处用 `JoinSet::spawn` / `tokio::spawn` 起子代理，
            // 二者都要求 `F: Send`（tokio/src/task/join_set.rs），而 run_subagent 一直被
            // 这样 spawn，从未有过编译问题。详见 core/tools/mod.rs 里 RunSubagent 分支的说明。
            //
            // 为什么必须退出核心集合：核心工具集要保持字节恒定（多厂商前缀缓存命中），
            // 而 RunSubagent 在 PLAN_BLOCKED_EXTRA 里——留在恒定集合里，等于让模型在
            // 规划模式下始终看得见一个"调用必被拦"的工具。它与 RunSubagentsSequentially
            // 同类，可见性口径必须一致。
            defer: true,
            concurrency_safe: true,
        ),
        crate::tool_def!(
            "RunSubagentsSequentially",
            desc: "启动任务调度器，根据依赖关系自动并行执行任务",
            hint: "run tasks scheduler execute parallel",
            schema_desc: "【任务调度器】启动自动任务调度。系统将根据任务依赖关系（blocked_by）自动执行：无依赖的任务并行运行，阻塞任务等待前置完成后自动启动。创建完所有任务和依赖关系后调用此工具一次性调度执行。不要用于简单启动项目/运行命令；这类任务应直接用 RunCommand（后台服务设 run_in_background=true）。若调度返回失败，禁止继续创建重复任务，应复用现有任务 ID 修复或报告阻塞。",
            category: "Agent 调度",
            defer: true,
        )
    }
}
