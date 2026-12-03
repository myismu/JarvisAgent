//! # project_knowledge.rs — 项目级核心规范与专属技能持久化模块
//!
//! 承载按 `project_id` 隔离的项目知识资产（存放在 `<agent_home>/projects/<project_id>/` 下，
//! 完全不污染目标代码仓库，且独立于工作区快照与回滚）：
//! - `PROJECT.md`: 项目核心开发规范（常驻注入主/子 Agent 的 system_prompt，P1 级别）
//! - `skills/<name>/SKILL.md`: 项目专属技能（样式体系、测试规范、发布流程等，按需加载）
//!
//! ## 关键导出
//! - `read_project_guide()` / `write_project_guide()` / `update_project_guide_section()`: 核心规范读写
//! - `build_project_guide_update_block()`: 计算 A 规范 → B 规范的精准 Diff 更新块（Append-Only，保缓存）
//! - `load_project_skills()` / `save_project_skill()` / `delete_project_skill()`: 项目专属技能读写

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};

use similar::TextDiff;

use crate::infra::types::models::Skill;

/// 项目核心规范（PROJECT.md）的字符长度上限：保证常驻 system_prompt 时高信噪比、不膨胀。
pub const PROJECT_GUIDE_MAX_CHARS: usize = 4000;

/// 单个项目专属技能正文的最大字符长度上限。
pub const PROJECT_SKILL_MAX_CHARS: usize = 16_000;

/// 局部小改与大重构的 Diff 比例阈值：变动行超过 50% 时除 Diff 外一并附带最新完整规范。
const FULL_BODY_DIFF_THRESHOLD: f64 = 0.5;

/// 推荐的项目核心规范标准小节名（供工具 schema 和提示词引用）。
pub const RECOMMENDED_GUIDE_SECTIONS: [&str; 6] = [
    "技术栈与目录职责",
    "开发硬规范",
    "前后端数据契约",
    "测试与构建命令",
    "已废弃约定",
    "项目专属技能索引",
];

static PROJECT_KNOWLEDGE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

/// 获取进程级项目知识文件读写互斥锁，避免并发读写产生半截内容。
pub fn lock_project_knowledge() -> MutexGuard<'static, ()> {
    PROJECT_KNOWLEDGE_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 校验 `project_id` 合法性（防止路径穿越与空目录名）。
pub fn is_valid_project_id(project_id: &str) -> bool {
    let trimmed = project_id.trim();
    if trimmed.is_empty() || trimmed.len() > 128 {
        return false;
    }
    if trimmed == "." || trimmed == ".." || trimmed.contains("..") {
        return false;
    }
    trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
}

