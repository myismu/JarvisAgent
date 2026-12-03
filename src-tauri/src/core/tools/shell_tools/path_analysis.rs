//! # path_analysis.rs — Shell 命令分段词法与项目外路径语义角色解析器
//!
//! 将 Shell 命令行按引号感知规则切分为独立命令段，在每段内识别环境变量赋值、
//! 重定向目标、段首可执行文件、受管技能脚本与普通参数，把落在项目目录外的路径按语义角色分类，
//! 彻底解决“出现任何外部路径就一律当成越界写文件硬拒”的误杀问题。
//!
//! ## Key Exports
//! - `CommandPathAnalysis`: 命令中项目外路径按语义角色分类的结构化结果
//! - `analyze_command_paths()`: 按当前方言与运行环境解析命令路径角色（生产入口）
//! - `analyze_command_paths_with()`: 可注入方言/系统 PATH/受管技能目录的纯函数解析器（测试与扩展入口）
//! - `managed_skills_dir()`: 返回应用受管 `skills/` 根目录（与 `tools::load_all_skills` 同源）
//! - `strip_leading_env_and_wrappers()`: 剥离段首环境变量赋值与无副作用包装器，提取真实主命令词元
//!
//! ## Dependencies
//! - Internal: `crate::infra::shell_dialect`, `crate::infra::shell_env`, `crate::infra::config::data_paths`,
//!   `crate::core::tools::framework::permission`
//!
//! ## Constraints
//! - 外层策略判定（`policy_guard`）与内层执行二道门（`execution`）必须共用本模块，保证唯一口径
//! - `..` 路径遍历与不可静态解析的环境变量构造路径一律返回 `Err` 硬拦截，不进入后续审批流

use std::path::{Path, PathBuf};

use crate::core::tools::framework::permission::{has_parent_dir_segment, is_within_workspace};
use crate::core::tools::shell_tools::regexes::READONLY_GIT_ARGS;
use crate::infra::shell_dialect::ShellDialect;
use crate::infra::shell_env;

/// 命令中项目外路径按语义角色分类的结构化结果。
///
/// 相当于把旧版的扁平 `Vec<String>` 升级为三桶角色模型，让策略层 `policy::judge`
/// 能精确区分“明确越界写”“工具链/受管脚本”“意图不明外路径”：
/// - `write_targets`：明确写入项目外 → 所有权限档位一律硬拒绝（Deny）
/// - `toolchain_paths`：不在系统 PATH 中的外部工具链/可执行文件/受管技能脚本 → 选项 2.2（可「本项目允许」持久化）
/// - `opaque_external_paths`：静态分析无法确认为只读还是写入的外部路径 → 只读命令走 `read_outside`，非只读命令走方案 B（全档位强制人工确认 Ask）
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommandPathAnalysis {
    pub write_targets: Vec<String>,
    pub toolchain_paths: Vec<String>,
    pub opaque_external_paths: Vec<String>,
}

impl CommandPathAnalysis {
    /// 是否完全未涉及任何项目外路径
    pub fn is_empty(&self) -> bool {
        self.write_targets.is_empty()
            && self.toolchain_paths.is_empty()
            && self.opaque_external_paths.is_empty()
    }

    /// 合并所有项目外路径（去重保序），供只读命令走跨目录只读或旧扁平口径复用
    pub fn all_outside_paths(&self) -> Vec<String> {
        let mut out = Vec::new();
        for list in [
            &self.write_targets,
            &self.toolchain_paths,
            &self.opaque_external_paths,
        ] {
            for p in list {
                push_unique(&mut out, p.clone());
            }
        }
        out
    }

    /// 合并全部非写目标外部路径（用于只读命令的 `read_outside` 收集）
    pub fn readonly_outside_paths(&self) -> Vec<String> {
        let mut out = Vec::new();
        for list in [&self.toolchain_paths, &self.opaque_external_paths] {
            for p in list {
                push_unique(&mut out, p.clone());
            }
        }
        out
    }
}

/// 允许作为“临时工具链/搜索路径”识别的只读环境变量白名单（大小写不敏感）。
///
/// 注意：刻意不收录 `LD_PRELOAD` / `DYLD_INSERT_LIBRARIES` / `BASH_ENV` / `PROMPT_COMMAND`
/// 等可用于代码注入或劫持执行流的危险变量。
const ALLOWED_SEARCH_PATH_ENV_VARS: &[&str] = &[
    "PATH",
    "CARGO_HOME",
    "RUSTUP_HOME",
    "JAVA_HOME",
    "GOROOT",
    "GOPATH",
    "VIRTUAL_ENV",
    "CONDA_PREFIX",
    "NVM_DIR",
    "PNPM_HOME",
    "NODE_PATH",
    "PYTHONPATH",
];

/// 以冒号/分号分隔的多路径列表型环境变量（其余白名单变量按单路径处理）
const MULTI_PATH_ENV_VARS: &[&str] = &["PATH", "GOPATH", "NODE_PATH", "PYTHONPATH"];

/// 沙箱内禁止通过赋值设置的代码注入/执行劫持类高危环境变量
const DANGEROUS_INJECTION_ENV_VARS: &[&str] = &[
    "LD_PRELOAD",
    "LD_LIBRARY_PATH",
    "DYLD_INSERT_LIBRARIES",
    "DYLD_LIBRARY_PATH",
    "BASH_ENV",
    "ENV",
    "PROMPT_COMMAND",
    "IFS",
];

/// 常见解释器名（用于识别“解释器 + 受管技能脚本”模式）
const SCRIPT_INTERPRETERS: &[&str] = &[
    "python",
    "python3",
    "py",
    "node",
    "deno",
    "bun",
    "bash",
    "sh",
    "pwsh",
    "powershell",
];

/// 文本处理/正则匹配类命令（其首个非选项参数或 `-e` 参数是内联代码/正则，而非 POSIX 路径）
const TEXT_PATTERN_COMMANDS: &[&str] = &[
    "awk", "gawk", "mawk", "sed", "grep", "egrep", "fgrep", "rg", "perl",
];

/// 明确指向“写入/输出目标”的长选项（适用于绝大多数 CLI 工具）
const ALWAYS_WRITE_OPTIONS: &[&str] = &[
    "--prefix",
    "--target-dir",
    "--out-dir",
    "--outdir",
    "--output",
    "--output-dir",
    "--dest",
    "--destdir",
    "--install-dir",
    "--store-dir",
    "--write-out",
];

/// 会写入外部项目（例如生成 `target/` 或修改 `Cargo.lock`）的 cargo 子命令
const MUTATING_CARGO_SUBCOMMANDS: &[&str] = &[
    "build", "test", "run", "check", "clippy", "doc", "bench", "update", "add", "remove",
    "install", "publish", "fix", "fmt", "clean", "package", "vendor",
];

/// 词法切分后的单个 Shell 词元。
///
/// 相比旧版 `split_command_tokens`，这里把相邻的未引号片段和引号片段保留在同一词元内，
/// 例如 `PATH="/c/Users/沐/.cargo/bin:$PATH"` 不再被硬劈成 `PATH=` 和 `"/c/..."` 两截。
#[derive(Debug, Clone, PartialEq, Eq)]
struct ShellWord {
    /// 去除语法引号后的语义值
    value: String,
    /// 是否出现过引号
    quoted: bool,
    /// 是否整词被单引号包裹（Bash 单引号内 `$VAR` 不展开）
    single_quoted: bool,
}

/// 解析重定向词元的结果
enum RedirectParse {
    /// 不是重定向词元
    NotRedirect,
    /// 无害重定向（`2>&1`、`1>&2`、`/dev/null`、`nul`、`$null` 等）
    Harmless,
    /// 独立重定向操作符（如 `>`、`>>`、`2>`），目标在下一个词元
    NeedsNextWord,
    /// 紧贴形态的落盘重定向（如 `>/e/out.txt`），已提取目标路径文本
    Target(String),
}

