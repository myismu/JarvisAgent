//! # search.rs — 提供带权限校验的仓库文本搜索工具
//!
//! 实现 agent 可调用的 `search_repo`，支持普通字符串/正则、大小写不敏感搜索；
//! 底层复用 `walk::build_project_walker`（基于 `ignore` crate 自动遵守 `.gitignore` 并带兜底黑名单与体积/字节硬熔断）。
//!
//! ## Key Exports
//! - `search_repo()`: 在指定目录下搜索文本或正则匹配
//! - `search_in_dir()`: 递归搜索目录并返回带文件路径和行号的结果
//!
//! ## Dependencies
//! - Internal: `crate::core::tools::framework::permission`, `super::workspace`, `super::common`, `super::walk`
//! - External: `regex`

use std::path::Path;

use crate::core::tools::framework;
use crate::core::tools::framework::permission::ensure_read_path_permission;

use super::common::{
    display_path, input_patterns, input_string_list, input_usize, is_search_skipped_extension,
    passes_file_filters, read_text_preserve_encoding,
};
use super::walk::{build_project_walker, ProjectWalkOptions};
use super::workspace::get_workspace;

const SEARCH_DEFAULT_LIMIT: usize = 50;
const SEARCH_MAX_LIMIT: usize = 500;
const SEARCH_MAX_CONTEXT_LINES: usize = 10;
/// 单个待搜索文件最大体积（1 MB），避免大日志/SQL 导出/压缩产物撑爆后端内存
const SEARCH_MAX_FILE_BYTES: u64 = 1024 * 1024;
/// 单行输出预览字符上限，防止压缩 JS 或单行 JSONL 撑爆输出
const SEARCH_MAX_LINE_CHARS: usize = 300;
/// 单次 SearchRepo 累计输出字节硬上限（32 KB），到达后立即停止递归扫盘
const SEARCH_MAX_OUTPUT_BYTES: usize = 32 * 1024;

/// 按 UTF-8 字符边界安全截断单行文本，避免切坏多字节中文字符。
fn truncate_search_line(line: &str, max_chars: usize) -> String {
    let mut chars = line.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{}... [行已截断]", prefix)
    } else {
        prefix
    }
}

/// 默认跳过的生成产物与运行数据文件（用于无 `.gitignore` 仓库的兜底：锁文件、压缩静态产物、JSONL 日志、SQLite 库）。
fn is_default_noise_file(path: &Path) -> bool {
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_lowercase();
    if matches!(
        file_name.as_str(),
        "cargo.lock" | "package-lock.json" | "pnpm-lock.yaml" | "yarn.lock" | "bun.lockb"
    ) || file_name.ends_with(".min.js")
        || file_name.ends_with(".min.css")
    {
        return true;
    }
    path.extension()
        .and_then(|s| s.to_str())
        .map(|ext| {
            matches!(
                ext.to_lowercase().as_str(),
                "jsonl" | "db" | "sqlite" | "sqlite3" | "wal" | "shm" | "map"
            )
        })
        .unwrap_or(false)
}

fn line_matches(
    line: &str,
    pattern: &str,
    re: Option<&regex::Regex>,
    case_insensitive: bool,
    pattern_lower: &str,
) -> bool {
    if let Some(re) = re {
        re.is_match(line)
    } else if case_insensitive {
        line.to_lowercase().contains(pattern_lower)
    } else {
        line.contains(pattern)
    }
}

fn append_match_context(
    result: &mut String,
    path: &Path,
    lines: &[&str],
    match_idx: usize,
    context_lines: usize,
) {
    if context_lines == 0 {
        result.push_str(&format!(
            "{}:{}: {}\n",
            display_path(path),
            match_idx + 1,
            truncate_search_line(lines[match_idx].trim(), SEARCH_MAX_LINE_CHARS)
        ));
        return;
    }

    result.push_str(&format!("{}:{}\n", display_path(path), match_idx + 1));
    let start = match_idx.saturating_sub(context_lines);
    let end = (match_idx + context_lines + 1).min(lines.len());
    for (idx, line) in lines.iter().enumerate().take(end).skip(start) {
        let marker = if idx == match_idx { '>' } else { ' ' };
        result.push_str(&format!(
            "{}{:4} | {}\n",
            marker,
            idx + 1,
            truncate_search_line(line, SEARCH_MAX_LINE_CHARS)
        ));
    }
}

