//! # repository/branches.rs — 会话分支拓扑与按分支隔离记忆仓储
//!
//! 封装 `session_branches`、`session_branch_memory` 以及 `sessions.current_branch` 的读写，
//! 并提供分支祖先链区间计算与参数化 SQL 条件拼装，供 `repository/messages.rs` 复用。
//!
//! ## Key Exports
//! - `DEFAULT_BRANCH_NAME`: 默认根分支名称（`"main"`）
//! - `SessionBranchMeta`: 分支元数据与父子拓扑模型
//! - `BranchAncestorSegment`: 祖先链上的单个分支可见区间 `(branch_name, max_seq_inclusive)`
//! - `compute_branch_ancestor_segments()`: 纯内存受控迭代回溯，计算目标分支的祖先链区间
//! - `build_branch_filter_sql()`: 将祖先链区间拼装为参数化 SQL `WHERE` 条件
//! - `get_current_branch()` / `set_current_branch()`: 读写会话当前活跃分支
//! - `upsert_session_branch()` / `get_session_branch()` / `list_session_branches()` / `delete_session_branch()`: 分支元数据 CRUD
//! - `upsert_branch_memory()` / `load_branch_memory_json_in()` / `copy_branch_memory()`: 按分支隔离的 AI 记忆读写
//!
//! ## Dependencies
//! - Internal: `crate::infra::db`, `crate::infra::types::models::SessionMemory`
//! - External: `rusqlite`, `serde`, `serde_json`

use crate::infra::types::models::SessionMemory;
use rusqlite::{params, types::Value, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// 会话默认根分支名称（与快照树及 v32 数据库迁移默认值保持一致）
pub const DEFAULT_BRANCH_NAME: &str = "main";

/// 会话分支元数据（对应 `session_branches` 表）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionBranchMeta {
    pub session_id: String,
    pub branch_name: String,
    /// 父分支名称；根分支 `main` 为 `None`
    pub parent_branch: Option<String>,
    /// 分叉点在父分支（及其祖先链）中的最大可见消息序号（包含该序号）
    pub fork_seq: Option<i64>,
    /// 分叉时关联的快照节点 ID（对应 `snapshot_trees`）
    pub fork_snapshot_id: Option<String>,
    pub created_at: u64,
    pub updated_at: u64,
}

/// 分支祖先链上的单个可见区间
///
/// 含义：对于 `branch_name` 分支的消息，仅当 `max_seq_inclusive` 为 `None`（目标分支自身无上限）
/// 或 `seq <= max_seq_inclusive`（祖先分支在分叉点及之前）时对当前分支可见。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchAncestorSegment {
    pub branch_name: String,
    pub max_seq_inclusive: Option<i64>,
}

/// 将分支名规范化：去除首尾空白，若为空则回退到默认根分支 `"main"`
pub fn normalize_branch_name(branch_name: &str) -> &str {
    let trimmed = branch_name.trim();
    if trimmed.is_empty() {
        DEFAULT_BRANCH_NAME
    } else {
        trimmed
    }
}

/// 从 `session_branches` 查询行映射为 `SessionBranchMeta`（按列名取值，防止列序错位）
fn branch_meta_from_row(row: &Row<'_>) -> rusqlite::Result<SessionBranchMeta> {
    let created_at: i64 = row.get("created_at")?;
    let updated_at: i64 = row.get("updated_at")?;
    Ok(SessionBranchMeta {
        session_id: row.get("session_id")?,
        branch_name: row.get("branch_name")?,
        parent_branch: row.get("parent_branch")?,
        fork_seq: row.get("fork_seq")?,
        fork_snapshot_id: row.get("fork_snapshot_id")?,
        created_at: created_at.max(0) as u64,
        updated_at: updated_at.max(0) as u64,
    })
}

