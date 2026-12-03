//! # git/stash.rs — Git 工作区储藏（Stash）封装
//!
//! 负责列出（附带改动文件数/增删行/代表文件名摘要）、查看单条储藏详情与单文件 Diff（兼容 `-u` 未跟踪新文件）、
//! 创建、应用/弹出恢复与丢弃 `git stash` 条目，让开发者在操作储藏前即可清晰预览全部改动。
//!
//! ## Key Exports
//! - `list_stashes()`: 查询当前仓库全部储藏条目（含文件数、行数统计与前 3 个文件名摘要）
//! - `get_stash_detail()`: 查询指定索引储藏的完整改动文件清单（含 `-u` 未跟踪新文件）
//! - `get_stash_file_diff()`: 查询指定储藏中单个文件的 unified diff
//! - `push_stash()`: 将当前工作区改动存入新储藏
//! - `apply_stash()`: 应用（`apply`）或弹出恢复（`pop`）指定索引储藏
//! - `drop_stash()`: 丢弃指定索引储藏
//! - `parse_stash_records()`: 纯函数解析器（供单元测试覆盖）
//!
//! ## Dependencies
//! - Internal: `super::runner`, `super::status`, `super::types`

use std::collections::HashMap;
use std::path::Path;

use super::runner::{resolve_repo_root, run_git, run_git_optional, run_git_raw};
use super::status::{analyze_diff, get_repo_summary, get_status};
use super::types::{GitCommitFile, GitDiffResponse, GitOpResult, GitStashDetail, GitStashItem};

const RECORD_SEP: char = '\x1e';
const FIELD_SEP: char = '\x1f';
/// 列表摘要默认最多预统计前 30 条储藏的文件数与行数，避免极端多储藏仓库列表拉取过慢
const MAX_SUMMARY_STAT_ITEMS: usize = 30;
const MAX_SAMPLE_FILES: usize = 3;

/// 从 `git stash` 自动生成的标题（如 `On master: 临时保存` 或 `WIP on feat: abc 标题`）提取分支名与说明
fn split_stash_subject(raw_subject: &str) -> (String, String) {
    let trimmed = raw_subject.trim();
    for prefix in ["WIP on ", "On "] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            if let Some((branch, msg)) = rest.split_once(':') {
                let clean_msg = msg.trim();
                return (
                    branch.trim().to_string(),
                    if clean_msg.is_empty() {
                        trimmed.to_string()
                    } else {
                        clean_msg.to_string()
                    },
                );
            }
        }
    }
    (String::new(), trimmed.to_string())
}

/// 纯函数：解析 `git stash list --format=%gd%x1f%gs%x1f%ct%x1e` 输出
pub fn parse_stash_records(raw: &str) -> Vec<GitStashItem> {
    let mut items = Vec::new();
    for rec in raw.split(RECORD_SEP) {
        let trimmed = rec.trim();
        if trimmed.is_empty() {
            continue;
        }
        let cols: Vec<&str> = trimmed.split(FIELD_SEP).collect();
        if cols.len() < 3 {
            continue;
        }
        let ref_name = cols[0].trim().to_string();
        let index = ref_name
            .strip_prefix("stash@{")
            .and_then(|s| s.strip_suffix('}'))
            .and_then(|n| n.parse::<u32>().ok())
            .unwrap_or(items.len() as u32);
        let (branch, message) = split_stash_subject(cols[1]);
        let timestamp = cols[2].trim().parse::<i64>().unwrap_or(0);

        items.push(GitStashItem {
            index,
            ref_name,
            branch,
            message,
            timestamp,
            file_count: 0,
            additions: 0,
            deletions: 0,
            sample_files: Vec::new(),
        });
    }
    items
}

/// 解析 NUL 分隔的 `--numstat -z` 输出，按新文件路径映射 `(additions, deletions)`（免疫中文与空格路径）
fn parse_numstat_z(raw: &[u8]) -> Vec<(String, u32, u32)> {
    let tokens: Vec<&[u8]> = raw.split(|b| *b == 0).collect();
    let mut out = Vec::new();
    let mut idx = 0;
    while idx < tokens.len() {
        let tok = tokens[idx];
        idx += 1;
        if tok.is_empty() {
            continue;
        }
        let line = String::from_utf8_lossy(tok);
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 3 {
            continue;
        }
        let add = cols[0].trim().parse::<u32>().unwrap_or(0);
        let del = cols[1].trim().parse::<u32>().unwrap_or(0);
        if cols[2].is_empty() {
            // 重命名/复制条目：`add\tdel\t\0old_path\0new_path\0`
            if idx + 1 < tokens.len() {
                let new_path = String::from_utf8_lossy(tokens[idx + 1]).into_owned();
                idx += 2;
                if !new_path.is_empty() {
                    out.push((new_path, add, del));
                }
            }
        } else {
            out.push((cols[2].to_string(), add, del));
        }
    }
    out
}

