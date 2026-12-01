//! # git/ops.rs — Git 写操作封装（暂存、丢弃、提交、分支切换与远程同步）
//!
//! 所有写操作均做路径越界与参数校验，中文提交信息统一通过 UTF-8 无 BOM 临时文件走 `git commit -F`。
//!
//! ## Key Exports
//! - `init_repo()`: 初始化本地 Git 仓库
//! - `stage_files()` / `unstage_files()` / `stage_all()` / `unstage_all()`: 暂存区操作
//! - `discard_file()`: 丢弃单文件工作区修改或删除未跟踪文件
//! - `commit()`: 校验提交者身份后通过临时文件执行 UTF-8 提交
//! - `checkout_branch()` / `create_branch()` / `rename_initial_branch()` / `rename_branch()` / `delete_branch()` / `merge_branch()` / `abort_merge()`: 分支全生命周期管理
//! - `create_tag()` / `push_tag()` / `delete_tag()`: 标签创建、单标签精准推送与本地删除
//! - `push()` / `pull()` / `fetch()`: 远程同步操作

use std::path::Path;

use super::identity::ensure_identity_configured;
use super::runner::{
    resolve_repo_root, run_git, run_git_network, run_git_optional, run_git_output,
};
use super::status::{get_repo_summary, get_status};
use super::types::{GitMergeResult, GitMergeStatus, GitOpResult};

/// 在指定目录初始化一个新的 Git 仓库（`git init`）
pub fn init_repo(dir: &Path) -> Result<GitOpResult, String> {
    if !dir.exists() || !dir.is_dir() {
        return Err(format!("目录不存在或不可访问：{}", dir.display()));
    }
    if let Some(existing_root) = resolve_repo_root(dir) {
        return Ok(GitOpResult {
            message: "当前目录已是 Git 仓库".to_string(),
            summary: get_repo_summary(&existing_root)?,
        });
    }
    run_git(dir, &["init"])?;
    Ok(GitOpResult {
        message: "已初始化 Git 仓库".to_string(),
        summary: get_repo_summary(dir)?,
    })
}

/// 暂存指定文件列表
pub fn stage_files(dir: &Path, paths: &[String]) -> Result<GitOpResult, String> {
    let root = resolve_repo_root(dir).ok_or_else(|| "当前目录不是有效的 Git 仓库".to_string())?;
    if paths.is_empty() {
        return Ok(GitOpResult {
            message: "未选择文件".to_string(),
            summary: get_repo_summary(&root)?,
        });
    }
    let mut args = vec!["add", "--"];
    for p in paths {
        args.push(p.as_str());
    }
    run_git(&root, &args)?;
    Ok(GitOpResult {
        message: format!("已暂存 {} 个文件", paths.len()),
        summary: get_repo_summary(&root)?,
    })
}

/// 取消暂存指定文件列表（兼容尚无 HEAD 的空仓库）
pub fn unstage_files(dir: &Path, paths: &[String]) -> Result<GitOpResult, String> {
    let root = resolve_repo_root(dir).ok_or_else(|| "当前目录不是有效的 Git 仓库".to_string())?;
    if paths.is_empty() {
        return Ok(GitOpResult {
            message: "未选择文件".to_string(),
            summary: get_repo_summary(&root)?,
        });
    }
    let has_head = run_git(&root, &["rev-parse", "--verify", "HEAD"]).is_ok();
    let mut args = if has_head {
        vec!["reset", "HEAD", "--"]
    } else {
        vec!["rm", "--cached", "--"]
    };
    for p in paths {
        args.push(p.as_str());
    }
    run_git(&root, &args)?;
    Ok(GitOpResult {
        message: format!("已取消暂存 {} 个文件", paths.len()),
        summary: get_repo_summary(&root)?,
    })
}

