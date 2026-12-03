//! 后台任务管理模块
//!
//! 提供异步进程执行能力，支持：
//! - 非阻塞启动 shell 命令（避免阻塞主对话）
//! - 自动检测服务端口和任务类型
//! - stdout/stderr 实时捕获与缓冲
//! - 任务状态追踪与通知队列

use crate::infra::shell_command::NoWindow;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tauri::{Emitter, Manager};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::{Mutex, Notify};

/// 后台查询单次阻塞等待上限（秒），避免单次工具调用无限占住对话回合
pub const MAX_CHECK_WAIT_SECS: u64 = 120;

/// 正常完成（completed）后台任务自动清理时长：5 分钟
const COMPLETED_TASK_TTL_SECS: u64 = 5 * 60;

/// 失败/异常（error / killed）后台任务自动清理时长：20 分钟，方便排查报错
const ERROR_TASK_TTL_SECS: u64 = 20 * 60;

/// 单会话最多保留的已结束后台任务条数，超出按完成时间淘汰最旧记录
const MAX_FINISHED_TASKS_PER_SESSION: usize = 10;

/// `CheckBackgroundCommand` 查询运行中任务时返回的实时尾部最大字符数
const LIVE_OUTPUT_TAIL_CHARS: usize = 4000;

/// 监控面板终端视图展示运行中任务时的实时尾部最大字符数
const MONITOR_LIVE_TAIL_CHARS: usize = 4000;

/// 获取当前 Unix 毫秒时间戳（供任务启动/结束耗时统计与稳定排序使用）
pub fn now_unix_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 将毫秒耗时格式化为人类可读短串（如 `12s`、`3m12s`）
fn format_elapsed_ms(elapsed_ms: u64) -> String {
    let total_secs = elapsed_ms / 1000;
    if total_secs < 60 {
        format!("{}s", total_secs)
    } else {
        let mins = total_secs / 60;
        let secs = total_secs % 60;
        format!("{}m{:02}s", mins, secs)
    }
}

/// 按 UTF-8 字符数安全截断命令摘要，避免按字节切片切坏中文多字节字符触发 panic
fn truncate_command_preview(cmd: &str, max_chars: usize) -> String {
    let mut chars = cmd.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{}...", prefix)
    } else {
        prefix
    }
}

/// 按 UTF-8 字符数安全截取日志尾部，保证模型与监控面板始终看到最新进展与最新报错
pub fn tail_utf8_chars(text: &str, max_chars: usize) -> String {
    let total_chars = text.chars().count();
    if total_chars <= max_chars {
        return text.to_string();
    }
    let omitted = total_chars - max_chars;
    let tail: String = text.chars().skip(omitted).collect();
    format!("...(前略 {} 字符)\n{}", omitted, tail)
}

/// 向共享输出缓冲追加一行，超限时按 UTF-8 字符边界裁剪头部旧内容、保留最新尾部
pub fn append_bounded_output(buf: &mut String, line: &str, max_bytes: usize) {
    buf.push_str(line);
    buf.push('\n');
    if buf.len() <= max_bytes {
        return;
    }
    // 从超出的字节偏移向后找到最近的合法 UTF-8 字符边界再裁剪头部，防止切坏多字节中文
    let mut cut = buf.len().saturating_sub(max_bytes);
    while cut < buf.len() && !buf.is_char_boundary(cut) {
        cut += 1;
    }
    // 尽量对齐到下一行开头，避免首行残缺
    if let Some(newline_rel) = buf[cut..].find('\n') {
        let next_line = cut + newline_rel + 1;
        if next_line < buf.len() {
            cut = next_line;
        }
    }
    buf.drain(..cut);
}

/// 前台转后台时移交的运行中进程包（供 `BackgroundManager::adopt_running_process` 接管）
pub struct RunningProcessHandover {
    pub command: String,
    pub dir: Option<String>,
    pub session_id: Option<String>,
    pub child: tokio::process::Child,
    pub child_pid: Option<u32>,
    pub output_buffer: Arc<Mutex<String>>,
    /// 进程在前台最初启动的 Unix 毫秒时间戳（确保转后台后总耗时包含前台等待阶段）
    pub started_at_ms: u64,
}

/// 受异步锁保护的实时输出缓冲别名
pub type LiveOutputBuffer = Arc<Mutex<String>>;

