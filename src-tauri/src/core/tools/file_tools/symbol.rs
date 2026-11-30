//! # symbol.rs — 轻量符号定位与读取工具
//!
//! 基于文件扩展名和正则规则提供符号定义查找与代码块读取，作为后续 AST/语言服务实现前的轻量版本。

use std::path::{Path, PathBuf};

use crate::core::tools::framework;
use crate::core::tools::framework::permission::ensure_read_path_permission;

use super::common::{
    display_path, input_patterns, input_string_list, input_usize, is_locked_file_error,
    is_search_skipped_extension, passes_file_filters, read_text_preserve_encoding,
    record_file_read, search_path_rank,
};
use super::walk::{build_project_walker, ProjectWalkOptions};
use super::workspace::{get_workspace, resolve_exec_path, sandbox_missing_hint};
use crate::core::lsp::uri::find_symbol_utf16_col;
use crate::core::lsp::{LspLanguage, LspManagerState};
use tauri::Manager;

const FIND_SYMBOL_DEFAULT_LIMIT: usize = 50;
const FIND_SYMBOL_MAX_LIMIT: usize = 200;
const FIND_REFERENCES_DEFAULT_LIMIT: usize = 100;
const FIND_REFERENCES_MAX_LIMIT: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SymbolKind {
    Any,
    Function,
    Class,
    Type,
    Component,
    Variable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SymbolCandidate {
    path: PathBuf,
    line_number: usize,
    signature: String,
    kind: SymbolKind,
    confidence: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReferenceKind {
    PossibleDefinition,
    PossibleReference,
    ImportExport,
}

fn reference_kind_label(kind: ReferenceKind) -> &'static str {
    match kind {
        ReferenceKind::PossibleDefinition => "possible_definition",
        ReferenceKind::PossibleReference => "possible_reference",
        ReferenceKind::ImportExport => "import_export",
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ReferenceCandidate {
    path: PathBuf,
    line_number: usize,
    line: String,
    kind: ReferenceKind,
}

fn parse_kind(kind: Option<&str>) -> SymbolKind {
    match kind.unwrap_or("any").to_lowercase().as_str() {
        "function" => SymbolKind::Function,
        "class" => SymbolKind::Class,
        "type" => SymbolKind::Type,
        "component" => SymbolKind::Component,
        "variable" => SymbolKind::Variable,
        _ => SymbolKind::Any,
    }
}

fn kind_label(kind: SymbolKind) -> &'static str {
    match kind {
        SymbolKind::Any => "any",
        SymbolKind::Function => "function",
        SymbolKind::Class => "class",
        SymbolKind::Type => "type",
        SymbolKind::Component => "component",
        SymbolKind::Variable => "variable",
    }
}

fn kind_matches(actual: SymbolKind, expected: SymbolKind) -> bool {
    expected == SymbolKind::Any || actual == expected
}

fn resolve_dir(dir: &str, workspace: Option<&Path>) -> PathBuf {
    let path = Path::new(dir);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        workspace
            .map(Path::to_path_buf)
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_default())
            .join(path)
    }
}

/// 预编译的符号正则匹配器：每次搜索只编译一次正则并复用，避免逐行重复 `Regex::new` 拖垮性能。
struct CompiledSymbolMatcher<'a> {
    symbol: &'a str,
    word_boundary: Option<regex::Regex>,
    ts_patterns: Vec<(regex::Regex, SymbolKind, u8)>,
    rust_patterns: Vec<(regex::Regex, SymbolKind, u8)>,
    generic_patterns: Vec<(regex::Regex, SymbolKind, u8)>,
}

