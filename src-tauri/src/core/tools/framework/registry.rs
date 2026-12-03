//! # registry.rs — 工具注册表
//!
//! 全局工具注册表，为每个工具提供统一的元数据 + JSON Schema 定义。
//! 各工具模块通过 `define_tools!` 宏注册自己的工具，tool_search 和路由层从 registry 查询。
//!
//! ## 关键导出
//! - `ToolDef`: 工具定义结构体（名称、描述、搜索提示、Schema、是否按需（`should_defer`）/只读/并发安全等）
//! - `ToolRegistry`: 全局注册表，支持按名称查找、核心/按需工具过滤、意图筛选
//! - `define_tools!`: 注册宏，自动将 ToolDef 列表注册到 registry
//!
//! ## 约束
//! - 注册表通过 `OnceLock` 懒初始化，全局唯一
//! - 保持插入顺序用于稳定输出
//! - 写操作工具（WriteFile, EditFile）设为按需工具，防止聊天模式下误操作
//! - 只读保护模式（work_mode = chat）下按元数据过滤工具目录：只放行只读工具 + 会话管理工具

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};

/// 工具定义：包含元数据和完整 JSON Schema
///
/// ## 写 description / schema 时的两条硬经验（2026-09-21 那次盘点整理）
///
/// ### 一、下沉有边界：区分「怎么用」和「何时用」
///
/// - **「怎么用」**（参数语义、适用边界、失败之后怎么办）→ 放进工具自己的 schema。
///   模型决定用这个工具时必然去查 schema，那时会看到。
/// - **「何时用 / 为什么用」**（工具选择引导、"遇到 X 就该用 Y"）→ **必须留在提示词**。
///   对按需工具尤其如此：它们的 schema 不进 `tools` 参数、平时根本不可见
///   （要 GetToolCatalog → DiscoverTools 才暴露），引导放进去等于永不生效。
///
/// ### 二、提到工具行为，就必须能在实现里指到对应代码
///
/// 对不上就是缺陷。上面那次盘点光在 ReadFile / RunCommand / StartBackgroundCommand
/// 三个工具上就撞出 5 条"文档与实现不符"，且分两种**相反**的形态：
///
/// - **文档说有、实现没有**：ReadFile「支持图片渲染」（图片本就在二进制黑名单里，
///   报错文案却建议"用 ReadFile 看图片" —— 建议自己被触发就证明文件已被拦下）、
///   ReadFile 的 `pages` 参数、并不存在的"数据库工具"、RunCommand 的 `dir`。
///   最阴险的是 `pages`：提示词与执行层报错**互相印证**一个假参数，
///   模型照做、失败、再照做，连纠错的机会都没有。
/// - **文档把模型引向做不到的方案**：StartBackgroundCommand 的 schema 原写
///   "推荐优先使用 RunCommand 的 run_in_background"，但后者固定在工作区根目录执行，
///   只有前者能用 `dir` 进子目录 —— 原句让模型去用一个做不到的替代品。
///
/// 两种形态的共同后果都是**模型试错循环**。
///
/// 现成护栏：`agent_registry.rs` 的
/// `every_tool_named_in_subagent_prompt_is_granted_or_explicitly_denied`
/// 断言 subagent.md 里点名的工具必须在子代理名单内。目前只覆盖那一个文件，
/// 主提示词（`base_*` / `mode/*`）还没有等价保护。
pub struct ToolDef {
    /// 工具唯一名称
    pub name: &'static str,
    /// 简述（用于完整 schema 描述 + DiscoverTools 搜索评分）
    pub description: &'static str,
    /// 搜索提示词（供 DiscoverTools 关键词匹配的补充短语）
    pub search_hint: &'static str,
    /// 完整 JSON Schema（符合 Anthropic tool_use 规范）
    pub schema: serde_json::Value,
    /// 工具分类（用于按需工具列表分组展示）
    pub category: &'static str,
    /// 是否按需加载（true = 需通过 DiscoverTools 获取后才能调用）。
    ///
    /// ## 命名分层（2026-09-21 定）
    ///
    /// **中文一律叫「按需工具」，只有英文标识符保留 `defer`**：
    ///
    /// - 中文改叫"按需"，是因为"延迟"是**机制视角**的词（首次不注入 schema、推迟加载）——
    ///   它准确，但传达不了用途：模型和用户在 `GetToolCatalog`、设置页上看到它，
    ///   不知道这类工具是干嘛的。"按需"说的是"用时才取，不占每轮请求"。
    /// - `should_defer` / `get_deferred_*` 这些**标识符**保留：defer 描述机制本身是准确的，
    ///   且改名要动 40 多个注册点，收益为零。
    ///
    /// 之所以连注释也统一成"按需"：留着两套叫法，读代码的人得在脑内维护
    /// "注释说延迟、界面说按需"的映射 —— 那本身就是负担。分层只保留在语言层面。
    pub should_defer: bool,
    /// 是否只读（read_only 子代理会过滤掉非只读工具）
    pub is_read_only: bool,
    /// 是否支持并发执行
    pub is_concurrency_safe: bool,
    /// 运行时是否启用
    pub is_enabled: bool,
}

