//! # prompt.rs — 提示词管理 Tauri 命令（中英双语）
//!
//! 设置页「提示词」tab 的后端：按目标语言（`zh` / `en`）列出/查看/保存/重置提示词文件
//! （14 个双语内置 + 1 个跨语言共用的个人规则），以及拼装后的 system / 动态上下文全文预览。
//!
//! ## 架构（见 `core/agent/prompts/README.md` 与 `docs/backend-architecture/09-提示词系统.md`）
//! - 内置版：`prompts/{zh,en}/` 经 `include_str!` 编译期嵌进 exe（出厂默认，兜底）；
//! - 用户版：内置文件按语言隔离懒落盘于 `data/prompts/{zh,en}/<path>`（只有点保存才写），
//!   个人开发规范 `custom_rules.md` 落在 `data/prompts/custom_rules.md` 跨语言共享；
//! - 恢复默认 = 删除对应语言的磁盘覆盖文件；列表以 `PROMPT_FILES` 注册表为准，不扫描目录；
//! - 基线：按语言独立保存在 `data/prompts/{zh,en}/.baseline.json`，保存时记下对应语言
//!   当时内置版的 SHA-256 指纹，后续通过比对得出 `builtinState`（`BuiltinPromptState::as_str`）。
//! - 老数据兼容：首次访问目录时自动幂等将根目录遗留的非可选覆盖与基线迁入 `data/prompts/zh/`。
//!
//! ## 依赖
//! - Internal: `core::agent::prompts`（注册表 + 双语 resolve + 模板组装）
//! - External: 无（直接 std::fs）

use crate::core::agent::prompts::{
    builtin_fingerprint_for, builtin_prompt_state_for, embedded_prompt_for,
    get_subagent_system_prompt_for, get_system_prompt_for, has_disk_override_for,
    is_registered_prompt, prompt_override_path, remove_baseline_entry_for, resolve_prompt_for,
    write_baseline_entry_for, PromptCategory, PromptFileMeta, PromptLang, PROMPT_FILES,
};
use crate::infra::types::error::CommandError;
use serde::Serialize;

/// 解析前端传入的可选语言参数；省略或传 `"auto"` 时按当前 `UiPreferences` 自动解析。
fn resolve_command_lang(lang: Option<&str>) -> PromptLang {
    lang.and_then(PromptLang::try_parse)
        .unwrap_or_else(PromptLang::from_current_preferences)
}

/// 列表项：注册表元数据 + 磁盘覆盖状态 + 当前生效版体积
#[derive(Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct PromptMeta {
    pub path: String,
    pub display_name: String,
    pub description: String,
    /// UI 分组："base" / "audience" / "mode" / "os" / "subagent"
    pub category: String,
    /// true = 进 system（新会话生效）；false = 进动态上下文（下一轮生效）
    pub goes_into_system: bool,
    /// true = 可选文件：没有出厂默认，未配置时为空、不会被注入
    pub optional: bool,
    /// 磁盘上是否有用户自定义版
    pub customized: bool,
    /// 自定义版相对内置出厂版的状态，取值与 `BuiltinPromptState::as_str` 一致：
    /// "notCustomized" / "upToDate" / "outdated" / "unknownBase" / "notApplicable"
    pub builtin_state: String,
    /// 当前生效版（磁盘版或内置版）的字符数
    pub size_chars: usize,
    /// 仅 os 分类有意义：是否为当前编译平台（UI 标注"本机"）
    pub is_platform_active: bool,
}

/// 详情：编辑器初始内容 + 内置原文（供对比/恢复参考）
#[derive(Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct PromptDetail {
    pub path: String,
    pub display_name: String,
    pub description: String,
    pub goes_into_system: bool,
    /// true = 可选文件：没有出厂默认，未配置时为空
    pub optional: bool,
    /// 当前生效版（磁盘有则磁盘版，否则内置版）——编辑器初始内容
    pub current_content: String,
    /// 内置出厂版原文（"恢复默认"的预览参照）
    pub embedded_content: String,
    pub customized: bool,
    /// 自定义版相对内置出厂版的状态（取值口径同 `PromptMeta::builtin_state`）
    pub builtin_state: String,
}

/// os 分类的"本机"标注：path 里的平台段与编译目标一致才算激活。
fn is_platform_active(meta: &PromptFileMeta) -> bool {
    if meta.category != PromptCategory::Os {
        return false;
    }
    if cfg!(target_os = "windows") {
        meta.path.ends_with("windows.md")
    } else if cfg!(target_os = "macos") {
        meta.path.ends_with("macos.md")
    } else {
        meta.path.ends_with("linux.md")
    }
}

fn char_len(s: &str) -> usize {
    s.chars().count()
}

/// 列出全部提示词文件（以注册表为准，不扫描磁盘目录；按 `lang` 读取对应语言覆盖与基线状态）
#[tauri::command]
pub async fn list_prompts(lang: Option<String>) -> Result<Vec<PromptMeta>, CommandError> {
    let prompt_lang = resolve_command_lang(lang.as_deref());
    Ok(PROMPT_FILES
        .iter()
        .map(|meta| {
            let current = resolve_prompt_for(prompt_lang, meta.path);
            PromptMeta {
                path: meta.path.to_string(),
                display_name: meta.display_name.to_string(),
                description: meta.description.to_string(),
                category: meta.category.as_str().to_string(),
                goes_into_system: meta.goes_into_system,
                optional: meta.optional,
                customized: has_disk_override_for(prompt_lang, meta.path),
                builtin_state: builtin_prompt_state_for(prompt_lang, meta.path)
                    .as_str()
                    .to_string(),
                size_chars: char_len(&current),
                is_platform_active: is_platform_active(meta),
            }
        })
        .collect())
}

