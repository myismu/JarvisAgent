//! # github/clone_manager.rs — 后台异步 Git 仓库克隆任务管理器
//!
//! 将大型 Git 仓库克隆从同步阻塞 IPC 重构为事件驱动的后台任务模型：
//! - 预检参数与目标目录后立即返回 `GitHubCloneTask`（前端关闭弹窗不锁死工作区）
//! - 通过 `git clone --progress` 流式读取 `stderr`，实时解析阶段、百分比、传输量与速率并节流推送 `github-clone-progress`
//! - 支持可选浅克隆（`--depth 1`）大幅缩短大型仓库下载耗时
//! - 支持中途取消（精准终止 `git` 及其网络子进程树，并递归清除 Windows 只读属性后清理半成品目录）
//! - 克隆成功后自动复用 `core::session::open_or_revive_project` 注册项目并广播 `session-updated` 静默刷新侧边栏
//!
//! ## Key Exports
//! - `GITHUB_CLONE_PROGRESS_EVENT`: Tauri 推送事件名（`"github-clone-progress"`）
//! - `CloneTaskManagerState`: Tauri 托管状态包装（类比 Spring 单例 Bean）
//! - `CloneTaskManager`: 后台克隆任务注册表与调度器
//!
//! ## Dependencies
//! - Internal: `crate::core::git::runner`, `crate::core::github::{oauth, types}`, `crate::core::session`
//! - External: `tauri`, `tokio`, `tokio_util`
//!
//! ## Constraints
//! - `std::sync::Mutex` 仅用于微秒级内存状态读写，绝不跨 `.await` 或磁盘/进程 I/O 持有锁
//! - 仅在预检确认目标目录此前不存在且未被并发任务占用时才允许启动，从而保证取消/失败清理目录的绝对安全性

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tauri::{AppHandle, Emitter};
use tokio::io::AsyncReadExt;
use tokio_util::sync::CancellationToken;

use crate::core::git;
use crate::core::session;

use super::oauth;
use super::types::{GitHubClonePhase, GitHubCloneStatus, GitHubCloneTask};
use super::{derive_repo_folder_name, validate_clone_url, validate_folder_name};

/// Tauri 推送事件名：后台 Git 克隆任务进度与状态变更通知
pub const GITHUB_CLONE_PROGRESS_EVENT: &str = "github-clone-progress";

/// 侧边栏项目/会话列表刷新通知事件（与 `command::project`、`command::session` 保持一致）
const SESSION_UPDATED_EVENT: &str = "session-updated";

/// 进度事件推送最小节流间隔（毫秒），防止高频 `\r` 输出淹没前端渲染线程
const PROGRESS_EMIT_INTERVAL: Duration = Duration::from_millis(120);

/// 单帧 stderr 缓冲上限（字节），防止异常输出造成内存膨胀
const MAX_FRAME_BYTES: usize = 16 * 1024;

/// 最多保留的终态任务数量，避免长时运行后内存无限累积
const MAX_FINISHED_TASKS: usize = 20;

/// Tauri 托管状态：供 `command::github` 与应用退出钩子共享同一管理器实例
pub struct CloneTaskManagerState(pub Arc<CloneTaskManager>);

struct ManagedCloneEntry {
    snapshot: GitHubCloneTask,
    normalized_target: String,
    cancel: CancellationToken,
    pid: Option<u32>,
}

/// 后台 Git 仓库克隆任务管理器（类比 Java 中的 `ConcurrentHashMap<TaskId, Future/Process>` 任务注册表）
pub struct CloneTaskManager {
    seq: AtomicU64,
    tasks: Mutex<HashMap<String, ManagedCloneEntry>>,
}

impl Default for CloneTaskManager {
    fn default() -> Self {
        Self::new()
    }
}

impl CloneTaskManager {
    pub fn new() -> Self {
        Self {
            seq: AtomicU64::new(1),
            tasks: Mutex::new(HashMap::new()),
        }
    }

    pub fn new_arc() -> Arc<Self> {
        Arc::new(Self::new())
    }

    /// 导出当前所有活跃 Git 克隆任务的去重子进程 PID（用于系统内存归因统计）
    pub fn list_active_pids(&self) -> Vec<u32> {
        let guard = self.tasks.lock().unwrap_or_else(|e| e.into_inner());
        let mut pids = Vec::new();
        for entry in guard.values() {
            if is_active_status(entry.snapshot.status) {
                if let Some(pid) = entry.pid {
                    if pid > 0 && !pids.contains(&pid) {
                        pids.push(pid);
                    }
                }
            }
        }
        pids
    }

