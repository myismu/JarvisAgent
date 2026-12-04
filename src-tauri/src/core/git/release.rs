//! # git/release.rs — 跨技术栈一键发版探测、无损改版号与 Git 发版闭环
//!
//! 为 Git 界面提供通用、可控、零格式破坏的发版能力：
//! 1. `inspect_release_prep()`: 只读探测当前仓库的版本声明文件（Node / Tauri / Rust / Python / Maven / Gradle / Flutter
//!    及可选的 `.jarvis/release.json` 自定义规则）、公告文件模式、最新标签与推荐 SemVer 递增候选；
//! 2. `execute_release()`: 执行安全前置校验 -> 精确片段替换版本号（保留原注释与缩进，统一 UTF-8 无 BOM + LF）
//!    -> 自动离线同步 `Cargo.lock` -> 覆盖或顶部追加公告 -> 仅暂存本次发版改动提交 -> 打附注标签 -> 可选推送分支与标签。
//!
//! ## Key Exports
//! - `inspect_release_prep()`: 发版向导前置探测
//! - `execute_release()`: 执行一键改版号、写公告、提交、打标与推送闭环
//!
//! ## Dependencies
//! - Internal: `super::identity`, `super::ops`, `super::runner`, `super::status`, `super::types`
//! - External: `serde`, `serde_json`, `chrono`

use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use chrono::Local;
use serde::Deserialize;

use super::identity::get_identity;
use super::ops::push_tag;
use super::runner::{resolve_repo_root, run_git, run_git_network, run_git_optional};
use super::status::get_repo_summary;
use super::types::{
    GitExecuteReleaseRequest, GitExecuteReleaseResult, GitReleaseNotesTarget,
    GitReleasePrepSnapshot, GitReleaseVersionPreview, GitReleaseVersionTarget, ReleaseNotesMode,
    ReleaseVersionFileKind,
};

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const CUSTOM_CONFIG_REL_PATH: &str = ".jarvis/release.json";