fn kill_process_tree(pid: u32) {
    if pid == 0 {
        return;
    }
    if cfg!(target_os = "windows") {
        let _ = std::process::Command::new("taskkill")
            .no_window()
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
}

/// 一次性查询 Windows 进程父子关系快照表 `(parent_pid, child_pid)`。
///
/// 此前对进程树的每一层、每个节点各启动一次 PowerShell，单次终止可能拉起 5~10 个进程耗时数秒；
/// 改为单次 PowerShell 采样全量 `(ParentProcessId, ProcessId)` 并在 Rust 内存内完成 BFS。
fn snapshot_windows_process_edges() -> Vec<(u32, u32)> {
    if !cfg!(target_os = "windows") {
        return vec![];
    }
    let Ok(out) = std::process::Command::new("powershell")
        .no_window()
        .args([
            "-NoProfile",
            "-Command",
            "Get-CimInstance Win32_Process | ForEach-Object { \"$($_.ParentProcessId) $($_.ProcessId)\" }",
        ])
        .output()
    else {
        return vec![];
    };

    parse_process_edges(&String::from_utf8_lossy(&out.stdout))
}

fn parse_process_edges(stdout: &str) -> Vec<(u32, u32)> {
    let mut edges = Vec::new();
    for line in stdout.lines() {
        let mut parts = line.split_whitespace();
        let (Some(p), Some(c)) = (parts.next(), parts.next()) else {
            continue;
        };
        if let (Ok(parent), Ok(child)) = (p.parse::<u32>(), c.parse::<u32>()) {
            if child > 0 {
                edges.push((parent, child));
            }
        }
    }
    edges
}

/// 纯内存 BFS：基于 `(parent_pid, child_pid)` 边表收集 `roots` 的全部子孙 PID（不含 `roots` 自身，防环且限深）。
fn collect_descendants_from_edges(roots: &[u32], edges: &[(u32, u32)]) -> Vec<u32> {
    let mut children_map: HashMap<u32, Vec<u32>> = HashMap::new();
    for &(parent, child) in edges {
        children_map.entry(parent).or_default().push(child);
    }

    let mut visited: std::collections::HashSet<u32> =
        roots.iter().copied().filter(|&p| p > 0).collect();
    let mut queue: Vec<u32> = visited.iter().copied().collect();
    let mut descendants = Vec::new();

    for _ in 0..16 {
        if queue.is_empty() {
            break;
        }
        let current = std::mem::take(&mut queue);
        for pid in current {
            if let Some(children) = children_map.get(&pid) {
                for &child in children {
                    if child > 0 && visited.insert(child) {
                        descendants.push(child);
                        queue.push(child);
                    }
                }
            }
        }
    }
    descendants
}

/// 收集指定根 PID 列表的完整进程树（去重，后代在前、根在后，便于自底向上终止）。
fn collect_process_tree_targets(seed_pids: &[u32]) -> Vec<u32> {
    let mut roots = Vec::new();
    for &pid in seed_pids {
        if pid > 0 && !roots.contains(&pid) {
            roots.push(pid);
        }
    }
    if roots.is_empty() {
        return vec![];
    }
    let edges = snapshot_windows_process_edges();
    let descendants = collect_descendants_from_edges(&roots, &edges);

    // 自底向上：最深后代先杀，最后杀根进程，防止父进程退出后子进程变为孤儿
    let mut targets = Vec::with_capacity(descendants.len() + roots.len());
    targets.extend(descendants.into_iter().rev());
    targets.extend(roots);
    targets
}

/// 阻塞式终止整批根 PID 及其所有子孙进程（供 `spawn_blocking` 与退出同步路径共用）。
fn kill_pids_and_descendants(seed_pids: &[u32]) -> Vec<u32> {
    let targets = collect_process_tree_targets(seed_pids);
    for &pid in &targets {
        kill_process_tree(pid);
    }
    targets
}

/// 查找单个根 PID 的全部后代 PID（单次 WMI 快照采样）。
fn find_descendant_pids(parent_pid: u32) -> Vec<u32> {
    if !cfg!(target_os = "windows") || parent_pid == 0 {
        return vec![];
    }
    let edges = snapshot_windows_process_edges();
    collect_descendants_from_edges(&[parent_pid], &edges)
}

/// 提取某任务记录的全部种子 PID（合并 `task.pid` 与 `task.pids`，覆盖启动前 1.5s 窗口）。
fn extract_task_seed_pids(task: &BackgroundTask) -> Vec<u32> {
    let mut seeds = Vec::new();
    if let Some(root) = task.pid {
        if root > 0 {
            seeds.push(root);
        }
    }
    for &pid in &task.pids {
        if pid > 0 && !seeds.contains(&pid) {
            seeds.push(pid);
        }
    }
    seeds
}

/// 后台任务信息
#[derive(Clone, Debug, Serialize, Deserialize, ts_rs::TS)]
pub struct BackgroundTask {
    pub id: String,
    #[ts(optional = nullable)]
    pub session_id: Option<String>,
    pub command: String,
    pub status: String,
    #[ts(optional = nullable)]
    pub result: Option<String>,
    #[ts(optional = nullable)]
    pub port: Option<u16>,
    #[ts(optional = nullable)]
    pub task_type: Option<String>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub pid: Option<u32>,
    #[serde(default)]
    pub pids: Vec<u32>,
    /// 任务启动的 Unix 毫秒时间戳（自动转后台时沿用前台启动时刻，准确计量总耗时）
    #[serde(default)]
    #[ts(optional, type = "number | null")]
    pub started_at_ms: Option<u64>,
    /// 任务结束的 Unix 毫秒时间戳（运行中为 None）
    #[serde(default)]
    #[ts(optional, type = "number | null")]
    pub finished_at_ms: Option<u64>,
}

/// 任务完成通知（Tauri 事件推送 + 轮询兼容）
#[derive(Clone, Debug, Serialize, ts_rs::TS)]
pub struct Notification {
    pub task_id: String,
    #[ts(optional = nullable)]
    pub session_id: Option<String>,
    pub status: String,
    pub command: String,
    pub result: String,
    #[ts(optional = nullable)]
    pub port: Option<u16>,
    #[ts(optional = nullable)]
    pub task_type: Option<String>,
}

/// 受异步锁保护的后台子进程句柄别名（供管理器存储与无锁查杀摘取共用）。
type ChildProcessHandle = Arc<tokio::sync::Mutex<Option<tokio::process::Child>>>;

/// 后台任务管理器
///
/// 维护所有运行中任务的状态和子进程句柄，用于状态查询与安全终止。
/// 任务完成/失败的通知走 `bg-task-done` / `background-failed` Tauri 事件推给前端，
/// 不再经会话上下文注入（前端小字提醒用户，由用户决定是否让 Agent 排查）。
pub struct BackgroundManager {
    pub tasks: HashMap<String, BackgroundTask>,
    pub child_processes: HashMap<String, ChildProcessHandle>,
    /// 运行中任务的实时输出缓冲（供 `CheckBackgroundCommand` 与监控面板读取最新日志，不序列化）
    live_outputs: HashMap<String, LiveOutputBuffer>,
    /// 每个运行中任务对应的完成信号通知器（供 `check_with_wait` 零竞态阻塞等待，不序列化）
    completion_notifiers: HashMap<String, Arc<Notify>>,
    /// 已结束任务的完成时刻（用于 `cleanup_expired` 按保留窗口释放旧记录，防止内存泄漏）
    finished_at: HashMap<String, std::time::Instant>,
}

impl Default for BackgroundManager {
    fn default() -> Self {
        Self::new()
    }
}

impl BackgroundManager {
    pub fn new() -> Self {
        Self {
            tasks: HashMap::new(),
            child_processes: HashMap::new(),
            live_outputs: HashMap::new(),
            completion_notifiers: HashMap::new(),
            finished_at: HashMap::new(),
        }
    }

    /// 统一收尾辅助：释放子进程句柄与实时缓冲、记录完成时间戳并唤醒全部等待方
    fn finish_task_and_notify(&mut self, task_id: &str) {
        self.child_processes.remove(task_id);
        self.live_outputs.remove(task_id);
        let now_ms = now_unix_millis();
        if let Some(task) = self.tasks.get_mut(task_id) {
            task.finished_at_ms.get_or_insert(now_ms);
        }
        self.finished_at
            .insert(task_id.to_string(), std::time::Instant::now());
        if let Some(notify) = self.completion_notifiers.remove(task_id) {
            notify.notify_waiters();
        }
    }

    /// 导出当前全部运行中后台任务的去重种子 PID 列表（仅读内存状态，用于系统内存归因）。
    pub fn list_running_pids(&self) -> Vec<u32> {
        let mut pids = Vec::new();
        for task in self.tasks.values() {
            if task.status != "running" {
                continue;
            }
            for pid in extract_task_seed_pids(task) {
                if !pids.contains(&pid) {
                    pids.push(pid);
                }
            }
        }
        pids
    }

    /// 摘取全部运行中任务的终止目标并标记为 `killed`（仅修改内存态，绝不在锁内做同步进程查杀）。
    fn detach_all_running_for_kill(&mut self) -> (usize, Vec<u32>, Vec<ChildProcessHandle>) {
        let mut count = 0usize;
        let mut seed_pids = Vec::new();
        let mut children = Vec::new();

        let running_ids: Vec<String> = self
            .tasks
            .iter()
            .filter(|(_, t)| t.status == "running")
            .map(|(id, _)| id.clone())
            .collect();

        for id in running_ids {
            count += 1;
            if let Some(task) = self.tasks.get_mut(&id) {
                for pid in extract_task_seed_pids(task) {
                    if !seed_pids.contains(&pid) {
                        seed_pids.push(pid);
                    }
                }
                task.status = "killed".to_string();
                task.finished_at_ms.get_or_insert_with(now_unix_millis);
            }
            if let Some(child_arc) = self.child_processes.remove(&id) {
                children.push(child_arc);
            }
            self.live_outputs.remove(&id);
            self.finished_at
                .insert(id.clone(), std::time::Instant::now());
            if let Some(notify) = self.completion_notifiers.remove(&id) {
                notify.notify_waiters();
            }
        }

        (count, seed_pids, children)
    }

    /// 从命令字符串中检测服务端口和任务类型
    ///
    /// 支持显式端口参数（`--port`/`-p`）和框架默认端口推断
    fn detect_port_and_type(command: &str, dir: Option<&str>) -> (Option<u16>, Option<String>) {
        let lower = command.to_lowercase();
        let dir_lower = dir.map(|d| d.to_lowercase()).unwrap_or_default();

        let task_type: Option<String> = {
            // 优先根据目录名判断
            if dir_lower.contains("frontend")
                || dir_lower.contains("client")
                || dir_lower.contains("web")
                || dir_lower.ends_with("/fe")
            {
                Some("frontend".to_string())
            } else if dir_lower.contains("backend")
                || dir_lower.contains("server")
                || dir_lower.contains("api")
                || dir_lower.ends_with("/be")
            {
                Some("backend".to_string())
            } else if lower.contains("vite")
                || lower.contains("vue-cli-service serve")
                || lower.contains("next dev")
                || lower.contains("nuxt dev")
            {
                Some("frontend".to_string())
            } else if lower.contains("python")
                || lower.contains("flask")
                || lower.contains("uvicorn")
                || lower.contains("cargo run")
            {
                Some("backend".to_string())
            } else {
                // npm run dev/node 命令无法仅从命令字符串判断类型，留空
                None
            }
        };

        let port = if lower.contains("--port") || lower.contains("-p ") {
            let parts: Vec<&str> = command.split_whitespace().collect();
            for i in 0..parts.len() {
                if parts[i] == "--port" && i + 1 < parts.len() {
                    if let Ok(p) = parts[i + 1].parse::<u16>() {
                        return (Some(p), task_type);
                    }
                }
                if parts[i].starts_with("-p") {
                    let port_str = if parts[i] == "-p" && i + 1 < parts.len() {
                        parts[i + 1]
                    } else {
                        &parts[i][2..]
                    };
                    if let Ok(p) = port_str.parse::<u16>() {
                        return (Some(p), task_type);
                    }
                }
            }
            None
        } else if lower.contains("vite") {
            Some(5173)
        } else if lower.contains("next dev") || lower.contains("nuxt dev") {
            Some(3000)
        } else if lower.contains("npm run dev") || lower.contains("npm start") {
            // 根据目录推断端口：backend 通常是 3000/8000，frontend 通常是 5173
            if dir_lower.contains("backend")
                || dir_lower.contains("server")
                || dir_lower.contains("api")
            {
                Some(3000)
            } else {
                Some(5173)
            }
        } else if lower.contains("flask run") {
            Some(5000)
        } else if lower.contains("uvicorn") {
            Some(8000)
        } else if lower.contains("cargo run") && lower.contains("tauri") {
            Some(1420)
        } else {
            None
        };

        (port, task_type)
    }

    /// 启动后台任务
    ///
    /// 通过 PowerShell 执行命令，异步捕获输出，任务完成后推送通知
    pub async fn run(
        app: tauri::AppHandle,
        command: String,
        dir: Option<String>,
        session_id: Option<String>,
    ) -> String {
        let task_id = uuid::Uuid::new_v4().to_string()[..8].to_string();

        let short_cmd = truncate_command_preview(&command, 80);

        let (detected_port, task_type) = Self::detect_port_and_type(&command, dir.as_deref());

        let state = match app.try_state::<BackgroundState>() {
            Some(s) => s,
            // 无全局状态（理论不发生）：诚实返回失败，而不是假"started"
            None => {
                return format!(
                    "Background task {} failed: background state unavailable",
                    task_id
                );
            }
        };
        let state_clone = state.0.clone();
        {
            let mut bg = state_clone.lock().await;
            bg.tasks.insert(
                task_id.clone(),
                BackgroundTask {
                    id: task_id.clone(),
                    session_id: session_id.clone(),
                    command: command.clone(),
                    status: "running".to_string(),
                    result: None,
                    port: detected_port,
                    task_type: task_type.clone(),
                    pid: None,
                    pids: vec![],
                    started_at_ms: Some(now_unix_millis()),
                    finished_at_ms: None,
                },
            );
            bg.completion_notifiers
                .insert(task_id.clone(), Arc::new(Notify::new()));
        }

        let app_handle = app.clone();
        let task_id_async = task_id.clone();
        let cmd_async = command.clone();
        let port_async = detected_port;
        let type_async = task_type.clone();
        let session_id_clone = session_id.clone();

        // —— 进程 spawn 挪到 run() 本体（原在 tokio::spawn 闭包内）——
        // 这样返回给 tool_result 的文案能反映"启动后瞬间的真实状态"，
        // 而不是无条件的 started（秒挂的命令会被当场拦截，见下）。
        let target_dir = dir.clone().unwrap_or_else(|| {
            std::env::current_dir()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string()
        });

        // 与前台 run_shell_async 共用同一方言判定：后台任务不能因为走了另一条
        // 代码路径就换回 PowerShell（否则同一条命令前台能跑、后台语法报错）。
        let (shell, shell_args): (String, Vec<String>) =
            match crate::infra::shell_dialect::current() {
                crate::infra::shell_dialect::ShellDialect::PowerShell => {
                    // PS 5.1 不支持 `&&`，公共层把链式命令展开成"逐段执行 + 前段失败即停"。
                    let ps_cmd = crate::infra::shell_command::build_windows_ps_command(&cmd_async);
                    (
                        "powershell".to_string(),
                        vec!["-NoProfile".to_string(), "-Command".to_string(), ps_cmd],
                    )
                }
                crate::infra::shell_dialect::ShellDialect::Bash { program, .. } => (
                    program.to_string_lossy().to_string(),
                    vec!["-c".to_string(), cmd_async.clone()],
                ),
            };

        let mut cmd = tokio::process::Command::new(&shell);
        cmd.no_window().current_dir(&target_dir).args(&shell_args);
        // 与前台执行层共用同一套 PATH 刷新逻辑，避免后台任务找不到最新安装的本机工具链
        crate::infra::shell_env::apply_subprocess_env(&mut cmd);

        let mut child = match cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn() {
            Ok(c) => c,
            Err(e) => {
                // spawn 失败：标记 error；错误经返回值直接进 tool_result
                //（模型与用户当轮可见，无需再走通知队列）
                let msg = format!("Failed to spawn: {}", e);
                if let Some(st) = app_handle.try_state::<BackgroundState>() {
                    let mut bg = st.0.lock().await;
                    if let Some(task) = bg.tasks.get_mut(&task_id_async) {
                        task.status = "error".to_string();
                        task.result = Some(msg.clone());
                    }
                    bg.finish_task_and_notify(&task_id_async);
                }
                return format!("Background task {} failed to start: {}", task_id, msg);
            }
        };

        // —— 快速失败探测 ——
        // 秒挂的命令（如 shell 语法错误）在数百毫秒内退出。轮询 try_wait，
        // 命中则把错误输出直接带回 tool_result——模型当轮就能看到失败，
        // 不必等下一轮 <background-results> 注入后才自我纠正。
        let mut quick_exit: Option<String> = None;
        for _ in 0..8 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            match child.try_wait() {
                Ok(Some(status)) => {
                    // 进程已退出：管道 EOF 已到，残留输出可立即读尽
                    let mut out = String::new();
                    {
                        use tokio::io::AsyncReadExt;
                        if let Some(mut so) = child.stdout.take() {
                            let _ = AsyncReadExt::read_to_string(&mut so, &mut out).await;
                        }
                        if let Some(mut se) = child.stderr.take() {
                            let _ = AsyncReadExt::read_to_string(&mut se, &mut out).await;
                        }
                    }
                    let text = if out.trim().is_empty() {
                        format!("(no output, exit code {:?})", status.code())
                    } else {
                        out
                    };
                    quick_exit = Some(format!("[error] exit code: {:?}\n{}", status.code(), text));
                    break;
                }
                Ok(None) => {}   // 仍在运行：继续轮询
                Err(_) => break, // 探测异常：交给异步路径兜底
            }
        }
        if let Some(err_text) = quick_exit {
            // 与闭包内 error 收尾同口径：task 标 error + emit + 入通知队列
            let notif = Notification {
                task_id: task_id_async.clone(),
                session_id: session_id_clone.clone(),
                status: "error".to_string(),
                command: cmd_async.clone(),
                result: err_text.clone(),
                port: port_async,
                task_type: type_async.clone(),
            };
            let _ = app_handle.emit("bg-task-done", &notif);
            if let Some(st) = app_handle.try_state::<BackgroundState>() {
                let mut bg = st.0.lock().await;
                if let Some(task) = bg.tasks.get_mut(&task_id_async) {
                    task.status = "error".to_string();
                    task.result = Some(err_text.clone());
                }
                bg.finish_task_and_notify(&task_id_async);
            }
            return format!(
                "Background task {} failed immediately:\n{}",
                task_id, err_text
            );
        }

        // —— 正常路径：句柄提取、实时输出缓冲注册与后台生命周期托管 ——
        let child_pid = child.id();
        // 先提取 stdout/stderr pipe，避免延迟期间管道缓冲区满导致进程阻塞
        let child_stdout = child.stdout.take();
        let child_stderr = child.stderr.take();
        let child_arc = Arc::new(tokio::sync::Mutex::new(Some(child)));
        let output_buffer = Arc::new(tokio::sync::Mutex::new(String::new()));
        let max_output = crate::infra::types::constants::MAX_BACKGROUND_OUTPUT_LEN;

        {
            let mut bg = state_clone.lock().await;
            bg.child_processes
                .insert(task_id.clone(), child_arc.clone());
            bg.live_outputs
                .insert(task_id.clone(), output_buffer.clone());
            if let (Some(pid), Some(task)) = (child_pid, bg.tasks.get_mut(&task_id)) {
                // 先存根 shell PID，稍后延迟捕获完整进程树
                task.pid = Some(pid);
            }
        }

        // 立即启动 stdout/stderr 读取，超限时滑动保留最新尾部，避免管道阻塞或丢失最新报错
        if let Some(stdout) = child_stdout {
            let reader = BufReader::new(stdout);
            let mut lines = reader.lines();
            let task_id_for_stdout = task_id.clone();
            let buf = output_buffer.clone();
            tokio::spawn(async move {
                while let Ok(Some(line)) = lines.next_line().await {
                    println!("[bg:{}] {}", task_id_for_stdout, line);
                    let mut b = buf.lock().await;
                    append_bounded_output(&mut b, &line, max_output);
                }
            });
        }

        if let Some(stderr) = child_stderr {
            let reader = BufReader::new(stderr);
            let mut lines = reader.lines();
            let task_id_for_stderr = task_id.clone();
            let buf = output_buffer.clone();
            tokio::spawn(async move {
                while let Ok(Some(line)) = lines.next_line().await {
                    println!("[bg:{} ERR] {}", task_id_for_stderr, line);
                    let mut b = buf.lock().await;
                    append_bounded_output(&mut b, &line, max_output);
                }
            });
        }

        Self::spawn_lifecycle_monitor(
            app_handle,
            state_clone,
            task_id_async,
            cmd_async,
            session_id_clone,
            port_async,
            type_async,
            child_pid,
            child_arc,
            output_buffer,
            true,
        );

        let type_info = task_type
            .as_ref()
            .map(|t| format!(" [{}]", t))
            .unwrap_or_default();
        let port_info = detected_port
            .map(|p| format!(" :{}", p))
            .unwrap_or_default();
        // P0-2：返回"已提交"而非"已启动"——spawn 成功不代表命令会跑成功。
        // 秒挂的命令已在上面被快速失败探测拦截；此处能返回即表示进程仍在运行，
        // 但执行结果（如 npm install 是否成功）尚未确认。失败时前端会以小字
        // 提醒用户（background-failed 事件），由用户决定是否让 Agent 排查；
        // 模型上下文里不再注入后台任务结果。
        format!(
            "Background task {} submitted{}{}: {} (已提交，尚未确认执行结果；可用 CheckBackgroundCommand 查看实时日志或等待完成，若任务失败界面会提醒用户)",
            task_id, type_info, port_info, short_cmd
        )
    }

    /// 接管一个已在前台运行中、超过等待窗口的进程，无损转入后台托管。
    ///
    /// 返回 `(task_id, 截至接管时刻的实时日志尾部)`；若全局 `BackgroundState` 不可用则返回 `Err`。
    pub async fn adopt_running_process(
        app: tauri::AppHandle,
        handover: RunningProcessHandover,
    ) -> Result<(String, String), String> {
        let Some(state) = app.try_state::<BackgroundState>() else {
            return Err("background state unavailable".to_string());
        };
        let state_clone = state.0.clone();
        let task_id = uuid::Uuid::new_v4().to_string()[..8].to_string();
        let (detected_port, task_type) =
            Self::detect_port_and_type(&handover.command, handover.dir.as_deref());
        let child_arc = Arc::new(tokio::sync::Mutex::new(Some(handover.child)));

        // 在后台管理器注册任务、句柄、实时输出缓冲与完成通知器
        {
            let mut bg = state_clone.lock().await;
            bg.tasks.insert(
                task_id.clone(),
                BackgroundTask {
                    id: task_id.clone(),
                    session_id: handover.session_id.clone(),
                    command: handover.command.clone(),
                    status: "running".to_string(),
                    result: None,
                    port: detected_port,
                    task_type: task_type.clone(),
                    pid: handover.child_pid,
                    pids: handover.child_pid.into_iter().collect(),
                    started_at_ms: Some(handover.started_at_ms),
                    finished_at_ms: None,
                },
            );
            bg.child_processes
                .insert(task_id.clone(), child_arc.clone());
            bg.live_outputs
                .insert(task_id.clone(), handover.output_buffer.clone());
            bg.completion_notifiers
                .insert(task_id.clone(), Arc::new(Notify::new()));
        }

        // 抓取截至转后台瞬间的实时日志尾部（在锁外读取 output_buffer，零死锁风险）
        let live_tail = {
            let buf = handover.output_buffer.lock().await;
            if buf.trim().is_empty() {
                String::new()
            } else {
                tail_utf8_chars(buf.trim_end(), LIVE_OUTPUT_TAIL_CHARS)
            }
        };

        // 复用统一后台生命周期监控协程（进程已运行了一段时间，立即采样进程树无需再等 1.5s）
        Self::spawn_lifecycle_monitor(
            app,
            state_clone,
            task_id.clone(),
            handover.command,
            handover.session_id,
            detected_port,
            task_type,
            handover.child_pid,
            child_arc,
            handover.output_buffer,
            false,
        );

        Ok((task_id, live_tail))
    }

    /// 统一后台进程生命周期协程（`run` 与 `adopt_running_process` 共用）：
    /// 采样进程树 PID → 等待进程退出 → 汇总最终输出 → 推送前端事件 → 释放句柄并唤醒全部等待方。
    #[allow(clippy::too_many_arguments)]
    fn spawn_lifecycle_monitor(
        app_handle: tauri::AppHandle,
        state_clone: Arc<Mutex<BackgroundManager>>,
        task_id_async: String,
        cmd_async: String,
        session_id_clone: Option<String>,
        port_async: Option<u16>,
        type_async: Option<String>,
        child_pid: Option<u32>,
        child_arc: ChildProcessHandle,
        output_buffer: LiveOutputBuffer,
        delay_pid_capture: bool,
    ) {
        tokio::spawn(async move {
            // 新启动进程延迟 1.5s 等孙进程展开再采样进程树；接管的运行中进程已展开，立即采样即可
            if delay_pid_capture {
                tokio::time::sleep(Duration::from_millis(1500)).await;
            }
            if let Some(root_pid) = child_pid {
                let descendants =
                    tokio::task::spawn_blocking(move || find_descendant_pids(root_pid))
                        .await
                        .unwrap_or_default();
                let mut all_pids = vec![root_pid];
                all_pids.extend(descendants);
                let mut bg = state_clone.lock().await;
                if let Some(task) = bg.tasks.get_mut(&task_id_async) {
                    task.pids = all_pids;
                }
            }

            // 取出 child 进行 wait
            let mut child_owned = {
                let mut guard = child_arc.lock().await;
                match guard.take() {
                    Some(c) => c,
                    None => {
                        // child 已被 kill_task 取走，直接退出
                        return;
                    }
                }
            };

            let status = match child_owned.wait().await {
                Ok(s) => {
                    if s.success() {
                        "completed"
                    } else {
                        "error"
                    }
                }
                Err(_) => "error",
            };

            // 等待一小段时间让 stdout/stderr 读取协程排尽尾部输出
            tokio::time::sleep(Duration::from_millis(50)).await;

            let final_output = {
                let buf = output_buffer.lock().await;
                if buf.is_empty() {
                    "(process finished)".to_string()
                } else {
                    buf.clone()
                }
            };

            let notif = Notification {
                task_id: task_id_async.clone(),
                session_id: session_id_clone.clone(),
                status: status.to_string(),
                command: cmd_async.clone(),
                result: final_output,
                port: port_async,
                task_type: type_async,
            };

            // Tauri 事件推送（实时通知前端，替代轮询）
            let _ = app_handle.emit("bg-task-done", &notif);

            let mut was_killed = false;
            if let Some(st) = app_handle.try_state::<BackgroundState>() {
                let mut bg = st.0.lock().await;
                if let Some(task) = bg.tasks.get_mut(&task_id_async) {
                    // 先检查是否已被用户主动 kill，再决定是否覆盖状态（此前先覆盖再判断导致永远为 false）
                    was_killed = task.status == "killed";
                    if !was_killed {
                        task.status = status.to_string();
                    }
                    task.result = Some(notif.result.clone());
                } else {
                    // 记录已被 `kill_task` 移除也属于用户主动终止，不触发失败提醒
                    was_killed = true;
                }
                // 无论正常完成还是出错，都释放子进程句柄与实时缓冲、记录完成时间并唤醒全部等待方
                bg.finish_task_and_notify(&task_id_async);
            }

            // 失败小字提醒：任务以 error 结束（且不是用户主动 kill）时，
            // 发结构化事件让前端在聊天流里显示 notice 小字。用户看到后
            // 自行决定是否让 Agent 排查。
            if status == "error" && !was_killed {
                let mut summary = notif.result.trim().to_string();
                if summary.chars().count() > 400 {
                    summary = summary.chars().take(400).collect::<String>() + "…";
                }
                let _ = app_handle.emit(
                    "background-failed",
                    crate::infra::types::events::BackgroundFailedEvent {
                        session_id: notif.session_id,
                        task_id: notif.task_id,
                        command: notif.command,
                        result: summary,
                        port: notif.port,
                        task_type: notif.task_type,
                    },
                );
            }
        });
    }

    /// 移除单个后台任务（无论状态）
    fn remove_task(&mut self, task_id: &str) {
        self.tasks.remove(task_id);
        self.child_processes.remove(task_id);
        self.live_outputs.remove(task_id);
        self.finished_at.remove(task_id);
        if let Some(notify) = self.completion_notifiers.remove(task_id) {
            notify.notify_waiters();
        }
        println!("[BACKGROUND] Dismissed task {}", task_id);
    }

    /// 清理指定会话的所有非 running 任务
    fn remove_session_tasks(&mut self, session_id: &str) {
        let ids: Vec<String> = self
            .tasks
            .iter()
            .filter(|(_, t)| t.session_id.as_deref() == Some(session_id) && t.status != "running")
            .map(|(id, _)| id.clone())
            .collect();
        for id in &ids {
            self.tasks.remove(id);
            self.child_processes.remove(id);
            self.live_outputs.remove(id);
            self.finished_at.remove(id);
            if let Some(notify) = self.completion_notifiers.remove(id) {
                notify.notify_waiters();
            }
        }
        println!(
            "[BACKGROUND] Cleared {} tasks for session {}",
            ids.len(),
            session_id
        );
    }

    /// 按状态分级自动清理已结束的后台任务，并限制单会话已结束任务最多保留最近 10 条：
    /// - `completed`（正常完成）：5 分钟后自动清理
    /// - `error` / `killed`（异常结束）：20 分钟后自动清理，方便排查报错
    /// - `running`（运行中）：永不自动清理
    fn cleanup_expired(&mut self) {
        self.cleanup_expired_at(
            std::time::Instant::now(),
            Duration::from_secs(COMPLETED_TASK_TTL_SECS),
            Duration::from_secs(ERROR_TASK_TTL_SECS),
            MAX_FINISHED_TASKS_PER_SESSION,
        );
    }

    /// 可测试的时间与上限注入版分级清理：先按状态 TTL 清理，再按单会话上限淘汰最旧已结束任务
    fn cleanup_expired_at(
        &mut self,
        now: std::time::Instant,
        completed_ttl: Duration,
        error_ttl: Duration,
        max_finished_per_session: usize,
    ) {
        let mut expired_ids = Vec::new();
        for (id, task) in &self.tasks {
            if task.status == "running" {
                continue;
            }
            let ttl = if task.status == "completed" {
                completed_ttl
            } else {
                error_ttl
            };
            let expired = match self.finished_at.get(id) {
                Some(&finished) => now.saturating_duration_since(finished) >= ttl,
                // 若非 running 却没有完成时间戳且也没有子进程句柄，视为孤儿历史记录直接清理
                None => !self.child_processes.contains_key(id),
            };
            if expired {
                expired_ids.push(id.clone());
            }
        }
        for id in expired_ids {
            self.evict_task(&id);
        }

        // 第二阶段：按会话维度限制已结束任务数量，超出按完成时间淘汰最旧记录
        if max_finished_per_session == 0 {
            return;
        }
        let mut per_session: HashMap<Option<String>, Vec<(String, u64)>> = HashMap::new();
        for (id, task) in &self.tasks {
            if task.status == "running" {
                continue;
            }
            let sort_ts = task.finished_at_ms.or(task.started_at_ms).unwrap_or(0);
            per_session
                .entry(task.session_id.clone())
                .or_default()
                .push((id.clone(), sort_ts));
        }

        let mut overflow_ids = Vec::new();
        for (_, mut items) in per_session {
            if items.len() <= max_finished_per_session {
                continue;
            }
            items.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.0.cmp(&a.0)));
            for (id, _) in items.into_iter().skip(max_finished_per_session) {
                overflow_ids.push(id);
            }
        }
        for id in overflow_ids {
            self.evict_task(&id);
        }
    }

    /// 内部记录回收辅助（仅清理内存结构并唤醒可能的等待方）
    fn evict_task(&mut self, id: &str) {
        self.tasks.remove(id);
        self.child_processes.remove(id);
        self.live_outputs.remove(id);
        self.finished_at.remove(id);
        if let Some(notify) = self.completion_notifiers.remove(id) {
            notify.notify_waiters();
        }
    }

    /// 格式化单个任务的耗时后缀（例如 ` · 用时 12s` / ` · 已运行 1m05s`）
    fn task_elapsed_label(task: &BackgroundTask) -> String {
        let Some(started) = task.started_at_ms else {
            return String::new();
        };
        let end = if task.status == "running" {
            now_unix_millis()
        } else {
            task.finished_at_ms.unwrap_or_else(now_unix_millis)
        };
        let elapsed_ms = end.saturating_sub(started);
        if task.status == "running" {
            format!(" · 已运行 {}", format_elapsed_ms(elapsed_ms))
        } else {
            format!(" · 用时 {}", format_elapsed_ms(elapsed_ms))
        }
    }

    /// 展示排序：运行中永远置顶（按启动时间倒序），已结束按最新完成时间倒序，避免刷新乱序跳动
    fn cmp_tasks_for_display(a: &BackgroundTask, b: &BackgroundTask) -> std::cmp::Ordering {
        let a_running = a.status == "running";
        let b_running = b.status == "running";
        b_running
            .cmp(&a_running)
            .then_with(|| {
                let a_ts = if a_running {
                    a.started_at_ms.unwrap_or(0)
                } else {
                    a.finished_at_ms.or(a.started_at_ms).unwrap_or(0)
                };
                let b_ts = if b_running {
                    b.started_at_ms.unwrap_or(0)
                } else {
                    b.finished_at_ms.or(b.started_at_ms).unwrap_or(0)
                };
                b_ts.cmp(&a_ts)
            })
            .then_with(|| b.id.cmp(&a.id))
    }

    /// 格式化单个或全部任务的状态快照（`live_tail` 为在锁外安全读取的运行中实时尾部输出）
    fn format_snapshot(
        &self,
        task_id: Option<&str>,
        timed_out_wait_secs: Option<u64>,
        live_tail: Option<&str>,
    ) -> String {
        if let Some(tid) = task_id {
            if let Some(t) = self.tasks.get(tid) {
                let short_cmd = truncate_command_preview(&t.command, 60);
                let elapsed = Self::task_elapsed_label(t);
                if t.status == "running" {
                    let body = match live_tail.filter(|s| !s.trim().is_empty()) {
                        Some(tail) => format!("--- 实时输出（最新尾部）---\n{}", tail),
                        None => "(running, 尚无输出)".to_string(),
                    };
                    if let Some(waited) = timed_out_wait_secs {
                        return format!(
                            "[{}{}] {}\n{}\n\n(已等待 {} 秒，任务仍在后台运行；可继续调用 CheckBackgroundCommand 并传 wait_seconds 等待，或如确认卡死可调用 StopBackgroundCommand 终止)",
                            t.status, elapsed, short_cmd, body, waited
                        );
                    }
                    return format!("[{}{}] {}\n{}", t.status, elapsed, short_cmd, body);
                }
                let body = t.result.as_deref().unwrap_or("(process finished)");
                format!("[{}{}] {}\n{}", t.status, elapsed, short_cmd, body)
            } else {
                format!("Error: Unknown task {}", tid)
            }
        } else {
            let mut items: Vec<&BackgroundTask> = self.tasks.values().collect();
            items.sort_by(|a, b| Self::cmp_tasks_for_display(a, b));
            let lines: Vec<String> = items
                .into_iter()
                .map(|t| {
                    let short_cmd = truncate_command_preview(&t.command, 60);
                    let elapsed = Self::task_elapsed_label(t);
                    format!("{}: [{}{}] {}", t.id, t.status, elapsed, short_cmd)
                })
                .collect();
            if lines.is_empty() {
                "No background tasks.".to_string()
            } else {
                lines.join("\n")
            }
        }
    }

    /// 安全读取单任务最新快照（若处于 running 状态，在锁外异步抓取实时尾部日志，避免锁嵌套死锁）
    async fn snapshot_from_state(
        state: &Arc<Mutex<BackgroundManager>>,
        task_id: Option<&str>,
        timed_out_wait_secs: Option<u64>,
    ) -> String {
        let live_buf = {
            let mut bg = state.lock().await;
            bg.cleanup_expired();
            task_id.and_then(|tid| {
                bg.tasks
                    .get(tid)
                    .filter(|t| t.status == "running")
                    .and_then(|_| bg.live_outputs.get(tid).cloned())
            })
        };

        let live_tail = if let Some(buf_arc) = live_buf {
            let buf = buf_arc.lock().await;
            if buf.trim().is_empty() {
                None
            } else {
                Some(tail_utf8_chars(buf.trim_end(), LIVE_OUTPUT_TAIL_CHARS))
            }
        } else {
            None
        };

        let bg = state.lock().await;
        bg.format_snapshot(task_id, timed_out_wait_secs, live_tail.as_deref())
    }

    /// 基于共享状态句柄执行状态查询与可选阻塞等待（供 `check_with_wait` 与单元测试共用）。
    ///
    /// 并发防竞态要点：在持有 `Mutex` 锁期间注册 `Notify::notified()` 并调用 `enable()`，
    /// 随后立即释放锁再 `await` 超时或唤醒，避免“检查完状态、解锁后、注册等待前”丢失完成信号。
    async fn check_on_state(
        state: &Arc<Mutex<BackgroundManager>>,
        task_id: Option<String>,
        wait_seconds: Option<u64>,
    ) -> String {
        let clamped_wait = wait_seconds
            .filter(|&s| s > 0)
            .map(|s| s.min(MAX_CHECK_WAIT_SECS));

        // 仅当指定了具体 task_id 且 wait_seconds > 0 时才进入事件等待路径
        if let (Some(tid), Some(wait_secs)) = (task_id.as_deref(), clamped_wait) {
            let maybe_notify = {
                let mut bg = state.lock().await;
                bg.cleanup_expired();
                match bg.tasks.get(tid) {
                    Some(t) if t.status == "running" => bg.completion_notifiers.get(tid).cloned(),
                    _ => return bg.format_snapshot(Some(tid), None, None),
                }
            };

            if let Some(notify) = maybe_notify {
                // 零竞态等待：先构造 notified 并 pin，在持有状态锁期间二次确认仍为 running 后
                // 立刻调用 enable() 把当前协程挂进 Notify 队列，随后释放锁再 await，杜绝 missed wakeup
                let timed_out = {
                    let notified = notify.notified();
                    tokio::pin!(notified);
                    {
                        let bg = state.lock().await;
                        match bg.tasks.get(tid) {
                            Some(t) if t.status == "running" => {
                                notified.as_mut().enable();
                            }
                            _ => return bg.format_snapshot(Some(tid), None, None),
                        }
                    }
                    tokio::time::timeout(Duration::from_secs(wait_secs), notified)
                        .await
                        .is_err()
                };

                return Self::snapshot_from_state(
                    state,
                    Some(tid),
                    if timed_out { Some(wait_secs) } else { None },
                )
                .await;
            }
        }

        Self::snapshot_from_state(state, task_id.as_deref(), None).await
    }

    /// 供监控面板列出后台任务，并为运行中任务补充最新实时尾部日志预览（不改变持久结构契约）
    pub async fn list_tasks_with_live_preview(
        state: &Arc<Mutex<BackgroundManager>>,
        session_id: Option<&str>,
    ) -> Vec<BackgroundTask> {
        let (mut tasks, live_refs): (Vec<BackgroundTask>, Vec<(usize, LiveOutputBuffer)>) = {
            let mut bg = state.lock().await;
            bg.cleanup_expired();
            let mut filtered: Vec<BackgroundTask> = if let Some(sid) = session_id {
                bg.tasks
                    .values()
                    .filter(|t| t.session_id.as_deref() == Some(sid))
                    .cloned()
                    .collect()
            } else {
                bg.tasks.values().cloned().collect()
            };
            // 稳定排序：运行中置顶，已结束按最新完成时间倒序，避免前端轮询时卡片跳动
            filtered.sort_by(Self::cmp_tasks_for_display);
            let refs = filtered
                .iter()
                .enumerate()
                .filter_map(|(idx, t)| {
                    if t.status == "running" && t.result.is_none() {
                        bg.live_outputs.get(&t.id).cloned().map(|buf| (idx, buf))
                    } else {
                        None
                    }
                })
                .collect();
            (filtered, refs)
        };

        for (idx, buf_arc) in live_refs {
            let buf = buf_arc.lock().await;
            let trimmed = buf.trim();
            if !trimmed.is_empty() {
                tasks[idx].result = Some(tail_utf8_chars(trimmed, MONITOR_LIVE_TAIL_CHARS));
            }
        }

        tasks
    }

    /// 查询任务状态（立即返回当前快照）
    ///
    /// 提供 task_id 时返回单个任务详情，否则返回所有任务摘要
    pub async fn check(app: &tauri::AppHandle, task_id: Option<String>) -> String {
        Self::check_with_wait(app, task_id, None).await
    }

    /// 查询任务状态，并支持按 `wait_seconds` 阻塞等待指定任务完成（完成瞬间立即返回，超时返回当前快照）
    pub async fn check_with_wait(
        app: &tauri::AppHandle,
        task_id: Option<String>,
        wait_seconds: Option<u64>,
    ) -> String {
        if let Some(state) = app.try_state::<BackgroundState>() {
            Self::check_on_state(&state.0, task_id, wait_seconds).await
        } else {
            "Error: Background state not initialized.".to_string()
        }
    }

    /// 终止所有运行中的后台任务（撤回文件前调用，释放文件锁）。
    ///
    /// 先持短锁摘取目标 PID 与子进程句柄后立即释放锁，再在 `spawn_blocking` 中批量查杀，
    /// 避免在持有 `BackgroundState` 锁或 Tokio worker 上同步阻塞。
    pub async fn kill_all_background(app: &tauri::AppHandle) {
        let Some(state) = app.try_state::<BackgroundState>() else {
            return;
        };
        let (count, seed_pids, children) = {
            let mut bg = state.0.lock().await;
            bg.detach_all_running_for_kill()
        };

        for child_arc in children {
            if let Ok(mut guard) = child_arc.try_lock() {
                if let Some(ref mut child) = *guard {
                    let _ = child.start_kill();
                }
            }
        }

        if !seed_pids.is_empty() {
            let _ =
                tokio::task::spawn_blocking(move || kill_pids_and_descendants(&seed_pids)).await;
        }
        println!("[BACKGROUND] Killed {} running tasks", count);
    }

    /// 移除单个后台任务（仅清理记录，不杀进程）
    pub async fn dismiss_task(app: &tauri::AppHandle, task_id: &str) -> bool {
        if let Some(state) = app.try_state::<BackgroundState>() {
            let mut bg = state.0.lock().await;
            bg.remove_task(task_id);
            true
        } else {
            false
        }
    }

    /// 同步杀所有运行中任务的进程树（用于退出时清理，不依赖 tokio runtime）
    pub fn kill_all_process_tree(&mut self) {
        let mut all_seeds = Vec::new();
        let running_ids: Vec<String> = self
            .tasks
            .iter()
            .filter(|(_, task)| task.status == "running")
            .map(|(id, _)| id.clone())
            .collect();

        for task_id in &running_ids {
            if let Some(task) = self.tasks.get(task_id) {
                for pid in extract_task_seed_pids(task) {
                    if !all_seeds.contains(&pid) {
                        all_seeds.push(pid);
                    }
                }
            }
            if let Some(child_arc) = self.child_processes.remove(task_id) {
                if let Ok(mut guard) = child_arc.try_lock() {
                    if let Some(ref mut child) = *guard {
                        let _ = child.start_kill();
                    }
                }
            }
        }
        if !all_seeds.is_empty() {
            let _ = kill_pids_and_descendants(&all_seeds);
        }
        self.tasks.clear();
        self.child_processes.clear();
        self.live_outputs.clear();
        self.finished_at.clear();
        for (_, notify) in self.completion_notifiers.drain() {
            notify.notify_waiters();
        }
    }

    /// 终止并移除单个后台任务（短锁摘取目标 + 锁外 `spawn_blocking` 终止整棵进程树）
    pub async fn kill_task(app: &tauri::AppHandle, task_id: &str) -> bool {
        let Some(state) = app.try_state::<BackgroundState>() else {
            return false;
        };

        let (seed_pids, child_arc) = {
            let mut bg = state.0.lock().await;
            let seeds = bg
                .tasks
                .get(task_id)
                .map(extract_task_seed_pids)
                .unwrap_or_default();
            let child = bg.child_processes.remove(task_id);
            bg.remove_task(task_id);
            (seeds, child)
        };

        if let Some(child_arc) = child_arc {
            if let Ok(mut guard) = child_arc.try_lock() {
                if let Some(ref mut child) = *guard {
                    let _ = child.start_kill();
                }
            }
        }

        let all_targets = if seed_pids.is_empty() {
            vec![]
        } else {
            tokio::task::spawn_blocking(move || kill_pids_and_descendants(&seed_pids))
                .await
                .unwrap_or_default()
        };

        let killed = !all_targets.is_empty();
        println!(
            "[BACKGROUND] Killed task {} (pids: {:?}, effective: {})",
            task_id, all_targets, killed
        );
        killed
    }

    /// 供主 Agent 的 `StopBackgroundCommand` 工具调用：按会话归属校验后终止指定后台任务。
    ///
    /// 安全硬边界：只允许终止属于当前 `session_id` 的任务，防止模型传错 ID 误杀其他会话的服务。
    pub async fn kill_session_task(
        app: &tauri::AppHandle,
        task_id: &str,
        session_id: &str,
    ) -> Result<String, String> {
        let Some(state) = app.try_state::<BackgroundState>() else {
            return Err("后台任务管理器尚未初始化".to_string());
        };

        let (short_cmd, is_running) = {
            let bg = state.0.lock().await;
            let Some(task) = bg.tasks.get(task_id) else {
                return Err(format!("未找到后台任务 {}", task_id));
            };
            if task.session_id.as_deref() != Some(session_id) {
                return Err(format!(
                    "拒绝终止：后台任务 {} 不属于当前会话，无权跨会话终止",
                    task_id
                ));
            }
            (
                truncate_command_preview(&task.command, 60),
                task.status == "running",
            )
        };

        if !is_running {
            return Ok(format!(
                "后台任务 {}（{}）已处于结束状态，无需终止。",
                task_id, short_cmd
            ));
        }

        let killed = Self::kill_task(app, task_id).await;
        if killed {
            Ok(format!(
                "已终止后台任务 {}（{}）及其子进程树。",
                task_id, short_cmd
            ))
        } else {
            Ok(format!(
                "已清理后台任务 {}（{}）（目标进程可能已自行退出）。",
                task_id, short_cmd
            ))
        }
    }

    /// 清理指定会话的非运行中任务
    pub async fn clear_session_tasks(app: &tauri::AppHandle, session_id: &str) -> usize {
        if let Some(state) = app.try_state::<BackgroundState>() {
            let mut bg = state.0.lock().await;
            let before = bg.tasks.len();
            bg.remove_session_tasks(session_id);
            before - bg.tasks.len()
        } else {
            0
        }
    }
}