/// 获取单个提示词详情（编辑器初始内容 = 指定语言的当前生效版）
#[tauri::command]
pub async fn get_prompt_detail(
    path: String,
    lang: Option<String>,
) -> Result<PromptDetail, CommandError> {
    let prompt_lang = resolve_command_lang(lang.as_deref());
    let meta: &PromptFileMeta = PROMPT_FILES
        .iter()
        .find(|m| m.path == path)
        .ok_or_else(|| CommandError::not_found(format!("未注册的提示词文件：{}", path)))?;
    let customized = has_disk_override_for(prompt_lang, meta.path);
    Ok(PromptDetail {
        path: meta.path.to_string(),
        display_name: meta.display_name.to_string(),
        description: meta.description.to_string(),
        goes_into_system: meta.goes_into_system,
        optional: meta.optional,
        current_content: resolve_prompt_for(prompt_lang, meta.path).into_owned(),
        embedded_content: embedded_prompt_for(prompt_lang, meta.path).to_string(),
        customized,
        builtin_state: builtin_prompt_state_for(prompt_lang, meta.path)
            .as_str()
            .to_string(),
    })
}

/// 保存用户自定义版（懒落盘：按语言写入 `data/prompts/<lang>/<path>`；个人规则写根目录共用）
#[tauri::command]
pub async fn save_prompt(
    path: String,
    content: String,
    lang: Option<String>,
) -> Result<(), CommandError> {
    if !is_registered_prompt(&path) {
        return Err(CommandError::invalid_input(format!(
            "未注册的提示词文件，拒绝保存：{}",
            path
        )));
    }
    if content.trim().is_empty() {
        return Err(CommandError::invalid_input(
            "提示词内容不能为空（想恢复默认请用「恢复默认」删除自定义版）",
        ));
    }
    let prompt_lang = resolve_command_lang(lang.as_deref());
    let target = prompt_override_path(prompt_lang, &path);
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| CommandError::internal(format!("创建目录失败：{}", e)))?;
    }
    std::fs::write(&target, content)
        .map_err(|e| CommandError::internal(format!("写入失败：{}", e)))?;
    write_baseline_entry_for(
        prompt_lang,
        &path,
        &builtin_fingerprint_for(prompt_lang, &path),
    );
    println!(
        "[PROMPT] 用户自定义提示词已保存（{}）：{}",
        prompt_lang.as_str(),
        path
    );
    Ok(())
}

/// 恢复出厂默认（删除指定语言的磁盘覆盖文件，文件不存在则静默成功）
#[tauri::command]
pub async fn reset_prompt(path: String, lang: Option<String>) -> Result<(), CommandError> {
    if !is_registered_prompt(&path) {
        return Err(CommandError::invalid_input(format!(
            "未注册的提示词文件：{}",
            path
        )));
    }
    let prompt_lang = resolve_command_lang(lang.as_deref());
    let target = prompt_override_path(prompt_lang, &path);
    match std::fs::remove_file(&target) {
        Ok(()) => {
            remove_baseline_entry_for(prompt_lang, &path);
            println!(
                "[PROMPT] 提示词已恢复出厂默认（{}）：{}",
                prompt_lang.as_str(),
                path
            );
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            remove_baseline_entry_for(prompt_lang, &path);
            Ok(())
        }
        Err(e) => Err(CommandError::internal(format!("删除失败：{}", e))),
    }
}

/// 预览拼装结果（当前磁盘状态下的真实产物，只读；按 `lang` 展示对应语言拼装结果）。
#[tauri::command]
pub async fn get_assembled_system_prompt(
    target: String,
    audience: String,
    work_mode: Option<String>,
    workspace: Option<String>,
    lang: Option<String>,
) -> Result<String, CommandError> {
    let prompt_lang = resolve_command_lang(lang.as_deref());
    let ws_buf = workspace
        .map(std::path::PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty());
    let mode = match work_mode.as_deref() {
        Some("plan") => "plan",
        _ => "edit",
    };
    match target.as_str() {
        "subagent" => {
            let cwd = ws_buf
                .as_ref()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_else(|| "No session workspace is configured".to_string());
            let ws_str = ws_buf.as_ref().map(|p| p.to_string_lossy().to_string());
            Ok(get_subagent_system_prompt_for(
                prompt_lang,
                &cwd,
                ws_str.as_deref(),
                None,
            ))
        }
        "dynamic" => {
            let caps = crate::core::tools::framework::capabilities::Capabilities::for_work_mode(
                mode,
                &crate::core::tools::framework::registry::ToolFilter::allow_all(),
            );
            Ok(crate::core::agent::build_dynamic_context_for_lang(
                prompt_lang,
                "ACTION",
                &ws_buf,
                &caps,
                mode,
                0,
                None,
            ))
        }
        _ => Ok(get_system_prompt_for(
            prompt_lang,
            &audience,
            "edit",
            ws_buf.as_deref(),
            None,
        )),
    }
}