/// 项目级自定义发版配置（`.jarvis/release.json`）
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CustomReleaseConfig {
    #[serde(default)]
    version_files: Vec<CustomVersionFileRule>,
    notes: Option<CustomNotesRule>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CustomVersionFileRule {
    /// 相对仓库根目录路径
    path: String,
    /// 可选界面展示标签
    label: Option<String>,
    /// 包含 `{{version}}` 占位符的锚点模板，如 `const Version = "{{version}}"`
    pattern: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CustomNotesRule {
    path: String,
    mode: Option<ReleaseNotesMode>,
}

/// 校验并规范化相对仓库路径，禁止越出仓库根目录
fn sanitize_rel_path(raw: &str) -> Result<String, String> {
    let normalized = raw.trim().replace('\\', "/");
    if normalized.is_empty() {
        return Err("文件路径不能为空".to_string());
    }
    let path = Path::new(&normalized);
    if path.is_absolute() {
        return Err(format!("仅允许仓库内相对路径：{}", raw));
    }
    for comp in path.components() {
        if matches!(comp, Component::ParentDir | Component::Prefix(_)) {
            return Err(format!("非法越界路径：{}", raw));
        }
    }
    Ok(normalized)
}

/// 校验 SemVer 版本号格式（支持可选预发布与构建后缀，如 `0.17.2`、`1.0.0-rc.1`）
pub fn validate_semver(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().strip_prefix('v').unwrap_or(raw.trim());
    if trimmed.is_empty() {
        return Err("版本号不能为空".to_string());
    }
    let (core_and_pre, _build) = match trimmed.split_once('+') {
        Some((l, r)) if !r.is_empty() => (l, Some(r)),
        Some(_) => return Err(format!("版本号格式不合法：{}", raw)),
        None => (trimmed, None),
    };
    let (core, pre) = match core_and_pre.split_once('-') {
        Some((l, r)) if !r.is_empty() => (l, Some(r)),
        Some(_) => return Err(format!("版本号格式不合法：{}", raw)),
        None => (core_and_pre, None),
    };
    let nums: Vec<&str> = core.split('.').collect();
    if nums.len() != 3
        || nums
            .iter()
            .any(|p| p.is_empty() || !p.chars().all(|c| c.is_ascii_digit()))
    {
        return Err(format!("版本号需符合主.次.补丁格式（如 0.17.2）：{}", raw));
    }
    if let Some(p) = pre {
        if !p
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
        {
            return Err(format!("预发布版本号包含非法字符：{}", raw));
        }
    }
    Ok(trimmed.to_string())
}

/// 解析 SemVer 核心三段数字与是否预发布，用于比较版本高低（同核心号时正式版高于预发布版）
fn semver_sort_key(raw: &str) -> Option<(u64, u64, u64, bool)> {
    let valid = validate_semver(raw).ok()?;
    let without_build = valid.split('+').next().unwrap_or(&valid);
    let (core, is_stable) = match without_build.split_once('-') {
        Some((c, _)) => (c, false),
        None => (without_build, true),
    };
    let parts: Vec<u64> = core
        .split('.')
        .filter_map(|p| p.parse::<u64>().ok())
        .collect();
    if parts.len() != 3 {
        return None;
    }
    Some((parts[0], parts[1], parts[2], is_stable))
}

/// 在文件当前版本与最新标签版本之间择优取较大者作为 SemVer 递增基线，避免推荐已存在的标签号
pub fn pick_higher_semver(first: Option<&str>, second: Option<&str>) -> Option<String> {
    match (
        first.and_then(|s| validate_semver(s).ok().map(|v| (v, semver_sort_key(s)))),
        second.and_then(|s| validate_semver(s).ok().map(|v| (v, semver_sort_key(s)))),
    ) {
        (Some((v1, Some(k1))), Some((v2, Some(k2)))) => {
            if k2 > k1 {
                Some(v2)
            } else {
                Some(v1)
            }
        }
        (Some((v1, _)), _) => Some(v1),
        (None, Some((v2, _))) => Some(v2),
        (None, None) => None,
    }
}

/// 计算 SemVer 的下一个补丁、次版本与主版本候选
pub fn compute_next_semver_candidates(current: Option<&str>) -> (String, String, String) {
    let Some(ver) = current.and_then(|s| validate_semver(s).ok()) else {
        return (
            "0.1.0".to_string(),
            "0.1.0".to_string(),
            "1.0.0".to_string(),
        );
    };
    let core = ver.split(['-', '+']).next().unwrap_or("0.0.0");
    let parts: Vec<u64> = core
        .split('.')
        .filter_map(|p| p.parse::<u64>().ok())
        .collect();
    if parts.len() != 3 {
        return (
            "0.1.0".to_string(),
            "0.1.0".to_string(),
            "1.0.0".to_string(),
        );
    }
    let (major, minor, patch) = (parts[0], parts[1], parts[2]);
    (
        format!("{}.{}.{}", major, minor, patch + 1),
        format!("{}.{}.0", major, minor + 1),
        format!("{}.0.0", major + 1),
    )
}

/// 扫描 JSON 根对象（depth == 1）中 `"version"` 字段对应的字符串字面量内部字节区间 `[start..end]`
fn find_json_top_level_version_span(content: &str) -> Option<(usize, usize)> {
    let bytes = content.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut depth = 0i32;

    let skip_ws = |idx: &mut usize| {
        while *idx < len && bytes[*idx].is_ascii_whitespace() {
            *idx += 1;
        }
    };

    let read_json_string = |idx: &mut usize| -> Option<(usize, usize)> {
        if *idx >= len || bytes[*idx] != b'"' {
            return None;
        }
        *idx += 1;
        let start = *idx;
        while *idx < len {
            match bytes[*idx] {
                b'\\' => {
                    *idx = (*idx + 2).min(len);
                }
                b'"' => {
                    let end = *idx;
                    *idx += 1;
                    return Some((start, end));
                }
                _ => *idx += 1,
            }
        }
        None
    };

    while i < len {
        skip_ws(&mut i);
        if i >= len {
            break;
        }
        match bytes[i] {
            b'{' => {
                depth += 1;
                i += 1;
            }
            b'}' => {
                depth -= 1;
                i += 1;
            }
            b'"' => {
                let (k_start, k_end) = read_json_string(&mut i)?;
                let key = &content[k_start..k_end];
                skip_ws(&mut i);
                if depth == 1 && i < len && bytes[i] == b':' {
                    i += 1;
                    skip_ws(&mut i);
                    if key == "version" {
                        if let Some((v_start, v_end)) = read_json_string(&mut i) {
                            return Some((v_start, v_end));
                        }
                    }
                }
            }
            _ => {
                i += 1;
            }
        }
    }
    None
}

/// 在 TOML 指定节内定位 `target_key = "..."`（支持单/双引号）的字符串值字节区间
fn find_toml_section_string_span(
    content: &str,
    allowed_sections: &[&str],
    target_key: &str,
) -> Option<(usize, usize)> {
    let mut current_section = String::new();
    let mut offset = 0usize;

    for raw_line in content.split_inclusive('\n') {
        let line_start = offset;
        offset += raw_line.len();
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') && !trimmed.starts_with("[[") {
            if let Some(close) = trimmed.find(']') {
                current_section = trimmed[1..close].trim().to_string();
                continue;
            }
        }
        if !allowed_sections.iter().any(|s| *s == current_section) {
            continue;
        }
        // 剥离行内注释前先定位 key = value
        if let Some(eq_idx) = raw_line.find('=') {
            let key = raw_line[..eq_idx].trim();
            if key != target_key {
                continue;
            }
            let rhs = &raw_line[eq_idx + 1..];
            let rhs_trim_start = rhs.len() - rhs.trim_start().len();
            let rhs_trimmed = &rhs[rhs_trim_start..];
            let quote = rhs_trimmed.as_bytes().first().copied()?;
            if quote != b'"' && quote != b'\'' {
                continue;
            }
            let inner = &rhs_trimmed[1..];
            let close_rel = inner.find(quote as char)?;
            let val_start = line_start + eq_idx + 1 + rhs_trim_start + 1;
            let val_end = val_start + close_rel;
            return Some((val_start, val_end));
        }
    }
    None
}

/// 在 TOML 指定节（如 `["package", "workspace.package"]` 或 `["project", "tool.poetry"]`）内定位 `version = "..."` 的值字节区间
fn find_toml_section_version_span(
    content: &str,
    allowed_sections: &[&str],
) -> Option<(usize, usize)> {
    find_toml_section_string_span(content, allowed_sections, "version")
}

/// 提取 `Cargo.toml` 中 `[package]` 下的 crate 名称，用于精准匹配 `Cargo.lock` 中自身包区块
fn extract_cargo_package_name(cargo_toml: &str) -> Option<String> {
    let (s, e) = find_toml_section_string_span(cargo_toml, &["package"], "name")?;
    let name = cargo_toml[s..e].trim();
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

/// 解析 TOML 键值行中的单/双引号字符串字面量区间
fn parse_toml_kv_quoted_span(
    raw_line: &str,
    line_start: usize,
    expected_key: &str,
) -> Option<(usize, usize)> {
    let eq_idx = raw_line.find('=')?;
    if raw_line[..eq_idx].trim() != expected_key {
        return None;
    }
    let rhs = &raw_line[eq_idx + 1..];
    let rhs_trim_start = rhs.len() - rhs.trim_start().len();
    let rhs_trimmed = &rhs[rhs_trim_start..];
    let quote = rhs_trimmed.as_bytes().first().copied()?;
    if quote != b'"' && quote != b'\'' {
        return None;
    }
    let inner = &rhs_trimmed[1..];
    let close_rel = inner.find(quote as char)?;
    let val_start = line_start + eq_idx + 1 + rhs_trim_start + 1;
    let val_end = val_start + close_rel;
    Some((val_start, val_end))
}

/// 在 `Cargo.lock` 中定位目标 crate 对应 `[[package]]` 区块的 `version = "..."` 字节区间
///（优先匹配无 `source` 字段的本地工作区包，避免误命中外部同名依赖）
fn find_cargo_lock_package_version_span(
    lock_content: &str,
    package_name: &str,
) -> Option<(usize, usize)> {
    let mut in_pkg = false;
    let mut name_matches = false;
    let mut has_source = false;
    let mut version_span: Option<(usize, usize)> = None;
    let mut fallback: Option<(usize, usize)> = None;
    let mut offset = 0usize;

    let flush_block = |in_pkg: bool,
                       name_matches: bool,
                       has_source: bool,
                       version_span: Option<(usize, usize)>,
                       fallback: &mut Option<(usize, usize)>|
     -> Option<(usize, usize)> {
        if in_pkg && name_matches {
            if let Some(span) = version_span {
                if !has_source {
                    return Some(span);
                }
                if fallback.is_none() {
                    *fallback = Some(span);
                }
            }
        }
        None
    };

    for raw_line in lock_content.split_inclusive('\n') {
        let line_start = offset;
        offset += raw_line.len();
        let trimmed = raw_line.trim();
        if trimmed == "[[package]]" {
            if let Some(found) = flush_block(
                in_pkg,
                name_matches,
                has_source,
                version_span,
                &mut fallback,
            ) {
                return Some(found);
            }
            in_pkg = true;
            name_matches = false;
            has_source = false;
            version_span = None;
            continue;
        }
        if !in_pkg || trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') {
            if let Some(found) = flush_block(
                in_pkg,
                name_matches,
                has_source,
                version_span,
                &mut fallback,
            ) {
                return Some(found);
            }
            in_pkg = false;
            continue;
        }
        if let Some((s, e)) = parse_toml_kv_quoted_span(raw_line, line_start, "name") {
            name_matches = lock_content[s..e].trim() == package_name;
        } else if let Some(span) = parse_toml_kv_quoted_span(raw_line, line_start, "version") {
            version_span = Some(span);
        } else if let Some(eq_idx) = raw_line.find('=') {
            if raw_line[..eq_idx].trim() == "source" {
                has_source = true;
            }
        }
    }

    flush_block(
        in_pkg,
        name_matches,
        has_source,
        version_span,
        &mut fallback,
    )
    .or(fallback)
}

/// 从已定位的版本号字节区间提取前后各最多 2 行上下文及行内精确前后缀，供前端零开销实时渲染 Diff
fn build_version_preview(
    content: &str,
    start: usize,
    end: usize,
) -> Option<GitReleaseVersionPreview> {
    if start > end
        || end > content.len()
        || !content.is_char_boundary(start)
        || !content.is_char_boundary(end)
    {
        return None;
    }

    let mut line_spans: Vec<(usize, usize)> = Vec::new();
    let mut offset = 0usize;
    for raw_line in content.split_inclusive('\n') {
        let line_start = offset;
        offset += raw_line.len();
        let trimmed_len = raw_line.trim_end_matches(['\r', '\n']).len();
        line_spans.push((line_start, line_start + trimmed_len));
    }

    let target_idx = line_spans
        .iter()
        .position(|&(ls, le)| ls <= start && end <= le)?;
    let (ls, le) = line_spans[target_idx];

    let before_start = target_idx.saturating_sub(2);
    let before_lines = line_spans[before_start..target_idx]
        .iter()
        .map(|&(s, e)| content[s..e].to_string())
        .collect();

    let after_end = (target_idx + 3).min(line_spans.len());
    let after_lines = line_spans[target_idx + 1..after_end]
        .iter()
        .map(|&(s, e)| content[s..e].to_string())
        .collect();

    Some(GitReleaseVersionPreview {
        line_number: target_idx + 1,
        before_lines,
        line_prefix: content[ls..start].to_string(),
        line_suffix: content[end..le].to_string(),
        after_lines,
    })
}

/// 在 Maven `pom.xml` 中精准定位 `<project>` 直接子节点的 `<version>...</version>` 内容区间，
/// 严格跳过 `<!-- 注释 -->`、`<parent>`、`<dependencies>`、`<build>` 等嵌套节点。
fn find_maven_pom_version_span(content: &str) -> Option<(usize, usize)> {
    let bytes = content.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut stack: Vec<String> = Vec::new();

    while i < len {
        let Some(rel_lt) = content[i..].find('<') else {
            break;
        };
        i += rel_lt;
        if content[i..].starts_with("<!--") {
            if let Some(end_c) = content[i + 4..].find("-->") {
                i = i + 4 + end_c + 3;
                continue;
            } else {
                break;
            }
        }
        if content[i..].starts_with("<?") || content[i..].starts_with("<!") {
            if let Some(end_gt) = content[i..].find('>') {
                i += end_gt + 1;
                continue;
            } else {
                break;
            }
        }
        let Some(rel_gt) = content[i..].find('>') else {
            break;
        };
        let tag_body = content[i + 1..i + rel_gt].trim();
        let after_tag = i + rel_gt + 1;

        if let Some(close_name) = tag_body.strip_prefix('/') {
            let name = close_name.split_whitespace().next().unwrap_or("");
            if let Some(pos) = stack.iter().rposition(|t| t == name) {
                stack.truncate(pos);
            }
            i = after_tag;
            continue;
        }

        let self_closing = tag_body.ends_with('/');
        let name = tag_body
            .trim_end_matches('/')
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_string();

        if !self_closing {
            let is_direct_project_version =
                name == "version" && stack.len() == 1 && stack[0] == "project";
            if is_direct_project_version {
                if let Some(close_rel) = content[after_tag..].find("</version>") {
                    let val_raw = &content[after_tag..after_tag + close_rel];
                    let lead_ws = val_raw.len() - val_raw.trim_start().len();
                    let trail_ws = val_raw.len() - val_raw.trim_end().len();
                    let v_start = after_tag + lead_ws;
                    let v_end = after_tag + close_rel - trail_ws;
                    if v_start < v_end {
                        return Some((v_start, v_end));
                    }
                }
            }
            stack.push(name);
        }
        i = after_tag;
    }
    None
}

/// 在 `gradle.properties` 中定位顶层 `version=...` 的值区间（保留行尾注释与原空格）
fn find_gradle_properties_version_span(content: &str) -> Option<(usize, usize)> {
    let mut offset = 0usize;
    for raw_line in content.split_inclusive('\n') {
        let line_start = offset;
        offset += raw_line.len();
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('!') {
            continue;
        }
        let Some(eq_idx) = raw_line.find('=') else {
            continue;
        };
        if raw_line[..eq_idx].trim() != "version" {
            continue;
        }
        let rhs = &raw_line[eq_idx + 1..];
        let lead = rhs.len() - rhs.trim_start().len();
        let rest = &rhs[lead..];
        let val_len = rest
            .find(['#', '\r', '\n'])
            .map(|p| rest[..p].trim_end().len())
            .unwrap_or_else(|| rest.trim_end().len());
        if val_len > 0 {
            let v_start = line_start + eq_idx + 1 + lead;
            return Some((v_start, v_start + val_len));
        }
    }
    None
}

/// 在 Flutter `pubspec.yaml` 中定位顶层 `version:` 的主版本号区间（若带 `+build` 则仅替换 `+` 之前的主版本，除非输入自带 `+`）
fn find_pubspec_yaml_version_span(content: &str, include_build: bool) -> Option<(usize, usize)> {
    let mut offset = 0usize;
    for raw_line in content.split_inclusive('\n') {
        let line_start = offset;
        offset += raw_line.len();
        // 仅匹配顶层无缩进的 version:
        if raw_line.starts_with(' ') || raw_line.starts_with('\t') {
            continue;
        }
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some(colon_idx) = raw_line.find(':') else {
            continue;
        };
        if raw_line[..colon_idx].trim() != "version" {
            continue;
        }
        let rhs = &raw_line[colon_idx + 1..];
        let lead = rhs.len() - rhs.trim_start().len();
        let rest = &rhs[lead..];
        let clean_end = rest
            .find(['#', '\r', '\n'])
            .map(|p| rest[..p].trim_end().len())
            .unwrap_or_else(|| rest.trim_end().len());
        if clean_end == 0 {
            continue;
        }
        let mut raw_val = &rest[..clean_end];
        let mut extra_lead = 0usize;
        if (raw_val.starts_with('"') && raw_val.ends_with('"'))
            || (raw_val.starts_with('\'') && raw_val.ends_with('\''))
        {
            raw_val = &raw_val[1..raw_val.len() - 1];
            extra_lead = 1;
        }
        let span_len = if include_build {
            raw_val.len()
        } else {
            raw_val.find('+').unwrap_or(raw_val.len())
        };
        if span_len > 0 {
            let v_start = line_start + colon_idx + 1 + lead + extra_lead;
            return Some((v_start, v_start + span_len));
        }
    }
    None
}

/// 按 `.jarvis/release.json` 中包含 `{{version}}` 的锚点模板定位版本号区间
fn find_custom_pattern_version_span(content: &str, pattern: &str) -> Option<(usize, usize)> {
    let (prefix, suffix) = pattern.split_once("{{version}}")?;
    if prefix.is_empty() && suffix.is_empty() {
        return None;
    }
    let prefix_pos = content.find(prefix)?;
    let val_start = prefix_pos + prefix.len();
    let val_end = if suffix.is_empty() {
        let rest = &content[val_start..];
        val_start
            + rest
                .find(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == ',' || c == ';')
                .unwrap_or(rest.len())
    } else {
        let suffix_rel = content[val_start..].find(suffix)?;
        val_start + suffix_rel
    };
    if val_start < val_end && !content[val_start..val_end].contains('\n') {
        Some((val_start, val_end))
    } else {
        None
    }
}

/// 按技术栈类型提取版本区间
fn find_version_span(
    content: &str,
    kind: ReleaseVersionFileKind,
    custom_pattern: Option<&str>,
    new_version_for_pubspec: Option<&str>,
) -> Option<(usize, usize)> {
    match kind {
        ReleaseVersionFileKind::PackageJson | ReleaseVersionFileKind::TauriConf => {
            find_json_top_level_version_span(content)
        }
        ReleaseVersionFileKind::CargoToml => {
            find_toml_section_version_span(content, &["package", "workspace.package"])
        }
        ReleaseVersionFileKind::PyprojectToml => {
            find_toml_section_version_span(content, &["project", "tool.poetry"])
        }
        ReleaseVersionFileKind::MavenPom => find_maven_pom_version_span(content),
        ReleaseVersionFileKind::GradleProperties => find_gradle_properties_version_span(content),
        ReleaseVersionFileKind::PubspecYaml => {
            let include_build = new_version_for_pubspec
                .map(|v| v.contains('+'))
                .unwrap_or(false);
            find_pubspec_yaml_version_span(content, include_build)
        }
        ReleaseVersionFileKind::Custom => {
            custom_pattern.and_then(|p| find_custom_pattern_version_span(content, p))
        }
    }
}

/// 原位替换版本号字符串，保持原文件所有注释、空行、键顺序与缩进不变
pub fn replace_version_in_content(
    content: &str,
    kind: ReleaseVersionFileKind,
    new_version: &str,
    custom_pattern: Option<&str>,
) -> Result<String, String> {
    let (start, end) = find_version_span(content, kind, custom_pattern, Some(new_version))
        .ok_or_else(|| "未能定位文件中的版本号字段".to_string())?;
    let mut updated = String::with_capacity(content.len() + new_version.len());
    updated.push_str(&content[..start]);
    updated.push_str(new_version);
    updated.push_str(&content[end..]);
    Ok(updated)
}

/// 生成 `CHANGELOG.md` 顶部追加后的完整内容（若原文件带一级标题 `# Changelog`，插入到标题之后）
pub fn prepend_changelog_entry(existing: &str, tag_name: &str, notes_body: &str) -> String {
    let date = Local::now().format("%Y-%m-%d").to_string();
    let clean_body = notes_body.replace("\r\n", "\n").trim().to_string();
    let section = format!("## {} ({})\n\n{}", tag_name, date, clean_body);
    let normalized = existing.replace("\r\n", "\n");
    let trimmed = normalized.trim();
    if trimmed.is_empty() {
        return format!("# Changelog\n\n{}\n", section);
    }

    // 保留文件顶部 `# Changelog`（及其简短说明）并在首个 `## ` 版本章节之前插入新版本
    if let Some(first_h2) = normalized.find("\n## ") {
        let head = normalized[..first_h2].trim_end();
        let rest = normalized[first_h2 + 1..].trim_start();
        format!("{}\n\n{}\n\n{}\n", head, section, rest)
    } else if trimmed.starts_with("# ") {
        format!("{}\n\n{}\n", trimmed, section)
    } else {
        format!("{}\n\n{}\n", section, trimmed)
    }
}

/// 生成覆盖型单版公告（如 `RELEASE_NOTES.md`）内容，若正文尚未带 `# ` 顶标题则自动补齐
pub fn format_overwrite_release_notes(
    project_name: &str,
    tag_name: &str,
    notes_body: &str,
) -> String {
    let clean = notes_body.replace("\r\n", "\n").trim().to_string();
    if clean.starts_with("# ") {
        format!("{}\n", clean)
    } else if clean.is_empty() {
        format!("# {} {}\n", project_name, tag_name)
    } else {
        format!("# {} {}\n\n{}\n", project_name, tag_name, clean)
    }
}

/// 统一 UTF-8 无 BOM + LF 写入文件（不写入任何 BOM 字节）
fn write_utf8_lf(path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("创建目录失败 ({}): {}", parent.display(), e))?;
    }
    let lf_content = content.replace("\r\n", "\n");
    fs::write(path, lf_content.as_bytes())
        .map_err(|e| format!("写入文件失败 ({}): {}", path.display(), e))
}

