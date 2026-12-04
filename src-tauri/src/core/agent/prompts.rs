//! # prompts.rs — 双语系统提示词模块（zh / en）
//!
//! 定义主 Agent、子代理、动态模式规则与后台辅助 Agent（记忆整理、反思审查）的系统提示词。
//! 提示词按三级分层（P0 / P1 / P2），各模块贡献规则，组装函数按级别排序渲染为 Markdown。
//!
//! ## 双语维护铁律（详细清单见 `prompts/README.md`）
//! - 所有内置提示词、强类型短标签（`strings.json`）、多行拼装模板（`templates/`）与后台提示词
//!   （`internal/`）均按 `prompts/zh/` 与 `prompts/en/` 1:1 镜像存放，经 `include_str!()` 编译期嵌入。
//! - **修改任意一条中文提示词或模板时，必须同步更新英文版（反之亦然）**，避免双语行为漂移。
//! - 磁盘用户覆盖按语言隔离于 `data/prompts/{zh,en}/<path>`（含各自 `.baseline.json`），
//!   仅个人开发规范 `data/prompts/custom_rules.md` 保留在根目录跨语言共享。

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

// ── 系统提示词运行期语言（中 / 英） ──

/// 系统提示词生效语言（运行态二值：中文 / 英文）。
///
/// 设置态 `UiPreferences.prompt_language` 是三值（`"auto"` / `"zh"` / `"en"`），
/// 通过 [`PromptLang::resolve`] 结合界面 `locale` 收敛为本枚举：
/// - 界面语言以 `zh` 开头（如 `zh-CN`）→ `Zh`；
/// - 英文及其他语种 → `En`。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PromptLang {
    Zh,
    En,
}

impl PromptLang {
    /// 全量受支持语言清单（供单测做 1:1 对称性守卫遍历）
    pub const ALL: [PromptLang; 2] = [PromptLang::Zh, PromptLang::En];

    /// 跨端 / 磁盘目录名 / SQLite 落库值（固定小写 `"zh"` / `"en"`）
    pub fn as_str(self) -> &'static str {
        match self {
            PromptLang::Zh => "zh",
            PromptLang::En => "en",
        }
    }

    /// 严格解析显式语言参数（`"zh"` / `"en"`），非法或 `"auto"` 返回 `None`
    pub fn try_parse(raw: &str) -> Option<Self> {
        let lower = raw.trim().to_ascii_lowercase();
        if lower == "zh" || lower.starts_with("zh-") || lower.starts_with("zh_") {
            Some(PromptLang::Zh)
        } else if lower == "en" || lower.starts_with("en-") || lower.starts_with("en_") {
            Some(PromptLang::En)
        } else {
            None
        }
    }

    /// 宽松解析（用于从 DB 恢复已落库的 `prompt_lang`，异常值兜底为 `Zh`）
    pub fn parse(raw: &str) -> Self {
        Self::try_parse(raw).unwrap_or(PromptLang::Zh)
    }

    /// 由设置态 `prompt_language`（`"auto" | "zh" | "en"`）+ 界面 `locale` 解析生效语言
    pub fn resolve(mode: &str, app_locale: &str) -> Self {
        match mode.trim().to_ascii_lowercase().as_str() {
            "zh" => PromptLang::Zh,
            "en" => PromptLang::En,
            _ => {
                if app_locale.trim().to_ascii_lowercase().starts_with("zh") {
                    PromptLang::Zh
                } else {
                    PromptLang::En
                }
            }
        }
    }

    /// 读取当前磁盘偏好解析生效的系统提示词语言（供新会话初始化与后台任务调用）
    pub fn from_current_preferences() -> Self {
        let prefs = crate::infra::config::app_config::read_file().ui_preferences;
        Self::resolve(&prefs.prompt_language, &prefs.locale)
    }
}

/// 面向大模型的强类型短标签表（编译期从 `prompts/{zh,en}/strings.json` 反序列化）。
///
/// 相当于 Java 里的强类型配置 POJO：`deny_unknown_fields` 搭配单测保证中英两份 JSON
/// 零漏字段、零拼写错、零废弃残留，无需引入第三方 i18n crate。
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PromptStrings {
    pub level_p0_header: String,
    pub level_p1_header: String,
    pub level_p2_header: String,
    pub rule_base: String,
    pub rule_write_discipline: String,
    pub rule_write_and_shell: String,
    pub rule_audience_user: String,
    pub rule_audience_developer: String,
    pub rule_personal_rules: String,
    pub rule_project_guide: String,
    pub rule_context_snapshot: String,
    pub rule_sandbox: String,
    pub rule_workdir: String,
    pub rule_os_env: String,
    pub rule_subagent_core: String,
    pub subagent_sandbox_line: String,
    pub dynamic_turn_mode_prefix: String,
    pub project_guide_missing_notice: String,
    pub cap_available: String,
    pub cap_unavailable: String,
    pub cap_delegate_full: String,
    pub cap_delegate_readonly: String,
}

static STRINGS_ZH: OnceLock<PromptStrings> = OnceLock::new();
static STRINGS_EN: OnceLock<PromptStrings> = OnceLock::new();

/// 获取指定语言的强类型短标签表（全局懒初始化单例，仅首次解析 JSON）
pub fn prompt_strings(lang: PromptLang) -> &'static PromptStrings {
    match lang {
        PromptLang::Zh => STRINGS_ZH.get_or_init(|| {
            serde_json::from_str(include_str!("prompts/zh/strings.json"))
                .expect("prompts/zh/strings.json 必须合法且字段完整")
        }),
        PromptLang::En => STRINGS_EN.get_or_init(|| {
            serde_json::from_str(include_str!("prompts/en/strings.json"))
                .expect("prompts/en/strings.json 必须合法且字段完整")
        }),
    }
}

// ── 提示词文件注册表（唯一事实源）──
//
// 提示词文件的元数据清单（14 个内置 + 1 个可选的个人规则），服务于设置页的「提示词」可视化编辑：
// - 列表展示、分类分组、生效语义标注都以本表为准，**不扫描任何目录**；
// - `path` 映射到分语言磁盘覆盖路径 `data/prompts/{zh,en}/<path>`（个人规则 `custom_rules.md`
//   除外，直接落根目录 `data/prompts/custom_rules.md` 跨语言共享）与编译期内嵌路径
//   `src/core/agent/prompts/{zh,en}/<path>`；
// - 分类是显式字段，不从文件夹路径派生——路径是源码组织概念，分类是 UI 语义，
//   今天对齐但解耦（挪文件夹不动 UI 分组）。
//
// 双语维护约定（改任意规则必须中英双语同步，详见 `prompts/README.md`）：
// - 仅改内容：同步修改 `prompts/zh/<path>` 与 `prompts/en/<path>`；
// - 新增/删除内置文件：同步更新四处——
//   1. `prompts/zh/<path>` 与 `prompts/en/<path>` 两份 .md 本体；
//   2. 本文件 `PROMPT_FILES` 注册表；
//   3. 本文件 `embedded_prompt_for()` 的 `Zh` / `En` 双臂；
//   4. 前端 `src/locales/{zh-CN,en-US}.json` 里的 `settings.prompts.files.<key>`；
// - 漏改任意语言文件或查表臂会被 `all_prompt_files_exist` / `registry_embedded_not_empty` 立即拦下；
// - 可选文件（optional = true）没有出厂 md：只登记本表 + `embedded_prompt_for` 的空臂。

/// UI 分组（与设置页左侧列表一致）
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PromptCategory {
    /// 基础规则（全进 system）
    Base,
    /// 回复风格（按 audience 二选一进 system）
    Audience,
    /// 工作模式（进动态上下文，按会话模式二选一，下轮生效）
    Mode,
    /// 系统环境（按编译目标选一个进 system）
    Os,
    /// 子代理
    Subagent,
    /// 用户个人规则（跨项目；可选文件，没有出厂默认）
    Personal,
}

impl PromptCategory {
    pub fn as_str(&self) -> &'static str {
        match self {
            PromptCategory::Base => "base",
            PromptCategory::Audience => "audience",
            PromptCategory::Mode => "mode",
            PromptCategory::Os => "os",
            PromptCategory::Subagent => "subagent",
            PromptCategory::Personal => "personal",
        }
    }
}

pub struct PromptFileMeta {
    /// 相对 prompts/ 的路径（如 "audience/user.md"）
    pub path: &'static str,
    /// UI 显示名
    pub display_name: &'static str,
    /// 一句话用途
    pub description: &'static str,
    pub category: PromptCategory,
    /// true = 进 system（会话内字节恒定，改动只对新会话生效）；
    /// false = 进动态上下文（每轮重发，改动下一轮即生效）。
    pub goes_into_system: bool,
    /// true = 可选文件：没有出厂默认内容（纯用户文件），磁盘缺失/为空时整段不注入。
    /// 现有内置提示词都是 false；目前只有 custom_rules.md 是 true。
    pub optional: bool,
}