/// 返回应用受管 `skills/` 根目录（与 `core::tools::load_all_skills()` 同源）。
///
/// 使用非 panic 版 `try_data_root()`，在单元测试未初始化 `AGENT_HOME_DIR` 时安全返回 `None`。
pub fn managed_skills_dir() -> Option<PathBuf> {
    let data_dir = crate::infra::config::data_paths::try_data_root()?;
    Some(data_dir.parent().unwrap_or(data_dir).join("skills"))
}

/// 生产入口：按当前执行方言、最新可信系统 `PATH` 与受管技能根目录解析命令中的外部路径角色。
pub fn analyze_command_paths(cmd: &str, workspace: &Path) -> Result<CommandPathAnalysis, String> {
    let dialect = crate::infra::shell_dialect::current();
    let system_path_dirs = shell_env::subprocess_path_dirs();
    let skills_dir = managed_skills_dir();
    analyze_command_paths_with(
        &dialect,
        cmd,
        workspace,
        &system_path_dirs,
        skills_dir.as_deref(),
    )
}

/// 纯函数入口：显式注入方言、可信系统 `PATH` 目录列表与受管技能目录，便于单元测试全覆盖。
pub fn analyze_command_paths_with(
    dialect: &ShellDialect,
    cmd: &str,
    workspace: &Path,
    system_path_dirs: &[PathBuf],
    managed_skills_dir: Option<&Path>,
) -> Result<CommandPathAnalysis, String> {
    let mut analysis = CommandPathAnalysis::default();

    for segment in split_segments(dialect, cmd) {
        let words = tokenize_segment(dialect, &segment);
        if words.is_empty() {
            continue;
        }
        analyze_segment(
            dialect,
            &words,
            workspace,
            system_path_dirs,
            managed_skills_dir,
            &mut analysis,
        )?;
    }

    Ok(analysis)
}

/// 从单个命令段中剥离前导控制关键字、环境变量赋值与无副作用包装器，返回剩余词元列表。
///
/// 供 `policy_guard::command_prefix_scope` 复用，避免 `PATH="/c/..." cargo test`
/// 被当成非白名单命令整串做精确匹配，而是准确提取出主命令 `cargo test`。
pub fn strip_leading_env_and_wrappers(dialect: &ShellDialect, segment: &str) -> Vec<String> {
    let words = tokenize_segment(dialect, segment);
    if words.is_empty() {
        return Vec::new();
    }

    // PowerShell 纯 `$env:VAR = ...` 赋值段没有后续主命令，返回空
    if !dialect.is_bash() && parse_ps_env_assignment(&words).is_some() {
        return Vec::new();
    }

    let mut idx = 0;
    // 跳过 Bash 控制流关键字（如 `do printf ...`、`then cargo ...`）
    if dialect.is_bash() {
        while idx < words.len() && is_bash_control_prefix(&words[idx].value) {
            idx += 1;
        }
    }

    // `export VAR=...` 整段都是环境设置，不含实际可执行命令
    if dialect.is_bash() && idx < words.len() && words[idx].value == "export" {
        return Vec::new();
    }

    // 跳过段首前导赋值（`PATH=...`）与包装器（`env` / `command` / `time` / `nice` / `&`）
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

    words[idx..].iter().map(|w| w.value.clone()).collect()
}

/// 分析单个命令段内的全部词元。
fn analyze_segment(
    dialect: &ShellDialect,
    words: &[ShellWord],
    workspace: &Path,
    system_path_dirs: &[PathBuf],
    managed_skills_dir: Option<&Path>,
    analysis: &mut CommandPathAnalysis,
) -> Result<(), String> {
    let git_bash = dialect.is_git_bash();
    let mut idx = 0;

    // 1. PowerShell 环境变量赋值语句：`$env:PATH = ...` / `$env:PATH += ...`
    if !dialect.is_bash() {
        if let Some((var_name, rhs_words)) = parse_ps_env_assignment(words) {
            analyze_env_assignment(
                dialect,
                &var_name,
                &rhs_words,
                workspace,
                system_path_dirs,
                analysis,
            )?;
            return Ok(());
        }
    }

    // 2. Bash 控制流前缀关键字（`do` / `then` / `else` / `elif` / `!`）
    if dialect.is_bash() {
        while idx < words.len() && is_bash_control_prefix(&words[idx].value) {
            idx += 1;
        }
    }
    if idx >= words.len() {
        return Ok(());
    }

    // 3. Bash `export VAR=val ...` 语句
    if dialect.is_bash() && words[idx].value == "export" {
        idx += 1;
        while idx < words.len() {
            let w = &words[idx];
            if w.value.starts_with('-') {
                idx += 1;
                continue;
            }
            if let Some((var_name, rhs)) = parse_bash_env_assignment(&w.value) {
                analyze_env_assignment(
                    dialect,
                    var_name,
                    &[rhs.to_string()],
                    workspace,
                    system_path_dirs,
                    analysis,
                )?;
            }
            idx += 1;
        }
        return Ok(());
    }

    // 4. 段首前导赋值（如 `PATH="/c/...:$PATH" cargo test`）与包装器（`env`、`command`、`time`、`nice`、`&`）
    while idx < words.len() {
        let w = &words[idx];
        if dialect.is_bash() {
            if let Some((var_name, rhs)) = parse_bash_env_assignment(&w.value) {
                analyze_env_assignment(
                    dialect,
                    var_name,
                    &[rhs.to_string()],
                    workspace,
                    system_path_dirs,
                    analysis,
                )?;
                idx += 1;
                continue;
            }
        }
        let lower = w.value.to_ascii_lowercase();
        if matches!(lower.as_str(), "env" | "command" | "time" | "nice")
            || (!dialect.is_bash() && w.value == "&")
        {
            idx += 1;
            continue;
        }
        break;
    }

    if idx >= words.len() {
        return Ok(());
    }

    // 5. 段首真正的可执行文件词元
    let cmd_word = &words[idx];
    let cmd_basename = extract_command_basename(&cmd_word.value);
    analyze_executable_word(dialect, cmd_word, workspace, system_path_dirs, analysis)?;
    idx += 1;

    // 预先判断该段是否属于只读的 git / tar / cargo（供跨目录选项是否算写目标使用）
    let arg_values: Vec<&str> = words[idx..].iter().map(|w| w.value.as_str()).collect();
    let git_sub_is_readonly = cmd_basename == "git" && git_subcommand_is_readonly(&arg_values);
    let tar_is_list_only = cmd_basename == "tar" && tar_args_are_list_only(&arg_values);
    let cargo_sub_is_mutating =
        cmd_basename == "cargo" && cargo_subcommand_is_mutating(&arg_values);

    // 文本处理命令（awk/sed/grep/rg/perl）内联脚本/正则位置跟踪
    let is_text_pattern_cmd = TEXT_PATTERN_COMMANDS.contains(&cmd_basename.as_str());
    let mut pattern_consumed = false;
    let mut has_explicit_pattern_flag = false;

    // 解释器（python/node/bash/...）首个脚本文件位置跟踪
    let is_interpreter = SCRIPT_INTERPRETERS.contains(&cmd_basename.as_str());
    let mut interpreter_script_checked = false;

    // 跨词元状态标记
    let mut expect_redirect_target = false;
    let mut expect_write_option_value = false;
    let mut expect_inline_pattern = false;
    let mut expect_interpreter_non_path_value = false;

    while idx < words.len() {
        let w = &words[idx];
        idx += 1;

        // 5a. 上一个词是独立重定向符（如 `>`、`>>`、`2>`）→ 当前词是明确落盘目标
        if expect_redirect_target {
            expect_redirect_target = false;
            if is_harmless_redirect_target(&w.value) {
                continue;
            }
            classify_explicit_write_target(
                dialect,
                &w.value,
                w.single_quoted,
                workspace,
                analysis,
            )?;
            continue;
        }

        // 5b. 检测当前词是否为重定向（独立或紧贴）
        if !w.quoted {
            match parse_redirection_word(&w.value) {
                RedirectParse::Harmless => continue,
                RedirectParse::NeedsNextWord => {
                    expect_redirect_target = true;
                    continue;
                }
                RedirectParse::Target(target) => {
                    classify_explicit_write_target(dialect, &target, false, workspace, analysis)?;
                    continue;
                }
                RedirectParse::NotRedirect => {}
            }
        }

        // 5c. 上一个词是明确写选项（如 `--target-dir`、`-o`、`--prefix`）→ 当前词是写目标
        if expect_write_option_value {
            expect_write_option_value = false;
            classify_explicit_write_target(
                dialect,
                &w.value,
                w.single_quoted,
                workspace,
                analysis,
            )?;
            continue;
        }

        // 5d. 上一个词是 `-e` / `--regexp` 等内联模式开关 → 跳过 POSIX 路径误判
        if expect_inline_pattern {
            expect_inline_pattern = false;
            has_explicit_pattern_flag = true;
            continue;
        }

        // 5e. 解释器非路径选项值（如 `python -m http.server` / `python -c "print(1)"`）
        if expect_interpreter_non_path_value {
            expect_interpreter_non_path_value = false;
            // `-c` / `-e` 里的代码串若包含项目外路径（如 open('/outside')），仍检查常规路径但不当成受管技能脚本
            classify_general_argument(
                dialect,
                &w.value,
                w.single_quoted,
                git_bash,
                workspace,
                analysis,
            )?;
            continue;
        }

        // 5f. `dd of=/outside/file` 特殊写目标写法
        if cmd_basename == "dd" {
            if let Some(val) = w.value.strip_prefix("of=") {
                classify_explicit_write_target(dialect, val, w.single_quoted, workspace, analysis)?;
                continue;
            }
        }

        // 5g. 检查选项与开关（`-xxx` / `--opt=val` / Windows `/F` 开关）
        if is_option_word(dialect, &w.value) {
            let lower_opt = w.value.to_ascii_lowercase();

            // 文本处理命令的 `-e`/`--expression`/`--regexp` 与 `-f`/`--file`
            if is_text_pattern_cmd {
                if matches!(lower_opt.as_str(), "-e" | "--expression" | "--regexp") {
                    expect_inline_pattern = true;
                    continue;
                }
                if lower_opt.starts_with("--expression=") || lower_opt.starts_with("--regexp=") {
                    has_explicit_pattern_flag = true;
                    continue;
                }
                if matches!(lower_opt.as_str(), "-f" | "--file") {
                    has_explicit_pattern_flag = true;
                    continue;
                }
                if let Some((_, file_val)) = split_long_option(&w.value) {
                    if lower_opt.starts_with("--file=") {
                        has_explicit_pattern_flag = true;
                        classify_general_argument(
                            dialect,
                            file_val,
                            w.single_quoted,
                            git_bash,
                            workspace,
                            analysis,
                        )?;
                        continue;
                    }
                }
            }

            // 解释器的 `-c` / `-e` / `-m`（不视为脚本文件路径）
            if is_interpreter && matches!(lower_opt.as_str(), "-c" | "-e" | "-m" | "-command") {
                interpreter_script_checked = true;
                expect_interpreter_non_path_value = true;
                continue;
            }

            // 明确外部写选项（带 `=` 粘连形态 vs 分离形态）
            if let Some(write_val) = extract_attached_write_option_value(
                &cmd_basename,
                &w.value,
                git_sub_is_readonly,
                tar_is_list_only,
                cargo_sub_is_mutating,
            ) {
                classify_explicit_write_target(
                    dialect,
                    write_val,
                    w.single_quoted,
                    workspace,
                    analysis,
                )?;
                continue;
            }
            if is_separate_write_option(
                &cmd_basename,
                &w.value,
                git_sub_is_readonly,
                tar_is_list_only,
                cargo_sub_is_mutating,
            ) {
                expect_write_option_value = true;
                continue;
            }

            // 普通 `--opt=value`：右侧值若是外部路径，按常规参数检测（防 `--config=/outside` 漏检）
            if let Some((_, opt_val)) = split_long_option(&w.value) {
                classify_general_argument(
                    dialect,
                    opt_val,
                    w.single_quoted,
                    git_bash,
                    workspace,
                    analysis,
                )?;
            }
            continue;
        }

        // 5h. 文本处理命令（awk/sed/grep/rg/perl）的第一个位置参数是内联程序/正则，不按 POSIX 绝对路径误杀
        if is_text_pattern_cmd && !pattern_consumed && !has_explicit_pattern_flag {
            pattern_consumed = true;
            continue;
        }

        // 5i. 解释器执行的第一个位置参数：若落在受管 `skills/` 目录下，归入 `toolchain_paths`（选项 2.2）
        if is_interpreter && !interpreter_script_checked {
            interpreter_script_checked = true;
            if try_classify_managed_skill_script(
                dialect,
                &w.value,
                w.single_quoted,
                git_bash,
                workspace,
                managed_skills_dir,
                analysis,
            )? {
                continue;
            }
        }

        // 5j. 常规位置参数路径检测
        classify_general_argument(
            dialect,
            &w.value,
            w.single_quoted,
            git_bash,
            workspace,
            analysis,
        )?;
    }

    Ok(())
}

