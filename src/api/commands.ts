/**
 * # commands.ts — 前端强类型 Tauri IPC 命令契约层
 *
 * 集中定义 Rust 后端全部 `#[tauri::command]` 的「命令名 -> 入参类型 -> 返回类型」映射表 `CommandMap`，
 * 所有跨端 DTO 直接复用 `src/types`（由 Rust 侧 `ts-rs` 自动生成），并提供 `invokeTyped()` 统一调用入口。
 *
 * ## Key Exports
 * - `CommandMap`: 强类型 IPC 命令契约映射表（与 `src-tauri/src/lib.rs` 100% 对齐）
 * - `CommandName`: 合法命令名联合类型
 * - `UiPreferencesPayload`: 保存 UI 偏好时的兼容载荷类型
 * - `invokeTyped()`: 编译期强校验参数与返回值的 Tauri `invoke` 包装
 *
 * ## Dependencies
 * - Internal: `@/types`
 * - External: `@tauri-apps/api/core`
 *
 * ## Constraints
 * - 底层直调 `@tauri-apps/api/core` 的 `invoke`，确保现有 Vitest `vi.mock("@tauri-apps/api/core")` 透明生效
 * - 无参数命令（`args: undefined`）调用时不传第二个参数，保持与原生 `invoke(cmd)` 行为一致
 */
import { invoke } from "@tauri-apps/api/core";
import type {
  AgentRun,
  AgentRunLoopEvent,
  AgentSandbox,
  AiPrReviewResult,
  AppConfig,
  AppMemorySnapshot,
  BackgroundTask,
  BatchOpResult,
  Branch,
  Checkpoint,
  CheckpointTree,
  Conflict,
  ConflictResolution,
  CustomWindowState,
  DraftMediaItem,
  GitCommitDetail,
  GitCommitMessageDraft,
  GitExecuteReleaseRequest,
  GitExecuteReleaseResult,
  GitReleasePrepSnapshot,
  GitDiffResponse,
  GitHubAuthState,
  GitHubCloneTask,
  GitHubDeviceFlowView,
  GitHubFailedJobLog,
  GitHubJobLog,
  GitHubInlineReviewComment,
  GitHubIssueDetail,
  GitHubIssueDraft,
  GitHubIssueLabel,
  GitHubIssuePage,
  GitHubIssueSummary,
  GitHubPrDetail,
  GitHubPrDraft,
  GitHubPrPage,
  GitHubPrSummary,
  GitHubPublishResult,
  GitHubReleaseNotesDraft,
  GitHubReleaseResult,
  GitHubRepoItem,
  GitHubRepoRef,
  GitHubWorkflowJob,
  GitHubWorkflowRun,
  GitIdentity,
  GitIdentityScope,
  GitLogResponse,
  GitMergeResult,
  GitOpResult,
  GitRefsResponse,
  GitRepoSummary,
  GitStashDetail,
  GitStashItem,
  GitStatusResponse,
  ImageCompressConfig,
  JarvisResult,
  LspPathValidation,
  LspSettings,
  LspStatusResponse,
  McpImportItemResult,
  McpPromptItemView,
  McpPromptRenderResult,
  McpResourceItemView,
  McpResourceReadResult,
  McpServerConfig,
  McpServerSummary,
  McpTestConfigResult,
  McpToolView,
  MemoryReclaimResult,
  MemoryReclaimTarget,
  MergeResult,
  ModelCapabilities,
  ModelRegistryEntry,
  ProviderBalanceSnapshot,
  ProviderPreset,
  PagedSessionMessages,
  Patch,
  PermissionStateView,
  ProjectMeta,
  PromptDetail,
  PromptMeta,
  RecallMessageResult,
  ResolvePermissionResult,
  ResolveUserQuestionResult,
  ResumeAgentRunPlan,
  RollbackPreviewResult,
  RollbackRecallResult,
  SandboxComparison,
  SessionContextSnapshot,
  SessionMessage,
  SessionMeta,
  SessionPermissionSettingsView,
  SessionThinkingSnapshot,
  SessionUsageView,
  ShellResolution,
  ShellSettings,
  SkillDetail,
  SkillMeta,
  Snapshot,
  SnapshotBranch,
  SnapshotSummary,
  SnapshotTreeView,
  SubAgentRun,
  SubAgentTraceEvent,
  SubAgentTraceRunSummary,
  TodoGroup,
  ToolMeta,
  UiPreferences,
  UsageBreakdown,
  UserQuestionAnswerItem,
  UserQuestionRequestEvent,
  Workspace,
} from "../types";