    /// 启动后台克隆任务：先同步校验参数与目录冲突，通过后立即入队派发并返回初始任务快照
    pub async fn start_clone(
        self: &Arc<Self>,
        app: AppHandle,
        clone_url: String,
        parent_dir: PathBuf,
        folder_name: Option<String>,
        shallow: bool,
    ) -> Result<GitHubCloneTask, String> {
        let clean_url = validate_clone_url(&clone_url)?;
        if !parent_dir.exists() || !parent_dir.is_dir() {
            return Err(format!(
                "目标父目录不存在或不是文件夹：{}",
                parent_dir.display()
            ));
        }

        let chosen_folder = match folder_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(custom) => validate_folder_name(custom)?,
            None => validate_folder_name(&derive_repo_folder_name(&clean_url))?,
        };

        let target_dir = parent_dir.join(&chosen_folder);
        if target_dir.exists() {
            return Err(format!(
                "目标目录「{}」已存在，请更换文件夹名称或选择其他父目录",
                target_dir.display()
            ));
        }

        let normalized_target = normalize_path_key(&target_dir);
        let now = now_unix_millis();
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        let task_id = format!("clone-{}-{}", seq, now);
        let cancel = CancellationToken::new();

        let initial_snapshot = GitHubCloneTask {
            task_id: task_id.clone(),
            repo_name: chosen_folder.clone(),
            clone_url: clean_url.clone(),
            target_dir: target_dir.to_string_lossy().into_owned(),
            shallow,
            status: GitHubCloneStatus::Running,
            phase: GitHubClonePhase::Preparing,
            percent: None,
            transferred: None,
            speed: None,
            detail: None,
            error: None,
            project: None,
            started_at: now,
            updated_at: now,
        };

        {
            let mut guard = self.tasks.lock().unwrap_or_else(|e| e.into_inner());
            // 防止并发提交两个指向同一目标路径的克隆任务互相覆盖或误删目录
            let conflict = guard.values().any(|entry| {
                is_active_status(entry.snapshot.status)
                    && entry.normalized_target == normalized_target
            });
            if conflict {
                return Err(format!(
                    "目标目录「{}」已有正在进行的克隆任务，请勿重复启动",
                    target_dir.display()
                ));
            }
            prune_finished_tasks(&mut guard);
            guard.insert(
                task_id.clone(),
                ManagedCloneEntry {
                    snapshot: initial_snapshot.clone(),
                    normalized_target,
                    cancel: cancel.clone(),
                    pid: None,
                },
            );
        }

        // 先广播任务创建事件，保证前端标题栏胶囊与监听端立即同步
        emit_task_snapshot(&app, &initial_snapshot);

        // 派发真正执行 `git clone --progress` 的后台异步任务
        let manager = Arc::clone(self);
        let task_id_for_bg = task_id.clone();
        tauri::async_runtime::spawn(async move {
            manager
                .run_clone_job(
                    app,
                    task_id_for_bg,
                    clean_url,
                    parent_dir,
                    chosen_folder,
                    target_dir,
                    shallow,
                    cancel,
                )
                .await;
        });