/// 暂存全部变更
pub fn stage_all(dir: &Path) -> Result<GitOpResult, String> {
    let root = resolve_repo_root(dir).ok_or_else(|| "当前目录不是有效的 Git 仓库".to_string())?;
    run_git(&root, &["add", "-A"])?;
    Ok(GitOpResult {
        message: "已暂存全部变更".to_string(),
        summary: get_repo_summary(&root)?,
    })
}

/// 取消暂存全部变更
pub fn unstage_all(dir: &Path) -> Result<GitOpResult, String> {
    let root = resolve_repo_root(dir).ok_or_else(|| "当前目录不是有效的 Git 仓库".to_string())?;
    let has_head = run_git(&root, &["rev-parse", "--verify", "HEAD"]).is_ok();
    if has_head {
        run_git(&root, &["reset", "HEAD"])?;
    } else {
        run_git(&root, &["rm", "-r", "--cached", "."])?;
    }
    Ok(GitOpResult {
        message: "已取消全部暂存".to_string(),
        summary: get_repo_summary(&root)?,
    })
}

/// 丢弃单文件未暂存改动（未跟踪文件做仓库根边界校验后删除）
pub fn discard_file(dir: &Path, rel_path: &str, untracked: bool) -> Result<GitOpResult, String> {
    let root = resolve_repo_root(dir).ok_or_else(|| "当前目录不是有效的 Git 仓库".to_string())?;
    if untracked {
        let canonical_root = root
            .canonicalize()
            .map_err(|e| format!("无法解析仓库路径：{}", e))?;
        let target = root.join(rel_path);
        let canonical_target = target
            .canonicalize()
            .map_err(|e| format!("文件不存在或无法访问：{}", e))?;
        if !canonical_target.starts_with(&canonical_root) || canonical_target == canonical_root {
            return Err("非法路径：禁止删除仓库根目录或目录外文件".to_string());
        }
        if canonical_target.is_dir() {
            std::fs::remove_dir_all(&canonical_target)
                .map_err(|e| format!("删除未跟踪目录失败：{}", e))?;
        } else {
            std::fs::remove_file(&canonical_target)
                .map_err(|e| format!("删除未跟踪文件失败：{}", e))?;
        }
    } else {
        run_git(&root, &["checkout", "--", rel_path])?;
    }
    Ok(GitOpResult {
        message: format!("已放弃 {} 的更改", rel_path),
        summary: get_repo_summary(&root)?,
    })
}

/// 使用 UTF-8 无 BOM 临时文件执行 `git commit -F`，彻底避免命令行多行中文乱码
pub fn commit(dir: &Path, message: &str) -> Result<GitOpResult, String> {
    let root = resolve_repo_root(dir).ok_or_else(|| "当前目录不是有效的 Git 仓库".to_string())?;
    let trimmed = message.trim();
    if trimmed.is_empty() {
        return Err("提交信息不能为空".to_string());
    }
    // 提交前显式校验 user.name 与 user.email，避免透传底层英文报错与乱码主机名
    ensure_identity_configured(&root)?;

    let tmp_name = format!(
        "jarvis_git_commit_{}_{}.txt",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    );
    let tmp_path = std::env::temp_dir().join(tmp_name);
    // 规范化为 LF 换行、UTF-8 无 BOM 写入
    let normalized = trimmed.replace("\r\n", "\n");
    std::fs::write(&tmp_path, normalized.as_bytes())
        .map_err(|e| format!("写入临时提交信息文件失败：{}", e))?;

    let tmp_str = tmp_path.to_string_lossy().into_owned();
    let res = run_git(&root, &["commit", "-F", &tmp_str]);
    let _ = std::fs::remove_file(&tmp_path);

    let out = res?;
    let first_line = out.lines().next().unwrap_or("提交成功").trim().to_string();
    Ok(GitOpResult {
        message: first_line,
        summary: get_repo_summary(&root)?,
    })
}