/// 加载可选的项目级自定义配置 `.jarvis/release.json`
fn load_custom_config(root: &Path) -> Option<CustomReleaseConfig> {
    let path = root.join(CUSTOM_CONFIG_REL_PATH);
    let raw = fs::read_to_string(&path).ok()?;
    serde_json::from_str::<CustomReleaseConfig>(&raw).ok()
}

/// 探测 `.github/workflows/` 下是否存在监听 `v*` 标签触发的自动发版流水线
fn detect_tag_release_workflow(root: &Path) -> bool {
    let wf_dir = root.join(".github").join("workflows");
    let Ok(entries) = fs::read_dir(&wf_dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        let ext = p.extension().and_then(|s| s.to_str()).unwrap_or("");
        if ext != "yml" && ext != "yaml" {
            continue;
        }
        if let Ok(text) = fs::read_to_string(&p) {
            let has_tags = text.contains("tags:");
            let has_v_glob =
                text.contains("\"v*\"") || text.contains("'v*'") || text.contains("- v*");
            if has_tags && has_v_glob {
                return true;
            }
        }
    }
    false
}

/// 探测仓库内已知技术栈的版本声明文件 + 自定义规则文件
fn detect_version_targets(
    root: &Path,
    custom_cfg: Option<&CustomReleaseConfig>,
) -> Vec<(GitReleaseVersionTarget, Option<String>)> {
    let builtins: &[(&str, ReleaseVersionFileKind, &str)] = &[
        ("package.json", ReleaseVersionFileKind::PackageJson, "Node"),
        (
            "src-tauri/tauri.conf.json",
            ReleaseVersionFileKind::TauriConf,
            "Tauri",
        ),
        (
            "src-tauri/Cargo.toml",
            ReleaseVersionFileKind::CargoToml,
            "Rust",
        ),
        ("Cargo.toml", ReleaseVersionFileKind::CargoToml, "Rust"),
        (
            "pyproject.toml",
            ReleaseVersionFileKind::PyprojectToml,
            "Python",
        ),
        ("pom.xml", ReleaseVersionFileKind::MavenPom, "Maven"),
        (
            "gradle.properties",
            ReleaseVersionFileKind::GradleProperties,
            "Gradle",
        ),
        (
            "pubspec.yaml",
            ReleaseVersionFileKind::PubspecYaml,
            "Flutter",
        ),
    ];

    let mut seen = HashSet::new();
    let mut found: Vec<(GitReleaseVersionTarget, Option<String>)> = Vec::new();

    for &(rel, kind, label) in builtins {
        let full = root.join(rel);
        let Ok(raw) = fs::read_to_string(&full) else {
            continue;
        };
        let Some((s, e)) = find_version_span(&raw, kind, None, None) else {
            continue;
        };
        let current_version = raw[s..e].trim().to_string();
        if current_version.is_empty() {
            continue;
        }
        let preview = build_version_preview(&raw, s, e);
        let (lockfile_path, lockfile_preview) = if kind == ReleaseVersionFileKind::CargoToml {
            let sibling_lock = Path::new(rel)
                .parent()
                .map(|p| {
                    if p.as_os_str().is_empty() {
                        "Cargo.lock".to_string()
                    } else {
                        format!("{}/Cargo.lock", p.to_string_lossy().replace('\\', "/"))
                    }
                })
                .unwrap_or_else(|| "Cargo.lock".to_string());
            let resolved_lock = if root.join(&sibling_lock).exists() {
                Some(sibling_lock)
            } else if root.join("Cargo.lock").exists() {
                Some("Cargo.lock".to_string())
            } else {
                None
            };
            let lock_prev = resolved_lock.as_deref().and_then(|lock_rel| {
                let pkg_name = extract_cargo_package_name(&raw)?;
                let lock_raw = fs::read_to_string(root.join(lock_rel)).ok()?;
                let (ls, le) = find_cargo_lock_package_version_span(&lock_raw, &pkg_name)?;
                build_version_preview(&lock_raw, ls, le)
            });
            (resolved_lock, lock_prev)
        } else {
            (None, None)
        };

        seen.insert(rel.to_string());
        found.push((
            GitReleaseVersionTarget {
                path: rel.to_string(),
                kind,
                label: label.to_string(),
                current_version,
                selected_by_default: true,
                lockfile_path,
                preview,
                lockfile_preview,
            },
            None,
        ));
    }

    if let Some(cfg) = custom_cfg {
        for rule in &cfg.version_files {
            let Ok(rel) = sanitize_rel_path(&rule.path) else {
                continue;
            };
            if seen.contains(&rel) {
                continue;
            }
            let full = root.join(&rel);
            let Ok(raw) = fs::read_to_string(&full) else {
                continue;
            };
            let Some((s, e)) = find_custom_pattern_version_span(&raw, &rule.pattern) else {
                continue;
            };
            let current_version = raw[s..e].trim().to_string();
            if current_version.is_empty() {
                continue;
            }
            let preview = build_version_preview(&raw, s, e);
            seen.insert(rel.clone());
            found.push((
                GitReleaseVersionTarget {
                    path: rel,
                    kind: ReleaseVersionFileKind::Custom,
                    label: rule
                        .label
                        .as_deref()
                        .map(str::trim)
                        .filter(|l| !l.is_empty())
                        .unwrap_or("Custom")
                        .to_string(),
                    current_version,
                    selected_by_default: true,
                    lockfile_path: None,
                    preview,
                    lockfile_preview: None,
                },
                Some(rule.pattern.clone()),
            ));
        }
    }

    found
}

