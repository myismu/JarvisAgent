//! # git/identity.rs — Git 提交者身份（user.name / user.email）读取与配置
//!
//! 统一封装当前仓库生效身份的探测、作用域（全局 / 当前仓库）持久化以及提交前强校验，
//! 避免未配置身份时直接透传底层英文报错与 Windows 中文主机名乱码。
//!
//! ## Key Exports
//! - `get_identity()`: 读取当前仓库生效的 `user.name`、`user.email` 及其配置来源作用域
//! - `set_identity()`: 校验并写入全局（`--global`）或当前仓库（`--local`）提交者身份
//! - `ensure_identity_configured()`: 提交或创建附注标签前的身份完整性前置校验
//!
//! ## Dependencies
//! - Internal: `super::runner`, `super::types`

use std::path::Path;

use super::runner::{resolve_repo_root, run_git, run_git_optional};
use super::types::{GitIdentity, GitIdentityScope};

/// 读取单个 Git 配置项及其生效作用域（执行 `git config --show-scope --get <key>`）。
/// 返回 `(值, 来源作用域)`；若尚未配置则返回 `(空串, None)`。
fn read_config_with_scope(root: &Path, key: &str) -> Result<(String, Option<String>), String> {
    let Some(raw) = run_git_optional(root, &["config", "--show-scope", "--get", key])? else {
        return Ok((String::new(), None));
    };
    let line = raw.trim_end_matches(['\r', '\n']);
    if line.is_empty() {
        return Ok((String::new(), None));
    }
    // `git config --show-scope --get` 输出格式为 `<scope>\t<value>`（例如 `global\tmufeng`）
    if let Some((scope, val)) = line.split_once('\t') {
        let value = val.trim().to_string();
        let scope_opt = if value.is_empty() {
            None
        } else {
            Some(scope.trim().to_string())
        };
        Ok((value, scope_opt))
    } else {
        Ok((line.trim().to_string(), None))
    }
}

/// 在已确认的仓库根目录读取当前生效的提交者身份快照（供模块内部复用）
pub(super) fn read_identity_at_root(root: &Path) -> Result<GitIdentity, String> {
    let (name, name_scope) = read_config_with_scope(root, "user.name")?;
    let (email, email_scope) = read_config_with_scope(root, "user.email")?;
    let configured = !name.is_empty() && !email.is_empty();
    Ok(GitIdentity {
        name,
        email,
        name_scope,
        email_scope,
        configured,
    })
}

/// 查询指定工作目录所属 Git 仓库当前生效的提交者身份（姓名、邮箱与作用域）
pub fn get_identity(dir: &Path) -> Result<GitIdentity, String> {
    let root = resolve_repo_root(dir).ok_or_else(|| "当前目录不是有效的 Git 仓库".to_string())?;
    read_identity_at_root(&root)
}

/// 校验身份字段合法性（非空且不含换行/控制字符，防止写入异常配置值）
fn validate_identity_field(label: &str, raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(format!("{}不能为空", label));
    }
    if trimmed.chars().any(|c| c.is_control()) {
        return Err(format!("{}包含非法控制字符", label));
    }
    Ok(trimmed.to_string())
}

/// 保存 Git 提交者身份到全局配置（`--global`）或当前仓库配置（`--local`）。
/// 当写入全局配置时，即使当前未打开任何 Git 仓库（`dir` 为空或非仓库目录）也可直接生效。
pub fn set_identity(
    dir: &Path,
    name: &str,
    email: &str,
    scope: GitIdentityScope,
) -> Result<GitIdentity, String> {
    let clean_name = validate_identity_field("提交者姓名", name)?;
    let clean_email = validate_identity_field("提交者邮箱", email)?;

    match scope {
        GitIdentityScope::Local => {
            let root = resolve_repo_root(dir)
                .ok_or_else(|| "当前目录不是有效的 Git 仓库，无法写入仓库级身份".to_string())?;
            run_git(&root, &["config", "--local", "user.name", &clean_name])?;
            run_git(&root, &["config", "--local", "user.email", &clean_email])?;
            read_identity_at_root(&root)
        }
        GitIdentityScope::Global => {
            let repo_root = resolve_repo_root(dir);
            let exec_dir = repo_root
                .as_deref()
                .filter(|p| p.exists() && p.is_dir())
                .map(Path::to_path_buf)
                .unwrap_or_else(std::env::temp_dir);
            run_git(&exec_dir, &["config", "--global", "user.name", &clean_name])?;
            run_git(
                &exec_dir,
                &["config", "--global", "user.email", &clean_email],
            )?;
            if let Some(root) = repo_root {
                read_identity_at_root(&root)
            } else {
                Ok(GitIdentity {
                    name: clean_name,
                    email: clean_email,
                    name_scope: Some("global".to_string()),
                    email_scope: Some("global".to_string()),
                    configured: true,
                })
            }
        }
    }
}

/// 提交或创建附注标签前的身份前置校验（缺失时返回明确中文提示，映射至 `ErrorCode::ConfigError`）
pub(super) fn ensure_identity_configured(root: &Path) -> Result<(), String> {
    let identity = read_identity_at_root(root)?;
    if !identity.configured {
        return Err(
            "尚未配置 Git 提交者身份（user.name / user.email），请先完成身份配置后再继续"
                .to_string(),
        );
    }
    Ok(())
}
