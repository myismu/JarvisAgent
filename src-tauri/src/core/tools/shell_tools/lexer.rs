//! # lexer.rs — Shell 命令行引号感知词法与分段公共层
//!
//! 为 `path_analysis`、`execution`、`readonly`、`guards` 提供单一事实来源的
//! Shell 命令行分段、词法切分、落盘重定向识别与嵌套 Shell 包装器解包能力，
//! 彻底消除各模块各自做原始字节扫描导致的口径漂移、引号内符号误杀与漏判。
//!
//! ## Key Exports
//! - `ShellWord`：词法切分后的普通词元（保留引号与单引号元信息）
//! - `RedirectKind` / `ShellToken`：区分普通词元与引号外真实输出重定向操作符
//! - `ParsedSegment`：单个命令段的纯词元与输出重定向目标分离视图
//! - `split_segments()`：引号与转义感知的命令分段器
//! - `tokenize_segment()` / `parse_segment()` / `parse_segments()`：段级词法分析入口
//! - `has_file_redirect()`：判断命令（含嵌套 Shell 包装器）是否存在真实落盘重定向
//! - `is_harmless_redirect_target()`：判断重定向目标是否为空设备/无害流设备
//! - `strip_segment_prefix_words()`：剥离段首控制流关键字、环境变量赋值与无副作用包装器
//! - `extract_shell_wrapper()`：识别 `cmd /c` / `powershell -Command` / `bash -c` 等嵌套 Shell 调用
//! - `extract_command_basename()` / `is_valid_env_ident()` / `is_bash_control_prefix()`：通用词法辅助
//! - `parse_bash_env_assignment()` / `parse_ps_env_assignment()`：环境变量赋值解析
//!
//! ## Dependencies
//! - Internal: `crate::infra::shell_dialect`

use std::path::PathBuf;

use crate::infra::shell_dialect::ShellDialect;

/// 嵌套 Shell 包装器（如 `bash -c "powershell -Command ..."`）的最大递归解包深度，
/// 防止极端构造的递归命令触发栈溢出。
pub const MAX_SHELL_WRAPPER_DEPTH: usize = 4;

/// 词法切分后的单个普通 Shell 词元（等价于 Java 词法分析器里的 Token 值对象）。
///
/// 相比按空白硬切，本结构会把相邻的未引号片段和引号片段保留在同一词元内，
/// 例如 `PATH="/c/Users/沐/.cargo/bin:$PATH"` 会保持为单个词元，不会被劈成两截。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellWord {
    /// 去除语法引号并还原转义后的语义值
    pub value: String,
    /// 该词元在原命令中是否包含引号（单引号或双引号）
    pub quoted: bool,
    /// 是否整词仅由单引号包裹（Bash 单引号内 `$VAR` 不会展开）
    pub single_quoted: bool,
}

/// 引号外且未转义的输出重定向操作符类型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RedirectKind {
    /// 文件描述符复制或关闭（如 `2>&1`、`1>&2`、`>&2`、`>&-`），只调整流向、不落盘
    FdDup,
    /// 落盘输出重定向操作符（如 `>`、`>>`、`>|`、`2>`、`&>`、`*>` 等），
    /// 其目标路径由紧随其后的下一个 `ShellToken::Word` 承载
    Output,
}

/// 单个命令段词法分析后的统一词元流。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellToken {
    /// 普通词元（命令名、参数、环境变量赋值、重定向目标等）
    Word(ShellWord),
    /// 引号外真正的输出重定向操作符
    Redirect(RedirectKind),
}

/// 单个命令段的分离视图：将纯命令词元与真实输出重定向目标解耦。
///
/// 这样无论重定向写在末尾（`echo hi > a.txt`）、紧贴引号（`echo hi >"a.txt"`）
/// 还是写在段首（`> a.txt echo hi` / `2>/dev/null ls`），调用方都能直接拿到准确的
/// 段首命令名和全部落盘目标。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedSegment {
    /// 除去重定向操作符及其目标词元后的纯命令词元列表
    pub words: Vec<ShellWord>,
    /// 所有落盘输出重定向对应的目标词元（不含 `2>&1` / `1>&2` 这类 fd 复制）
    pub redirect_targets: Vec<ShellWord>,
    /// 是否存在缺少目标词元的残缺输出重定向（如末尾孤立的 `>`），保守按写盘对待
    pub has_dangling_redirect: bool,
}

