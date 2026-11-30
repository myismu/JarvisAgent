//! # walk.rs — 基于 `.gitignore` 的统一项目目录遍历引擎
//!
//! 封装 `ignore::WalkBuilder`（`ripgrep` 同源目录遍历库），为 `SearchRepo`、`SymbolSearch`、
//! `FindFiles` 三个搜索工具提供唯一共享的文件遍历入口，取代各模块分散的手写 `read_dir` 递归与黑名单。
//!
//! ## Key Exports
//! - `FALLBACK_SKIP_DIRS`: 无 `.gitignore` 的非 Git 裸目录兜底跳过目录表
//! - `ProjectWalkOptions`: 统一遍历配置（自定义忽略目录、隐藏文件策略、源码优先排序）
//! - `build_project_walker()`: 构造 `.gitignore` 感知的流式目录遍历迭代器
//! - `is_fallback_skipped_dir()`: 判断目录名是否命中通用兜底黑名单
//!
//! ## Dependencies
//! - Internal: `super::common::search_path_rank`
//! - External: `ignore`
//!
//! ## Constraints
//! - 默认开启 `.gitignore` / `.ignore` / `.git/info/exclude` 层级解析，且 `require_git(false)` 兼容无 `.git` 目录的项目
//! - 显式指定被父级 `.gitignore` 忽略的子目录（如 `dir: "doc"`）时自动穿透父级忽略，不误伤点名搜索
//! - 遍历器流式产出条目，配合调用方早停（limit / 字节上限）避免全仓预收集

use std::collections::HashSet;
use std::path::Path;

use ignore::gitignore::GitignoreBuilder;
use ignore::{Walk, WalkBuilder};

use super::common::search_path_rank;

/// 无 `.gitignore`（或非 Git 裸目录）时的最小通用兜底跳过目录表。
///
/// 合并了原本分散在 `file_tools/common.rs` 与 `search_tools/mod.rs` 的系统目录、包管理缓存与构建产物目录，
/// 通过 `WalkBuilder::filter_entry` 在进入目录前直接剪枝，避免 `read_dir` 深入巨型目录树。
pub const FALLBACK_SKIP_DIRS: &[&str] = &[
    // 版本控制与常见构建 / 依赖产物
    ".git",
    ".hg",
    ".svn",
    "node_modules",
    "target",
    "dist",
    "build",
    "out",
    "venv",
    ".venv",
    "__pycache__",
    "site-packages",
    ".next",
    ".nuxt",
    ".svelte-kit",
    ".cache",
    ".turbo",
    "coverage",
    // Windows 系统与用户缓存目录（防止误扫用户主目录或系统盘）
    "AppData",
    "Application Data",
    "Local Settings",
    "Temp",
    "tmp",
    "ProgramData",
    "All Users",
    "Default",
    "Default User",
    "Windows",
    "System32",
    "SysWOW64",
    "WinSxS",
    "Microsoft",
    "MicrosoftEdgeBackups",
    "Recovery",
    "System Volume Information",
    "$Recycle.Bin",
    // 各语言包管理器缓存
    ".npm",
    ".cargo",
    ".rustup",
    ".nuget",
    ".gem",
    ".pip",
    ".ivy2",
    ".m2",
    ".gradle",
    ".yarn",
    ".pnpm-store",
    ".pnp",
    ".nvm",
    // IDE 与工具元数据目录
    ".vscode",
    ".idea",
    ".settings",
    ".metadata",
    ".dart_tool",
    ".pub-cache",
    ".stack-work",
    // macOS 系统目录
    "Library",
    "Caches",
];