/// 本会话启用的工具集合 —— 用户「工具开关」的**会话级快照**。
///
/// ## 为什么要快照，而不是每次直接读配置
///
/// 核心工具的 schema 会进请求体的 `tools` 参数，而它**必须会话内字节恒定**：
/// `tools` 排在 messages 之前，动一下后面全部历史缓存雪崩（OpenAI 那边还要求
/// 同一 thread 内 `tools` 绝对静态）。所以开关改完只对**新会话**生效 ——
/// 与 `system_prompt_cache` 是同一个道理、同一套约束。
///
/// ## 为什么它必须显式传进每个可见性判断
///
/// 现有的可见性判断是纯函数（意图 × 工作模式），加上开关后就多了第三个维度（会话）。
/// 项目有一条硬规约：**工具目录过滤与运行期校验必须走同一个 `is_available`**，
/// 否则会出现"目录里看不见、调用时又放行"的两套真相。所以 filter 不能藏在全局状态里
/// 让某些调用点绕过 —— 它必须作为参数出现在每个判断点上，**漏传会直接编译不过**，
/// 这正是我们要的：编译器替我们守着"没有第二套真相"。
#[derive(Debug, Clone, Default)]
pub struct ToolFilter {
    /// 被**禁用**的工具名。空集 = 全部启用，这是没有开关配置时的常态。
    ///
    /// 用 `Arc` 是为了让挂在 `SessionContext` 上的快照能被廉价克隆 ——
    /// 每轮构建请求都要用它，逐轮深拷贝一份 HashSet 不值得。
    disabled: Arc<HashSet<String>>,
}

impl ToolFilter {
    /// 从「工具名 → 是否启用」的配置构造。
    ///
    /// 只收集**被显式关掉的**名字 —— 未出现的默认为启用，这样将来新增工具
    /// 不必回头改配置文件（与技能开关同构）。
    pub fn from_states(states: &HashMap<String, bool>) -> Self {
        Self {
            disabled: Arc::new(
                states
                    .iter()
                    .filter(|(_, enabled)| !**enabled)
                    .map(|(name, _)| name.clone())
                    .collect(),
            ),
        }
    }

    /// 全部启用。
    ///
    /// 给两类路径用：测试；以及确实没有会话上下文的场合（如设置页的提示词预览）。
    /// ⚠️ 生产路径不要图省事用它 —— 那等于静默绕过用户的开关。
    pub fn allow_all() -> Self {
        Self::default()
    }

    pub fn is_enabled(&self, tool_name: &str) -> bool {
        !self.disabled.contains(tool_name)
    }

    /// 被禁用的工具名（供设置页回显与测试断言）。
    pub fn disabled_names(&self) -> Vec<&str> {
        self.disabled.iter().map(|name| name.as_str()).collect()
    }
}

/// 全局工具注册表（懒初始化）
static TOOL_REGISTRY: OnceLock<ToolRegistry> = OnceLock::new();

pub struct ToolRegistry {
    tools: HashMap<&'static str, ToolDef>,
    /// 保持插入顺序用于稳定输出
    insertion_order: Vec<&'static str>,
}

