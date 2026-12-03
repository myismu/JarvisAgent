//! # git/status.rs — 工作区状态解析与单文件 Diff 读取
//!
//! 解析 `git status --porcelain=v2 --branch -z` 机器可读格式，统计分支同步进度与变更清单，
//! 并按需读取工作区/暂存区/未跟踪文件的 unified diff。
//!
//! ## Key Exports
//! - `get_repo_summary()`: 获取标题栏徽标所需的轻量仓库摘要
//! - `get_status()`: 获取完整的工作区文件变更列表
//! - `get_working_diff()`: 获取单个工作区或暂存区文件的 unified diff
//! - `parse_porcelain_v2_z()`: 纯函数解析器（便于单元测试覆盖）

use std::path::Path;

use super::media::{build_untracked_image_diff, build_working_image_diff, is_bitmap_image};
use super::runner::{resolve_primary_remote_url, resolve_repo_root, run_git, run_git_raw};
use super::types::{GitDiffResponse, GitFileChange, GitRepoSummary, GitStatusResponse};

/// 单个 Diff 返回的最大字节数（约 400KB），超过后截断保护防止前端渲染卡顿
pub(super) const MAX_DIFF_BYTES: usize = 400_000;
/// 变更列表默认单批拉取上限（兼顾常规项目完整展示与万级变更大仓防卡顿）
pub const DEFAULT_STATUS_LIMIT: usize = 300;
/// 变更列表单批硬上限，防止前端误传极大值压垮 IPC 与渲染进程
pub const MAX_STATUS_LIMIT: usize = 2000;

/// 统计 unified diff 的新增/删除行数，并检测是否为二进制文件差异
pub(super) fn analyze_diff(path: &str, raw_diff: String) -> GitDiffResponse {
    let is_binary = raw_diff.contains("Binary files ")
        || raw_diff.contains("GIT binary patch")
        || raw_diff.as_bytes().contains(&0);

    let (diff, truncated) = if raw_diff.len() > MAX_DIFF_BYTES {
        // 按 UTF-8 字符边界安全截断，绝不在多字节汉字中间切开
        let mut end = MAX_DIFF_BYTES;
        while end > 0 && !raw_diff.is_char_boundary(end) {
            end -= 1;
        }
        (raw_diff[..end].to_string(), true)
    } else {
        (raw_diff, false)
    };

    let mut additions: u32 = 0;
    let mut deletions: u32 = 0;
    if !is_binary {
        for line in diff.lines() {
            if line.starts_with("+++") || line.starts_with("---") {
                continue;
            }
            if line.starts_with('+') {
                additions = additions.saturating_add(1);
            } else if line.starts_with('-') {
                deletions = deletions.saturating_add(1);
            }
        }
    }

    GitDiffResponse {
        path: path.to_string(),
        diff,
        additions,
        deletions,
        is_binary,
        truncated,
        image_diff: None,
    }
}

/// 纯函数：解析 `git status --porcelain=v2 --branch -z` 的原始 NUL 分隔字节流（全量返回，供内部调用与单测复用）
pub fn parse_porcelain_v2_z(repo_root: &str, raw: &[u8]) -> GitStatusResponse {
    parse_porcelain_v2_z_paged(repo_root, raw, usize::MAX, 0, None)
}