pub const PROMPT_FILES: &[PromptFileMeta] = &[
    PromptFileMeta {
        path: "custom_rules.md",
        display_name: "个人开发规范",
        description: "跨项目生效的用户自定义规则；没有出厂默认，内容为空时不注入",
        category: PromptCategory::Personal,
        goes_into_system: true,
        optional: true,
    },
    PromptFileMeta {
        path: "base_p0.md",
        display_name: "基础规则",
        description: "违反即出事故的硬禁令：权限纪律、工具调用格式、禁止读二进制/依赖目录",
        category: PromptCategory::Base,
        goes_into_system: true,
        optional: false,
    },
    PromptFileMeta {
        path: "base_p0_write.md",
        display_name: "编辑与审批纪律",
        description: "改动范围、遵循现有风格、复杂任务先出方案等写操作硬纪律",
        category: PromptCategory::Base,
        goes_into_system: true,
        optional: false,
    },
    PromptFileMeta {
        path: "base_p1.md",
        display_name: "探索工具选择",
        description: "文件探索的工具优先级：FindFiles → SearchRepo → SymbolSearch → ReadFile",
        category: PromptCategory::Base,
        goes_into_system: true,
        optional: false,
    },
    PromptFileMeta {
        path: "base_p1_write.md",
        display_name: "写操作与命令执行",
        description: "EditFile/WriteFile/ApplyPatch 的选择原则、启动服务、任务编排指南",
        category: PromptCategory::Base,
        goes_into_system: true,
        optional: false,
    },
    PromptFileMeta {
        path: "base_p2.md",
        display_name: "信息获取原则",
        description: "渐进式探索：不自动深入、不过度操作",
        category: PromptCategory::Base,
        goes_into_system: true,
        optional: false,
    },
    PromptFileMeta {
        path: "audience/user.md",
        display_name: "回复风格 — 普通用户",
        description: "面向普通用户的措辞与详略（与开发者版二选一注入）",
        category: PromptCategory::Audience,
        goes_into_system: true,
        optional: false,
    },
    PromptFileMeta {
        path: "audience/developer.md",
        display_name: "回复风格 — 开发者",
        description: "面向开发者的专业措辞（与普通用户版二选一注入）",
        category: PromptCategory::Audience,
        goes_into_system: true,
        optional: false,
    },
    PromptFileMeta {
        path: "mode/edit.md",
        display_name: "编辑模式规则",
        description: "编辑模式的行为规范（进动态上下文，改动下一轮即生效）",
        category: PromptCategory::Mode,
        goes_into_system: false,
        optional: false,
    },
    PromptFileMeta {
        path: "mode/plan.md",
        display_name: "规划模式规则",
        description: "规划模式的行为规范（进动态上下文，改动下一轮即生效）",
        category: PromptCategory::Mode,
        goes_into_system: false,
        optional: false,
    },
    PromptFileMeta {
        path: "os/windows.md",
        display_name: "系统环境 — Windows",
        description: "PowerShell 5.1 语法约束（Windows 未启用 Git Bash 时注入）",
        category: PromptCategory::Os,
        goes_into_system: true,
        optional: false,
    },
    PromptFileMeta {
        path: "os/windows-bash.md",
        display_name: "系统环境 — Windows（Git Bash）",
        description: "Git Bash / POSIX 语法约束（Windows 上启用 Git Bash 执行模式时注入）",
        category: PromptCategory::Os,
        goes_into_system: true,
        optional: false,
    },
    PromptFileMeta {
        path: "os/macos.md",
        display_name: "系统环境 — macOS",
        description: "macOS/zsh 环境说明（OS 规则按目标平台与执行方言选一个注入）",
        category: PromptCategory::Os,
        goes_into_system: true,
        optional: false,
    },
    PromptFileMeta {
        path: "os/linux.md",
        display_name: "系统环境 — Linux",
        description: "Linux/bash 环境说明（三个平台按编译目标选一个注入）",
        category: PromptCategory::Os,
        goes_into_system: true,
        optional: false,
    },
    PromptFileMeta {
        path: "subagent.md",
        display_name: "子代理核心规则",
        description: "子代理的工具调用格式、验证纪律、禁止事项",
        category: PromptCategory::Subagent,
        goes_into_system: true,
        optional: false,
    },
];

/// path 是否在注册表中（防路径穿越的唯一闸门）。
pub fn is_registered_prompt(path: &str) -> bool {
    PROMPT_FILES.iter().any(|m| m.path == path)
}

/// 判断注册项是否为全局跨语言可选文件（如 `custom_rules.md`，无内置默认且不按语言拆分目录）
pub fn is_optional_prompt(path: &str) -> bool {
    PROMPT_FILES.iter().any(|m| m.path == path && m.optional)
}

// ── 包含路径宏 ──
// 注意：macro_rules! 是文本顺序作用域，必须先定义后使用（embedded_prompt_for 依赖它）。
// include_str! 只接受编译期字面量，因此内置内容按语言 + 路径静态查表分发。

macro_rules! prompt_zh {
    ($path:literal) => {
        include_str!(concat!("prompts/zh/", $path))
    };
}

macro_rules! prompt_en {
    ($path:literal) => {
        include_str!(concat!("prompts/en/", $path))
    };
}

/// 内置版双语查表：(语言, 注册表 path) → 编译期嵌入的出厂默认文本。
/// 未注册 path 或可选文件返回空串。
pub fn embedded_prompt_for(lang: PromptLang, path: &str) -> &'static str {
    match (lang, path) {
        (PromptLang::Zh, "base_p0.md") => prompt_zh!("base_p0.md"),
        (PromptLang::Zh, "base_p0_write.md") => prompt_zh!("base_p0_write.md"),
        (PromptLang::Zh, "base_p1.md") => prompt_zh!("base_p1.md"),
        (PromptLang::Zh, "base_p1_write.md") => prompt_zh!("base_p1_write.md"),
        (PromptLang::Zh, "base_p2.md") => prompt_zh!("base_p2.md"),
        (PromptLang::Zh, "audience/user.md") => prompt_zh!("audience/user.md"),
        (PromptLang::Zh, "audience/developer.md") => prompt_zh!("audience/developer.md"),
        (PromptLang::Zh, "mode/edit.md") => prompt_zh!("mode/edit.md"),
        (PromptLang::Zh, "mode/plan.md") => prompt_zh!("mode/plan.md"),
        (PromptLang::Zh, "os/windows.md") => prompt_zh!("os/windows.md"),
        (PromptLang::Zh, "os/windows-bash.md") => prompt_zh!("os/windows-bash.md"),
        (PromptLang::Zh, "os/macos.md") => prompt_zh!("os/macos.md"),
        (PromptLang::Zh, "os/linux.md") => prompt_zh!("os/linux.md"),
        (PromptLang::Zh, "subagent.md") => prompt_zh!("subagent.md"),
        (PromptLang::En, "base_p0.md") => prompt_en!("base_p0.md"),
        (PromptLang::En, "base_p0_write.md") => prompt_en!("base_p0_write.md"),
        (PromptLang::En, "base_p1.md") => prompt_en!("base_p1.md"),
        (PromptLang::En, "base_p1_write.md") => prompt_en!("base_p1_write.md"),
        (PromptLang::En, "base_p2.md") => prompt_en!("base_p2.md"),
        (PromptLang::En, "audience/user.md") => prompt_en!("audience/user.md"),
        (PromptLang::En, "audience/developer.md") => prompt_en!("audience/developer.md"),
        (PromptLang::En, "mode/edit.md") => prompt_en!("mode/edit.md"),
        (PromptLang::En, "mode/plan.md") => prompt_en!("mode/plan.md"),
        (PromptLang::En, "os/windows.md") => prompt_en!("os/windows.md"),
        (PromptLang::En, "os/windows-bash.md") => prompt_en!("os/windows-bash.md"),
        (PromptLang::En, "os/macos.md") => prompt_en!("os/macos.md"),
        (PromptLang::En, "os/linux.md") => prompt_en!("os/linux.md"),
        (PromptLang::En, "subagent.md") => prompt_en!("subagent.md"),
        // 可选个人规则没有出厂内容：磁盘无文件/为空时解析为空串，注入侧据此跳过。
        (_, "custom_rules.md") => "",
        _ => "",
    }
}

/// 中文默认内置版查表（保留给存量单测调用）
pub fn embedded_prompt(path: &str) -> &'static str {
    embedded_prompt_for(PromptLang::Zh, path)
}

/// 获取指定语言的 `<capabilities>` 能力边界声明模板（供 `capabilities.rs` 渲染）
pub fn embedded_capabilities_template(lang: PromptLang) -> &'static str {
    match lang {
        PromptLang::Zh => prompt_zh!("templates/capabilities_block.md"),
        PromptLang::En => prompt_en!("templates/capabilities_block.md"),
    }
}

/// 获取指定语言的全局记忆整理者系统提示词
pub fn memory_curator_system_prompt(lang: PromptLang) -> &'static str {
    match lang {
        PromptLang::Zh => prompt_zh!("internal/memory_curator.md"),
        PromptLang::En => prompt_en!("internal/memory_curator.md"),
    }
}

