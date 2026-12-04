//! # draft_media.rs — 输入框未发送媒体草稿的独立磁盘缓存
//!
//! 将各会话（以及尚未落库的新建对话 `__new__`）在输入框中暂存但尚未发送的图片/视频草稿，
//! 以二进制文件 + 轻量清单的方式独立存储在 `<agent_home>/cache/draft_media/<draft_key>/`，
//! 既支持切换对话零丢失与跨重启恢复，又不污染 `app-config.json` 或 `jarvis.sqlite3`。
//!
//! ## Key Exports
//! - `DraftMediaItem`: 前后端共用的草稿附件传输模型（经 ts-rs 导出）
//! - `load_draft_media()` / `save_draft_media_item()` / `delete_draft_media_item()` / `clear_draft_media()`: 草稿附件增删改查
//! - `cleanup_orphan_draft_media()`: 启动后台清理已彻底删除会话的孤儿草稿与过期 `__new__` 草稿
//!
//! ## Dependencies
//! - Internal: `crate::infra::config::data_paths`, `crate::infra::db`
//! - External: `base64`, `serde`, `serde_json`, `ts_rs`
//!
//! ## Constraints
//! - `draft_key` 与附件 `id` 均经过严格字符白名单校验，禁止路径穿越
//! - `manifest.json` 与二进制附件均采用临时文件 + `rename` 原子写入，并经进程内互斥锁串行化

use base64::Engine;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex as StdMutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

/// 未落库新会话草稿的保留键（与前端 `TerminalInput.vue` 的 `NEW_SESSION_DRAFT_KEY` 保持一致）
pub const NEW_SESSION_DRAFT_KEY: &str = "__new__";
/// 单会话最多暂存的草稿附件数量
pub const MAX_ITEMS_PER_DRAFT: usize = 20;
/// 单个草稿图片二进制上限（10 MB，防止异常大图撑爆本地缓存目录）
pub const MAX_DRAFT_MEDIA_BYTES: usize = 10 * 1024 * 1024;
/// `__new__` 未发送草稿的默认过期时间（7 天）
pub const NEW_SESSION_DRAFT_TTL_MS: u64 = 7 * 24 * 60 * 60 * 1000;

const MANIFEST_VERSION: u32 = 1;
const MANIFEST_FILE_NAME: &str = "manifest.json";
const DRAFT_MEDIA_SUBDIR: &str = "draft_media";

/// 进程级文件读写串行锁，防止用户快速连贴多张图片时并发写 `manifest.json` 互相覆盖
fn draft_io_lock() -> &'static StdMutex<()> {
    static LOCK: OnceLock<StdMutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| StdMutex::new(()))
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// 草稿媒体缓存根目录：`<agent_home>/cache/draft_media`
pub fn draft_media_root() -> PathBuf {
    crate::infra::config::data_paths::cache_dir().join(DRAFT_MEDIA_SUBDIR)
}

/// 前后端共用的输入框草稿附件模型
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
#[ts(rename_all = "camelCase")]
pub struct DraftMediaItem {
    /// 附件唯一标识（仅允许字母/数字/`_`/`-`，同时作为本地缓存文件主干名）
    pub id: String,
    /// 原始磁盘路径或剪贴板虚拟文件名（如 `粘贴图片-092512.png`）
    pub path: String,
    /// 附件类型：`"image"` 或 `"video"`
    pub media_type: String,
    /// 图片 Data URL（如 `data:image/jpeg;base64,...`）；视频占位条目为空字符串
    #[serde(default)]
    pub base64: String,
    /// 原始图片宽度（像素，仅展示 tooltip）
    #[ts(optional = nullable)]
    pub natural_width: Option<u32>,
    /// 原始图片高度（像素，仅展示 tooltip）
    #[ts(optional = nullable)]
    pub natural_height: Option<u32>,
    /// 压缩后图片宽度（像素）
    #[ts(optional = nullable)]
    pub compressed_width: Option<u32>,
    /// 压缩后图片高度（像素）
    #[ts(optional = nullable)]
    pub compressed_height: Option<u32>,
}

