//! # git/media.rs — Git 图片与 SVG 可视化对比载荷提取模块
//!
//! 统一负责识别可预览图片格式（位图与 SVG），按工作区、暂存区、历史提交与储藏场景
//! 安全提取「修改前 / 修改后」两版字节内容并编码为内联 Data URL，避免向磁盘写临时文件。
//!
//! ## Key Exports
//! - `MAX_PREVIEW_IMAGE_BYTES`: 单张图片安全体积上限（10 MB）
//! - `detect_image_mime()`: 按路径扩展名识别 MIME 类型与是否为 SVG
//! - `is_bitmap_image()`: 判断路径是否为位图图片（不含 SVG）
//! - `extract_rename_old_path()`: 从 unified diff 头部解析重命名原路径
//! - `build_untracked_image_diff()`: 构建未跟踪新图片预览载荷
//! - `build_working_image_diff()`: 构建工作区 / 暂存区图片对比载荷
//! - `build_commit_image_diff()`: 构建历史提交单文件图片对比载荷
//! - `build_stash_image_diff()`: 构建储藏（含 `-u` 未跟踪）图片对比载荷
//!
//! ## Dependencies
//! - Internal: `super::runner`, `super::types`
//! - External: `base64`
//!
//! ## Constraints
//! - 读取 Git 对象前先用 `git cat-file -s` 探查体积，超限时绝不把超大二进制读入内存
//! - SVG 统一以 `data:image/svg+xml;base64,...` 交由前端 `<img>` 沙箱渲染，天然阻断脚本执行

use std::path::Path;

use base64::Engine as _;

use super::runner::{run_git_output, run_git_raw};
use super::types::{GitImageDiff, GitImageVersion};

/// 单张图片预览的安全体积上限（10 MB），避免超高分辨率原图占用过多内存与 IPC 带宽
pub const MAX_PREVIEW_IMAGE_BYTES: u64 = 10 * 1024 * 1024;

/// 根据相对路径扩展名识别图片 MIME 类型与是否为 SVG 矢量图。
/// 返回 `Some((mime_type, is_svg))`，非图片格式返回 `None`。
pub fn detect_image_mime(rel_path: &str) -> Option<(&'static str, bool)> {
    let ext = Path::new(rel_path)
        .extension()
        .and_then(|s| s.to_str())?
        .to_ascii_lowercase();

    match ext.as_str() {
        "png" => Some(("image/png", false)),
        "jpg" | "jpeg" => Some(("image/jpeg", false)),
        "webp" => Some(("image/webp", false)),
        "gif" => Some(("image/gif", false)),
        "bmp" => Some(("image/bmp", false)),
        "ico" => Some(("image/x-icon", false)),
        "avif" => Some(("image/avif", false)),
        "svg" => Some(("image/svg+xml", true)),
        _ => None,
    }
}

/// 判断路径是否为需要跳过文本解析的位图图片（不含可同时查看文本 Diff 的 SVG）
pub fn is_bitmap_image(rel_path: &str) -> bool {
    matches!(detect_image_mime(rel_path), Some((_, false)))
}