impl<'a> CompiledSymbolMatcher<'a> {
    fn new(symbol: &'a str) -> Self {
        let escaped = regex::escape(symbol);
        let compile = |raw: &[(&str, SymbolKind, u8)]| -> Vec<(regex::Regex, SymbolKind, u8)> {
            raw.iter()
                .filter_map(|(pattern, kind, confidence)| {
                    regex::Regex::new(&pattern.replace("{symbol}", &escaped))
                        .ok()
                        .map(|re| (re, *kind, *confidence))
                })
                .collect()
        };

        let ts_raw = [
            (
                r"^(?:export\s+)?(?:async\s+)?function\s+{symbol}\b",
                SymbolKind::Function,
                95,
            ),
            (
                r"^(?:export\s+)?(?:const|let|var)\s+{symbol}\b",
                SymbolKind::Variable,
                90,
            ),
            (r"^(?:export\s+)?class\s+{symbol}\b", SymbolKind::Class, 95),
            (
                r"^(?:export\s+)?interface\s+{symbol}\b",
                SymbolKind::Type,
                95,
            ),
            (r"^(?:export\s+)?type\s+{symbol}\b", SymbolKind::Type, 95),
            (r"^(?:export\s+)?enum\s+{symbol}\b", SymbolKind::Type, 90),
        ];
        let rust_raw = [
            (
                r"^(?:pub(?:\([^)]*\))?\s+)?fn\s+{symbol}\b",
                SymbolKind::Function,
                95,
            ),
            (
                r"^(?:pub(?:\([^)]*\))?\s+)?struct\s+{symbol}\b",
                SymbolKind::Type,
                95,
            ),
            (
                r"^(?:pub(?:\([^)]*\))?\s+)?enum\s+{symbol}\b",
                SymbolKind::Type,
                95,
            ),
            (
                r"^(?:pub(?:\([^)]*\))?\s+)?trait\s+{symbol}\b",
                SymbolKind::Type,
                95,
            ),
            (
                r"^(?:pub(?:\([^)]*\))?\s+)?mod\s+{symbol}\b",
                SymbolKind::Type,
                85,
            ),
            (r"^macro_rules!\s+{symbol}\b", SymbolKind::Function, 85),
        ];
        let generic_raw = [
            (r"^def\s+{symbol}\b", SymbolKind::Function, 90),
            (r"^class\s+{symbol}\b", SymbolKind::Class, 90),
            (
                r"^func\s+(?:\([^)]*\)\s*)?{symbol}\b",
                SymbolKind::Function,
                90,
            ),
            (
                r"^(?:public|private|protected)?\s*(?:static\s+)?class\s+{symbol}\b",
                SymbolKind::Class,
                85,
            ),
            (
                r"^(?:public|private|protected)?\s*(?:static\s+)?(?:async\s+)?[\w<>\[\], ?]+\s+{symbol}\s*\(",
                SymbolKind::Function,
                75,
            ),
        ];

        Self {
            symbol,
            word_boundary: regex::Regex::new(&format!(r"\b{}\b", escaped)).ok(),
            ts_patterns: compile(&ts_raw),
            rust_patterns: compile(&rust_raw),
            generic_patterns: compile(&generic_raw),
        }
    }

    fn match_compiled(
        trimmed: &str,
        patterns: &[(regex::Regex, SymbolKind, u8)],
    ) -> Option<(SymbolKind, u8)> {
        patterns
            .iter()
            .find_map(|(re, kind, confidence)| re.is_match(trimmed).then_some((*kind, *confidence)))
    }

    fn detect_in_line(&self, path: &Path, line: &str) -> Option<(SymbolKind, u8)> {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("//") || trimmed.starts_with('#') {
            return None;
        }

        let ext = path
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or("")
            .to_lowercase();

        // 快速字面量预过滤：99.9% 不含目标符号的行直接 O(1) 跳过，不跑正则
        // （仅 .vue 组件名按文件 stem 匹配时例外）
        if !trimmed.contains(self.symbol) {
            return if ext == "vue" {
                vue_component_confidence(path, self.symbol)
            } else {
                None
            };
        }

        match ext.as_str() {
            "vue" => Self::match_compiled(trimmed, &self.ts_patterns)
                .or_else(|| vue_component_confidence(path, self.symbol)),
            "ts" | "tsx" | "js" | "jsx" => Self::match_compiled(trimmed, &self.ts_patterns),
            "rs" => Self::match_compiled(trimmed, &self.rust_patterns),
            _ => Self::match_compiled(trimmed, &self.generic_patterns),
        }
    }

    fn classify_reference(&self, path: &Path, line: &str) -> Option<ReferenceKind> {
        if !line.contains(self.symbol) {
            return None;
        }
        let symbol_re = self.word_boundary.as_ref()?;
        if !symbol_re.is_match(line) {
            return None;
        }

        let trimmed = line.trim();
        if trimmed.starts_with("import ")
            || trimmed.starts_with("export ")
            || trimmed.starts_with("use ")
            || trimmed.starts_with("mod ")
            || trimmed.contains(" from ")
        {
            return Some(ReferenceKind::ImportExport);
        }

        if self.detect_in_line(path, line).is_some() {
            return Some(ReferenceKind::PossibleDefinition);
        }

        Some(ReferenceKind::PossibleReference)
    }
}

fn vue_component_confidence(path: &Path, symbol: &str) -> Option<(SymbolKind, u8)> {
    let stem = path.file_stem()?.to_string_lossy();
    (stem == symbol).then_some((SymbolKind::Component, 70))
}

#[cfg(test)]
fn detect_symbol_in_line(path: &Path, line: &str, symbol: &str) -> Option<(SymbolKind, u8)> {
    CompiledSymbolMatcher::new(symbol).detect_in_line(path, line)
}

/// 单条符号/引用结果的行预览上限（字符数），防止压缩 JS 或超长单行撑爆界面与模型上下文。
const MAX_LINE_PREVIEW_CHARS: usize = 240;

/// 按字符安全截断单行预览，避免在多字节 UTF-8 中文字符中间切片。
fn truncate_line_preview(line: &str, max_chars: usize) -> String {
    let trimmed = line.trim();
    let mut chars = trimmed.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{}...", prefix)
    } else {
        prefix
    }
}