        Ok(initial_snapshot)
    }

    /// 取消指定的后台克隆任务（幂等：若任务已进入终态则直接返回当前快照）
    pub fn cancel_clone(&self, app: &AppHandle, task_id: &str) -> Result<GitHubCloneTask, String> {
        let (snapshot, cancel_token, pid_to_kill) = {
            let mut guard = self.tasks.lock().unwrap_or_else(|e| e.into_inner());
            let entry = guard
                .get_mut(task_id)
                .ok_or_else(|| format!("未找到克隆任务：{}", task_id))?;

            if !is_active_status(entry.snapshot.status) {
                return Ok(entry.snapshot.clone());
            }

            entry.snapshot.status = GitHubCloneStatus::Cancelling;
            entry.snapshot.updated_at = now_unix_millis();
            (entry.snapshot.clone(), entry.cancel.clone(), entry.pid)
        };

        emit_task_snapshot(app, &snapshot);
        cancel_token.cancel();

        // 若进程已启动，提前触发一次异步进程树终止，避免阻塞调用命令响应
        if let Some(pid) = pid_to_kill {
            tauri::async_runtime::spawn_blocking(move || {
                kill_process_tree(pid);
            });
        }

        Ok(snapshot)
    }

    /// 返回当前全部后台克隆任务列表（按启动时间倒序，最新任务在前）
    pub fn list_tasks(&self) -> Vec<GitHubCloneTask> {
        let guard = self.tasks.lock().unwrap_or_else(|e| e.into_inner());
        let mut items: Vec<GitHubCloneTask> =
            guard.values().map(|entry| entry.snapshot.clone()).collect();
        items.sort_by_key(|b| std::cmp::Reverse(b.started_at));
        items
    }

    /// 移除单条已结束的克隆任务记录（运行中/取消中的任务不允许直接移除）
    pub fn dismiss_task(&self, task_id: &str) -> Result<bool, String> {
        let mut guard = self.tasks.lock().unwrap_or_else(|e| e.into_inner());
        let Some(entry) = guard.get(task_id) else {
            return Ok(false);
        };
        if is_active_status(entry.snapshot.status) {
            return Err("任务正在进行中，请先取消后再移除".to_string());
        }
        guard.remove(task_id);
        Ok(true)
    }

    /// 一键清空所有已结束（已完成 / 失败 / 已取消）的任务记录
    pub fn clear_finished_tasks(&self) -> u32 {
        let mut guard = self.tasks.lock().unwrap_or_else(|e| e.into_inner());
        let before = guard.len();
        guard.retain(|_, entry| is_active_status(entry.snapshot.status));
        (before.saturating_sub(guard.len())) as u32
    }

    /// 应用退出兜底清理：同步终止所有进行中的克隆进程树并尽力删除半成品目录
    pub fn cancel_all_on_exit(&self) {
        let active_items: Vec<(CancellationToken, Option<u32>, PathBuf)> = {
            let mut guard = self.tasks.lock().unwrap_or_else(|e| e.into_inner());
            guard
                .values_mut()
                .filter(|entry| is_active_status(entry.snapshot.status))
                .map(|entry| {
                    entry.snapshot.status = GitHubCloneStatus::Cancelled;
                    entry.snapshot.updated_at = now_unix_millis();
                    (
                        entry.cancel.clone(),
                        entry.pid.take(),
                        PathBuf::from(&entry.snapshot.target_dir),
                    )
                })
                .collect()
        };

        for (token, pid, target_dir) in active_items {
            token.cancel();
            if let Some(p) = pid {
                kill_process_tree(p);
            }
            if target_dir.exists() {
                let _ = remove_dir_all_force_with_retry(&target_dir, 3);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_clone_job(
        self: Arc<Self>,
        app: AppHandle,
        task_id: String,
        clean_url: String,
        parent_dir: PathBuf,
        chosen_folder: String,
        target_dir: PathBuf,
        shallow: bool,
        cancel: CancellationToken,
    ) {
        // 启动前若用户已极速取消，直接进入取消终态
        if cancel.is_cancelled() {
            self.finish_cancelled(&app, &task_id, &target_dir).await;
            return;
        }

        // 仅当目标地址为 https://github.com/... 且本机已登录并具备 repo 权限时注入短期安全令牌
        let token = if git::runner::is_github_https_url(&clean_url) {
            match oauth::ensure_valid_access_token(false).await {
                Ok(t) if t.has_scope("repo") => Some(t.access_token),
                _ => None,
            }
        } else {
            None
        };

        if cancel.is_cancelled() {
            self.finish_cancelled(&app, &task_id, &target_dir).await;
            return;
        }

        let mut args: Vec<&str> = vec!["clone", "--progress"];
        if shallow {
            args.push("--depth");
            args.push("1");
        }
        args.push("--");
        args.push(&clean_url);
        args.push(&chosen_folder);

        let mut cmd =
            git::runner::build_tokio_git_network_command(&parent_dir, &args, token.as_deref());
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(err) => {
                self.finish_failed(
                    &app,
                    &task_id,
                    &target_dir,
                    format!(
                        "无法启动 git 克隆进程（请确认已安装 Git 并加入 PATH）：{}",
                        err
                    ),
                )
                .await;
                return;
            }
        };

        let child_pid = child.id();
        self.set_task_pid(&task_id, child_pid);

        let Some(mut stderr) = child.stderr.take() else {
            let _ = child.kill().await;
            let _ = child.wait().await;
            self.set_task_pid(&task_id, None);
            self.finish_failed(
                &app,
                &task_id,
                &target_dir,
                "无法捕获 git 克隆进度输出流".to_string(),
            )
            .await;
            return;
        };

        let mut parser = GitProgressStreamParser::new();
        let mut read_buf = [0u8; 4096];
        let mut last_emit = Instant::now() - PROGRESS_EMIT_INTERVAL;
        let mut last_phase = GitHubClonePhase::Preparing;
        let mut cancelled_during_run = false;

        loop {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => {
                    cancelled_during_run = true;
                    break;
                }
                read_res = stderr.read(&mut read_buf) => {
                    match read_res {
                        Ok(0) => {
                            // EOF：刷新最后残留的不完整行
                            if let Some(update) = parser.flush() {
                                self.apply_progress_update(&app, &task_id, update, true, &mut last_emit, &mut last_phase);
                            }
                            break;
                        }
                        Ok(n) => {
                            let updates = parser.push_bytes(&read_buf[..n]);
                            for update in updates {
                                self.apply_progress_update(&app, &task_id, update, false, &mut last_emit, &mut last_phase);
                            }
                        }
                        Err(_) => {
                            break;
                        }
                    }
                }
            }
        }

        if cancelled_during_run || cancel.is_cancelled() {
            // 先终止整个进程树（Windows 下确保连同 git-remote-https / ssh 一并退出）再回收子进程
            if let Some(pid) = child_pid {
                let _ = tauri::async_runtime::spawn_blocking(move || {
                    kill_process_tree(pid);
                })
                .await;
            }
            let _ = child.kill().await;
            let _ = child.wait().await;
            self.set_task_pid(&task_id, None);
            self.finish_cancelled(&app, &task_id, &target_dir).await;
            return;
        }

        let exit_status = match child.wait().await {
            Ok(status) => status,
            Err(err) => {
                self.set_task_pid(&task_id, None);
                self.finish_failed(
                    &app,
                    &task_id,
                    &target_dir,
                    format!("等待 git 克隆进程结束失败：{}", err),
                )
                .await;
                return;
            }
        };
        self.set_task_pid(&task_id, None);

        // 等待退出间隙可能又收到了取消指令
        if cancel.is_cancelled() {
            self.finish_cancelled(&app, &task_id, &target_dir).await;
            return;
        }

        if !exit_status.success() {
            let err_msg = parser.build_error_message(exit_status.code());
            self.finish_failed(&app, &task_id, &target_dir, err_msg)
                .await;
            return;
        }

        // 克隆成功：切换至「注册项目」阶段并写入项目表
        self.update_phase_and_emit(&app, &task_id, GitHubClonePhase::Registering, Some(100));

        let target_str = target_dir.to_string_lossy().into_owned();
        let register_res = tauri::async_runtime::spawn_blocking(move || {
            session::open_or_revive_project(&target_str)
        })
        .await;

        let project = match register_res {
            Ok(Ok(meta)) => meta,
            Ok(Err(err)) => {
                self.finish_failed_without_delete(
                    &app,
                    &task_id,
                    format!("仓库已克隆完成，但自动注册项目失败：{}", err),
                );
                return;
            }
            Err(err) => {
                self.finish_failed_without_delete(
                    &app,
                    &task_id,
                    format!("注册项目后台任务异常：{}", err),
                );
                return;
            }
        };

        let final_snapshot = {
            let mut guard = self.tasks.lock().unwrap_or_else(|e| e.into_inner());
            let Some(entry) = guard.get_mut(&task_id) else {
                return;
            };
            entry.snapshot.status = GitHubCloneStatus::Completed;
            entry.snapshot.phase = GitHubClonePhase::Done;
            entry.snapshot.percent = Some(100);
            entry.snapshot.speed = None;
            entry.snapshot.error = None;
            entry.snapshot.project = Some(project);
            entry.snapshot.updated_at = now_unix_millis();
            let snap = entry.snapshot.clone();
            prune_finished_tasks(&mut guard);
            snap
        };

        emit_task_snapshot(&app, &final_snapshot);
        // 静默通知侧边栏重新拉取项目列表，不打断用户当前视图与对话
        let _ = app.emit(SESSION_UPDATED_EVENT, ());
    }

    fn set_task_pid(&self, task_id: &str, pid: Option<u32>) {
        let mut guard = self.tasks.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = guard.get_mut(task_id) {
            entry.pid = pid;
        }
    }

    fn apply_progress_update(
        &self,
        app: &AppHandle,
        task_id: &str,
        update: ParsedProgressUpdate,
        force_emit: bool,
        last_emit: &mut Instant,
        last_phase: &mut GitHubClonePhase,
    ) {
        let phase_changed = update.phase != *last_phase;
        let hit_hundred = update.percent == Some(100);
        let should_emit = force_emit
            || phase_changed
            || hit_hundred
            || last_emit.elapsed() >= PROGRESS_EMIT_INTERVAL;

        let snapshot_to_emit = {
            let mut guard = self.tasks.lock().unwrap_or_else(|e| e.into_inner());
            let Some(entry) = guard.get_mut(task_id) else {
                return;
            };
            if entry.snapshot.status != GitHubCloneStatus::Running {
                return;
            }
            if phase_changed {
                // 切换新阶段时清理上一阶段的速率与百分比，避免阶段错位显示
                entry.snapshot.percent = None;
                entry.snapshot.speed = None;
            }
            entry.snapshot.phase = update.phase;
            if update.percent.is_some() {
                entry.snapshot.percent = update.percent;
            }
            if update.transferred.is_some() {
                entry.snapshot.transferred = update.transferred;
            }
            if update.speed.is_some() {
                entry.snapshot.speed = update.speed;
            }
            entry.snapshot.detail = Some(update.raw_line);
            entry.snapshot.updated_at = now_unix_millis();
            if should_emit {
                Some(entry.snapshot.clone())
            } else {
                None
            }
        };

        *last_phase = update.phase;
        if let Some(snap) = snapshot_to_emit {
            *last_emit = Instant::now();
            emit_task_snapshot(app, &snap);
        }
    }

    fn update_phase_and_emit(
        &self,
        app: &AppHandle,
        task_id: &str,
        phase: GitHubClonePhase,
        percent: Option<u8>,
    ) {
        let snapshot = {
            let mut guard = self.tasks.lock().unwrap_or_else(|e| e.into_inner());
            let Some(entry) = guard.get_mut(task_id) else {
                return;
            };
            entry.snapshot.phase = phase;
            entry.snapshot.percent = percent;
            entry.snapshot.speed = None;
            entry.snapshot.updated_at = now_unix_millis();
            entry.snapshot.clone()
        };
        emit_task_snapshot(app, &snapshot);
    }

    async fn finish_cancelled(&self, app: &AppHandle, task_id: &str, target_dir: &Path) {
        let dir_to_clean = target_dir.to_path_buf();
        let _ = tauri::async_runtime::spawn_blocking(move || {
            if dir_to_clean.exists() {
                let _ = remove_dir_all_force_with_retry(&dir_to_clean, 6);
            }
        })
        .await;

        let snapshot = {
            let mut guard = self.tasks.lock().unwrap_or_else(|e| e.into_inner());
            let Some(entry) = guard.get_mut(task_id) else {
                return;
            };
            entry.snapshot.status = GitHubCloneStatus::Cancelled;
            entry.snapshot.speed = None;
            entry.snapshot.error = None;
            entry.snapshot.updated_at = now_unix_millis();
            let snap = entry.snapshot.clone();
            prune_finished_tasks(&mut guard);
            snap
        };
        emit_task_snapshot(app, &snapshot);
    }

    async fn finish_failed(
        &self,
        app: &AppHandle,
        task_id: &str,
        target_dir: &Path,
        error_message: String,
    ) {
        let dir_to_clean = target_dir.to_path_buf();
        let _ = tauri::async_runtime::spawn_blocking(move || {
            if dir_to_clean.exists() {
                let _ = remove_dir_all_force_with_retry(&dir_to_clean, 5);
            }
        })
        .await;
        self.finish_failed_without_delete(app, task_id, error_message);
    }

    fn finish_failed_without_delete(&self, app: &AppHandle, task_id: &str, error_message: String) {
        let snapshot = {
            let mut guard = self.tasks.lock().unwrap_or_else(|e| e.into_inner());
            let Some(entry) = guard.get_mut(task_id) else {
                return;
            };
            entry.snapshot.status = GitHubCloneStatus::Failed;
            entry.snapshot.speed = None;
            entry.snapshot.error = Some(error_message);
            entry.snapshot.updated_at = now_unix_millis();
            let snap = entry.snapshot.clone();
            prune_finished_tasks(&mut guard);
            snap
        };
        emit_task_snapshot(app, &snapshot);
    }
}