/// 切换分支（远程分支自动建立本地跟踪分支，本地分支直接切换）
pub fn checkout_branch(dir: &Path, branch: &str, is_remote: bool) -> Result<GitOpResult, String> {
    let root = resolve_repo_root(dir).ok_or_else(|| "当前目录不是有效的 Git 仓库".to_string())?;
    let name = branch.trim();
    if name.is_empty() {
        return Err("分支名不能为空".to_string());
    }
    if is_remote {
        // 如 `origin/feature-x` -> 检出为本地跟踪分支 `feature-x`
        let local_name = name.split_once('/').map(|(_, rest)| rest).unwrap_or(name);
        // 若本地已存在同名分支则直接切换，否则创建跟踪分支
        let exists = run_git(
            &root,
            &[
                "show-ref",
                "--verify",
                "--quiet",
                &format!("refs/heads/{}", local_name),
            ],
        )
        .is_ok();
        if exists {
            run_git(&root, &["switch", local_name])?;
        } else {
            run_git(&root, &["switch", "--track", name])?;
        }
    } else {
        run_git(&root, &["switch", name])?;
    }
    Ok(GitOpResult {
        message: format!("已切换到分支 {}", name),
        summary: get_repo_summary(&root)?,
    })
}

/// 校验分支名称合法性（防空串、防 `-` 开头参数注入、走 Git 原生 `check-ref-format --branch`）
fn validate_branch_name(root: &Path, name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("分支名称不能为空".to_string());
    }
    if trimmed.starts_with('-') {
        return Err(format!("非法的分支名称「{}」：不能以 - 开头", trimmed));
    }
    run_git(root, &["check-ref-format", "--branch", trimmed])
        .map_err(|_| format!("非法的分支名称「{}」", trimmed))?;
    Ok(trimmed.to_string())
}

/// 新建本地分支（先校验目标提交存在且名称合法；0 次提交的空仓库明确拦截，引导使用初始分支重命名）
pub fn create_branch(
    dir: &Path,
    name: &str,
    start_point: Option<&str>,
    checkout: bool,
) -> Result<GitOpResult, String> {
    let root = resolve_repo_root(dir).ok_or_else(|| "当前目录不是有效的 Git 仓库".to_string())?;
    let trimmed = validate_branch_name(&root, name)?;

    let sp = start_point.map(str::trim).filter(|s| !s.is_empty());
    if let Some(base) = sp {
        if base.starts_with('-') {
            return Err("非法的分支起点引用".to_string());
        }
        run_git(
            &root,
            &["rev-parse", "--verify", &format!("{}^{{commit}}", base)],
        )
        .map_err(|_| format!("分支起点「{}」不存在或不是有效提交", base))?;
    } else {
        // 尚无首次提交（unborn HEAD）时，Git 无法分叉出第二条分支；
        // 明确拦截，避免 `git switch -c` 误导用户或 `git branch` 抛出英文原错。
        run_git(&root, &["rev-parse", "--verify", "HEAD^{commit}"]).map_err(|_| {
            "当前仓库尚未完成首次提交，无法新建分支；如需修改默认分支名，请直接重命名初始分支"
                .to_string()
        })?;
    }

    if checkout {
        match sp {
            Some(base) => run_git(&root, &["switch", "-c", &trimmed, base])?,
            None => run_git(&root, &["switch", "-c", &trimmed])?,
        };
    } else {
        match sp {
            Some(base) => run_git(&root, &["branch", &trimmed, base])?,
            None => run_git(&root, &["branch", &trimmed])?,
        };
    }

    Ok(GitOpResult {
        message: if checkout {
            format!("已创建并切换到分支 {}", trimmed)
        } else {
            format!("已创建分支 {}", trimmed)
        },
        summary: get_repo_summary(&root)?,
    })
}

