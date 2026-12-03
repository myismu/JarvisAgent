//! # git/log.rs — 分支/标签引用查询、提交历史拓扑与提交详情解析
//!
//! 负责为「历史（Log）」视图提供分支树、带父节点关系的提交列表（供前端绘制 SVG 拓扑图）
//! 以及任意历史提交的改动文件树与单文件 Diff。
//!
//! ## Key Exports
//! - `get_refs()`: 获取本地分支、远程分支与 Tags
//! - `get_log()`: 获取分页提交历史及父提交关系
//! - `get_commit_detail()`: 获取指定提交的完整说明与改动文件清单
//! - `get_commit_file_diff()`: 获取指定提交中单个文件的 unified diff

use std::collections::HashMap;
use std::path::Path;

use super::runner::{resolve_repo_root, run_git};
use super::status::analyze_diff;
use super::types::{
    GitBranchItem, GitCommitDetail, GitCommitFile, GitDiffResponse, GitLogCommit, GitLogResponse,
    GitRefsResponse,
};

/// 记录分隔符（ASCII RS 0x1E）与字段分隔符（ASCII US 0x1F），避免被提交正文中的普通字符误拆
const RECORD_SEP: char = '\x1e';
const FIELD_SEP: char = '\x1f';
/// 大型开源项目默认远程分支与标签拉取上限（按最近创建时间倒序保留最新条目）
pub const DEFAULT_REFS_LIMIT: usize = 200;
/// 单次提交详情默认改动文件数上限（防止万文件初始化或大合并提交卡死右栏）
pub const DEFAULT_COMMIT_FILES_LIMIT: usize = 300;

/// 查询仓库内本地分支（全量）及默认上限保护的远程分支与标签
pub fn get_refs(dir: &Path) -> Result<GitRefsResponse, String> {
    get_refs_limited(dir, Some(DEFAULT_REFS_LIMIT), Some(DEFAULT_REFS_LIMIT))
}