fn emit_task_snapshot(app: &AppHandle, snapshot: &GitHubCloneTask) {
    let _ = app.emit(GITHUB_CLONE_PROGRESS_EVENT, snapshot);
}

fn is_active_status(status: GitHubCloneStatus) -> bool {
    matches!(
        status,
        GitHubCloneStatus::Running | GitHubCloneStatus::Cancelling
    )
}

fn now_unix_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

fn normalize_path_key(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    let trimmed = raw.trim_end_matches('/');
    if cfg!(target_os = "windows") {
        trimmed.to_ascii_lowercase()
    } else {
        trimmed.to_string()
    }
}

/// 当终态任务数量超过上限时，仅按启动时间淘汰最旧的终态记录（绝不淘汰运行中任务）
fn prune_finished_tasks(map: &mut HashMap<String, ManagedCloneEntry>) {
    let mut finished: Vec<(String, i64)> = map
        .iter()
        .filter(|(_, e)| !is_active_status(e.snapshot.status))
        .map(|(id, e)| (id.clone(), e.snapshot.started_at))
        .collect();
    if finished.len() <= MAX_FINISHED_TASKS {
        return;
    }
    finished.sort_by_key(|(_, started)| *started);
    let drop_count = finished.len() - MAX_FINISHED_TASKS;
    for (id, _) in finished.into_iter().take(drop_count) {
        map.remove(&id);
    }
}