pub async fn search_repo(
    app: &tauri::AppHandle,
    input: &serde_json::Value,
    session_id: &str,
) -> framework::ToolCallResult {
    let pattern = input["pattern"].as_str().unwrap_or("");
    let dir_str = input["dir"].as_str().unwrap_or(".");
    let use_regex = input["regex"].as_bool().unwrap_or(false);
    let case_insensitive = input["case_insensitive"].as_bool().unwrap_or(false);
    let ws = get_workspace(app, session_id).await;
    if let Err(e) = ensure_read_path_permission(dir_str) {
        return framework::ToolCallResult::error(e);
    }

    // 如果启用了正则，先验证正则表达式是否有效
    let compiled_regex = if use_regex {
        let re = regex::RegexBuilder::new(pattern)
            .case_insensitive(case_insensitive)
            .build();
        match re {
            Ok(re) => Some(re),
            Err(e) => return framework::ToolCallResult::error(format!("正则表达式无效: {}", e)),
        }
    } else {
        None
    };

    let path = Path::new(dir_str);
    let search_dir = if path.is_absolute() {
        path.to_path_buf()
    } else {
        ws.as_deref()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_default())
            .join(path)
    };
    // 目录不存在就明确报错：静默返回"未找到"会把"路径写错"伪装成"内容不存在"
    if !search_dir.exists() {
        return framework::ToolCallResult::error(format!(
            "SearchRepo 错误: 搜索目录不存在 —— {}",
            search_dir.display()
        ));
    }

    let limit = input_usize(input, "limit")
        .unwrap_or(SEARCH_DEFAULT_LIMIT)
        .min(SEARCH_MAX_LIMIT);
    let context_lines = input_usize(input, "context_lines")
        .unwrap_or(0)
        .min(SEARCH_MAX_CONTEXT_LINES);
    let include_patterns = input_patterns(input, "include");
    let exclude_patterns = input_patterns(input, "exclude");
    let ignore_dirs = input_string_list(input, "ignore_dirs");
    let file_type = input["type"]
        .as_str()
        .or_else(|| input["file_type"].as_str())
        .map(ToString::to_string);
    let pattern_owned = pattern.to_string();
    let result = tokio::task::spawn_blocking(move || {
        let mut remaining = limit;
        let options = SearchOptions {
            re: compiled_regex.as_ref(),
            case_insensitive,
            context_lines,
            include_patterns: &include_patterns,
            exclude_patterns: &exclude_patterns,
            ignore_dirs: &ignore_dirs,
            file_type: file_type.as_deref(),
        };
        search_in_dir(&search_dir, &pattern_owned, &mut remaining, &options)
    })
    .await
    .unwrap_or_default();
    if result.is_empty() {
        framework::ToolCallResult::ok(format!("未找到包含 '{}' 的内容。", pattern))
    } else {
        framework::ToolCallResult::ok(result)
    }
}

pub struct SearchOptions<'a> {
    re: Option<&'a regex::Regex>,
    case_insensitive: bool,
    context_lines: usize,
    include_patterns: &'a [String],
    exclude_patterns: &'a [String],
    ignore_dirs: &'a [String],
    file_type: Option<&'a str>,
}