/**
 * 保存 UI 偏好时的请求载荷类型。
 * 后端对历史退役字段（如 `codeFontSize` / `compactMode`）均有 `#[serde(default)]` 兜底，
 * 前端按实际维护的偏好键集提交即可。
 */
export type UiPreferencesPayload = Partial<UiPreferences> & {
  expandExecutionWhileRunning?: boolean;
  reflectionMode?: string;
};

/**
 * 强类型 Tauri 命令契约表（类似 Java Feign Client 的接口声明）。
 * 每条命令精确约束 `args`（入参对象，无参为 `undefined`）和 `result`（返回值类型）。
 */
export interface CommandMap {
  // === 会话生命周期与元数据 ===
  get_active_session_id: { args: undefined; result: string | null };
  clear_active_session_id: { args: undefined; result: void };
  list_sessions: { args: undefined; result: SessionMeta[] };
  list_deleted_sessions: { args: undefined; result: SessionMeta[] };
  count_deleted_sessions: { args: undefined; result: number };
  create_session: { args: { projectId: string | null }; result: SessionMeta };
  switch_session: { args: { id: string }; result: SessionMeta };
  get_session_meta: { args: { id: string }; result: SessionMeta };
  delete_session: { args: { id: string }; result: void };
  rename_session: { args: { id: string; title: string }; result: SessionMeta };
  set_session_pinned: { args: { id: string; pinned: boolean }; result: SessionMeta };
  load_draft_media: { args: { draftKey: string }; result: DraftMediaItem[] };
  save_draft_media_item: { args: { draftKey: string; item: DraftMediaItem }; result: void };
  delete_draft_media_item: { args: { draftKey: string; itemId: string }; result: void };
  clear_draft_media: { args: { draftKey: string }; result: void };
  restore_session: { args: { id: string }; result: void };
  purge_session: { args: { id: string }; result: void };
  restore_sessions: { args: { ids: string[] }; result: BatchOpResult };
  purge_sessions: { args: { ids: string[] }; result: BatchOpResult };
  update_session_profile: { args: { id: string; profileId: string }; result: void };

  // === 会话模式、深度思考、上下文与用量 ===
  get_session_work_mode: { args: { sessionId: string }; result: string };
  set_session_work_mode: { args: { sessionId: string; mode: string }; result: void };
  get_session_thinking: { args: { id: string }; result: SessionThinkingSnapshot };
  get_pending_thinking_enabled: { args: undefined; result: SessionThinkingSnapshot };
  set_session_thinking_enabled: {
    args: { id: string; enabled: boolean };
    result: SessionThinkingSnapshot;
  };
  get_session_context_window: {
    args: { sessionId: string };
    result: number | null;
  };
  set_session_context_window: {
    args: { sessionId: string; maxContextTokens: number | null };
    result: number | null;
  };
  get_session_thinking_effort: {
    args: { sessionId: string };
    result: string | null;
  };
  set_session_thinking_effort: {
    args: { sessionId: string; thinkingEffort: string | null };
    result: string | null;
  };
  get_session_context_snapshot: {
    args: { sessionId: string };
    result: SessionContextSnapshot | null;
  };
  get_session_usage: { args: { sessionId: string }; result: SessionUsageView };
  get_session_usage_breakdown: { args: { sessionId: string }; result: UsageBreakdown };
  compact_conversation: { args: { sessionId: string }; result: string };
  is_session_compacting: { args: { sessionId: string }; result: boolean };