/// 终止指定 PID 及其全部派生子进程（Windows 下可同时结束 `git-remote-https.exe` / `ssh.exe`）
fn kill_process_tree(pid: u32) {
    if pid == 0 {
        return;
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let _ = std::process::Command::new("taskkill")
            .creation_flags(CREATE_NO_WINDOW)
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = std::process::Command::new("kill")
            .args(["-TERM", &pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

/// 递归清除只读属性并删除目录：Windows 下 Git 的 `.git/objects/pack/*.pack` 常带只读标志，
/// 直接调用 `fs::remove_dir_all` 会报 Access Denied，必须先去掉只读位再删。
pub(crate) fn remove_dir_all_force(path: &Path) -> std::io::Result<()> {
    if !path.exists() {
        return Ok(());
    }
    clear_readonly_recursive(path);
    fs::remove_dir_all(path)
}

fn clear_readonly_recursive(path: &Path) {
    if let Ok(meta) = fs::symlink_metadata(path) {
        let mut perms = meta.permissions();
        if perms.readonly() {
            #[allow(clippy::permissions_set_readonly_false)]
            perms.set_readonly(false);
            let _ = fs::set_permissions(path, perms);
        }
        if meta.is_dir() && !meta.file_type().is_symlink() {
            if let Ok(entries) = fs::read_dir(path) {
                for entry in entries.flatten() {
                    clear_readonly_recursive(&entry.path());
                }
            }
        }
    }
}

/// 带短重试的强制清理：Windows 终止进程树后文件句柄可能延迟数十毫秒释放，短重试可确保目录清理干净
fn remove_dir_all_force_with_retry(path: &Path, max_attempts: usize) -> std::io::Result<()> {
    let attempts = max_attempts.max(1);
    let mut last_err = None;
    for attempt in 0..attempts {
        match remove_dir_all_force(path) {
            Ok(()) => return Ok(()),
            Err(err) => {
                if !path.exists() {
                    return Ok(());
                }
                last_err = Some(err);
                if attempt + 1 < attempts {
                    std::thread::sleep(Duration::from_millis(120 * (attempt as u64 + 1)));
                }
            }
        }
    }
    Err(last_err.unwrap_or_else(|| std::io::Error::other("清理目录失败")))
}

/// 单行 `git clone --progress` 解析出的结构化进度增量
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedProgressUpdate {
    pub phase: GitHubClonePhase,
    pub percent: Option<u8>,
    pub transferred: Option<String>,
    pub speed: Option<String>,
    pub raw_line: String,
}

/// 流式 `git clone --progress` stderr 解析器（按 `\r` / `\n` 切帧并收集错误诊断尾行）
pub(crate) struct GitProgressStreamParser {
    pending: Vec<u8>,
    error_lines: Vec<String>,
}

impl GitProgressStreamParser {
    pub fn new() -> Self {
        Self {
            pending: Vec::with_capacity(256),
            error_lines: Vec::new(),
        }
    }

    pub fn push_bytes(&mut self, chunk: &[u8]) -> Vec<ParsedProgressUpdate> {
        let mut updates = Vec::new();
        for &byte in chunk {
            if byte == b'\r' || byte == b'\n' {
                if !self.pending.is_empty() {
                    let frame = String::from_utf8_lossy(&self.pending).into_owned();
                    self.pending.clear();
                    if let Some(parsed) = self.process_line(&frame) {
                        updates.push(parsed);
                    }
                }
            } else if self.pending.len() < MAX_FRAME_BYTES {
                self.pending.push(byte);
            }
        }
        updates
    }

    pub fn flush(&mut self) -> Option<ParsedProgressUpdate> {
        if self.pending.is_empty() {
            return None;
        }
        let frame = String::from_utf8_lossy(&self.pending).into_owned();
        self.pending.clear();
        self.process_line(&frame)
    }

    fn process_line(&mut self, raw: &str) -> Option<ParsedProgressUpdate> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        if let Some(parsed) = parse_git_progress_line(trimmed) {
            return Some(parsed);
        }
        // 非进度行记入诊断缓冲（上限 12 条），供失败时拼接可读错误信息
        if self.error_lines.len() >= 12 {
            self.error_lines.remove(0);
        }
        self.error_lines.push(trimmed.to_string());
        None
    }

    pub fn build_error_message(&self, exit_code: Option<i32>) -> String {
        if !self.error_lines.is_empty() {
            return self.error_lines.join("\n");
        }
        match exit_code {
            Some(code) => format!("git clone 失败（退出码 {}）", code),
            None => "git clone 异常终止".to_string(),
        }
    }
}

/// 解析单条 `git clone --progress` 标准英文输出（`runner` 已固定 `LANG=C.UTF-8`）
pub(crate) fn parse_git_progress_line(line: &str) -> Option<ParsedProgressUpdate> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }

    // 去掉远端输出统一前缀 `remote:`
    let body = trimmed
        .strip_prefix("remote:")
        .map(str::trim)
        .unwrap_or(trimmed);

    if body.starts_with("Cloning into ") {
        return Some(ParsedProgressUpdate {
            phase: GitHubClonePhase::Preparing,
            percent: None,
            transferred: None,
            speed: None,
            raw_line: body.to_string(),
        });
    }

    if let Some(rest) = body
        .strip_prefix("Enumerating objects:")
        .or_else(|| body.strip_prefix("Counting objects:"))
    {
        return Some(ParsedProgressUpdate {
            phase: GitHubClonePhase::Counting,
            percent: extract_percent(rest),
            transferred: None,
            speed: None,
            raw_line: body.to_string(),
        });
    }

    if let Some(rest) = body.strip_prefix("Compressing objects:") {
        return Some(ParsedProgressUpdate {
            phase: GitHubClonePhase::Compressing,
            percent: extract_percent(rest),
            transferred: None,
            speed: None,
            raw_line: body.to_string(),
        });
    }

    if let Some(rest) = body.strip_prefix("Receiving objects:") {
        let (transferred, speed) = extract_transfer_and_speed(rest);
        return Some(ParsedProgressUpdate {
            phase: GitHubClonePhase::Receiving,
            percent: extract_percent(rest),
            transferred,
            speed,
            raw_line: body.to_string(),
        });
    }

    if let Some(rest) = body.strip_prefix("Resolving deltas:") {
        return Some(ParsedProgressUpdate {
            phase: GitHubClonePhase::Resolving,
            percent: extract_percent(rest),
            transferred: None,
            speed: None,
            raw_line: body.to_string(),
        });
    }

    if let Some(rest) = body
        .strip_prefix("Updating files:")
        .or_else(|| body.strip_prefix("Checking out files:"))
    {
        return Some(ParsedProgressUpdate {
            phase: GitHubClonePhase::Updating,
            percent: extract_percent(rest),
            transferred: None,
            speed: None,
            raw_line: body.to_string(),
        });
    }

    None
}

/// 从形如 `"  64% (9292/14520), 42.30 MiB | 8.15 MiB/s"` 中提取百分比（0..=100）
fn extract_percent(rest: &str) -> Option<u8> {
    let pct_idx = rest.find('%')?;
    let before = rest[..pct_idx].trim_end();
    let digit_start = before
        .rfind(|c: char| !c.is_ascii_digit())
        .map(|i| i + 1)
        .unwrap_or(0);
    let num_str = &before[digit_start..];
    if num_str.is_empty() {
        return None;
    }
    num_str.parse::<u8>().ok().map(|v| v.min(100))
}

/// 从 `Receiving objects` 右半段提取传输体积与速率（如 `("42.30 MiB", "8.15 MiB/s")`）
fn extract_transfer_and_speed(rest: &str) -> (Option<String>, Option<String>) {
    let Some(close_paren) = rest.find(')') else {
        return (None, None);
    };
    let tail = rest[close_paren + 1..].trim();
    let tail = tail.strip_prefix(',').unwrap_or(tail).trim();
    let tail = tail
        .strip_suffix(", done.")
        .or_else(|| tail.strip_suffix("done."))
        .unwrap_or(tail)
        .trim();
    if tail.is_empty() {
        return (None, None);
    }
    if let Some((left, right)) = tail.split_once('|') {
        let transferred = left.trim();
        let speed = right.trim();
        (
            (!transferred.is_empty()).then(|| transferred.to_string()),
            (!speed.is_empty()).then(|| speed.to_string()),
        )
    } else {
        (Some(tail.to_string()), None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_standard_git_clone_progress_stages() {
        let p0 = parse_git_progress_line("Cloning into 'Codewhale'...").unwrap();
        assert_eq!(p0.phase, GitHubClonePhase::Preparing);
        assert_eq!(p0.percent, None);

        let p1 = parse_git_progress_line("remote: Enumerating objects: 14520, done.").unwrap();
        assert_eq!(p1.phase, GitHubClonePhase::Counting);
        assert_eq!(p1.percent, None);

        let p2 = parse_git_progress_line("remote: Counting objects:  45% (6534/14520)").unwrap();
        assert_eq!(p2.phase, GitHubClonePhase::Counting);
        assert_eq!(p2.percent, Some(45));

        let p3 = parse_git_progress_line("remote: Compressing objects: 100% (5000/5000), done.")
            .unwrap();
        assert_eq!(p3.phase, GitHubClonePhase::Compressing);
        assert_eq!(p3.percent, Some(100));

        let p4 =
            parse_git_progress_line("Receiving objects:  64% (9292/14520), 42.30 MiB | 8.15 MiB/s")
                .unwrap();
        assert_eq!(p4.phase, GitHubClonePhase::Receiving);
        assert_eq!(p4.percent, Some(64));
        assert_eq!(p4.transferred.as_deref(), Some("42.30 MiB"));
        assert_eq!(p4.speed.as_deref(), Some("8.15 MiB/s"));

        let p5 = parse_git_progress_line(
            "Receiving objects: 100% (14520/14520), 68.12 MiB | 9.40 MiB/s, done.",
        )
        .unwrap();
        assert_eq!(p5.phase, GitHubClonePhase::Receiving);
        assert_eq!(p5.percent, Some(100));
        assert_eq!(p5.transferred.as_deref(), Some("68.12 MiB"));
        assert_eq!(p5.speed.as_deref(), Some("9.40 MiB/s"));

        let p6 = parse_git_progress_line("Resolving deltas:  83% (7500/9036)").unwrap();
        assert_eq!(p6.phase, GitHubClonePhase::Resolving);
        assert_eq!(p6.percent, Some(83));

        let p7 = parse_git_progress_line("Updating files:  35% (420/1200)").unwrap();
        assert_eq!(p7.phase, GitHubClonePhase::Updating);
        assert_eq!(p7.percent, Some(35));

        let p8 = parse_git_progress_line("Checking out files: 100% (1200/1200), done.").unwrap();
        assert_eq!(p8.phase, GitHubClonePhase::Updating);
        assert_eq!(p8.percent, Some(100));
    }

    #[test]
    fn stream_parser_handles_split_chunks_cr_lf_and_error_lines() {
        let mut parser = GitProgressStreamParser::new();
        let u1 = parser.push_bytes(b"Receiving obj");
        assert!(u1.is_empty());

        let u2 = parser
            .push_bytes(b"ects:  50% (5/10), 1.50 MiB | 3.00 MiB/s\rfatal: repository not found\n");
        assert_eq!(u2.len(), 1);
        assert_eq!(u2[0].phase, GitHubClonePhase::Receiving);
        assert_eq!(u2[0].percent, Some(50));
        assert_eq!(u2[0].transferred.as_deref(), Some("1.50 MiB"));
        assert_eq!(u2[0].speed.as_deref(), Some("3.00 MiB/s"));
        assert_eq!(
            parser.build_error_message(Some(128)),
            "fatal: repository not found"
        );
    }

    #[test]
    fn force_remove_clears_readonly_git_pack_files() {
        let base = std::env::temp_dir().join(format!(
            "jarvis_clone_cleanup_test_{}",
            uuid::Uuid::new_v4()
        ));
        let pack_dir = base.join(".git").join("objects").join("pack");
        fs::create_dir_all(&pack_dir).unwrap();
        let pack_file = pack_dir.join("pack-test.pack");
        fs::write(&pack_file, b"readonly-pack-bytes").unwrap();

        let mut perms = fs::metadata(&pack_file).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&pack_file, perms).unwrap();

        remove_dir_all_force(&base).expect("应能清除只读文件并删除整个半成品目录");
        assert!(!base.exists());
    }
}