/// 探测默认公告文件与写入模式
fn detect_notes_target(
    root: &Path,
    custom_cfg: Option<&CustomReleaseConfig>,
) -> GitReleaseNotesTarget {
    if let Some(rule) = custom_cfg.and_then(|c| c.notes.as_ref()) {
        if let Ok(rel) = sanitize_rel_path(&rule.path) {
            let exists = root.join(&rel).exists();
            let mode = rule.mode.unwrap_or_else(|| {
                if rel.to_ascii_lowercase().contains("changelog") {
                    ReleaseNotesMode::Prepend
                } else {
                    ReleaseNotesMode::Overwrite
                }
            });
            return GitReleaseNotesTarget {
                path: rel,
                mode,
                exists,
            };
        }
    }

    if root.join("RELEASE_NOTES.md").exists() {
        return GitReleaseNotesTarget {
            path: "RELEASE_NOTES.md".to_string(),
            mode: ReleaseNotesMode::Overwrite,
            exists: true,
        };
    }
    if root.join("CHANGELOG.md").exists() {
        return GitReleaseNotesTarget {
            path: "CHANGELOG.md".to_string(),
            mode: ReleaseNotesMode::Prepend,
            exists: true,
        };
    }
    GitReleaseNotesTarget {
        path: "RELEASE_NOTES.md".to_string(),
        mode: ReleaseNotesMode::Overwrite,
        exists: false,
    }
}