/// 获取指定语言的反思审查者系统提示词
pub fn review_system_prompt(lang: PromptLang) -> &'static str {
    match lang {
        PromptLang::Zh => prompt_zh!("internal/review_system.md"),
        PromptLang::En => prompt_en!("internal/review_system.md"),
    }
}

fn embedded_template(lang: PromptLang, name: &str) -> &'static str {
    match (lang, name) {
        (PromptLang::Zh, "sandbox.md") => prompt_zh!("templates/sandbox.md"),
        (PromptLang::Zh, "no_sandbox.md") => prompt_zh!("templates/no_sandbox.md"),
        (PromptLang::Zh, "context_snapshot_rule.md") => {
            prompt_zh!("templates/context_snapshot_rule.md")
        }
        (PromptLang::Zh, "personal_rules_wrap.md") => {
            prompt_zh!("templates/personal_rules_wrap.md")
        }
        (PromptLang::Zh, "project_guide_wrap.md") => prompt_zh!("templates/project_guide_wrap.md"),
        (PromptLang::Zh, "subagent_env.md") => prompt_zh!("templates/subagent_env.md"),
        (PromptLang::En, "sandbox.md") => prompt_en!("templates/sandbox.md"),
        (PromptLang::En, "no_sandbox.md") => prompt_en!("templates/no_sandbox.md"),
        (PromptLang::En, "context_snapshot_rule.md") => {
            prompt_en!("templates/context_snapshot_rule.md")
        }
        (PromptLang::En, "personal_rules_wrap.md") => {
            prompt_en!("templates/personal_rules_wrap.md")
        }
        (PromptLang::En, "project_guide_wrap.md") => prompt_en!("templates/project_guide_wrap.md"),
        (PromptLang::En, "subagent_env.md") => prompt_en!("templates/subagent_env.md"),
        _ => "",
    }
}

/// 磁盘覆盖层根目录：data/prompts/（与 app-config.json 同级，运行时数据不进 git）
///
/// 布局：
/// - `data/prompts/custom_rules.md`：跨语言共享的个人开发规范；
/// - `data/prompts/zh/<path>` + `data/prompts/zh/.baseline.json`：中文覆盖与基线；
/// - `data/prompts/en/<path>` + `data/prompts/en/.baseline.json`：英文覆盖与基线。
pub fn prompt_disk_dir() -> PathBuf {
    let dir = crate::infra::config::data_paths::data_root().join("prompts");
    migrate_legacy_prompt_overrides_once(&dir);
    dir
}

/// 计算指定语言与路径对应的磁盘覆盖文件绝对路径（可注入根目录，供测试使用）
pub fn prompt_override_path_in(root: &Path, lang: PromptLang, path: &str) -> PathBuf {
    if is_optional_prompt(path) {
        root.join(path)
    } else {
        root.join(lang.as_str()).join(path)
    }
}

/// 计算生产环境下指定语言与路径对应的磁盘覆盖文件绝对路径
pub fn prompt_override_path(lang: PromptLang, path: &str) -> PathBuf {
    prompt_override_path_in(&prompt_disk_dir(), lang, path)
}

static LEGACY_MIGRATION_DONE: OnceLock<()> = OnceLock::new();

fn migrate_legacy_prompt_overrides_once(root: &Path) {
    LEGACY_MIGRATION_DONE.get_or_init(|| {
        migrate_legacy_prompt_overrides_in(root);
    });
}

/// 一次性幂等迁移：把旧版直接落在 `data/prompts/` 根目录下的非可选自定义提示词与
/// `.baseline.json` 迁入 `data/prompts/zh/`，`custom_rules.md` 留在根目录跨语言共享。
///
/// 若目标 `zh/<path>` 已存在则跳过（绝不覆盖用户新版保存），失败只告警不阻塞启动。
pub fn migrate_legacy_prompt_overrides_in(root: &Path) {
    if !root.exists() {
        return;
    }
    let zh_dir = root.join(PromptLang::Zh.as_str());

    for meta in PROMPT_FILES {
        if meta.optional {
            continue;
        }
        let legacy = root.join(meta.path);
        if !legacy.is_file() {
            continue;
        }
        let target = zh_dir.join(meta.path);
        if target.exists() {
            continue;
        }
        if let Some(parent) = target.parent() {
            if let Err(err) = std::fs::create_dir_all(parent) {
                eprintln!(
                    "[PROMPT] 迁移老提示词目录创建失败：{}（{}）",
                    parent.display(),
                    err
                );
                continue;
            }
        }
        if let Err(err) = std::fs::rename(&legacy, &target) {
            eprintln!(
                "[PROMPT] 迁移老提示词失败：{} -> {}（{}）",
                legacy.display(),
                target.display(),
                err
            );
        }
    }

    let legacy_baseline = root.join(BASELINE_FILE_NAME);
    let target_baseline = zh_dir.join(BASELINE_FILE_NAME);
    if legacy_baseline.is_file() && !target_baseline.exists() {
        if let Err(err) = std::fs::create_dir_all(&zh_dir) {
            eprintln!(
                "[PROMPT] 创建中文基线目录失败：{}（{}）",
                zh_dir.display(),
                err
            );
        } else if let Err(err) = std::fs::rename(&legacy_baseline, &target_baseline) {
            eprintln!(
                "[PROMPT] 迁移老基线表失败：{} -> {}（{}）",
                legacy_baseline.display(),
                target_baseline.display(),
                err
            );
        }
    }

    // 清理已搬空的旧一级子目录（audience / mode / os）；非空时 remove_dir 会安全拒绝
    for sub in ["audience", "mode", "os"] {
        let legacy_sub = root.join(sub);
        if legacy_sub.is_dir() {
            let _ = std::fs::remove_dir(&legacy_sub);
        }
    }
}