  // === 对话主流程、历史分页与撤回 ===
  ask_jarvis: {
    args: {
      sessionId: string;
      msg: string;
      thinkingOverride: boolean | null;
      imageBase64List: string[] | null;
      agentDisplayMode: string;
      reflectionMode: string;
      displayMsg: string | null;
    };
    result: JarvisResult;
  };
  resume_jarvis: { args: { sessionId: string; reason: string }; result: JarvisResult };
  cancel_jarvis: { args: { sessionId: string }; result: void };
  recall_last_message: { args: { sessionId: string }; result: RecallMessageResult };
  recall_message: {
    args: {
      sessionId: string;
      messageId: string | null;
      userMessageIndex?: number | null;
      pruneMetadataCutoff?: number | null;
      keepEmptySession?: boolean | null;
    };
    result: RecallMessageResult;
  };
  get_session_messages: { args: { sessionId: string }; result: SessionMessage[] };
  get_session_messages_paged: {
    args: { sessionId: string; beforeSeq: number | null; limit: number };
    result: PagedSessionMessages;
  };
  recover_interrupted_session_messages: { args: { sessionId: string }; result: boolean };

  // === Agent 运行态、计划、待办、后台任务与子代理 ===
  list_agent_runs: { args: { sessionId: string | null }; result: AgentRun[] };
  list_agent_run_events: {
    args: { sessionId: string | null; runId: string | null };
    result: AgentRunLoopEvent[];
  };
  prepare_resume_agent_run: { args: { runId: string }; result: ResumeAgentRunPlan };
  get_session_todos: { args: { sessionId: string }; result: TodoGroup[] };
  dismiss_todo_group: { args: { sessionId: string; groupId: string }; result: TodoGroup[] };
  get_subagent_runs: { args: { sessionId?: string | null }; result: SubAgentRun[] };
  list_subagents: { args: { sessionId: string | null }; result: SubAgentRun[] };
  list_subagent_trace_runs: { args: { sessionId: string }; result: SubAgentTraceRunSummary[] };
  list_subagent_trace_events: { args: { runId: string }; result: SubAgentTraceEvent[] };
  cancel_subagent_run: { args: { runId: string }; result: SubAgentRun };
  get_background_tasks: { args: { sessionId?: string | null }; result: BackgroundTask[] };
  dismiss_background_task: { args: { taskId: string }; result: boolean };
  kill_background_task: { args: { taskId: string }; result: boolean };
  clear_session_background_tasks: { args: { sessionId: string }; result: number };

  // === 项目管理 ===
  list_projects: { args: undefined; result: ProjectMeta[] };
  open_project: { args: { path: string }; result: ProjectMeta };
  rename_project: { args: { id: string; name: string }; result: ProjectMeta };
  archive_project: { args: { id: string }; result: number };
  get_workspace_dir: { args: { sessionId: string }; result: string | null };

  // === 权限控制与用户咨询 ===
  get_permission_state: { args: { sessionId: string }; result: PermissionStateView };
  get_session_permission_settings: {
    args: { sessionId: string };
    result: SessionPermissionSettingsView;
  };
  resolve_permission: {
    args: {
      id: string;
      sessionId: string | null;
      decision: string;
      content: string | null;
    };
    result: ResolvePermissionResult;
  };
  set_session_approval_mode: { args: { sessionId: string; mode: string }; result: void };
  set_agent_read_only: { args: { sessionId: string; enabled: boolean }; result: void };
  clear_session_allowances: { args: { sessionId: string }; result: void };
  revoke_session_allowance: {
    args: { sessionId: string; kind: string; scope: string };
    result: void;
  };
  resolve_user_question: {
    args: {
      requestId: string;
      sessionId: string;
      decision: string;
      answers?: UserQuestionAnswerItem[] | null;
    };
    result: ResolveUserQuestionResult;
  };
  get_pending_user_questions: {
    args: { sessionId: string };
    result: UserQuestionRequestEvent[];
  };