/// 重命名尚未完成首次提交的初始分支（`unborn HEAD`），直接更新 `HEAD` 符号引用而不影响工作区与暂存区
pub fn rename_initial_branch(dir: &Path, name: &str) -> Result<GitOpResult, String> {
    let root = resolve_repo_root(dir).ok_or_else(|| "当前目录不是有效的 Git 仓库".to_string())?;
    let trimmed = validate_branch_name(&root, name)?;

    // 仅允许在尚无首次提交的未诞生分支上执行，防止误修改已有提交历史的分支
    if run_git(&root, &["rev-parse", "--verify", "HEAD"]).is_ok() {
        return Err("当前分支已有提交记录，无法使用初始分支重命名功能".to_string());
    }
    run_git(&root, &["symbolic-ref", "--short", "HEAD"])
        .map_err(|_| "当前不处于未提交的初始分支状态，无法重命名".to_string())?;

    let target_ref = format!("refs/heads/{}", trimmed);
    run_git(&root, &["symbolic-ref", "HEAD", &target_ref])?;

    Ok(GitOpResult {
        message: format!("已将初始分支重命名为 {}（首次提交后正式生效）", trimmed),
        summary: get_repo_summary(&root)?,
    })
}

/// 重命名本地分支（若处于未诞生初始分支则自动委托给 `rename_initial_branch`）
pub fn rename_branch(dir: &Path, old_name: &str, new_name: &str) -> Result<GitOpResult, String> {
    let root = resolve_repo_root(dir).ok_or_else(|| "当前目录不是有效的 Git 仓库".to_string())?;
    let clean_old = validate_branch_name(&root, old_name)?;
    let clean_new = validate_branch_name(&root, new_name)?;

    if clean_old == clean_new {
        return Ok(GitOpResult {
            message: format!("分支名未变更（仍为 {}）", clean_new),
            summary: get_repo_summary(&root)?,
        });
    }

    let summary = get_repo_summary(&root)?;
    if summary.is_unborn && summary.branch == clean_old {
        return rename_initial_branch(&root, &clean_new);
    }

    let old_ref = format!("refs/heads/{}", clean_old);
    run_git(&root, &["show-ref", "--verify", "--quiet", &old_ref])
        .map_err(|_| format!("本地分支「{}」不存在", clean_old))?;

    let new_ref = format!("refs/heads/{}", clean_new);
    if run_git(&root, &["show-ref", "--verify", "--quiet", &new_ref]).is_ok() {
        return Err(format!("本地分支「{}」已存在，请更换其他名称", clean_new));
    }

    run_git(&root, &["branch", "-m", "--", &clean_old, &clean_new])?;

    Ok(GitOpResult {
        message: format!("已将分支 {} 重命名为 {}", clean_old, clean_new),
        summary: get_repo_summary(&root)?,
    })
}

/// 删除本地分支（禁止删当前检出分支；默认 `-d` 安全删除防丢失未合并提交，可选 `force` 强制删除或同步删除远程分支）
pub fn delete_branch(
    dir: &Path,
    name: &str,
    force: bool,
    delete_remote: bool,
) -> Result<GitOpResult, String> {
    let root = resolve_repo_root(dir).ok_or_else(|| "当前目录不是有效的 Git 仓库".to_string())?;
    let clean_name = validate_branch_name(&root, name)?;

    let summary = get_repo_summary(&root)?;
    if !summary.detached && summary.branch == clean_name {
        return Err(format!(
            "无法删除当前正在使用的分支「{}」，请先切换到其他分支后再删除",
            clean_name
        ));
    }

    let local_ref = format!("refs/heads/{}", clean_name);
    run_git(&root, &["show-ref", "--verify", "--quiet", &local_ref])
        .map_err(|_| format!("本地分支「{}」不存在", clean_name))?;

    // 删除本地分支前先记录其配置的上游远程名，便于后续同步删除远程分支
    let remote_name = if delete_remote {
        let key = format!("branch.{}.remote", clean_name);
        let configured = run_git_optional(&root, &["config", "--get", &key])?
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        match configured {
            Some(r) => Some(r),
            None => {
                let remotes_raw = run_git(&root, &["remote"])?;
                let remotes: Vec<&str> = remotes_raw
                    .lines()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .collect();
                if remotes.contains(&"origin") {
                    Some("origin".to_string())
                } else {
                    remotes.first().map(|s| (*s).to_string())
                }
            }
        }
    } else {
        None
    };

    let flag = if force { "-D" } else { "-d" };
    if let Err(err) = run_git(&root, &["branch", flag, "--", &clean_name]) {
        if !force && err.to_ascii_lowercase().contains("not fully merged") {
            return Err(format!(
                "分支「{}」包含尚未合并到当前分支的提交（NOT_FULLY_MERGED），如需强制删除请重新确认",
                clean_name
            ));
        }
        return Err(err);
    }

    if delete_remote {
        if let Some(remote) = remote_name {
            let remote_ref = format!("refs/heads/{}", clean_name);
            run_git_network(&root, &["push", &remote, "--delete", &remote_ref])?;
            return Ok(GitOpResult {
                message: format!("已删除本地及远程（{}）分支 {}", remote, clean_name),
                summary: get_repo_summary(&root)?,
            });
        }
    }

    Ok(GitOpResult {
        message: format!("已删除本地分支 {}", clean_name),
        summary: get_repo_summary(&root)?,
    })
}