/// 解析指定语言的提示词内容：**磁盘优先、内置兜底**。
pub fn resolve_prompt_for(lang: PromptLang, path: &'static str) -> Cow<'static, str> {
    match crate::infra::config::data_paths::try_data_root() {
        Some(root) => {
            let dir = root.join("prompts");
            migrate_legacy_prompt_overrides_once(&dir);
            resolve_prompt_from_lang(&dir, lang, path)
        }
        None => Cow::Borrowed(embedded_prompt_for(lang, path)),
    }
}

/// 解析中文提示词内容（保留给存量单测/调用点）
pub fn resolve_prompt(path: &'static str) -> Cow<'static, str> {
    resolve_prompt_for(PromptLang::Zh, path)
}

/// 可注入磁盘根目录的双语解析纯函数（生产走 `resolve_prompt_for`，测试用临时目录）。
pub fn resolve_prompt_from_lang(
    root: &std::path::Path,
    lang: PromptLang,
    path: &'static str,
) -> Cow<'static, str> {
    let embedded = embedded_prompt_for(lang, path);
    let target = prompt_override_path_in(root, lang, path);
    match std::fs::read_to_string(&target) {
        Ok(content) if !content.trim().is_empty() => Cow::Owned(content),
        _ => Cow::Borrowed(embedded),
    }
}

/// 兼容旧单测签名：假定 `disk_dir` 已经是目标语言目录（或根目录用于 `custom_rules.md`）。
pub fn resolve_prompt_from(disk_dir: &std::path::Path, path: &'static str) -> Cow<'static, str> {
    let embedded = embedded_prompt(path);
    match std::fs::read_to_string(disk_dir.join(path)) {
        Ok(content) if !content.trim().is_empty() => Cow::Owned(content),
        _ => Cow::Borrowed(embedded),
    }
}

/// 磁盘上是否存在指定语言该文件的用户自定义版。
pub fn has_disk_override_for(lang: PromptLang, path: &str) -> bool {
    is_registered_prompt(path) && is_disk_override_file(&prompt_override_path(lang, path))
}

/// 磁盘上是否存在中文版用户自定义覆盖（兼容旧调用）。
pub fn has_disk_override(path: &str) -> bool {
    has_disk_override_for(PromptLang::Zh, path)
}

/// 判定单个覆盖文件是否存在且非空白（与 `resolve_prompt_from_lang` 同口径）。
fn is_disk_override_file(file: &Path) -> bool {
    std::fs::read_to_string(file)
        .map(|c| !c.trim().is_empty())
        .unwrap_or(false)
}

fn is_disk_override_in(disk_dir: &Path, path: &str) -> bool {
    is_disk_override_file(&disk_dir.join(path))
}

// ── 内置版基线指纹（判定用户自定义版是否落后于出厂默认）──
//
// 解决的问题：出厂 md 会随版本升级改内容，而用户在 data/prompts/<path> 留下的
// 自定义版只是「某一次保存」的历史快照。升级后两者可能已经分叉：自定义版缺少新版
// 修掉的问题，但 UI 上只显示「已自定义」，完全看不出「已落后」。
//
// 机制：用户点保存的那一刻，把**当时的内置版指纹**记进基线表
// （data/prompts/.baseline.json）。之后每次判定只做一次比对：
//
//   基线里的内置指纹  vs  当前编译进 exe 的内置指纹
//
// - 相等 → 说明出厂内容自用户保存后没变过，自定义版仍与基准同步（UpToDate）；
// - 不等 → 出厂内容在用户保存之后改过，自定义版基于旧基准（Outdated）；
// - 没有基线项 → 无法判定（UnknownBase）：老版本保存的、或基线表丢了。
//
// 基线表放在覆盖层目录内（而不是 data/global/），因为它的生命周期与覆盖文件
// 完全绑定：覆盖文件被删（恢复默认）时同步删掉基线项，不会留下指向不存在的
// 自定义版的孤儿记录。
//
// 基线只是「提示」而非「事实」：读写失败一律降级，不让它影响保存与提示词注入。

/// 基线表文件名（放在 data/prompts/ 内的隐藏文件）
const BASELINE_FILE_NAME: &str = ".baseline.json";

/// 对**指定语言的内置出厂内容**取 SHA-256 指纹（hex 小写）。
///
/// 只对 `embedded_prompt_for` 返回的编译期文本取指纹，不读任何磁盘文件：
/// 本函数回答的是「出厂默认变过没有」，与用户当前的自定义内容是两件事。
pub fn builtin_fingerprint_for(lang: PromptLang, path: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(embedded_prompt_for(lang, path).as_bytes());
    format!("{:x}", hasher.finalize())
}

/// 中文默认内置指纹（保留给存量单测）
pub fn builtin_fingerprint(path: &str) -> String {
    builtin_fingerprint_for(PromptLang::Zh, path)
}

/// 指定语言的基线表文件路径：data/prompts/<lang>/.baseline.json
pub fn baseline_file_for(lang: PromptLang) -> PathBuf {
    prompt_disk_dir()
        .join(lang.as_str())
        .join(BASELINE_FILE_NAME)
}

/// 基线表文件路径（中文默认）
pub fn baseline_file() -> PathBuf {
    baseline_file_for(PromptLang::Zh)
}

/// 基线项：某一次「保存自定义版」时记录下来的内置版指纹。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BaselineEntry {
    /// 保存当时 `builtin_fingerprint(path)` 的值
    pub builtin_hash: String,
    /// 记录时间（RFC3339）；仅用于展示/排障，不参与状态判定
    pub saved_at: String,
}

/// 读基线表（可注入文件路径；生产入口为 `baseline_entries`）。
///
/// 文件缺失、读失败、JSON 损坏一律回退**空表**：基线只承载「是否落后」的提示，
/// 它坏掉最多让状态变成 UnknownBase，绝不能让设置页报错或影响提示词注入。
fn load_baseline_from(file: &Path) -> BTreeMap<String, BaselineEntry> {
    let Ok(text) = std::fs::read_to_string(file) else {
        return BTreeMap::new();
    };
    serde_json::from_str::<BTreeMap<String, BaselineEntry>>(&text).unwrap_or_default()
}

/// 生产口径读基线表：data/prompts/.baseline.json
///
/// 判定统一走 `builtin_prompt_state_from`；本函数供需要一次性读取整表的调用方
/// （例如列表页批量判定）复用同一份读取口径，避免每个 path 各读一遍文件。
pub fn baseline_entries() -> BTreeMap<String, BaselineEntry> {
    load_baseline_from(&baseline_file())
}

/// 落盘基线表（序列化 + 写文件）；任何失败都只告警。
///
/// 为什么只告警：基线丢失的后果是状态退化成 UnknownBase（UI 显示「未知基准」），
/// 用户仍然能正常保存/恢复提示词——为了一个辅助元数据去回滚用户的编辑是本末倒置。
fn persist_baseline(file: &Path, entries: &BTreeMap<String, BaselineEntry>) {
    if let Some(parent) = file.parent() {
        if let Err(err) = std::fs::create_dir_all(parent) {
            eprintln!("[PROMPT] 创建基线目录失败：{}（{}）", parent.display(), err);
            return;
        }
    }
    let text = match serde_json::to_string_pretty(entries) {
        Ok(text) => text,
        Err(err) => {
            eprintln!("[PROMPT] 序列化提示词基线失败：{}", err);
            return;
        }
    };
    if let Err(err) = std::fs::write(file, text) {
        eprintln!("[PROMPT] 写入提示词基线失败：{}（{}）", file.display(), err);
    }
}

/// 记录/刷新指定语言某个 path 的基线项（用户保存自定义版时调用）。
pub fn write_baseline_entry_for(lang: PromptLang, path: &str, builtin_hash: &str) {
    if is_optional_prompt(path) {
        return;
    }
    write_baseline_entry_at(&baseline_file_for(lang), path, builtin_hash);
}

/// 记录/刷新某个 path 的基线项（中文默认）。
pub fn write_baseline_entry(path: &str, builtin_hash: &str) {
    write_baseline_entry_for(PromptLang::Zh, path, builtin_hash);
}

/// 可注入文件路径的版本（测试用）。
fn write_baseline_entry_at(file: &Path, path: &str, builtin_hash: &str) {
    let mut entries = load_baseline_from(file);
    entries.insert(
        path.to_string(),
        BaselineEntry {
            builtin_hash: builtin_hash.to_string(),
            saved_at: chrono::Utc::now().to_rfc3339(),
        },
    );
    persist_baseline(file, &entries);
}

/// 删除指定语言某个 path 的基线项（用户恢复出厂默认时调用）。
pub fn remove_baseline_entry_for(lang: PromptLang, path: &str) {
    if is_optional_prompt(path) {
        return;
    }
    remove_baseline_entry_at(&baseline_file_for(lang), path);
}

/// 删除某个 path 的基线项（中文默认）。
pub fn remove_baseline_entry(path: &str) {
    remove_baseline_entry_for(PromptLang::Zh, path);
}

/// 可注入文件路径的版本（测试用）。
fn remove_baseline_entry_at(file: &Path, path: &str) {
    let mut entries = load_baseline_from(file);
    // 本来就没有该项：不写盘，避免「恢复默认」时凭空多出一个空基线文件
    if entries.remove(path).is_none() {
        return;
    }
    persist_baseline(file, &entries);
}

/// 用户自定义版相对内置出厂版的状态（设置页角标 / 提醒用）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuiltinPromptState {
    /// 没有磁盘覆盖：跑的就是内置版，不存在「过期」的概念
    NotCustomized,
    /// 有自定义版，且基线指纹 == 当前内置指纹：基准没变过，自定义版仍同步
    UpToDate,
    /// 有自定义版，但基线指纹 != 当前内置指纹：出厂内容在用户保存后被改过
    Outdated,
    /// 有自定义版但没有基线记录（老版本保存的 / 基线表丢了）：无法判定
    UnknownBase,
    /// 可选文件（无出厂内容）或内置内容为空：没有可比的基准
    NotApplicable,
}

impl BuiltinPromptState {
    /// 跨端字符串口径（与前端 `builtinState` 字段取值一致）
    pub fn as_str(&self) -> &'static str {
        match self {
            BuiltinPromptState::NotCustomized => "notCustomized",
            BuiltinPromptState::UpToDate => "upToDate",
            BuiltinPromptState::Outdated => "outdated",
            BuiltinPromptState::UnknownBase => "unknownBase",
            BuiltinPromptState::NotApplicable => "notApplicable",
        }
    }
}

/// 判定指定语言某提示词的自定义版状态（生产口径：读 data/prompts/<lang>/）。
pub fn builtin_prompt_state_for(lang: PromptLang, path: &str) -> BuiltinPromptState {
    builtin_prompt_state_from_lang(&prompt_disk_dir(), lang, path)
}

/// 判定中文提示词的自定义版状态（保留给存量调用）。
pub fn builtin_prompt_state(path: &str) -> BuiltinPromptState {
    builtin_prompt_state_for(PromptLang::Zh, path)
}

/// 可注入根目录的双语判定纯函数（生产走 `builtin_prompt_state_for`，测试用临时目录）。
pub fn builtin_prompt_state_from_lang(
    root: &Path,
    lang: PromptLang,
    path: &str,
) -> BuiltinPromptState {
    if is_optional_prompt(path) || embedded_prompt_for(lang, path).trim().is_empty() {
        return BuiltinPromptState::NotApplicable;
    }
    let override_file = prompt_override_path_in(root, lang, path);
    if !is_disk_override_file(&override_file) {
        return BuiltinPromptState::NotCustomized;
    }
    let baseline = root.join(lang.as_str()).join(BASELINE_FILE_NAME);
    let entries = load_baseline_from(&baseline);
    match entries.get(path) {
        None => BuiltinPromptState::UnknownBase,
        Some(entry) if entry.builtin_hash == builtin_fingerprint_for(lang, path) => {
            BuiltinPromptState::UpToDate
        }
        Some(_) => BuiltinPromptState::Outdated,
    }
}