  // === 应用配置、模型能力、Shell、窗口状态与 UI 偏好 ===
  get_config: { args: undefined; result: AppConfig };
  save_config_cmd: { args: { newConfig: AppConfig }; result: void };
  get_image_compress_config: { args: undefined; result: ImageCompressConfig };
  get_profile_balance: {
    args: { profileId: string; forceRefresh?: boolean | null };
    result: ProviderBalanceSnapshot;
  };
  query_draft_balance: {
    args: { baseUrl: string; apiKey: string; forceRefresh?: boolean | null };
    result: ProviderBalanceSnapshot;
  };
  get_model_capabilities: { args: { modelId: string }; result: ModelCapabilities | null };
  list_model_registry: { args: undefined; result: ModelRegistryEntry[] };
  list_provider_presets: { args: undefined; result: ProviderPreset[] };
  get_shell_settings: { args: undefined; result: ShellResolution };
  save_shell_settings: { args: { settings: ShellSettings }; result: ShellResolution };
  get_custom_window_state: { args: { label: string }; result: CustomWindowState | null };
  list_custom_window_states: { args: undefined; result: Record<string, CustomWindowState> };
  clear_custom_window_states: { args: undefined; result: void };
  save_custom_window_state: {
    args: { label: string; state: CustomWindowState };
    result: void;
  };
  get_ui_preferences: { args: undefined; result: UiPreferences };
  save_ui_preferences: { args: { preferences: UiPreferencesPayload }; result: void };

  // === 提示词、技能与工具开关 ===
  list_prompts: { args: { lang?: string | null }; result: PromptMeta[] };
  get_prompt_detail: { args: { path: string; lang?: string | null }; result: PromptDetail };
  save_prompt: { args: { path: string; content: string; lang?: string | null }; result: void };
  reset_prompt: { args: { path: string; lang?: string | null }; result: void };
  get_assembled_system_prompt: {
    args: {
      target: string;
      audience: string;
      workMode?: string | null;
      workspace?: string | null;
      lang?: string | null;
    };
    result: string;
  };
  get_skill_activations: { args: undefined; result: Record<string, boolean> };
  set_skill_active: { args: { skillName: string; active: boolean }; result: void };
  list_skills: { args: undefined; result: SkillMeta[] };
  get_skill_detail: { args: { name: string }; result: SkillDetail | null };
  list_tools: { args: undefined; result: ToolMeta[] };
  set_tool_active: { args: { toolName: string; enabled: boolean }; result: void };

  // === 检查点与回滚 ===
  list_checkpoints: {
    args: { sessionId: string; branchName?: string | null };
    result: Checkpoint[];
  };
  get_checkpoint_tree: { args: { sessionId: string }; result: CheckpointTree };
  rollback_to_checkpoint: {
    args: {
      sessionId: string;
      checkpointId: string;
      rollbackFiles?: boolean | null;
    };
    result: string[];
  };
  preview_rollback_to_checkpoint_with_recall: {
    args: {
      sessionId: string;
      checkpointId: string;
      messageId?: string | null;
      userMessageIndex?: number | null;
    };
    result: RollbackPreviewResult;
  };
  rollback_to_checkpoint_with_recall: {
    args: {
      sessionId: string;
      checkpointId: string;
      rollbackFiles?: boolean | null;
      messageId?: string | null;
      userMessageIndex?: number | null;
      keepEmptySession?: boolean | null;
    };
    result: RollbackRecallResult;
  };
  create_branch: {
    args: {
      sessionId: string;
      branchName: string;
      fromCheckpointId?: string | null;
      agentId?: string | null;
      description?: string | null;
    };
    result: Branch;
  };
  switch_branch: { args: { sessionId: string; branchName: string }; result: Branch };
  list_branches: { args: { sessionId: string }; result: Branch[] };
  delete_branch: { args: { sessionId: string; branchName: string }; result: void };
  get_active_branch: { args: { sessionId: string }; result: Branch };
  commit_checkpoint: {
    args: {
      sessionId: string;
      triggerMessage: string;
      agentId?: string | null;
      workspaceId?: string | null;
    };
    result: Checkpoint;
  };
  clear_pending_operations: { args: { sessionId: string }; result: void };