/// 校验并归类环境变量赋值（白名单工具链搜索路径 vs 高危注入变量 vs 普通变量）。
fn analyze_env_assignment(
    dialect: &ShellDialect,
    var_name: &str,
    rhs_tokens: &[String],
    workspace: &Path,
    system_path_dirs: &[PathBuf],
    analysis: &mut CommandPathAnalysis,
) -> Result<(), String> {
    let upper = var_name.to_ascii_uppercase();

    // 1. 高危代码注入/执行劫持变量：沙箱内一律硬拦截
    if DANGEROUS_INJECTION_ENV_VARS.contains(&upper.as_str()) {
        return Err(format!(
            "沙箱限制：禁止在沙箱会话内修改高风险环境变量 '{}'。",
            var_name
        ));
    }

    // 2. 白名单只读工具链搜索变量：按路径列表拆分校验并归入 `toolchain_paths`（已在系统 PATH 内则豁免）
    if ALLOWED_SEARCH_PATH_ENV_VARS.contains(&upper.as_str()) {
        let is_multi = MULTI_PATH_ENV_VARS.contains(&upper.as_str());
        let entries = split_env_path_entries(dialect, rhs_tokens, is_multi);
        let git_bash = dialect.is_git_bash();

        for entry in entries {
            let trimmed = entry.trim().trim_matches('"').trim_matches('\'').trim();
            if trimmed.is_empty() {
                continue;
            }
            // 保留原有变量引用（如 `$PATH`、`${PATH}`、`$env:PATH`、`%PATH%`）属于合法拼接
            if is_safe_self_env_ref(dialect, trimmed, &upper) {
                continue;
            }
            // 允许对已知主目录变量（`$HOME`、`${HOME}`、`$env:USERPROFILE`、`~`）静态展开
            let expanded = match expand_known_home_in_toolchain_entry(dialect, trimmed) {
                Some(path) => path,
                None => trimmed.to_string(),
            };
            // 展开后若仍残留未知环境变量引用，无法静态验证目标目录，保守硬拦截
            if has_unresolved_env_var(dialect, &expanded) {
                return Err(format!(
                    "沙箱限制：环境变量 '{}' 赋值包含无法静态校验的变量引用 '{}'，请使用明确路径或 $HOME / $env:USERPROFILE。",
                    var_name, trimmed
                ));
            }
            let normalized = normalize_candidate_path(&expanded, dialect, git_bash);
            if has_parent_dir_segment(&normalized) {
                return Err(format!(
                    "沙箱限制：环境变量 '{}' 中的路径 '{}' 包含不安全的 '..' 目录遍历。",
                    var_name, trimmed
                ));
            }
            if is_absolute_path_str(&normalized)
                && !is_within_workspace(&normalized, Some(workspace))
            {
                // 精修口径：若该目录本就位于当前可信系统/用户 PATH 内，未扩大信任面，免除冗余弹卡
                if !shell_env::is_path_in_system_path(
                    Path::new(&normalized),
                    false,
                    system_path_dirs,
                ) {
                    push_unique(&mut analysis.toolchain_paths, normalized);
                }
            }
        }
        return Ok(());
    }

    // 3. 其他普通环境变量赋值：按常规参数检查其值是否夹带项目外路径或绕过写法
    let git_bash = dialect.is_git_bash();
    for tok in rhs_tokens {
        if tok == "+" {
            continue;
        }
        classify_general_argument(dialect, tok, false, git_bash, workspace, analysis)?;
    }
    Ok(())
}

