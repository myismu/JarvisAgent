//! # core/git/mod.rs — 本地 Git 仓库可视化业务模块
//!
//! 封装工作区状态探测、Diff 读取、分支/标签列表、提交历史拓扑查询及常用写操作。
//!
//! ## Key Exports
//! - `types::*`: 所有跨端 Git DTO
//! - `status::*`: `get_repo_summary()`, `get_status()`, `get_working_diff()`
//! - `log::*`: `get_refs()`, `get_log()`, `get_commit_detail()`, `get_commit_file_diff()`
//! - `identity::*`: `get_identity()`, `set_identity()`
//! - `stash::*`: `list_stashes()`, `get_stash_detail()`, `get_stash_file_diff()`, `push_stash()`, `apply_stash()`, `drop_stash()`
//! - `ai_commit::*`: `generate_commit_message()`
//! - `media::*`: 图片与 SVG 可视化对比载荷提取（支持工作区 / 暂存区 / 提交 / 储藏）
//! - `ops::*`: `init_repo()`, `stage_files()`, `unstage_files()`, `stage_all()`, `unstage_all()`, `discard_file()`, `commit()`, `checkout_branch()`, `create_branch()`, `rename_initial_branch()`, `rename_branch()`, `delete_branch()`, `merge_branch()`, `abort_merge()`, `create_tag()`, `push_tag()`, `delete_tag()`, `push()`, `pull()`, `fetch()`

pub mod ai_commit;
pub mod identity;
pub mod log;
pub mod media;
pub mod ops;
pub mod release;
pub mod runner;
pub mod stash;
pub mod status;
pub mod types;

pub use ai_commit::generate_commit_message;
pub use identity::{get_identity, set_identity};
pub use log::{
    get_commit_detail, get_commit_detail_limited, get_commit_file_diff, get_log, get_refs,
    get_refs_limited,
};
pub use ops::{
    abort_merge, checkout_branch, commit, create_branch, create_tag, delete_branch, delete_tag,
    discard_file, fetch, init_repo, merge_branch, pull, push, push_tag, rename_branch,
    rename_initial_branch, stage_all, stage_files, unstage_all, unstage_files,
};
pub use release::{execute_release, inspect_release_prep};
pub use stash::{
    apply_stash, drop_stash, get_stash_detail, get_stash_file_diff, list_stashes, push_stash,
};
pub use status::{get_repo_summary, get_status, get_status_paged, get_working_diff};
pub use types::{
    GitBranchItem, GitCommitDetail, GitCommitFile, GitCommitMessageDraft, GitDiffResponse,
    GitExecuteReleaseRequest, GitExecuteReleaseResult, GitFileChange, GitIdentity,
    GitIdentityScope, GitImageDiff, GitImageVersion, GitLogCommit, GitLogResponse, GitMergeResult,
    GitMergeStatus, GitOpResult, GitRefsResponse, GitReleaseNotesTarget, GitReleasePrepSnapshot,
    GitReleaseVersionPreview, GitReleaseVersionTarget, GitRepoSummary, GitStashDetail,
    GitStashItem, GitStatusResponse, ReleaseNotesMode, ReleaseVersionFileKind,
};

#[cfg(test)]
mod tests {
    use super::log::{parse_log_records, parse_track_counts};
    use super::status::parse_porcelain_v2_z;

    #[test]
    fn porcelain_v2_parser_handles_branch_counts_and_chinese_paths() {
        let sample = concat!(
            "# branch.oid 1234567890abcdef1234567890abcdef12345678\0",
            "# branch.head master\0",
            "# branch.upstream origin/master\0",
            "# branch.ab +2 -1\0",
            "1 M. N... 100644 100644 100644 aaa bbb src/中文 文件.ts\0",
            "1 .M N... 100644 100644 100644 aaa bbb README.md\0",
            "2 R. N... 100644 100644 100644 aaa bbb R100 new name.rs\0old name.rs\0",
            "? untracked/新增.txt\0",
        );

        let res = parse_porcelain_v2_z("E:/demo/repo", sample.as_bytes());
        assert!(res.summary.is_repo);
        assert!(!res.summary.is_unborn);
        assert_eq!(res.summary.branch, "master");
        assert_eq!(res.summary.upstream.as_deref(), Some("origin/master"));
        assert_eq!(res.summary.ahead, 2);
        assert_eq!(res.summary.behind, 1);
        assert_eq!(res.summary.staged_count, 2);
        assert_eq!(res.summary.unstaged_count, 1);
        assert_eq!(res.summary.untracked_count, 1);
        assert_eq!(res.summary.total_changes, 4);
        assert_eq!(res.total_matched, 4);
        assert!(!res.has_more);
        // 优先级顺序：已暂存优先于未暂存与未跟踪
        assert_eq!(res.files[0].path, "src/中文 文件.ts");
        assert_eq!(res.files[1].path, "new name.rs");
        assert_eq!(res.files[1].orig_path.as_deref(), Some("old name.rs"));
        assert_eq!(res.files[2].path, "README.md");
        assert!(res.files[3].untracked);
    }

