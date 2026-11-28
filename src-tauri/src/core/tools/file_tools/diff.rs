//! # diff.rs — 为快照系统生成文本差异结构
//!
//! 将旧文本与新文本转换为 rollback 使用的 `TextDiff`，保留上下文、插入和删除行，供文件编辑/写入后的快照记录复用。
//!
//! ## Key Exports
//! - `compute_diff()`: 计算两个文本之间的结构化 diff
//!
//! ## Dependencies
//! - Internal: `crate::core::rollback::patch`
//! - External: `similar`

/// 计算两个文本之间的 diff（用于快照系统）
pub(super) fn compute_diff(
    old_text: &str,
    new_text: &str,
) -> crate::core::rollback::patch::TextDiff {
    use crate::core::rollback::patch::{DiffHunk, DiffLine, TextDiff};
    use similar::{ChangeTag, TextDiff as SimilarDiff};

    let diff = SimilarDiff::from_lines(old_text, new_text);
    let mut hunks = Vec::new();

    for op in diff.ops() {
        let old_start = op.old_range().start as u32;
        let new_start = op.new_range().start as u32;
        let old_len = op.old_range().len() as u32;
        let new_len = op.new_range().len() as u32;

        let mut lines = Vec::new();
        for change in diff.iter_changes(op) {
            let content = change.to_string();
            match change.tag() {
                ChangeTag::Equal => lines.push(DiffLine::Context { content }),
                ChangeTag::Insert => lines.push(DiffLine::Addition { content }),
                ChangeTag::Delete => lines.push(DiffLine::Deletion { content }),
            }
        }

        if !lines.is_empty() {
            hunks.push(DiffHunk {
                old_start,
                old_lines: old_len,
                new_start,
                new_lines: new_len,
                lines,
            });
        }
    }

    TextDiff { hunks }
}

/// 生成面向前端对话区展示的精简精确行号 Diff。
///
/// - 新建文件（`old_text == None`）：展示前 `UI_DIFF_MAX_CREATE_LINES` 行绿色新增；
/// - 更新文件（`old_text == Some(old)`）：使用 `similar::TextDiff::grouped_ops(3)` 按变更分组，
///   每组上下保留 3 行真实上下文并携带精确 0-based `old_start` / `new_start` 行号，
///   总展示行封顶 `UI_DIFF_MAX_LINES`，防止超大文件改写撑爆前端事件载荷。
pub fn build_file_diff_view(
    path: &str,
    old_text: Option<&str>,
    new_text: &str,
) -> crate::infra::types::events::FileDiffView {
    use crate::core::rollback::patch::{DiffHunk, DiffLine};
    use crate::infra::types::events::FileDiffView;
    use similar::{ChangeTag, TextDiff as SimilarDiff};

    const CONTEXT_LINES: usize = 3;
    const UI_DIFF_MAX_CREATE_LINES: usize = 120;
    const UI_DIFF_MAX_LINES: usize = 200;

    let Some(old) = old_text else {
        let all_lines: Vec<&str> = new_text.lines().collect();
        let total = all_lines.len() as u32;
        let truncated = all_lines.len() > UI_DIFF_MAX_CREATE_LINES;
        let shown: Vec<DiffLine> = all_lines
            .into_iter()
            .take(UI_DIFF_MAX_CREATE_LINES)
            .map(|l| DiffLine::Addition {
                content: l.to_string(),
            })
            .collect();
        let hunks = if shown.is_empty() {
            Vec::new()
        } else {
            vec![DiffHunk {
                old_start: 0,
                old_lines: 0,
                new_start: 0,
                new_lines: shown.len() as u32,
                lines: shown,
            }]
        };
        return FileDiffView {
            path: path.to_string(),
            kind: "create".to_string(),
            additions: total,
            deletions: 0,
            truncated,
            hunks,
        };
    };

    let diff = SimilarDiff::from_lines(old, new_text);
    let mut additions: u32 = 0;
    let mut deletions: u32 = 0;
    for change in diff.iter_all_changes() {
        match change.tag() {
            ChangeTag::Insert => additions += 1,
            ChangeTag::Delete => deletions += 1,
            ChangeTag::Equal => {}
        }
    }

    let mut hunks = Vec::new();
    let mut emitted_lines = 0usize;
    let mut truncated = false;

    for group in diff.grouped_ops(CONTEXT_LINES) {
        let Some(first) = group.first() else {
            continue;
        };
        let Some(last) = group.last() else {
            continue;
        };
        let old_start = first.old_range().start as u32;
        let new_start = first.new_range().start as u32;
        let old_lines = (last.old_range().end - first.old_range().start) as u32;
        let new_lines = (last.new_range().end - first.new_range().start) as u32;

        let mut lines = Vec::new();
        for op in &group {
            for change in diff.iter_changes(op) {
                if emitted_lines >= UI_DIFF_MAX_LINES {
                    truncated = true;
                    break;
                }
                let raw = change.to_string();
                let content = raw.trim_end_matches(&['\r', '\n'][..]).to_string();
                match change.tag() {
                    ChangeTag::Equal => lines.push(DiffLine::Context { content }),
                    ChangeTag::Insert => lines.push(DiffLine::Addition { content }),
                    ChangeTag::Delete => lines.push(DiffLine::Deletion { content }),
                }
                emitted_lines += 1;
            }
            if truncated {
                break;
            }
        }

        if !lines.is_empty() {
            hunks.push(DiffHunk {
                old_start,
                old_lines,
                new_start,
                new_lines,
                lines,
            });
        }
        if truncated {
            break;
        }
    }

    FileDiffView {
        path: path.to_string(),
        kind: "update".to_string(),
        additions,
        deletions,
        truncated,
        hunks,
    }
}