/// 查询仓库引用总览，支持为远程分支与标签分别指定返回上限（本地分支始终全量返回）
pub fn get_refs_limited(
    dir: &Path,
    remote_limit: Option<usize>,
    tag_limit: Option<usize>,
) -> Result<GitRefsResponse, String> {
    let safe_remote_limit = remote_limit.unwrap_or(DEFAULT_REFS_LIMIT).clamp(20, 2000);
    let safe_tag_limit = tag_limit.unwrap_or(DEFAULT_REFS_LIMIT).clamp(20, 2000);
    let root = resolve_repo_root(dir).ok_or_else(|| "当前目录不是有效的 Git 仓库".to_string())?;
    // 附注标签用 *objectname:short 解引用拿到指向的真实提交短哈希；普通分支/轻量标签退回 objectname:short
    const FORMAT_ARG: &str = "--format=%(refname)%1f%(refname:short)%1f%(HEAD)%1f%(upstream:short)%1f%(upstream:track)%1f%(if)%(*objectname:short)%(then)%(*objectname:short)%(else)%(objectname:short)%(end)%1f%(subject)%1e";
    let raw = run_git(
        &root,
        &[
            "for-each-ref",
            "--sort=-creatordate",
            FORMAT_ARG,
            "refs/heads",
            "refs/remotes",
            "refs/tags",
        ],
    )?;

    let mut local_branches = Vec::new();
    let mut remote_branches = Vec::new();
    let mut tags = Vec::new();
    let mut remote_branches_total: u32 = 0;
    let mut tags_total: u32 = 0;

    for rec in raw.split(RECORD_SEP) {
        let trimmed = rec.trim();
        if trimmed.is_empty() {
            continue;
        }
        let cols: Vec<&str> = trimmed.split(FIELD_SEP).collect();
        if cols.len() < 7 {
            continue;
        }
        let full_ref = cols[0];
        // 跳过 origin/HEAD 这类符号指针，避免远程树里多出冗余项
        if full_ref.ends_with("/HEAD") {
            continue;
        }
        if full_ref.starts_with("refs/remotes/") {
            remote_branches_total = remote_branches_total.saturating_add(1);
            if remote_branches.len() >= safe_remote_limit {
                continue;
            }
        } else if full_ref.starts_with("refs/tags/") {
            tags_total = tags_total.saturating_add(1);
            if tags.len() >= safe_tag_limit {
                continue;
            }
        }

        let short_name = cols[1].to_string();
        let is_current = cols[2].trim() == "*";
        let upstream = {
            let u = cols[3].trim();
            if u.is_empty() {
                None
            } else {
                Some(u.to_string())
            }
        };
        let (ahead, behind) = parse_track_counts(cols[4]);
        let commit_hash = cols[5].trim().to_string();
        let subject = cols[6].trim().to_string();

        let item = GitBranchItem {
            name: short_name,
            is_current,
            is_remote: full_ref.starts_with("refs/remotes/"),
            is_unborn: false,
            upstream,
            ahead,
            behind,
            commit_hash,
            subject,
        };

        if full_ref.starts_with("refs/heads/") {
            local_branches.push(item);
        } else if full_ref.starts_with("refs/remotes/") {
            remote_branches.push(item);
        } else if full_ref.starts_with("refs/tags/") {
            tags.push(item);
        }
    }

    // 兜底补全“未诞生分支（unborn branch）”：
    // 刚 git init 尚未首次提交、或通过 git switch --orphan 处于无提交分支时，
    // refs/heads 下尚未落盘该引用，git for-each-ref 不会列出它；
    // 通过 symbolic-ref --short HEAD 读出占位分支名并补入本地分支列表，确保左栏与顶栏一致。
    if !local_branches.iter().any(|b| b.is_current) {
        if let Ok(sym) = run_git(&root, &["symbolic-ref", "--short", "HEAD"]) {
            let unborn_name = sym.trim();
            if !unborn_name.is_empty() && !local_branches.iter().any(|b| b.name == unborn_name) {
                local_branches.push(GitBranchItem {
                    name: unborn_name.to_string(),
                    is_current: true,
                    is_remote: false,
                    is_unborn: true,
                    upstream: None,
                    ahead: 0,
                    behind: 0,
                    commit_hash: String::new(),
                    subject: String::new(),
                });
            }
        }
    }

    // 当前分支置顶，其余按最近提交倒序保持原样
    local_branches.sort_by_key(|b| !b.is_current);

    Ok(GitRefsResponse {
        local_branches,
        remote_branches,
        tags,
        remote_branches_total,
        tags_total,
    })
}

/// 解析 `%(upstream:track)` 输出，例如 `[ahead 2, behind 1]`
pub(super) fn parse_track_counts(track: &str) -> (u32, u32) {
    let mut ahead = 0;
    let mut behind = 0;
    let inner = track.trim().trim_start_matches('[').trim_end_matches(']');
    for segment in inner.split(',') {
        let seg = segment.trim();
        if let Some(num) = seg.strip_prefix("ahead ") {
            ahead = num.trim().parse::<u32>().unwrap_or(0);
        } else if let Some(num) = seg.strip_prefix("behind ") {
            behind = num.trim().parse::<u32>().unwrap_or(0);
        }
    }
    (ahead, behind)
}