/// 校验项目专属技能名称：仅允许小写字母、数字和单个连字符（kebab-case）。
pub fn is_valid_skill_name(name: &str) -> bool {
    if name.is_empty() || name.len() > 64 {
        return false;
    }
    if name.starts_with('-') || name.ends_with('-') || name.contains("--") {
        return false;
    }
    name.chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// 在指定根目录下的项目知识目录：`<base>/projects/<project_id>`。
fn project_dir_in(base: &Path, project_id: &str) -> Option<PathBuf> {
    if !is_valid_project_id(project_id) {
        return None;
    }
    Some(base.join("projects").join(project_id.trim()))
}

/// 获取当前项目的知识目录：`<agent_home>/projects/<project_id>`。
///
/// 使用 `try_agent_home()`：在单测或应用启动极早期尚未初始化数据目录时优雅返回 `None`，不会 panic。
pub fn project_knowledge_dir(project_id: &str) -> Option<PathBuf> {
    let home = crate::try_agent_home()?;
    project_dir_in(home, project_id)
}

/// 获取项目核心规范文件路径：`<agent_home>/projects/<project_id>/PROJECT.md`。
pub fn project_guide_path(project_id: &str) -> Option<PathBuf> {
    Some(project_knowledge_dir(project_id)?.join("PROJECT.md"))
}

/// 获取项目专属技能目录：`<agent_home>/projects/<project_id>/skills`。
pub fn project_skills_dir(project_id: &str) -> Option<PathBuf> {
    Some(project_knowledge_dir(project_id)?.join("skills"))
}

/// 统一规范换行为 LF 并去除首尾多余空白。
fn normalize_markdown(text: &str) -> String {
    text.replace("\r\n", "\n").trim().to_string()
}

/// 从磁盘读取项目核心规范原文；文件不存在或为空时返回 `None`。
pub fn read_project_guide(project_id: &str) -> Option<String> {
    let path = project_guide_path(project_id)?;
    let _guard = lock_project_knowledge();
    read_project_guide_from_path(&path)
}

fn read_project_guide_from_path(path: &Path) -> Option<String> {
    let raw = std::fs::read_to_string(path).ok()?;
    let normalized = normalize_markdown(&raw);
    if normalized.is_empty() {
        None
    } else {
        Some(normalized)
    }
}

/// 从核心规范 Markdown 中提取指定二级标题（`## <title>`）对应的完整小节。
pub fn extract_guide_section(content: &str, section_title: &str) -> Option<String> {
    let target = section_title.trim();
    if target.is_empty() {
        return None;
    }
    let normalized = content.replace("\r\n", "\n");
    let mut capturing = false;
    let mut captured: Vec<&str> = Vec::new();

    for line in normalized.lines() {
        if let Some(heading) = line.trim_start().strip_prefix("## ") {
            if capturing {
                break;
            }
            if heading.trim().eq_ignore_ascii_case(target) {
                capturing = true;
                captured.push(line);
            }
        } else if capturing {
            captured.push(line);
        }
    }

    if captured.is_empty() {
        None
    } else {
        Some(captured.join("\n").trim().to_string())
    }
}

/// 按二级标题（`## <section_title>`）幂等更新或追加小节，不破坏其他小节内容。
pub fn upsert_guide_section(existing: &str, section_title: &str, section_body: &str) -> String {
    let title = section_title.trim();
    let body = normalize_markdown(section_body);
    let existing_norm = normalize_markdown(existing);

    if existing_norm.is_empty() {
        return format!("# 项目开发规范\n\n## {}\n\n{}\n", title, body);
    }

    let lines: Vec<&str> = existing_norm.lines().collect();
    let mut match_start: Option<usize> = None;
    let mut match_end: usize = lines.len();

    for (idx, line) in lines.iter().enumerate() {
        if let Some(heading) = line.trim_start().strip_prefix("## ") {
            if match_start.is_some() {
                match_end = idx;
                break;
            }
            if heading.trim().eq_ignore_ascii_case(title) {
                match_start = Some(idx);
            }
        }
    }

    let mut out = String::new();
    if let Some(start) = match_start {
        let before = lines[..start].join("\n");
        let after = lines[match_end..].join("\n");
        if !before.trim().is_empty() {
            out.push_str(before.trim_end());
            out.push_str("\n\n");
        }
        out.push_str(&format!("## {}\n\n{}", title, body));
        if !after.trim().is_empty() {
            out.push_str("\n\n");
            out.push_str(after.trim_start());
        }
        out.push('\n');
    } else {
        out.push_str(&existing_norm);
        out.push_str(&format!("\n\n## {}\n\n{}\n", title, body));
    }

    out
}

/// 将完整核心规范写入 `<agent_home>/projects/<project_id>/PROJECT.md`（UTF-8 无 BOM、LF 换行）。
pub fn write_project_guide(project_id: &str, content: &str) -> Result<(PathBuf, String), String> {
    let path = project_guide_path(project_id)
        .ok_or_else(|| format!("无效的项目标识或应用数据目录未初始化：{}", project_id))?;
    let _guard = lock_project_knowledge();
    write_project_guide_to_path(&path, content)
}

fn write_project_guide_to_path(path: &Path, content: &str) -> Result<(PathBuf, String), String> {
    let normalized = normalize_markdown(content);
    if normalized.is_empty() {
        return Err("项目核心规范内容不能为空。".to_string());
    }
    let char_count = normalized.chars().count();
    if char_count > PROJECT_GUIDE_MAX_CHARS {
        return Err(format!(
            "项目核心规范过长（当前 {} 字符，上限 {} 字符）。请只保留每次改代码必守的精简硬约定，将详细样式手册、测试步骤或发布流程拆分到 SaveProjectSkill。",
            char_count, PROJECT_GUIDE_MAX_CHARS
        ));
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("创建项目知识目录失败（{}）: {}", parent.display(), e))?;
    }
    let final_text = format!("{}\n", normalized);
    std::fs::write(path, final_text.as_bytes())
        .map_err(|e| format!("写入项目核心规范失败（{}）: {}", path.display(), e))?;
    Ok((path.to_path_buf(), normalized))
}

