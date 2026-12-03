//! SQLite-backed storage for session-scoped binary/text resources.

use rusqlite::{params, OptionalExtension};
use std::path::Path;

use crate::infra::types::models::{Task, TodoGroup, TodoStatus};

/// 当前时间戳（**毫秒**，Unix epoch）——全项目 DB 时间戳统一毫秒口径（v16 起）。
fn now_ts() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn basename(value: &str) -> String {
    Path::new(value)
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| value.to_string())
}

fn ensure_session_record(session_id: &str) -> Result<(), String> {
    crate::core::session::repository::ensure_session_exists(
        session_id,
        Some("Session resources"),
        now_ts(),
    )
}

pub fn save_attachment(
    session_id: &str,
    filename: &str,
    media_type: &str,
    data: &[u8],
) -> Result<(), String> {
    ensure_session_record(session_id)?;
    crate::infra::db::with_connection(|conn| {
        conn.execute(
            "INSERT INTO session_attachments(filename, session_id, media_type, data, created_at)
             VALUES(?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(filename) DO UPDATE SET
                session_id = excluded.session_id,
                media_type = excluded.media_type,
                data = excluded.data",
            params![filename, session_id, media_type, data, now_ts() as i64],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    })
}

pub fn load_attachment(filename: &str) -> Result<Option<(String, Vec<u8>)>, String> {
    crate::infra::db::load_attachment_bytes(filename)
}

/// 校验自定义协议 / 工具传入的附件名是否安全：非空、不含路径分隔符与 `..`。
///
/// `jarvis-attachment` 协议把 URL 路径直接当附件名查库，这里是唯一的入口闸门；
/// 抽成纯函数以便单测锁住（路径穿越类问题一旦回归就是任意读取）。
pub fn is_safe_attachment_name(name: &str) -> bool {
    !name.is_empty() && !name.contains("..") && !name.contains('/') && !name.contains('\\')
}

/// 按当前会话 ID 严格校验并读取附件元信息（防止跨会话越权访问）
pub fn load_session_attachment_meta(
    session_id: &str,
    filename: &str,
) -> Result<Option<(String, String)>, String> {
    let filename = basename(filename);
    crate::infra::db::with_read_connection(|conn| {
        query_session_attachment_meta(conn, session_id, &filename)
    })
}

/// `load_session_attachment_meta` 的纯 SQL 部分（接收连接，便于内存库单测）
fn query_session_attachment_meta(
    conn: &rusqlite::Connection,
    session_id: &str,
    filename: &str,
) -> Result<Option<(String, String)>, String> {
    conn.query_row(
        "SELECT filename, media_type FROM session_attachments WHERE session_id = ?1 AND filename = ?2",
        params![session_id, filename],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
    )
    .optional()
    .map_err(|e| e.to_string())
}

/// 列出指定会话内的全部附件 `(filename, media_type)`（按创建时间升序）
pub fn list_session_attachments(session_id: &str) -> Result<Vec<(String, String)>, String> {
    crate::infra::db::with_read_connection(|conn| query_session_attachments(conn, session_id))
}

/// `list_session_attachments` 的纯 SQL 部分（接收连接，便于内存库单测）
fn query_session_attachments(
    conn: &rusqlite::Connection,
    session_id: &str,
) -> Result<Vec<(String, String)>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT filename, media_type FROM session_attachments WHERE session_id = ?1 ORDER BY created_at ASC",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([session_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row.map_err(|e| e.to_string())?);
    }
    Ok(out)
}