impl ToolRegistry {
    /// 获取全局注册表
    pub fn global() -> &'static ToolRegistry {
        TOOL_REGISTRY.get_or_init(|| {
            let mut registry = ToolRegistry {
                tools: HashMap::new(),
                insertion_order: Vec::new(),
            };
            // 各模块注册自己的工具（渐进迁移，已迁移的模块在此注册）
            crate::core::tools::task_tools::register_tools(&mut registry);
            crate::core::tools::file_tools::register_tools(&mut registry);
            crate::core::tools::lsp_tools::register_tools(&mut registry);
            crate::core::tools::notebook_tools::register_tools(&mut registry);
            crate::core::tools::search_tools::register_tools(&mut registry);
            crate::core::tools::shell_tools::register_tools(&mut registry);
            crate::core::tools::system_tools::register_tools(&mut registry);
            crate::core::tools::agent_tools::register_tools(&mut registry);
            super::tool_search::register_tools(&mut registry);
            registry
        })
    }

    /// 注册一个工具
    pub fn register(&mut self, tool: ToolDef) {
        if !self.tools.contains_key(tool.name) {
            self.insertion_order.push(tool.name);
        }
        self.tools.insert(tool.name, tool);
    }

    /// 按名称查找工具
    pub fn get(&self, name: &str) -> Option<&ToolDef> {
        self.tools.get(name)
    }

    /// 所有已注册且启用的工具名（保持插入顺序）。
    ///
    /// 用途：权限策略表要做"防漏"检查——新工具没登记分类时让测试直接失败。
    pub fn all_tool_names(&self) -> Vec<&'static str> {
        self.insertion_order
            .iter()
            .filter_map(|name| self.tools.get(name))
            .filter(|t| t.is_enabled)
            .map(|t| t.name)
            .collect()
    }

    /// 获取核心工具定义（should_defer == false && is_enabled && 用户开关放行）。
    ///
    /// 这是**模型能看到哪些核心工具的唯一出口** —— 它直接决定请求体的 `tools` 参数。
    /// filter 漏在这里的后果最严重：关掉的工具照样常驻 schema，而且因为 schema 恒定，
    /// 它会一直躺着直到用户重启——用户会以为开关坏了。
    pub fn get_core_definitions(&self, filter: &ToolFilter) -> Vec<serde_json::Value> {
        self.insertion_order
            .iter()
            .filter_map(|name| self.tools.get(name))
            .filter(|t| !t.should_defer && t.is_enabled && filter.is_enabled(t.name))
            .map(|t| t.schema.clone())
            .collect()
    }

    /// 获取按需工具列表 (name, description)，按意图 + 工作模式筛选
    pub fn get_deferred_list(
        &self,
        intent: &str,
        work_mode: &str,
        filter: &ToolFilter,
    ) -> Vec<(&'static str, &'static str)> {
        self.insertion_order
            .iter()
            .filter_map(|name| self.tools.get(name))
            .filter(|t| t.should_defer && t.is_enabled)
            .filter(|t| Self::is_available(t, intent, work_mode, filter))
            .map(|t| (t.name, t.description))
            .collect()
    }

    /// 获取按需工具搜索索引 (name, description, search_hint)，按意图 + 工作模式筛选
    pub fn get_deferred_search_entries(
        &self,
        intent: &str,
        work_mode: &str,
        filter: &ToolFilter,
    ) -> Vec<(&'static str, &'static str, &'static str)> {
        self.insertion_order
            .iter()
            .filter_map(|name| self.tools.get(name))
            .filter(|t| t.should_defer && t.is_enabled)
            .filter(|t| Self::is_available(t, intent, work_mode, filter))
            .map(|t| (t.name, t.description, t.search_hint))
            .collect()
    }

    /// 获取按需工具的完整 Schema。
    ///
    /// 也必须过 filter：DiscoverTools 支持按名字精确取 schema，这里不拦的话，
    /// 模型凭记忆直接 `select:那个被关掉的工具` 就能把它的完整定义捞出来。
    pub fn get_deferred_full_schema(
        &self,
        name: &str,
        filter: &ToolFilter,
    ) -> Option<serde_json::Value> {
        self.tools
            .get(name)
            .filter(|t| t.should_defer && t.is_enabled && filter.is_enabled(t.name))
            .map(|t| t.schema.clone())
    }

    /// 获取所有按需工具的名称列表（用于 search 时的全量展示）
    pub fn get_all_deferred_names(
        &self,
        intent: &str,
        work_mode: &str,
        filter: &ToolFilter,
    ) -> Vec<&'static str> {
        self.insertion_order
            .iter()
            .filter_map(|name| self.tools.get(name))
            .filter(|t| t.should_defer && t.is_enabled)
            .filter(|t| Self::is_available(t, intent, work_mode, filter))
            .map(|t| t.name)
            .collect()
    }

    /// 获取按需工具分组（按 category），保持插入顺序，按意图 + 工作模式筛选
    pub fn get_deferred_by_category(
        &self,
        intent: &str,
        work_mode: &str,
        filter: &ToolFilter,
    ) -> Vec<(&'static str, Vec<&'static str>)> {
        let mut groups: Vec<(&'static str, Vec<&'static str>)> = Vec::new();
        for name in &self.insertion_order {
            if let Some(t) = self.tools.get(name) {
                if t.should_defer
                    && t.is_enabled
                    && Self::is_available(t, intent, work_mode, filter)
                {
                    let cat = if t.category.is_empty() {
                        "其他"
                    } else {
                        t.category
                    };
                    if let Some((_, names)) = groups.iter_mut().find(|(c, _)| *c == cat) {
                        names.push(t.name);
                    } else {
                        groups.push((cat, vec![t.name]));
                    }
                }
            }
        }
        groups
    }

    /// 获取可写工具名列表（供子代理 read_only 模式过滤）
    pub fn get_writable_tools(&self) -> Vec<&'static str> {
        self.insertion_order
            .iter()
            .filter_map(|name| self.tools.get(name))
            .filter(|t| !t.is_read_only && t.is_enabled)
            .map(|t| t.name)
            .collect()
    }

    /// 按意图过滤工具可用性
    pub fn is_available_for_intent(tool: &ToolDef, intent: &str) -> bool {
        match intent {
            "CHAT" => false,
            "QUESTION" => {
                // 记忆查询只允许文件读取和会话管理
                matches!(
                    tool.name,
                    "ReadFile" | "CompactConversation" | "ConsolidateMemory"
                )
            }
            "SUBAGENT" => {
                // 子代理只能执行具体操作，不能调用主控/调度/会话管理工具
                !matches!(
                    tool.name,
                    // 子代理控制
                    "RunSubagent"
                        | "RunSubagentsSequentially"
                        // 任务编排（主Agent 管理）
                        | "CreateTask"
                        | "UpdateTask"
                        | "DeleteTask"
                        | "ListTasks"
                        | "GetTask"
                        | "SummarizeTasks"
                        // 会话管理
                        | "SwitchWorkMode"
                        | "UpdateTodos"
                        // 待办清单读取：与 UpdateTodos 同属主 Agent 会话级进度，
                        // 子代理没有可恢复的主 Agent 清单，读到的只会是别人的进度
                        | "GetTodos"
                        | "CompactConversation"
                        | "ConsolidateMemory"
                        // 后台任务检查（启动入口已并入 RunCommand；子代理的后台禁令
                        // 由 tools::subagent_background_block_message 在分发层按入参拦截）
                        | "CheckBackgroundCommand"
                        // MCP 资源与连接工具：第一期子代理一律禁用 MCP 能力
                        | "ConnectMcpServer"
                        | "ListMcpResources"
                        | "ReadMcpResource"
                )
            }
            _ => true, // PROJECT_ACTION
        }
    }

    /// 会改变文件系统/进程状态的工具（唯一一份定义，`tools::is_write_tool` 也复用这里）。
    ///
    /// 这份名单以前只存在于 tools/mod.rs 的运行期兜底里，导致"工具目录"与"运行期拦截"
    /// 是两套判据：规划模式下目录里看得见 WriteFile，调用时才被拦。现在统一到注册表，
    /// 目录过滤 / 搜索 / 执行 / 能力清单都由它推导。
    pub const WRITE_TOOLS: &'static [&'static str] = &[
        "WriteFile",
        "EditFile",
        "DeleteFile",
        "RenameFile",
        "ApplyPatch",
        "RunCommand",
        "EditNotebook",
    ];

    /// 是否为写操作工具（按唯一名单判定）
    pub fn is_write_tool_name(name: &str) -> bool {
        Self::WRITE_TOOLS.contains(&name)
    }

    /// 规划模式下**额外**不可用的工具（`WRITE_TOOLS` 之外那部分）。
    ///
    /// 为什么不能只拦 `WRITE_TOOLS`：规划模式的语义是"只探索、提方案"，但下面这两个
    /// 工具都绕得过那份名单，等于给模型留了改文件的暗道——
    /// - `RunSubagent`：子代理内层固定以 `edit` 模式运行，写工具对它全量可见；
    /// - `RunSubagentsSequentially`：调度器派子代理时 `read_only` 参数恒为 `false`。
    ///
    /// 注意 `RunSubagent` 的 `read_only` 是**模型可控入参**：光靠"默认只读"拦不住，
    /// 必须在这一层把工具整个收走。
    /// （原第三项 `SetWorkspace` 已随工具退役移出，见 `system_tools/mod.rs` 模块注释。）
    ///
    /// 这两个都是**按需工具**，所以这份名单的作用不止运行期拦截：[`Self::is_available`]
    /// 同时用它过滤工具目录（GetToolCatalog / DiscoverTools），规划模式下它们从目录里
    /// 直接消失——这就是"规划模式看不见派子代理"的实现方式（2026-09-21 RunSubagent
    /// 从核心工具降级为按需工具之后；此前它的 schema 常驻 tools 参数，规划模式一直看得见）。
    pub const PLAN_BLOCKED_EXTRA: &'static [&'static str] = &[
        "RunSubagent",
        "RunSubagentsSequentially",
        "ConnectMcpServer",
        "ListMcpResources",
        "ReadMcpResource",
    ];

    /// 规划模式下这个工具名是否不可用（写工具 + [`Self::PLAN_BLOCKED_EXTRA`]）。
    ///
    /// **唯一口径**：工具目录过滤（[`Self::is_available`]）与运行期兜底
    /// （`tools::should_block_write_tool`）都调用这里，避免"目录里看不见、调用时又放行"。
    pub fn is_blocked_in_plan_mode(name: &str) -> bool {
        Self::is_write_tool_name(name) || Self::PLAN_BLOCKED_EXTRA.contains(&name)
    }

    /// 工具可用性判定（意图 + 工作模式）。
    ///
    /// 这是工具目录过滤与运行时校验的**唯一口径**：
    /// 目录里看不见的工具，调用时也一定被拦下。
    ///
    /// 判据有三层，顺序即优先级：
    /// 1. **用户开关**（`filter`）—— 最硬的一层，关掉就是彻底不可见；
    /// 2. 意图（CHAT 全禁 / QUESTION 只放行只读）；
    /// 3. 工作模式（规划模式下拦写工具与派子代理）。
    pub fn is_available(
        tool: &ToolDef,
        intent: &str,
        work_mode: &str,
        filter: &ToolFilter,
    ) -> bool {
        if !filter.is_enabled(tool.name) {
            return false;
        }
        if !Self::is_available_for_intent(tool, intent) {
            return false;
        }
        // 规划模式：只探索 + 提交方案，写操作必须切回编辑模式
        if work_mode == "plan" {
            return !Self::is_blocked_in_plan_mode(tool.name);
        }
        true
    }
}