/// 可注入目录的判定纯函数（兼容旧单测：假定 `disk_dir` 已经是中文覆盖目录）。
pub fn builtin_prompt_state_from(disk_dir: &Path, path: &str) -> BuiltinPromptState {
    if is_optional_prompt(path) || embedded_prompt(path).trim().is_empty() {
        return BuiltinPromptState::NotApplicable;
    }
    if !is_disk_override_in(disk_dir, path) {
        return BuiltinPromptState::NotCustomized;
    }
    let entries = load_baseline_from(&disk_dir.join(BASELINE_FILE_NAME));
    match entries.get(path) {
        None => BuiltinPromptState::UnknownBase,
        Some(entry) if entry.builtin_hash == builtin_fingerprint(path) => {
            BuiltinPromptState::UpToDate
        }
        Some(_) => BuiltinPromptState::Outdated,
    }
}

// ── 数据结构 ──

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum PromptLevel {
    P0Critical,
    P1Important,
    P2Reference,
}

struct PromptRule {
    level: PromptLevel,
    title: &'static str,
    body: Cow<'static, str>,
}

impl PromptRule {
    fn new(level: PromptLevel, title: &'static str, body: impl Into<Cow<'static, str>>) -> Self {
        PromptRule {
            level,
            title,
            body: body.into(),
        }
    }
}

fn render_prompt(lang: PromptLang, rules: &[PromptRule]) -> String {
    let strings = prompt_strings(lang);
    let mut sorted: Vec<&PromptRule> = rules.iter().collect();
    sorted.sort_by_key(|r| r.level);

    let mut out = String::new();
    let mut current_level: Option<PromptLevel> = None;

    for rule in &sorted {
        if current_level != Some(rule.level) {
            current_level = Some(rule.level);
            match rule.level {
                PromptLevel::P0Critical => out.push_str(&strings.level_p0_header),
                PromptLevel::P1Important => out.push_str(&strings.level_p1_header),
                PromptLevel::P2Reference => out.push_str(&strings.level_p2_header),
            }
        }
        out.push_str(&format!("### {}\n{}\n", rule.title, rule.body));
    }

    out
}

// ── 基础规则 ──

/// 基础规则（所有模式共用）。
fn base_rules(lang: PromptLang, work_mode: &str) -> Vec<PromptRule> {
    let strings = prompt_strings(lang);
    let mut rules = vec![
        PromptRule::new(
            PromptLevel::P0Critical,
            &strings.rule_base,
            resolve_prompt_for(lang, "base_p0.md"),
        ),
        PromptRule::new(
            PromptLevel::P1Important,
            &strings.rule_base,
            resolve_prompt_for(lang, "base_p1.md"),
        ),
        PromptRule::new(
            PromptLevel::P2Reference,
            &strings.rule_base,
            resolve_prompt_for(lang, "base_p2.md"),
        ),
    ];
    let _ = work_mode;
    rules.push(PromptRule::new(
        PromptLevel::P0Critical,
        &strings.rule_write_discipline,
        resolve_prompt_for(lang, "base_p0_write.md"),
    ));
    rules.push(PromptRule::new(
        PromptLevel::P1Important,
        &strings.rule_write_and_shell,
        resolve_prompt_for(lang, "base_p1_write.md"),
    ));
    rules
}

// ── Audience 规则 ──

fn audience_rules(lang: PromptLang, audience: &str) -> Vec<PromptRule> {
    let strings = prompt_strings(lang);
    match audience {
        "user" => vec![PromptRule::new(
            PromptLevel::P1Important,
            &strings.rule_audience_user,
            resolve_prompt_for(lang, "audience/user.md"),
        )],
        _ => vec![PromptRule::new(
            PromptLevel::P1Important,
            &strings.rule_audience_developer,
            resolve_prompt_for(lang, "audience/developer.md"),
        )],
    }
}

// ── Mode 规则（供“上下文快照”使用，不再进 system）──

pub fn get_mode_prompt_for(lang: PromptLang, work_mode: &str) -> Cow<'static, str> {
    // 返回 Cow 以支持磁盘覆盖（data/prompts/<lang>/mode/*.md）：
    // mode 文件进动态上下文（每轮重发、不进缓存前缀），用户改动**下一轮即生效**。
    match work_mode {
        "plan" => resolve_prompt_for(lang, "mode/plan.md"),
        _ => resolve_prompt_for(lang, "mode/edit.md"),
    }
}

pub fn get_mode_prompt(work_mode: &str) -> Cow<'static, str> {
    get_mode_prompt_for(PromptLang::Zh, work_mode)
}

// ── OS 规则 ──

fn os_rules(lang: PromptLang) -> Vec<PromptRule> {
    let strings = prompt_strings(lang);
    // 选择口径 = 目标平台 + 执行方言。Windows 上启用 Git Bash 时，
    // 环境说明必须换成 POSIX 版本，否则模型会照着 PowerShell 约束写 bash。
    let dialect = crate::infra::shell_dialect::current();
    let path = if cfg!(target_os = "windows") {
        if dialect.is_bash() {
            "os/windows-bash.md"
        } else {
            "os/windows.md"
        }
    } else if cfg!(target_os = "macos") {
        "os/macos.md"
    } else {
        "os/linux.md"
    };
    vec![PromptRule::new(
        PromptLevel::P2Reference,
        &strings.rule_os_env,
        resolve_prompt_for(lang, path),
    )]
}

// ── 沙箱规则（模板注入）──

fn sandbox_rules(lang: PromptLang, workspace: &str) -> Vec<PromptRule> {
    let strings = prompt_strings(lang);
    let body = embedded_template(lang, "sandbox.md")
        .trim_end()
        .replace("{{workspace}}", workspace);
    vec![PromptRule::new(
        PromptLevel::P1Important,
        &strings.rule_sandbox,
        body,
    )]
}

// ── 个人开发规范（可选文件）──

fn personal_rules_rule(lang: PromptLang) -> Option<PromptRule> {
    personal_rule_from_lang(lang, resolve_prompt_for(lang, "custom_rules.md").trim())
}

fn personal_rule_from_lang(lang: PromptLang, body: &str) -> Option<PromptRule> {
    let body = body.trim();
    if body.is_empty() {
        return None;
    }
    let strings = prompt_strings(lang);
    let rendered = embedded_template(lang, "personal_rules_wrap.md")
        .trim_end()
        .replace("{{body}}", body);
    Some(PromptRule::new(
        PromptLevel::P1Important,
        &strings.rule_personal_rules,
        rendered,
    ))
}

/// 可注入内容的纯函数（测试用；中文默认）。
#[cfg(test)]
fn personal_rule_from(body: &str) -> Option<PromptRule> {
    personal_rule_from_lang(PromptLang::Zh, body)
}

/// 组装项目核心开发规范（P1 级别：与个人开发规范同级，低于 P0 安全纪律，高于默认风格建议）。
fn project_guide_rule(lang: PromptLang, body: Option<&str>) -> Option<PromptRule> {
    let body = body?.trim();
    if body.is_empty() {
        return None;
    }
    let strings = prompt_strings(lang);
    let rendered = embedded_template(lang, "project_guide_wrap.md")
        .trim_end()
        .replace("{{body}}", body);
    Some(PromptRule::new(
        PromptLevel::P1Important,
        &strings.rule_project_guide,
        rendered,
    ))
}

// ── 组装入口 ──

pub fn get_system_prompt(
    audience: &str,
    work_mode: &str,
    workspace: Option<&std::path::Path>,
) -> String {
    get_system_prompt_for(PromptLang::Zh, audience, work_mode, workspace, None)
}

pub fn get_system_prompt_with_project(
    audience: &str,
    work_mode: &str,
    workspace: Option<&std::path::Path>,
    project_guide: Option<&str>,
) -> String {
    get_system_prompt_for(
        PromptLang::Zh,
        audience,
        work_mode,
        workspace,
        project_guide,
    )
}

/// 按指定语言组装主 Agent 系统提示词（会话首轮锁入 `system_prompt_cache`）。
pub fn get_system_prompt_for(
    lang: PromptLang,
    audience: &str,
    work_mode: &str,
    workspace: Option<&std::path::Path>,
    project_guide: Option<&str>,
) -> String {
    let strings = prompt_strings(lang);
    let mut rules: Vec<PromptRule> = Vec::new();
    rules.extend(base_rules(lang, work_mode));
    rules.extend(audience_rules(lang, audience));
    if let Some(rule) = personal_rules_rule(lang) {
        rules.push(rule);
    }
    if let Some(rule) = project_guide_rule(lang, project_guide) {
        rules.push(rule);
    }
    // 模式规则不进入 system：system 必须字节恒定才能最大化前缀缓存命中。
    rules.push(PromptRule::new(
        PromptLevel::P0Critical,
        &strings.rule_context_snapshot,
        embedded_template(lang, "context_snapshot_rule.md").trim_end(),
    ));
    if let Some(ws) = workspace {
        rules.extend(sandbox_rules(lang, &ws.to_string_lossy()));
    } else {
        rules.push(PromptRule::new(
            PromptLevel::P2Reference,
            &strings.rule_workdir,
            embedded_template(lang, "no_sandbox.md").trim_end(),
        ));
    }
    rules.extend(os_rules(lang));
    render_prompt(lang, &rules)
}

// ── 子代理系统提示词 ──