pub fn delete_attachment(filename: &str) -> Result<(), String> {
    let filename = basename(filename);
    crate::infra::db::with_connection(|conn| {
        conn.execute(
            "DELETE FROM session_attachments WHERE filename = ?1",
            [filename],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    })
}

// ---------------------------------------------------------------------------
// 会话待办组（session_todo_groups，schema v33）
// ---------------------------------------------------------------------------

/// 判断一组待办是否还需要落库：组内**仍有未完成条目**（pending 或 in_progress）。
///
/// 写入口径的单位是「组」而不是「条目」：只要组里还有一条没干完，就把**整组**
/// （含组内已完成的条目）存下来，这样恢复后 done/total 进度不会失真；
/// 整组条目全部完成时不再写入，会话恢复时它自然就不出现了，等于自动消失。
fn todo_group_needs_persist(group: &TodoGroup) -> bool {
    group
        .items
        .iter()
        .any(|item| item.status != TodoStatus::Completed)
}

/// `save_todo_groups` 的纯 SQL 部分（接收连接，便于内存库单测）。
///
/// 调用方必须提供事务上下文（`&Transaction` 会解引用成 `&Connection`）：
/// 先删掉该会话的全部旧组，再插入本轮仍需保留的组，属于**全量替换**语义。
/// 为什么不能只做 UPSERT：只 upsert 的话，上一轮存在、本轮已经整组完成的组
/// 会永远留在库里，恢复时又冒出来。
fn replace_todo_groups_in(
    conn: &rusqlite::Connection,
    session_id: &str,
    groups: &[TodoGroup],
) -> Result<(), String> {
    conn.execute(
        "DELETE FROM session_todo_groups WHERE session_id = ?1",
        [session_id],
    )
    .map_err(|e| e.to_string())?;

    // 同一次保存内所有组共用一个时间戳；组间先后顺序靠插入顺序（rowid）保证
    let now = now_ts() as i64;
    for group in groups {
        if !todo_group_needs_persist(group) {
            continue; // 整组已完成：本轮不写入（等于从库里消失）
        }
        // 序列化**整组**（含已完成条目）：进度信息必须完整，恢复后端上 done/total 才对得上
        let group_json = serde_json::to_string(group).map_err(|e| e.to_string())?;
        conn.execute(
            "INSERT INTO session_todo_groups(session_id, group_id, group_json, updated_at)
             VALUES(?1, ?2, ?3, ?4)
             ON CONFLICT(session_id, group_id) DO UPDATE SET
                group_json = excluded.group_json,
                updated_at = excluded.updated_at",
            params![session_id, group.id, group_json, now],
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// 全量覆盖写入某会话的待办组。
///
/// `groups` 是会话当前内存里的全部组；其中整组已完成的组不会被写库（见
/// `todo_group_needs_persist`）。`plan:` 前缀的组由上层决定是否传入——
/// 仓储层不识别 "plan" 语义，避免把编排概念渗进持久层。
pub fn save_todo_groups(session_id: &str, groups: &[TodoGroup]) -> Result<(), String> {
    ensure_session_record(session_id)?;
    crate::infra::db::with_transaction(|tx| replace_todo_groups_in(tx, session_id, groups))
}

/// 读取某会话持久化的待办组（按写入时间升序，同批写入按插入顺序）。
///
/// 单行 JSON 解析失败不中断整体恢复：打印告警后跳过该组，剩下能用的照常返回——
/// 一条脏数据不该让整个会话的待办面板变成空白+报错。
pub fn load_todo_groups(session_id: &str) -> Result<Vec<TodoGroup>, String> {
    crate::infra::db::with_read_connection(|conn| query_todo_groups(conn, session_id))
}

/// `load_todo_groups` 的纯 SQL 部分（接收连接，便于内存库单测）。
fn query_todo_groups(
    conn: &rusqlite::Connection,
    session_id: &str,
) -> Result<Vec<TodoGroup>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT group_id, group_json FROM session_todo_groups WHERE session_id = ?1 \
             ORDER BY updated_at ASC, rowid ASC",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([session_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(|e| e.to_string())?;

    let mut groups = Vec::new();
    for row in rows {
        let (group_id, group_json) = row.map_err(|e| e.to_string())?;
        match serde_json::from_str::<TodoGroup>(&group_json) {
            Ok(group) => groups.push(group),
            Err(err) => eprintln!(
                "[TODO] 会话 {} 的待办组 {} 反序列化失败，已跳过: {}",
                session_id, group_id, err
            ),
        }
    }
    Ok(groups)
}

pub fn save_transcript(
    session_id: &str,
    filename: &str,
    content: &str,
    created_at: u64,
) -> Result<String, String> {
    ensure_session_record(session_id)?;
    let id = format!("transcript_{}_{}", session_id, created_at);
    crate::infra::db::with_connection(|conn| {
        conn.execute(
            "INSERT INTO session_transcripts(id, session_id, filename, content, created_at)
             VALUES(?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(session_id, filename) DO UPDATE SET
                content = excluded.content,
                created_at = excluded.created_at",
            params![id, session_id, filename, content, created_at as i64],
        )
        .map_err(|e| e.to_string())?;
        Ok(format!(
            "sqlite://session/{}/transcripts/{}",
            session_id, filename
        ))
    })
}

pub fn save_task(session_id: &str, task: &Task) -> Result<(), String> {
    ensure_session_record(session_id)?;
    let task_json = serde_json::to_string(task).map_err(|e| e.to_string())?;
    crate::infra::db::with_connection(|conn| {
        conn.execute(
            "INSERT INTO session_tasks(session_id, task_id, task_json, updated_at)
             VALUES(?1, ?2, ?3, ?4)
             ON CONFLICT(session_id, task_id) DO UPDATE SET
                task_json = excluded.task_json,
                updated_at = excluded.updated_at",
            params![session_id, task.id as i64, task_json, now_ts() as i64],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    })
}

/// 原子分配 ID 并保存任务：在同一 DB 连接内完成 max_id 查询 + insert
pub fn save_task_with_auto_id(session_id: &str, task: &Task) -> Result<Task, String> {
    ensure_session_record(session_id)?;
    let mut task = task.clone();
    crate::infra::db::with_connection(|conn| {
        let next_id: i64 = conn
            .query_row(
                "SELECT COALESCE(MAX(task_id), 0) + 1 FROM session_tasks WHERE session_id = ?1",
                [session_id],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())?;
        task.id = next_id as i32;
        let task_json = serde_json::to_string(&task).map_err(|e| e.to_string())?;
        conn.execute(
            "INSERT INTO session_tasks(session_id, task_id, task_json, updated_at)
             VALUES(?1, ?2, ?3, ?4)",
            rusqlite::params![session_id, next_id, task_json, now_ts() as i64],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    })?;
    Ok(task)
}

pub fn load_task(session_id: &str, task_id: i32) -> Result<Option<Task>, String> {
    crate::infra::db::with_read_connection(|conn| {
        conn.query_row(
            "SELECT task_json FROM session_tasks WHERE session_id = ?1 AND task_id = ?2",
            params![session_id, task_id as i64],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(|e| e.to_string())?
        .map(|json| serde_json::from_str(&json).map_err(|e| e.to_string()))
        .transpose()
    })
}

pub fn list_tasks(session_id: &str) -> Result<Vec<Task>, String> {
    crate::infra::db::with_read_connection(|conn| {
        let mut stmt = conn
            .prepare("SELECT task_json FROM session_tasks WHERE session_id = ?1 ORDER BY task_id")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([session_id], |row| row.get::<_, String>(0))
            .map_err(|e| e.to_string())?;

        let mut tasks = Vec::new();
        for row in rows {
            let json = row.map_err(|e| e.to_string())?;
            tasks.push(serde_json::from_str(&json).map_err(|e| e.to_string())?);
        }
        Ok(tasks)
    })
}

pub fn delete_task(session_id: &str, task_id: i32) -> Result<(), String> {
    crate::infra::db::with_connection(|conn| {
        conn.execute(
            "DELETE FROM session_tasks WHERE session_id = ?1 AND task_id = ?2",
            params![session_id, task_id as i64],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    })
}

pub fn max_task_id(session_id: &str) -> Result<i32, String> {
    crate::infra::db::with_read_connection(|conn| {
        conn.query_row(
            "SELECT COALESCE(MAX(task_id), 0) FROM session_tasks WHERE session_id = ?1",
            [session_id],
            |row| row.get::<_, i64>(0),
        )
        .map(|value| value as i32)
        .map_err(|e| e.to_string())
    })
}

#[cfg(test)]
mod attachment_isolation_tests {
    //! 会话附件隔离：`ViewSessionImage` 只能看到**当前会话**的图片，跨会话必须查不到。

    use super::*;
    use rusqlite::Connection;

    fn conn_with_two_sessions() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        crate::infra::db::schema::init_schema(&conn).expect("建表");
        for sid in ["sess_a", "sess_b"] {
            conn.execute(
                "INSERT INTO sessions(id, title, created_at, updated_at, message_count) \
                 VALUES(?1, 't', 0, 0, 0)",
                params![sid],
            )
            .unwrap();
        }
        let insert = |filename: &str, session: &str, media: &str, ts: i64| {
            conn.execute(
                "INSERT INTO session_attachments(filename, session_id, media_type, data, created_at) \
                 VALUES(?1, ?2, ?3, x'00', ?4)",
                params![filename, session, media, ts],
            )
            .unwrap();
        };
        insert("a_1.png", "sess_a", "image/png", 1);
        insert("a_2.jpg", "sess_a", "image/jpeg", 2);
        insert("b_1.png", "sess_b", "image/png", 3);
        conn
    }

    #[test]
    fn meta_lookup_is_scoped_to_the_given_session() {
        let conn = conn_with_two_sessions();
        // 本会话的图查得到
        let own = query_session_attachment_meta(&conn, "sess_a", "a_1.png").unwrap();
        assert_eq!(own, Some(("a_1.png".to_string(), "image/png".to_string())));
        // 别的会话的图：文件名真实存在，但会话不匹配 → 必须查不到
        let foreign = query_session_attachment_meta(&conn, "sess_a", "b_1.png").unwrap();
        assert_eq!(foreign, None, "不得跨会话读取附件");
        // 不存在的文件名同样为 None
        assert_eq!(
            query_session_attachment_meta(&conn, "sess_a", "nope.png").unwrap(),
            None
        );
    }

    #[test]
    fn listing_only_returns_the_given_sessions_attachments_in_order() {
        let conn = conn_with_two_sessions();
        let a = query_session_attachments(&conn, "sess_a").unwrap();
        assert_eq!(
            a,
            vec![
                ("a_1.png".to_string(), "image/png".to_string()),
                ("a_2.jpg".to_string(), "image/jpeg".to_string()),
            ]
        );
        let b = query_session_attachments(&conn, "sess_b").unwrap();
        assert_eq!(b.len(), 1);
        assert!(query_session_attachments(&conn, "sess_none")
            .unwrap()
            .is_empty());
    }

    #[test]
    fn attachment_name_validation_rejects_path_traversal() {
        assert!(is_safe_attachment_name("45dc870d_148726fc.jpg"));
        assert!(!is_safe_attachment_name(""));
        assert!(!is_safe_attachment_name("../secret.db"));
        assert!(!is_safe_attachment_name("a/b.png"));
        assert!(!is_safe_attachment_name("a\\b.png"));
        assert!(!is_safe_attachment_name(".."));
    }
}

#[cfg(test)]
mod todo_group_persistence_tests {
    //! 待办组持久化口径：整组完成不落库、混合状态整组落库（含已完成条目）、
    //! 重复保存为全量替换、脏行跳过。
    //!
    //! 全部跑内存库（直接调纯 SQL 函数），不依赖全局 DB 初始化。

    use super::*;
    use crate::infra::types::models::TodoItem;
    use rusqlite::Connection;

    const SID: &str = "sess_todo";

    fn item(id: &str, status: TodoStatus) -> TodoItem {
        TodoItem {
            id: id.to_string(),
            content: format!("{} 的内容", id),
            active_form: format!("正在处理 {}", id),
            status,
            progress: None,
        }
    }

    /// 造一组：条目 id 形如 `{group_id}:{idx}`
    fn group(group_id: &str, statuses: &[TodoStatus]) -> TodoGroup {
        TodoGroup {
            id: group_id.to_string(),
            items: statuses
                .iter()
                .enumerate()
                .map(|(idx, status)| item(&format!("{}:{}", group_id, idx), status.clone()))
                .collect(),
        }
    }

    fn conn_with_session() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        crate::infra::db::schema::init_schema(&conn).expect("建表");
        conn.execute(
            "INSERT INTO sessions(id, title, created_at, updated_at, message_count) \
             VALUES(?1, '待办会话', 0, 0, 0)",
            params![SID],
        )
        .unwrap();
        conn
    }

    /// 以事务形状调纯 SQL 写入口（与 `save_todo_groups` 内部一致）
    fn save(conn: &mut Connection, groups: &[TodoGroup]) {
        let tx = conn.transaction().unwrap();
        replace_todo_groups_in(&tx, SID, groups).unwrap();
        tx.commit().unwrap();
    }

    fn row_count(conn: &Connection) -> i64 {
        conn.query_row(
            "SELECT count(*) FROM session_todo_groups WHERE session_id = ?1",
            params![SID],
            |r| r.get(0),
        )
        .unwrap()
    }

    /// 整组条目全部 completed → 一行都不写（等于自动消失）。
    #[test]
    fn fully_completed_group_is_not_persisted() {
        let mut conn = conn_with_session();
        save(
            &mut conn,
            &[group(
                "g_done",
                &[TodoStatus::Completed, TodoStatus::Completed],
            )],
        );

        assert_eq!(row_count(&conn), 0, "整组完成不得落库");
        assert!(query_todo_groups(&conn, SID).unwrap().is_empty());
        // 空组（没有条目）同样没必要落库
        assert!(!todo_group_needs_persist(&group("g_empty", &[])));
    }

    /// 混合状态整组落库，且**已完成条目也要在**（否则恢复后 done/total 失真）。
    #[test]
    fn mixed_group_is_persisted_with_completed_items() {
        let mut conn = conn_with_session();
        let mixed = group(
            "g_mix",
            &[
                TodoStatus::Completed,
                TodoStatus::InProgress,
                TodoStatus::Pending,
            ],
        );
        save(&mut conn, std::slice::from_ref(&mixed));

        assert_eq!(row_count(&conn), 1);
        let loaded = query_todo_groups(&conn, SID).unwrap();
        assert_eq!(loaded, vec![mixed], "必须整组存取，字段一一相等");

        let done = loaded[0]
            .items
            .iter()
            .filter(|i| i.status == TodoStatus::Completed)
            .count();
        assert_eq!(done, 1, "已完成的条目必须保留，进度才不失真");
        assert_eq!(loaded[0].items.len(), 3, "总数必须是 3（done/total 分母）");
    }

    /// 重复保存是全量替换：上一轮还在、本轮已整组完成的旧组必须从库里消失。
    #[test]
    fn repeated_save_replaces_all_previous_groups() {
        let mut conn = conn_with_session();
        save(
            &mut conn,
            &[
                group("g_old", &[TodoStatus::InProgress]),
                group("g_keep", &[TodoStatus::Pending]),
            ],
        );
        assert_eq!(row_count(&conn), 2);

        // 第二轮：g_old 整组完成（不再写），g_keep 仍在进行，新增 g_new
        save(
            &mut conn,
            &[
                group("g_old", &[TodoStatus::Completed]),
                group("g_keep", &[TodoStatus::InProgress]),
                group("g_new", &[TodoStatus::Pending]),
            ],
        );

        let ids: Vec<String> = query_todo_groups(&conn, SID)
            .unwrap()
            .into_iter()
            .map(|g| g.id)
            .collect();
        assert_eq!(
            ids,
            vec!["g_keep".to_string(), "g_new".to_string()],
            "旧的全量替换 + 插入顺序保持"
        );

        // 同一组重复写：主键冲突走 UPSERT，不得堆出第二行
        save(&mut conn, &[group("g_keep", &[TodoStatus::Pending])]);
        assert_eq!(row_count(&conn), 1);
        assert_eq!(
            query_todo_groups(&conn, SID).unwrap()[0].items[0].status,
            TodoStatus::Pending,
            "同组覆写后内容应是最新一份"
        );
    }

    /// 单行脏数据只跳过自身，不拖垮整次恢复。
    #[test]
    fn corrupt_row_is_skipped_without_failing_the_load() {
        let mut conn = conn_with_session();
        save(&mut conn, &[group("g_good", &[TodoStatus::InProgress])]);
        conn.execute(
            "INSERT INTO session_todo_groups(session_id, group_id, group_json, updated_at) \
             VALUES(?1, 'g_bad', '{\"id\":不合法 JSON', 1)",
            params![SID],
        )
        .unwrap();

        let loaded = query_todo_groups(&conn, SID).unwrap();
        assert_eq!(loaded.len(), 1, "脏行必须被跳过");
        assert_eq!(loaded[0].id, "g_good");
    }

    /// 会话隔离：别的会话的待办不得被读到。
    #[test]
    fn loading_is_scoped_to_the_given_session() {
        let mut conn = conn_with_session();
        conn.execute(
            "INSERT INTO sessions(id, title, created_at, updated_at, message_count) \
             VALUES('sess_other', '别的会话', 0, 0, 0)",
            [],
        )
        .unwrap();
        save(&mut conn, &[group("g_mine", &[TodoStatus::Pending])]);
        conn.execute(
            "INSERT INTO session_todo_groups(session_id, group_id, group_json, updated_at) \
             VALUES('sess_other', 'g_other', '{\"id\":\"g_other\",\"items\":[]}', 2)",
            [],
        )
        .unwrap();

        let loaded = query_todo_groups(&conn, SID).unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].id, "g_mine");
    }
}