/// 嵌套 Shell 包装器的解包结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnwrappedShellCommand {
    /// 内层是一个完整命令字符串（如 `bash -c "echo hi > a.txt"`、`cmd /c "del a.txt"`），
    /// 需按对应方言重新分段与词法解析
    Script {
        dialect: ShellDialect,
        command: String,
    },
    /// 内层直接以未引号的后续词元展开（如 `cmd /c del a.txt`、`powershell -Command Remove-Item a.txt`），
    /// 后续词元本身就是内层命令段
    InlineWords {
        dialect: ShellDialect,
        words: Vec<ShellWord>,
    },
}

/// 拆分引号与转义感知的命令段（`;`、`&&`、`||`、`|`、换行；Bash 下非重定向的单 `&`）。
pub fn split_segments(dialect: &ShellDialect, cmd: &str) -> Vec<String> {
    let mut segments: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let chars: Vec<char> = cmd.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        let ch = chars[i];

        if let Some(q) = quote {
            current.push(ch);
            // Bash 双引号内支持 `\"` / `\\` 转义；PowerShell 双引号内支持 `` `" `` 转义
            if q == '"' {
                if dialect.is_bash() && ch == '\\' && i + 1 < chars.len() {
                    i += 1;
                    current.push(chars[i]);
                    i += 1;
                    continue;
                }
                if !dialect.is_bash() && ch == '`' && i + 1 < chars.len() {
                    i += 1;
                    current.push(chars[i]);
                    i += 1;
                    continue;
                }
            } else if q == '\''
                && !dialect.is_bash()
                && ch == '\''
                && i + 1 < chars.len()
                && chars[i + 1] == '\''
            {
                // PowerShell 单引号内 `''` 是字面单引号，不退出引号态
                i += 1;
                current.push(chars[i]);
                i += 1;
                continue;
            }
            if ch == q {
                quote = None;
            }
            i += 1;
            continue;
        }

        // 引号外转义符：Bash 用 `\`，PowerShell 用反引号 `` ` ``，被转义的 `;` / `|` / `&` 不切段
        if dialect.is_bash() && ch == '\\' && i + 1 < chars.len() {
            current.push(ch);
            i += 1;
            current.push(chars[i]);
            i += 1;
            continue;
        }
        if !dialect.is_bash() && ch == '`' && i + 1 < chars.len() {
            current.push(ch);
            i += 1;
            current.push(chars[i]);
            i += 1;
            continue;
        }

        match ch {
            '\'' | '"' => {
                quote = Some(ch);
                current.push(ch);
                i += 1;
            }
            '\n' | '\r' | ';' => {
                push_non_empty_segment(&mut segments, &mut current);
                i += 1;
            }
            '|' => {
                // Bash 的 `>|` 是强制覆盖重定向操作符（noclobber override），不是管道符
                if dialect.is_bash() && i > 0 && chars[i - 1] == '>' {
                    current.push(ch);
                    i += 1;
                } else {
                    if i + 1 < chars.len() && chars[i + 1] == '|' {
                        i += 2;
                    } else {
                        i += 1;
                    }
                    push_non_empty_segment(&mut segments, &mut current);
                }
            }
            '&' => {
                if i + 1 < chars.len() && chars[i + 1] == '&' {
                    push_non_empty_segment(&mut segments, &mut current);
                    i += 2;
                } else if !dialect.is_bash() {
                    // PowerShell 单个 `&` 是调用操作符（`& "C:\...\cargo.exe"`），保留在段内
                    current.push(ch);
                    i += 1;
                } else {
                    // Bash：`2>&1`、`>&2`、`&>/dev/null` 中的 `&` 属于重定向语法，不切段
                    let prev_is_redir = i > 0 && matches!(chars[i - 1], '>' | '<');
                    let next_is_redir = i + 1 < chars.len() && chars[i + 1] == '>';
                    if prev_is_redir || next_is_redir {
                        current.push(ch);
                        i += 1;
                    } else {
                        push_non_empty_segment(&mut segments, &mut current);
                        i += 1;
                    }
                }
            }
            _ => {
                current.push(ch);
                i += 1;
            }
        }
    }

    push_non_empty_segment(&mut segments, &mut current);
    segments
}