/// 注册宏：自动将 ToolDef 列表注册到 registry
///
/// 用法：
/// ```rust,ignore
/// crate::define_tools! {
///     pub fn register_tools(registry) {
///         ToolDef { name: "CreateTask", ... },
///         ToolDef { name: "UpdateTask", ... },
///     }
/// }
/// ```
#[macro_export]
macro_rules! tool_def {
    (
        $name:expr,
        desc: $desc:expr,
        hint: $hint:expr,
        schema_desc: $schema_desc:expr,
        $( props: {
            $( $prop_name:ident : $prop_type:ident $(items $items_tt:tt)? $(enum expr $enum_expr:expr)? => $prop_desc:expr ),* $(,)?
        }, )?
        $( required: $required:expr, )?
        $( category: $category:expr, )?
        $( defer: $defer:expr, )?
        $( read_only: $read_only:expr, )?
        $( concurrency_safe: $concurrency_safe:expr $(,)? )?
    ) => {{
        #![allow(unused_mut, unused_assignments)]
        let mut props_map = serde_json::Map::new();
        $(
            $(
                let mut prop_schema = serde_json::json!({
                    "type": stringify!($prop_type),
                    "description": $prop_desc,
                });
                $(
                    prop_schema.as_object_mut().unwrap().insert("enum".to_string(), serde_json::json!($enum_expr));
                )?
                $(
                    prop_schema.as_object_mut().unwrap().insert("items".to_string(), serde_json::json!($items_tt));
                )?
                props_map.insert(stringify!($prop_name).to_string(), prop_schema);
            )*
        )?
        let mut required_fields = serde_json::json!([]);
        $( required_fields = serde_json::json!($required); )?
        let schema = serde_json::json!({
            "name": $name,
            "description": $schema_desc,
            "input_schema": {
                "type": "object",
                "properties": props_map,
                "required": required_fields
            }
        });

        let mut should_defer = false;
        $( should_defer = $defer; )?
        let mut is_read_only = false;
        $( is_read_only = $read_only; )?
        let mut is_concurrency_safe = false;
        $( is_concurrency_safe = $concurrency_safe; )?
        let mut category = "";
        $( category = $category; )?

        $crate::core::tools::framework::registry::ToolDef {
            name: $name,
            description: $desc,
            search_hint: $hint,
            category,
            schema,
            should_defer,
            is_read_only,
            is_concurrency_safe,
            is_enabled: true,
        }
    }};
}