/// 从 unified diff 头部提取 `rename from <old_path>` 中的重命名原路径。
/// 当文件在提交或暂存区发生改名时，旧版本图片需要按原路径在父版本中查找。
pub fn extract_rename_old_path(raw_diff: &str) -> Option<String> {
    for line in raw_diff.lines().take(24) {
        if let Some(rest) = line.strip_prefix("rename from ") {
            let trimmed = rest.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

/// 将原始字节封装为 `GitImageVersion`（内部复用：统一处理空文件、超限与 Base64 编码）
fn encode_image_bytes(bytes: &[u8], mime_type: &str) -> Option<GitImageVersion> {
    let byte_size = bytes.len() as u64;
    if byte_size == 0 {
        return None;
    }
    if byte_size > MAX_PREVIEW_IMAGE_BYTES {
        return Some(GitImageVersion {
            data_url: String::new(),
            mime_type: mime_type.to_string(),
            byte_size,
            too_large: true,
        });
    }
    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    Some(GitImageVersion {
        data_url: format!("data:{};base64,{}", mime_type, encoded),
        mime_type: mime_type.to_string(),
        byte_size,
        too_large: false,
    })
}

/// 安全读取工作区磁盘上的图片文件（含仓库根目录越界校验与 10 MB 预检）
fn read_working_tree_image(
    root: &Path,
    rel_path: &str,
    mime_type: &str,
) -> Option<GitImageVersion> {
    let canonical_root = root.canonicalize().ok()?;
    let target = root.join(rel_path);
    // 文件在工作区被删除时 canonicalize 返回 Err，直接视为无新版图片
    let canonical_target = target.canonicalize().ok()?;
    if !canonical_target.starts_with(&canonical_root) || canonical_target.is_dir() {
        return None;
    }

    let meta = std::fs::metadata(&canonical_target).ok()?;
    let byte_size = meta.len();
    if byte_size == 0 {
        return None;
    }
    if byte_size > MAX_PREVIEW_IMAGE_BYTES {
        return Some(GitImageVersion {
            data_url: String::new(),
            mime_type: mime_type.to_string(),
            byte_size,
            too_large: true,
        });
    }

    let bytes = std::fs::read(&canonical_target).ok()?;
    encode_image_bytes(&bytes, mime_type)
}

/// 通过 Git 对象规范（如 `HEAD:a.png`、`:0:a.png`、`<hash>^1:a.png`）安全读取历史或暂存区图片。
/// 先调用 `git cat-file -s` 仅查询字节大小，确认存在且未超限后再调用 `git cat-file blob` 取原始字节。
fn read_git_object_image(
    root: &Path,
    object_spec: &str,
    mime_type: &str,
) -> Option<GitImageVersion> {
    // 1. 仅查询对象大小：不存在（例如新增文件在 HEAD 中无旧版）时直接返回 None
    let size_out = run_git_output(root, &["cat-file", "-s", object_spec]).ok()?;
    if !size_out.status.success() {
        return None;
    }
    let byte_size = String::from_utf8_lossy(&size_out.stdout)
        .trim()
        .parse::<u64>()
        .ok()?;
    if byte_size == 0 {
        return None;
    }
    if byte_size > MAX_PREVIEW_IMAGE_BYTES {
        return Some(GitImageVersion {
            data_url: String::new(),
            mime_type: mime_type.to_string(),
            byte_size,
            too_large: true,
        });
    }

    // 2. 读取原始二进制 blob，不经过 textconv 转换，确保图片字节原样输出
    let bytes = run_git_raw(root, &["cat-file", "blob", object_spec]).ok()?;
    encode_image_bytes(&bytes, mime_type)
}

/// 归拢新旧两侧结果：若两侧皆为空则返回 None，避免向前端发送无意义空壳对象
fn assemble_image_diff(
    old_image: Option<GitImageVersion>,
    new_image: Option<GitImageVersion>,
    is_svg: bool,
) -> Option<GitImageDiff> {
    if old_image.is_none() && new_image.is_none() {
        return None;
    }
    Some(GitImageDiff {
        old_image,
        new_image,
        is_svg,
    })
}

/// 场景一：未跟踪（Untracked）新建图片文件 —— 仅存在磁盘上的新版图片
pub fn build_untracked_image_diff(root: &Path, rel_path: &str) -> Option<GitImageDiff> {
    let (mime_type, is_svg) = detect_image_mime(rel_path)?;
    let new_image = read_working_tree_image(root, rel_path, mime_type);
    assemble_image_diff(None, new_image, is_svg)
}

/// 场景二：工作区或暂存区图片差异。
/// - `used_staged = true`（对应 `git diff --cached`）：旧图取 `HEAD`，新图取暂存区 `:0:`；
/// - `used_staged = false`（对应 `git diff`）：旧图优先取暂存区 `:0:`（无则回退 `HEAD`），新图取当前磁盘文件。
pub fn build_working_image_diff(
    root: &Path,
    rel_path: &str,
    used_staged: bool,
    raw_diff: &str,
) -> Option<GitImageDiff> {
    let (mime_type, is_svg) = detect_image_mime(rel_path)?;
    let old_path = extract_rename_old_path(raw_diff);
    let old_rel = old_path.as_deref().unwrap_or(rel_path);

    let (old_image, new_image) = if used_staged {
        let old_spec = format!("HEAD:{}", old_rel);
        let new_spec = format!(":0:{}", rel_path);
        (
            read_git_object_image(root, &old_spec, mime_type),
            read_git_object_image(root, &new_spec, mime_type),
        )
    } else {
        let idx_spec = format!(":0:{}", old_rel);
        let head_spec = format!("HEAD:{}", old_rel);
        let old_img = read_git_object_image(root, &idx_spec, mime_type)
            .or_else(|| read_git_object_image(root, &head_spec, mime_type));
        let new_img = read_working_tree_image(root, rel_path, mime_type);
        (old_img, new_img)
    };

    assemble_image_diff(old_image, new_image, is_svg)
}

/// 场景三：历史提交中的单文件图片差异（`<hash>^1` vs `<hash>`，自动兼容根提交与重命名）
pub fn build_commit_image_diff(
    root: &Path,
    hash: &str,
    rel_path: &str,
    raw_diff: &str,
) -> Option<GitImageDiff> {
    let (mime_type, is_svg) = detect_image_mime(rel_path)?;
    let clean_hash = hash.trim();
    if clean_hash.is_empty() || clean_hash.starts_with('-') {
        return None;
    }

    let old_path = extract_rename_old_path(raw_diff);
    let old_rel = old_path.as_deref().unwrap_or(rel_path);
    let old_spec = format!("{}^1:{}", clean_hash, old_rel);
    let new_spec = format!("{}:{}", clean_hash, rel_path);

    let old_image = read_git_object_image(root, &old_spec, mime_type);
    let new_image = read_git_object_image(root, &new_spec, mime_type);
    assemble_image_diff(old_image, new_image, is_svg)
}

/// 场景四：工作区储藏（Stash）中的单文件图片差异（兼容普通已跟踪改动与 `-u` 未跟踪新文件）
pub fn build_stash_image_diff(
    root: &Path,
    index: u32,
    rel_path: &str,
    from_untracked_parent: bool,
    raw_diff: &str,
) -> Option<GitImageDiff> {
    let (mime_type, is_svg) = detect_image_mime(rel_path)?;
    let (old_image, new_image) = if from_untracked_parent {
        let new_spec = format!("stash@{{{}}}^3:{}", index, rel_path);
        (None, read_git_object_image(root, &new_spec, mime_type))
    } else {
        let old_path = extract_rename_old_path(raw_diff);
        let old_rel = old_path.as_deref().unwrap_or(rel_path);
        let old_spec = format!("stash@{{{}}}^1:{}", index, old_rel);
        let new_spec = format!("stash@{{{}}}:{}", index, rel_path);
        (
            read_git_object_image(root, &old_spec, mime_type),
            read_git_object_image(root, &new_spec, mime_type),
        )
    };

    assemble_image_diff(old_image, new_image, is_svg)
}