/// Tauri 状态包装器，用于注入到应用状态管理
pub struct BackgroundState(pub Arc<Mutex<BackgroundManager>>);

impl Default for BackgroundState {
    fn default() -> Self {
        Self(Arc::new(Mutex::new(BackgroundManager::new())))
    }
}

/// 记录当前正在进行上下文压缩的会话，用于前端 F5 刷新后恢复"压缩中"状态
pub struct CompactingState(pub std::sync::Mutex<std::collections::HashSet<String>>);

impl Default for CompactingState {
    fn default() -> Self {
        Self(std::sync::Mutex::new(std::collections::HashSet::new()))
    }
}

impl CompactingState {
    pub fn is_compacting(&self, session_id: &str) -> bool {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .contains(session_id)
    }

    /// 原子更新单会话压缩状态；开始时返回 false 表示已有压缩任务占用。
    pub fn set_compacting(&self, session_id: &str, active: bool) -> bool {
        let mut set = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if active {
            set.insert(session_id.to_string())
        } else {
            set.remove(session_id)
        }
    }
}

#[cfg(test)]
mod process_tree_tests {
    use super::*;

    #[test]
    fn parses_parent_child_edges_and_skips_malformed_lines() {
        let sample = "100 200\n  200   301 \nbad line\n200 0\n301 401\n";
        assert_eq!(
            parse_process_edges(sample),
            vec![(100, 200), (200, 301), (301, 401)]
        );
    }