/// 校验并归类每个命令段的段首可执行文件。
///
/// 与旧版“无脑跳过全局 `i == 0`”不同，这里对每段（含链式后段、PowerShell `& "exe"`）统一执行：
/// - 含 `..` 遍历或未知环境变量构造 → 返回 `Err`；
/// - 项目外绝对路径的可执行文件：若其直接父目录已在系统/用户可信 `PATH` 中，直接豁免；
///   否则归入 `toolchain_paths` 走选项 2.2 首次确认与持久化授权。
fn analyze_executable_word(
    dialect: &ShellDialect,
    word: &ShellWord,
    workspace: &Path,
    system_path_dirs: &[PathBuf],
    analysis: &mut CommandPathAnalysis,
) -> Result<(), String> {
    let raw = word.value.trim();
    if raw.is_empty() {
        return Ok(());
    }
    let git_bash = dialect.is_git_bash();
    let expanded = match expand_known_home_in_toolchain_entry(dialect, raw) {
        Some(p) => p,
        None => raw.to_string(),
    };
    if !word.single_quoted && has_unresolved_env_var(dialect, &expanded) {
        return Err(format!(
            "沙箱限制：可执行文件路径包含无法静态校验的环境变量引用 '{}'。",
            raw
        ));
    }
    let normalized = normalize_candidate_path(&expanded, dialect, git_bash);
    if has_parent_dir_segment(&normalized) {
        return Err(format!(
            "沙箱限制：可执行文件路径 '{}' 包含不安全的 '..' 目录遍历。",
            raw
        ));
    }
    if is_absolute_path_str(&normalized)
        && !is_within_workspace(&normalized, Some(workspace))
        && !shell_env::is_path_in_system_path(Path::new(&normalized), true, system_path_dirs)
    {
        push_unique(&mut analysis.toolchain_paths, normalized);
    }
    Ok(())
}

/// 归类明确写目标（落盘重定向目标、明确写目录/输出选项值）。
fn classify_explicit_write_target(
    dialect: &ShellDialect,
    raw: &str,
    single_quoted: bool,
    workspace: &Path,
    analysis: &mut CommandPathAnalysis,
) -> Result<(), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || is_harmless_redirect_target(trimmed) {
        return Ok(());
    }
    let git_bash = dialect.is_git_bash();
    check_general_env_bypass(dialect, trimmed, single_quoted)?;
    let normalized = normalize_candidate_path(trimmed, dialect, git_bash);

    if has_parent_dir_segment(&normalized) {
        let combined = workspace.join(&normalized);
        let combined_str = combined.to_string_lossy().into_owned();
        if !is_within_workspace(&combined_str, Some(workspace)) {
            return Err(format!(
                "沙箱限制：写入目标路径 '{}' 包含逃逸项目目录的 '..' 遍历。",
                trimmed
            ));
        }
        return Ok(());
    }

    if is_absolute_path_str(&normalized) && !is_within_workspace(&normalized, Some(workspace)) {
        push_unique(&mut analysis.write_targets, normalized);
    }
    Ok(())
}

/// 若解释器脚本参数落在应用受管 `skills/` 目录下，归入 `toolchain_paths` 并返回 `Ok(true)`。
fn try_classify_managed_skill_script(
    dialect: &ShellDialect,
    raw: &str,
    single_quoted: bool,
    git_bash: bool,
    workspace: &Path,
    managed_skills_dir: Option<&Path>,
    analysis: &mut CommandPathAnalysis,
) -> Result<bool, String> {
    let Some(skills_root) = managed_skills_dir else {
        return Ok(false);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(false);
    }
    check_general_env_bypass(dialect, trimmed, single_quoted)?;
    let normalized = normalize_candidate_path(trimmed, dialect, git_bash);
    if has_parent_dir_segment(&normalized) {
        return Ok(false);
    }
    if is_absolute_path_str(&normalized)
        && !is_within_workspace(&normalized, Some(workspace))
        && is_within_workspace(&normalized, Some(skills_root))
    {
        push_unique(&mut analysis.toolchain_paths, normalized);
        return Ok(true);
    }
    Ok(false)
}

/// 归类常规参数中的项目外路径（归入 `opaque_external_paths`）与环境变量绕过检测。
fn classify_general_argument(
    dialect: &ShellDialect,
    raw: &str,
    single_quoted: bool,
    git_bash: bool,
    workspace: &Path,
    analysis: &mut CommandPathAnalysis,
) -> Result<(), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || is_harmless_device_path(trimmed) {
        return Ok(());
    }
    // 跳过显式 Windows 开关形态（如 Bash 下调 `taskkill /F /IM node.exe`）
    if dialect.is_bash() && is_windows_style_switch(trimmed) {
        return Ok(());
    }

    // 检查环境变量构造路径等静态无法验证的绕过手法
    check_general_env_bypass(dialect, trimmed, single_quoted)?;

    let normalized = normalize_candidate_path(trimmed, dialect, git_bash);

    // 1. 绝对路径检查（Windows 盘符路径 X:\ / X:/，或 POSIX /... 路径）
    if is_absolute_path_str(&normalized) {
        // 避免把类似 URL 或正则片段以外的普通字面量误杀：
        // 例如 `https://...` 不以 `/` 开头也不含盘符；但 `//server/share` 由 security::check_unc_path 处理
        if !is_within_workspace(&normalized, Some(workspace)) {
            push_unique(&mut analysis.opaque_external_paths, normalized);
        }
        return Ok(());
    }

    // 2. 相对路径 `..` 遍历（`30..42`、`a..b` 不是独立路径段，不误伤）
    if has_parent_dir_segment(&normalized) {
        let combined = workspace.join(&normalized);
        let combined_str = combined.to_string_lossy().into_owned();
        if !is_within_workspace(&combined_str, Some(workspace)) {
            return Err(format!(
                "沙箱限制：命令路径 '{}' 包含逃逸项目目录的 '..' 遍历。",
                trimmed
            ));
        }
    }

    Ok(())
}

/// 常规参数位置的环境变量绕过检测（修复旧版把 `printf "%s: "` 误判为 `%VAR%` 的 BUG）。
fn check_general_env_bypass(
    dialect: &ShellDialect,
    token: &str,
    single_quoted: bool,
) -> Result<(), String> {
    if dialect.is_bash() {
        // Bash 单引号内 `$VAR` 不会展开，按字面量处理
        if !single_quoted && has_bash_env_path_expr(token) {
            return Err(format!(
                "沙箱限制：命令包含环境变量引用 '{}'，沙箱内禁止使用环境变量构造路径。请使用沙箱内的相对路径或绝对路径。",
                token
            ));
        }
        return Ok(());
    }

    // PowerShell 方言：拦截 `$env:VAR` / `${env:VAR}` / 成对 `%VAR%` / 未展开 `~`
    if is_powershell_env_var_reference(token) {
        return Err(format!(
            "沙箱限制：命令包含环境变量引用 '{}'，沙箱内禁止使用环境变量构造路径。请使用明确的绝对路径或沙箱内相对路径。",
            token
        ));
    }
    Ok(())
}

/// 检测 Bash 下是否用 `$VAR/...` / `${VAR}/...` 构造路径。
fn has_bash_env_path_expr(token: &str) -> bool {
    if !token.contains('$') {
        return false;
    }
    let bytes = token.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'$' {
            let rest = &token[i + 1..];
            if let Some(after_brace) = rest.strip_prefix('{') {
                if let Some(close) = after_brace.find('}') {
                    let var = &after_brace[..close];
                    let tail = &after_brace[close + 1..];
                    if is_valid_env_ident(var) && (tail.starts_with('/') || tail.starts_with('\\'))
                    {
                        return true;
                    }
                }
            } else {
                let len = rest
                    .bytes()
                    .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
                    .count();
                if len > 0 {
                    let tail = &rest[len..];
                    if tail.starts_with('/') || tail.starts_with('\\') {
                        return true;
                    }
                }
            }
        }
        i += 1;
    }
    false
}