fn push_non_empty_segment(segments: &mut Vec<String>, current: &mut String) {
    let trimmed = current.trim();
    if !trimmed.is_empty() {
        segments.push(trimmed.to_string());
    }
    current.clear();
}

/// 将单个命令段按 Shell 词法切分为 `ShellToken` 列表。
///
/// 关键设计：
/// 1. 引号内或被转义的 `>`（例如 `node -e "c=>c.charCodeAt(0)"`、`rg "=>"`、`echo \> x`）
///    一律归入 `ShellToken::Word`，永不误判为重定向；
/// 2. 引号外真正的输出重定向（`>`、`>>`、`>|`、`2>`、`&>`、`*>`、`2>&1`）会被独立切出为
///    `ShellToken::Redirect`，因此无论目标是否带引号、是否紧贴（如 `echo hi >"a.txt"`、
///    `echo "hi">/e/out.txt`），后续词元都能被准确识别为重定向目标。
pub fn tokenize_segment(dialect: &ShellDialect, segment: &str) -> Vec<ShellToken> {
    let mut tokens: Vec<ShellToken> = Vec::new();
    let mut value = String::new();
    let mut quote: Option<char> = None;
    let mut saw_quote = false;
    let mut all_single_quoted = true;
    let mut has_any_char = false;

    let chars: Vec<char> = segment.chars().collect();
    let mut i = 0;

    let flush_word = |tokens: &mut Vec<ShellToken>,
                      value: &mut String,
                      saw_quote: &mut bool,
                      all_single_quoted: &mut bool,
                      has_any_char: &mut bool| {
        if *has_any_char {
            tokens.push(ShellToken::Word(ShellWord {
                value: std::mem::take(value),
                quoted: *saw_quote,
                single_quoted: *saw_quote && *all_single_quoted,
            }));
            *saw_quote = false;
            *all_single_quoted = true;
            *has_any_char = false;
        }
    };

    while i < chars.len() {
        let ch = chars[i];

        if let Some(q) = quote {
            if q == '"' {
                if dialect.is_bash() && ch == '\\' && i + 1 < chars.len() {
                    let next = chars[i + 1];
                    if matches!(next, '"' | '\\' | '$' | '`') {
                        value.push(next);
                        i += 2;
                        continue;
                    }
                }
                if !dialect.is_bash() && ch == '`' && i + 1 < chars.len() {
                    let next = chars[i + 1];
                    value.push(next);
                    i += 2;
                    continue;
                }
            } else if q == '\''
                && !dialect.is_bash()
                && ch == '\''
                && i + 1 < chars.len()
                && chars[i + 1] == '\''
            {
                // PowerShell 单引号内两个连续单引号代表一个字面单引号
                value.push('\'');
                i += 2;
                continue;
            }
            if ch == q {
                quote = None;
            } else {
                value.push(ch);
            }
            i += 1;
            continue;
        }

        // 引号外空白：结束当前词元
        if ch == ' ' || ch == '\t' {
            flush_word(
                &mut tokens,
                &mut value,
                &mut saw_quote,
                &mut all_single_quoted,
                &mut has_any_char,
            );
            i += 1;
            continue;
        }

        // 引号外且未转义的 `>`：独立切出输出重定向操作符
        if ch == '>' {
            // 若紧邻左侧是未引号的流选择器（`0`..`9`、`&`、`*`），将其吸收进操作符；
            // 否则先刷出前一个普通词元，防止 `echo "hi">/e/out.txt` 或 `echo "1">a.txt` 粘连。
            let absorbed_prefix = if has_any_char && !saw_quote && is_redirect_stream_prefix(&value)
            {
                let prefix = std::mem::take(&mut value);
                saw_quote = false;
                all_single_quoted = true;
                has_any_char = false;
                Some(prefix)
            } else {
                flush_word(
                    &mut tokens,
                    &mut value,
                    &mut saw_quote,
                    &mut all_single_quoted,
                    &mut has_any_char,
                );
                None
            };

            i += 1;

            // `>>` / `2>>` / `&>>` / `*>>`：追加写文件
            if i < chars.len() && chars[i] == '>' {
                i += 1;
                tokens.push(ShellToken::Redirect(RedirectKind::Output));
                continue;
            }

            // Bash `>|`：强制覆盖重定向（noclobber override）
            if dialect.is_bash() && i < chars.len() && chars[i] == '|' {
                i += 1;
                tokens.push(ShellToken::Redirect(RedirectKind::Output));
                continue;
            }

            // `>&`：紧跟纯数字或 `-`（且左侧非 `&`/`*`）属于 fd 复制/关闭（`2>&1`、`1>&2`、`>&-`），
            // 不落盘；否则（如 Bash `>&out.txt`）仍会写盘。
            if i < chars.len() && chars[i] == '&' {
                let allow_fd_dup = !matches!(absorbed_prefix.as_deref(), Some("&" | "*"));
                if allow_fd_dup {
                    if let Some(dup_end) = match_fd_dup_target(&chars, i + 1) {
                        i = dup_end;
                        tokens.push(ShellToken::Redirect(RedirectKind::FdDup));
                        continue;
                    }
                }
                i += 1;
                tokens.push(ShellToken::Redirect(RedirectKind::Output));
                continue;
            }

            tokens.push(ShellToken::Redirect(RedirectKind::Output));
            continue;
        }

        // Bash 引号外反斜杠转义（如 `\>`、`\;` 按普通字面字符进入词元，不触发操作符）
        if dialect.is_bash() && ch == '\\' && i + 1 < chars.len() {
            has_any_char = true;
            all_single_quoted = false;
            value.push(chars[i + 1]);
            i += 2;
            continue;
        }

        // PowerShell 引号外反引号转义（如 `` `> `` 按普通字面字符进入词元）
        if !dialect.is_bash() && ch == '`' && i + 1 < chars.len() {
            has_any_char = true;
            all_single_quoted = false;
            value.push(chars[i + 1]);
            i += 2;
            continue;
        }

        if ch == '\'' || ch == '"' {
            has_any_char = true;
            saw_quote = true;
            if ch != '\'' {
                all_single_quoted = false;
            }
            quote = Some(ch);
            i += 1;
            continue;
        }

        has_any_char = true;
        all_single_quoted = false;
        value.push(ch);
        i += 1;
    }

    flush_word(
        &mut tokens,
        &mut value,
        &mut saw_quote,
        &mut all_single_quoted,
        &mut has_any_char,
    );
    tokens
}