// 定义工具注册函数
#[macro_export]
macro_rules! define_tools {
    (pub fn register_tools($registry:ident) { $($tool:expr),* $(,)? }) => {
        pub fn register_tools($registry: &mut $crate::core::tools::framework::registry::ToolRegistry) {
            $($registry.register($tool);)*
        }
    };
}

#[cfg(test)]
mod tool_filter_tests {
    //! 工具开关（`ToolFilter`）的效力测试。
    //!
    //! 用户关掉一个工具后，它必须从**每一条**可见路径上消失 —— 核心 schema 出口、
    //! 按需工具目录、搜索索引、按名字精确取 schema。少堵一条，模型就能绕过开关拿到
    //! 那个工具的完整定义（对"两套真相"的警惕见 `is_available` 的文档注释）。

    use super::{ToolFilter, ToolRegistry};
    use std::collections::HashMap;

    fn states(pairs: &[(&str, bool)]) -> HashMap<String, bool> {
        pairs
            .iter()
            .map(|(name, on)| (name.to_string(), *on))
            .collect()
    }

    fn names(defs: &[serde_json::Value]) -> Vec<String> {
        defs.iter()
            .filter_map(|d| d["name"].as_str().map(str::to_string))
            .collect()
    }

    /// 空配置 = 全部启用
    #[test]
    fn empty_config_enables_everything() {
        let filter = ToolFilter::from_states(&HashMap::new());
        assert!(filter.is_enabled("ReadFile"));
        assert!(filter.is_enabled("WriteFile"));
    }