    #[test]
    fn collects_multilevel_descendants_and_handles_cycles() {
        let edges = vec![
            (100, 200),
            (100, 201),
            (200, 300),
            (300, 100), // 构造环路验证不死循环
            (999, 888), // 无关进程树不应被误伤
        ];
        let mut descendants = collect_descendants_from_edges(&[100], &edges);
        descendants.sort_unstable();
        assert_eq!(descendants, vec![200, 201, 300]);
    }

    #[test]
    fn truncates_multibyte_utf8_commands_without_panicking() {
        // 构造含中文的长命令：第 60 / 80 字节若按字节切会落在汉字中间触发 panic
        let cmd = format!("cargo test -- {}", "中文路径参数测试".repeat(12));
        let preview_60 = truncate_command_preview(&cmd, 60);
        let preview_80 = truncate_command_preview(&cmd, 80);
        assert!(preview_60.ends_with("..."));
        assert!(preview_80.ends_with("..."));
        assert_eq!(preview_60.chars().count(), 63);
        assert_eq!(preview_80.chars().count(), 83);
        assert_eq!(truncate_command_preview("短命令", 60), "短命令");
    }

    #[test]
    fn cleanup_expired_keeps_recent_finished_tasks_and_evicts_old_ones() {
        let mut mgr = BackgroundManager::new();
        // 使用正向时间加法构造基线，避免 Windows 刚开机时 `Instant::now() - 3600s` 下溢 panic
        let base = std::time::Instant::now();
        let check_now = base + Duration::from_secs(3600);

        mgr.tasks.insert(
            "running_1".to_string(),
            BackgroundTask {
                id: "running_1".to_string(),
                session_id: Some("s1".to_string()),
                command: "npm run dev".to_string(),
                status: "running".to_string(),
                result: None,
                port: None,
                task_type: None,
                pid: None,
                pids: vec![],
                started_at_ms: Some(1000),
                finished_at_ms: None,
            },
        );
        mgr.tasks.insert(
            "done_recent".to_string(),
            BackgroundTask {
                id: "done_recent".to_string(),
                session_id: Some("s1".to_string()),
                command: "cargo test".to_string(),
                status: "completed".to_string(),
                result: Some("ok".to_string()),
                port: None,
                task_type: None,
                pid: None,
                pids: vec![],
                started_at_ms: Some(2000),
                finished_at_ms: Some(3000),
            },
        );
        // 刚完成 60 秒（未满 5 分钟），应保留
        mgr.finished_at
            .insert("done_recent".to_string(), base + Duration::from_secs(3540));

        mgr.tasks.insert(
            "done_old".to_string(),
            BackgroundTask {
                id: "done_old".to_string(),
                session_id: Some("s1".to_string()),
                command: "old build".to_string(),
                status: "completed".to_string(),
                result: Some("old".to_string()),
                port: None,
                task_type: None,
                pid: None,
                pids: vec![],
                started_at_ms: Some(100),
                finished_at_ms: Some(200),
            },
        );
        // 已完成 600 秒（超过 5 分钟 TTL），应清理
        mgr.finished_at
            .insert("done_old".to_string(), base + Duration::from_secs(3000));

        mgr.tasks.insert(
            "err_kept".to_string(),
            BackgroundTask {
                id: "err_kept".to_string(),
                session_id: Some("s1".to_string()),
                command: "failed test".to_string(),
                status: "error".to_string(),
                result: Some("err".to_string()),
                port: None,
                task_type: None,
                pid: None,
                pids: vec![],
                started_at_ms: Some(500),
                finished_at_ms: Some(600),
            },
        );
        // 失败已过 600 秒（超过 5 分钟但未满 20 分钟 error TTL），应保留方便排查
        mgr.finished_at
            .insert("err_kept".to_string(), base + Duration::from_secs(3000));

        mgr.cleanup_expired_at(
            check_now,
            Duration::from_secs(COMPLETED_TASK_TTL_SECS),
            Duration::from_secs(ERROR_TASK_TTL_SECS),
            MAX_FINISHED_TASKS_PER_SESSION,
        );

        assert!(mgr.tasks.contains_key("running_1"));
        assert!(mgr.tasks.contains_key("done_recent"));
        assert!(mgr.tasks.contains_key("err_kept"));
        assert!(!mgr.tasks.contains_key("done_old"));
        assert!(!mgr.finished_at.contains_key("done_old"));
    }