  // === 快照引擎、多 Agent 沙箱与分支合并 ===
  snapshot_create: {
    args: {
      sessionId: string;
      patches: Patch[];
      message?: string | null;
      agentId?: string | null;
      workspaceId?: string | null;
    };
    result: Snapshot;
  };
  snapshot_get_tree_view: { args: { sessionId: string }; result: SnapshotTreeView };
  snapshot_get_summaries: {
    args: { sessionId: string; snapshotIds: string[] };
    result: SnapshotSummary[];
  };
  snapshot_get_detail: {
    args: { sessionId: string; snapshotId: string };
    result: Snapshot | null;
  };
  snapshot_create_branch: {
    args: {
      sessionId: string;
      branchName: string;
      fromSnapshotId?: string | null;
      agentId?: string | null;
      description?: string | null;
    };
    result: void;
  };
  snapshot_switch_branch: { args: { sessionId: string; branchName: string }; result: void };
  snapshot_delete_branch: {
    args: { sessionId: string; branchName: string; targetDir?: string | null };
    result: void;
  };
  snapshot_rollback: {
    args: { sessionId: string; snapshotId: string; targetDir: string };
    result: Workspace;
  };
  snapshot_checkout: {
    args: { sessionId: string; snapshotId: string; targetDir: string };
    result: Workspace;
  };
  snapshot_list: {
    args: { sessionId: string; branchName?: string | null };
    result: Snapshot[];
  };
  snapshot_list_branches: { args: { sessionId: string }; result: SnapshotBranch[] };
  snapshot_get_current: { args: { sessionId: string }; result: [string, string] };
  sandbox_create: {
    args: {
      sessionId: string;
      agentId: string;
      baseSnapshotId: string;
      description?: string | null;
    };
    result: AgentSandbox;
  };
  sandbox_get: {
    args: { sessionId: string; sandboxId: string };
    result: AgentSandbox | null;
  };
  sandbox_list: { args: { sessionId: string }; result: AgentSandbox[] };
  sandbox_complete: { args: { sessionId: string; sandboxId: string }; result: void };
  sandbox_abandon: { args: { sessionId: string; sandboxId: string }; result: void };
  sandbox_publish: { args: { sessionId: string; sandboxId: string }; result: string };
  sandbox_compare: { args: { sessionId: string }; result: SandboxComparison[] };
  merge_preview: {
    args: { sessionId: string; sourceBranch: string; targetBranch: string };
    result: MergeResult;
  };
  merge_execute: {
    args: {
      sessionId: string;
      sourceBranch: string;
      targetBranch: string;
      resolutions: Record<string, ConflictResolution>;
      message?: string | null;
    };
    result: Snapshot;
  };
  merge_get_conflicts: {
    args: { sessionId: string; sourceBranch: string; targetBranch: string };
    result: Conflict[];
  };