/// 查询会话当前活跃分支（connection 版本，供事务和内存库单测复用）
///
/// 若会话不存在或 `current_branch` 为空串，统一回退到 `DEFAULT_BRANCH_NAME`（`"main"`）。
pub(super) fn get_current_branch_in(conn: &Connection, session_id: &str) -> Result<String, String> {
    let branch: Option<String> = conn
        .query_row(
            "SELECT current_branch FROM sessions WHERE id = ?1",
            [session_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    Ok(branch
        .as_deref()
        .map(normalize_branch_name)
        .unwrap_or(DEFAULT_BRANCH_NAME)
        .to_string())
}

/// 查询会话当前活跃分支
pub fn get_current_branch(session_id: &str) -> Result<String, String> {
    crate::infra::db::with_read_connection(|conn| get_current_branch_in(conn, session_id))
}

/// 更新会话当前活跃分支（connection 版本）
pub(super) fn set_current_branch_in(
    conn: &Connection,
    session_id: &str,
    branch_name: &str,
) -> Result<(), String> {
    let normalized = normalize_branch_name(branch_name);
    conn.execute(
        "UPDATE sessions SET current_branch = ?2 WHERE id = ?1",
        params![session_id, normalized],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// 更新会话当前活跃分支
pub fn set_current_branch(session_id: &str, branch_name: &str) -> Result<(), String> {
    crate::infra::db::with_connection(|conn| set_current_branch_in(conn, session_id, branch_name))
}

/// 幂等确保会话存在默认根分支 `main` 的拓扑记录（connection 版本）
pub(super) fn ensure_root_branch_in(
    conn: &Connection,
    session_id: &str,
    now: u64,
) -> Result<(), String> {
    conn.execute(
        "INSERT OR IGNORE INTO session_branches(
            session_id, branch_name, parent_branch, fork_seq, fork_snapshot_id, created_at, updated_at
         ) VALUES(?1, ?2, NULL, NULL, NULL, ?3, ?3)",
        params![session_id, DEFAULT_BRANCH_NAME, now as i64],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// 写入或更新分支元数据（connection 版本）
pub(super) fn upsert_session_branch_in(
    conn: &Connection,
    meta: &SessionBranchMeta,
) -> Result<(), String> {
    let branch_name = normalize_branch_name(&meta.branch_name);
    let parent_branch = meta.parent_branch.as_deref().map(normalize_branch_name);
    conn.execute(
        "INSERT INTO session_branches(
            session_id, branch_name, parent_branch, fork_seq, fork_snapshot_id, created_at, updated_at
         ) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(session_id, branch_name) DO UPDATE SET
            parent_branch = excluded.parent_branch,
            fork_seq = excluded.fork_seq,
            fork_snapshot_id = excluded.fork_snapshot_id,
            updated_at = excluded.updated_at",
        params![
            meta.session_id,
            branch_name,
            parent_branch,
            meta.fork_seq,
            meta.fork_snapshot_id,
            meta.created_at as i64,
            meta.updated_at as i64,
        ],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// 写入或更新分支元数据
pub fn upsert_session_branch(meta: &SessionBranchMeta) -> Result<(), String> {
    crate::infra::db::with_connection(|conn| upsert_session_branch_in(conn, meta))
}

/// 查询单个分支的元数据（connection 版本）
pub(super) fn get_session_branch_in(
    conn: &Connection,
    session_id: &str,
    branch_name: &str,
) -> Result<Option<SessionBranchMeta>, String> {
    let normalized = normalize_branch_name(branch_name);
    conn.query_row(
        "SELECT session_id, branch_name, parent_branch, fork_seq, fork_snapshot_id, created_at, updated_at
         FROM session_branches
         WHERE session_id = ?1 AND branch_name = ?2",
        params![session_id, normalized],
        branch_meta_from_row,
    )
    .optional()
    .map_err(|e| e.to_string())
}

/// 查询单个分支的元数据
pub fn get_session_branch(
    session_id: &str,
    branch_name: &str,
) -> Result<Option<SessionBranchMeta>, String> {
    crate::infra::db::with_read_connection(|conn| {
        get_session_branch_in(conn, session_id, branch_name)
    })
}

/// 列出指定会话的全部自分支（按创建时间升序，根分支优先）
pub(super) fn list_session_branches_in(
    conn: &Connection,
    session_id: &str,
) -> Result<Vec<SessionBranchMeta>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT session_id, branch_name, parent_branch, fork_seq, fork_snapshot_id, created_at, updated_at
             FROM session_branches
             WHERE session_id = ?1
             ORDER BY CASE WHEN branch_name = 'main' THEN 0 ELSE 1 END, created_at ASC, branch_name ASC",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([session_id], branch_meta_from_row)
        .map_err(|e| e.to_string())?;
    let mut result = Vec::new();
    for row in rows {
        result.push(row.map_err(|e| e.to_string())?);
    }
    Ok(result)
}

/// 列出指定会话的全部自分支
pub fn list_session_branches(session_id: &str) -> Result<Vec<SessionBranchMeta>, String> {
    crate::infra::db::with_read_connection(|conn| list_session_branches_in(conn, session_id))
}

/// 删除指定分支的元数据、专属对话消息与对应分支记忆（禁止删除默认根分支 `main` 或存在子分支的分支）。
/// 返回该分支的父分支名称（无记录时回退 `"main"`），便于调用方在删除当前分支后自动切回。
pub(super) fn delete_session_branch_in(
    conn: &Connection,
    session_id: &str,
    branch_name: &str,
) -> Result<String, String> {
    let normalized = normalize_branch_name(branch_name);
    if normalized == DEFAULT_BRANCH_NAME {
        return Err("不能删除默认根分支 main".to_string());
    }

    // 检查是否存在依赖此分支的子分支，避免破坏分支祖先链
    let child_branch: Option<String> = conn
        .query_row(
            "SELECT branch_name FROM session_branches
             WHERE session_id = ?1 AND parent_branch = ?2
             LIMIT 1",
            params![session_id, normalized],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    if let Some(child) = child_branch {
        return Err(format!(
            "分支 '{}' 下存在子分支 '{}'，请先删除子分支",
            normalized, child
        ));
    }

    let parent_branch: String = conn
        .query_row(
            "SELECT parent_branch FROM session_branches
             WHERE session_id = ?1 AND branch_name = ?2",
            params![session_id, normalized],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()
        .map_err(|e| e.to_string())?
        .flatten()
        .map(|p| normalize_branch_name(&p).to_string())
        .unwrap_or_else(|| DEFAULT_BRANCH_NAME.to_string());

    conn.execute(
        "DELETE FROM session_messages WHERE session_id = ?1 AND branch_name = ?2",
        params![session_id, normalized],
    )
    .map_err(|e| e.to_string())?;
    conn.execute(
        "DELETE FROM session_branch_memory WHERE session_id = ?1 AND branch_name = ?2",
        params![session_id, normalized],
    )
    .map_err(|e| e.to_string())?;
    conn.execute(
        "DELETE FROM session_branches WHERE session_id = ?1 AND branch_name = ?2",
        params![session_id, normalized],
    )
    .map_err(|e| e.to_string())?;
    Ok(parent_branch)
}

/// 删除指定分支的元数据、专属消息与分支记忆，返回父分支名称
pub fn delete_session_branch(session_id: &str, branch_name: &str) -> Result<String, String> {
    crate::infra::db::with_transaction(|tx| delete_session_branch_in(tx, session_id, branch_name))
}

/// 纯内存受控迭代回溯：计算目标分支的祖先链可见区间列表。
///
/// 算法语义（对应架构设计文档 §3.2）：
/// - 从 `target_branch` 开始，`upper_bound = None`（目标分支自身消息无序号上限）；
/// - 沿着 `parent_branch` 逐级向上回溯，每向上一步将上限收敛为 `min(upper_bound, fork_seq)`；
/// - 通过 `visited` 集合防止极端脏数据成环导致死循环。
pub fn compute_branch_ancestor_segments(
    branches: &HashMap<String, SessionBranchMeta>,
    target_branch: &str,
) -> Vec<BranchAncestorSegment> {
    let mut segments = Vec::new();
    let mut visited = HashSet::new();
    let mut cur_branch = normalize_branch_name(target_branch).to_string();
    let mut upper_bound: Option<i64> = None;

    while visited.insert(cur_branch.clone()) {
        segments.push(BranchAncestorSegment {
            branch_name: cur_branch.clone(),
            max_seq_inclusive: upper_bound,
        });

        let Some(meta) = branches.get(&cur_branch) else {
            break;
        };
        let Some(parent) = meta
            .parent_branch
            .as_deref()
            .map(normalize_branch_name)
            .filter(|p| *p != cur_branch)
        else {
            break;
        };

        // 向上回溯时取更严格的截断上限，避免孙分支越过父分支的分叉点看到祖父分支的后续消息
        upper_bound = match (upper_bound, meta.fork_seq) {
            (Some(u), Some(f)) => Some(u.min(f)),
            (None, Some(f)) => Some(f),
            (u, None) => u,
        };
        cur_branch = parent.to_string();
    }

    segments
}

/// 从数据库加载会话分支拓扑，计算指定分支的祖先链可见区间（connection 版本）
pub(super) fn resolve_branch_ancestor_segments_in(
    conn: &Connection,
    session_id: &str,
    branch_name: &str,
) -> Result<Vec<BranchAncestorSegment>, String> {
    let list = list_session_branches_in(conn, session_id)?;
    let map: HashMap<String, SessionBranchMeta> = list
        .into_iter()
        .map(|meta| (meta.branch_name.clone(), meta))
        .collect();
    Ok(compute_branch_ancestor_segments(&map, branch_name))
}

/// 解析会话当前活跃分支及其祖先链可见区间（connection 版本）
pub(super) fn resolve_current_branch_ancestor_segments_in(
    conn: &Connection,
    session_id: &str,
) -> Result<(String, Vec<BranchAncestorSegment>), String> {
    let current_branch = get_current_branch_in(conn, session_id)?;
    let segments = resolve_branch_ancestor_segments_in(conn, session_id, &current_branch)?;
    Ok((current_branch, segments))
}

/// 将祖先链区间列表拼装为参数化 SQL `WHERE` 子句与绑定参数值列表。
///
/// 示例（`start_param_index = 3`）：
/// - 输入：`[(feat-a-sub, None), (feat-a, Some(7)), (main, Some(4))]`
/// - 输出 SQL：`((branch_name = ?3) OR (branch_name = ?4 AND seq <= ?5) OR (branch_name = ?6 AND seq <= ?7))`
/// - 输出参数：`["feat-a-sub", "feat-a", 7, "main", 4]`
///
/// 配合联合索引 `idx_session_messages_branch_seq(session_id, branch_name, seq)`，
/// 每个 `OR` 子项均可命中索引范围扫描。
pub(super) fn build_branch_filter_sql(
    segments: &[BranchAncestorSegment],
    start_param_index: usize,
) -> (String, Vec<Value>) {
    if segments.is_empty() {
        return ("(1 = 0)".to_string(), Vec::new());
    }

    let mut clauses = Vec::with_capacity(segments.len());
    let mut values = Vec::with_capacity(segments.len() * 2);
    let mut idx = start_param_index;

    for seg in segments {
        if let Some(max_seq) = seg.max_seq_inclusive {
            clauses.push(format!("(branch_name = ?{} AND seq <= ?{})", idx, idx + 1));
            values.push(Value::Text(seg.branch_name.clone()));
            values.push(Value::Integer(max_seq));
            idx += 2;
        } else {
            clauses.push(format!("(branch_name = ?{})", idx));
            values.push(Value::Text(seg.branch_name.clone()));
            idx += 1;
        }
    }

    (format!("({})", clauses.join(" OR ")), values)
}

/// 写入或更新指定分支的 AI 记忆（connection 版本）
///
/// 写入 `session_branch_memory(session_id, branch_name, memory_json, updated_at)`；
/// 当 `branch_name == "main"` 时，同步镜像写入旧表 `session_memory` 以保持向后兼容。
pub(super) fn upsert_branch_memory_in(
    conn: &Connection,
    session_id: &str,
    branch_name: &str,
    memory: &SessionMemory,
    updated_at: u64,
) -> Result<(), String> {
    let normalized = normalize_branch_name(branch_name);
    let memory_json = serde_json::to_string(memory).map_err(|e| e.to_string())?;
    conn.execute(
        "INSERT INTO session_branch_memory(session_id, branch_name, memory_json, updated_at)
         VALUES(?1, ?2, ?3, ?4)
         ON CONFLICT(session_id, branch_name) DO UPDATE SET
            memory_json = excluded.memory_json,
            updated_at = excluded.updated_at",
        params![session_id, normalized, memory_json, updated_at as i64],
    )
    .map_err(|e| e.to_string())?;

    if normalized == DEFAULT_BRANCH_NAME {
        conn.execute(
            "INSERT INTO session_memory(session_id, memory_json) VALUES(?1, ?2)
             ON CONFLICT(session_id) DO UPDATE SET memory_json = excluded.memory_json",
            params![session_id, memory_json],
        )
        .map_err(|e| e.to_string())?;
    }

    Ok(())
}

/// 写入或更新指定分支的 AI 记忆
pub fn upsert_branch_memory(
    session_id: &str,
    branch_name: &str,
    memory: &SessionMemory,
    updated_at: u64,
) -> Result<(), String> {
    crate::infra::db::with_transaction(|tx| {
        upsert_branch_memory_in(tx, session_id, branch_name, memory, updated_at)
    })
}

/// 读取指定分支的原始 `memory_json`（connection 版本）
///
/// 读取优先级：
/// 1. `session_branch_memory(session_id, branch_name)`（主存储）
/// 2. 若未命中且 `branch_name == "main"`，回退读取旧表 `session_memory(session_id)`（兼容老数据）
pub(super) fn load_branch_memory_json_in(
    conn: &Connection,
    session_id: &str,
    branch_name: &str,
) -> Result<Option<String>, String> {
    let normalized = normalize_branch_name(branch_name);
    let branch_json: Option<String> = conn
        .query_row(
            "SELECT sbm.memory_json
             FROM session_branch_memory sbm
             JOIN sessions s ON s.id = sbm.session_id
             WHERE sbm.session_id = ?1
               AND sbm.branch_name = ?2
               AND s.deleted_at IS NULL",
            params![session_id, normalized],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| e.to_string())?;

    if branch_json.is_some() || normalized != DEFAULT_BRANCH_NAME {
        return Ok(branch_json);
    }

    conn.query_row(
        "SELECT sm.memory_json
         FROM session_memory sm
         JOIN sessions s ON s.id = sm.session_id
         WHERE sm.session_id = ?1 AND s.deleted_at IS NULL",
        [session_id],
        |row| row.get(0),
    )
    .optional()
    .map_err(|e| e.to_string())
}

/// 深拷贝源分支的 AI 记忆到目标分支（用于从当前最新状态分叉）
///
/// 返回 `Ok(true)` 表示已拷贝，返回 `Ok(false)` 表示源分支尚无持久化记忆。
pub(super) fn copy_branch_memory_in(
    conn: &Connection,
    session_id: &str,
    from_branch: &str,
    to_branch: &str,
    now: u64,
) -> Result<bool, String> {
    let Some(json) = load_branch_memory_json_in(conn, session_id, from_branch)? else {
        return Ok(false);
    };
    let target = normalize_branch_name(to_branch);
    conn.execute(
        "INSERT INTO session_branch_memory(session_id, branch_name, memory_json, updated_at)
         VALUES(?1, ?2, ?3, ?4)
         ON CONFLICT(session_id, branch_name) DO UPDATE SET
            memory_json = excluded.memory_json,
            updated_at = excluded.updated_at",
        params![session_id, target, json, now as i64],
    )
    .map_err(|e| e.to_string())?;
    Ok(true)
}

/// 深拷贝源分支的 AI 记忆到目标分支
pub fn copy_branch_memory(
    session_id: &str,
    from_branch: &str,
    to_branch: &str,
    now: u64,
) -> Result<bool, String> {
    crate::infra::db::with_transaction(|tx| {
        copy_branch_memory_in(tx, session_id, from_branch, to_branch, now)
    })
}
