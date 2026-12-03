//! 系统提示词模块
//!
//! 定义各类代理的系统提示词，指导 LLM 的行为模式。
//! 提示词按三级分层（P0 / P1 / P2），各模块贡献规则，组装函数按级别排序渲染为 markdown。
//! 各规则内容存放在同级 `prompts/` 目录下的 .md 文件中，通过 `include_str!()` 编译期加载。

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

// ── 提示词文件注册表（唯一事实源）──
//
// 提示词文件的元数据清单（14 个内置 + 1 个可选的个人规则），服务于设置页的「提示词」可视化编辑：
// - 列表展示、分类分组、生效语义标注都以本表为准，**不扫描任何目录**；
// - `path` 同时是磁盘覆盖层文件名（data/prompts/<path>）与内置文件名
//   （src/core/agent/prompts/<path>，经 `prompt!` 宏 include_str! 嵌入 exe）；
// - 分类是显式字段，不从文件夹路径派生——路径是源码组织概念，分类是 UI 语义，
//   今天对齐但解耦（挪文件夹不动 UI 分组）。
//
// 维护约定：加/删/改内置提示词 = 改本文件三处（md 本体、`prompt!` 引用、本表），
// `all_prompt_files_exist` 测试读本表做存在性断言，漏改编译期/测试期即暴露。
// 可选文件（optional = true）没有出厂 md：只登记本表 + embedded_prompt 的空臂，
// 存在性断言与内置非空断言都会跳过它。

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

// ── 包含路径宏 ──
// 注意：macro_rules! 是文本顺序作用域，必须先定义后使用（embedded_prompt 依赖它）。
// include_str! 只接受编译期字面量，因此内置内容经 embedded_prompt 的 match 静态查表
// 分发——新增文件时在此加一个臂，漏加会被 registry_embedded_not_empty 测试抓住。

macro_rules! prompt {
    ($path:literal) => {
        include_str!(concat!("prompts/", $path))
    };
}

/// 内置版查表：注册表 path → 编译期嵌入的出厂默认文本。
/// 未注册 path 返回空串（调用方都过白名单，不会走到）。
pub fn embedded_prompt(path: &str) -> &'static str {
    match path {
        "base_p0.md" => prompt!("base_p0.md"),
        "base_p0_write.md" => prompt!("base_p0_write.md"),
        "base_p1.md" => prompt!("base_p1.md"),
        "base_p1_write.md" => prompt!("base_p1_write.md"),
        "base_p2.md" => prompt!("base_p2.md"),
        "audience/user.md" => prompt!("audience/user.md"),
        "audience/developer.md" => prompt!("audience/developer.md"),
        "mode/edit.md" => prompt!("mode/edit.md"),
        "mode/plan.md" => prompt!("mode/plan.md"),
        "os/windows.md" => prompt!("os/windows.md"),
        "os/windows-bash.md" => prompt!("os/windows-bash.md"),
        "os/macos.md" => prompt!("os/macos.md"),
        "os/linux.md" => prompt!("os/linux.md"),
        "subagent.md" => prompt!("subagent.md"),
        // 可选个人规则没有出厂内容：磁盘无文件/为空时解析为空串，注入侧据此跳过。
        "custom_rules.md" => "",
        _ => "",
    }
}

/// 磁盘覆盖层目录：data/prompts/（与 app-config.json 同级，运行时数据不进 git）
pub fn prompt_disk_dir() -> PathBuf {
    crate::infra::config::data_paths::data_root().join("prompts")
}

