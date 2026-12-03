//! # project_guide.rs — 项目核心规范与专属技能读写工具
//!
//! 承载主 Agent 维护当前绑定项目知识资产的 3 个按需工具：
//! - `read_project_guide()`: 读取 `PROJECT.md` 核心规范并列出当前项目专属技能清单
//! - `save_project_guide()`: 写入整篇或局部更新指定小节，同时同步会话内注入基线（不破坏前缀缓存）
//! - `save_project_skill()`: 为当前项目新建/更新/删除专属 `SKILL.md`（长流程手册、样式体系、发布 SOP 等）
//!
//! ## 约束
//! - 仅针对已绑定项目的会话可用（依赖 `SessionContext.project_id`）；非项目会话直接返回明确提示
//! - 所有文件保存在 `<agent_home>/projects/<project_id>/` 下，不污染目标代码仓库

use tauri::Manager;

use crate::core::runtime::{effective_project_id, SessionManager};
use crate::core::session::project_knowledge::{
    delete_project_skill, extract_guide_section, load_project_skills, read_project_guide as load_guide,
    save_project_skill as persist_skill, update_project_guide_section, write_project_guide,
    PROJECT_GUIDE_MAX_CHARS,
};
use crate::core::tools::framework;

async fn require_project_id(
    app: &tauri::AppHandle,
    session_id: &str,
) -> Result<String, framework::ToolCallResult> {
    match effective_project_id(app, session_id).await {
        Some(pid) if !pid.trim().is_empty() => Ok(pid),
        _ => Err(framework::ToolCallResult::error(
            "当前会话未绑定项目，无法读写项目级开发规范或项目专属技能。请先在项目下创建或打开会话。"
                .to_string(),
        )),
    }
}

/// ReadProjectGuide：读取项目核心规范全文（或指定小节）及本项目专属技能清单。
pub async fn read_project_guide(
    app: &tauri::AppHandle,
    input: &serde_json::Value,
    session_id: &str,
) -> framework::ToolCallResult {
    let project_id = match require_project_id(app, session_id).await {
        Ok(id) => id,
        Err(err) => return err,
    };

    let section = input["section"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let guide = load_guide(&project_id);
    let skills = load_project_skills(&project_id);

    let mut out = String::new();
    match (guide.as_deref(), section) {
        (Some(body), Some(sec)) => match extract_guide_section(body, sec) {
            Some(part) => {
                out.push_str(&part);
                out.push('\n');
            }
            None => {
                out.push_str(&format!(
                    "项目核心规范中未找到小节「{}」。以下是完整内容：\n\n{}\n",
                    sec, body
                ));
            }
        },
        (Some(body), None) => {
            out.push_str(body);
            out.push('\n');
        }
        (None, _) => {
            out.push_str("本项目尚未建立核心开发规范文档（PROJECT.md）。\n");
        }
    }

    if skills.is_empty() {
        out.push_str("\n【本项目专属技能】暂无。\n");
    } else {
        out.push_str("\n【本项目专属技能】（可通过 LoadSkill 按名称加载）:\n");
        for skill in &skills {
            out.push_str(&format!("- {}: {}\n", skill.name, skill.description));
        }
    }

    framework::ToolCallResult::ok(out)
}

/// SaveProjectGuide：写入或局部更新项目核心规范（PROJECT.md）。
pub async fn save_project_guide(
    app: &tauri::AppHandle,
    input: &serde_json::Value,
    session_id: &str,
) -> framework::ToolCallResult {
    let project_id = match require_project_id(app, session_id).await {
        Ok(id) => id,
        Err(err) => return err,
    };

    let mode = input["mode"].as_str().unwrap_or("replace").trim();
    let content = input["content"].as_str().unwrap_or("");

    let write_result = match mode {
        "replace" => write_project_guide(&project_id, content),
        "update_section" => {
            let section = input["section"].as_str().unwrap_or("");
            update_project_guide_section(&project_id, section, content)
        }
        other => Err(format!(
            "不支持的 mode '{}'，请传 \"replace\"（整篇写入）或 \"update_section\"（更新指定小节）。",
            other
        )),
    };

    match write_result {
        Ok((path, latest_body)) => {
            // Agent 刚刚亲手写完的内容已经存在于本轮工具调用历史里，同步更新会话基线，
            // 避免下一轮重复注入同一份 Diff；同时保持 system_prompt_cache 不动，零缓存雪崩。
            if let Some(manager) = app.try_state::<SessionManager>() {
                let ctx = manager.get_or_create(session_id).await;
                *ctx.injected_project_guide.lock().await = Some(latest_body.clone());
            }
            let char_count = latest_body.chars().count();
            framework::ToolCallResult::ok(format!(
                "项目核心开发规范已保存（模式: {}，当前长度: {}/{} 字符，位置: {}）。新开对话及子 Agent 将自动继承该规范，本会话下次上下文压缩时也会自动收编进系统提示词。",
                mode,
                char_count,
                PROJECT_GUIDE_MAX_CHARS,
                path.display()
            ))
        }
        Err(err) => framework::ToolCallResult::error(err),
    }
}

/// SaveProjectSkill：为当前绑定项目新建、更新或删除专属技能（SKILL.md）。
pub async fn save_project_skill(
    app: &tauri::AppHandle,
    input: &serde_json::Value,
    session_id: &str,
) -> framework::ToolCallResult {
    let project_id = match require_project_id(app, session_id).await {
        Ok(id) => id,
        Err(err) => return err,
    };

    let action = input["action"].as_str().unwrap_or("save").trim();
    let name = input["name"].as_str().unwrap_or("");

    match action {
        "save" => {
            let description = input["description"].as_str().unwrap_or("");
            let body = input["body"].as_str().unwrap_or("");
            match persist_skill(&project_id, name, description, body) {
                Ok(path) => framework::ToolCallResult::ok(format!(
                    "项目专属技能 '{}' 已保存（{}）。后续对话中可通过 GetToolCatalog 发现并用 LoadSkill(name=\"{}\") 加载，也可在 RunSubagent 的 skills 参数中直接注入子 Agent。",
                    name.trim(),
                    path.display(),
                    name.trim()
                )),
                Err(err) => framework::ToolCallResult::error(err),
            }
        }
        "delete" => match delete_project_skill(&project_id, name) {
            Ok(true) => framework::ToolCallResult::ok(format!(
                "已删除项目专属技能 '{}'。",
                name.trim()
            )),
            Ok(false) => framework::ToolCallResult::ok(format!(
                "项目专属技能 '{}' 不存在，无需删除。",
                name.trim()
            )),
            Err(err) => framework::ToolCallResult::error(err),
        },
        other => framework::ToolCallResult::error(format!(
            "不支持的 action '{}'，请传 \"save\" 或 \"delete\"。",
            other
        )),
    }
}