/// 统一目录遍历选项（等价于 Java 里传给遍历工具方法的 Options 配置对象）。
#[derive(Debug, Clone, Copy)]
pub struct ProjectWalkOptions<'a> {
    /// 调用方额外传入的待忽略目录名（来自工具入参 `ignore_dirs`）
    pub ignore_dirs: &'a [String],
    /// 是否跳过 `.` 开头的隐藏文件与隐藏目录
    /// - `true`：`SymbolSearch` / `SearchRepo` 默认口径（跳过隐藏文件与隐藏目录）
    /// - `false`：`FindFiles` 允许按 glob 匹配 `.gitignore`、`.github/workflows/*.yml` 等隐藏配置文件
    ///   （但 `.git` / `.vscode` / `.idea` / `.venv` 等缓存目录仍由 `FALLBACK_SKIP_DIRS` 剪枝）
    pub skip_hidden: bool,
    /// 是否按 `search_path_rank` 排序（`src/` 优先、源码文件优先、字典序兜底）
    /// - `SearchRepo` 开启此项可确保在 32KB / limit 截断前优先命中核心源码
    /// - `FindFiles` 关闭此项保持原始遍历速度（结果后续按修改时间倒序）
    pub sort_code_first: bool,
}

impl<'a> ProjectWalkOptions<'a> {
    pub fn for_content_search(ignore_dirs: &'a [String]) -> Self {
        Self {
            ignore_dirs,
            skip_hidden: true,
            sort_code_first: true,
        }
    }

    pub fn for_symbol_search(ignore_dirs: &'a [String]) -> Self {
        Self {
            ignore_dirs,
            skip_hidden: true,
            sort_code_first: false,
        }
    }

    pub fn for_file_glob(ignore_dirs: &'a [String]) -> Self {
        Self {
            ignore_dirs,
            skip_hidden: false,
            sort_code_first: false,
        }
    }
}

/// 判断目录名是否命中通用兜底跳过表。
pub fn is_fallback_skipped_dir(name: &str) -> bool {
    FALLBACK_SKIP_DIRS.contains(&name)
}

/// 向上检查父级目录的 `.gitignore` / `.ignore` / `.git/info/exclude`，
/// 判断调用方显式传入的遍历起点 `root` 本身是否被父级规则忽略。
///
/// 典型场景：仓库根目录 `.gitignore` 写了 `/doc/` 或 `data/`：
/// - 搜仓库根目录 `.` 时：`root` 未被父级忽略 → 正常跳过 `doc/` 和 `data/`；
/// - 模型显式传 `dir: "doc"` 时：`root` 本身命中父级 `.gitignore` → 返回 `true`，
///   调用方随即关闭 `parents` 继承，使点名搜索能够正常穿透进入 `doc/`。
fn is_explicit_root_ignored_by_parents(root: &Path) -> bool {
    let is_dir = root.is_dir();
    let mut current = root.parent();
    // 最多向上追溯 16 层祖先目录，避免异常挂载路径无限回溯
    for _ in 0..16 {
        let Some(ancestor) = current else {
            break;
        };

        let mut builder = GitignoreBuilder::new(ancestor);
        let mut added_any = false;

        let gitignore = ancestor.join(".gitignore");
        if gitignore.is_file() {
            let _ = builder.add(&gitignore);
            added_any = true;
        }
        let dot_ignore = ancestor.join(".ignore");
        if dot_ignore.is_file() {
            let _ = builder.add(&dot_ignore);
            added_any = true;
        }
        let git_exclude = ancestor.join(".git").join("info").join("exclude");
        if git_exclude.is_file() {
            let _ = builder.add(&git_exclude);
            added_any = true;
        }

        if added_any {
            if let Ok(matcher) = builder.build() {
                let matched = matcher.matched_path_or_any_parents(root, is_dir);
                if matched.is_whitelist() {
                    return false;
                }
                if matched.is_ignore() {
                    return true;
                }
            }
        }

        // 到达当前 Git 仓库根目录后停止继续向上追溯
        if ancestor.join(".git").exists() {
            break;
        }
        current = ancestor.parent();
    }
    false
}