    /// 只收集**被显式关掉**的；显式打开的不进禁用集，未记录的照样启用
    #[test]
    fn only_explicitly_disabled_are_collected() {
        let filter = ToolFilter::from_states(&states(&[("RunCommand", false), ("ReadFile", true)]));
        assert!(!filter.is_enabled("RunCommand"));
        assert!(filter.is_enabled("ReadFile"), "显式打开的当然要放行");
        assert!(filter.is_enabled("SearchRepo"), "没出现在配置里的默认启用");
        assert_eq!(filter.disabled_names(), vec!["RunCommand"]);
    }

    /// 关掉的核心工具必须从「模型能看到的 schema」里消失 ——
    /// 这条出口直接决定请求体的 `tools` 参数。
    #[test]
    fn disabled_core_tool_leaves_the_tools_payload() {
        let registry = ToolRegistry::global();
        let before = names(&registry.get_core_definitions(&ToolFilter::allow_all()));
        assert!(
            before.contains(&"ReadFile".to_string()),
            "前置：默认应包含 ReadFile"
        );

        let filter = ToolFilter::from_states(&states(&[("ReadFile", false)]));
        let after = names(&registry.get_core_definitions(&filter));
        assert!(
            !after.contains(&"ReadFile".to_string()),
            "关掉的工具不该还留在 tools 参数里"
        );
        assert!(
            after.contains(&"RunCommand".to_string()),
            "别的工具不该受牵连"
        );
    }