/// 检测 PowerShell / CMD 下的环境变量或家目录引用。
///
/// 关键修复：旧版写成 `token.starts_with('%') && token.contains('%') && token.len() > 2`，
/// 当 `starts_with('%')` 为真时 `contains('%')` 必然查到第 0 个字符自身，导致 `printf "%s: "`
/// 这类格式化串全部误报。此处要求必须出现**成对闭合且中间为合法变量名**的 `%VAR%`。
fn is_powershell_env_var_reference(token: &str) -> bool {
    let lower = token.to_ascii_lowercase();
    if lower.contains("$env:") || lower.contains("${env:") {
        return true;
    }
    if has_paired_windows_percent_var(token) {
        return true;
    }
    if token == "~" || token.starts_with("~/") || token.starts_with("~\\") {
        return true;
    }
    false
}

/// 判断字符串是否包含成对闭合的 Windows `%VAR_NAME%` 环境变量引用。
fn has_paired_windows_percent_var(token: &str) -> bool {
    let chars: Vec<char> = token.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '%' {
            let mut j = i + 1;
            if j < chars.len() && (chars[j].is_ascii_alphabetic() || chars[j] == '_') {
                j += 1;
                while j < chars.len()
                    && (chars[j].is_ascii_alphanumeric() || matches!(chars[j], '_' | '(' | ')'))
                {
                    j += 1;
                }
                if j < chars.len() && chars[j] == '%' {
                    return true;
                }
            }
        }
        i += 1;
    }
    false
}