/// 落在 `<draft_key>/manifest.json` 中的轻量元数据条目（不含图片二进制）
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
struct DraftMediaManifestEntry {
    id: String,
    path: String,
    media_type: String,
    mime_type: Option<String>,
    file_name: Option<String>,
    natural_width: Option<u32>,
    natural_height: Option<u32>,
    compressed_width: Option<u32>,
    compressed_height: Option<u32>,
    created_at: u64,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
struct DraftMediaManifest {
    version: u32,
    updated_at: u64,
    items: Vec<DraftMediaManifestEntry>,
}

/// 白名单校验草稿目录键与附件 ID，杜绝 `../` 路径穿越与非法文件名
pub fn is_safe_identifier(raw: &str) -> bool {
    !raw.is_empty()
        && raw.len() <= 128
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn validate_key(draft_key: &str) -> Result<(), String> {
    if !is_safe_identifier(draft_key) {
        return Err(format!("非法的草稿会话标识: {}", draft_key));
    }
    Ok(())
}

fn validate_item_id(id: &str) -> Result<(), String> {
    if !is_safe_identifier(id) {
        return Err(format!("非法的草稿附件 ID: {}", id));
    }
    Ok(())
}

fn mime_to_ext(mime: &str) -> &'static str {
    match mime.to_ascii_lowercase().as_str() {
        "image/jpeg" | "image/jpg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        _ => "png",
    }
}

/// 解析 `data:<mime>;base64,<payload>`（或容错纯 base64）为 `(mime_type, raw_bytes)`
fn decode_image_data_url(raw: &str) -> Result<(String, Vec<u8>), String> {
    let trimmed = raw.trim();
    let (mime, b64_payload) = if let Some(rest) = trimmed.strip_prefix("data:") {
        let Some((header, payload)) = rest.split_once(',') else {
            return Err("图片 Data URL 格式无效（缺少逗号分隔符）".to_string());
        };
        let mime = header
            .split(';')
            .next()
            .map(str::trim)
            .filter(|s| s.starts_with("image/"))
            .unwrap_or("image/png")
            .to_string();
        (mime, payload.trim())
    } else {
        ("image/png".to_string(), trimmed)
    };

    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64_payload)
        .map_err(|e| format!("解码草稿图片 base64 失败: {}", e))?;
    if bytes.is_empty() {
        return Err("草稿图片内容为空".to_string());
    }
    if bytes.len() > MAX_DRAFT_MEDIA_BYTES {
        return Err(format!(
            "单张草稿图片超过上限（{} MB），已跳过落盘",
            MAX_DRAFT_MEDIA_BYTES / (1024 * 1024)
        ));
    }
    Ok((mime, bytes))
}

/// 原子写文件（先写同目录 `.tmp`，再 `rename` 替换目标，防止进程中断留下半截文件）
fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建草稿缓存目录失败: {}", e))?;
    }
    let tmp = path.with_extension(format!(
        "{}.tmp",
        path.extension().and_then(|s| s.to_str()).unwrap_or("bin")
    ));
    fs::write(&tmp, bytes).map_err(|e| format!("写入草稿缓存临时文件失败: {}", e))?;
    // Windows 下若目标已存在，std::fs::rename 在部分场景可能因占用/覆盖失败，先删再移兜底
    if let Err(rename_err) = fs::rename(&tmp, path) {
        if path.exists() {
            let _ = fs::remove_file(path);
            fs::rename(&tmp, path).map_err(|e| format!("落盘草稿缓存文件失败: {}", e))?;
        } else {
            let _ = fs::remove_file(&tmp);
            return Err(format!("落盘草稿缓存文件失败: {}", rename_err));
        }
    }
    Ok(())
}

fn read_manifest(session_dir: &Path) -> Option<DraftMediaManifest> {
    let manifest_path = session_dir.join(MANIFEST_FILE_NAME);
    let content = fs::read_to_string(manifest_path).ok()?;
    serde_json::from_str::<DraftMediaManifest>(&content).ok()
}

fn write_manifest(session_dir: &Path, manifest: &DraftMediaManifest) -> Result<(), String> {
    let json =
        serde_json::to_vec_pretty(manifest).map_err(|e| format!("序列化草稿清单失败: {}", e))?;
    atomic_write(&session_dir.join(MANIFEST_FILE_NAME), &json)
}

/// 读取指定会话的草稿附件列表（默认目录）
pub fn load_draft_media(draft_key: &str) -> Result<Vec<DraftMediaItem>, String> {
    load_draft_media_in(&draft_media_root(), draft_key)
}