/// 当前已累积的未引号前缀是否属于重定向流选择器（`0`..`9`、`&`、`*`）。
fn is_redirect_stream_prefix(prefix: &str) -> bool {
    matches!(prefix, "&" | "*") || (prefix.len() == 1 && prefix.as_bytes()[0].is_ascii_digit())
}

/// 匹配 `>&` 之后是否紧跟合法的文件描述符编号或 `-`（如 `2>&1`、`1>&2`、`>&-`），
/// 返回匹配结束下标；若后续连着普通文件名字符（如 `>&1a.txt`、`>&out.txt`）则返回 `None`。
fn match_fd_dup_target(chars: &[char], start: usize) -> Option<usize> {
    if start >= chars.len() {
        return None;
    }
    let end = if chars[start] == '-' {
        start + 1
    } else if chars[start].is_ascii_digit() {
        let mut cursor = start + 1;
        while cursor < chars.len() && chars[cursor].is_ascii_digit() {
            cursor += 1;
        }
        cursor
    } else {
        return None;
    };

    // 紧跟其后的字符必须是词边界（段尾、空白或下一个重定向符），否则属于文件名的一部分
    if end == chars.len() || matches!(chars[end], ' ' | '\t' | '>' | '<') {
        Some(end)
    } else {
        None
    }
}

/// 将单个命令段解析为 `ParsedSegment`（分离纯命令词元与输出重定向目标）。
pub fn parse_segment(dialect: &ShellDialect, segment: &str) -> ParsedSegment {
    let tokens = tokenize_segment(dialect, segment);
    let mut words: Vec<ShellWord> = Vec::new();
    let mut redirect_targets: Vec<ShellWord> = Vec::new();
    let mut has_dangling_redirect = false;
    let mut expect_redirect_target = false;

    for token in tokens {
        match token {
            ShellToken::Redirect(RedirectKind::FdDup) => {
                // 若前一个 `>` 后面紧跟着 fd 复制（病态语法），仍保守记录残缺重定向
                if expect_redirect_target {
                    has_dangling_redirect = true;
                    expect_redirect_target = false;
                }
            }
            ShellToken::Redirect(RedirectKind::Output) => {
                if expect_redirect_target {
                    has_dangling_redirect = true;
                }
                expect_redirect_target = true;
            }
            ShellToken::Word(word) => {
                if expect_redirect_target {
                    expect_redirect_target = false;
                    redirect_targets.push(word);
                } else {
                    words.push(word);
                }
            }
        }
    }

    if expect_redirect_target {
        has_dangling_redirect = true;
    }

    ParsedSegment {
        words,
        redirect_targets,
        has_dangling_redirect,
    }
}