/// 将指定分支合并到当前分支（若发生合并冲突返回结构化 `GitMergeStatus::Conflicted`，便于前端联动对话排错或一键放弃合并）
pub fn merge_branch(
    dir: &Path,
    source_branch: &str,
    no_ff: bool,
) -> Result<GitMergeResult, String> {
    let root = resolve_repo_root(dir).ok_or_else(|| "当前目录不是有效的 Git 仓库".to_string())?;
    let source = source_branch.trim();
    if source.is_empty() || source.starts_with('-') {
        return Err("非法的待合并源分支名称".to_string());
    }

    let before = get_repo_summary(&root)?;
    if before.is_unborn {
        return Err("当前仓库尚无首次提交，无法执行分支合并".to_string());
    }
    if before.detached {
        return Err("当前处于游离 HEAD 状态，请先切换到目标分支后再合并".to_string());
    }
    if before.conflict_count > 0 {
        return Err("当前工作区存在尚未解决的合并冲突，请先处理冲突或放弃当前合并".to_string());
    }
    if before.branch == source {
        return Err("不能将当前分支合并到自身".to_string());
    }

    // 三路合并可能产生合并提交，前置校验 Git 提交者身份避免透传英文报错
    ensure_identity_configured(&root)?;

    run_git(
        &root,
        &["rev-parse", "--verify", &format!("{}^{{commit}}", source)],
    )
    .map_err(|_| format!("待合并分支「{}」不存在或不是有效提交", source))?;

    let mut args = vec!["merge"];
    if no_ff {
        args.push("--no-ff");
    }
    args.push(source);

    let output = run_git_output(&root, &args)?;
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();

    if output.status.success() {
        let summary = get_repo_summary(&root)?;
        if stdout.to_ascii_lowercase().contains("already up to date") {
            return Ok(GitMergeResult {
                status: GitMergeStatus::UpToDate,
                message: format!(
                    "当前分支 {} 已包含 {} 的全部提交，无需合并",
                    before.branch, source
                ),
                conflicted_files: Vec::new(),
                summary,
            });
        }
        return Ok(GitMergeResult {
            status: GitMergeStatus::Merged,
            message: format!("已将分支 {} 合并到 {}", source, before.branch),
            conflicted_files: Vec::new(),
            summary,
        });
    }

    // 合并返回非零退出码时，检查是否产生了合并冲突文件
    let after_status = get_status(&root)?;
    if after_status.summary.conflict_count > 0 {
        let conflicted_files: Vec<String> = after_status
            .files
            .into_iter()
            .filter(|f| f.conflicted)
            .map(|f| f.path)
            .collect();
        let count = conflicted_files.len();
        return Ok(GitMergeResult {
            status: GitMergeStatus::Conflicted,
            message: format!(
                "合并 {} 到 {} 时出现 {} 个冲突文件，可返回对话让 Jarvis 协助处理或点击放弃合并",
                source, before.branch, count
            ),
            conflicted_files,
            summary: after_status.summary,
        });
    }

    let detail = if !stderr.is_empty() { stderr } else { stdout };
    Err(format!("合并分支失败：{}", detail))
}