/// 依赖锁文件体积大且不含手写源码符号，符号搜索阶段直接跳过。
fn is_lockfile_name(file_name: &str) -> bool {
    matches!(
        file_name,
        "Cargo.lock" | "package-lock.json" | "pnpm-lock.yaml" | "yarn.lock" | "bun.lockb"
    )
}

/// 符号搜索专用的非源码数据文件扩展名排除（如 JSONL 运行日志、SQLite 数据库）。
fn is_symbol_skipped_extension(ext: &str) -> bool {
    matches!(
        ext.to_lowercase().as_str(),
        "jsonl" | "log" | "db" | "sqlite" | "sqlite3" | "wal" | "shm" | "map"
    )
}

fn collect_files_with_options(dir: &Path, ignore_dirs: &[String], files: &mut Vec<PathBuf>) {
    // 叠加 logs 作为无 .gitignore 仓库的兜底忽略目录；
    // 若用户显式传 dir: "logs"，统一遍历器在 depth == 0 不会剪枝，仍可正常穿透。
    let mut effective_ignores = ignore_dirs.to_vec();
    effective_ignores.push("logs".to_string());
    let walk_opts = ProjectWalkOptions::for_symbol_search(&effective_ignores);

    for entry in build_project_walker(dir, &walk_opts).flatten() {
        if !entry.file_type().is_some_and(|ft| ft.is_file()) {
            continue;
        }
        let path = entry.into_path();
        let file_name = path.file_name().unwrap_or_default().to_string_lossy();
        if is_lockfile_name(&file_name) {
            continue;
        }
        if let Some(ext) = path.extension().and_then(|ext| ext.to_str()) {
            if is_search_skipped_extension(ext) || is_symbol_skipped_extension(ext) {
                continue;
            }
        }
        files.push(path);
    }
}

struct SymbolSearchOptions<'a> {
    include_patterns: &'a [String],
    exclude_patterns: &'a [String],
    ignore_dirs: &'a [String],
    file_type: Option<&'a str>,
}

/// 把工具选项摊平成 common 的过滤入口（include / exclude 的空集合语义见 common.rs）。
fn passes_options(path: &Path, base: &Path, options: &SymbolSearchOptions<'_>) -> bool {
    passes_file_filters(
        path,
        base,
        options.include_patterns,
        options.exclude_patterns,
        options.file_type,
    )
}

#[cfg(test)]
fn classify_reference(path: &Path, line: &str, symbol: &str) -> Option<ReferenceKind> {
    CompiledSymbolMatcher::new(symbol).classify_reference(path, line)
}

fn find_reference_candidates(
    dir: &Path,
    symbol: &str,
    limit: usize,
    options: &SymbolSearchOptions<'_>,
) -> Vec<ReferenceCandidate> {
    if limit == 0 {
        return Vec::new();
    }

    let matcher = CompiledSymbolMatcher::new(symbol);
    let mut files = Vec::new();
    if dir.is_file() {
        files.push(dir.to_path_buf());
    } else {
        collect_files_with_options(dir, options.ignore_dirs, &mut files);
    }
    files.retain(|path| passes_options(path, dir, options));
    files.sort_by_key(|path| search_path_rank(path));

    let mut candidates = Vec::new();
    for path in files {
        let Ok(decoded) = read_text_preserve_encoding(&path) else {
            continue;
        };
        if !decoded.content.contains(symbol) {
            continue;
        }
        for (idx, line) in decoded.content.lines().enumerate() {
            let Some(kind) = matcher.classify_reference(&path, line) else {
                continue;
            };
            candidates.push(ReferenceCandidate {
                path: path.clone(),
                line_number: idx + 1,
                line: truncate_line_preview(line, MAX_LINE_PREVIEW_CHARS),
                kind,
            });
            if candidates.len() >= limit {
                return candidates;
            }
        }
    }
    candidates
}

fn find_symbol_candidates(
    dir: &Path,
    symbol: &str,
    expected_kind: SymbolKind,
    limit: usize,
    options: &SymbolSearchOptions<'_>,
) -> Vec<SymbolCandidate> {
    if limit == 0 {
        return Vec::new();
    }

    let matcher = CompiledSymbolMatcher::new(symbol);
    let mut files = Vec::new();
    if dir.is_file() {
        files.push(dir.to_path_buf());
    } else {
        collect_files_with_options(dir, options.ignore_dirs, &mut files);
    }
    files.retain(|path| passes_options(path, dir, options));
    files.sort_by_key(|path| search_path_rank(path));

    let mut candidates = Vec::new();
    for path in files {
        let Ok(decoded) = read_text_preserve_encoding(&path) else {
            continue;
        };
        let is_vue_match = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("vue"))
            && vue_component_confidence(&path, symbol).is_some();
        if !is_vue_match && !decoded.content.contains(symbol) {
            continue;
        }
        for (idx, line) in decoded.content.lines().enumerate() {
            let Some((kind, confidence)) = matcher.detect_in_line(&path, line) else {
                continue;
            };
            if !kind_matches(kind, expected_kind) {
                continue;
            }
            candidates.push(SymbolCandidate {
                path: path.clone(),
                line_number: idx + 1,
                signature: truncate_line_preview(line, MAX_LINE_PREVIEW_CHARS),
                kind,
                confidence,
            });
            if candidates.len() >= limit {
                return candidates;
            }
        }
    }
    candidates
}