    #[test]
    fn cleanup_expired_enforces_per_session_finished_cap() {
        let mut mgr = BackgroundManager::new();
        let now = std::time::Instant::now();
        for i in 1..=12u64 {
            let id = format!("t_{:02}", i);
            mgr.tasks.insert(
                id.clone(),
                BackgroundTask {
                    id: id.clone(),
                    session_id: Some("s1".to_string()),
                    command: format!("cmd {}", i),
                    status: "completed".to_string(),
                    result: Some("ok".to_string()),
                    port: None,
                    task_type: None,
                    pid: None,
                    pids: vec![],
                    started_at_ms: Some(i * 1000),
                    finished_at_ms: Some(i * 1000 + 500),
                },
            );
            mgr.finished_at.insert(id, now);
        }

        mgr.cleanup_expired_at(
            now,
            Duration::from_secs(COMPLETED_TASK_TTL_SECS),
            Duration::from_secs(ERROR_TASK_TTL_SECS),
            10,
        );
        assert_eq!(mgr.tasks.len(), 10);
        // 最旧的 t_01 / t_02 被淘汰，最新的 t_12 保留
        assert!(!mgr.tasks.contains_key("t_01"));
        assert!(!mgr.tasks.contains_key("t_02"));
        assert!(mgr.tasks.contains_key("t_12"));
    }