  // === MCP 扩展服务 ===
  mcp_list_servers: { args: undefined; result: McpServerSummary[] };
  mcp_save_server: {
    args: { name: string; config: McpServerConfig };
    result: McpServerSummary;
  };
  mcp_delete_server: { args: { name: string }; result: void };
  mcp_import_json: { args: { rawJson: string }; result: McpImportItemResult[] };
  mcp_set_server_enabled: { args: { name: string; enabled: boolean }; result: void };
  mcp_set_server_trusted: { args: { name: string; trusted: boolean }; result: void };
  mcp_restart_server: { args: { name: string }; result: McpServerSummary };
  mcp_stop_server: { args: { name: string }; result: void };
  mcp_test_config: { args: { config: McpServerConfig }; result: McpTestConfigResult };
  mcp_list_tools: { args: { serverName?: string | null }; result: McpToolView[] };
  mcp_set_tool_enabled: {
    args: { serverName: string; toolName: string; enabled: boolean };
    result: void;
  };
  mcp_list_resources: {
    args: { serverName?: string | null };
    result: McpResourceItemView[];
  };
  mcp_read_resource: {
    args: { serverName: string; uri: string };
    result: McpResourceReadResult;
  };
  mcp_list_prompts: {
    args: { serverName?: string | null };
    result: McpPromptItemView[];
  };
  mcp_get_prompt: {
    args: {
      serverName: string;
      promptName: string;
      arguments?: Record<string, string> | null;
    };
    result: McpPromptRenderResult;
  };
  mcp_get_server_logs: { args: { name: string }; result: string[] };

  // === LSP 语言服务 ===
  get_lsp_status: { args: undefined; result: LspStatusResponse };
  save_lsp_settings: { args: { settings: LspSettings }; result: LspStatusResponse };
  install_lsp_server: { args: { language: string }; result: LspStatusResponse };
  uninstall_lsp_server: { args: { language: string }; result: LspStatusResponse };
  restart_lsp_servers: { args: undefined; result: LspStatusResponse };
  start_lsp_server: {
    args: { language: string; workspaceRoot: string };
    result: LspStatusResponse;
  };
  stop_lsp_server: {
    args: { language: string; workspaceRoot?: string | null };
    result: LspStatusResponse;
  };
  validate_lsp_path: {
    args: { language: string; field: "customPath" | "javaHome"; path: string };
    result: LspPathValidation;
  };

  // === Git 可视化管理 ===
  git_init_repo: { args: { workingDir: string }; result: GitOpResult };
  git_repo_summary: { args: { workingDir: string }; result: GitRepoSummary };
  git_get_identity: { args: { workingDir: string }; result: GitIdentity };
  git_set_identity: {
    args: { workingDir: string; name: string; email: string; scope: GitIdentityScope };
    result: GitIdentity;
  };
  git_status: {
    args: {
      workingDir: string;
      limit?: number | null;
      offset?: number | null;
      search?: string | null;
    };
    result: GitStatusResponse;
  };
  git_working_diff: {
    args: { workingDir: string; path: string; staged: boolean; untracked: boolean };
    result: GitDiffResponse;
  };
  git_refs: {
    args: { workingDir: string; remoteLimit?: number | null; tagLimit?: number | null };
    result: GitRefsResponse;
  };
  git_log: {
    args: {
      workingDir: string;
      branch?: string | null;
      search?: string | null;
      limit?: number | null;
      skip?: number | null;
    };
    result: GitLogResponse;
  };
  git_commit_detail: {
    args: { workingDir: string; hash: string; fileLimit?: number | null };
    result: GitCommitDetail;
  };
  git_commit_file_diff: {
    args: { workingDir: string; hash: string; path: string };
    result: GitDiffResponse;
  };
  git_stage_files: { args: { workingDir: string; paths: string[] }; result: GitOpResult };
  git_unstage_files: { args: { workingDir: string; paths: string[] }; result: GitOpResult };
  git_stage_all: { args: { workingDir: string }; result: GitOpResult };
  git_unstage_all: { args: { workingDir: string }; result: GitOpResult };
  git_discard_file: {
    args: { workingDir: string; path: string; untracked: boolean };
    result: GitOpResult;
  };
  git_commit: { args: { workingDir: string; message: string }; result: GitOpResult };
  git_generate_commit_message: {
    args: { workingDir: string };
    result: GitCommitMessageDraft;
  };
  git_checkout_branch: {
    args: { workingDir: string; branch: string; isRemote: boolean };
    result: GitOpResult;
  };
  git_create_branch: {
    args: {
      workingDir: string;
      name: string;
      startPoint?: string | null;
      checkout: boolean;
    };
    result: GitOpResult;
  };
  git_rename_initial_branch: {
    args: { workingDir: string; name: string };
    result: GitOpResult;
  };
  git_rename_branch: {
    args: { workingDir: string; oldName: string; newName: string };
    result: GitOpResult;
  };
  git_delete_branch: {
    args: { workingDir: string; name: string; force: boolean; deleteRemote: boolean };
    result: GitOpResult;
  };
  git_merge_branch: {
    args: { workingDir: string; sourceBranch: string; noFf: boolean };
    result: GitMergeResult;
  };
  git_abort_merge: { args: { workingDir: string }; result: GitOpResult };
  git_stash_list: { args: { workingDir: string }; result: GitStashItem[] };
  git_stash_detail: { args: { workingDir: string; index: number }; result: GitStashDetail };
  git_stash_file_diff: {
    args: { workingDir: string; index: number; path: string };
    result: GitDiffResponse;
  };
  git_stash_push: {
    args: { workingDir: string; message?: string | null; includeUntracked: boolean };
    result: GitOpResult;
  };
  git_stash_apply: {
    args: { workingDir: string; index: number; dropAfter: boolean };
    result: GitOpResult;
  };
  git_stash_drop: { args: { workingDir: string; index: number }; result: GitOpResult };
  git_create_tag: {
    args: {
      workingDir: string;
      name: string;
      target?: string | null;
      message?: string | null;
    };
    result: GitOpResult;
  };
  git_push_tag: { args: { workingDir: string; name: string }; result: GitOpResult };
  git_delete_tag: { args: { workingDir: string; name: string }; result: GitOpResult };
  git_push: { args: { workingDir: string }; result: GitOpResult };
  git_pull: { args: { workingDir: string }; result: GitOpResult };
  git_fetch: { args: { workingDir: string }; result: GitOpResult };
  git_inspect_release_prep: {
    args: { workingDir: string };
    result: GitReleasePrepSnapshot;
  };
  git_execute_release: {
    args: { workingDir: string; request: GitExecuteReleaseRequest };
    result: GitExecuteReleaseResult;
  };