    #[test]
    fn porcelain_v2_paged_priority_search_and_zero_alloc_summary() {
        use super::status::parse_porcelain_v2_z_paged;

        let sample = concat!(
            "# branch.oid 1234567890abcdef1234567890abcdef12345678\0",
            "# branch.head main\0",
            "1 .M N... 100644 100644 100644 aaa bbb unstaged-1.java\0",
            "1 .M N... 100644 100644 100644 aaa bbb unstaged-2.java\0",
            "1 M. N... 100644 100644 100644 aaa bbb staged-alpha.ts\0",
            "u UU N... 100644 100644 100644 100644 aaa bbb ccc conflict-top.rs\0",
            "? untracked-z.txt\0",
        );

        // 1. 分页第一页：冲突 -> 已暂存 优先排前，总统计仍为 5
        let page1 = parse_porcelain_v2_z_paged("E:/demo/repo", sample.as_bytes(), 2, 0, None);
        assert_eq!(page1.summary.total_changes, 5);
        assert_eq!(page1.total_matched, 5);
        assert!(page1.has_more);
        assert_eq!(page1.files.len(), 2);
        assert_eq!(page1.files[0].path, "conflict-top.rs");
        assert_eq!(page1.files[1].path, "staged-alpha.ts");

        // 2. 分页第二页：继续续载未暂存条目
        let page2 = parse_porcelain_v2_z_paged("E:/demo/repo", sample.as_bytes(), 2, 2, None);
        assert!(page2.has_more);
        assert_eq!(page2.files.len(), 2);
        assert_eq!(page2.files[0].path, "unstaged-1.java");
        assert_eq!(page2.files[1].path, "unstaged-2.java");

        // 3. 关键词大小写不敏感检索：可跨分页直接定位匹配文件，摘要总数不受影响
        let searched =
            parse_porcelain_v2_z_paged("E:/demo/repo", sample.as_bytes(), 10, 0, Some("JAVA"));
        assert_eq!(searched.summary.total_changes, 5);
        assert_eq!(searched.total_matched, 2);
        assert!(!searched.has_more);
        assert_eq!(searched.files.len(), 2);

        // 4. limit = 0 专供轻量摘要：不构造 files 数组但计数完全准确
        let summary_only =
            parse_porcelain_v2_z_paged("E:/demo/repo", sample.as_bytes(), 0, 0, None);
        assert_eq!(summary_only.summary.total_changes, 5);
        assert_eq!(summary_only.summary.conflict_count, 1);
        assert_eq!(summary_only.summary.staged_count, 1);
        assert_eq!(summary_only.summary.unstaged_count, 2);
        assert_eq!(summary_only.summary.untracked_count, 1);
        assert!(summary_only.files.is_empty());
    }

    #[test]
    fn track_count_parser_extracts_ahead_and_behind() {
        assert_eq!(parse_track_counts("[ahead 3]"), (3, 0));
        assert_eq!(parse_track_counts("[behind 2]"), (0, 2));
        assert_eq!(parse_track_counts("[ahead 4, behind 1]"), (4, 1));
        assert_eq!(parse_track_counts(""), (0, 0));
    }

    #[test]
    fn log_record_parser_preserves_parents_and_head_flag() {
        let head = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let raw = format!(
            "{}\x1faaaaaaa\x1fbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb cccccccccccccccccccccccccccccccccccccccc\x1fmufeng\x1f1760000000\x1fMerge branch 'feat'\x1f详细说明第一行\n第二行\x1fHEAD -> master, origin/master\x1e",
            head
        );
        let list = parse_log_records(&raw, head);
        assert_eq!(list.len(), 1);
        let c = &list[0];
        assert!(c.is_head);
        assert_eq!(c.parents.len(), 2);
        assert_eq!(c.author_name, "mufeng");
        assert_eq!(c.subject, "Merge branch 'feat'");
        assert!(c.body.contains("第二行"));
        assert_eq!(c.refs, vec!["HEAD -> master", "origin/master"]);
    }