    #[tokio::test]
    async fn check_on_state_wakes_immediately_on_completion() {
        let state = Arc::new(Mutex::new(BackgroundManager::new()));
        {
            let mut bg = state.lock().await;
            bg.tasks.insert(
                "t1".to_string(),
                BackgroundTask {
                    id: "t1".to_string(),
                    session_id: Some("s1".to_string()),
                    command: "cargo test".to_string(),
                    status: "running".to_string(),
                    result: None,
                    port: None,
                    task_type: None,
                    pid: None,
                    pids: vec![],
                    started_at_ms: Some(now_unix_millis()),
                    finished_at_ms: None,
                },
            );
            bg.completion_notifiers
                .insert("t1".to_string(), Arc::new(Notify::new()));
        }

        let state_bg = state.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(60)).await;
            let mut bg = state_bg.lock().await;
            if let Some(task) = bg.tasks.get_mut("t1") {
                task.status = "completed".to_string();
                task.result = Some("all passed".to_string());
            }
            bg.finish_task_and_notify("t1");
        });

        let started = std::time::Instant::now();
        let output =
            BackgroundManager::check_on_state(&state, Some("t1".to_string()), Some(10)).await;
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "任务完成后应立即唤醒返回，而不是等到超时"
        );
        assert!(output.contains("[completed"));
        assert!(output.contains("all passed"));
    }

    #[tokio::test]
    async fn check_on_state_returns_snapshot_on_timeout() {
        let state = Arc::new(Mutex::new(BackgroundManager::new()));
        {
            let mut bg = state.lock().await;
            bg.tasks.insert(
                "t2".to_string(),
                BackgroundTask {
                    id: "t2".to_string(),
                    session_id: Some("s1".to_string()),
                    command: "long job".to_string(),
                    status: "running".to_string(),
                    result: None,
                    port: None,
                    task_type: None,
                    pid: None,
                    pids: vec![],
                    started_at_ms: Some(now_unix_millis()),
                    finished_at_ms: None,
                },
            );
            bg.completion_notifiers
                .insert("t2".to_string(), Arc::new(Notify::new()));
        }

        let output =
            BackgroundManager::check_on_state(&state, Some("t2".to_string()), Some(1)).await;
        assert!(output.contains("[running"));
        assert!(output.contains("已等待 1 秒"));
    }

    #[test]
    fn append_bounded_output_keeps_latest_tail_with_utf8_safety() {
        let mut buf = String::new();
        for i in 1..=20 {
            append_bounded_output(&mut buf, &format!("第{:02}行：正在编译模块", i), 120);
        }
        assert!(buf.len() <= 120);
        assert!(buf.contains("第20行：正在编译模块"));
        assert!(!buf.contains("第01行：正在编译模块"));

        let tail = tail_utf8_chars("一二三四五六七八九十", 4);
        assert!(tail.contains("前略 6 字符"));
        assert!(tail.ends_with("七八九十"));
    }

    #[tokio::test]
    async fn running_task_exposes_live_output_to_check_and_monitor() {
        let state = Arc::new(Mutex::new(BackgroundManager::new()));
        let live_buf = Arc::new(Mutex::new(
            "Compiling crate A\nCompiling crate B\n".to_string(),
        ));
        {
            let mut bg = state.lock().await;
            bg.tasks.insert(
                "live_1".to_string(),
                BackgroundTask {
                    id: "live_1".to_string(),
                    session_id: Some("s1".to_string()),
                    command: "cargo build".to_string(),
                    status: "running".to_string(),
                    result: None,
                    port: None,
                    task_type: None,
                    pid: None,
                    pids: vec![],
                    started_at_ms: Some(now_unix_millis()),
                    finished_at_ms: None,
                },
            );
            bg.live_outputs
                .insert("live_1".to_string(), live_buf.clone());
        }

        let check_out =
            BackgroundManager::check_on_state(&state, Some("live_1".to_string()), None).await;
        assert!(check_out.contains("实时输出"));
        assert!(check_out.contains("Compiling crate B"));

        let monitor_list =
            BackgroundManager::list_tasks_with_live_preview(&state, Some("s1")).await;
        assert_eq!(monitor_list.len(), 1);
        assert!(monitor_list[0]
            .result
            .as_deref()
            .unwrap_or("")
            .contains("Compiling crate B"));
    }
}