/// 读取指定会话的草稿附件列表（可注入根目录，便于单元测试）
pub(crate) fn load_draft_media_in(
    root: &Path,
    draft_key: &str,
) -> Result<Vec<DraftMediaItem>, String> {
    validate_key(draft_key)?;
    let _guard = draft_io_lock()
        .lock()
        .map_err(|_| "草稿缓存锁已损坏".to_string())?;

    let session_dir = root.join(draft_key);
    let Some(manifest) = read_manifest(&session_dir) else {
        return Ok(Vec::new());
    };

    let mut result = Vec::with_capacity(manifest.items.len());
    for entry in manifest.items {
        if !is_safe_identifier(&entry.id) {
            continue;
        }
        let base64_data_url = if entry.media_type == "image" {
            let Some(file_name) = entry.file_name.as_deref() else {
                continue;
            };
            // 防御清单被外部篡改带入子路径
            if Path::new(file_name).components().count() != 1 {
                continue;
            }
            let Ok(bytes) = fs::read(session_dir.join(file_name)) else {
                // 个别图片文件意外缺失时跳过该条，不拖垮同一会话其他正常草稿
                continue;
            };
            let mime = entry.mime_type.as_deref().unwrap_or("image/png");
            format!(
                "data:{};base64,{}",
                mime,
                base64::engine::general_purpose::STANDARD.encode(bytes)
            )
        } else {
            String::new()
        };

        result.push(DraftMediaItem {
            id: entry.id,
            path: entry.path,
            media_type: entry.media_type,
            base64: base64_data_url,
            natural_width: entry.natural_width,
            natural_height: entry.natural_height,
            compressed_width: entry.compressed_width,
            compressed_height: entry.compressed_height,
        });
    }

    Ok(result)
}

/// 增量保存单条草稿附件（默认目录）
pub fn save_draft_media_item(draft_key: &str, item: &DraftMediaItem) -> Result<(), String> {
    save_draft_media_item_in(&draft_media_root(), draft_key, item, now_millis())
}

/// 增量保存单条草稿附件（可注入根目录与时间戳）
pub(crate) fn save_draft_media_item_in(
    root: &Path,
    draft_key: &str,
    item: &DraftMediaItem,
    now_ms: u64,
) -> Result<(), String> {
    validate_key(draft_key)?;
    validate_item_id(&item.id)?;
    if item.media_type != "image" && item.media_type != "video" {
        return Err(format!("不支持的草稿附件类型: {}", item.media_type));
    }

    // 解码图片放在加锁前，减少持锁时间
    let decoded_image = if item.media_type == "image" && !item.base64.trim().is_empty() {
        Some(decode_image_data_url(&item.base64)?)
    } else {
        None
    };

    let _guard = draft_io_lock()
        .lock()
        .map_err(|_| "草稿缓存锁已损坏".to_string())?;

    let session_dir = root.join(draft_key);
    let mut manifest = read_manifest(&session_dir).unwrap_or(DraftMediaManifest {
        version: MANIFEST_VERSION,
        updated_at: now_ms,
        items: Vec::new(),
    });

    let existing_pos = manifest.items.iter().position(|e| e.id == item.id);
    if existing_pos.is_none() && manifest.items.len() >= MAX_ITEMS_PER_DRAFT {
        return Err(format!(
            "单个对话最多保留 {} 个草稿附件",
            MAX_ITEMS_PER_DRAFT
        ));
    }

    let (mime_type, file_name) = if let Some((mime, bytes)) = decoded_image {
        let ext = mime_to_ext(&mime);
        let name = format!("{}.{}", item.id, ext);
        atomic_write(&session_dir.join(&name), &bytes)?;
        (Some(mime), Some(name))
    } else {
        (None, None)
    };

    let new_entry = DraftMediaManifestEntry {
        id: item.id.clone(),
        path: item.path.clone(),
        media_type: item.media_type.clone(),
        mime_type,
        file_name,
        natural_width: item.natural_width,
        natural_height: item.natural_height,
        compressed_width: item.compressed_width,
        compressed_height: item.compressed_height,
        created_at: now_ms,
    };

    if let Some(pos) = existing_pos {
        // 若同 ID 更换了扩展名，顺手删掉旧二进制文件避免残留
        if let Some(old_name) = manifest.items[pos].file_name.as_deref() {
            if new_entry.file_name.as_deref() != Some(old_name) {
                let _ = fs::remove_file(session_dir.join(old_name));
            }
        }
        manifest.items[pos] = new_entry;
    } else {
        manifest.items.push(new_entry);
    }

    manifest.version = MANIFEST_VERSION;
    manifest.updated_at = now_ms;
    write_manifest(&session_dir, &manifest)?;
    Ok(())
}