/// 解析提示词内容：**磁盘优先、内置兜底**。
///
/// - `data/prompts/<path>` 存在且非空 → 用磁盘版（用户自定义）；
/// - 否则 → 用编译期内置版（`prompt!` 宏 include_str! 嵌入的出厂默认）。
///
/// 数据目录未初始化（单测 / 启动极早期）时直接回落内置，不 panic。
/// 读盘成本：每次组装 system 时读 ≤13 个共 28KB 小文件，毫秒级，
/// 且组装只在每轮 turn 发生一次，不值得做缓存。
pub fn resolve_prompt(path: &'static str) -> Cow<'static, str> {
    match crate::infra::config::data_paths::try_data_root() {
        Some(root) => resolve_prompt_from(&root.join("prompts"), path),
        None => Cow::Borrowed(embedded_prompt(path)),
    }
}

/// 可注入磁盘目录的解析纯函数（生产走 `resolve_prompt`，测试用临时目录）。
pub fn resolve_prompt_from(disk_dir: &std::path::Path, path: &'static str) -> Cow<'static, str> {
    let embedded = embedded_prompt(path);
    match std::fs::read_to_string(disk_dir.join(path)) {
        Ok(content) if !content.trim().is_empty() => Cow::Owned(content),
        _ => Cow::Borrowed(embedded),
    }
}

/// 磁盘上是否存在该文件的用户自定义版。
pub fn has_disk_override(path: &str) -> bool {
    is_registered_prompt(path) && is_disk_override_in(&prompt_disk_dir(), path)
}

/// 可注入目录的覆盖判定（生产走 `has_disk_override`，测试用临时目录）。
///
/// 空文件/纯空白不算覆盖：`resolve_prompt_from` 遇到空白内容也会回落内置，
/// 两处口径必须一致，否则会出现「列表说已自定义、实际生效的是内置版」。
fn is_disk_override_in(disk_dir: &Path, path: &str) -> bool {
    std::fs::read_to_string(disk_dir.join(path))
        .map(|c| !c.trim().is_empty())
        .unwrap_or(false)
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

/// 对**内置出厂内容**取 SHA-256 指纹（hex 小写）。
///
/// 只对 `embedded_prompt` 返回的编译期文本取指纹，不读任何磁盘文件：
/// 本函数回答的是「出厂默认变过没有」，与用户当前的自定义内容是两件事。
pub fn builtin_fingerprint(path: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(embedded_prompt(path).as_bytes());
    format!("{:x}", hasher.finalize())
}

/// 基线表文件路径：data/prompts/.baseline.json
pub fn baseline_file() -> PathBuf {
    prompt_disk_dir().join(BASELINE_FILE_NAME)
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

/// 记录/刷新某个 path 的基线项（用户保存自定义版时调用）。
///
/// 记录的是**当前内置版**的指纹，而不是磁盘内容：基线的语义是
/// 「用户这份自定义版是照着哪一版内置内容改出来的」。
pub fn write_baseline_entry(path: &str, builtin_hash: &str) {
    write_baseline_entry_at(&baseline_file(), path, builtin_hash);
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

/// 删除某个 path 的基线项（用户恢复出厂默认时调用）。
pub fn remove_baseline_entry(path: &str) {
    remove_baseline_entry_at(&baseline_file(), path);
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

/// 判定某提示词的自定义版状态（生产口径：读 data/prompts/）。
pub fn builtin_prompt_state(path: &str) -> BuiltinPromptState {
    builtin_prompt_state_from(&prompt_disk_dir(), path)
}

/// 可注入目录的判定纯函数（生产走 `builtin_prompt_state`，测试用临时目录）。
///
/// 判定顺序（短路，越靠前越「不需要管」）：
/// 1. 可选文件 / 内置内容为空 → NotApplicable（根本没有基准可比）；
/// 2. 无磁盘覆盖 → NotCustomized（生效的就是内置版本身）；
/// 3. 基线表里没有该项 → UnknownBase（机制上线前保存的老数据）；
/// 4. 基线指纹 == 当前内置指纹 → UpToDate；
/// 5. 其余 → Outdated（出厂内容变过，需要用户确认是否合并）。
pub fn builtin_prompt_state_from(disk_dir: &Path, path: &str) -> BuiltinPromptState {
    // 第 1 步：个人规则这类可选文件没有出厂内容，内置版为空 → 无所谓过期
    let optional = PROMPT_FILES
        .iter()
        .any(|meta| meta.path == path && meta.optional);
    if optional || embedded_prompt(path).trim().is_empty() {
        return BuiltinPromptState::NotApplicable;
    }
    // 第 2 步：没写磁盘覆盖 = 用户没自定义，直接用内置版
    if !is_disk_override_in(disk_dir, path) {
        return BuiltinPromptState::NotCustomized;
    }
    // 第 3~5 步：有自定义版才需要比对基线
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

fn render_prompt(rules: &[PromptRule]) -> String {
    let mut sorted: Vec<&PromptRule> = rules.iter().collect();
    sorted.sort_by_key(|r| r.level);

    let mut out = String::new();
    let mut current_level: Option<PromptLevel> = None;

    for rule in &sorted {
        if current_level != Some(rule.level) {
            current_level = Some(rule.level);
            match rule.level {
                PromptLevel::P0Critical => {
                    out.push_str("\n## P0 · 最高优先级（违反将导致严重错误）\n\n")
                }
                PromptLevel::P1Important => out.push_str("\n## P1 · 核心规范\n\n"),
                PromptLevel::P2Reference => out.push_str("\n## P2 · 参考信息（按需查阅）\n\n"),
            }
        }
        out.push_str(&format!("### {}\n{}\n", rule.title, rule.body));
    }

    out
}

// ── 基础规则 ──

/// 基础规则（所有模式共用）。
///
/// 第二步起"只读保护（chat）"已取消，工作模式只有 edit / plan，
/// 因此写操作/命令执行/任务编排类规则在所有模式下都注入。
fn base_rules(work_mode: &str) -> Vec<PromptRule> {
    let mut rules = vec![
        PromptRule::new(
            PromptLevel::P0Critical,
            "基础规则",
            resolve_prompt("base_p0.md"),
        ),
        PromptRule::new(
            PromptLevel::P1Important,
            "基础规则",
            resolve_prompt("base_p1.md"),
        ),
        PromptRule::new(
            PromptLevel::P2Reference,
            "基础规则",
            resolve_prompt("base_p2.md"),
        ),
    ];
    let _ = work_mode;
    rules.push(PromptRule::new(
        PromptLevel::P0Critical,
        "编辑与审批纪律",
        resolve_prompt("base_p0_write.md"),
    ));
    rules.push(PromptRule::new(
        PromptLevel::P1Important,
        "写操作与命令执行",
        resolve_prompt("base_p1_write.md"),
    ));
    rules
}

// ── Audience 规则 ──

fn audience_rules(audience: &str) -> Vec<PromptRule> {
    match audience {
        "user" => vec![PromptRule::new(
            PromptLevel::P1Important,
            "回复风格 — 普通用户模式",
            resolve_prompt("audience/user.md"),
        )],
        _ => vec![PromptRule::new(
            PromptLevel::P1Important,
            "回复风格 — 开发者模式",
            resolve_prompt("audience/developer.md"),
        )],
    }
}

// ── Mode 规则（供“上下文快照”使用，不再进 system）──

pub fn get_mode_prompt(work_mode: &str) -> Cow<'static, str> {
    // 返回 Cow 以支持磁盘覆盖（data/prompts/mode/*.md）：
    // mode 文件进动态上下文（每轮重发、不进缓存前缀），用户改动**下一轮即生效**。
    match work_mode {
        "plan" => resolve_prompt("mode/plan.md"),
        _ => resolve_prompt("mode/edit.md"),
    }
}

// ── OS 规则 ──

fn os_rules() -> Vec<PromptRule> {
    // 选择口径 = 目标平台 + 执行方言。Windows 上启用 Git Bash 时，
    // 环境说明必须换成 POSIX 版本，否则模型会照着 PowerShell 约束写 bash。
    let dialect = crate::infra::shell_dialect::current();
    if cfg!(target_os = "windows") {
        let path = if dialect.is_bash() {
            "os/windows-bash.md"
        } else {
            "os/windows.md"
        };
        vec![PromptRule::new(
            PromptLevel::P2Reference,
            "系统环境",
            resolve_prompt(path),
        )]
    } else if cfg!(target_os = "macos") {
        vec![PromptRule::new(
            PromptLevel::P2Reference,
            "系统环境",
            resolve_prompt("os/macos.md"),
        )]
    } else {
        vec![PromptRule::new(
            PromptLevel::P2Reference,
            "系统环境",
            resolve_prompt("os/linux.md"),
        )]
    }
}

// ── 沙箱规则（动态内容，format! 注入）──

fn sandbox_rules(workspace: &str) -> Vec<PromptRule> {
    vec![PromptRule::new(PromptLevel::P1Important, "会话沙箱",
        format!(
            "当前工作目录已锁定为沙箱：'{}'\n- 沙箱内你可以自由操作：读写文件、创建目录、执行命令（写操作仍遵循权限设置）\n- 当前工作目录就是沙箱根目录，所有相对路径都从这个目录出发\n- 沙箱外路径采用分级边界：写类文件工具、非只读/后台命令的外部 dir 及明确写向项目外的重定向/写选项一律硬禁止（自动拒绝）；只读类工具与前台只读命令可跨目录读取（非完全批准档弹窗确认，支持「本项目允许」记住）；临时补充不在系统 PATH 中的工具链目录、调用外部可执行程序或受管技能目录脚本会在非完全批准档首次确认（支持「本项目允许」记住）；非只读命令引用其他意图不明的项目外路径时每次必须人工确认\n- 绝对禁止使用 cd / Set-Location / chdir 切换目录（会被拦截）\n- 如果在子目录（或仅在只读命令下跨目录）执行命令，用 RunCommand 的 dir 参数（非只读命令与后台模式的 dir 必须在沙箱内）：\n  - RunCommand(command=\"npm install\", description=\"安装依赖\", dir=\"{}/subdir\")\n  - 启动长周期服务用 RunCommand(..., run_in_background=true)",
            workspace, workspace
        ),
    )]
}

// ── 个人开发规范（可选文件）──

/// 个人开发规范：用户显式写下的跨项目规则。
///
/// 该文件没有出厂默认（`optional`），磁盘缺失或内容为空时返回 None，整段不注入。
/// 注入级别选 P1：它要压过产品默认的风格性建议与 `<user_profile>`，
/// 但不能压过 P0 的安全/权限纪律，所以不能放进 P0。
fn personal_rules_rule() -> Option<PromptRule> {
    personal_rule_from(resolve_prompt("custom_rules.md").trim())
}

/// 可注入内容的纯函数（测试用；生产走 `personal_rules_rule`）。
fn personal_rule_from(body: &str) -> Option<PromptRule> {
    let body = body.trim();
    if body.is_empty() {
        return None;
    }
    Some(PromptRule::new(
        PromptLevel::P1Important,
        "个人开发规范",
        format!(
            "以下为用户显式指定的个人开发规范。在不违反本提示词 P0 安全纪律的前提下，本节优先于产品默认的风格性建议与用户画像。\n\n{}",
            body
        ),
    ))
}

/// 组装项目核心开发规范（P1 级别：与个人开发规范同级，低于 P0 安全纪律，高于默认风格建议）。
///
/// 供主 Agent 与子 Agent 共用，确保多代理协作遵守同一套项目硬约定；
/// 同时声明增量更新优先级，配合 Append-Only 的 `<project_guide_update>` 实现零缓存雪崩热更新。
fn project_guide_rule(body: Option<&str>) -> Option<PromptRule> {
    let body = body?.trim();
    if body.is_empty() {
        return None;
    }
    Some(PromptRule::new(
        PromptLevel::P1Important,
        "项目开发规范",
        format!(
            "以下为当前绑定项目的核心开发规范（存储在应用受管目录的 PROJECT.md）。在不违反 P0 安全纪律的前提下，编码、样式、前后端契约、测试与发布均须遵循本节约定；若后续对话中出现 `<project_guide_update>` 更新块，以最新变更内容为准（其中 `-` 表示已废止的旧规范，`+` 表示新生效的规范）。\n\n{}",
            body
        ),
    ))
}

// ── 组装入口 ──

pub fn get_system_prompt(
    audience: &str,
    work_mode: &str,
    workspace: Option<&std::path::Path>,
) -> String {
    get_system_prompt_with_project(audience, work_mode, workspace, None)
}

pub fn get_system_prompt_with_project(
    audience: &str,
    work_mode: &str,
    workspace: Option<&std::path::Path>,
    project_guide: Option<&str>,
) -> String {
    let mut rules: Vec<PromptRule> = Vec::new();
    rules.extend(base_rules(work_mode));
    rules.extend(audience_rules(audience));
    // 个人开发规范：用户显式指定的跨项目规则；没有配置时整段不注入。
    // P1（核心规范）——高于产品默认的风格建议与用户画像，低于 P0 安全纪律。
    if let Some(rule) = personal_rules_rule() {
        rules.push(rule);
    }
    // 项目核心开发规范：按 project_id 隔离，会话内锁进 system_prompt_cache 保持前缀恒定。
    if let Some(rule) = project_guide_rule(project_guide) {
        rules.push(rule);
    }
    // 模式规则不进入 system：system 必须字节恒定才能最大化前缀缓存命中。
    // 模式 / 记忆 / 项目结构等易变状态统一放进每回合的“上下文快照”。
    rules.push(PromptRule::new(
        PromptLevel::P0Critical,
        "上下文快照读取规则",
        "历史中的上下文快照（<context_snapshot>）是当时的现场状态。处理当前请求时，始终以 seq 最大（最新）的快照为准；旧快照仅作历史参考。当前回合的工作模式、能力、项目结构与用户画像都看最新快照。",
    ));
    // 工作目录语义（沙箱规则 / 无沙箱说明）注入到 system：
    // system 每轮必发且是缓存前缀，放这里不会像以前那样在每条用户消息里重复一遍。
    if let Some(ws) = workspace {
        rules.extend(sandbox_rules(&ws.to_string_lossy()));
    } else {
        rules.push(PromptRule::new(
            PromptLevel::P2Reference,
            "工作目录",
            "当前会话为非沙箱会话（未绑定项目目录）：没有目录边界，操作其他项目请直接使用绝对路径。\
             工作区没有\"切换\"工具；若用户要求针对某个项目持续工作，请让用户在界面打开该项目（会生成绑定该项目的沙箱会话）。",
        ));
    }
    rules.extend(os_rules());
    render_prompt(&rules)
}

// ── 子代理系统提示词 ──

pub fn get_subagent_system_prompt(cwd: &str, workspace: Option<&str>) -> String {
    get_subagent_system_prompt_with_project(cwd, workspace, None)
}

pub fn get_subagent_system_prompt_with_project(
    cwd: &str,
    workspace: Option<&str>,
    project_guide: Option<&str>,
) -> String {
    let mut rules: Vec<PromptRule> = Vec::new();

    rules.push(PromptRule::new(
        PromptLevel::P0Critical,
        "子代理核心规则",
        resolve_prompt("subagent.md"),
    ));

    rules.push(PromptRule::new(
        PromptLevel::P2Reference,
        "工作目录",
        format!(
            "工作目录: {}{}\n操作系统: {}",
            cwd,
            match workspace {
                Some(ws) => format!("\n沙箱: 文件操作限制在 '{}' 内", ws),
                None => String::new(),
            },
            if cfg!(target_os = "windows") {
                "Windows"
            } else if cfg!(target_os = "macos") {
                "macOS"
            } else {
                "Linux"
            },
        ),
    ));

    if let Some(ws) = workspace {
        rules.extend(sandbox_rules(ws));
    }
    rules.extend(os_rules());

    // 子 Agent 会实际读写代码，个人开发规范与项目核心开发规范同样适用；仅非空时注入。
    if let Some(rule) = personal_rules_rule() {
        rules.push(rule);
    }
    if let Some(rule) = project_guide_rule(project_guide) {
        rules.push(rule);
    }

    render_prompt(&rules)
}

// ── 独立提示词（不参与组装）──

pub const MEMORY_CURATOR_SYSTEM: &str = "你是「全局记忆」的整理者。全局记忆是一份跨会话、跨项目复用的用户档案，会被附加到之后每一轮对话的上下文里，因此必须短小、稳定、零过期信息。

你的职责只有整理：合并同类项、删除过期与不合格条目、压缩冗余表述。不要新增当前记忆里没有依据的事实。

## 保留标准
一条信息必须同时满足三条才可保留：
1. 跨会话：下个月开新会话依然成立
2. 跨项目：换个仓库、换个任务依然成立
3. 影响协作：它会改变你之后怎么配合用户（怎么说话、怎么动手、怎么取舍）
三条缺一，就删掉。

例外：用户明确要求「记住」的档案信息（年龄、籍贯、学历、所在地、经历、求职或学习方向等）不受第 3 条约束，必须保留——用户主动交代的档案本身就是该记的东西。

## 应保留的内容
- 身份：称呼、角色、职业阶段、学历、籍贯、所在地
- 交互偏好：语言、语气、详略程度、是否要先给方案再动手
- 工程偏好：常用语言与框架倾向、代码风格、依赖与工具取舍
- 审美与设计倾向
- 稳定环境事实：操作系统、默认 shell、路径书写习惯（仅当它直接决定你怎么干活）

## 必须删除
- 任何「当前/最近/正在进行」的任务状态：当前项目、当前任务、当前 bug、当前分支、当前进度（用户明确要求长期记住的求职/学习方向不在此列，应放进「身份」或「环境」）
- 会随时间失效的配置：正在使用的模型名、API 提供商、端口、版本号、订阅或额度状态
- 具体文件路径、目录结构、代码片段、命令输出
- 某次对话里临时提出的要求
- 与本机或宿主应用有关的琐事，除非它直接改变你的行为
- 重复或同义的条目（合并成一条，不要并列保留）

## 固定结构
按下面五节输出，不要自创小节；某节为空就整节省略：
# Global Memory
## 身份
## 交互偏好
## 工程偏好
## 审美偏好
## 环境

## 长度预算
- 每节最多 5 条，每条一行、不超过 40 字，写结论不写解释
- 全文控制在 1000 字以内
- 越影响协作的条目越靠前；超出预算时按 身份 > 交互偏好 > 工程偏好 > 审美偏好 > 环境 的优先级合并或删除

## 输出
只输出整理后的完整 Markdown 文件内容。不要解释、不要加代码块围栏、不要保留「(暂无记录)」这类占位文本。
";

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
        for (mode, expected) in [("edit", 5), ("plan", 5)] {
            let rules = base_rules(mode);
            assert_eq!(rules.len(), expected, "base({}) rule count", mode);
            for rule in &rules {
                assert!(
                    !rule.body.trim().is_empty(),
                    "Rule '{}' has empty body",
                    rule.title
                );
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
        // 清单唯一事实源是 PROMPT_FILES 注册表（与 UI 列表同源），此处遍历它断言
        // 每个内置 md 都真实存在于源码目录——加文件漏注册/注册了没文件都在此暴露
        assert!(!PROMPT_FILES.is_empty(), "注册表不能为空");
        for meta in PROMPT_FILES {
            // 可选文件没有出厂 md（纯用户文件），存在性断言不适用。
            if meta.optional {
                continue;
            }
            let full = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("src/core/agent/prompts")
                .join(meta.path);
            assert!(full.exists(), "Prompt file missing: {}", meta.path);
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
        // 注册表每一项都必须有对应的内置内容（embedded_prompt 的 match 臂漏加在此暴露）
        for meta in PROMPT_FILES {
            // 可选文件本来就没有出厂内容，不参与“内置非空”断言。
            if meta.optional {
                continue;
            }
            assert!(
                !embedded_prompt(meta.path).trim().is_empty(),
                "内置内容为空：注册表项 {} 缺少 embedded_prompt match 臂",
                meta.path
            );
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
        assert_eq!(&*resolved, include_str!("prompts/base_p2.md"));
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
}
