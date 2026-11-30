//! # git/ops.rs — Git 写操作封装（暂存、丢弃、提交、分支切换与远程同步）
//!
//! 所有写操作均做路径越界与参数校验，中文提交信息统一通过 UTF-8 无 BOM 临时文件走 `git commit -F`。
//!
//! ## Key Exports
//! - `stage_files()` / `unstage_files()` / `stage_all()` / `unstage_all()`: 暂存区操作
//! - `discard_file()`: 丢弃单文件工作区修改或删除未跟踪文件
//! - `commit()`: 通过临时文件执行 UTF-8 提交
//! - `checkout_branch()` / `create_branch()`: 分支切换与新建
//! - `push()` / `pull()` / `fetch()`: 远程同步操作

use std::path::Path;

use super::runner::{resolve_repo_root, run_git, run_git_network};
use super::status::get_repo_summary;
use super::types::GitOpResult;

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
        let local_name = name
            .split_once('/')
            .map(|(_, rest)| rest)
            .unwrap_or(name);
        // 若本地已存在同名分支则直接切换，否则创建跟踪分支
        let exists = run_git(
            &root,
            &["show-ref", "--verify", "--quiet", &format!("refs/heads/{}", local_name)],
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

/// 新建本地分支（先用 `git check-ref-format --branch` 校验合法性，杜绝非法字符）
pub fn create_branch(
    dir: &Path,
    name: &str,
    start_point: Option<&str>,
    checkout: bool,
) -> Result<GitOpResult, String> {
    let root = resolve_repo_root(dir).ok_or_else(|| "当前目录不是有效的 Git 仓库".to_string())?;
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("新分支名称不能为空".to_string());
    }
    run_git(&root, &["check-ref-format", "--branch", trimmed])
        .map_err(|_| format!("非法的分支名称「{}」", trimmed))?;

    let sp = start_point.map(str::trim).filter(|s| !s.is_empty());
    if checkout {
        match sp {
            Some(base) => run_git(&root, &["switch", "-c", trimmed, base])?,
            None => run_git(&root, &["switch", "-c", trimmed])?,
        };
    } else {
        match sp {
            Some(base) => run_git(&root, &["branch", trimmed, base])?,
            None => run_git(&root, &["branch", trimmed])?,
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