/// 将整条命令行分段并解析为 `ParsedSegment` 列表。
pub fn parse_segments(dialect: &ShellDialect, cmd: &str) -> Vec<ParsedSegment> {
    split_segments(dialect, cmd)
        .into_iter()
        .map(|seg| parse_segment(dialect, &seg))
        .collect()
}

/// 判断重定向目标是否为不会落盘的空设备或标准流设备。
pub fn is_harmless_redirect_target(target: &str) -> bool {
    matches!(
        target.trim().to_ascii_lowercase().as_str(),
        "/dev/null" | "nul" | "$null" | "/dev/stdout" | "/dev/stderr" | "/dev/tty"
    )
}

/// 判断命令行（含嵌套 Shell 包装器）是否存在**真正落盘**的输出重定向。
///
/// 唯一口径：`execution`、`readonly` 均通过本函数判定，避免“拦截层”与“只读层”口径漂移：
/// - 引号内的 `>`（如 `node -e "c=>c.charCodeAt(0)"`、`rg "=>"`、`git commit -m "a -> b"`）不误判；
/// - 文件描述符复制（`2>&1`、`1>&2`、`>&-`）与空设备（`/dev/null`、`NUL`、`$null`）放行；
/// - 逐段逐个校验所有重定向，避免 `git status 2>/dev/null > out.txt` 因首个重定向无害而漏判；
/// - 递归检查 `cmd /c "..."`、`powershell -Command "..."`、`bash -c "..."` 等嵌套 Shell 包装器。
pub fn has_file_redirect(dialect: &ShellDialect, cmd: &str) -> bool {
    has_file_redirect_depth(dialect, cmd, 0)
}

fn has_file_redirect_depth(dialect: &ShellDialect, cmd: &str, depth: usize) -> bool {
    if depth > MAX_SHELL_WRAPPER_DEPTH {
        return false;
    }

    for seg in parse_segments(dialect, cmd) {
        if seg.has_dangling_redirect {
            return true;
        }
        if seg
            .redirect_targets
            .iter()
            .any(|target| !is_harmless_redirect_target(&target.value))
        {
            return true;
        }
        let body = strip_segment_prefix_words(dialect, &seg.words);
        if let Some(UnwrappedShellCommand::Script {
            dialect: inner_dialect,
            command: inner_cmd,
        }) = extract_shell_wrapper(body)
        {
            if has_file_redirect_depth(&inner_dialect, &inner_cmd, depth + 1) {
                return true;
            }
        }
    }

    false
}

/// 从单个命令段的词元切片中剥离前导控制关键字、环境变量赋值与无副作用包装器，
/// 返回以真实主命令开头的剩余词元切片。
///
/// - 纯环境设置段（`export PATH=...`、`$env:PATH = ...`）返回空切片；
/// - 内联前导赋值（`PATH="..." cargo test`）与包装器（`env`、`command`、`time`、`nice`、PowerShell `&`）
///   会被剥离，准确暴露后面的主命令词元。
pub fn strip_segment_prefix_words<'a>(
    dialect: &ShellDialect,
    words: &'a [ShellWord],
) -> &'a [ShellWord] {
    if words.is_empty() {
        return &[];
    }

    // PowerShell 纯 `$env:VAR = ...` 赋值段不含后续可执行命令
    if !dialect.is_bash() && parse_ps_env_assignment(words).is_some() {
        return &[];
    }

    let mut idx = 0;
    if dialect.is_bash() {
        while idx < words.len() && is_bash_control_prefix(&words[idx].value) {
            idx += 1;
        }
        if idx < words.len() && words[idx].value == "export" {
            return &[];
        }
    }

    while idx < words.len() {
        let val = words[idx].value.as_str();
        if dialect.is_bash() && parse_bash_env_assignment(val).is_some() {
            idx += 1;
            continue;
        }
        let lower = val.to_ascii_lowercase();
        if matches!(lower.as_str(), "env" | "command" | "time" | "nice")
            || (!dialect.is_bash() && val == "&")
        {
            idx += 1;
            continue;
        }
        break;
    }

    &words[idx..]
}