/// 在目录中递归搜索关键词（支持正则表达式）
///
/// 底层通过 `walk::build_project_walker`（`ignore` crate）自动遵守 `.gitignore` 层级规则并剪枝兜底目录，
/// 同时叠加三道后端硬保护，避免大仓库或运行日志文件拖垮内存与磁盘：
/// 1. 单文件超过 `SEARCH_MAX_FILE_BYTES`（1 MB）直接跳过，不读盘；
/// 2. 单行按 `SEARCH_MAX_LINE_CHARS` 截断；
/// 3. 累计输出达到 `SEARCH_MAX_OUTPUT_BYTES`（32 KB）或 `limit == 0` 时，流式遍历立即中止。
pub fn search_in_dir(
    dir: &Path,
    pattern: &str,
    limit: &mut usize,
    options: &SearchOptions<'_>,
) -> String {
    let mut result = String::new();
    if *limit == 0 {
        return result;
    }

    let skip_noise = options.include_patterns.is_empty() && options.file_type.is_none();
    let mut effective_ignores = options.ignore_dirs.to_vec();
    if skip_noise {
        effective_ignores.push("logs".to_string());
    }

    // 预编译大小写不敏感的匹配（非正则模式）
    let pattern_lower = if options.case_insensitive && options.re.is_none() {
        pattern.to_lowercase()
    } else {
        String::new()
    };

    let walk_opts = ProjectWalkOptions::for_content_search(&effective_ignores);
    let mut truncated_by_bytes = false;

    for entry in build_project_walker(dir, &walk_opts).flatten() {
        if *limit == 0 || truncated_by_bytes {
            break;
        }
        if !entry.file_type().is_some_and(|ft| ft.is_file()) {
            continue;
        }
        let path = entry.into_path();
        if let Some(ext) = path.extension().and_then(|s| s.to_str()) {
            if is_search_skipped_extension(ext) {
                continue;
            }
        }
        if skip_noise && is_default_noise_file(&path) {
            continue;
        }
        if !passes_file_filters(
            &path,
            dir,
            options.include_patterns,
            options.exclude_patterns,
            options.file_type,
        ) {
            continue;
        }
        // 读盘前先校验文件体积，避免大日志/SQL 导出/压缩包被整个加载进内存
        let file_len = match std::fs::metadata(&path) {
            Ok(meta) => meta.len(),
            Err(_) => continue,
        };
        if file_len > SEARCH_MAX_FILE_BYTES {
            continue;
        }
        if let Ok(decoded) = read_text_preserve_encoding(&path) {
            let content = decoded.content;
            let lines: Vec<&str> = content.lines().collect();
            let mut normal_matches = Vec::new();
            let mut definition_matches = Vec::new();
            for (i, line) in lines.iter().enumerate() {
                if line_matches(
                    line,
                    pattern,
                    options.re,
                    options.case_insensitive,
                    &pattern_lower,
                ) {
                    if crate::core::tools::search_tools::looks_like_definition_line(line) {
                        definition_matches.push(i);
                    } else {
                        normal_matches.push(i);
                    }
                }
            }
            definition_matches.extend(normal_matches);
            for i in definition_matches {
                append_match_context(&mut result, &path, &lines, i, options.context_lines);
                *limit = limit.saturating_sub(1);
                if result.len() >= SEARCH_MAX_OUTPUT_BYTES {
                    truncated_by_bytes = true;
                    break;
                }
                if *limit == 0 {
                    result.push_str("... (搜索结果过多，已被截断)\n");
                    break;
                }
            }
        }
    }

    if truncated_by_bytes {
        result.push_str(
            "... (输出体积达到 32KB 上限，已提前停止扫描；请缩小 dir / include / type 范围)\n",
        );
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    #[test]
    fn search_in_dir_respects_gitignore_and_penetrates_explicit_dir() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();

        fs::write(root.join(".gitignore"), "data/\n*.log\n/doc/\n").unwrap();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("data/logs")).unwrap();
        fs::create_dir_all(root.join("doc")).unwrap();

        fs::write(root.join("src/manager.rs"), "pub struct LspManager;\n").unwrap();
        fs::write(root.join("app.log"), "LspManager in log\n").unwrap();
        fs::write(
            root.join("data/logs/run.jsonl"),
            "{\"msg\":\"LspManager\"}\n",
        )
        .unwrap();
        fs::write(root.join("doc/plan.md"), "LspManager architecture\n").unwrap();

        let opts = SearchOptions {
            re: None,
            case_insensitive: false,
            context_lines: 0,
            include_patterns: &[],
            exclude_patterns: &[],
            ignore_dirs: &[],
            file_type: None,
        };

        let mut limit = 50;
        let out_root = search_in_dir(root, "LspManager", &mut limit, &opts);
        assert!(out_root.contains("manager.rs"));
        assert!(!out_root.contains("app.log"));
        assert!(!out_root.contains("run.jsonl"));
        assert!(!out_root.contains("plan.md"));

        // 显式点名搜 doc/ 时能够穿透父级 .gitignore
        let mut limit_doc = 50;
        let out_doc = search_in_dir(&root.join("doc"), "LspManager", &mut limit_doc, &opts);
        assert!(out_doc.contains("plan.md"));
    }

    #[test]
    fn search_in_dir_caps_single_line_and_total_bytes() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();

        // 构造单行超长文本与多处匹配，验证单行截断与 32KB 总输出熔断
        let long_line = format!("Needle {}", "x".repeat(2000));
        let mut content = String::new();
        for _ in 0..300 {
            content.push_str(&long_line);
            content.push('\n');
        }
        fs::write(root.join("big.txt"), content).unwrap();

        let opts = SearchOptions {
            re: None,
            case_insensitive: false,
            context_lines: 0,
            include_patterns: &[],
            exclude_patterns: &[],
            ignore_dirs: &[],
            file_type: None,
        };
        let mut limit = 500;
        let out = search_in_dir(root, "Needle", &mut limit, &opts);
        assert!(out.contains("[行已截断]"));
        assert!(out.contains("32KB 上限"));
        assert!(out.len() < SEARCH_MAX_OUTPUT_BYTES + 2048);
    }
}