/// 构造基于 `ignore::WalkBuilder` 的统一项目文件遍历迭代器。
///
/// 规则生效层次：
/// 1. 项目自治：自动解析 `.gitignore`（根目录 + 嵌套子目录 + 向上追溯父级）、`.ignore`、`.git/info/exclude`；
/// 2. 显式穿透：若 `root` 本身被父级 `.gitignore` 忽略，自动关闭父级继承以放行点名目录；
/// 3. 兜底剪枝：在 `filter_entry` 阶段剪掉 `FALLBACK_SKIP_DIRS` 与调用方 `ignore_dirs`（depth == 0 恒不剪枝）。
pub fn build_project_walker(root: &Path, options: &ProjectWalkOptions<'_>) -> Walk {
    let penetrate_parent_ignore = is_explicit_root_ignored_by_parents(root);

    let mut builder = WalkBuilder::new(root);
    builder
        .hidden(options.skip_hidden)
        // 若显式目标目录本身被父级 .gitignore 忽略，关闭父级规则继承，但仍保留目标目录内部的 .gitignore
        .parents(!penetrate_parent_ignore)
        .ignore(true)
        .git_ignore(true)
        .git_exclude(true)
        // 不读取宿主全局 ~/.gitignore，防止不同用户机器环境导致搜索行为不可预测
        .git_global(false)
        // 即使项目尚未 git init（无 .git 目录），只要存在 .gitignore 文件仍正常生效
        .require_git(false);

    if options.sort_code_first {
        builder.sort_by_file_path(|a, b| search_path_rank(a).cmp(&search_path_rank(b)));
    }

    let extra_ignores: HashSet<String> = options.ignore_dirs.iter().cloned().collect();
    builder.filter_entry(move |entry| {
        // 遍历起点（depth == 0）绝不剪枝，确保显式指定 dir: "logs" / "target" 等也能进入
        if entry.depth() == 0 {
            return true;
        }
        let is_dir = entry.file_type().is_some_and(|ft| ft.is_dir());
        if !is_dir {
            return true;
        }
        let Some(name) = entry.file_name().to_str() else {
            return true;
        };
        if is_fallback_skipped_dir(name) || extra_ignores.contains(name) {
            return false;
        }
        true
    });

    builder.build()
}