/// 解析 NUL 分隔的 `--name-status -z -M` 输出，返回 `(status, path, orig_path)` 列表
fn parse_name_status_z(raw: &[u8]) -> Vec<(String, String, Option<String>)> {
    let tokens: Vec<&[u8]> = raw.split(|b| *b == 0).collect();
    let mut out = Vec::new();
    let mut idx = 0;
    while idx < tokens.len() {
        let tok = tokens[idx];
        idx += 1;
        if tok.is_empty() {
            continue;
        }
        let raw_status = String::from_utf8_lossy(tok);
        let status_code = raw_status.trim().chars().next().unwrap_or('M').to_string();
        if status_code == "R" || status_code == "C" {
            if idx + 1 < tokens.len() {
                let orig = String::from_utf8_lossy(tokens[idx]).into_owned();
                let path = String::from_utf8_lossy(tokens[idx + 1]).into_owned();
                idx += 2;
                if !path.is_empty() {
                    out.push((status_code, path, Some(orig)));
                }
            }
        } else if idx < tokens.len() {
            let path = String::from_utf8_lossy(tokens[idx]).into_owned();
            idx += 1;
            if !path.is_empty() {
                out.push((status_code, path, None));
            }
        }
    }
    out
}

/// 采集单条储藏内的全部变更文件清单：
/// 1. 相对第一父提交（`stash@{N}^1`）的已跟踪文件改动；
/// 2. 若存在第三父提交（`stash@{N}^3`，即 `-u` / `--include-untracked` 产生的未跟踪文件树），追加为新增文件 `A`。
fn collect_stash_files(root: &Path, index: u32) -> Result<Vec<GitCommitFile>, String> {
    let ref_name = format!("stash@{{{}}}", index);
    let base_ref = format!("{}^1", ref_name);
    let untracked_ref = format!("{}^3", ref_name);

    let status_raw = run_git_raw(
        root,
        &["diff", "--name-status", "-z", "-M", &base_ref, &ref_name],
    )?;
    let numstat_raw = run_git_raw(
        root,
        &["diff", "--numstat", "-z", "-M", &base_ref, &ref_name],
    )?;

    let mut stats_by_path: HashMap<String, (u32, u32)> = HashMap::new();
    for (path, add, del) in parse_numstat_z(&numstat_raw) {
        stats_by_path.insert(path, (add, del));
    }

    let mut files: Vec<GitCommitFile> = Vec::new();
    for (status, path, orig_path) in parse_name_status_z(&status_raw) {
        let (additions, deletions) = stats_by_path.get(&path).copied().unwrap_or((0, 0));
        files.push(GitCommitFile {
            path,
            orig_path,
            status,
            additions,
            deletions,
        });
    }

    // 探测是否存在 `-u` 未跟踪文件父提交 `stash@{N}^3`
    let has_untracked_parent =
        run_git_optional(root, &["rev-parse", "--verify", "--quiet", &untracked_ref])
            .ok()
            .flatten()
            .is_some();

    if has_untracked_parent {
        if let Ok(untracked_raw) = run_git_raw(
            root,
            &[
                "diff-tree",
                "--no-commit-id",
                "--numstat",
                "-z",
                "-r",
                "--root",
                &untracked_ref,
                "--",
            ],
        ) {
            for (path, add, _del) in parse_numstat_z(&untracked_raw) {
                if !files.iter().any(|f| f.path == path) {
                    files.push(GitCommitFile {
                        path,
                        orig_path: None,
                        status: "A".to_string(),
                        additions: add,
                        deletions: 0,
                    });
                }
            }
        }
    }

    Ok(files)
}

fn fill_stash_summary(item: &mut GitStashItem, files: &[GitCommitFile]) {
    item.file_count = files.len() as u32;
    item.additions = files.iter().map(|f| f.additions).sum();
    item.deletions = files.iter().map(|f| f.deletions).sum();
    item.sample_files = files
        .iter()
        .take(MAX_SAMPLE_FILES)
        .map(|f| f.path.clone())
        .collect();
}

/// 查询当前仓库的全部工作区储藏条目（附带文件数、增删行与代表文件名摘要）
pub fn list_stashes(dir: &Path) -> Result<Vec<GitStashItem>, String> {
    let root = resolve_repo_root(dir).ok_or_else(|| "当前目录不是有效的 Git 仓库".to_string())?;
    let raw = run_git(&root, &["stash", "list", "--format=%gd%x1f%gs%x1f%ct%x1e"])?;
    let mut items = parse_stash_records(&raw);
    for item in items.iter_mut().take(MAX_SUMMARY_STAT_ITEMS) {
        if let Ok(files) = collect_stash_files(&root, item.index) {
            fill_stash_summary(item, &files);
        }
    }
    Ok(items)
}

/// 查询指定索引储藏的完整元数据与全部改动文件清单（含 `-u` 未跟踪新文件）
pub fn get_stash_detail(dir: &Path, index: u32) -> Result<GitStashDetail, String> {
    let root = resolve_repo_root(dir).ok_or_else(|| "当前目录不是有效的 Git 仓库".to_string())?;
    let raw = run_git(&root, &["stash", "list", "--format=%gd%x1f%gs%x1f%ct%x1e"])?;
    let mut stash = parse_stash_records(&raw)
        .into_iter()
        .find(|item| item.index == index)
        .ok_or_else(|| format!("未找到储藏 stash@{{{}}}", index))?;
    let files = collect_stash_files(&root, index)?;
    fill_stash_summary(&mut stash, &files);
    Ok(GitStashDetail { stash, files })
}