/// 删除指定会话中的单条草稿附件（清单清空时自动删掉整个目录）
pub fn delete_draft_media_item(draft_key: &str, item_id: &str) -> Result<(), String> {
    delete_draft_media_item_in(&draft_media_root(), draft_key, item_id, now_millis())
}

pub(crate) fn delete_draft_media_item_in(
    root: &Path,
    draft_key: &str,
    item_id: &str,
    now_ms: u64,
) -> Result<(), String> {
    validate_key(draft_key)?;
    validate_item_id(item_id)?;
    let _guard = draft_io_lock()
        .lock()
        .map_err(|_| "草稿缓存锁已损坏".to_string())?;

    let session_dir = root.join(draft_key);
    let Some(mut manifest) = read_manifest(&session_dir) else {
        return Ok(());
    };

    let Some(pos) = manifest.items.iter().position(|e| e.id == item_id) else {
        return Ok(());
    };
    let removed = manifest.items.remove(pos);
    if let Some(file_name) = removed.file_name {
        if Path::new(&file_name).components().count() == 1 {
            let _ = fs::remove_file(session_dir.join(file_name));
        }
    }

    if manifest.items.is_empty() {
        let _ = fs::remove_dir_all(&session_dir);
    } else {
        manifest.updated_at = now_ms;
        write_manifest(&session_dir, &manifest)?;
    }
    Ok(())
}

/// 彻底清空指定会话的全部草稿附件目录
pub fn clear_draft_media(draft_key: &str) -> Result<(), String> {
    clear_draft_media_in(&draft_media_root(), draft_key)
}

pub(crate) fn clear_draft_media_in(root: &Path, draft_key: &str) -> Result<(), String> {
    validate_key(draft_key)?;
    let _guard = draft_io_lock()
        .lock()
        .map_err(|_| "草稿缓存锁已损坏".to_string())?;

    let session_dir = root.join(draft_key);
    if session_dir.exists() {
        fs::remove_dir_all(&session_dir).map_err(|e| format!("清理草稿缓存目录失败: {}", e))?;
    }
    Ok(())
}

/// 启动后台孤儿清理：查询数据库中所有仍存在的会话 ID（含归档会话，保证取消归档后草稿仍在），
/// 清理对应会话已被彻底删除的孤儿目录以及超过 7 天未更新的 `__new__` 草稿目录。
pub fn cleanup_orphan_draft_media() -> usize {
    let existing_ids: HashSet<String> = match crate::infra::db::with_read_connection(|conn| {
        let mut stmt = conn
            .prepare("SELECT id FROM sessions")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        let mut set = HashSet::new();
        for id in rows.flatten() {
            set.insert(id);
        }
        Ok(set)
    }) {
        Ok(ids) => ids,
        Err(err) => {
            eprintln!("[DraftMedia] 查询会话集合失败，跳过本次孤儿清理: {}", err);
            return 0;
        }
    };

    cleanup_orphan_draft_media_in(&draft_media_root(), &existing_ids, now_millis())
}