/// 按小节局部更新或追加 `PROJECT.md`，返回落盘路径与最新完整正文。
pub fn update_project_guide_section(
    project_id: &str,
    section: &str,
    body: &str,
) -> Result<(PathBuf, String), String> {
    let section_trimmed = section.trim();
    if section_trimmed.is_empty() {
        return Err("小节标题 section 不能为空。".to_string());
    }
    if body.trim().is_empty() {
        return Err("小节内容 content 不能为空。".to_string());
    }
    let path = project_guide_path(project_id)
        .ok_or_else(|| format!("无效的项目标识或应用数据目录未初始化：{}", project_id))?;
    let _guard = lock_project_knowledge();
    let existing = read_project_guide_from_path(&path).unwrap_or_default();
    let merged = upsert_guide_section(&existing, section_trimmed, body);
    write_project_guide_to_path(&path, &merged)
}

/// 计算本会话中途项目核心规范从 `previous` 变更为 `current` 时的增量更新块。
///
/// 设计要点（保 Prompt Cache 前缀恒定）：
/// - 内容一致时返回 `None`，零额外注入；
/// - 局部变动（变动行占比 <= 50%）只输出 Unified Diff，明确用 `-` 废止旧规范、`+` 声明新规范；
/// - 大幅重构（变动行占比 > 50%）输出「变更差异 + 最新完整规范」，确保模型视图完整。
pub fn build_project_guide_update_block(
    previous: Option<&str>,
    current: Option<&str>,
) -> Option<String> {
    let prev = previous.map(normalize_markdown).filter(|s| !s.is_empty());
    let curr = current.map(normalize_markdown).filter(|s| !s.is_empty());

    if prev == curr {
        return None;
    }

    match (prev, curr) {
        (None, Some(new_body)) => Some(format!(
            "<project_guide_update change=\"created\">\n\
             本项目刚刚建立了核心开发规范，以下规范从本回合起立即生效：\n\n\
             {}\n\
             </project_guide_update>",
            new_body
        )),
        (Some(_), None) => Some(
            "<project_guide_update change=\"removed\">\n\
             本项目的核心开发规范文件已被移除，系统提示词中的旧规范不再强制生效。\n\
             </project_guide_update>"
                .to_string(),
        ),
        (Some(old_body), Some(new_body)) => {
            let diff = TextDiff::from_lines(&old_body, &new_body);
            let unified = diff
                .unified_diff()
                .context_radius(2)
                .header("PROJECT.md (旧规范)", "PROJECT.md (新规范)")
                .to_string();

            let mut changed_lines: usize = 0;
            for change in diff.iter_all_changes() {
                if !matches!(change.tag(), similar::ChangeTag::Equal) {
                    changed_lines += 1;
                }
            }
            let total_lines = (old_body.lines().count() + new_body.lines().count()).max(1);
            let ratio = changed_lines as f64 / total_lines as f64;

            if ratio > FULL_BODY_DIFF_THRESHOLD {
                Some(format!(
                    "<project_guide_update change=\"major_update\">\n\
                     本项目开发规范已发生大幅更新，以下变更立即覆盖系统提示词中的旧版本（- 表示已废止的旧规范，+ 表示新生效的规范）：\n\n\
                     ```diff\n{}\n```\n\n\
                     当前生效的完整项目核心规范：\n\n\
                     {}\n\
                     </project_guide_update>",
                    unified.trim_end(),
                    new_body
                ))
            } else {
                Some(format!(
                    "<project_guide_update change=\"diff\">\n\
                     本项目开发规范已更新，以下变更立即覆盖系统提示词中的旧版本（- 表示已废止的旧规范，+ 表示新生效的规范）：\n\n\
                     ```diff\n{}\n```\n\
                     </project_guide_update>",
                    unified.trim_end()
                ))
            }
        }
        (None, None) => None,
    }
}

/// 扫描指定项目的专属技能目录（`<agent_home>/projects/<project_id>/skills`）。
pub fn load_project_skills(project_id: &str) -> Vec<Skill> {
    let Some(dir) = project_skills_dir(project_id) else {
        return Vec::new();
    };
    let _guard = lock_project_knowledge();
    scan_skills_in_dir(&dir)
}