/// 识别显式嵌套 Shell 包装器（`cmd /c`、`powershell -Command/-c`、`pwsh -Command/-c`、`bash -c`、`sh -c`），
/// 提取内层待执行的 Shell 命令与对应方言。
///
/// 注意：只解包真正以 Shell 语法执行参数的 Shell 解释器，**刻意不解包** `node -e` / `python -c` /
/// `rg` / `awk` 等非 Shell 程序，避免把 JS/Python/正则代码当成 Shell 命令误判。
pub fn extract_shell_wrapper(words: &[ShellWord]) -> Option<UnwrappedShellCommand> {
    let head = words.first()?;
    let base = extract_command_basename(&head.value);

    match base.as_str() {
        "cmd" => {
            let mut idx = 1;
            while idx < words.len() {
                let lower = words[idx].value.to_ascii_lowercase();
                if matches!(lower.as_str(), "/c" | "/k") {
                    return unwrap_remaining(ShellDialect::PowerShell, &words[idx + 1..]);
                }
                if lower.starts_with('/') {
                    idx += 1;
                    continue;
                }
                break;
            }
            None
        }
        "powershell" | "pwsh" => {
            let mut idx = 1;
            while idx < words.len() {
                let lower = words[idx].value.to_ascii_lowercase();
                if matches!(lower.as_str(), "-command" | "-c") {
                    return unwrap_remaining(ShellDialect::PowerShell, &words[idx + 1..]);
                }
                // 跳过带一个参数值的 PowerShell 常规开关（如 `-ExecutionPolicy Bypass`）
                if matches!(
                    lower.as_str(),
                    "-executionpolicy" | "-ep" | "-windowstyle" | "-w" | "-workingdirectory"
                ) {
                    idx += 2;
                    continue;
                }
                // 跳过已由安全检查拦截的编码命令开关或脚本文件开关（不按纯命令串解包）
                if matches!(
                    lower.as_str(),
                    "-encodedcommand" | "-enc" | "-e" | "-file" | "-f"
                ) {
                    return None;
                }
                if lower.starts_with('-') {
                    idx += 1;
                    continue;
                }
                // 无显式 `-Command` 时，直接跟在 powershell 后的非 `.ps1` 参数也是内联命令
                if !lower.ends_with(".ps1") {
                    return unwrap_remaining(ShellDialect::PowerShell, &words[idx..]);
                }
                break;
            }
            None
        }
        "bash" | "sh" => {
            let bash_dialect = ShellDialect::Bash {
                program: PathBuf::from("bash"),
                git_bash: cfg!(windows),
            };
            let mut idx = 1;
            while idx < words.len() {
                let val = words[idx].value.as_str();
                let is_c_flag = val == "-c"
                    || (val.starts_with('-')
                        && !val.starts_with("--")
                        && val.len() > 1
                        && val[1..].chars().all(|c| c.is_ascii_alphabetic())
                        && val.contains('c'));
                if is_c_flag {
                    // `bash -c "<script>" [arg0 ...]`：`-c` 紧跟的第一个词元即脚本本体
                    let script = words.get(idx + 1)?;
                    return Some(UnwrappedShellCommand::Script {
                        dialect: bash_dialect,
                        command: script.value.clone(),
                    });
                }
                if val.starts_with('-') {
                    idx += 1;
                    continue;
                }
                break;
            }
            None
        }
        _ => None,
    }
}

fn unwrap_remaining(
    dialect: ShellDialect,
    remaining: &[ShellWord],
) -> Option<UnwrappedShellCommand> {
    if remaining.is_empty() {
        return None;
    }
    if remaining.len() == 1 && remaining[0].quoted {
        return Some(UnwrappedShellCommand::Script {
            dialect,
            command: remaining[0].value.clone(),
        });
    }
    Some(UnwrappedShellCommand::InlineWords {
        dialect,
        words: remaining.to_vec(),
    })
}

