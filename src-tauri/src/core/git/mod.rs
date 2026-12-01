//! # core/git/mod.rs — 本地 Git 仓库可视化业务模块
//!
//! 封装工作区状态探测、Diff 读取、分支/标签列表、提交历史拓扑查询及常用写操作。
//!
//! ## Key Exports
//! - `types::*`: 所有跨端 Git DTO
//! - `status::*`: `get_repo_summary()`, `get_status()`, `get_working_diff()`
//! - `log::*`: `get_refs()`, `get_log()`, `get_commit_detail()`, `get_commit_file_diff()`
//! - `identity::*`: `get_identity()`, `set_identity()`
//! - `ops::*`: `init_repo()`, `stage_files()`, `unstage_files()`, `stage_all()`, `unstage_all()`, `discard_file()`, `commit()`, `checkout_branch()`, `create_branch()`, `rename_initial_branch()`, `create_tag()`, `push_tag()`, `delete_tag()`, `push()`, `pull()`, `fetch()`

pub mod identity;
pub mod log;
pub mod ops;
pub mod runner;
pub mod status;
pub mod types;

pub use identity::{get_identity, set_identity};
pub use log::{get_commit_detail, get_commit_file_diff, get_log, get_refs};
pub use ops::{
    checkout_branch, commit, create_branch, create_tag, delete_tag, discard_file, fetch, init_repo,
    pull, push, push_tag, rename_initial_branch, stage_all, stage_files, unstage_all,
    unstage_files,
};
pub use status::{get_repo_summary, get_status, get_working_diff};
pub use types::{
    GitBranchItem, GitCommitDetail, GitCommitFile, GitDiffResponse, GitFileChange, GitIdentity,
    GitIdentityScope, GitLogCommit, GitLogResponse, GitOpResult, GitRefsResponse, GitRepoSummary,
    GitStatusResponse,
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
        assert_eq!(res.files[0].path, "src/中文 文件.ts");
        assert_eq!(res.files[2].path, "new name.rs");
        assert_eq!(res.files[2].orig_path.as_deref(), Some("old name.rs"));
        assert!(res.files[3].untracked);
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
}