pub fn get_subagent_system_prompt(cwd: &str, workspace: Option<&str>) -> String {
    get_subagent_system_prompt_for(PromptLang::Zh, cwd, workspace, None)
}

pub fn get_subagent_system_prompt_with_project(
    cwd: &str,
    workspace: Option<&str>,
    project_guide: Option<&str>,
) -> String {
    get_subagent_system_prompt_for(PromptLang::Zh, cwd, workspace, project_guide)
}

/// 按指定语言组装子代理系统提示词（继承父会话的 `PromptLang`）。
pub fn get_subagent_system_prompt_for(
    lang: PromptLang,
    cwd: &str,
    workspace: Option<&str>,
    project_guide: Option<&str>,
) -> String {
    let strings = prompt_strings(lang);
    let mut rules: Vec<PromptRule> = Vec::new();

    rules.push(PromptRule::new(
        PromptLevel::P0Critical,
        &strings.rule_subagent_core,
        resolve_prompt_for(lang, "subagent.md"),
    ));

    let sandbox_line = match workspace {
        Some(ws) => strings.subagent_sandbox_line.replace("{{workspace}}", ws),
        None => String::new(),
    };
    let os_name = if cfg!(target_os = "windows") {
        "Windows"
    } else if cfg!(target_os = "macos") {
        "macOS"
    } else {
        "Linux"
    };
    let env_body = embedded_template(lang, "subagent_env.md")
        .trim_end()
        .replace("{{cwd}}", cwd)
        .replace("{{sandbox_line}}", &sandbox_line)
        .replace("{{os}}", os_name);
    rules.push(PromptRule::new(
        PromptLevel::P2Reference,
        &strings.rule_workdir,
        env_body,
    ));

    if let Some(ws) = workspace {
        rules.extend(sandbox_rules(lang, ws));
    }
    rules.extend(os_rules(lang));

    if let Some(rule) = personal_rules_rule(lang) {
        rules.push(rule);
    }
    if let Some(rule) = project_guide_rule(lang, project_guide) {
        rules.push(rule);
    }

    render_prompt(lang, &rules)
}

// ── 独立提示词（不参与组装，保留中文常量兼容老引用，新路径请走 memory_curator_system_prompt(lang)）──

pub const MEMORY_CURATOR_SYSTEM: &str = include_str!("prompts/zh/internal/memory_curator.md");

// ── 结构性断言测试 ──

#[cfg(test)]
mod tests {
    use super::*;

    fn developer_edit_prompt() -> String {
        get_system_prompt("developer", "edit", None)
    }

    // ── 级别标签不重复 ──

    #[test]
    fn each_level_header_appears_once() {
        let prompt = developer_edit_prompt();
        assert_eq!(prompt.matches("## P0 · 最高优先级").count(), 1);
        assert_eq!(prompt.matches("## P1 · 核心规范").count(), 1);
        assert_eq!(prompt.matches("## P2 · 参考信息").count(), 1);
    }

    #[test]
    fn p0_before_p1_before_p2_in_prompt() {
        let prompt = developer_edit_prompt();
        let p0 = prompt.find("## P0 · 最高优先级").expect("P0 header");
        let p1 = prompt.find("## P1 · 核心规范").expect("P1 header");
        let p2 = prompt.find("## P2 · 参考信息").expect("P2 header");
        assert!(p0 < p1, "P0 must appear before P1");
        assert!(p1 < p2, "P1 must appear before P2");
    }

    // ── 模式不交叉污染 ──

    #[test]
    fn edit_prompt_keeps_write_and_orchestration_rules() {
        let edit = developer_edit_prompt();
        // 「压缩文件处理」不在断言清单里：2026-09-21 该节作为 ReadFile 单工具的
        // 用法边界，从 base_p0.md 下沉进了 ReadFile 的 schema description
        // （见 file_tools/registry.rs 的 ToolDef 注释），提示词里不再有这段。
        for needle in [
            "编辑纪律",
            "工具选择指南 — 写操作与命令执行",
            "SwitchWorkMode",
            "UpdateTodos",
        ] {
            assert!(
                edit.contains(needle),
                "编辑模式的系统提示词应包含「{}」",
                needle
            );
        }
    }

    // ── 规则不为空 ──

    #[test]
    fn base_rules_not_empty() {
        for lang in PromptLang::ALL {
            for (mode, expected) in [("edit", 5), ("plan", 5)] {
                let rules = base_rules(lang, mode);
                assert_eq!(
                    rules.len(),
                    expected,
                    "base({:?}, {}) rule count",
                    lang,
                    mode
                );
                for rule in &rules {
                    assert!(
                        !rule.body.trim().is_empty(),
                        "Rule '{}' ({:?}) has empty body",
                        rule.title,
                        lang
                    );
                }
            }
        }
    }

    // ── 静态纪律与沙箱语义的落点 ──

    #[test]
    fn discipline_rules_live_in_system_prompt() {
        // 这两条以前重复塞在每条用户消息的 ctx 里，现在只出现一次、且在最权威的位置
        let prompt = developer_edit_prompt();
        assert!(prompt.contains("探索与方案对齐纪律"));
        assert!(prompt.contains("SwitchWorkMode mode=\"plan\""));
        assert!(!prompt.contains("ProposePlan"));
    }

    #[test]
    fn sandbox_rules_only_when_workspace_bound() {
        let with_ws =
            get_system_prompt("developer", "edit", Some(std::path::Path::new("E:\\proj")));
        assert!(with_ws.contains("当前工作目录已锁定为沙箱"));
        assert!(with_ws.contains("E:\\proj"));
        assert!(with_ws.contains("禁止使用 cd"));

        let without = get_system_prompt("developer", "edit", None);
        assert!(!without.contains("当前工作目录已锁定为沙箱"));
        assert!(without.contains("非沙箱会话"));
        // SetWorkspace 已退役，提示词不得再教模型调用它
        assert!(!without.contains("SetWorkspace"));
    }

    #[test]
    fn project_guide_injects_at_p1_for_both_main_and_subagent() {
        let guide = "## 开发硬规范\n- 前端样式统一写入 src/styles/tokens.css\n## 前后端数据契约\n- 统一使用 ts-rs 自动生成";
        let main_prompt = get_system_prompt_with_project(
            "developer",
            "edit",
            Some(std::path::Path::new("E:\\proj")),
            Some(guide),
        );
        assert!(main_prompt.contains("项目开发规范"));
        assert!(main_prompt.contains("src/styles/tokens.css"));
        assert!(main_prompt.contains("<project_guide_update>"));

        let sub_prompt =
            get_subagent_system_prompt_with_project("E:\\proj", Some("E:\\proj"), Some(guide));
        assert!(sub_prompt.contains("项目开发规范"));
        assert!(sub_prompt.contains("src/styles/tokens.css"));

        // 空规范不注入整节
        let empty = get_system_prompt_with_project("developer", "edit", None, Some("   "));
        assert!(!empty.contains("以下为当前绑定项目的核心开发规范"));
    }

    // ── 文件存在性 ──

    #[test]
    fn all_prompt_files_exist() {
        // 清单唯一事实源是 PROMPT_FILES 注册表（与 UI 列表同源），此处同时校验中/英两套
        // 目录下的内置 md 1:1 严格对称存在——加文件漏注册/漏翻译都在此暴露
        assert!(!PROMPT_FILES.is_empty(), "注册表不能为空");
        for lang in PromptLang::ALL {
            for meta in PROMPT_FILES {
                if meta.optional {
                    continue;
                }
                let full = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("src/core/agent/prompts")
                    .join(lang.as_str())
                    .join(meta.path);
                assert!(
                    full.exists(),
                    "Prompt file missing for {:?}: {}",
                    lang,
                    meta.path
                );
            }
        }
    }

    #[test]
    fn registry_paths_pass_whitelist() {
        // 注册表里的 path 必须全部通过白名单校验（save_prompt 的防穿越闸门同源）
        for meta in PROMPT_FILES {
            assert!(
                is_registered_prompt(meta.path),
                "注册表 path 未通过白名单: {}",
                meta.path
            );
        }
        assert!(!is_registered_prompt("../../Cargo.toml"));
        assert!(!is_registered_prompt("base_p0.md/../../x.md"));
    }

    #[test]
    fn registry_embedded_not_empty() {
        // 注册表每一项在中英两套语言中都必须有对应的内置内容（embedded_prompt_for 漏臂在此暴露）
        for lang in PromptLang::ALL {
            for meta in PROMPT_FILES {
                if meta.optional {
                    continue;
                }
                assert!(
                    !embedded_prompt_for(lang, meta.path).trim().is_empty(),
                    "内置内容为空：注册表项 {} ({:?}) 缺少 embedded_prompt_for match 臂",
                    meta.path,
                    lang
                );
            }
        }
    }

    // ── 个人开发规范（可选文件）──