/// 提取命令词元的可执行文件基名（小写、去掉目录前缀和 `.exe`/`.cmd`/`.bat` 扩展名）。
pub fn extract_command_basename(raw_cmd: &str) -> String {
    let file_name = raw_cmd.rsplit(['/', '\\']).next().unwrap_or(raw_cmd);
    let lower = file_name.to_ascii_lowercase();
    for ext in [".exe", ".cmd", ".bat"] {
        if let Some(stem) = lower.strip_suffix(ext) {
            return stem.to_string();
        }
    }
    lower
}

/// 判断词元是否为 Bash 控制流前导关键字（如 `do` / `then` / `else` / `elif` / `!`）。
pub fn is_bash_control_prefix(word: &str) -> bool {
    matches!(word, "do" | "then" | "else" | "elif" | "!")
}

/// 判断字符串是否为合法环境变量标识符（字母或下划线开头，其余为字母/数字/下划线）。
pub fn is_valid_env_ident(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// 解析 Bash `NAME=VALUE` 形态环境变量赋值。
pub fn parse_bash_env_assignment(word: &str) -> Option<(&str, &str)> {
    let (name, rhs) = word.split_once('=')?;
    if is_valid_env_ident(name) {
        Some((name, rhs))
    } else {
        None
    }
}

/// 解析 PowerShell `$env:VAR = <expr>` / `$env:VAR += <expr>`（兼容带空格与无空格紧贴写法）。
pub fn parse_ps_env_assignment(words: &[ShellWord]) -> Option<(String, Vec<String>)> {
    let first = words.first()?.value.as_str();
    let lower = first.to_ascii_lowercase();

    // 紧贴写法：`$env:PATH="C:\a;"+$env:PATH` 或 `$env:PATH+=";C:\a"`
    if let Some(after_prefix) = strip_ps_env_prefix(&lower, first) {
        if let Some((var_part, rhs_first)) = split_ps_assignment_op(after_prefix) {
            if is_valid_env_ident(var_part) {
                let mut rhs = Vec::new();
                if !rhs_first.is_empty() {
                    rhs.push(rhs_first.to_string());
                }
                rhs.extend(words[1..].iter().map(|w| w.value.clone()));
                return Some((var_part.to_string(), rhs));
            }
        }
        // 分离写法：`$env:PATH = ...` / `$env:PATH += ...`
        if is_valid_env_ident(after_prefix)
            && words.len() >= 3
            && matches!(words[1].value.as_str(), "=" | "+=")
        {
            let rhs = words[2..].iter().map(|w| w.value.clone()).collect();
            return Some((after_prefix.to_string(), rhs));
        }
    }
    None
}

fn strip_ps_env_prefix<'a>(lower: &str, original: &'a str) -> Option<&'a str> {
    if lower.starts_with("$env:") {
        Some(&original[5..])
    } else if lower.starts_with("${env:") {
        let rest = &original[6..];
        rest.strip_suffix('}').or(Some(rest))
    } else {
        None
    }
}