/// 查询指定索引储藏中单个文件的 unified diff（自动兼容已跟踪改动与 `-u` 未跟踪新建文件）
pub fn get_stash_file_diff(
    dir: &Path,
    index: u32,
    rel_path: &str,
) -> Result<GitDiffResponse, String> {
    let root = resolve_repo_root(dir).ok_or_else(|| "当前目录不是有效的 Git 仓库".to_string())?;
    let clean_path = rel_path.trim();
    if clean_path.is_empty() || clean_path.starts_with('-') {
        return Err("非法的文件路径".to_string());
    }

    let ref_name = format!("stash@{{{}}}", index);
    let base_ref = format!("{}^1", ref_name);
    let untracked_ref = format!("{}^3", ref_name);

    let tracked_diff = run_git(
        &root,
        &["diff", "-M", &base_ref, &ref_name, "--", clean_path],
    )?;
    if !tracked_diff.trim().is_empty() {
        let mut resp = analyze_diff(clean_path, tracked_diff);
        resp.image_diff =
            super::media::build_stash_image_diff(&root, index, clean_path, false, &resp.diff);
        return Ok(resp);
    }

    // 若在已跟踪差异中为空，则检查是否为 `-u` 藏进第三父提交的未跟踪新文件
    let has_untracked_parent =
        run_git_optional(&root, &["rev-parse", "--verify", "--quiet", &untracked_ref])
            .ok()
            .flatten()
            .is_some();
    if has_untracked_parent {
        let untracked_diff = run_git(
            &root,
            &["show", "--format=", &untracked_ref, "--", clean_path],
        )?;
        if !untracked_diff.trim().is_empty() {
            let mut resp = analyze_diff(clean_path, untracked_diff);
            resp.image_diff =
                super::media::build_stash_image_diff(&root, index, clean_path, true, &resp.diff);
            return Ok(resp);
        }
    }

    Ok(analyze_diff(clean_path, String::new()))
}

/// 将当前工作区更改储藏入栈（`include_untracked = true` 时附加 `-u` 一并收起未跟踪新文件）
pub fn push_stash(
    dir: &Path,
    message: Option<&str>,
    include_untracked: bool,
) -> Result<GitOpResult, String> {
    let root = resolve_repo_root(dir).ok_or_else(|| "当前目录不是有效的 Git 仓库".to_string())?;
    let status = get_status(&root)?;
    if status.summary.is_unborn {
        return Err("当前仓库尚未完成首次提交，Git 不支持对空仓库执行储藏（stash）".to_string());
    }
    if status.summary.total_changes == 0 {
        return Err("当前工作区干净，没有可储藏的更改".to_string());
    }

    let mut args: Vec<String> = vec!["stash".to_string(), "push".to_string()];
    if include_untracked {
        args.push("--include-untracked".to_string());
    }
    if let Some(msg) = message.map(str::trim).filter(|s| !s.is_empty()) {
        if msg.chars().any(|c| c.is_control()) {
            return Err("储藏备注不能包含换行或控制字符".to_string());
        }
        args.push("-m".to_string());
        args.push(msg.to_string());
    }

    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    run_git(&root, &arg_refs)?;

    Ok(GitOpResult {
        message: "已将当前工作区改动储藏（Stash）".to_string(),
        summary: get_repo_summary(&root)?,
    })
}

/// 应用或弹出恢复指定索引的储藏条目（`drop_after = true` 为 `pop`，`false` 为 `apply`）
pub fn apply_stash(dir: &Path, index: u32, drop_after: bool) -> Result<GitOpResult, String> {
    let root = resolve_repo_root(dir).ok_or_else(|| "当前目录不是有效的 Git 仓库".to_string())?;
    let ref_name = format!("stash@{{{}}}", index);
    let subcmd = if drop_after { "pop" } else { "apply" };
    run_git(&root, &["stash", subcmd, &ref_name])?;

    Ok(GitOpResult {
        message: if drop_after {
            format!("已弹出并恢复储藏 {}", ref_name)
        } else {
            format!("已应用储藏 {}（原储藏记录仍保留）", ref_name)
        },
        summary: get_repo_summary(&root)?,
    })
}

/// 丢弃指定索引的储藏条目
pub fn drop_stash(dir: &Path, index: u32) -> Result<GitOpResult, String> {
    let root = resolve_repo_root(dir).ok_or_else(|| "当前目录不是有效的 Git 仓库".to_string())?;
    let ref_name = format!("stash@{{{}}}", index);
    run_git(&root, &["stash", "drop", &ref_name])?;

    Ok(GitOpResult {
        message: format!("已丢弃储藏 {}", ref_name),
        summary: get_repo_summary(&root)?,
    })
}