  // === GitHub 账号认证、仓库发布与克隆 ===
  github_get_auth_state: { args: undefined; result: GitHubAuthState };
  github_set_client_id: { args: { clientId: string | null }; result: GitHubAuthState };
  github_start_device_login: { args: undefined; result: GitHubDeviceFlowView };
  github_cancel_device_login: { args: undefined; result: GitHubAuthState };
  github_refresh_profile: { args: undefined; result: GitHubAuthState };
  github_logout: { args: undefined; result: GitHubAuthState };
  github_publish_repo: {
    args: {
      workingDir: string;
      name: string;
      description?: string | null;
      isPrivate: boolean;
    };
    result: GitHubPublishResult;
  };
  github_list_repos: {
    args: { query?: string | null; page?: number | null; perPage?: number | null };
    result: GitHubRepoItem[];
  };
  github_start_clone: {
    args: {
      cloneUrl: string;
      parentDir: string;
      folderName?: string | null;
      shallow?: boolean | null;
    };
    result: GitHubCloneTask;
  };
  github_cancel_clone: {
    args: { taskId: string };
    result: GitHubCloneTask;
  };
  github_list_clone_tasks: {
    args: undefined;
    result: GitHubCloneTask[];
  };
  github_dismiss_clone_task: {
    args: { taskId: string };
    result: boolean;
  };
  github_clear_finished_clone_tasks: {
    args: undefined;
    result: number;
  };
  github_open_url: { args: { url: string }; result: void };
  github_parse_repo_from_dir: {
    args: { workingDir: string };
    result: GitHubRepoRef | null;
  };
  github_generate_pr_draft: {
    args: { workingDir: string; baseBranch: string };
    result: GitHubPrDraft;
  };
  github_create_pr: {
    args: {
      workingDir: string;
      title: string;
      body: string;
      headBranch: string;
      baseBranch: string;
      draft: boolean;
    };
    result: GitHubPrSummary;
  };
  github_list_prs: {
    args: {
      scope: string;
      repoFullName: string;
      page?: number | null;
      perPage?: number | null;
    };
    result: GitHubPrPage;
  };
  github_get_pr_detail: {
    args: { owner: string; repo: string; number: number };
    result: GitHubPrDetail;
  };
  github_ai_review_pr: {
    args: { owner: string; repo: string; number: number; focusPrompt?: string | null };
    result: AiPrReviewResult;
  };
  github_submit_pr_review: {
    args: {
      owner: string;
      repo: string;
      number: number;
      event: string;
      body: string;
      inlineComments: GitHubInlineReviewComment[];
    };
    result: void;
  };
  github_list_issues: {
    args: {
      owner: string;
      repo: string;
      state?: string | null;
      assignee?: string | null;
      page?: number | null;
      perPage?: number | null;
    };
    result: GitHubIssuePage;
  };
  github_get_issue_detail: {
    args: { owner: string; repo: string; number: number };
    result: GitHubIssueDetail;
  };
  github_list_repo_labels: {
    args: { owner: string; repo: string };
    result: GitHubIssueLabel[];
  };
  github_generate_issue_draft: {
    args: {
      workingDir?: string | null;
      rawIdea: string;
      kind: string;
      availableLabels?: string[] | null;
    };
    result: GitHubIssueDraft;
  };
  github_create_issue: {
    args: {
      owner: string;
      repo: string;
      title: string;
      body: string;
      labels: string[];
      assignToSelf: boolean;
    };
    result: GitHubIssueSummary;
  };
  github_list_workflow_runs: {
    args: { owner: string; repo: string; branch?: string | null; perPage?: number | null };
    result: GitHubWorkflowRun[];
  };
  github_list_workflow_jobs: {
    args: { owner: string; repo: string; runId: number };
    result: GitHubWorkflowJob[];
  };
  github_cancel_workflow_run: {
    args: { owner: string; repo: string; runId: number; force?: boolean | null };
    result: void;
  };
  github_get_failed_job_logs: {
    args: { owner: string; repo: string; runId: number };
    result: GitHubFailedJobLog;
  };
  github_get_job_logs: {
    args: { owner: string; repo: string; jobId: number };
    result: GitHubJobLog;
  };
  github_generate_release_notes: {
    args: { workingDir: string; targetTag: string; previousTag?: string | null };
    result: GitHubReleaseNotesDraft;
  };
  github_create_release: {
    args: {
      owner: string;
      repo: string;
      tagName: string;
      title: string;
      body: string;
      draft: boolean;
      prerelease: boolean;
    };
    result: GitHubReleaseResult;
  };
  // === 应用内存占用监控与空闲资源释放 ===
  get_app_memory_metrics: { args: undefined; result: AppMemorySnapshot };
  reclaim_idle_memory: {
    args: { target: MemoryReclaimTarget };
    result: MemoryReclaimResult;
  };
}

export type CommandName = keyof CommandMap;

type VoidArgCommands = {
  [K in CommandName]: CommandMap[K]["args"] extends undefined ? K : never;
}[CommandName];

type RequiredArgCommands = Exclude<CommandName, VoidArgCommands>;

/**
 * 强类型 IPC 调用入口：根据命令名自动校验入参结构并推导返回值类型。
 */
export function invokeTyped<K extends VoidArgCommands>(
  cmd: K,
): Promise<CommandMap[K]["result"]>;
export function invokeTyped<K extends RequiredArgCommands>(
  cmd: K,
  args: CommandMap[K]["args"],
): Promise<CommandMap[K]["result"]>;
export function invokeTyped<K extends CommandName>(
  cmd: K,
  args?: CommandMap[K]["args"],
): Promise<CommandMap[K]["result"]> {
  if (args === undefined) {
    return invoke<CommandMap[K]["result"]>(cmd);
  }
  return invoke<CommandMap[K]["result"]>(cmd, args as Record<string, unknown>);
}