    #[test]
    fn tag_lifecycle_create_list_push_and_delete() {
        use super::log::get_refs;
        use super::ops::{create_tag, delete_tag, init_repo, push_tag};
        use super::runner::run_git;
        use std::time::{SystemTime, UNIX_EPOCH};

        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let base = std::env::temp_dir().join(format!(
            "jarvis_git_tag_test_{}_{}",
            std::process::id(),
            stamp
        ));
        let work = base.join("work");
        let bare = base.join("remote.git");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(&bare).unwrap();

        // 初始化本地仓库与裸远程仓库（纯本地路径，无需联网）
        init_repo(&work).unwrap();
        run_git(&work, &["config", "user.name", "JarvisTest"]).unwrap();
        run_git(&work, &["config", "user.email", "test@jarvis.local"]).unwrap();
        run_git(&bare, &["init", "--bare"]).unwrap();
        // 使用 file:/// 协议明确走本地传输，避免 Windows 盘符冒号（C:/...）被 Git 误判成 SCP 风格 SSH 主机名
        let bare_url = format!("file:///{}", bare.to_string_lossy().replace('\\', "/"));
        run_git(&work, &["remote", "add", "origin", &bare_url]).unwrap();

        std::fs::write(work.join("README.md"), b"hello\n").unwrap();
        run_git(&work, &["add", "README.md"]).unwrap();
        super::ops::commit(&work, "feat: 初始化提交").unwrap();
        let head_short = run_git(&work, &["rev-parse", "--short", "HEAD"])
            .unwrap()
            .trim()
            .to_string();

        // 1. 非法标签名应被拦截（防参数注入与非法引用）
        assert!(create_tag(&work, "-bad", None, None).is_err());
        assert!(create_tag(&work, "bad tag", None, None).is_err());

        // 2. 创建轻量标签与带中文说明的附注标签
        create_tag(&work, "v0.1.0", None, None).unwrap();
        create_tag(&work, "v0.2.0", None, Some("正式发版说明 v0.2.0")).unwrap();
        // 同名标签不允许覆盖重复创建
        assert!(create_tag(&work, "v0.2.0", None, None).is_err());

        // 3. get_refs 应列出标签，且附注标签解引用后的哈希等于真实提交短哈希
        let refs = get_refs(&work).unwrap();
        let v2 = refs
            .tags
            .iter()
            .find(|t| t.name == "v0.2.0")
            .expect("应包含 v0.2.0 标签");
        assert_eq!(v2.commit_hash, head_short);
        assert_eq!(v2.subject, "正式发版说明 v0.2.0");

        // 4. 精准推送单个标签到 origin：远端应只收到 v0.2.0，不顺带推送 v0.1.0
        let push_res = push_tag(&work, "v0.2.0").unwrap();
        assert!(push_res.message.contains("v0.2.0"));
        assert!(run_git(
            &bare,
            &["show-ref", "--verify", "--quiet", "refs/tags/v0.2.0"]
        )
        .is_ok());
        assert!(run_git(
            &bare,
            &["show-ref", "--verify", "--quiet", "refs/tags/v0.1.0"]
        )
        .is_err());

        // 5. 删除本地标签：本地移除，但远程已推送的 v0.2.0 不受影响
        delete_tag(&work, "v0.2.0").unwrap();
        let refs_after = get_refs(&work).unwrap();
        assert!(!refs_after.tags.iter().any(|t| t.name == "v0.2.0"));
        assert!(run_git(
            &bare,
            &["show-ref", "--verify", "--quiet", "refs/tags/v0.2.0"]
        )
        .is_ok());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn porcelain_v2_parser_detects_unborn_initial_repo() {
        let sample = concat!(
            "# branch.oid (initial)\0",
            "# branch.head master\0",
            "? hello.txt\0",
        );
        let res = parse_porcelain_v2_z("E:/demo/empty", sample.as_bytes());
        assert!(res.summary.is_repo);
        assert!(res.summary.is_unborn);
        assert_eq!(res.summary.branch, "master");
        assert_eq!(res.summary.total_changes, 1);
    }

    #[test]
    fn empty_repo_unborn_branch_lifecycle() {
        use super::identity::set_identity;
        use super::log::get_refs;
        use super::ops::{commit, create_branch, init_repo, rename_initial_branch};
        use super::runner::run_git;
        use super::status::get_repo_summary;
        use super::types::GitIdentityScope;
        use std::time::{SystemTime, UNIX_EPOCH};

        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let work = std::env::temp_dir().join(format!(
            "jarvis_git_unborn_test_{}_{}",
            std::process::id(),
            stamp
        ));
        std::fs::create_dir_all(&work).unwrap();

        init_repo(&work).unwrap();

        // 1. 刚初始化的空仓库应识别为 unborn，且 get_refs 补齐未诞生当前分支
        let summary = get_repo_summary(&work).unwrap();
        assert!(summary.is_repo);
        assert!(summary.is_unborn);
        let refs = get_refs(&work).unwrap();
        assert_eq!(refs.local_branches.len(), 1);
        assert!(refs.local_branches[0].is_current);
        assert!(refs.local_branches[0].is_unborn);
        assert_eq!(refs.local_branches[0].name, summary.branch);

        // 2. 空仓库尚未首次提交时，新建分叉分支（无论是否切换）均应被清晰拦截
        let err_checkout = create_branch(&work, "feat/test", None, true).unwrap_err();
        assert!(err_checkout.contains("首次提交"));
        let err_no_checkout = create_branch(&work, "feat/test", None, false).unwrap_err();
        assert!(err_no_checkout.contains("首次提交"));

        // 3. 非法初始分支名应被拦截；合法名称重命名后 summary 与 refs 保持一致
        assert!(rename_initial_branch(&work, "-bad").is_err());
        assert!(rename_initial_branch(&work, "bad name").is_err());
        let renamed = rename_initial_branch(&work, "main").unwrap();
        assert!(renamed.summary.is_unborn);
        assert_eq!(renamed.summary.branch, "main");
        let refs_after_rename = get_refs(&work).unwrap();
        assert_eq!(refs_after_rename.local_branches.len(), 1);
        assert_eq!(refs_after_rename.local_branches[0].name, "main");
        assert!(refs_after_rename.local_branches[0].is_unborn);

        // 4. 完成首次提交后，分支正式落盘（is_unborn=false），此时禁止初始分支改名、允许正常分叉新建分支
        set_identity(
            &work,
            "JarvisTest",
            "test@jarvis.local",
            GitIdentityScope::Local,
        )
        .unwrap();
        std::fs::write(work.join("README.md"), b"hello\n").unwrap();
        run_git(&work, &["add", "README.md"]).unwrap();
        let commit_res = commit(&work, "init: 首次提交").unwrap();
        assert!(!commit_res.summary.is_unborn);
        assert_eq!(commit_res.summary.branch, "main");

        let refs_after_commit = get_refs(&work).unwrap();
        assert_eq!(refs_after_commit.local_branches.len(), 1);
        assert_eq!(refs_after_commit.local_branches[0].name, "main");
        assert!(!refs_after_commit.local_branches[0].is_unborn);

        assert!(rename_initial_branch(&work, "dev").is_err());
        let created = create_branch(&work, "feat/demo", None, true).unwrap();
        assert_eq!(created.summary.branch, "feat/demo");
        assert!(!created.summary.is_unborn);

        let _ = std::fs::remove_dir_all(&work);
    }

    #[test]
    fn identity_config_and_commit_guard() {
        use super::identity::{get_identity, set_identity};
        use super::ops::{commit, create_tag, init_repo};
        use super::runner::run_git;
        use super::types::GitIdentityScope;
        use std::time::{SystemTime, UNIX_EPOCH};

        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let work = std::env::temp_dir().join(format!(
            "jarvis_git_identity_test_{}_{}",
            std::process::id(),
            stamp
        ));
        std::fs::create_dir_all(&work).unwrap();

        init_repo(&work).unwrap();
        // 使用局部空值屏蔽宿主机可能存在的全局配置，避免测试污染全局 ~/.gitconfig 或受其干扰
        run_git(&work, &["config", "--local", "user.name", ""]).unwrap();
        run_git(&work, &["config", "--local", "user.email", ""]).unwrap();

        let empty_id = get_identity(&work).unwrap();
        assert!(!empty_id.configured);
        assert!(empty_id.name.is_empty());
        assert!(empty_id.email.is_empty());

        // 1. 未配置身份时提交必须被前置中文提示拦截，不透传英文 stderr
        std::fs::write(work.join("a.txt"), b"hello\n").unwrap();
        run_git(&work, &["add", "a.txt"]).unwrap();
        let commit_err = commit(&work, "feat: 测试拦截").unwrap_err();
        assert!(commit_err.contains("未配置"));

        // 2. 非法身份参数校验（空值、换行符）
        assert!(set_identity(&work, "  ", "a@b.com", GitIdentityScope::Local).is_err());
        assert!(set_identity(&work, "Jarvis\nInject", "a@b.com", GitIdentityScope::Local).is_err());

        // 3. 写入局部身份后可正确回读并完成提交与附注标签创建
        let saved = set_identity(
            &work,
            "JarvisDev",
            "dev@jarvis.local",
            GitIdentityScope::Local,
        )
        .unwrap();
        assert!(saved.configured);
        assert_eq!(saved.name, "JarvisDev");
        assert_eq!(saved.email, "dev@jarvis.local");
        assert_eq!(saved.name_scope.as_deref(), Some("local"));
        assert_eq!(saved.email_scope.as_deref(), Some("local"));

        commit(&work, "feat: 配置身份后提交成功").unwrap();

        // 4. 若再次清空局部身份，创建附注标签也应被前置拦截，轻量标签仍可创建
        run_git(&work, &["config", "--local", "user.name", ""]).unwrap();
        let tag_err = create_tag(&work, "v0.1.0", None, Some("附注说明")).unwrap_err();
        assert!(tag_err.contains("未配置"));
        create_tag(&work, "v0.1.0-light", None, None).unwrap();

        let _ = std::fs::remove_dir_all(&work);
    }

    #[test]
    fn github_https_url_and_auth_env_security() {
        use super::runner::{build_github_auth_env, is_github_https_url};

        assert!(is_github_https_url(
            "https://github.com/myismu/JarvisAgent.git"
        ));
        assert!(is_github_https_url("HTTPS://GITHUB.COM/owner/repo"));
        assert!(!is_github_https_url(
            "git@github.com:myismu/JarvisAgent.git"
        ));
        assert!(!is_github_https_url(
            "https://github.com.evil.com/owner/repo.git"
        ));
        assert!(!is_github_https_url("https://gitee.com/owner/repo.git"));

        let env_pairs = build_github_auth_env("ghu_secret_123");
        assert!(env_pairs
            .iter()
            .any(|(k, v)| *k == "GIT_CONFIG_COUNT" && v == "2"));
        assert!(env_pairs
            .iter()
            .any(|(k, v)| *k == "GIT_CONFIG_KEY_0" && v == "http.https://github.com/.extraheader"));
        let auth_val = env_pairs
            .iter()
            .find(|(k, _)| *k == "GIT_CONFIG_VALUE_0")
            .map(|(_, v)| v.as_str())
            .unwrap();
        assert!(auth_val.starts_with("Authorization: Basic "));
        assert!(!auth_val.contains("ghu_secret_123"));
    }

    #[test]
    fn get_log_handles_branch_colliding_with_filename() {
        use super::identity::set_identity;
        use super::log::{get_commit_detail, get_log};
        use super::ops::{commit, init_repo, rename_initial_branch};
        use super::runner::run_git;
        use super::types::GitIdentityScope;
        use std::time::{SystemTime, UNIX_EPOCH};

        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let work = std::env::temp_dir().join(format!(
            "jarvis_git_ambiguous_ref_test_{}_{}",
            std::process::id(),
            stamp
        ));
        std::fs::create_dir_all(&work).unwrap();

        init_repo(&work).unwrap();
        rename_initial_branch(&work, "test").unwrap();
        set_identity(
            &work,
            "JarvisTest",
            "test@jarvis.local",
            GitIdentityScope::Local,
        )
        .unwrap();

        // 在仓库根目录创建一个与分支名 `test` 完全同名的文件，模拟 ambiguous argument 场景
        std::fs::write(work.join("test"), b"same name as branch\n").unwrap();
        run_git(&work, &["add", "test"]).unwrap();
        commit(&work, "init: 分支与文件同名测试").unwrap();

        // 未加 `--` 前此处会直接报 `fatal: ambiguous argument 'test': both revision and filename`
        let log_res = get_log(&work, Some("test"), None, 50, 0).unwrap();
        assert_eq!(log_res.commits.len(), 1);
        assert_eq!(log_res.commits[0].subject, "init: 分支与文件同名测试");

        // 非法 `-` 开头分支筛选应被拦截
        assert!(get_log(&work, Some("--all"), None, 50, 0).is_err());

        let detail = get_commit_detail(&work, &log_res.commits[0].hash).unwrap();
        assert_eq!(detail.files.len(), 1);
        assert_eq!(detail.files[0].path, "test");

        let _ = std::fs::remove_dir_all(&work);
    }

    #[test]
    fn branch_lifecycle_rename_merge_conflict_abort_and_delete() {
        use super::identity::set_identity;
        use super::log::get_refs;
        use super::ops::{
            abort_merge, checkout_branch, commit, create_branch, delete_branch, init_repo,
            merge_branch, rename_branch, rename_initial_branch,
        };
        use super::runner::run_git;
        use super::types::{GitIdentityScope, GitMergeStatus};
        use std::time::{SystemTime, UNIX_EPOCH};

        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let work = std::env::temp_dir().join(format!(
            "jarvis_git_branch_lifecycle_{}_{}",
            std::process::id(),
            stamp
        ));
        std::fs::create_dir_all(&work).unwrap();

        init_repo(&work).unwrap();
        rename_initial_branch(&work, "main").unwrap();
        set_identity(
            &work,
            "JarvisTest",
            "test@jarvis.local",
            GitIdentityScope::Local,
        )
        .unwrap();

        std::fs::write(work.join("base.txt"), b"line1\n").unwrap();
        run_git(&work, &["add", "base.txt"]).unwrap();
        commit(&work, "init: base").unwrap();

        // 1. 新建分支 -> 重命名 -> 提交 -> 切回 main 合并 -> 再次合并返回 UpToDate
        create_branch(&work, "feat/old", None, true).unwrap();
        let renamed = rename_branch(&work, "feat/old", "feat/new").unwrap();
        assert_eq!(renamed.summary.branch, "feat/new");

        std::fs::write(work.join("feature.txt"), b"hello feature\n").unwrap();
        run_git(&work, &["add", "feature.txt"]).unwrap();
        commit(&work, "feat: add feature file").unwrap();

        checkout_branch(&work, "main", false).unwrap();
        let merge_ok = merge_branch(&work, "feat/new", false).unwrap();
        assert_eq!(merge_ok.status, GitMergeStatus::Merged);
        assert!(merge_ok.conflicted_files.is_empty());

        let merge_again = merge_branch(&work, "feat/new", false).unwrap();
        assert_eq!(merge_again.status, GitMergeStatus::UpToDate);

        // 已合并的分支允许安全删除 (-d)
        delete_branch(&work, "feat/new", false, false).unwrap();
        let refs_after_del = get_refs(&work).unwrap();
        assert!(!refs_after_del
            .local_branches
            .iter()
            .any(|b| b.name == "feat/new"));

        // 2. 构造冲突分支：两分支修改同一文件 -> 合并返回 Conflicted + 冲突文件清单 -> 放弃合并恢复干净
        create_branch(&work, "feat/conflict", None, true).unwrap();
        std::fs::write(work.join("base.txt"), b"conflict-from-feature\n").unwrap();
        run_git(&work, &["add", "base.txt"]).unwrap();
        commit(&work, "feat: edit base.txt").unwrap();

        checkout_branch(&work, "main", false).unwrap();
        std::fs::write(work.join("base.txt"), b"conflict-from-main\n").unwrap();
        run_git(&work, &["add", "base.txt"]).unwrap();
        commit(&work, "main: edit base.txt").unwrap();

        let conflict_res = merge_branch(&work, "feat/conflict", false).unwrap();
        assert_eq!(conflict_res.status, GitMergeStatus::Conflicted);
        assert!(conflict_res
            .conflicted_files
            .iter()
            .any(|f| f == "base.txt"));
        assert!(conflict_res.summary.conflict_count > 0);

        let aborted = abort_merge(&work).unwrap();
        assert_eq!(aborted.summary.conflict_count, 0);

        // 3. 未合并分支安全删除 (-d) 必须被 NOT_FULLY_MERGED 拦截，强制删除 (-D) 成功，且禁止删除当前分支
        let safe_err = delete_branch(&work, "feat/conflict", false, false).unwrap_err();
        assert!(safe_err.contains("NOT_FULLY_MERGED"));

        delete_branch(&work, "feat/conflict", true, false).unwrap();
        let del_cur_err = delete_branch(&work, "main", true, false).unwrap_err();
        assert!(del_cur_err.contains("当前正在使用的分支"));

        let _ = std::fs::remove_dir_all(&work);
    }

    #[test]
    fn stash_lifecycle_push_list_apply_pop_and_drop() {
        use super::identity::set_identity;
        use super::ops::{commit, init_repo, rename_initial_branch};
        use super::runner::run_git;
        use super::stash::{
            apply_stash, drop_stash, get_stash_detail, get_stash_file_diff, list_stashes,
            parse_stash_records, push_stash,
        };
        use super::status::get_status;
        use super::types::GitIdentityScope;
        use std::time::{SystemTime, UNIX_EPOCH};

        // 1. 纯函数解析校验
        let parsed = parse_stash_records(
            "stash@{0}\x1fOn main: 临时保存表单\x1f1700000100\x1e\
             stash@{1}\x1fWIP on feat/auth: 1234567 init\x1f1700000050\x1e",
        );
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].index, 0);
        assert_eq!(parsed[0].branch, "main");
        assert_eq!(parsed[0].message, "临时保存表单");
        assert_eq!(parsed[1].index, 1);
        assert_eq!(parsed[1].branch, "feat/auth");