    #[test]
    fn personal_rules_prompt_is_optional_without_embedded_default() {
        let meta = PROMPT_FILES
            .iter()
            .find(|m| m.path == "custom_rules.md")
            .expect("个人规则应登记在注册表");
        assert!(meta.optional, "个人规则必须是可选文件");
        assert!(meta.goes_into_system, "个人规则应进 system");
        assert_eq!(meta.category.as_str(), "personal");
        assert!(
            embedded_prompt(meta.path).trim().is_empty(),
            "个人规则不应有出厂默认内容"
        );
    }

    #[test]
    fn personal_rules_are_skipped_when_empty() {
        // 未配置 = 磁盘无文件/空文件 → resolve 得到空串 → 不产生规则。
        assert!(personal_rule_from("").is_none());
        assert!(personal_rule_from("  \n\t ").is_none());
    }

    #[test]
    fn personal_rules_are_injected_at_p1_when_configured() {
        let rule = personal_rule_from("- 提交信息使用中文").expect("非空内容应产生规则");
        assert_eq!(rule.title, "个人开发规范");
        assert!(matches!(rule.level, PromptLevel::P1Important));
        assert!(rule.body.contains("提交信息使用中文"));
        // 优先级声明：P0 安全纪律高于个人规则，个人规则高于产品默认风格与画像。
        assert!(rule.body.contains("P0"));
        assert!(rule.body.contains("用户画像"));
    }