/// 纯函数：分页与关键词过滤解析 `git status --porcelain=v2 --branch -z`。
///
/// 设计要点：
/// 1. `summary` 始终反映仓库全量精确统计（即使 `limit = 0` 或仅拉取前 300 条，标题栏徽标数字依然准确）；
/// 2. 当 `limit == 0` 时不分配任何 `GitFileChange` 结构体（专供标题栏轻量摘要 `get_repo_summary`）；
/// 3. 返回列表按「冲突 -> 已暂存 -> 未暂存/未跟踪」三档优先级稳定排布，确保关键改动绝不会被海量未暂存文件挤出首页；
/// 4. 支持在后端基于全量记录做大小写不敏感的路径关键词检索，再按 `offset + limit` 切片返回。
pub fn parse_porcelain_v2_z_paged(
    repo_root: &str,
    raw: &[u8],
    limit: usize,
    offset: usize,
    search: Option<&str>,
) -> GitStatusResponse {
    let mut summary = GitRepoSummary {
        is_repo: true,
        repo_root: repo_root.to_string(),
        ..Default::default()
    };
    let collect_files = limit > 0;
    let search_lower = search
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_lowercase());
    let mut conflicted_files: Vec<GitFileChange> = Vec::new();
    let mut staged_files: Vec<GitFileChange> = Vec::new();
    let mut unstaged_files: Vec<GitFileChange> = Vec::new();
    let mut total_changes: u32 = 0;
    let mut head_oid_short = String::new();

    let matches_search = |path: &str, orig_path: Option<&str>| -> bool {
        let Some(ref kw) = search_lower else {
            return true;
        };
        if path.to_lowercase().contains(kw) {
            return true;
        }
        orig_path
            .map(|o| o.to_lowercase().contains(kw))
            .unwrap_or(false)
    };

    // 以 NUL (\0) 拆分成令牌流；重命名记录 (`2 ...`) 会在自身之后额外占用一个令牌存放原路径
    let tokens: Vec<&[u8]> = raw.split(|b| *b == 0).collect();
    let mut idx = 0;
    while idx < tokens.len() {
        let token = tokens[idx];
        idx += 1;
        if token.is_empty() {
            continue;
        }
        let line = String::from_utf8_lossy(token);

        if let Some(rest) = line.strip_prefix("# branch.oid ") {
            let trimmed = rest.trim();
            if trimmed == "(initial)" {
                // 空仓库（尚未有任何一次提交）时，porcelain v2 会输出 `# branch.oid (initial)`
                summary.is_unborn = true;
            } else if trimmed.len() >= 7 {
                head_oid_short = trimmed[..7].to_string();
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("# branch.head ") {
            let head = rest.trim();
            if head == "(detached)" {
                summary.detached = true;
            } else {
                summary.branch = head.to_string();
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("# branch.upstream ") {
            let up = rest.trim();
            if !up.is_empty() {
                summary.upstream = Some(up.to_string());
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("# branch.ab ") {
            // 格式：`+ahead -behind`
            for part in rest.split_whitespace() {
                if let Some(a) = part.strip_prefix('+') {
                    summary.ahead = a.parse::<u32>().unwrap_or(0);
                } else if let Some(b) = part.strip_prefix('-') {
                    summary.behind = b.parse::<u32>().unwrap_or(0);
                }
            }
            continue;
        }
        if line.starts_with("# ") {
            continue;
        }

        // 未跟踪文件：`? <path>`
        if let Some(path) = line.strip_prefix("? ") {
            summary.untracked_count += 1;
            total_changes += 1;
            if collect_files && matches_search(path, None) {
                unstaged_files.push(GitFileChange {
                    path: path.to_string(),
                    orig_path: None,
                    status: "?".to_string(),
                    staged_status: None,
                    unstaged_status: Some("?".to_string()),
                    staged: false,
                    unstaged: true,
                    untracked: true,
                    conflicted: false,
                });
            }
            continue;
        }

        // 普通变更：`1 <XY> <sub> <mH> <mI> <mW> <hH> <hI> <path>`（前 8 个空格分隔字段后是完整路径）
        if line.starts_with("1 ") {
            if let Some((xy, path)) = split_porcelain_entry(&line, 8) {
                total_changes += 1;
                let matched = collect_files && matches_search(&path, None);
                push_tracked_change(
                    &mut summary,
                    &mut conflicted_files,
                    &mut staged_files,
                    &mut unstaged_files,
                    xy,
                    path,
                    None,
                    false,
                    matched,
                );
            }
            continue;
        }

        // 重命名/复制：`2 <XY> <sub> <mH> <mI> <mW> <hH> <hI> <X><score> <path>\0<origPath>`
        if line.starts_with("2 ") {
            let orig_path = if idx < tokens.len() && !tokens[idx].is_empty() {
                let s = String::from_utf8_lossy(tokens[idx]).into_owned();
                idx += 1;
                Some(s)
            } else {
                None
            };
            if let Some((xy, path)) = split_porcelain_entry(&line, 9) {
                total_changes += 1;
                let matched = collect_files && matches_search(&path, orig_path.as_deref());
                push_tracked_change(
                    &mut summary,
                    &mut conflicted_files,
                    &mut staged_files,
                    &mut unstaged_files,
                    xy,
                    path,
                    orig_path,
                    false,
                    matched,
                );
            }
            continue;
        }

        // 合并冲突：`u <XY> <sub> <m1> <m2> <m3> <mW> <h1> <h2> <h3> <path>`（10 个字段后是路径）
        if line.starts_with("u ") {
            if let Some((xy, path)) = split_porcelain_entry(&line, 10) {
                total_changes += 1;
                let matched = collect_files && matches_search(&path, None);
                push_tracked_change(
                    &mut summary,
                    &mut conflicted_files,
                    &mut staged_files,
                    &mut unstaged_files,
                    xy,
                    path,
                    None,
                    true,
                    matched,
                );
            }
        }
    }

    if summary.detached && summary.branch.is_empty() {
        summary.branch = if head_oid_short.is_empty() {
            "HEAD".to_string()
        } else {
            head_oid_short
        };
    }
    summary.total_changes = total_changes;

    if !collect_files {
        return GitStatusResponse {
            summary,
            files: Vec::new(),
            total_matched: total_changes,
            has_more: total_changes > 0,
        };
    }

    let total_matched = conflicted_files.len() + staged_files.len() + unstaged_files.len();
    let files: Vec<GitFileChange> = conflicted_files
        .into_iter()
        .chain(staged_files)
        .chain(unstaged_files)
        .skip(offset)
        .take(limit)
        .collect();
    let has_more = offset.saturating_add(files.len()) < total_matched;

    GitStatusResponse {
        summary,
        files,
        total_matched: total_matched as u32,
        has_more,
    }
}

/// 从 porcelain v2 记录行中提取 `<XY>` 与完整文件路径（路径本身可能包含空格）
fn split_porcelain_entry(line: &str, fields_before_path: usize) -> Option<(&str, String)> {
    let mut parts = line.splitn(fields_before_path + 1, ' ');
    let _kind = parts.next()?;
    let xy = parts.next()?;
    for _ in 2..fields_before_path {
        parts.next()?;
    }
    let path = parts.next()?;
    Some((xy, path.to_string()))
}

#[allow(clippy::too_many_arguments)]
fn push_tracked_change(
    summary: &mut GitRepoSummary,
    conflicted_files: &mut Vec<GitFileChange>,
    staged_files: &mut Vec<GitFileChange>,
    unstaged_files: &mut Vec<GitFileChange>,
    xy: &str,
    path: String,
    orig_path: Option<String>,
    conflicted: bool,
    collect_entry: bool,
) {
    let mut chars = xy.chars();
    let x = chars.next().unwrap_or('.');
    let y = chars.next().unwrap_or('.');

    let staged = !conflicted && x != '.';
    let unstaged = !conflicted && y != '.';

    if conflicted {
        summary.conflict_count += 1;
    } else {
        if staged {
            summary.staged_count += 1;
        }
        if unstaged {
            summary.unstaged_count += 1;
        }
    }

    if !collect_entry {
        return;
    }

    let status = if conflicted {
        "U".to_string()
    } else if x != '.' {
        x.to_string()
    } else {
        y.to_string()
    };

    let item = GitFileChange {
        path,
        orig_path,
        status,
        staged_status: if x != '.' { Some(x.to_string()) } else { None },
        unstaged_status: if y != '.' { Some(y.to_string()) } else { None },
        staged,
        unstaged,
        untracked: false,
        conflicted,
    };

    if conflicted {
        conflicted_files.push(item);
    } else if staged {
        staged_files.push(item);
    } else {
        unstaged_files.push(item);
    }
}

/// 内部全量工作区变更查询（供合并冲突检测、AI 提交说明采集等后端流程使用）
pub fn get_status(dir: &Path) -> Result<GitStatusResponse, String> {
    get_status_paged_raw(dir, usize::MAX, 0, None)
}

/// 分页与搜索版工作区变更查询（供前端变更页按上限拉取与无限滚动续载）
pub fn get_status_paged(
    dir: &Path,
    limit: Option<usize>,
    offset: Option<usize>,
    search: Option<&str>,
) -> Result<GitStatusResponse, String> {
    let safe_limit = limit
        .unwrap_or(DEFAULT_STATUS_LIMIT)
        .clamp(1, MAX_STATUS_LIMIT);
    let safe_offset = offset.unwrap_or(0);
    get_status_paged_raw(dir, safe_limit, safe_offset, search)
}

fn get_status_paged_raw(
    dir: &Path,
    limit: usize,
    offset: usize,
    search: Option<&str>,
) -> Result<GitStatusResponse, String> {
    let Some(root) = resolve_repo_root(dir) else {
        return Ok(GitStatusResponse {
            summary: GitRepoSummary::default(),
            files: Vec::new(),
            total_matched: 0,
            has_more: false,
        });
    };
    // 加上 --untracked-files=all：将新建未跟踪目录展开为逐个真实文件，
    // 既能单独暂存，也能逐个预览新增文件的完整 Diff（与 IDEA / VS Code 行为一致）。
    let raw = run_git_raw(
        &root,
        &[
            "status",
            "--porcelain=v2",
            "--branch",
            "--untracked-files=all",
            "-z",
        ],
    )?;
    let mut res = parse_porcelain_v2_z_paged(&root.to_string_lossy(), &raw, limit, offset, search);
    let remote_url = resolve_primary_remote_url(&root);
    res.summary.has_remote = remote_url.is_some();
    res.summary.remote_url = remote_url;
    Ok(res)
}

/// 获取指定目录所属 Git 仓库的轻量摘要（供标题栏微标使用，零文件列表分配）
pub fn get_repo_summary(dir: &Path) -> Result<GitRepoSummary, String> {
    Ok(get_status_paged_raw(dir, 0, 0, None)?.summary)
}

/// 获取工作区或暂存区单文件的 unified diff
pub fn get_working_diff(
    dir: &Path,
    rel_path: &str,
    staged: bool,
    untracked: bool,
) -> Result<GitDiffResponse, String> {
    let root = resolve_repo_root(dir).ok_or_else(|| "当前目录不是有效的 Git 仓库".to_string())?;

    if untracked {
        return build_untracked_file_diff(&root, rel_path);
    }

    // 若工作区 diff 为空但文件处于暂存态，自动回退读取暂存区 diff，避免点开文件看到一片空白
    let (effective, used_staged) = if staged {
        (run_git(&root, &["diff", "--cached", "--", rel_path])?, true)
    } else {
        let raw = run_git(&root, &["diff", "--", rel_path])?;
        if raw.trim().is_empty() {
            match run_git(&root, &["diff", "--cached", "--", rel_path]) {
                Ok(staged_raw) if !staged_raw.trim().is_empty() => (staged_raw, true),
                _ => (raw, false),
            }
        } else {
            (raw, false)
        }
    };

    let mut resp = analyze_diff(rel_path, effective);
    resp.image_diff = build_working_image_diff(&root, rel_path, used_staged, &resp.diff);
    Ok(resp)
}

/// 为未跟踪新文件构造标准新增 unified diff（带路径越界、图片预览与二进制保护）
fn build_untracked_file_diff(root: &Path, rel_path: &str) -> Result<GitDiffResponse, String> {
    let target = root.join(rel_path);
    let canonical_root = root
        .canonicalize()
        .map_err(|e| format!("无法解析仓库根路径：{}", e))?;
    let canonical_target = target
        .canonicalize()
        .map_err(|e| format!("无法读取文件 {}：{}", rel_path, e))?;
    if !canonical_target.starts_with(&canonical_root) {
        return Err("非法路径：禁止访问仓库目录之外的文件".to_string());
    }
    // 兜底保护：若遇到嵌套 Git 子仓库等目录项，跳过文件读取，避免 Windows 报 os error 5
    if canonical_target.is_dir() {
        return Ok(GitDiffResponse {
            path: rel_path.to_string(),
            diff: String::new(),
            additions: 0,
            deletions: 0,
            is_binary: false,
            truncated: false,
            image_diff: None,
        });
    }

    // 未跟踪位图图片直接走媒体模块（先查 metadata 大小再编码，避免把超大原图整份读入内存）
    if is_bitmap_image(rel_path) {
        return Ok(GitDiffResponse {
            path: rel_path.to_string(),
            diff: String::new(),
            additions: 0,
            deletions: 0,
            is_binary: true,
            truncated: false,
            image_diff: build_untracked_image_diff(root, rel_path),
        });
    }

    let bytes =
        std::fs::read(&canonical_target).map_err(|e| format!("读取未跟踪文件失败：{}", e))?;
    // 前 8KB 含 NUL 字节按二进制处理
    let sample_len = bytes.len().min(8192);
    if bytes[..sample_len].contains(&0) {
        return Ok(GitDiffResponse {
            path: rel_path.to_string(),
            diff: String::new(),
            additions: 0,
            deletions: 0,
            is_binary: true,
            truncated: false,
            image_diff: None,
        });
    }

    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = text.lines().collect();
    let mut out = format!(
        "diff --git a/{p} b/{p}\nnew file mode 100644\n--- /dev/null\n+++ b/{p}\n@@ -0,0 +1,{n} @@\n",
        p = rel_path,
        n = lines.len()
    );
    for line in &lines {
        out.push('+');
        out.push_str(line);
        out.push('\n');
        if out.len() > MAX_DIFF_BYTES + 1024 {
            break;
        }
    }
    let mut resp = analyze_diff(rel_path, out);
    // 若为未跟踪的 SVG 矢量图，在保留文本 Diff 的同时附带图片预览载荷
    resp.image_diff = build_untracked_image_diff(root, rel_path);
    Ok(resp)
}
