//! # core/git/mod.rs — 本地 Git 仓库可视化业务模块
//!
//! 封装工作区状态探测、Diff 读取、分支/标签列表、提交历史拓扑查询及常用写操作。
//!
//! ## Key Exports
//! - `types::*`: 所有跨端 Git DTO
//! - `status::*`: `get_repo_summary()`, `get_status()`, `get_working_diff()`
//! - `log::*`: `get_refs()`, `get_log()`, `get_commit_detail()`, `get_commit_file_diff()`
//! - `ops::*`: `stage_files()`, `unstage_files()`, `stage_all()`, `unstage_all()`, `discard_file()`, `commit()`, `checkout_branch()`, `create_branch()`, `push()`, `pull()`, `fetch()`

pub mod log;
pub mod ops;
pub mod runner;
pub mod status;
pub mod types;

pub use log::{get_commit_detail, get_commit_file_diff, get_log, get_refs};
pub use ops::{
    checkout_branch, commit, create_branch, discard_file, fetch, init_repo, pull, push, stage_all,
    stage_files, unstage_all, unstage_files,
};
pub use status::{get_repo_summary, get_status, get_working_diff};
pub use types::{
    GitBranchItem, GitCommitDetail, GitCommitFile, GitDiffResponse, GitFileChange, GitLogCommit,
    GitLogResponse, GitOpResult, GitRefsResponse, GitRepoSummary, GitStatusResponse,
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
}