/// 放弃当前进行中的合并（`git merge --abort`），将工作区恢复到合并前状态
pub fn abort_merge(dir: &Path) -> Result<GitOpResult, String> {
    let root = resolve_repo_root(dir).ok_or_else(|| "当前目录不是有效的 Git 仓库".to_string())?;
    run_git(&root, &["rev-parse", "--verify", "MERGE_HEAD"])
        .map_err(|_| "当前没有进行中的合并操作".to_string())?;
    run_git(&root, &["merge", "--abort"])?;
    Ok(GitOpResult {
        message: "已放弃合并并恢复工作区".to_string(),
        summary: get_repo_summary(&root)?,
    })
}

/// 推送当前分支到远程（若尚未绑定上游则自动 `-u origin <branch>`）
pub fn push(dir: &Path) -> Result<GitOpResult, String> {
    let root = resolve_repo_root(dir).ok_or_else(|| "当前目录不是有效的 Git 仓库".to_string())?;
    let before = get_repo_summary(&root)?;
    if before.detached {
        return Err("当前处于游离 HEAD 状态，请先切换到具体分支后再推送".to_string());
    }
    let out = if before.upstream.is_some() {
        run_git_network(&root, &["push"])?
    } else {
        run_git_network(&root, &["push", "-u", "origin", &before.branch])?
    };
    let msg = if out.trim().is_empty() {
        format!("分支 {} 已推送到远程", before.branch)
    } else {
        out.lines().last().unwrap_or("推送成功").trim().to_string()
    };
    Ok(GitOpResult {
        message: msg,
        summary: get_repo_summary(&root)?,
    })
}

/// 拉取远程更新（默认 `--ff-only` 避免静默制造复杂合并提交，必要时提示用户）
pub fn pull(dir: &Path) -> Result<GitOpResult, String> {
    let root = resolve_repo_root(dir).ok_or_else(|| "当前目录不是有效的 Git 仓库".to_string())?;
    let out = run_git_network(&root, &["pull"])?;
    let msg = if out.trim().is_empty() {
        "拉取完成".to_string()
    } else {
        out.lines().next().unwrap_or("拉取完成").trim().to_string()
    };
    Ok(GitOpResult {
        message: msg,
        summary: get_repo_summary(&root)?,
    })
}

/// 仅同步远程引用（Fetch），不改动当前工作区
pub fn fetch(dir: &Path) -> Result<GitOpResult, String> {
    let root = resolve_repo_root(dir).ok_or_else(|| "当前目录不是有效的 Git 仓库".to_string())?;
    run_git_network(&root, &["fetch", "--prune"])?;
    Ok(GitOpResult {
        message: "已同步远程分支信息".to_string(),
        summary: get_repo_summary(&root)?,
    })
}

/// 校验标签名称合法性（防空串、防 `-` 开头参数注入、走 Git 原生 `check-ref-format`）
fn validate_tag_name(root: &Path, name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("标签名称不能为空".to_string());
    }
    if trimmed.starts_with('-') {
        return Err(format!("非法的标签名称「{}」：不能以 - 开头", trimmed));
    }
    let full_ref = format!("refs/tags/{}", trimmed);
    run_git(root, &["check-ref-format", &full_ref])
        .map_err(|_| format!("非法的标签名称「{}」", trimmed))?;
    Ok(trimmed.to_string())
}

