//! # core/lsp/uri.rs — LSP 文件 URI 与 UTF-16 列偏移换算
//!
//! 解决 Windows 盘符大小写、反斜杠、中文路径百分号编码，以及 LSP 协议强制要求的
//! UTF-16 code unit（代码单元）列号换算问题。

use std::path::{Path, PathBuf};

/// 将本地路径规范化为标准 `file:///` URI。
///
/// - Windows 盘符统一小写（如 `E:\demo\中文.ts` -> `file:///e:/demo/%E4%B8%AD%E6%96%87.ts`），
///   避免不同 LSP Server 对盘符大小写敏感导致文档同步表匹配失败。
/// - 保留路径分隔符 `/` 与盘符冒号 `:`，对空格、中文等非安全 ASCII 字节执行 UTF-8 百分号编码。
pub fn path_to_file_uri(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let stripped = raw.strip_prefix("\\\\?\\").unwrap_or(&raw);
    let mut slash = stripped.replace('\\', "/");

    // Windows 盘符统一小写：E:/... -> e:/...
    let bytes = slash.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let lower = (bytes[0] as char).to_ascii_lowercase();
        slash.replace_range(0..1, &lower.to_string());
    }

    let encoded = percent_encode_path(&slash);
    if encoded.starts_with('/') {
        format!("file://{}", encoded)
    } else {
        format!("file:///{}", encoded)
    }
}

/// 将 `file:///` URI 还原为本地 `PathBuf`（兼容 `/e:/...` 与 `/E%3A/...`）。
pub fn file_uri_to_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let path_part = if let Some(after_localhost) = rest.strip_prefix("localhost/") {
        format!("/{}", after_localhost)
    } else {
        rest.to_string()
    };

    let decoded = percent_decode(&path_part)?;

    // Windows URI 常见形态 `/e:/foo/bar` -> 去掉前导 `/` 变成 `e:/foo/bar`
    let normalized = {
        let b = decoded.as_bytes();
        if b.len() >= 3 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b':' {
            #[cfg(windows)]
            {
                let drive = (b[1] as char).to_ascii_uppercase();
                let tail = decoded[3..].replace('/', "\\");
                format!("{}:{}", drive, tail)
            }
            #[cfg(not(windows))]
            {
                decoded[1..].to_string()
            }
        } else {
            decoded
        }
    };

    Some(PathBuf::from(normalized))
}

/// 对路径片段执行 RFC 3986 百分号编码（保留 `/` 与 Windows 盘符后的 `:`）。
fn percent_encode_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len() + 16);
    for (idx, b) in path.bytes().enumerate() {
        let is_drive_colon = idx == 1 && b == b':' && path.as_bytes()[0].is_ascii_alphabetic();
        let unreserved = b.is_ascii_alphanumeric()
            || matches!(b, b'-' | b'_' | b'.' | b'~' | b'/')
            || is_drive_colon;
        if unreserved {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

/// 将百分号编码的 UTF-8 字符串解码为普通字符串。
fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = hex_val(bytes[i + 1])?;
            let lo = hex_val(bytes[i + 2])?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// 将行内 UTF-8 字节偏移换算为 LSP 协议要求的 UTF-16 代码单元列号（0-based）。
pub fn utf16_col_for_byte_offset(line: &str, byte_offset: usize) -> u32 {
    let clamped = byte_offset.min(line.len());
    // 确保切分点落在合法字符边界
    let mut end = clamped;
    while end > 0 && !line.is_char_boundary(end) {
        end -= 1;
    }
    line[..end].encode_utf16().count() as u32
}

/// 在指定源码行中按标识符边界查找 `symbol`，并返回其 LSP UTF-16 列号（0-based）。
pub fn find_symbol_utf16_col(line: &str, symbol: &str) -> Option<u32> {
    if symbol.is_empty() {
        return None;
    }
    let bytes = line.as_bytes();
    let sym_len = symbol.len();
    let mut search_from = 0;
    while let Some(rel_pos) = line[search_from..].find(symbol) {
        let abs_pos = search_from + rel_pos;
        let left_ok = abs_pos == 0 || !is_ident_byte(bytes[abs_pos - 1]);
        let right_idx = abs_pos + sym_len;
        let right_ok = right_idx >= bytes.len() || !is_ident_byte(bytes[right_idx]);
        if left_ok && right_ok {
            return Some(utf16_col_for_byte_offset(line, abs_pos));
        }
        search_from = abs_pos + 1;
        while search_from < line.len() && !line.is_char_boundary(search_from) {
            search_from += 1;
        }
    }
    // 若未命中严格词边界（例如带前缀符号），退回首次出现位置
    line.find(symbol)
        .map(|pos| utf16_col_for_byte_offset(line, pos))
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_and_decodes_windows_and_chinese_paths() {
        let path = Path::new(r"E:\demo\中文 目录\hello.ts");
        let uri = path_to_file_uri(path);
        assert_eq!(
            uri,
            "file:///e:/demo/%E4%B8%AD%E6%96%87%20%E7%9B%AE%E5%BD%95/hello.ts"
        );

        let decoded = file_uri_to_path(&uri).expect("应能正确还原路径");
        assert!(decoded.to_string_lossy().contains("中文 目录"));
        assert!(decoded.to_string_lossy().ends_with("hello.ts"));
    }

    #[test]
    fn decodes_percent_encoded_drive_colon() {
        let uri = "file:///E%3A/demo/src/main.rs";
        let decoded = file_uri_to_path(uri).expect("应兼容 %3A 盘符冒号");
        assert!(decoded.to_string_lossy().ends_with("main.rs"));
    }

    #[test]
    fn computes_utf16_column_for_chinese_and_emoji_lines() {
        // 中文字符在 UTF-8 占 3 字节，在 UTF-16 占 1 个 code unit
        let line = "const 名称 = fetchUser(id);";
        let col = find_symbol_utf16_col(line, "fetchUser").expect("应定位到 fetchUser");
        // "const " (6) + "名称" (2) + " = " (3) = 11
        assert_eq!(col, 11);
    }
}