pub(crate) fn cleanup_orphan_draft_media_in(
    root: &Path,
    existing_session_ids: &HashSet<String>,
    now_ms: u64,
) -> usize {
    let Ok(_guard) = draft_io_lock().lock() else {
        return 0;
    };
    let Ok(entries) = fs::read_dir(root) else {
        return 0;
    };

    let mut removed_count = 0usize;
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();

        // 非法或普通散落文件直接清理
        if !path.is_dir() {
            if fs::remove_file(&path).is_ok() {
                removed_count += 1;
            }
            continue;
        }

        let should_remove = if name == NEW_SESSION_DRAFT_KEY {
            // `__new__` 仅在清单损坏或超过保留期时清理
            match read_manifest(&path) {
                Some(manifest) => {
                    now_ms.saturating_sub(manifest.updated_at) > NEW_SESSION_DRAFT_TTL_MS
                }
                None => true,
            }
        } else {
            !existing_session_ids.contains(&name)
        };

        if should_remove && fs::remove_dir_all(&path).is_ok() {
            removed_count += 1;
        }
    }
    removed_count
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "jarvis_draft_media_{}_{}",
            tag,
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sample_png_data_url() -> String {
        // 1x1 透明 PNG 最小有效字节
        let bytes = [
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52,
        ];
        format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(bytes)
        )
    }

    #[test]
    fn roundtrip_save_load_delete_and_clear_draft_media() {
        let root = temp_root("roundtrip");
        let img = DraftMediaItem {
            id: "img_1".to_string(),
            path: "粘贴图片-093000.png".to_string(),
            media_type: "image".to_string(),
            base64: sample_png_data_url(),
            natural_width: Some(1200),
            natural_height: Some(800),
            compressed_width: Some(600),
            compressed_height: Some(400),
        };
        let video = DraftMediaItem {
            id: "vid_1".to_string(),
            path: "E:/demo/clip.mp4".to_string(),
            media_type: "video".to_string(),
            base64: String::new(),
            natural_width: None,
            natural_height: None,
            compressed_width: None,
            compressed_height: None,
        };

        save_draft_media_item_in(&root, "sess_a", &img, 1000).unwrap();
        save_draft_media_item_in(&root, "sess_a", &video, 2000).unwrap();

        // 确认图片是按二进制落盘而非 base64 文本
        assert!(root.join("sess_a").join("img_1.png").exists());

        let loaded = load_draft_media_in(&root, "sess_a").unwrap();
        assert_eq!(loaded, vec![img.clone(), video.clone()]);

        // 删除单张图片后仅剩视频条目，且二进制文件被同步清理
        delete_draft_media_item_in(&root, "sess_a", "img_1", 3000).unwrap();
        assert!(!root.join("sess_a").join("img_1.png").exists());
        assert_eq!(load_draft_media_in(&root, "sess_a").unwrap(), vec![video]);

        // 删除最后一条后整个目录应被自动清理
        delete_draft_media_item_in(&root, "sess_a", "vid_1", 4000).unwrap();
        assert!(!root.join("sess_a").exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_path_traversal_and_enforces_item_limit() {
        let root = temp_root("guard");
        let img = DraftMediaItem {
            id: "img_1".to_string(),
            path: "a.png".to_string(),
            media_type: "image".to_string(),
            base64: sample_png_data_url(),
            natural_width: None,
            natural_height: None,
            compressed_width: None,
            compressed_height: None,
        };

        assert!(save_draft_media_item_in(&root, "../escape", &img, 1000).is_err());
        assert!(load_draft_media_in(&root, "a/b").is_err());

        let mut bad_id = img.clone();
        bad_id.id = "../bad".to_string();
        assert!(save_draft_media_item_in(&root, "sess_1", &bad_id, 1000).is_err());

        for i in 0..MAX_ITEMS_PER_DRAFT {
            let mut item = img.clone();
            item.id = format!("img_{}", i);
            save_draft_media_item_in(&root, "sess_limit", &item, 1000 + i as u64).unwrap();
        }
        let mut overflow = img.clone();
        overflow.id = "img_overflow".to_string();
        assert!(save_draft_media_item_in(&root, "sess_limit", &overflow, 9999).is_err());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn cleanup_orphans_keeps_existing_and_fresh_new_while_removing_stale_and_deleted() {
        let root = temp_root("cleanup");
        let img = DraftMediaItem {
            id: "img_1".to_string(),
            path: "a.png".to_string(),
            media_type: "image".to_string(),
            base64: sample_png_data_url(),
            natural_width: None,
            natural_height: None,
            compressed_width: None,
            compressed_height: None,
        };

        let now = 10 * NEW_SESSION_DRAFT_TTL_MS;
        // 活跃/归档在库会话 -> 保留
        save_draft_media_item_in(&root, "sess_alive", &img, now - 1000).unwrap();
        // 已彻底删除的孤儿会话 -> 清理
        save_draft_media_item_in(&root, "sess_purged", &img, now - 1000).unwrap();
        // 超过 7 天的过期 __new__ -> 清理
        save_draft_media_item_in(
            &root,
            NEW_SESSION_DRAFT_KEY,
            &img,
            now - NEW_SESSION_DRAFT_TTL_MS - 1000,
        )
        .unwrap();

        let existing: HashSet<String> = ["sess_alive".to_string()].into_iter().collect();
        let cleaned = cleanup_orphan_draft_media_in(&root, &existing, now);
        assert_eq!(cleaned, 2);
        assert!(root.join("sess_alive").exists());
        assert!(!root.join("sess_purged").exists());
        assert!(!root.join(NEW_SESSION_DRAFT_KEY).exists());

        // 未过期的 __new__ 必须保留
        save_draft_media_item_in(&root, NEW_SESSION_DRAFT_KEY, &img, now - 1000).unwrap();
        assert_eq!(cleanup_orphan_draft_media_in(&root, &existing, now), 0);
        assert!(root.join(NEW_SESSION_DRAFT_KEY).exists());

        let _ = fs::remove_dir_all(&root);
    }
}