fn split_ps_assignment_op(text: &str) -> Option<(&str, &str)> {
    if let Some((l, r)) = text.split_once("+=") {
        Some((l.trim_end_matches('}'), r))
    } else if let Some((l, r)) = text.split_once('=') {
        Some((l.trim_end_matches('}'), r))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bash() -> ShellDialect {
        ShellDialect::Bash {
            program: PathBuf::from("bash"),
            git_bash: true,
        }
    }

    fn ps() -> ShellDialect {
        ShellDialect::PowerShell
    }

    #[test]
    fn quoted_gt_is_never_treated_as_file_redirect() {
        let cases = [
            // 三条来自实测截图的只读 node -e 排查命令
            r#"node -e "const fs=require('fs');for(const p of ['node_modules','node_modules/vitest','node_modules/vite']){try{const s=fs.lstatSync(p);console.log(p,'=>',s.isSymbolicLink()?'SYMLINK->'+fs.readlinkSync(p):(s.isDirectory()?'DIR':'FILE size='+s.size));}catch(e){console.log(p,'=> ERR',e.code,e.message);}}""#,
            r#"node -e "const fs=require('fs');const base='node_modules/.pnpm/vitest/node_modules';for(const n of ['std-env','vite','@vitest']){console.log(n,'SYMLINK ->',base);}""#,
            r#"node -e "const fs=require('fs');console.log('codes:',[...'abc'].map(c=>c.charCodeAt(0)).join(','));""#,
            // 常见开发查询与提交命令
            r#"python -c "if x > 0: print('a -> b')""#,
            r#"rg "a => b" src/"#,
            r#"jq '.count > 0' data.json"#,
            r#"git commit -m "feat: a -> b""#,
            r#"git log --format="%h -> %s" -n 5"#,
            r#"echo "hello > world""#,
        ];
        for dialect in [bash(), ps()] {
            for cmd in cases {
                assert!(
                    !has_file_redirect(&dialect, cmd),
                    "引号内 `>` 不应被误判为落盘重定向 (dialect={dialect:?}): {cmd}"
                );
            }
        }
    }

    #[test]
    fn escaped_gt_is_not_redirect() {
        assert!(!has_file_redirect(&bash(), r"echo a \> b"));
        assert!(!has_file_redirect(&ps(), "echo a `> b"));
        assert!(!has_file_redirect(
            &bash(),
            r#"node -e "console.log(\"a => b\")""#
        ));
        assert!(!has_file_redirect(
            &ps(),
            "node -e \"console.log(`\"a => b`\")\""
        ));
    }

    #[test]
    fn detects_all_real_file_redirects_including_attached_quoted_and_chained() {
        let cases = [
            "echo hi > a.txt",
            "echo hi >> a.txt",
            r#"echo hi >"a.txt""#,
            "echo hi >'a.txt'",
            r#"echo "hi">/e/out.txt"#,
            r#"echo "hi">"/e/out.txt""#,
            "echo hi 2> err.log",
            "echo hi &> all.log",
            "echo hi &>> all.log",
            "echo hi *> all.log",
            "git status > out.txt",
            "git status 2>/dev/null > out.txt",
            "npm -v && echo hack > a.ts",
            "> truncate.txt",
            "> out.txt echo hi",
            r#"echo "a > b" > "out.txt""#,
            r#"cmd /c "echo hi > a.txt""#,
            r#"powershell -Command "echo hi > a.txt""#,
            r#"bash -c "echo hi > a.txt""#,
        ];
        for dialect in [bash(), ps()] {
            for cmd in cases {
                assert!(
                    has_file_redirect(&dialect, cmd),
                    "真实落盘重定向必须检出 (dialect={dialect:?}): {cmd}"
                );
            }
        }
        // Bash 专属强制覆盖重定向 `>|` 与 `>&file`
        assert!(has_file_redirect(&bash(), "echo hi >| out.txt"));
        assert!(has_file_redirect(&bash(), r#"echo hi >|"out.txt""#));
        assert!(has_file_redirect(&bash(), "echo hi >&out.txt"));
        // PowerShell 反斜杠不是转义符：`"C:\dir\" > out.txt` 的 `>` 在引号外
        assert!(has_file_redirect(&ps(), r#"echo "C:\dir\" > out.txt"#));
    }

    #[test]
    fn allows_harmless_redirects_and_fd_duplications() {
        let cases = [
            "echo hi 2>&1",
            "echo hi 1>&2",
            r#"cmd /c "echo log 1>&2""#,
            r#"cmd /c "exit 3" 2>&1"#,
            "ls 2>/dev/null",
            "ls &>/dev/null",
            "ls > /dev/null 2>&1",
            "dir foo 2>NUL",
            "chcp 65001 > $null",
            r#"ls -d ~/Desktop "$USERPROFILE/Desktop" 2>/dev/null; echo "HOME=$HOME""#,
            r#"bash -c "echo 'a -> b' 2>&1""#,
        ];
        for dialect in [bash(), ps()] {
            for cmd in cases {
                assert!(
                    !has_file_redirect(&dialect, cmd),
                    "无害重定向与 fd 复制不应判为落盘 (dialect={dialect:?}): {cmd}"
                );
            }
        }
    }

    #[test]
    fn parse_segment_separates_attached_quoted_redirect_target() {
        let parsed = parse_segment(&bash(), r#"echo "hi">"/e/other/out.txt""#);
        let words: Vec<&str> = parsed.words.iter().map(|w| w.value.as_str()).collect();
        let targets: Vec<&str> = parsed
            .redirect_targets
            .iter()
            .map(|w| w.value.as_str())
            .collect();
        assert_eq!(words, vec!["echo", "hi"]);
        assert_eq!(targets, vec!["/e/other/out.txt"]);
        assert!(!parsed.has_dangling_redirect);
    }
}