    #[test]
    fn optional_prompt_missing_disk_resolves_empty() {
        let dir = tmp_dir("optional");
        let resolved = resolve_prompt_from(&dir, "custom_rules.md");
        assert!(
            resolved.trim().is_empty(),
            "可选文件磁盘缺失时应解析为空串，而不是占位内容"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    // ── 磁盘覆盖解析（resolve_prompt_from：可注入目录的纯函数）──

    fn tmp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "jarvis_prompts_test_{}_{}",
            tag,
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create tmp dir");
        dir
    }

    #[test]
    fn disk_override_wins_over_embedded() {
        let dir = tmp_dir("override");
        let p = dir.join("base_p2.md");
        std::fs::write(&p, "用户自定义的 P2 内容").expect("write override");
        let resolved = resolve_prompt_from(&dir, "base_p2.md");
        assert!(matches!(resolved, Cow::Owned(_)), "磁盘存在时应返回 Owned");
        assert_eq!(&*resolved, "用户自定义的 P2 内容");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn missing_disk_file_falls_back_to_embedded() {
        let dir = tmp_dir("missing");
        let resolved = resolve_prompt_from(&dir, "base_p2.md");
        assert!(
            matches!(resolved, Cow::Borrowed(_)),
            "无磁盘文件应返回内置 Borrowed"
        );
        // 内置版就是源码 md 的原文
        assert_eq!(&*resolved, include_str!("prompts/zh/base_p2.md"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn blank_disk_file_falls_back_to_embedded() {
        // 空文件/纯空白 = 无效覆盖，回落内置（防止用户清空后模型收到空规则）
        let dir = tmp_dir("blank");
        std::fs::write(dir.join("base_p2.md"), "   \n  \n").expect("write blank");
        let resolved = resolve_prompt_from(&dir, "base_p2.md");
        assert!(
            matches!(resolved, Cow::Borrowed(_)),
            "空白磁盘文件应回落内置"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn nested_disk_override_works() {
        // 子目录文件（audience/os/mode）的覆盖路径拼接
        let dir = tmp_dir("nested");
        std::fs::create_dir_all(dir.join("audience")).expect("mkdir");
        std::fs::write(dir.join("audience/developer.md"), "- 自定义开发者风格").expect("write");
        let resolved = resolve_prompt_from(&dir, "audience/developer.md");
        assert_eq!(&*resolved, "- 自定义开发者风格");
        std::fs::remove_dir_all(&dir).ok();
    }

    // ── 内置版基线指纹与状态判定 ──

    #[test]
    fn builtin_fingerprint_is_sha256_of_embedded() {
        // 同一 path 稳定、不同 path 不同：指纹只取决于编译期内置内容
        let a = builtin_fingerprint("base_p0.md");
        assert_eq!(a, builtin_fingerprint("base_p0.md"));
        assert_eq!(a.len(), 64, "SHA-256 hex 长度应为 64");
        assert_ne!(a, builtin_fingerprint("base_p1.md"));
    }

    #[test]
    fn state_not_applicable_for_optional_or_empty_builtin() {
        // 可选文件：即使写了磁盘版也不存在「落后于出厂内容」的概念
        let dir = tmp_dir("state_optional");
        std::fs::write(dir.join("custom_rules.md"), "- 个人规则").expect("write");
        assert_eq!(
            builtin_prompt_state_from(&dir, "custom_rules.md"),
            BuiltinPromptState::NotApplicable
        );
        // 未注册 path：embedded_prompt 返回空串，同样归入 NotApplicable
        assert_eq!(
            builtin_prompt_state_from(&dir, "not_registered.md"),
            BuiltinPromptState::NotApplicable
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn state_not_customized_when_no_disk_override() {
        let dir = tmp_dir("state_plain");
        assert_eq!(
            builtin_prompt_state_from(&dir, "base_p2.md"),
            BuiltinPromptState::NotCustomized
        );
        // 空白覆盖文件视为未自定义（与 resolve_prompt_from 回落到内置同口径）
        std::fs::write(dir.join("base_p2.md"), "  \n").expect("write blank");
        assert_eq!(
            builtin_prompt_state_from(&dir, "base_p2.md"),
            BuiltinPromptState::NotCustomized
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn state_unknown_base_without_baseline_entry() {
        // 有自定义版但基线表里没记录（机制上线前保存的老数据）
        let dir = tmp_dir("state_unknown");
        std::fs::write(dir.join("base_p2.md"), "用户改过的 P2").expect("write");
        assert_eq!(
            builtin_prompt_state_from(&dir, "base_p2.md"),
            BuiltinPromptState::UnknownBase
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn state_up_to_date_and_outdated_by_fingerprint() {
        let dir = tmp_dir("state_hash");
        let target = dir.join("base_p2.md");
        std::fs::write(&target, "用户改过的 P2").expect("write");
        let baseline = dir.join(BASELINE_FILE_NAME);

        // 基线 = 当前内置指纹 → 基准未变
        write_baseline_entry_at(&baseline, "base_p2.md", &builtin_fingerprint("base_p2.md"));
        assert_eq!(
            builtin_prompt_state_from(&dir, "base_p2.md"),
            BuiltinPromptState::UpToDate
        );

        // 基线 = 旧版内置指纹（模拟升级后内置内容变了）→ 过期
        write_baseline_entry_at(&baseline, "base_p2.md", "0123456789abcdef");
        assert_eq!(
            builtin_prompt_state_from(&dir, "base_p2.md"),
            BuiltinPromptState::Outdated
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn baseline_round_trip_and_removal() {
        let dir = tmp_dir("baseline_roundtrip");
        let baseline = dir.join(BASELINE_FILE_NAME);

        write_baseline_entry_at(&baseline, "base_p2.md", "hash-a");
        write_baseline_entry_at(&baseline, "base_p1.md", "hash-b");
        let entries = load_baseline_from(&baseline);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries["base_p2.md"].builtin_hash, "hash-a");
        assert!(
            !entries["base_p2.md"].saved_at.is_empty(),
            "savedAt 应被记录"
        );

        // 磁盘 JSON 字段名固定为 camelCase（跨版本读写契约）
        let raw = std::fs::read_to_string(&baseline).expect("read baseline");
        assert!(raw.contains("\"builtinHash\""), "基线字段名应为 camelCase");
        assert!(raw.contains("\"savedAt\""), "基线字段名应为 camelCase");

        // 删一项：只剩另一项；删不存在项的静默成功，不新建文件也不报错
        remove_baseline_entry_at(&baseline, "base_p2.md");
        let entries = load_baseline_from(&baseline);
        assert_eq!(entries.len(), 1);
        assert!(entries.contains_key("base_p1.md"));
        remove_baseline_entry_at(&baseline, "os/linux.md");
        assert_eq!(load_baseline_from(&baseline).len(), 1);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn corrupted_baseline_falls_back_to_empty_table() {
        let dir = tmp_dir("baseline_broken");
        let baseline = dir.join(BASELINE_FILE_NAME);
        // 半截 JSON（进程被杀 / 手改坏了）：读不出来的基线表等同不存在
        std::fs::write(&baseline, "{ \"base_p2.md\": { \"builtinHash\":").expect("write broken");
        assert!(
            load_baseline_from(&baseline).is_empty(),
            "损坏的基线 JSON 应回退空表而不是 panic"
        );

        // 生产路径上的表现：有自定义版 + 基线坏了 → UnknownBase（降级而非报错）
        std::fs::write(dir.join("base_p2.md"), "用户改过的 P2").expect("write override");
        assert_eq!(
            builtin_prompt_state_from(&dir, "base_p2.md"),
            BuiltinPromptState::UnknownBase
        );

        // 损坏后再次写入能自愈：覆盖成合法 JSON 并保留新项
        write_baseline_entry_at(&baseline, "base_p2.md", &builtin_fingerprint("base_p2.md"));
        assert_eq!(
            builtin_prompt_state_from(&dir, "base_p2.md"),
            BuiltinPromptState::UpToDate
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    // ── 中英文双语系统提示词与多语言资源守卫 ──

    #[test]
    fn prompt_lang_resolve_matches_auto_and_explicit_modes() {
        assert_eq!(PromptLang::resolve("auto", "zh-CN"), PromptLang::Zh);
        assert_eq!(PromptLang::resolve("auto", "zh-TW"), PromptLang::Zh);
        assert_eq!(PromptLang::resolve("auto", "en-US"), PromptLang::En);
        assert_eq!(PromptLang::resolve("auto", "ja-JP"), PromptLang::En);
        assert_eq!(PromptLang::resolve("zh", "en-US"), PromptLang::Zh);
        assert_eq!(PromptLang::resolve("en", "zh-CN"), PromptLang::En);
        assert_eq!(PromptLang::resolve("invalid", "en-US"), PromptLang::En);
    }

    #[test]
    fn prompt_strings_and_internal_prompts_load_for_all_languages() {
        for lang in PromptLang::ALL {
            let s = prompt_strings(lang);
            assert!(!s.level_p0_header.trim().is_empty());
            assert!(!s.level_p1_header.trim().is_empty());
            assert!(!s.level_p2_header.trim().is_empty());
            assert!(!s.dynamic_turn_mode_prefix.trim().is_empty());
            assert!(!s.project_guide_missing_notice.trim().is_empty());

            let curator = memory_curator_system_prompt(lang);
            assert!(!curator.trim().is_empty());
            // 无论中英文记忆整理提示词，均必须保留 5 个机器解析用规范小节标题
            for section in [
                "## 身份",
                "## 交互偏好",
                "## 工程偏好",
                "## 审美偏好",
                "## 环境",
            ] {
                assert!(
                    curator.contains(section),
                    "memory_curator ({:?}) 缺少规范小节 {}",
                    lang,
                    section
                );
            }

            let reviewer = review_system_prompt(lang);
            assert!(reviewer.contains("OK"));
            assert!(reviewer.contains("NO:"));
        }
    }

    #[test]
    fn prompt_templates_preserve_placeholders_and_render_cleanly() {
        for lang in PromptLang::ALL {
            assert!(embedded_template(lang, "sandbox.md").contains("{{workspace}}"));
            assert!(embedded_template(lang, "personal_rules_wrap.md").contains("{{body}}"));
            assert!(embedded_template(lang, "project_guide_wrap.md").contains("{{body}}"));
            let sub_env = embedded_template(lang, "subagent_env.md");
            assert!(sub_env.contains("{{cwd}}"));
            assert!(sub_env.contains("{{sandbox_line}}"));
            assert!(sub_env.contains("{{os}}"));

            let cap_tpl = embedded_capabilities_template(lang);
            for ph in [
                "{{read}}",
                "{{write}}",
                "{{run_commands}}",
                "{{orchestrate}}",
                "{{delegate_line}}",
                "{{switch_mode}}",
            ] {
                assert!(
                    cap_tpl.contains(ph),
                    "capabilities_block ({:?}) 缺少占位符 {}",
                    lang,
                    ph
                );
            }

            let main_ws = get_system_prompt_for(
                lang,
                "developer",
                "edit",
                Some(std::path::Path::new("E:\\proj")),
                Some("## Rule\n- keep clean"),
            );
            assert!(
                !main_ws.contains("{{"),
                "主提示词 ({:?}) 残留未替换占位符",
                lang
            );
            let sub_ws = get_subagent_system_prompt_for(
                lang,
                "E:\\proj",
                Some("E:\\proj"),
                Some("## Rule\n- keep clean"),
            );
            assert!(
                !sub_ws.contains("{{"),
                "子代理提示词 ({:?}) 残留未替换占位符",
                lang
            );
        }
    }

    #[test]
    fn english_system_prompt_has_strict_level_order_and_no_chinese_shell_leak() {
        let with_ws = get_system_prompt_for(
            PromptLang::En,
            "developer",
            "edit",
            Some(std::path::Path::new("E:\\proj")),
            Some("## Hard Rules\n- Use strict types"),
        );
        let p0 = with_ws
            .find("## P0 · Critical Priority")
            .expect("EN P0 header");
        let p1 = with_ws
            .find("## P1 · Core Guidelines")
            .expect("EN P1 header");
        let p2 = with_ws.find("## P2 · Reference").expect("EN P2 header");
        assert!(p0 < p1 && p1 < p2, "英文分级顺序必须为 P0 < P1 < P2");
        assert!(with_ws.contains("locked to the sandbox: 'E:\\proj'"));
        assert!(with_ws.contains("Project Development Guide"));
        assert!(!with_ws.contains("## P0 · 最高优先级"));
        assert!(!with_ws.contains("当前工作目录已锁定为沙箱"));

        let without_ws = get_system_prompt_for(PromptLang::En, "user", "edit", None, None);
        assert!(without_ws.contains("non-sandbox session"));
        assert!(!without_ws.contains("非沙箱会话"));
    }

    #[test]
    fn disk_override_and_baseline_are_isolated_per_language() {
        let dir = tmp_dir("lang_isolation");
        let zh_target = prompt_override_path_in(&dir, PromptLang::Zh, "base_p2.md");
        std::fs::create_dir_all(zh_target.parent().unwrap()).expect("mkdir zh");
        std::fs::write(&zh_target, "仅中文自定义覆盖").expect("write zh override");
        write_baseline_entry_at(
            &dir.join("zh").join(BASELINE_FILE_NAME),
            "base_p2.md",
            &builtin_fingerprint_for(PromptLang::Zh, "base_p2.md"),
        );

        // 中文读到磁盘覆盖且基线为 UpToDate；英文保持内置原文且为 NotCustomized
        assert_eq!(
            &*resolve_prompt_from_lang(&dir, PromptLang::Zh, "base_p2.md"),
            "仅中文自定义覆盖"
        );
        assert_eq!(
            builtin_prompt_state_from_lang(&dir, PromptLang::Zh, "base_p2.md"),
            BuiltinPromptState::UpToDate
        );
        assert_eq!(
            &*resolve_prompt_from_lang(&dir, PromptLang::En, "base_p2.md"),
            embedded_prompt_for(PromptLang::En, "base_p2.md")
        );
        assert_eq!(
            builtin_prompt_state_from_lang(&dir, PromptLang::En, "base_p2.md"),
            BuiltinPromptState::NotCustomized
        );

        // custom_rules.md 留在根目录，中英文共用同一份个人开发规范
        let custom_path = prompt_override_path_in(&dir, PromptLang::En, "custom_rules.md");
        assert_eq!(custom_path, dir.join("custom_rules.md"));
        std::fs::write(&custom_path, "- Shared global rule").expect("write custom");
        assert_eq!(
            &*resolve_prompt_from_lang(&dir, PromptLang::Zh, "custom_rules.md"),
            "- Shared global rule"
        );
        assert_eq!(
            &*resolve_prompt_from_lang(&dir, PromptLang::En, "custom_rules.md"),
            "- Shared global rule"
        );

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn legacy_override_migration_moves_registered_files_to_zh_and_keeps_custom_rules() {
        let dir = tmp_dir("legacy_migration");
        std::fs::create_dir_all(dir.join("mode")).expect("mkdir mode");
        std::fs::write(dir.join("base_p0.md"), "老版自定义 P0").expect("write legacy p0");
        std::fs::write(dir.join("mode/edit.md"), "老版编辑模式").expect("write legacy edit");
        std::fs::write(dir.join(BASELINE_FILE_NAME), "{}").expect("write legacy baseline");
        std::fs::write(dir.join("custom_rules.md"), "- 我的个人规范").expect("write custom");

        migrate_legacy_prompt_overrides_in(&dir);

        assert!(!dir.join("base_p0.md").exists());
        assert!(!dir.join("mode/edit.md").exists());
        assert!(!dir.join(BASELINE_FILE_NAME).exists());
        assert_eq!(
            std::fs::read_to_string(dir.join("zh/base_p0.md")).unwrap(),
            "老版自定义 P0"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("zh/mode/edit.md")).unwrap(),
            "老版编辑模式"
        );
        assert!(dir.join("zh").join(BASELINE_FILE_NAME).is_file());
        // custom_rules.md 必须留在根目录不被挪走
        assert_eq!(
            std::fs::read_to_string(dir.join("custom_rules.md")).unwrap(),
            "- 我的个人规范"
        );

        // 幂等性：即使根目录再次出现同名旧文件，绝不覆盖新版 zh/base_p0.md
        std::fs::write(dir.join("zh/base_p0.md"), "新版 P0").expect("update new");
        std::fs::write(dir.join("base_p0.md"), "迟到旧版").expect("write stray legacy");
        migrate_legacy_prompt_overrides_in(&dir);
        assert_eq!(
            std::fs::read_to_string(dir.join("zh/base_p0.md")).unwrap(),
            "新版 P0"
        );

        std::fs::remove_dir_all(&dir).ok();
    }
}
