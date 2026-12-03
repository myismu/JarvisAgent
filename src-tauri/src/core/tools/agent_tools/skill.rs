//! # skill.rs — 技能加载工具
//!
//! 按名称从 skills 目录加载技能知识文件。
//!
//! ## 关键导出
//! - `load_skill()`: 按名称加载技能知识

use super::super::load_skills_for_project;
use crate::core::tools::framework;
use tauri::Manager;

/// 加载技能（支持全局技能与当前项目专属技能，同名时项目级优先）
pub async fn load_skill(
    app: &tauri::AppHandle,
    input: &serde_json::Value,
    session_id: &str,
) -> framework::ToolCallResult {
    let skill_name = input["name"].as_str().unwrap_or("");
    if let Some(manager) = app.try_state::<crate::core::runtime::SessionManager>() {
        let ctx = manager.get_or_create(session_id).await;
        let scope = crate::core::runtime::active_run_scope_key(app, session_id).await;
        let key = format!("{}:{}", scope, skill_name.to_ascii_lowercase());
        let mut cache = ctx.dedupe_cache.lock().await;
        let state = cache.entry("skill".to_string()).or_default();
        if let Some(entry) = state.get_mut(&key) {
            entry.suppressed_count += 1;
            return framework::ToolCallResult::error(format!(
                "Repeated LoadSkill blocked: skill '{}' was already loaded in this agent run. Use the previous skill content instead of loading it again. Suppressed duplicate #{}.",
                entry.display, entry.suppressed_count
            ));
        }
        state.insert(
            key,
            crate::core::runtime::ToolDedupeCacheEntry {
                display: skill_name.to_string(),
                suppressed_count: 0,
                running: false,
            },
        );
    }
    let project_id = crate::core::runtime::effective_project_id(app, session_id).await;
    let (skills, project_skill_names) = load_skills_for_project(project_id.as_deref());
    let activations = crate::infra::config::app_config::get_all_skill_activations();
    match skills.iter().find(|s| s.name == skill_name) {
        Some(skill) => {
            let is_project_skill = project_skill_names.contains(&skill.name);
            let active = is_project_skill || activations.get(&skill.name).copied().unwrap_or(true);
            if !active {
                return framework::ToolCallResult::error(format!(
                    "技能 '{}' 未激活，请在技能管理中启用后再使用。",
                    skill_name
                ));
            }
            let scope_attr = if is_project_skill {
                "project"
            } else {
                "global"
            };
            framework::ToolCallResult::ok(format!(
                "<skill name=\"{}\" scope=\"{}\">\n{}\n</skill>",
                skill.name, scope_attr, skill.body
            ))
        }
        None => {
            let available: Vec<String> = skills
                .iter()
                .filter(|s| {
                    project_skill_names.contains(&s.name)
                        || activations.get(&s.name).copied().unwrap_or(true)
                })
                .map(|s| s.name.clone())
                .collect();
            framework::ToolCallResult::error(format!(
                "错误：未找到技能 '{}'。可用技能: {:?}",
                skill_name, available
            ))
        }
    }
}