/// 读取最新 SemVer 标签（按版本号降序）
fn detect_latest_tag(root: &Path) -> Option<String> {
    let out = run_git_optional(root, &["tag", "--sort=-v:refname"]).ok()??;
    out.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_string)
}

/// 只读扫描当前仓库，返回一键发版向导所需的全部前置信息
pub fn inspect_release_prep(working_dir: &Path) -> Result<GitReleasePrepSnapshot, String> {
    let root =
        resolve_repo_root(working_dir).ok_or_else(|| "当前目录不是有效的 Git 仓库".to_string())?;
    let summary = get_repo_summary(&root)?;
    let identity = get_identity(&root).unwrap_or_default();
    let custom_cfg = load_custom_config(&root);
    let detected = detect_version_targets(&root, custom_cfg.as_ref());
    let version_targets: Vec<GitReleaseVersionTarget> =
        detected.into_iter().map(|(t, _)| t).collect();
    let notes_target = detect_notes_target(&root, custom_cfg.as_ref());
    let latest_tag = detect_latest_tag(&root);

    let latest_tag_semver = latest_tag.as_deref().and_then(|t| validate_semver(t).ok());
    let file_version = version_targets.first().map(|t| t.current_version.clone());
    let current_version = file_version.clone().or_else(|| latest_tag_semver.clone());
    // 递增候选以文件版本与最新标签中的较大者为基线，避免本地已有更高标签时仍推荐撞车版本号
    let bump_base = pick_higher_semver(file_version.as_deref(), latest_tag_semver.as_deref());
    let (next_patch, next_minor, next_major) = compute_next_semver_candidates(bump_base.as_deref());

    let project_name = root
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("Project")
        .to_string();

    Ok(GitReleasePrepSnapshot {
        repo_root: root.to_string_lossy().replace('\\', "/"),
        project_name,
        current_branch: summary.branch,
        has_remote: summary.has_remote,
        working_tree_dirty: summary.total_changes > 0,
        dirty_file_count: summary.total_changes,
        identity_configured: identity.configured,
        latest_tag,
        current_version,
        next_patch,
        next_minor,
        next_major,
        has_tag_release_workflow: detect_tag_release_workflow(&root),
        has_custom_config: custom_cfg.is_some(),
        version_targets,
        notes_target,
    })
}