fn find_symbol_in_file(path: &Path, symbol: &str) -> Option<(usize, SymbolKind, u8)> {
    let decoded = read_text_preserve_encoding(path).ok()?;
    let matcher = CompiledSymbolMatcher::new(symbol);
    decoded.content.lines().enumerate().find_map(|(idx, line)| {
        matcher
            .detect_in_line(path, line)
            .map(|(kind, confidence)| (idx, kind, confidence))
    })
}

fn leading_indent(line: &str) -> usize {
    line.chars().take_while(|ch| ch.is_whitespace()).count()
}

fn brace_delta(line: &str) -> isize {
    line.chars().fold(0, |acc, ch| match ch {
        '{' => acc + 1,
        '}' => acc - 1,
        _ => acc,
    })
}

fn symbol_block_range(lines: &[&str], start_idx: usize) -> (usize, usize) {
    let mut balance = 0isize;
    let mut saw_brace = false;
    for (idx, line) in lines.iter().enumerate().skip(start_idx) {
        let delta = brace_delta(line);
        if delta != 0 {
            saw_brace = true;
            balance += delta;
        }
        if saw_brace && balance <= 0 && idx > start_idx {
            return (start_idx, idx);
        }
    }

    let start_indent = leading_indent(lines[start_idx]);
    for (idx, line) in lines.iter().enumerate().skip(start_idx + 1) {
        if line.trim().is_empty() {
            continue;
        }
        if leading_indent(line) <= start_indent {
            return (start_idx, idx.saturating_sub(1));
        }
    }
    (start_idx, lines.len().saturating_sub(1))
}

/// SymbolSearch 支持的三种查询类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SymbolOperation {
    Definition,
    References,
    Block,
}

fn parse_operation(raw: &str) -> Option<SymbolOperation> {
    match raw {
        "definition" => Some(SymbolOperation::Definition),
        "references" => Some(SymbolOperation::References),
        "block" => Some(SymbolOperation::Block),
        _ => None,
    }
}

/// SymbolSearch 统一入口：按 `operation` 分发到定义查找 / 引用查找 / 代码块读取。
///
/// 2026-11-20 由 FindSymbol / FindReferences / ReadSymbol 三工具合并而来（CodeSearch 退役）：
/// 三者本就共用同一套符号识别引擎，拆成多个工具只会增加模型的选择负担与描述 token。
pub async fn symbol_search(
    app: &tauri::AppHandle,
    input: &serde_json::Value,
    session_id: &str,
) -> framework::ToolCallResult {
    match parse_operation(input["operation"].as_str().unwrap_or("")) {
        Some(SymbolOperation::Definition) => find_symbol(app, input, session_id).await,
        Some(SymbolOperation::References) => find_references(app, input, session_id).await,
        Some(SymbolOperation::Block) => read_symbol(app, input, session_id).await,
        None => framework::ToolCallResult::error(
            "SymbolSearch 错误: operation 必须是 definition、references 或 block 之一。"
                .to_string(),
        ),
    }
}