/// 拆分引号感知的命令段（`;`、`&&`、`||`、`|`、换行；Bash 下非重定向的单 `&`）。
fn split_segments(dialect: &ShellDialect, cmd: &str) -> Vec<String> {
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
            }
            if ch == q {
                quote = None;
            }
            i += 1;
            continue;
        }

        // Bash 引号外支持反斜杠转义（如 `\;`、`\|` 不算段分隔符）
        if dialect.is_bash() && ch == '\\' && i + 1 < chars.len() {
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
                if i + 1 < chars.len() && chars[i + 1] == '|' {
                    i += 2;
                } else {
                    i += 1;
                }
                push_non_empty_segment(&mut segments, &mut current);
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
                    // Bash：`2>&1`、`>&2`、`&>/dev/null` 中的 `&` 是重定向语法，不切段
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

/// 将单个命令段按 Shell 词法切分为 `ShellWord` 列表。
///
/// 关键改进：
/// 1. 保留 `KEY="VALUE"` 为单个词元，不从引号边界强行截断；
/// 2. 识别引号外紧贴在普通词之后的重定向符（如 `echo "hi">/e/out.txt`），先刷出前词再起重定向词元。
fn tokenize_segment(dialect: &ShellDialect, segment: &str) -> Vec<ShellWord> {
    let mut words: Vec<ShellWord> = Vec::new();
    let mut value = String::new();
    let mut quote: Option<char> = None;
    let mut saw_quote = false;
    let mut all_single_quoted = true;
    let mut has_any_char = false;

    let chars: Vec<char> = segment.chars().collect();
    let mut i = 0;

    let flush = |words: &mut Vec<ShellWord>,
                 value: &mut String,
                 saw_quote: &mut bool,
                 all_single_quoted: &mut bool,
                 has_any_char: &mut bool| {
        if *has_any_char {
            words.push(ShellWord {
                value: std::mem::take(value),
                quoted: *saw_quote,
                single_quoted: *saw_quote && *all_single_quoted,
            });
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
            flush(
                &mut words,
                &mut value,
                &mut saw_quote,
                &mut all_single_quoted,
                &mut has_any_char,
            );
            i += 1;
            continue;
        }

        // 引号外遇到 `>`：若前词不是纯重定向前缀（`1`/`2`/`*`/`&`），先刷出前词，避免 `echo "hi">/e/out` 粘连
        if ch == '>' && has_any_char && !is_redirect_fd_prefix(&value) {
            flush(
                &mut words,
                &mut value,
                &mut saw_quote,
                &mut all_single_quoted,
                &mut has_any_char,
            );
        }

        // Bash 引号外反斜杠转义
        if dialect.is_bash() && ch == '\\' && i + 1 < chars.len() {
            has_any_char = true;
            all_single_quoted = false;
            let next = chars[i + 1];
            value.push(next);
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

    flush(
        &mut words,
        &mut value,
        &mut saw_quote,
        &mut all_single_quoted,
        &mut has_any_char,
    );
    words
}

/// 当前已累积前缀是否属于重定向 fd 前缀（如 `1`、`2`、`*`、`&` 或已含 `>`）。
fn is_redirect_fd_prefix(prefix: &str) -> bool {
    matches!(prefix, "1" | "2" | "*" | "&")
        || prefix.ends_with('>')
        || (prefix.len() == 1 && prefix.as_bytes()[0].is_ascii_digit())
}

/// 解析重定向词元形态（兼容 `>`、`>>`、`2>`、`2>>`、`1>&2`、`&>/dev/null`、`>/e/out.txt`）。
fn parse_redirection_word(word: &str) -> RedirectParse {
    let rest = if let Some(r) = word.strip_prefix("&>>") {
        r
    } else if let Some(r) = word.strip_prefix("&>") {
        r
    } else if let Some(r) = word.strip_prefix("*>>") {
        r
    } else if let Some(r) = word.strip_prefix("*>") {
        r
    } else if let Some(r) = word.strip_prefix(">>") {
        r
    } else if let Some(r) = word.strip_prefix('>') {
        r
    } else if word.len() >= 2 && word.as_bytes()[0].is_ascii_digit() && word.as_bytes()[1] == b'>' {
        if word.len() >= 3 && word.as_bytes()[2] == b'>' {
            &word[3..]
        } else {
            &word[2..]
        }
    } else {
        return RedirectParse::NotRedirect;
    };

    let target = rest.trim();
    if target.is_empty() {
        return RedirectParse::NeedsNextWord;
    }
    // `>&2`、`2>&1`、`>&-` 是 fd 复制或关闭，不落盘
    if target.starts_with('&') {
        return RedirectParse::Harmless;
    }
    if is_harmless_redirect_target(target) {
        return RedirectParse::Harmless;
    }
    RedirectParse::Target(target.to_string())
}

fn is_harmless_redirect_target(target: &str) -> bool {
    matches!(
        target.to_ascii_lowercase().as_str(),
        "/dev/null" | "nul" | "$null" | "/dev/stdout" | "/dev/stderr" | "/dev/tty"
    )
}

fn is_harmless_device_path(token: &str) -> bool {
    matches!(
        token,
        "/dev/null" | "/dev/stdout" | "/dev/stderr" | "/dev/tty" | "/dev/zero"
    )
}

/// 解析 Bash `NAME=VALUE` 形态环境变量赋值
fn parse_bash_env_assignment(word: &str) -> Option<(&str, &str)> {
    let (name, rhs) = word.split_once('=')?;
    if is_valid_env_ident(name) {
        Some((name, rhs))
    } else {
        None
    }
}

/// 解析 PowerShell `$env:VAR = <expr>` / `$env:VAR += <expr>`（兼容带空格与无空格紧贴写法）
fn parse_ps_env_assignment(words: &[ShellWord]) -> Option<(String, Vec<String>)> {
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

/// 将白名单工具链变量的右侧表达式拆成独立路径项列表。
fn split_env_path_entries(
    dialect: &ShellDialect,
    rhs_tokens: &[String],
    is_multi: bool,
) -> Vec<String> {
    if !is_multi {
        let joined = rhs_tokens
            .iter()
            .filter(|t| t.as_str() != "+")
            .cloned()
            .collect::<Vec<_>>()
            .join("");
        return if joined.trim().is_empty() {
            Vec::new()
        } else {
            vec![joined]
        };
    }

    if !dialect.is_bash() {
        // PowerShell：用 `;` 拼接非 `+` token，再按 `;` 拆段，同时清理紧贴 `+`
        let joined = rhs_tokens
            .iter()
            .filter(|t| t.as_str() != "+")
            .cloned()
            .collect::<Vec<_>>()
            .join(";");
        return joined
            .split(';')
            .map(|part| part.trim().trim_matches('+').trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
    }

    // Bash（含 Git Bash）：按 `:` 或 `;` 拆段，但保护 Windows 盘符 `X:\` / `X:/` 的冒号不被误切
    let mut entries = Vec::new();
    for token in rhs_tokens {
        for semi_part in token.split(';') {
            let bytes = semi_part.as_bytes();
            let mut start = 0;
            let mut i = 0;
            while i < bytes.len() {
                if bytes[i] == b':' {
                    // 若 `:` 处于当前段第 1 位，前一位是盘符字母、后一位是 `\` 或 `/`，则是 Windows 盘符，不切
                    let is_drive_colon = i == start + 1
                        && bytes[start].is_ascii_alphabetic()
                        && i + 1 < bytes.len()
                        && matches!(bytes[i + 1], b'\\' | b'/');
                    if !is_drive_colon {
                        let piece = semi_part[start..i].trim();
                        if !piece.is_empty() {
                            entries.push(piece.to_string());
                        }
                        start = i + 1;
                    }
                }
                i += 1;
            }
            let tail = semi_part[start..].trim();
            if !tail.is_empty() {
                entries.push(tail.to_string());
            }
        }
    }
    entries
}

/// 判断白名单变量右侧条目是否为对自身或 `PATH` 的安全保留引用（如 `$PATH`、`$env:PATH`）。
fn is_safe_self_env_ref(dialect: &ShellDialect, entry: &str, var_upper: &str) -> bool {
    let upper = entry.to_ascii_uppercase();
    if dialect.is_bash() {
        let stripped = upper
            .strip_prefix("${")
            .and_then(|s| s.strip_suffix('}'))
            .or_else(|| upper.strip_prefix('$'));
        matches!(stripped, Some(name) if name == var_upper || name == "PATH")
    } else {
        let ps_stripped = upper
            .strip_prefix("${ENV:")
            .and_then(|s| s.strip_suffix('}'))
            .or_else(|| upper.strip_prefix("$ENV:"))
            .or_else(|| upper.strip_prefix('%').and_then(|s| s.strip_suffix('%')));
        matches!(ps_stripped, Some(name) if name == var_upper || name == "PATH")
    }
}

/// 在白名单工具链路径或段首可执行文件中，对已知用户主目录引用做静态展开。
///
/// 覆盖：`~` / `~/...` / `~\...`、Bash 的 `$HOME` / `${HOME}`、
/// PowerShell 的 `$env:USERPROFILE` / `${env:USERPROFILE}` / `%USERPROFILE%`。
fn expand_known_home_in_toolchain_entry(dialect: &ShellDialect, entry: &str) -> Option<String> {
    let home = current_user_home()?;
    let home_trimmed = home.trim_end_matches(['/', '\\']);

    // `~` 形态（两种方言通用）
    if entry == "~" {
        return Some(home_trimmed.to_string());
    }
    if let Some(rest) = entry
        .strip_prefix("~/")
        .or_else(|| entry.strip_prefix("~\\"))
    {
        return Some(join_home_rest(home_trimmed, rest));
    }

    if dialect.is_bash() {
        for prefix in ["$HOME", "${HOME}"] {
            if entry == prefix {
                return Some(home_trimmed.to_string());
            }
            if let Some(rest) = entry
                .strip_prefix(&format!("{prefix}/"))
                .or_else(|| entry.strip_prefix(&format!("{prefix}\\")))
            {
                return Some(join_home_rest(home_trimmed, rest));
            }
        }
    } else {
        let lower = entry.to_ascii_lowercase();
        for prefix in [
            "$env:userprofile",
            "${env:userprofile}",
            "$env:home",
            "${env:home}",
            "%userprofile%",
        ] {
            if lower == prefix {
                return Some(home_trimmed.to_string());
            }
            if lower.starts_with(prefix) {
                let tail = &entry[prefix.len()..];
                if let Some(rest) = tail.strip_prefix('\\').or_else(|| tail.strip_prefix('/')) {
                    return Some(join_home_rest(home_trimmed, rest));
                }
            }
        }
    }
    None
}

fn current_user_home() -> Option<String> {
    if cfg!(windows) {
        std::env::var("USERPROFILE")
            .ok()
            .or_else(|| std::env::var("HOME").ok())
    } else {
        std::env::var("HOME").ok()
    }
}

fn join_home_rest(home_trimmed: &str, rest: &str) -> String {
    if cfg!(windows) {
        format!("{}\\{}", home_trimmed, rest.replace('/', "\\"))
    } else {
        format!("{}/{}", home_trimmed, rest.replace('\\', "/"))
    }
}

/// 展开后是否仍残留无法静态校验的环境变量引用
fn has_unresolved_env_var(dialect: &ShellDialect, text: &str) -> bool {
    if dialect.is_bash() {
        text.contains('$')
    } else {
        let lower = text.to_ascii_lowercase();
        lower.contains("$env:") || lower.contains("${env:") || has_paired_windows_percent_var(text)
    }
}

/// 把候选路径按当前方言归一（Git Bash 换算 MSYS 盘符、Bash 展开 `~`）。
fn normalize_candidate_path(raw: &str, dialect: &ShellDialect, git_bash: bool) -> String {
    if dialect.is_bash() {
        if git_bash {
            if let Some(win_path) = msys_path_to_windows(raw) {
                return win_path;
            }
        }
        if let Some(home_path) = expand_tilde_only(raw) {
            return home_path;
        }
    }
    raw.to_string()
}

fn expand_tilde_only(token: &str) -> Option<String> {
    if token != "~" && !token.starts_with("~/") && !token.starts_with("~\\") {
        return None;
    }
    let home = current_user_home()?;
    let home_trimmed = home.trim_end_matches(['/', '\\']);
    let rest = token
        .trim_start_matches('~')
        .trim_start_matches(['/', '\\']);
    if rest.is_empty() {
        Some(home_trimmed.to_string())
    } else {
        Some(join_home_rest(home_trimmed, rest))
    }
}

/// 把 Git Bash 的 MSYS 路径换算成 Windows 路径：`/e/demo` → `E:\demo`，`/cygdrive/d/work` → `D:\work`。
pub fn msys_path_to_windows(token: &str) -> Option<String> {
    let rest = if let Some(rest) = token.strip_prefix("/cygdrive/") {
        rest
    } else {
        let bytes = token.as_bytes();
        if bytes.len() >= 3
            && bytes[0] == b'/'
            && bytes[1].is_ascii_alphabetic()
            && bytes[2] == b'/'
        {
            &token[1..]
        } else {
            return None;
        }
    };
    let bytes = rest.as_bytes();
    if bytes.is_empty() || !bytes[0].is_ascii_alphabetic() {
        return None;
    }
    let drive = (bytes[0] as char).to_ascii_uppercase();
    let tail = &rest[1..];
    if tail.is_empty() {
        return Some(format!("{}:\\", drive));
    }
    let tail = tail.strip_prefix('/')?;
    Some(format!("{}:\\{}", drive, tail.replace('/', "\\")))
}

/// 是否为选项/开关词元
fn is_option_word(dialect: &ShellDialect, word: &str) -> bool {
    if word.starts_with('-') && word != "-" {
        return true;
    }
    if dialect.is_bash() {
        is_windows_style_switch(word)
    } else {
        word.starts_with('/')
    }
}

/// Windows 程序的 `/F`、`/PID` 形式开关（与旧版 `utils.rs` 保持一致收窄口径）
fn is_windows_style_switch(token: &str) -> bool {
    let Some(rest) = token.strip_prefix('/') else {
        return false;
    };
    if rest.is_empty() || rest.contains('/') {
        return false;
    }
    let all_alpha = rest.chars().all(|c| c.is_ascii_alphabetic());
    all_alpha
        && (rest.len() == 1 || (rest.len() <= 5 && rest.chars().all(|c| c.is_ascii_uppercase())))
}

/// 提取 `--opt=value` 形态的长选项名与值
fn split_long_option(word: &str) -> Option<(&str, &str)> {
    if !word.starts_with("--") {
        return None;
    }
    word.split_once('=')
}

/// 识别带值的粘连明确写选项（如 `--prefix=/e/out`、`-o/e/out.bin`、`-C/e/other`）
fn extract_attached_write_option_value<'a>(
    cmd_basename: &str,
    word: &'a str,
    git_sub_is_readonly: bool,
    tar_is_list_only: bool,
    cargo_sub_is_mutating: bool,
) -> Option<&'a str> {
    if let Some((opt, val)) = split_long_option(word) {
        let lower_opt = opt.to_ascii_lowercase();
        if ALWAYS_WRITE_OPTIONS.contains(&lower_opt.as_str()) {
            return Some(val);
        }
        if cmd_basename == "git"
            && !git_sub_is_readonly
            && matches!(lower_opt.as_str(), "--git-dir" | "--work-tree")
        {
            return Some(val);
        }
        if cmd_basename == "cargo" && cargo_sub_is_mutating && lower_opt == "--manifest-path" {
            return Some(val);
        }
        if matches!(cmd_basename, "pnpm" | "yarn")
            && matches!(lower_opt.as_str(), "--dir" | "--cwd")
        {
            return Some(val);
        }
        if cmd_basename == "curl"
            && matches!(
                lower_opt.as_str(),
                "--dump-header" | "--cookie-jar" | "--trace" | "--trace-ascii"
            )
        {
            return Some(val);
        }
        return None;
    }

    // 短选项粘连形态（如 `-o/e/out`、`-d/e/extract`、`-C/e/other`）
    if word.starts_with('-') && !word.starts_with("--") && word.len() > 2 {
        let prefix = &word[..2];
        let val = &word[2..];
        match (cmd_basename, prefix) {
            (
                "curl" | "sort" | "rustc" | "gcc" | "g++" | "clang" | "clang++" | "ld" | "tsc",
                "-o",
            ) => {
                return Some(val);
            }
            ("curl", "-D" | "-c") => return Some(val),
            ("unzip", "-d") => return Some(val),
            ("git", "-C") if !git_sub_is_readonly => return Some(val),
            ("pnpm" | "make" | "cmake", "-C") => return Some(val),
            ("cmake", "-B") => return Some(val),
            ("tar", "-C") if !tar_is_list_only => return Some(val),
            _ => {}
        }
    }

    None
}

/// 识别分离形态的明确写选项（下一个词元就是写目标，如 `--target-dir /e/out`、`-o /e/out`）
fn is_separate_write_option(
    cmd_basename: &str,
    word: &str,
    git_sub_is_readonly: bool,
    tar_is_list_only: bool,
    cargo_sub_is_mutating: bool,
) -> bool {
    let lower = word.to_ascii_lowercase();
    if ALWAYS_WRITE_OPTIONS.contains(&lower.as_str()) {
        return true;
    }
    match (cmd_basename, word) {
        ("curl" | "sort" | "rustc" | "gcc" | "g++" | "clang" | "clang++" | "ld" | "tsc", "-o") => {
            true
        }
        ("curl", "-D" | "-c" | "--dump-header" | "--cookie-jar" | "--trace" | "--trace-ascii") => {
            true
        }
        ("unzip", "-d") => true,
        ("git", "-C" | "--git-dir" | "--work-tree") if !git_sub_is_readonly => true,
        ("cargo", "--manifest-path") if cargo_sub_is_mutating => true,
        ("pnpm" | "yarn", "-C" | "--dir" | "--cwd") => true,
        ("make" | "cmake", "-C") => true,
        ("cmake", "-B") => true,
        ("tar", "-C") if !tar_is_list_only => true,
        _ => false,
    }
}

fn git_subcommand_is_readonly(args: &[&str]) -> bool {
    let mut skip_next = false;
    for arg in args {
        if skip_next {
            skip_next = false;
            continue;
        }
        if matches!(*arg, "-C" | "-c" | "--git-dir" | "--work-tree") {
            skip_next = true;
            continue;
        }
        if arg.starts_with('-') {
            continue;
        }
        let lower = arg.to_ascii_lowercase();
        return READONLY_GIT_ARGS.iter().any(|allowed| *allowed == lower);
    }
    false
}

fn tar_args_are_list_only(args: &[&str]) -> bool {
    args.iter().any(|arg| {
        *arg == "--list"
            || (arg.starts_with('-')
                && !arg.starts_with("--")
                && arg.contains('t')
                && !arg.contains('c')
                && !arg.contains('x')
                && !arg.contains('r')
                && !arg.contains('u'))
    })
}

fn cargo_subcommand_is_mutating(args: &[&str]) -> bool {
    let mut skip_next = false;
    for arg in args {
        if skip_next {
            skip_next = false;
            continue;
        }
        if matches!(*arg, "--manifest-path" | "--config" | "-Z" | "-C") {
            skip_next = true;
            continue;
        }
        if arg.starts_with('-') || arg.starts_with('+') {
            continue;
        }
        let lower = arg.to_ascii_lowercase();
        return MUTATING_CARGO_SUBCOMMANDS.contains(&lower.as_str());
    }
    false
}

fn is_bash_control_prefix(word: &str) -> bool {
    matches!(word, "do" | "then" | "else" | "elif" | "!")
}

fn is_valid_env_ident(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn extract_command_basename(raw_cmd: &str) -> String {
    let file_name = raw_cmd.rsplit(['/', '\\']).next().unwrap_or(raw_cmd);
    let lower = file_name.to_ascii_lowercase();
    for ext in [".exe", ".cmd", ".bat"] {
        if let Some(stem) = lower.strip_suffix(ext) {
            return stem.to_string();
        }
    }
    lower
}

fn is_windows_absolute(token: &str) -> bool {
    let bytes = token.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
}

fn is_absolute_path_str(token: &str) -> bool {
    is_windows_absolute(token) || token.starts_with('/')
}

fn push_unique(list: &mut Vec<String>, item: String) {
    if !list.contains(&item) {
        list.push(item);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ws() -> &'static Path {
        Path::new(r"E:\demo\JarvisAgent")
    }

    fn git_bash() -> ShellDialect {
        ShellDialect::Bash {
            program: PathBuf::from("bash"),
            git_bash: true,
        }
    }

    fn ps() -> ShellDialect {
        ShellDialect::PowerShell
    }

    #[test]
    fn git_bash_path_export_classifies_as_toolchain_not_write() {
        let res = analyze_command_paths_with(
            &git_bash(),
            r#"export PATH="/c/Users/沐/.rustup/toolchains/stable/bin:$PATH" && cargo test"#,
            ws(),
            &[],
            None,
        )
        .expect("临时补充工具链 PATH 不应返回解析错误");
        assert!(res.write_targets.is_empty());
        assert!(res.opaque_external_paths.is_empty());
        assert_eq!(
            res.toolchain_paths,
            vec![r"C:\Users\沐\.rustup\toolchains\stable\bin".to_string()]
        );
    }

    #[test]
    fn git_bash_inline_path_with_home_expands_to_toolchain() {
        let res = analyze_command_paths_with(
            &git_bash(),
            r#"PATH="$HOME/.cargo/bin:$PATH" cargo check"#,
            ws(),
            &[],
            None,
        )
        .expect("PATH 内使用 $HOME 应静态展开并归入 toolchain_paths");
        assert!(res.write_targets.is_empty());
        assert!(res.opaque_external_paths.is_empty());
        assert_eq!(res.toolchain_paths.len(), 1);
        assert!(
            res.toolchain_paths[0].ends_with(r".cargo\bin")
                || res.toolchain_paths[0].ends_with(".cargo/bin"),
            "实际展开结果：{:?}",
            res.toolchain_paths
        );
    }

    #[test]
    fn toolchain_already_in_system_path_is_exempt_from_popup() {
        let sys_dirs = vec![PathBuf::from(r"C:\Users\沐\.rustup\toolchains\stable\bin")];
        let res = analyze_command_paths_with(
            &git_bash(),
            r#"export PATH="/c/Users/沐/.rustup/toolchains/stable/bin:$PATH" && /c/Users/沐/.rustup/toolchains/stable/bin/cargo.exe test"#,
            ws(),
            &sys_dirs,
            None,
        )
        .expect("系统 PATH 已有目录不应报错");
        assert!(
            res.is_empty(),
            "已在系统 PATH 中的工具链目录与可执行文件应直接豁免：{:?}",
            res
        );
    }

    #[test]
    fn powershell_env_path_and_call_operator_classify_as_toolchain() {
        let res = analyze_command_paths_with(
            &ps(),
            r#"$env:PATH = "C:\CustomTools\rust\bin;" + $env:PATH; & "C:\CustomTools\rust\bin\cargo.exe" test"#,
            ws(),
            &[],
            None,
        )
        .expect("PowerShell 临时追加 PATH 与 & 调用应解析成功");
        assert!(res.write_targets.is_empty());
        assert!(res.opaque_external_paths.is_empty());
        assert!(res
            .toolchain_paths
            .contains(&r"C:\CustomTools\rust\bin".to_string()));
        assert!(res
            .toolchain_paths
            .contains(&r"C:\CustomTools\rust\bin\cargo.exe".to_string()));
    }

    #[test]
    fn powershell_plus_equals_userprofile_path_works() {
        let res = analyze_command_paths_with(
            &ps(),
            r#"$env:PATH += ";$env:USERPROFILE\.cargo\bin"; cargo check"#,
            ws(),
            &[],
            None,
        )
        .expect("PowerShell += 追加 $env:USERPROFILE 工具链目录应成功");
        assert!(res.write_targets.is_empty());
        assert_eq!(res.toolchain_paths.len(), 1);
    }

    #[test]
    fn managed_skill_script_vs_unmanaged_external_script() {
        let skills_root = Path::new(r"C:\Users\沐\AppData\Local\skills");
        // 受管技能目录下的脚本 → toolchain_paths（选项 2.2，可本项目允许持久化）
        let managed = analyze_command_paths_with(
            &git_bash(),
            r#"python --version; python "/c/Users/沐/AppData/Local/skills/ui-ux-pro-max/scripts/search.py" "login" --design-system"#,
            ws(),
            &[],
            Some(skills_root),
        )
        .expect("受管技能脚本应解析成功");
        assert!(managed.write_targets.is_empty());
        assert!(managed.opaque_external_paths.is_empty());
        assert_eq!(
            managed.toolchain_paths,
            vec![r"C:\Users\沐\AppData\Local\skills\ui-ux-pro-max\scripts\search.py".to_string()]
        );

        // 非受管外部目录脚本 → opaque_external_paths（方案 B，全档位强制人工确认）
        let external = analyze_command_paths_with(
            &git_bash(),
            r#"python "C:/Users/沐/.workbuddy/plugins/ui-ux-pro-max/scripts/search.py" "login""#,
            ws(),
            &[],
            Some(skills_root),
        )
        .expect("非受管外部脚本应落入 opaque_external_paths");
        assert!(external.write_targets.is_empty());
        assert!(external.toolchain_paths.is_empty());
        assert_eq!(
            external.opaque_external_paths,
            vec!["C:/Users/沐/.workbuddy/plugins/ui-ux-pro-max/scripts/search.py".to_string()]
        );
    }

    #[test]
    fn real_log_regressions_awk_regex_and_printf_format() {
        // 真实日志回归 1：awk 内联正则 `/\r/{c++}...` 不再被误判为 POSIX 绝对路径
        let awk_res = analyze_command_paths_with(
            &git_bash(),
            r#"head -c 3 login.html | xxd && wc -c login.html && awk '/\r/{c++} END{print "CR lines:", c+0}' login.html"#,
            ws(),
            &[],
            None,
        )
        .expect("awk 内联正则不应报错");
        assert!(
            awk_res.is_empty(),
            "awk 内联正则不应被当成项目外路径：{:?}",
            awk_res
        );

        // 对照锁：awk -f 加载外部脚本文件仍必须检出
        let awk_ext = analyze_command_paths_with(
            &git_bash(),
            r#"awk -f /e/other/evil.awk login.html"#,
            ws(),
            &[],
            None,
        )
        .expect("awk -f 应检出外部路径");
        assert_eq!(
            awk_ext.opaque_external_paths,
            vec![r"E:\other\evil.awk".to_string()]
        );

        // 真实日志回归 2：printf "%s: " 与 '%-32s ' 不再被误判为 Windows %VAR% 环境变量
        for cmd in [
            r#"for f in auth.css login.html; do printf "%s: " "$f"; done"#,
            r#"for f in README.md app.js; do printf '%-32s ' "$f"; done"#,
        ] {
            let res = analyze_command_paths_with(&git_bash(), cmd, ws(), &[], None)
                .unwrap_or_else(|e| panic!("printf 格式化串不应误拦截: {cmd} -> {e}"));
            assert!(res.is_empty(), "不应检出外部路径：{cmd} -> {:?}", res);
        }
    }

    #[test]
    fn explicit_external_write_targets_always_captured() {
        let cases = [
            (r#"echo hi > /e/other/out.txt"#, r"E:\other\out.txt"),
            (r#"echo hi>/e/other/out.txt"#, r"E:\other\out.txt"),
            (r#"npm --prefix=/e/other install"#, r"E:\other"),
            (r#"npm --prefix /e/other install"#, r"E:\other"),
            (
                r#"cargo build --target-dir /e/other/target"#,
                r"E:\other\target",
            ),
            (
                r#"cargo test --manifest-path /e/other/Cargo.toml"#,
                r"E:\other\Cargo.toml",
            ),
            (r#"git -C /e/other commit -m "x""#, r"E:\other"),
        ];
        for (cmd, expected) in cases {
            let res = analyze_command_paths_with(&git_bash(), cmd, ws(), &[], None)
                .unwrap_or_else(|e| panic!("命令解析异常: {cmd} -> {e}"));
            assert!(
                res.write_targets.contains(&expected.to_string()),
                "明确外部写目标应进入 write_targets: cmd={cmd}, actual={:?}",
                res
            );
        }
    }

    #[test]
    fn security_hard_blocks_remain_intact() {
        // 高危注入变量拒绝
        assert!(analyze_command_paths_with(
            &git_bash(),
            r#"export LD_PRELOAD="/e/evil/hook.so" && cargo test"#,
            ws(),
            &[],
            None,
        )
        .is_err());

        // 工具链路径里夹带 `..` 遍历拒绝
        assert!(analyze_command_paths_with(
            &git_bash(),
            r#"export PATH="/c/Users/../../Windows:$PATH" && cargo test"#,
            ws(),
            &[],
            None,
        )
        .is_err());

        // 未知环境变量构造路径拒绝
        assert!(analyze_command_paths_with(
            &git_bash(),
            r#"export PATH="$UNKNOWN_DIR/bin:$PATH" && cargo test"#,
            ws(),
            &[],
            None,
        )
        .is_err());

        // PowerShell 常规参数的环境变量路径拒绝
        for cmd in [
            r"Get-Content $env:USERPROFILE\Desktop\secret.txt",
            r"type %USERPROFILE%\Desktop\secret.txt",
            r"Get-Content ~\Desktop\secret.txt",
        ] {
            assert!(
                analyze_command_paths_with(&ps(), cmd, ws(), &[], None).is_err(),
                "PowerShell 常规参数环境变量路径必须硬拦截：{cmd}"
            );
        }
    }

    #[test]
    fn strip_leading_env_extracts_real_command() {
        assert_eq!(
            strip_leading_env_and_wrappers(
                &git_bash(),
                r#"PATH="/c/Users/沐/.cargo/bin:$PATH" cargo test --lib"#
            ),
            vec!["cargo", "test", "--lib"]
        );
        assert!(strip_leading_env_and_wrappers(
            &git_bash(),
            r#"export PATH="/c/Users/沐/.cargo/bin:$PATH""#
        )
        .is_empty());
        assert!(strip_leading_env_and_wrappers(
            &ps(),
            r#"$env:PATH = "C:\Custom\bin;" + $env:PATH"#
        )
        .is_empty());
    }
}