    /// 关掉的按需工具必须在**四条**路径上都查不到 —— 少堵一条，模型仍能拿到它的 schema。
    #[test]
    fn disabled_deferred_tool_is_invisible_on_every_path() {
        let registry = ToolRegistry::global();
        let filter = ToolFilter::from_states(&states(&[("EditNotebook", false)]));

        assert!(
            !registry
                .get_deferred_list("PROJECT_ACTION", "edit", &filter)
                .iter()
                .any(|(name, _)| *name == "EditNotebook"),
            "GetToolCatalog 的目录里不该出现"
        );
        assert!(
            !registry
                .get_deferred_search_entries("PROJECT_ACTION", "edit", &filter)
                .iter()
                .any(|(name, _, _)| *name == "EditNotebook"),
            "DiscoverTools 的搜索索引里不该出现"
        );
        assert!(
            !registry
                .get_all_deferred_names("PROJECT_ACTION", "edit", &filter)
                .contains(&"EditNotebook"),
            "全量名单里不该出现"
        );
        assert!(
            registry
                .get_deferred_full_schema("EditNotebook", &filter)
                .is_none(),
            "按名字精确取 schema 也必须拿不到 —— 否则模型凭记忆 select: 一下就绕过去了"
        );
    }

    /// 用户开关是**最硬**的一层：不接受"目录里看不见、但调用时放行"
    #[test]
    fn disabled_tool_fails_is_available() {
        let registry = ToolRegistry::global();
        let def = registry.get("ReadFile").expect("ReadFile 必须已注册");
        assert!(ToolRegistry::is_available(
            def,
            "PROJECT_ACTION",
            "edit",
            &ToolFilter::allow_all()
        ));

        let filter = ToolFilter::from_states(&states(&[("ReadFile", false)]));
        assert!(!ToolRegistry::is_available(
            def,
            "PROJECT_ACTION",
            "edit",
            &filter
        ));
    }

    /// MCP 连接与资源工具在规划模式和子代理中一律禁用，仅在主代理编辑模式可用
    #[test]
    fn mcp_deferred_tools_are_blocked_in_plan_and_subagent_modes() {
        let registry = ToolRegistry::global();
        let allow_all = ToolFilter::allow_all();

        for name in ["ConnectMcpServer", "ListMcpResources", "ReadMcpResource"] {
            let def = registry
                .get(name)
                .unwrap_or_else(|| panic!("工具 {} 必须已注册", name));
            assert!(def.should_defer, "{} 应为按需工具", name);
            assert!(
                ToolRegistry::is_available(def, "PROJECT_ACTION", "edit", &allow_all),
                "{} 在主代理编辑模式下应可用",
                name
            );
            assert!(
                !ToolRegistry::is_available(def, "PROJECT_ACTION", "plan", &allow_all),
                "{} 在规划模式下必须禁用",
                name
            );
            assert!(
                !ToolRegistry::is_available(def, "SUBAGENT", "edit", &allow_all),
                "{} 在子代理中必须禁用",
                name
            );
        }
    }

    /// ViewSessionImage 为只读按需工具，规划模式与编辑模式均应可用，且归类为 ReadOnly
    #[test]
    fn view_session_image_is_readonly_deferred_and_available_in_plan_and_edit() {
        use crate::core::tools::framework::policy::{self, ToolClass};

        let registry = ToolRegistry::global();
        let allow_all = ToolFilter::allow_all();
        let def = registry
            .get("ViewSessionImage")
            .expect("ViewSessionImage 必须已注册");

        assert!(def.should_defer, "ViewSessionImage 应为按需工具");
        assert!(def.is_read_only, "ViewSessionImage 应标记为只读");
        assert!(ToolRegistry::is_available(
            def,
            "PROJECT_ACTION",
            "edit",
            &allow_all
        ));
        assert!(ToolRegistry::is_available(
            def,
            "PROJECT_ACTION",
            "plan",
            &allow_all
        ));
        assert_eq!(
            policy::policy_for("ViewSessionImage").map(|p| p.class),
            Some(ToolClass::ReadOnly)
        );
        assert_eq!(
            policy::policy_for("ListMcpResources").map(|p| p.class),
            Some(ToolClass::ReadOnly)
        );
        assert_eq!(
            policy::policy_for("ReadMcpResource").map(|p| p.class),
            Some(ToolClass::ReadOnly)
        );
        assert_eq!(
            policy::policy_for("ConnectMcpServer").map(|p| p.class),
            Some(ToolClass::ExternalService)
        );
    }
}