/// 构造供 `generate_repo_map()`（项目结构树）使用的 `.gitignore` 感知遍历器。
///
/// 与 [`build_project_walker`] 共享同一套 `.gitignore` / `.ignore` / `.git/info/exclude`
/// 与 [`FALLBACK_SKIP_DIRS`] 剪枝口径，并按 `max_depth + 1` 限制最大遍历深度
/// （`Walk` 的 depth 0 为根目录本身，depth 1 对应目录树第 0 层）。
pub fn build_repo_map_walker(root: &Path, max_depth: usize) -> Walk {
    let penetrate_parent_ignore = is_explicit_root_ignored_by_parents(root);

    let mut builder = WalkBuilder::new(root);
    builder
        .hidden(true)
        .parents(!penetrate_parent_ignore)
        .ignore(true)
        .git_ignore(true)
        .git_exclude(true)
        .git_global(false)
        .require_git(false)
        .max_depth(Some(max_depth.saturating_add(1)));

    builder.filter_entry(|entry| {
        if entry.depth() == 0 {
            return true;
        }
        let is_dir = entry.file_type().is_some_and(|ft| ft.is_dir());
        if !is_dir {
            return true;
        }
        let Some(name) = entry.file_name().to_str() else {
            return true;
        };
        !is_fallback_skipped_dir(name)
    });

    builder.build()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    fn collect_rel_paths(root: &Path, options: &ProjectWalkOptions<'_>) -> Vec<String> {
        build_project_walker(root, options)
            .flatten()
            .filter(|entry| entry.depth() > 0 && entry.file_type().is_some_and(|ft| ft.is_file()))
            .map(|entry| {
                entry
                    .path()
                    .strip_prefix(root)
                    .unwrap_or(entry.path())
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .collect()
    }

    #[test]
    fn respects_root_and_nested_gitignore_without_git_dir() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();

        fs::write(root.join(".gitignore"), "data/\n*.log\n/doc/\n").unwrap();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("data/logs")).unwrap();
        fs::create_dir_all(root.join("doc")).unwrap();
        fs::create_dir_all(root.join("sub")).unwrap();

        fs::write(root.join("src/main.rs"), "fn main() {}").unwrap();
        fs::write(root.join("app.log"), "noise").unwrap();
        fs::write(root.join("data/logs/run.jsonl"), "noise").unwrap();
        fs::write(root.join("doc/design.md"), "doc content").unwrap();

        // 子目录嵌套 .gitignore：只忽略 sub 下的 *.generated.rs
        fs::write(root.join("sub/.gitignore"), "*.generated.rs\n").unwrap();
        fs::write(root.join("sub/keep.rs"), "pub fn keep() {}").unwrap();
        fs::write(root.join("sub/drop.generated.rs"), "pub fn drop() {}").unwrap();

        let opts = ProjectWalkOptions::for_content_search(&[]);
        let found = collect_rel_paths(root, &opts);

        assert!(found.contains(&"src/main.rs".to_string()));
        assert!(found.contains(&"sub/keep.rs".to_string()));
        assert!(!found.iter().any(|p| p.contains("app.log")));
        assert!(!found.iter().any(|p| p.contains("data/")));
        assert!(!found.iter().any(|p| p.contains("doc/")));
        assert!(!found.iter().any(|p| p.contains("drop.generated.rs")));
    }

    #[test]
    fn explicit_gitignored_subdir_penetrates_parent_gitignore() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();

        fs::write(root.join(".gitignore"), "/doc/\ndata/**\n").unwrap();
        fs::create_dir_all(root.join("doc/nested")).unwrap();
        fs::create_dir_all(root.join("data/cache")).unwrap();
        fs::write(root.join("doc/guide.md"), "# Guide").unwrap();
        fs::write(root.join("doc/nested/note.md"), "# Note").unwrap();
        fs::write(root.join("data/cache/item.txt"), "cached").unwrap();

        let opts = ProjectWalkOptions::for_content_search(&[]);

        // 搜根目录时 doc 与 data 均应被跳过
        let from_root = collect_rel_paths(root, &opts);
        assert!(from_root.is_empty());

        // 显式点名搜 doc/ 时应能穿透父级 .gitignore 找到内部文档
        let from_doc = collect_rel_paths(&root.join("doc"), &opts);
        assert!(from_doc.contains(&"guide.md".to_string()));
        assert!(from_doc.contains(&"nested/note.md".to_string()));

        // 显式点名搜 data/cache 时同样应穿透
        let from_cache = collect_rel_paths(&root.join("data/cache"), &opts);
        assert!(from_cache.contains(&"item.txt".to_string()));
    }

    #[test]
    fn fallback_skip_dirs_works_without_gitignore() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();

        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        fs::create_dir_all(root.join("venv/lib")).unwrap();
        fs::create_dir_all(root.join("custom_skip")).unwrap();

        fs::write(root.join("src/app.ts"), "export const x = 1;").unwrap();
        fs::write(
            root.join("node_modules/pkg/index.js"),
            "module.exports = {};",
        )
        .unwrap();
        fs::write(root.join("venv/lib/site.py"), "x = 1").unwrap();
        fs::write(root.join("custom_skip/ignored.ts"), "x = 1").unwrap();

        let extra = vec!["custom_skip".to_string()];
        let opts = ProjectWalkOptions::for_content_search(&extra);
        let found = collect_rel_paths(root, &opts);

        assert_eq!(found, vec!["src/app.ts".to_string()]);
    }

    #[test]
    fn does_not_skip_source_directory_named_lsp() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();

        fs::write(root.join(".gitignore"), "data/\n").unwrap();
        fs::create_dir_all(root.join("src/core/lsp")).unwrap();
        fs::create_dir_all(root.join("data/lsp/python/venv/Lib")).unwrap();
        fs::write(
            root.join("src/core/lsp/manager.rs"),
            "pub struct LspManager;",
        )
        .unwrap();
        fs::write(root.join("data/lsp/python/venv/Lib/site.py"), "x = 1").unwrap();

        let opts = ProjectWalkOptions::for_content_search(&[]);
        let found = collect_rel_paths(root, &opts);
        assert!(
            found.contains(&"src/core/lsp/manager.rs".to_string()),
            "源码目录 src/core/lsp/ 不得被兜底黑名单误剪枝"
        );
        assert!(
            !found.iter().any(|p| p.contains("venv/")),
            "受管 LSP 虚拟环境目录仍应被 .gitignore 与 venv 规则跳过"
        );
    }
}