/// 在修改 `Cargo.toml` 后离线更新对应 `Cargo.lock` 的工作区包版本号
fn sync_cargo_lock_offline(cargo_toml: &Path) -> Result<(), String> {
    let mut cmd = Command::new("cargo");
    cmd.arg("update")
        .arg("--manifest-path")
        .arg(cargo_toml)
        .arg("--workspace")
        .arg("--offline");
    #[cfg(target_os = "windows")]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let output = cmd
        .output()
        .map_err(|e| format!("无法调用 cargo 同步 Cargo.lock：{}", e))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(format!("同步 Cargo.lock 失败：{}", stderr));
    }
    Ok(())
}

/// 校验标签名格式（禁止非法引用字符与重复标签）
fn validate_new_tag_name(root: &Path, raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("标签名不能为空".to_string());
    }
    if trimmed.starts_with('-') || trimmed.contains(' ') {
        return Err(format!("标签名格式不合法：{}", trimmed));
    }
    let ref_name = format!("refs/tags/{}", trimmed);
    run_git(root, &["check-ref-format", &ref_name])
        .map_err(|_| format!("标签名「{}」不符合 Git 命名规范", trimmed))?;
    if run_git(root, &["show-ref", "--verify", "--quiet", &ref_name]).is_ok() {
        return Err(format!("本地已存在标签「{}」，请更换新版本号", trimmed));
    }
    Ok(trimmed.to_string())
}

/// 解析待推送的主远程名（优先 `origin`）
fn resolve_primary_remote(root: &Path) -> Result<String, String> {
    let remotes_raw = run_git(root, &["remote"])?;
    let remotes: Vec<&str> = remotes_raw
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if remotes.contains(&"origin") {
        Ok("origin".to_string())
    } else if let Some(first) = remotes.first() {
        Ok((*first).to_string())
    } else {
        Err("当前仓库尚未配置远程仓库，无法推送".to_string())
    }
}