/// 递归扫描目录中的 `SKILL.md` 文件并复用统一解析器（按名称排序保证输出稳定）。
pub fn scan_skills_in_dir(dir: &Path) -> Vec<Skill> {
    let mut skills = Vec::new();
    fn walk(current: &Path, out: &mut Vec<Skill>) {
        if let Ok(entries) = std::fs::read_dir(current) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, out);
                } else if path.file_name().unwrap_or_default() == "SKILL.md" {
                    if let Ok(content) = std::fs::read_to_string(&path) {
                        if let Some(skill) = crate::core::tools::parse_skill(&content, &path) {
                            out.push(skill);
                        }
                    }
                }
            }
        }
    }
    if dir.exists() {
        walk(dir, &mut skills);
    }
    skills.sort_by(|a, b| a.name.cmp(&b.name));
    skills
}

/// 将单行描述安全转义为 YAML frontmatter 可读值（消除换行干扰）。
fn sanitize_frontmatter_line(raw: &str) -> String {
    raw.replace(['\r', '\n'], " ").trim().to_string()
}

/// 为指定项目保存（新建或覆盖）一条专属技能 `SKILL.md`。
pub fn save_project_skill(
    project_id: &str,
    name: &str,
    description: &str,
    body: &str,
) -> Result<PathBuf, String> {
    let name_trimmed = name.trim();
    if !is_valid_skill_name(name_trimmed) {
        return Err(format!(
            "非法的技能名称 '{}'：仅允许小写字母、数字与单个连字符（kebab-case，如 project-release-flow）。",
            name_trimmed
        ));
    }
    let desc = sanitize_frontmatter_line(description);
    if desc.is_empty() {
        return Err("技能 description（用途简述）不能为空。".to_string());
    }
    let body_norm = normalize_markdown(body);
    if body_norm.is_empty() {
        return Err("技能 body（正文内容）不能为空。".to_string());
    }
    let body_chars = body_norm.chars().count();
    if body_chars > PROJECT_SKILL_MAX_CHARS {
        return Err(format!(
            "技能正文过长（当前 {} 字符，上限 {} 字符），请精简或拆分为多个专题技能。",
            body_chars, PROJECT_SKILL_MAX_CHARS
        ));
    }

    let skills_root = project_skills_dir(project_id)
        .ok_or_else(|| format!("无效的项目标识或应用数据目录未初始化：{}", project_id))?;
    let _guard = lock_project_knowledge();
    save_project_skill_in_dir(&skills_root, name_trimmed, &desc, &body_norm)
}

fn save_project_skill_in_dir(
    skills_root: &Path,
    name: &str,
    description: &str,
    body: &str,
) -> Result<PathBuf, String> {
    let skill_dir = skills_root.join(name);
    std::fs::create_dir_all(&skill_dir)
        .map_err(|e| format!("创建项目技能目录失败（{}）: {}", skill_dir.display(), e))?;
    let file_path = skill_dir.join("SKILL.md");
    let rendered = format!(
        "---\nname: {}\ndescription: {}\n---\n\n{}\n",
        name, description, body
    );
    std::fs::write(&file_path, rendered.as_bytes())
        .map_err(|e| format!("写入项目技能文件失败（{}）: {}", file_path.display(), e))?;
    Ok(file_path)
}