/// 分页查询提交历史（默认 `--all --topo-order` 以呈现完整分支拓扑）
pub fn get_log(
    dir: &Path,
    branch: Option<&str>,
    search: Option<&str>,
    limit: usize,
    skip: usize,
) -> Result<GitLogResponse, String> {
    let root = resolve_repo_root(dir).ok_or_else(|| "当前目录不是有效的 Git 仓库".to_string())?;
    let head_hash = run_git(&root, &["rev-parse", "HEAD"])
        .map(|s| s.trim().to_string())
        .unwrap_or_default();

    // 空仓库尚无任何提交时直接返回空列表，避免 git log 报错
    if head_hash.is_empty() {
        return Ok(GitLogResponse {
            commits: Vec::new(),
            has_more: false,
        });
    }

    let safe_limit = limit.clamp(1, 300);
    // 多查 1 条以判断是否还有下一页
    let fetch_count = (safe_limit + 1).to_string();
    let skip_str = skip.to_string();
    let format_arg = "--format=%H%x1f%h%x1f%P%x1f%an%x1f%at%x1f%s%x1f%b%x1f%D%x1e";

    let mut args: Vec<String> = vec![
        "log".to_string(),
        "--topo-order".to_string(),
        format!("-n{}", fetch_count),
        format!("--skip={}", skip_str),
        format_arg.to_string(),
    ];

    if let Some(q) = search.map(str::trim).filter(|s| !s.is_empty()) {
        args.push("--regexp-ignore-case".to_string());
        args.push(format!("--grep={}", q));
    }

    if let Some(br) = branch.map(str::trim).filter(|s| !s.is_empty()) {
        if br.starts_with('-') {
            return Err(format!("非法的分支或标签筛选名称「{}」", br));
        }
        args.push(br.to_string());
        // 显式追加 `--` 分隔符：明确告知 Git 前方参数为引用（revision）而非文件路径，
        // 彻底避免分支/标签名与工作区同名文件或子目录冲突时触发 ambiguous argument 报错。
        args.push("--".to_string());
    } else {
        args.push("--all".to_string());
    }

    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let raw = run_git(&root, &arg_refs)?;
    let mut commits = parse_log_records(&raw, &head_hash);

    let has_more = commits.len() > safe_limit;
    if has_more {
        commits.truncate(safe_limit);
    }

    Ok(GitLogResponse { commits, has_more })
}

/// 纯函数：解析自定义分隔符的 `git log` 输出
pub fn parse_log_records(raw: &str, head_hash: &str) -> Vec<GitLogCommit> {
    let mut commits = Vec::new();
    for rec in raw.split(RECORD_SEP) {
        let trimmed = rec.trim_start_matches(['\r', '\n']);
        if trimmed.is_empty() {
            continue;
        }
        let cols: Vec<&str> = trimmed.split(FIELD_SEP).collect();
        if cols.len() < 8 {
            continue;
        }
        let hash = cols[0].trim().to_string();
        if hash.is_empty() {
            continue;
        }
        let short_hash = cols[1].trim().to_string();
        let parents: Vec<String> = cols[2]
            .split_whitespace()
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();
        let author_name = cols[3].trim().to_string();
        let author_time = cols[4].trim().parse::<i64>().unwrap_or(0);
        let subject = cols[5].trim().to_string();
        let body = cols[6].trim().to_string();
        let refs: Vec<String> = cols[7]
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.ends_with("/HEAD"))
            .map(str::to_string)
            .collect();
        let is_head = !head_hash.is_empty() && hash == head_hash;

        commits.push(GitLogCommit {
            hash,
            short_hash,
            parents,
            author_name,
            author_time,
            subject,
            body,
            refs,
            is_head,
        });
    }
    commits
}

/// 查询某次提交的详情与默认上限保护的改动文件清单
pub fn get_commit_detail(dir: &Path, hash: &str) -> Result<GitCommitDetail, String> {
    get_commit_detail_limited(dir, hash, Some(DEFAULT_COMMIT_FILES_LIMIT))
}