/// 执行一键发版闭环：校验 -> 无损改写版本号与同步 Cargo.lock -> 写公告 -> 提交 -> 打附注标签 -> 可选推送
pub fn execute_release(
    working_dir: &Path,
    req: GitExecuteReleaseRequest,
) -> Result<GitExecuteReleaseResult, String> {
    let root =
        resolve_repo_root(working_dir).ok_or_else(|| "当前目录不是有效的 Git 仓库".to_string())?;
    let version = validate_semver(&req.version)?;
    let tag_name = validate_new_tag_name(&root, &req.tag_name)?;

    let summary_before = get_repo_summary(&root)?;
    if summary_before.is_unborn {
        return Err("空仓库尚未有首次提交，请先提交业务代码后再发版".to_string());
    }
    if summary_before.total_changes > 0 {
        return Err(format!(
            "当前工作区还有 {} 项未提交改动，请先提交或储藏业务代码后再发版，避免混入发版提交",
            summary_before.total_changes
        ));
    }
    let identity = get_identity(&root)?;
    if !identity.configured {
        return Err(
            "尚未配置 Git 提交者身份（user.name / user.email），请先在 Git 界面配置".to_string(),
        );
    }

    let custom_cfg = load_custom_config(&root);
    let detected = detect_version_targets(&root, custom_cfg.as_ref());
    let selected_set: HashSet<String> = req
        .selected_version_paths
        .iter()
        .filter_map(|p| sanitize_rel_path(p).ok())
        .collect();

    let mut updated_files: Vec<String> = Vec::new();
    let mut cargo_tomls_to_sync: Vec<(PathBuf, Option<String>)> = Vec::new();

    // 1. 精确原位替换勾选的版本声明文件
    for (target, custom_pattern) in &detected {
        if !selected_set.contains(&target.path) {
            continue;
        }
        let abs_path = root.join(&target.path);
        let original = fs::read_to_string(&abs_path)
            .map_err(|e| format!("读取版本文件失败 ({}): {}", target.path, e))?;
        let next_content =
            replace_version_in_content(&original, target.kind, &version, custom_pattern.as_deref())
                .map_err(|e| format!("更新 {} 版本号失败：{}", target.path, e))?;
        if next_content != original {
            write_utf8_lf(&abs_path, &next_content)?;
            updated_files.push(target.path.clone());
            if target.kind == ReleaseVersionFileKind::CargoToml {
                cargo_tomls_to_sync.push((abs_path, target.lockfile_path.clone()));
            }
        }
    }

    // 2. 自动离线同步 Cargo.lock（仅在修改了 Cargo.toml 且同级存在 Cargo.lock 时触发）
    for (toml_path, lock_rel) in cargo_tomls_to_sync {
        if let Some(lock_path) = lock_rel {
            sync_cargo_lock_offline(&toml_path)?;
            if !updated_files.contains(&lock_path) {
                updated_files.push(lock_path);
            }
        }
    }

    // 3. 按需写入或顶部追加本地公告文件
    let project_name = root
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("Project")
        .to_string();
    if req.notes_mode != ReleaseNotesMode::None {
        let notes_rel = sanitize_rel_path(&req.notes_path)?;
        let notes_abs = root.join(&notes_rel);
        let final_notes = match req.notes_mode {
            ReleaseNotesMode::Overwrite => {
                format_overwrite_release_notes(&project_name, &tag_name, &req.notes_content)
            }
            ReleaseNotesMode::Prepend => {
                let existing = fs::read_to_string(&notes_abs).unwrap_or_default();
                prepend_changelog_entry(&existing, &tag_name, &req.notes_content)
            }
            ReleaseNotesMode::None => unreachable!(),
        };
        write_utf8_lf(&notes_abs, &final_notes)?;
        if !updated_files.contains(&notes_rel) {
            updated_files.push(notes_rel);
        }
    }

    // 4. 仅暂存本次发版实际改动的文件并创建发版提交
    let mut commit_hash: Option<String> = None;
    if !updated_files.is_empty() {
        let mut add_args: Vec<&str> = Vec::with_capacity(updated_files.len() + 2);
        add_args.push("add");
        add_args.push("--");
        for rel in &updated_files {
            add_args.push(rel.as_str());
        }
        run_git(&root, &add_args)?;

        // 确认暂存区确实存在差异再提交（防止用户填入相同版本号且公告未变）
        let has_staged_diff = run_git(&root, &["diff", "--cached", "--quiet"]).is_err();
        if has_staged_diff {
            let commit_msg = if req.commit_message.trim().is_empty() {
                format!("chore(release): {}", tag_name)
            } else {
                req.commit_message.trim().to_string()
            };
            // 通过临时 UTF-8 无 BOM 文件传入提交信息，规避 Windows 命令行中文编码问题
            let temp_msg_path = std::env::temp_dir().join(format!(
                "jarvis-release-msg-{}-{}.txt",
                std::process::id(),
                Local::now().timestamp_millis()
            ));
            write_utf8_lf(&temp_msg_path, &format!("{}\n", commit_msg))?;
            let temp_str = temp_msg_path.to_string_lossy().to_string();
            let commit_res = run_git(&root, &["commit", "-F", &temp_str]);
            let _ = fs::remove_file(&temp_msg_path);
            commit_res?;

            let short_sha = run_git(&root, &["rev-parse", "--short", "HEAD"])
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            commit_hash = short_sha;
        }
    }

    // 5. 创建附注标签
    let tag_msg = if req.tag_message.trim().is_empty() {
        format!("Release {}", tag_name)
    } else {
        req.tag_message.trim().to_string()
    };
    run_git(&root, &["tag", "-a", &tag_name, "-m", &tag_msg])?;

    // 6. 若勾选推送：先推当前分支，再推新标签
    let mut pushed = false;
    if req.push_after {
        let remote = resolve_primary_remote(&root)?;
        if !summary_before.detached && !summary_before.branch.is_empty() {
            if summary_before.upstream.is_some() {
                run_git_network(&root, &["push", &remote, &summary_before.branch])?;
            } else {
                run_git_network(&root, &["push", "-u", &remote, &summary_before.branch])?;
            }
        }
        push_tag(&root, &tag_name)?;
        pushed = true;
    }

    let summary_after = get_repo_summary(&root)?;
    let message = if pushed {
        format!("已完成 {} 发版并推送分支与标签到远程", tag_name)
    } else {
        format!("已在本地完成 {} 发版提交与打标签", tag_name)
    };

    Ok(GitExecuteReleaseResult {
        version,
        tag_name,
        updated_files,
        commit_hash,
        pushed,
        message,
        summary: summary_after,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lossless_version_replacement_preserves_comments_and_formatting_across_stacks() {
        // 1. package.json：仅替换顶层 version，不改动 dependencies 里的嵌套字段与注释外缩进
        let pkg = "{\n  \"name\": \"demo\",\n  \"version\": \"1.2.3\",\n  \"dependencies\": {\n    \"foo\": {\n      \"version\": \"9.9.9\"\n    }\n  }\n}\n";
        let pkg_next =
            replace_version_in_content(pkg, ReleaseVersionFileKind::PackageJson, "1.3.0", None)
                .unwrap();
        assert!(pkg_next.contains("  \"version\": \"1.3.0\","));
        assert!(pkg_next.contains("\"version\": \"9.9.9\""));

        // 2. Cargo.toml：保留注释，且只改 [package] 下的 version，绝不改 [dependencies] 里的 version
        let cargo = "[package]\nname = \"app\"\nversion = \"0.17.1\" # 主版本号\nedition = \"2021\"\n\n[dependencies]\nserde = { version = \"1.0\" }\n";
        let cargo_next =
            replace_version_in_content(cargo, ReleaseVersionFileKind::CargoToml, "0.17.2", None)
                .unwrap();
        assert!(cargo_next.contains("version = \"0.17.2\" # 主版本号"));
        assert!(cargo_next.contains("serde = { version = \"1.0\" }"));

        // 3. pyproject.toml：支持 PEP 621 [project] 节
        let py = "[project]\nname = \"pydemo\"\nversion = '2.0.1'\n";
        let py_next =
            replace_version_in_content(py, ReleaseVersionFileKind::PyprojectToml, "2.1.0", None)
                .unwrap();
        assert!(py_next.contains("version = '2.1.0'"));

        // 4. Maven pom.xml：必须跳过 <parent> 和 <dependencies> 里的 <version>
        let pom = r#"<project>
  <!-- <version>0.0.0</version> -->
  <parent>
    <groupId>org.springframework.boot</groupId>
    <artifactId>spring-boot-starter-parent</artifactId>
    <version>3.3.0</version>
  </parent>
  <artifactId>orders-service</artifactId>
  <version>1.4.2</version>
  <dependencies>
    <dependency>
      <artifactId>guava</artifactId>
      <version>33.0.0</version>
    </dependency>
  </dependencies>
</project>"#;
        let pom_next =
            replace_version_in_content(pom, ReleaseVersionFileKind::MavenPom, "1.5.0", None)
                .unwrap();
        assert!(pom_next.contains("<version>3.3.0</version>"));
        assert!(pom_next.contains("<version>1.5.0</version>"));
        assert!(pom_next.contains("<version>33.0.0</version>"));

        // 5. gradle.properties：保留等号两侧空格与行尾注释
        let gradle = "# Gradle props\norg.gradle.jvmargs=-Xmx2g\nversion = 3.1.0 # release\n";
        let gradle_next = replace_version_in_content(
            gradle,
            ReleaseVersionFileKind::GradleProperties,
            "3.2.0",
            None,
        )
        .unwrap();
        assert!(gradle_next.contains("version = 3.2.0 # release"));

        // 6. Flutter pubspec.yaml：保留 +buildNumber
        let pubspec = "name: flutter_app\nversion: 1.0.5+12 # build\n";
        let pubspec_next =
            replace_version_in_content(pubspec, ReleaseVersionFileKind::PubspecYaml, "1.1.0", None)
                .unwrap();
        assert!(pubspec_next.contains("version: 1.1.0+12 # build"));

        // 7. 自定义规则（如 Go version.go）
        let go_src = "package cmd\n\nconst Version = \"0.8.1\"\n";
        let go_next = replace_version_in_content(
            go_src,
            ReleaseVersionFileKind::Custom,
            "0.9.0",
            Some("const Version = \"{{version}}\""),
        )
        .unwrap();
        assert!(go_next.contains("const Version = \"0.9.0\""));
    }

    #[test]
    fn changelog_prepend_and_semver_candidates_work_as_expected() {
        assert_eq!(
            compute_next_semver_candidates(Some("0.17.1")),
            (
                "0.17.2".to_string(),
                "0.18.0".to_string(),
                "1.0.0".to_string()
            )
        );

        let existing = "# Changelog\n\nAll notable changes.\n\n## v0.1.0 (2026-01-01)\n\n- init\n";
        let updated = prepend_changelog_entry(existing, "v0.2.0", "- add release wizard");
        let idx_new = updated.find("## v0.2.0").unwrap();
        let idx_old = updated.find("## v0.1.0").unwrap();
        assert!(idx_new < idx_old);
        assert!(updated.starts_with("# Changelog\n\nAll notable changes."));
    }

    #[test]
    fn inspect_and_execute_release_end_to_end_on_temp_repo() {
        let dir = std::env::temp_dir().join(format!(
            "jarvis-release-test-{}",
            Local::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        fs::create_dir_all(&dir).unwrap();

        run_git(&dir, &["init", "-b", "main"]).unwrap();
        run_git(&dir, &["config", "user.name", "Test User"]).unwrap();
        run_git(&dir, &["config", "user.email", "test@example.com"]).unwrap();

        write_utf8_lf(
            &dir.join("package.json"),
            "{\n  \"name\": \"demo\",\n  \"version\": \"1.0.0\"\n}\n",
        )
        .unwrap();
        write_utf8_lf(
            &dir.join("RELEASE_NOTES.md"),
            "# demo v1.0.0\n\nInitial release.\n",
        )
        .unwrap();
        run_git(&dir, &["add", "."]).unwrap();
        run_git(&dir, &["commit", "-m", "chore: initial commit"]).unwrap();
        run_git(&dir, &["tag", "-a", "v1.0.0", "-m", "Release v1.0.0"]).unwrap();

        let snap = inspect_release_prep(&dir).unwrap();
        assert!(!snap.working_tree_dirty);
        assert_eq!(snap.latest_tag.as_deref(), Some("v1.0.0"));
        assert_eq!(snap.current_version.as_deref(), Some("1.0.0"));
        assert_eq!(snap.next_patch, "1.0.1");
        assert_eq!(snap.version_targets.len(), 1);
        assert_eq!(snap.version_targets[0].path, "package.json");
        let pkg_preview = snap.version_targets[0].preview.as_ref().unwrap();
        assert_eq!(pkg_preview.line_number, 3);
        assert_eq!(pkg_preview.line_prefix, "  \"version\": \"");
        assert_eq!(pkg_preview.line_suffix, "\"");
        assert_eq!(pkg_preview.before_lines, vec!["{", "  \"name\": \"demo\","]);
        assert_eq!(pkg_preview.after_lines, vec!["}"]);
        assert_eq!(snap.notes_target.path, "RELEASE_NOTES.md");
        assert_eq!(snap.notes_target.mode, ReleaseNotesMode::Overwrite);

        let res = execute_release(
            &dir,
            GitExecuteReleaseRequest {
                version: "1.0.1".to_string(),
                tag_name: "v1.0.1".to_string(),
                selected_version_paths: vec!["package.json".to_string()],
                notes_mode: ReleaseNotesMode::Overwrite,
                notes_path: "RELEASE_NOTES.md".to_string(),
                notes_content: "## 问题修复\n\n- 修复测试缺陷".to_string(),
                commit_message: String::new(),
                tag_message: String::new(),
                push_after: false,
            },
        )
        .unwrap();

        assert_eq!(res.version, "1.0.1");
        assert_eq!(res.tag_name, "v1.0.1");
        assert!(res.commit_hash.is_some());
        assert!(!res.pushed);
        assert!(res.updated_files.contains(&"package.json".to_string()));
        assert!(res.updated_files.contains(&"RELEASE_NOTES.md".to_string()));

        let pkg_after = fs::read_to_string(dir.join("package.json")).unwrap();
        assert!(pkg_after.contains("\"version\": \"1.0.1\""));
        let notes_after = fs::read_to_string(dir.join("RELEASE_NOTES.md")).unwrap();
        assert!(notes_after.contains("v1.0.1"));
        assert!(notes_after.contains("修复测试缺陷"));
        assert!(!notes_after.starts_with('\u{FEFF}'));

        let tags = run_git(&dir, &["tag", "-l"]).unwrap();
        assert!(tags.lines().any(|l| l.trim() == "v1.0.1"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cargo_lock_preview_and_higher_tag_baseline_work_accurately() {
        // 1. Cargo.lock 匹配本地工作区包（跳过同名远程包）并生成准确行号与上下文
        let lock = r#"[[package]]
name = "demo-app"
version = "0.1.0"
source = "registry+https://github.com/rust-lang/crates.io-index"

[[package]]
name = "demo-app"
version = "0.17.1"
dependencies = [
 "serde",
]
"#;
        let (s, e) = find_cargo_lock_package_version_span(lock, "demo-app").unwrap();
        assert_eq!(&lock[s..e], "0.17.1");
        let prev = build_version_preview(lock, s, e).unwrap();
        assert_eq!(prev.line_number, 8);
        assert_eq!(prev.line_prefix, "version = \"");
        assert_eq!(prev.line_suffix, "\"");
        assert_eq!(
            prev.before_lines,
            vec!["[[package]]", "name = \"demo-app\""]
        );
        assert_eq!(prev.after_lines, vec!["dependencies = [", " \"serde\","]);

        // 2. 文件版本 0.17.1、本地标签 v0.17.2 时，递增基线应取 0.17.2，补丁推荐 0.17.3
        let base = pick_higher_semver(Some("0.17.1"), Some("0.17.2"));
        assert_eq!(base.as_deref(), Some("0.17.2"));
        assert_eq!(
            compute_next_semver_candidates(base.as_deref()),
            (
                "0.17.3".to_string(),
                "0.18.0".to_string(),
                "1.0.0".to_string()
            )
        );
        // 正式版高于同号预发布版
        assert_eq!(
            pick_higher_semver(Some("1.0.0-rc.1"), Some("1.0.0")).as_deref(),
            Some("1.0.0")
        );
    }
}