/// 删除指定项目的某条专属技能目录。返回 `true` 表示确实删除了已有技能。
pub fn delete_project_skill(project_id: &str, name: &str) -> Result<bool, String> {
    let name_trimmed = name.trim();
    if !is_valid_skill_name(name_trimmed) {
        return Err(format!("非法的技能名称 '{}'。", name_trimmed));
    }
    let skills_root = project_skills_dir(project_id)
        .ok_or_else(|| format!("无效的项目标识或应用数据目录未初始化：{}", project_id))?;
    let _guard = lock_project_knowledge();
    let skill_dir = skills_root.join(name_trimmed);
    if !skill_dir.exists() {
        return Ok(false);
    }
    std::fs::remove_dir_all(&skill_dir)
        .map_err(|e| format!("删除项目技能失败（{}）: {}", skill_dir.display(), e))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_project_id_and_skill_name_against_traversal() {
        assert!(is_valid_project_id("proj_123-abc"));
        assert!(!is_valid_project_id(""));
        assert!(!is_valid_project_id("../escape"));
        assert!(!is_valid_project_id("a/b"));
        assert!(!is_valid_project_id("a\\b"));

        assert!(is_valid_skill_name("project-release-flow"));
        assert!(is_valid_skill_name("frontend-v2"));
        assert!(!is_valid_skill_name(""));
        assert!(!is_valid_skill_name("UpperCase"));
        assert!(!is_valid_skill_name("-leading"));
        assert!(!is_valid_skill_name("trailing-"));
        assert!(!is_valid_skill_name("double--dash"));
        assert!(!is_valid_skill_name("../evil"));
    }

    #[test]
    fn upsert_section_replaces_existing_and_appends_missing() {
        let initial = "# 项目开发规范\n\n## 开发硬规范\n\n- 样式写在 common.css\n\n## 测试与构建命令\n\n- pnpm test\n";

        // 替换已有小节：保留其他小节内容不变
        let updated = upsert_guide_section(
            initial,
            "开发硬规范",
            "- 样式统一使用设计 Token，写在 src/styles/tokens.css",
        );
        assert!(updated.contains("src/styles/tokens.css"));
        assert!(!updated.contains("common.css"));
        assert!(updated.contains("## 测试与构建命令\n\n- pnpm test"));

        // 追加新小节
        let appended = upsert_guide_section(
            &updated,
            "已废弃约定",
            "- 已废弃：旧版 common.css 写法，禁止沿用",
        );
        assert!(appended.contains("## 已废弃约定"));
        assert!(appended.contains("禁止沿用"));

        // 精确提取指定小节
        let extracted = extract_guide_section(&appended, "开发硬规范").unwrap();
        assert!(extracted.contains("src/styles/tokens.css"));
        assert!(!extracted.contains("pnpm test"));
    }

    #[test]
    fn diff_block_emits_compact_diff_for_minor_change_and_full_for_major_rewrite() {
        // 无变化返回 None
        assert!(build_project_guide_update_block(Some("same"), Some("same\n")).is_none());

        // 局部小改（6 行中改 1 行）：只发精准 diff，不重发全文
        let old_guide = "## 开发硬规范\n- 规则1：样式写在 common.css\n- 规则2：接口用 ts-rs\n- 规则3：统一 UTF-8\n- 规则4：单测必须通过\n- 规则5：禁止使用 console.log";
        let new_guide = "## 开发硬规范\n- 规则1：样式写在 src/styles/tokens.css\n- 规则2：接口用 ts-rs\n- 规则3：统一 UTF-8\n- 规则4：单测必须通过\n- 规则5：禁止使用 console.log";
        let minor = build_project_guide_update_block(Some(old_guide), Some(new_guide)).unwrap();
        assert!(minor.contains("change=\"diff\""));
        assert!(minor.contains("-- 规则1：样式写在 common.css"));
        assert!(minor.contains("+- 规则1：样式写在 src/styles/tokens.css"));
        assert!(!minor.contains("当前生效的完整项目核心规范"));

        // 大幅重构（> 50% 行变化）：同时带 diff 和完整新版规范
        let major_new = "## 全新架构\n- 后端改为 Go\n- 前端改为 React\n- 契约改为 Protobuf\n- 样式改为 Tailwind\n- 发布走 GitHub Actions";
        let major = build_project_guide_update_block(Some(old_guide), Some(major_new)).unwrap();
        assert!(major.contains("change=\"major_update\""));
        assert!(major.contains("当前生效的完整项目核心规范"));
        assert!(major.contains("契约改为 Protobuf"));
    }

    #[test]
    fn guide_and_skill_disk_roundtrip_and_budget_enforcement() {
        let dir = tempfile::tempdir().unwrap();
        let guide_path = dir.path().join("PROJECT.md");

        // 超预算拦截
        let oversized = "a".repeat(PROJECT_GUIDE_MAX_CHARS + 1);
        assert!(write_project_guide_to_path(&guide_path, &oversized).is_err());

        // 正常写入并回读
        let (_, saved) =
            write_project_guide_to_path(&guide_path, "## 开发硬规范\n\n- 样式写到 tokens.css")
                .unwrap();
        assert_eq!(
            read_project_guide_from_path(&guide_path).as_deref(),
            Some(saved.as_str())
        );

        // 项目专属技能落盘与扫描
        let skills_root = dir.path().join("skills");
        let skill_path = save_project_skill_in_dir(
            &skills_root,
            "project-release-flow",
            "本项目版本发布与回滚流程",
            "## 发布步骤\n1. 更新版本号\n2. 跑全量测试",
        )
        .unwrap();
        assert!(skill_path.exists());

        let loaded = scan_skills_in_dir(&skills_root);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].name, "project-release-flow");
        assert_eq!(loaded[0].description, "本项目版本发布与回滚流程");
        assert!(loaded[0].body.contains("更新版本号"));
    }
}