/// 查询某次提交的详情与改动文件清单，超过 `file_limit` 时截断保护并回传真实文件总数
pub fn get_commit_detail_limited(
    dir: &Path,
    hash: &str,
    file_limit: Option<usize>,
) -> Result<GitCommitDetail, String> {
    let safe_limit = file_limit
        .unwrap_or(DEFAULT_COMMIT_FILES_LIMIT)
        .clamp(50, 2000);
    let root = resolve_repo_root(dir).ok_or_else(|| "当前目录不是有效的 Git 仓库".to_string())?;
    let clean_hash = hash.trim();
    if clean_hash.is_empty() || clean_hash.starts_with('-') {
        return Err("非法的提交哈希".to_string());
    }
    let head_hash = run_git(&root, &["rev-parse", "HEAD"])
        .map(|s| s.trim().to_string())
        .unwrap_or_default();

    let format_arg = "--format=%H%x1f%h%x1f%P%x1f%an%x1f%at%x1f%s%x1f%b%x1f%D%x1e";
    let meta_raw = run_git(&root, &["show", "-s", format_arg, clean_hash, "--"])?;
    let commit = parse_log_records(&meta_raw, &head_hash)
        .into_iter()
        .next()
        .ok_or_else(|| format!("未找到提交 {}", clean_hash))?;

    // 1. 获取状态与重命名信息（-m --first-parent 确保合并提交也能展示相对主干的改动）
    let status_raw = run_git(
        &root,
        &[
            "diff-tree",
            "--no-commit-id",
            "--name-status",
            "-r",
            "--root",
            "-M",
            "--first-parent",
            clean_hash,
            "--",
        ],
    )?;
    // 2. 获取增删行数统计
    let numstat_raw = run_git(
        &root,
        &[
            "diff-tree",
            "--no-commit-id",
            "--numstat",
            "-r",
            "--root",
            "-M",
            "--first-parent",
            clean_hash,
            "--",
        ],
    )?;

    let mut stats_by_path: HashMap<String, (u32, u32)> = HashMap::new();
    for line in numstat_raw.lines() {
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() >= 3 {
            let add = cols[0].parse::<u32>().unwrap_or(0);
            let del = cols[1].parse::<u32>().unwrap_or(0);
            // 重命名时 numstat 路径可能呈 `old => new`，统一用末尾路径作为 key 兜底
            let key = cols[cols.len() - 1].to_string();
            stats_by_path.insert(key, (add, del));
        }
    }

    let mut files = Vec::new();
    let mut total_files: u32 = 0;
    for line in status_raw.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 2 {
            continue;
        }
        total_files = total_files.saturating_add(1);
        if files.len() >= safe_limit {
            continue;
        }
        let raw_status = cols[0].trim();
        let status_code = raw_status.chars().next().unwrap_or('M').to_string();
        let (path, orig_path) = if (status_code == "R" || status_code == "C") && cols.len() >= 3 {
            (cols[2].to_string(), Some(cols[1].to_string()))
        } else {
            (cols[1].to_string(), None)
        };
        let (additions, deletions) = stats_by_path.get(&path).copied().unwrap_or((0, 0));
        files.push(GitCommitFile {
            path,
            orig_path,
            status: status_code,
            additions,
            deletions,
        });
    }

    let files_truncated = (total_files as usize) > files.len();

    Ok(GitCommitDetail {
        commit,
        files,
        total_files,
        files_truncated,
    })
}

/// 查询某次提交中指定文件的 unified diff（图片与 SVG 自动附带新旧版本可视化对比载荷）
pub fn get_commit_file_diff(
    dir: &Path,
    hash: &str,
    rel_path: &str,
) -> Result<GitDiffResponse, String> {
    let root = resolve_repo_root(dir).ok_or_else(|| "当前目录不是有效的 Git 仓库".to_string())?;
    let clean_hash = hash.trim();
    if clean_hash.is_empty() || clean_hash.starts_with('-') {
        return Err("非法的提交哈希".to_string());
    }
    let raw = run_git(
        &root,
        &[
            "show",
            "--first-parent",
            "--format=",
            "-M",
            clean_hash,
            "--",
            rel_path,
        ],
    )?;
    let mut resp = analyze_diff(rel_path, raw);
    resp.image_diff =
        super::media::build_commit_image_diff(&root, clean_hash, rel_path, &resp.diff);
    Ok(resp)
}