/// 尝试通过本地 LSP 执行精确引用查找；未命中、索引中或不可用时返回 `None` 供上层无感降级正则。
async fn try_lsp_references(
    app: &tauri::AppHandle,
    ws: Option<&Path>,
    input: &serde_json::Value,
    symbol: &str,
    limit: usize,
) -> Option<String> {
    let ws = ws?;
    let lsp_state = app.try_state::<LspManagerState>()?;
    let raw_path = input["path"]
        .as_str()
        .or_else(|| input["file_path"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let line_1 = input["line"].as_u64().filter(|&l| l >= 1)?;

    let exec_path = resolve_exec_path(raw_path, Some(ws));
    let file_path = Path::new(&exec_path);
    let language = LspLanguage::from_path(file_path)?;
    let client = lsp_state.0.get_or_start(ws, language).await?;

    let content = tokio::fs::read_to_string(file_path).await.ok()?;
    let target_line = content.lines().nth((line_1 - 1) as usize)?;
    let col_0 = find_symbol_utf16_col(target_line, symbol).unwrap_or(0);

    let locs = client
        .references(file_path, (line_1 - 1) as u32, col_0, true)
        .await
        .ok()?;
    if locs.is_empty() {
        // 正在建索引时宁可回退正则，也不把“索引未完成”误报成“零引用”
        if client.is_indexing() {
            return None;
        }
        return None;
    }

    let mut out = format!(
        "[LSP · {}] Found {} semantic reference(s) for '{}':\n",
        client.server_name,
        locs.len().min(limit),
        symbol
    );
    for loc in locs.into_iter().take(limit) {
        let preview = read_single_line(&loc.path, loc.line as usize).unwrap_or_default();
        out.push_str(&format!(
            "{}:{} [lsp_reference] {}\n",
            display_path(&loc.path),
            loc.line + 1,
            preview.trim()
        ));
    }
    Some(out)
}

/// 尝试通过本地 LSP 执行精确定义查找（支持 `path + line` 跳转或 `workspace/symbol` 全局查找）。
async fn try_lsp_definition(
    app: &tauri::AppHandle,
    ws: Option<&Path>,
    input: &serde_json::Value,
    symbol: &str,
    limit: usize,
) -> Option<String> {
    let ws = ws?;
    let lsp_state = app.try_state::<LspManagerState>()?;

    // 路径 1：提供了 path + line，直接走 textDocument/definition
    if let (Some(raw_path), Some(line_1)) = (
        input["path"]
            .as_str()
            .or_else(|| input["file_path"].as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty()),
        input["line"].as_u64().filter(|&l| l >= 1),
    ) {
        let exec_path = resolve_exec_path(raw_path, Some(ws));
        let file_path = Path::new(&exec_path);
        if let Some(language) = LspLanguage::from_path(file_path) {
            if let Some(client) = lsp_state.0.get_or_start(ws, language).await {
                if let Ok(content) = tokio::fs::read_to_string(file_path).await {
                    if let Some(target_line) = content.lines().nth((line_1 - 1) as usize) {
                        let col_0 = find_symbol_utf16_col(target_line, symbol).unwrap_or(0);
                        if let Ok(locs) = client
                            .definition(file_path, (line_1 - 1) as u32, col_0)
                            .await
                        {
                            if !locs.is_empty() {
                                let mut out = format!(
                                    "[LSP · {}] Found {} definition(s) for '{}':\n",
                                    client.server_name,
                                    locs.len().min(limit),
                                    symbol
                                );
                                for loc in locs.into_iter().take(limit) {
                                    let preview = read_single_line(&loc.path, loc.line as usize)
                                        .unwrap_or_default();
                                    out.push_str(&format!(
                                        "{}:{} [lsp_definition] {}\n",
                                        display_path(&loc.path),
                                        loc.line + 1,
                                        preview.trim()
                                    ));
                                }
                                return Some(out);
                            }
                        }
                    }
                }
            }
        }
    }

    // 路径 2：仅有 symbol，先查当前项目已运行的全部 LSP（兼容 Tauri 等 TS+Rust 混合仓库），
    // 再按显式 file_type 或项目结构（含 src-tauri/Cargo.toml）懒启动查询
    let explicit_lang = input["type"]
        .as_str()
        .or_else(|| input["file_type"].as_str())
        .and_then(LspLanguage::from_id);

    let mut candidate_clients = Vec::new();
    if let Some(lang) = explicit_lang {
        if let Some(client) = lsp_state.0.get_or_start(ws, lang).await {
            candidate_clients.push(client);
        }
    } else {
        // 1) 优先查已热启动的实例（0 冷启动延迟）
        let running = lsp_state.0.running_clients_for_workspace(ws).await;
        let mut seen_langs = std::collections::HashSet::new();
        for c in running {
            seen_langs.insert(c.language);
            candidate_clients.push(c);
        }
        // 2) 若尚未启动任何实例，优先按入参 dir（如 src-tauri）推断候选语言，避免跨语言误启；
        //    子目录无语言标记时再回退到工作区根目录探测
        if candidate_clients.is_empty() {
            let raw_dir = input["dir"].as_str().unwrap_or(".");
            let scoped_dir = resolve_dir(raw_dir, Some(ws));
            let inferred = infer_workspace_languages(&scoped_dir);
            let target_langs = if !inferred.is_empty() {
                inferred
            } else {
                infer_workspace_languages(ws)
            };
            for lang in target_langs {
                if seen_langs.insert(lang) {
                    if let Some(client) = lsp_state.0.get_or_start(ws, lang).await {
                        candidate_clients.push(client);
                    }
                }
            }
        }
    }

    for client in candidate_clients {
        let Ok(syms) = client.workspace_symbol(symbol).await else {
            continue;
        };
        let exact_or_prefix: Vec<_> = syms
            .into_iter()
            .filter(|s| s.name == symbol || s.name.ends_with(&format!("::{symbol}")))
            .take(limit)
            .collect();
        if exact_or_prefix.is_empty() {
            continue;
        }

        let mut out = format!(
            "[LSP · {}] Found {} symbol definition(s) for '{}':\n",
            client.server_name,
            exact_or_prefix.len(),
            symbol
        );
        for sym in exact_or_prefix {
            let preview = read_single_line(&sym.path, sym.line.saturating_sub(1) as usize)
                .unwrap_or_default();
            let container = sym
                .container_name
                .as_deref()
                .map(|c| format!(" in {}", c))
                .unwrap_or_default();
            out.push_str(&format!(
                "{}:{} [{}{}] {}\n",
                display_path(&sym.path),
                sym.line,
                sym.kind,
                container,
                preview.trim()
            ));
        }
        return Some(out);
    }

    None
}

fn infer_workspace_languages(ws: &Path) -> Vec<LspLanguage> {
    let mut langs = Vec::new();
    if ws.join("Cargo.toml").exists() || ws.join("src-tauri").join("Cargo.toml").exists() {
        langs.push(LspLanguage::Rust);
    }
    if ws.join("tsconfig.json").exists() || ws.join("package.json").exists() {
        langs.push(LspLanguage::TypeScript);
    }
    if ws.join("pyproject.toml").exists() || ws.join("requirements.txt").exists() {
        langs.push(LspLanguage::Python);
    }
    if ws.join("pom.xml").exists()
        || ws.join("build.gradle").exists()
        || ws.join("build.gradle.kts").exists()
    {
        langs.push(LspLanguage::Java);
    }
    if ws.join("go.mod").exists() {
        langs.push(LspLanguage::Go);
    }
    if ws.join("CMakeLists.txt").exists() || ws.join("compile_commands.json").exists() {
        langs.push(LspLanguage::Cpp);
    }
    langs
}

fn read_single_line(path: &Path, line_0: usize) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    text.lines()
        .nth(line_0)
        .map(|l| truncate_line_preview(l, MAX_LINE_PREVIEW_CHARS))
}

pub async fn find_references(
    app: &tauri::AppHandle,
    input: &serde_json::Value,
    session_id: &str,
) -> framework::ToolCallResult {
    let symbol = input["symbol"].as_str().unwrap_or("").trim();
    if symbol.is_empty() {
        return framework::ToolCallResult::error(
            "SymbolSearch(references) 错误: symbol 不能为空。".to_string(),
        );
    }

    let dir = input["dir"].as_str().unwrap_or(".");
    let limit = input_usize(input, "limit")
        .unwrap_or(FIND_REFERENCES_DEFAULT_LIMIT)
        .min(FIND_REFERENCES_MAX_LIMIT);
    let ws = get_workspace(app, session_id).await;
    if let Err(e) = ensure_read_path_permission(dir) {
        return framework::ToolCallResult::error(e);
    }

    // 优先走本地 LSP 语义引用查询；不可用或索引中时无感降级回正则引擎
    if let Some(lsp_result) = try_lsp_references(app, ws.as_deref(), input, symbol, limit).await {
        return framework::ToolCallResult::ok(lsp_result);
    }

    let search_dir = resolve_dir(dir, ws.as_deref());
    // 目录不存在就明确报错：静默返回"未找到"会把"路径写错"伪装成"符号不存在"
    if !search_dir.exists() {
        return framework::ToolCallResult::error(format!(
            "SymbolSearch(references) 错误: 搜索目录不存在 —— {}",
            search_dir.display()
        ));
    }
    let include_patterns = input_patterns(input, "include");
    let exclude_patterns = input_patterns(input, "exclude");
    let ignore_dirs = input_string_list(input, "ignore_dirs");
    let file_type = input["type"]
        .as_str()
        .or_else(|| input["file_type"].as_str())
        .map(ToString::to_string);
    let symbol_owned = symbol.to_string();
    let candidates = tokio::task::spawn_blocking(move || {
        let options = SymbolSearchOptions {
            include_patterns: &include_patterns,
            exclude_patterns: &exclude_patterns,
            ignore_dirs: &ignore_dirs,
            file_type: file_type.as_deref(),
        };
        find_reference_candidates(&search_dir, &symbol_owned, limit, &options)
    })
    .await
    .unwrap_or_default();
    if candidates.is_empty() {
        return framework::ToolCallResult::ok(format!("未找到符号引用: {}", symbol));
    }

    let mut result = format!(
        "Found {} occurrence(s) for symbol '{}':\n",
        candidates.len(),
        symbol
    );
    for candidate in candidates {
        result.push_str(&format!(
            "{}:{} [{}] {}\n",
            display_path(&candidate.path),
            candidate.line_number,
            reference_kind_label(candidate.kind),
            candidate.line
        ));
    }
    framework::ToolCallResult::ok(result)
}

pub async fn find_symbol(
    app: &tauri::AppHandle,
    input: &serde_json::Value,
    session_id: &str,
) -> framework::ToolCallResult {
    let symbol = input["symbol"].as_str().unwrap_or("").trim();
    if symbol.is_empty() {
        return framework::ToolCallResult::error(
            "SymbolSearch(definition) 错误: symbol 不能为空。".to_string(),
        );
    }

    let dir = input["dir"].as_str().unwrap_or(".");
    let expected_kind = parse_kind(input["kind"].as_str());
    let limit = input_usize(input, "limit")
        .unwrap_or(FIND_SYMBOL_DEFAULT_LIMIT)
        .min(FIND_SYMBOL_MAX_LIMIT);
    let ws = get_workspace(app, session_id).await;
    if let Err(e) = ensure_read_path_permission(dir) {
        return framework::ToolCallResult::error(e);
    }

    // 优先走本地 LSP 语义定义查询；不可用或索引中时无感降级回正则引擎
    if let Some(lsp_result) = try_lsp_definition(app, ws.as_deref(), input, symbol, limit).await {
        return framework::ToolCallResult::ok(lsp_result);
    }

    let search_dir = resolve_dir(dir, ws.as_deref());
    // 同上：目录不存在时显式报错，避免与"符号确实不存在"混淆
    if !search_dir.exists() {
        return framework::ToolCallResult::error(format!(
            "SymbolSearch(definition) 错误: 搜索目录不存在 —— {}",
            search_dir.display()
        ));
    }
    let include_patterns = input_patterns(input, "include");
    let exclude_patterns = input_patterns(input, "exclude");
    let ignore_dirs = input_string_list(input, "ignore_dirs");
    let file_type = input["type"]
        .as_str()
        .or_else(|| input["file_type"].as_str())
        .map(ToString::to_string);
    let symbol_owned = symbol.to_string();
    let candidates = tokio::task::spawn_blocking(move || {
        let options = SymbolSearchOptions {
            include_patterns: &include_patterns,
            exclude_patterns: &exclude_patterns,
            ignore_dirs: &ignore_dirs,
            file_type: file_type.as_deref(),
        };
        find_symbol_candidates(&search_dir, &symbol_owned, expected_kind, limit, &options)
    })
    .await
    .unwrap_or_default();
    if candidates.is_empty() {
        return framework::ToolCallResult::ok(format!("未找到符号定义: {}", symbol));
    }

    let mut result = format!(
        "Found {} candidate(s) for symbol '{}':\n",
        candidates.len(),
        symbol
    );
    for candidate in candidates {
        result.push_str(&format!(
            "{}:{} [{} confidence={}] {}\n",
            display_path(&candidate.path),
            candidate.line_number,
            kind_label(candidate.kind),
            candidate.confidence,
            candidate.signature
        ));
    }
    framework::ToolCallResult::ok(result)
}

pub async fn read_symbol(
    app: &tauri::AppHandle,
    input: &serde_json::Value,
    session_id: &str,
) -> framework::ToolCallResult {
    let path = input["path"].as_str().unwrap_or("");
    let symbol = input["symbol"].as_str().unwrap_or("").trim();
    if path.is_empty() || symbol.is_empty() {
        return framework::ToolCallResult::error(
            "SymbolSearch(block) 错误: path 和 symbol 不能为空。".to_string(),
        );
    }

    let ws = get_workspace(app, session_id).await;
    if let Err(e) = ensure_read_path_permission(path) {
        return framework::ToolCallResult::error(e);
    }

    // 执行层与校验层对齐：相对路径按沙箱目录解析（而非进程 CWD），否则会越界读取
    let exec_path = resolve_exec_path(path, ws.as_deref());
    let path = Path::new(&exec_path);
    let decoded = match read_text_preserve_encoding(path) {
        Ok(decoded) => decoded,
        Err(e) => {
            let err_msg = e.to_string();
            if is_locked_file_error(&err_msg) {
                return framework::ToolCallResult::error(format!(
                    "读取错误: 文件可能被其他智能体或程序锁定，请稍后重试。详细错误: {}",
                    e
                ));
            }
            return framework::ToolCallResult::error(format!(
                "读取错误: {}{}",
                e,
                sandbox_missing_hint(ws.as_deref())
            ));
        }
    };
    let lines: Vec<&str> = decoded.content.lines().collect();
    let Some((start_idx, kind, confidence)) = find_symbol_in_file(path, symbol) else {
        return framework::ToolCallResult::error(format!("未在文件中找到符号定义: {}", symbol));
    };
    let (start_idx, end_idx) = symbol_block_range(&lines, start_idx);

    let mut result = format!(
        "[Symbol: {}] [Kind: {} confidence={}] [File: {}] (Lines: {}-{})\n",
        symbol,
        kind_label(kind),
        confidence,
        path.display(),
        start_idx + 1,
        end_idx + 1
    );
    for (idx, line) in lines.iter().enumerate().take(end_idx + 1).skip(start_idx) {
        result.push_str(&format!("{:4} | {}\n", idx + 1, line));
    }
    // 先读后改：SymbolSearch(block) 返回的是未经修改的原文片段（真实认知），计入已读。
    // 指纹同样算在全量内容上（decoded.content），与 EditFile 校验口径一致。
    // 注意：ReadFileSkeleton 只返回加工后的签名摘要、不算"看过"，刻意不在此列。
    record_file_read(app, session_id, &exec_path, &decoded.content).await;
    framework::ToolCallResult::ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_only_the_three_documented_operations() {
        assert_eq!(
            parse_operation("definition"),
            Some(SymbolOperation::Definition)
        );
        assert_eq!(
            parse_operation("references"),
            Some(SymbolOperation::References)
        );
        assert_eq!(parse_operation("block"), Some(SymbolOperation::Block));
        assert_eq!(parse_operation("find"), None, "旧工具名不是合法 operation");
        assert_eq!(parse_operation(""), None);
    }

    #[test]
    fn detects_typescript_function() {
        let path = Path::new("src/store.ts");
        let detected =
            detect_symbol_in_line(path, "export function loadSession() {}", "loadSession");
        assert_eq!(detected, Some((SymbolKind::Function, 95)));
    }

    #[test]
    fn detects_rust_trait() {
        let path = Path::new("src/lib.rs");
        let detected = detect_symbol_in_line(path, "pub trait ToolRunner {", "ToolRunner");
        assert_eq!(detected, Some((SymbolKind::Type, 95)));
    }

    #[test]
    fn classifies_reference_kinds() {
        let path = Path::new("src/store.ts");
        assert_eq!(
            classify_reference(path, "export function loadSession() {}", "loadSession"),
            Some(ReferenceKind::ImportExport)
        );
        assert_eq!(
            classify_reference(path, "const next = loadSession()", "loadSession"),
            Some(ReferenceKind::PossibleReference)
        );
        assert_eq!(
            classify_reference(
                path,
                "import { loadSession } from './session'",
                "loadSession"
            ),
            Some(ReferenceKind::ImportExport)
        );
    }

    /// 端到端回归护栏：不打 include / exclude 规则时，必须能在真实目录里找到符号定义。
    ///
    /// 旧实现把"空 exclude"算成"排除所有文件"，文件列表被清空，
    /// 于是这个最普通的调用形态必然返回空——SymbolSearch 等工具就是这样集体失效的。
    #[test]
    fn finds_symbol_without_any_patterns() {
        let dir = std::env::temp_dir().join(format!("jarvis_symbol_it_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(
            dir.join("src").join("search.rs"),
            "pub fn search_in_dir(dir: &Path) -> String {\n    String::new()\n}\n",
        )
        .unwrap();

        let options = SymbolSearchOptions {
            include_patterns: &[],
            exclude_patterns: &[],
            ignore_dirs: &[],
            file_type: None,
        };
        let candidates =
            find_symbol_candidates(&dir, "search_in_dir", SymbolKind::Any, 50, &options);

        assert!(
            !candidates.is_empty(),
            "无 include/exclude 时应能找到 search_in_dir，实际返回空（空规则语义回归）"
        );
        assert!(candidates[0].path.ends_with("search.rs"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 同一场景下的引用查找：定义与调用两处都应被找到。
    #[test]
    fn finds_references_without_any_patterns() {
        let dir = std::env::temp_dir().join(format!("jarvis_ref_it_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(
            dir.join("src").join("caller.rs"),
            "use crate::search_in_dir;\n\npub fn run() {\n    let _ = search_in_dir();\n}\n",
        )
        .unwrap();

        let options = SymbolSearchOptions {
            include_patterns: &[],
            exclude_patterns: &[],
            ignore_dirs: &[],
            file_type: None,
        };
        let candidates = find_reference_candidates(&dir, "search_in_dir", 50, &options);

        assert!(
            !candidates.is_empty(),
            "无 include/exclude 时应能找到 search_in_dir 的引用，实际返回空"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 二期工作区语言推导：Maven/Gradle -> Java、go.mod -> Go、CMake/compile_commands -> C++
    #[test]
    fn infers_java_go_and_cpp_workspace_languages() {
        let dir = tempfile::tempdir().expect("创建临时目录失败");

        // 1) Maven 项目
        let maven_dir = dir.path().join("maven_app");
        std::fs::create_dir_all(&maven_dir).unwrap();
        std::fs::write(maven_dir.join("pom.xml"), "<project/>").unwrap();
        assert_eq!(
            infer_workspace_languages(&maven_dir),
            vec![LspLanguage::Java]
        );

        // 2) Gradle Kotlin DSL 项目
        let gradle_dir = dir.path().join("gradle_app");
        std::fs::create_dir_all(&gradle_dir).unwrap();
        std::fs::write(gradle_dir.join("build.gradle.kts"), "plugins {}").unwrap();
        assert_eq!(
            infer_workspace_languages(&gradle_dir),
            vec![LspLanguage::Java]
        );

        // 3) Go + C++ 混合工作区
        let hybrid_dir = dir.path().join("hybrid_app");
        std::fs::create_dir_all(&hybrid_dir).unwrap();
        std::fs::write(hybrid_dir.join("go.mod"), "module example.com/app\n").unwrap();
        std::fs::write(
            hybrid_dir.join("CMakeLists.txt"),
            "cmake_minimum_required(VERSION 3.20)\n",
        )
        .unwrap();
        assert_eq!(
            infer_workspace_languages(&hybrid_dir),
            vec![LspLanguage::Go, LspLanguage::Cpp]
        );

        // 4) 仅含 compile_commands.json 的 C/C++ 项目
        let cc_dir = dir.path().join("cc_app");
        std::fs::create_dir_all(&cc_dir).unwrap();
        std::fs::write(cc_dir.join("compile_commands.json"), "[]").unwrap();
        assert_eq!(infer_workspace_languages(&cc_dir), vec![LspLanguage::Cpp]);
    }
}