        // 2. 真实临时仓库全生命周期校验
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let work = std::env::temp_dir().join(format!(
            "jarvis_git_stash_lifecycle_{}_{}",
            std::process::id(),
            stamp
        ));
        std::fs::create_dir_all(&work).unwrap();

        init_repo(&work).unwrap();
        rename_initial_branch(&work, "main").unwrap();
        set_identity(
            &work,
            "JarvisTest",
            "test@jarvis.local",
            GitIdentityScope::Local,
        )
        .unwrap();

        std::fs::write(work.join("app.txt"), b"v1\n").unwrap();
        run_git(&work, &["add", "app.txt"]).unwrap();
        commit(&work, "init: v1").unwrap();

        // 修改已跟踪文件 + 新增未跟踪文件，带 -u 储藏入栈
        std::fs::write(work.join("app.txt"), b"v2-wip\n").unwrap();
        std::fs::write(work.join("draft.txt"), b"untracked draft\n").unwrap();

        let pushed = push_stash(&work, Some("WIP: 调试草稿"), true).unwrap();
        assert_eq!(pushed.summary.total_changes, 0);
        assert!(!work.join("draft.txt").exists());

        let list = list_stashes(&work).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].index, 0);
        assert!(list[0].message.contains("WIP: 调试草稿"));
        // 列表摘要应同时统计已跟踪修改与 `-u` 未跟踪新文件
        assert_eq!(list[0].file_count, 2);
        assert_eq!(list[0].additions, 2);
        assert_eq!(list[0].deletions, 1);
        assert!(list[0].sample_files.iter().any(|p| p == "app.txt"));
        assert!(list[0].sample_files.iter().any(|p| p == "draft.txt"));

        // 详情接口应同时返回已跟踪文件（M）与未跟踪新建文件（A），且均可读取精确 Diff
        let detail = get_stash_detail(&work, 0).unwrap();
        assert_eq!(detail.files.len(), 2);
        let tracked_entry = detail.files.iter().find(|f| f.path == "app.txt").unwrap();
        assert_eq!(tracked_entry.status, "M");
        let untracked_entry = detail.files.iter().find(|f| f.path == "draft.txt").unwrap();
        assert_eq!(untracked_entry.status, "A");

        let tracked_diff = get_stash_file_diff(&work, 0, "app.txt").unwrap();
        assert!(tracked_diff.diff.contains("+v2-wip"));
        let untracked_diff = get_stash_file_diff(&work, 0, "draft.txt").unwrap();
        assert!(untracked_diff.diff.contains("+untracked draft"));

        // apply（保留条目）后变更恢复且储藏仍在
        apply_stash(&work, 0, false).unwrap();
        assert!(work.join("draft.txt").exists());
        assert_eq!(list_stashes(&work).unwrap().len(), 1);

        // 清理工作区再 pop（恢复并移除条目）
        run_git(&work, &["checkout", "--", "app.txt"]).unwrap();
        std::fs::remove_file(work.join("draft.txt")).unwrap();
        apply_stash(&work, 0, true).unwrap();
        assert!(work.join("draft.txt").exists());
        assert!(list_stashes(&work).unwrap().is_empty());

        // 再存一条后 drop 丢弃
        push_stash(&work, Some("待丢弃草稿"), true).unwrap();
        assert_eq!(list_stashes(&work).unwrap().len(), 1);
        drop_stash(&work, 0).unwrap();
        assert!(list_stashes(&work).unwrap().is_empty());
        assert_eq!(get_status(&work).unwrap().summary.total_changes, 0);

        let _ = std::fs::remove_dir_all(&work);
    }

    #[test]
    fn ai_commit_message_sanitizer_and_diff_context() {
        use super::ai_commit::{build_commit_diff_context, sanitize_commit_message};
        use super::identity::set_identity;
        use super::ops::{commit, init_repo, rename_initial_branch};
        use super::runner::run_git;
        use super::types::GitIdentityScope;
        use std::time::{SystemTime, UNIX_EPOCH};

        assert_eq!(
            sanitize_commit_message("```gitcommit\nfeat(git): 新增分支删除功能\n```"),
            "feat(git): 新增分支删除功能"
        );
        assert_eq!(
            sanitize_commit_message("\"fix: 修复空仓库判断\"\r\n"),
            "fix: 修复空仓库判断"
        );

        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let work = std::env::temp_dir().join(format!(
            "jarvis_git_ai_commit_ctx_{}_{}",
            std::process::id(),
            stamp
        ));
        std::fs::create_dir_all(&work).unwrap();

        init_repo(&work).unwrap();
        rename_initial_branch(&work, "main").unwrap();
        set_identity(
            &work,
            "JarvisTest",
            "test@jarvis.local",
            GitIdentityScope::Local,
        )
        .unwrap();

        std::fs::write(work.join("src.rs"), b"fn a() {}\n").unwrap();
        std::fs::write(work.join("pnpm-lock.yaml"), b"lockfileVersion: '9.0'\n").unwrap();
        run_git(&work, &["add", "."]).unwrap();
        commit(&work, "init").unwrap();

        // 修改业务代码与锁文件：上下文应包含业务代码 diff，跳过锁文件大段正文噪音
        std::fs::write(work.join("src.rs"), b"fn a() { println!(\"ok\"); }\n").unwrap();
        std::fs::write(
            work.join("pnpm-lock.yaml"),
            b"lockfileVersion: '9.0'\nNOISY_LOCK_TOKEN_SHOULD_SKIP\n",
        )
        .unwrap();
        let (ctx_work, staged_only) = build_commit_diff_context(&work).unwrap();
        assert!(!staged_only);
        assert!(ctx_work.contains("println!"));
        assert!(!ctx_work.contains("NOISY_LOCK_TOKEN_SHOULD_SKIP"));

        // 暂存 src.rs 后应进入 staged_only=true 模式
        run_git(&work, &["add", "src.rs"]).unwrap();
        let (ctx_staged, staged_flag) = build_commit_diff_context(&work).unwrap();
        assert!(staged_flag);
        assert!(ctx_staged.contains("println!"));

        let _ = std::fs::remove_dir_all(&work);
    }

    #[test]
    fn image_diff_covers_working_staged_untracked_commit_stash_and_svg() {
        use super::identity::set_identity;
        use super::log::get_commit_file_diff;
        use super::media::{detect_image_mime, extract_rename_old_path};
        use super::ops::{commit, init_repo, rename_initial_branch};
        use super::runner::run_git;
        use super::stash::{get_stash_file_diff, push_stash};
        use super::status::get_working_diff;
        use super::types::GitIdentityScope;
        use std::time::{SystemTime, UNIX_EPOCH};

        // 1. 纯函数校验：MIME 识别与重命名头解析
        assert_eq!(
            detect_image_mime("a/b/shot.PNG"),
            Some(("image/png", false))
        );
        assert_eq!(detect_image_mime("icon.svg"), Some(("image/svg+xml", true)));
        assert_eq!(detect_image_mime("src/main.rs"), None);
        assert_eq!(
            extract_rename_old_path(
                "diff --git a/old.png b/new.png\nsimilarity index 100%\nrename from old.png\nrename to new.png\n"
            ),
            Some("old.png".to_string())
        );

        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let work = std::env::temp_dir().join(format!(
            "jarvis_git_image_diff_{}_{}",
            std::process::id(),
            stamp
        ));
        std::fs::create_dir_all(&work).unwrap();

        init_repo(&work).unwrap();
        rename_initial_branch(&work, "main").unwrap();
        set_identity(
            &work,
            "JarvisTest",
            "test@jarvis.local",
            GitIdentityScope::Local,
        )
        .unwrap();

        // 构造含 NUL 字节的最小 PNG 字节流，确保 Git 判定为二进制文件
        let png_v1: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR_V1_OLD";
        let png_v2: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR_V2_UPDATED_IMAGE";
        let png_v3: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR_V3_STASHED";
        let svg_v1 =
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"10\" height=\"10\"></svg>\n";
        let svg_v2 = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"20\" height=\"20\"><rect width=\"20\" height=\"20\"/></svg>\n";

        // 2. 未跟踪 PNG 与 SVG：PNG 走二进制 + 仅 new_image；SVG 同时保留文本 diff 与 is_svg=true
        std::fs::write(work.join("shot.png"), png_v1).unwrap();
        std::fs::write(work.join("logo.svg"), svg_v1).unwrap();

        let untracked_png = get_working_diff(&work, "shot.png", false, true).unwrap();
        assert!(untracked_png.is_binary);
        let img = untracked_png.image_diff.expect("未跟踪 PNG 应生成预览载荷");
        assert!(!img.is_svg);
        assert!(img.old_image.is_none());
        let new_v = img.new_image.expect("未跟踪 PNG 应包含新图");
        assert_eq!(new_v.mime_type, "image/png");
        assert_eq!(new_v.byte_size, png_v1.len() as u64);
        assert!(new_v.data_url.starts_with("data:image/png;base64,"));

        let untracked_svg = get_working_diff(&work, "logo.svg", false, true).unwrap();
        assert!(!untracked_svg.is_binary);
        assert!(untracked_svg.diff.contains("+<svg"));
        let svg_diff = untracked_svg.image_diff.expect("未跟踪 SVG 应附带预览载荷");
        assert!(svg_diff.is_svg);
        assert!(svg_diff.old_image.is_none());
        assert!(svg_diff
            .new_image
            .as_ref()
            .unwrap()
            .data_url
            .starts_with("data:image/svg+xml;base64,"));

        // 提交初始版本
        run_git(&work, &["add", "shot.png", "logo.svg"]).unwrap();
        commit(&work, "init: add images").unwrap();

        // 3. 修改工作区 PNG 与 SVG（未暂存）：新旧图同时存在且字节大小不同
        std::fs::write(work.join("shot.png"), png_v2).unwrap();
        std::fs::write(work.join("logo.svg"), svg_v2).unwrap();

        let unstaged_png = get_working_diff(&work, "shot.png", false, false).unwrap();
        assert!(unstaged_png.is_binary);
        let unstaged_img = unstaged_png
            .image_diff
            .expect("工作区修改 PNG 应有对比载荷");
        assert_eq!(
            unstaged_img.old_image.as_ref().unwrap().byte_size,
            png_v1.len() as u64
        );
        assert_eq!(
            unstaged_img.new_image.as_ref().unwrap().byte_size,
            png_v2.len() as u64
        );

        let unstaged_svg = get_working_diff(&work, "logo.svg", false, false).unwrap();
        assert!(!unstaged_svg.is_binary);
        assert!(unstaged_svg.additions > 0);
        let svg_mod = unstaged_svg.image_diff.expect("修改 SVG 应有新旧双图");
        assert!(svg_mod.is_svg);
        assert!(svg_mod.old_image.is_some());
        assert!(svg_mod.new_image.is_some());

        // 4. 暂存 PNG 后查看 Staged Diff，再提交后查看 Commit Diff
        run_git(&work, &["add", "shot.png", "logo.svg"]).unwrap();
        let staged_png = get_working_diff(&work, "shot.png", true, false).unwrap();
        let staged_img = staged_png.image_diff.expect("暂存区 PNG 应有对比载荷");
        assert_eq!(
            staged_img.old_image.as_ref().unwrap().byte_size,
            png_v1.len() as u64
        );
        assert_eq!(
            staged_img.new_image.as_ref().unwrap().byte_size,
            png_v2.len() as u64
        );

        commit(&work, "feat: update images").unwrap();
        let head_hash = run_git(&work, &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_string();
        let commit_png = get_commit_file_diff(&work, &head_hash, "shot.png").unwrap();
        let commit_img = commit_png.image_diff.expect("历史提交 PNG 应有对比载荷");
        assert_eq!(
            commit_img.old_image.as_ref().unwrap().byte_size,
            png_v1.len() as u64
        );
        assert_eq!(
            commit_img.new_image.as_ref().unwrap().byte_size,
            png_v2.len() as u64
        );

        // 5. 储藏（含已跟踪修改 PNG 与 -u 未跟踪 PNG）均应可预览
        std::fs::write(work.join("shot.png"), png_v3).unwrap();
        std::fs::write(work.join("extra.png"), png_v1).unwrap();
        push_stash(&work, Some("stash images"), true).unwrap();

        let stash_mod = get_stash_file_diff(&work, 0, "shot.png").unwrap();
        let stash_mod_img = stash_mod.image_diff.expect("储藏内修改 PNG 应有对比载荷");
        assert_eq!(
            stash_mod_img.old_image.as_ref().unwrap().byte_size,
            png_v2.len() as u64
        );
        assert_eq!(
            stash_mod_img.new_image.as_ref().unwrap().byte_size,
            png_v3.len() as u64
        );

        let stash_new = get_stash_file_diff(&work, 0, "extra.png").unwrap();
        let stash_new_img = stash_new.image_diff.expect("储藏内未跟踪 PNG 应有新图预览");
        assert!(stash_new_img.old_image.is_none());
        assert_eq!(
            stash_new_img.new_image.as_ref().unwrap().byte_size,
            png_v1.len() as u64
        );

        // 6. 删除已跟踪 PNG 后，旧图保留、新图为 None
        std::fs::remove_file(work.join("shot.png")).unwrap();
        let deleted_png = get_working_diff(&work, "shot.png", false, false).unwrap();
        let deleted_img = deleted_png.image_diff.expect("删除 PNG 应展示旧图");
        assert_eq!(
            deleted_img.old_image.as_ref().unwrap().byte_size,
            png_v2.len() as u64
        );
        assert!(deleted_img.new_image.is_none());

        let _ = std::fs::remove_dir_all(&work);
    }
}