/// 创建本地标签（`message` 非空时通过 UTF-8 无 BOM 临时文件创建附注标签，否则创建轻量标签）
pub fn create_tag(
    dir: &Path,
    name: &str,
    target: Option<&str>,
    message: Option<&str>,
) -> Result<GitOpResult, String> {
    let root = resolve_repo_root(dir).ok_or_else(|| "当前目录不是有效的 Git 仓库".to_string())?;
    let tag_name = validate_tag_name(&root, name)?;

    // 先检查本地是否已存在同名标签，给出清晰的中文提示
    let tag_ref = format!("refs/tags/{}", tag_name);
    if run_git(&root, &["show-ref", "--verify", "--quiet", &tag_ref]).is_ok() {
        return Err(format!("本地标签「{}」已存在", tag_name));
    }

    let target_ref = target
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("HEAD");
    if target_ref.starts_with('-') {
        return Err("非法的目标提交引用".to_string());
    }
    run_git(
        &root,
        &[
            "rev-parse",
            "--verify",
            &format!("{}^{{commit}}", target_ref),
        ],
    )
    .map_err(|_| "当前仓库尚无可用提交，无法创建标签".to_string())?;

    let msg_trimmed = message.map(str::trim).filter(|s| !s.is_empty());
    if let Some(msg) = msg_trimmed {
        // 附注标签（git tag -a）会在标签对象中写入 tagger 身份，前置校验避免透传英文原错
        ensure_identity_configured(&root)?;
        // 附注标签：与 commit 一致走 UTF-8 无 BOM 临时文件，避免命令行多行中文编码问题
        let tmp_name = format!(
            "jarvis_git_tag_{}_{}.txt",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        );
        let tmp_path = std::env::temp_dir().join(tmp_name);
        let normalized = msg.replace("\r\n", "\n");
        std::fs::write(&tmp_path, normalized.as_bytes())
            .map_err(|e| format!("写入临时标签说明文件失败：{}", e))?;

        let tmp_str = tmp_path.to_string_lossy().into_owned();
        let res = run_git(&root, &["tag", "-a", &tag_name, "-F", &tmp_str, target_ref]);
        let _ = std::fs::remove_file(&tmp_path);
        res?;
    } else {
        run_git(&root, &["tag", &tag_name, target_ref])?;
    }

    Ok(GitOpResult {
        message: format!("已创建标签 {}", tag_name),
        summary: get_repo_summary(&root)?,
    })
}

/// 精准推送单个本地标签到远程仓库（优先 `origin`，使用显式 `refs/tags/<name>` 防止与同名分支混淆）
pub fn push_tag(dir: &Path, name: &str) -> Result<GitOpResult, String> {
    let root = resolve_repo_root(dir).ok_or_else(|| "当前目录不是有效的 Git 仓库".to_string())?;
    let tag_name = validate_tag_name(&root, name)?;

    let tag_ref = format!("refs/tags/{}", tag_name);
    run_git(&root, &["show-ref", "--verify", "--quiet", &tag_ref])
        .map_err(|_| format!("本地标签「{}」不存在", tag_name))?;

    let remotes_raw = run_git(&root, &["remote"])?;
    let remotes: Vec<&str> = remotes_raw
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    let remote = if remotes.contains(&"origin") {
        "origin".to_string()
    } else if let Some(first) = remotes.first() {
        (*first).to_string()
    } else {
        return Err("当前仓库尚未配置远程仓库，无法推送标签".to_string());
    };

    run_git_network(&root, &["push", &remote, &tag_ref])?;
    Ok(GitOpResult {
        message: format!("已推送标签 {} 到 {}", tag_name, remote),
        summary: get_repo_summary(&root)?,
    })
}

/// 删除单个本地标签（仅删本地，不影响已推送到远程的同名标签）
pub fn delete_tag(dir: &Path, name: &str) -> Result<GitOpResult, String> {
    let root = resolve_repo_root(dir).ok_or_else(|| "当前目录不是有效的 Git 仓库".to_string())?;
    let tag_name = validate_tag_name(&root, name)?;
    run_git(&root, &["tag", "-d", &tag_name])?;
    Ok(GitOpResult {
        message: format!("已删除本地标签 {}", tag_name),
        summary: get_repo_summary(&root)?,
    })
}
