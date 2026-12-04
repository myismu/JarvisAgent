/**
 * # session.ts — 会话、项目、后台任务与对话主链路领域 API
 *
 * 将会话生命周期、项目 CRUD、历史分页、用量查询、思考/工作模式、后台任务及 Agent 运行态查询
 * 等 IPC 收口为语义化的强类型函数，避免组件与 Store 各自散落裸 `invoke` 与手写泛型。
 *
 * ## Key Exports
 * - 会话与项目 API：`listSessions` / `createSession` / `switchSession` / `getSessionMeta` / `renameSession` / `deleteSession` / `restoreSessions` / `purgeSessions` / `listProjects` / `openProject` / `getWorkspaceDir` 等
 * - 对话与历史 API：`askJarvis` / `resumeJarvis` / `cancelJarvis` / `recallMessage` / `recallLastMessage` / `getSessionMessagesPaged` / `compactConversation` / `getSessionThinking` 等
 * - 运行态与后台任务 API：`listAgentRuns` / `listSubagents` / `getBackgroundTasks` / `dismissBackgroundTask` / `killBackgroundTask` / `clearSessionBackgroundTasks` 等
 *
 * ## Dependencies
 * - Internal: `./commands`
 */
import { invokeTyped } from "./commands";
import type { CommandMap } from "./commands";
import type { DraftMediaItem } from "../types";

// === 会话生命周期与归档 ===
export const getActiveSessionId = () => invokeTyped("get_active_session_id");
export const clearActiveSessionId = () => invokeTyped("clear_active_session_id");
export const listSessions = () => invokeTyped("list_sessions");
export const listDeletedSessions = () => invokeTyped("list_deleted_sessions");
export const countDeletedSessions = () => invokeTyped("count_deleted_sessions");
export const createSession = (projectId: string | null) =>
  invokeTyped("create_session", { projectId });
export const switchSession = (id: string) => invokeTyped("switch_session", { id });
export const getSessionMeta = (id: string) => invokeTyped("get_session_meta", { id });
export const deleteSession = (id: string) => invokeTyped("delete_session", { id });
export const renameSession = (id: string, title: string) =>
  invokeTyped("rename_session", { id, title });
export const setSessionPinned = (id: string, pinned: boolean) =>
  invokeTyped("set_session_pinned", { id, pinned });
export const loadDraftMedia = (draftKey: string) =>
  invokeTyped("load_draft_media", { draftKey });
export const saveDraftMediaItem = (draftKey: string, item: DraftMediaItem) =>
  invokeTyped("save_draft_media_item", { draftKey, item });
export const deleteDraftMediaItem = (draftKey: string, itemId: string) =>
  invokeTyped("delete_draft_media_item", { draftKey, itemId });
export const clearDraftMedia = (draftKey: string) =>
  invokeTyped("clear_draft_media", { draftKey });
export const restoreSession = (id: string) => invokeTyped("restore_session", { id });
export const purgeSession = (id: string) => invokeTyped("purge_session", { id });
export const restoreSessions = (ids: string[]) => invokeTyped("restore_sessions", { ids });
export const purgeSessions = (ids: string[]) => invokeTyped("purge_sessions", { ids });
export const updateSessionProfile = (id: string, profileId: string) =>
  invokeTyped("update_session_profile", { id, profileId });

// === 工作模式、深度思考、上下文与压缩 ===
export const getSessionWorkMode = (sessionId: string) =>
  invokeTyped("get_session_work_mode", { sessionId });
export const setSessionWorkMode = (sessionId: string, mode: string) =>
  invokeTyped("set_session_work_mode", { sessionId, mode });
export const getSessionThinking = (id: string) => invokeTyped("get_session_thinking", { id });
export const getPendingThinkingEnabled = () => invokeTyped("get_pending_thinking_enabled");
export const setSessionThinkingEnabled = (id: string, enabled: boolean) =>
  invokeTyped("set_session_thinking_enabled", { id, enabled });
export const getSessionContextWindow = (sessionId: string) =>
  invokeTyped("get_session_context_window", { sessionId });
export const setSessionContextWindow = (sessionId: string, maxContextTokens: number | null) =>
  invokeTyped("set_session_context_window", { sessionId, maxContextTokens });
export const getSessionThinkingEffort = (sessionId: string) =>
  invokeTyped("get_session_thinking_effort", { sessionId });
export const setSessionThinkingEffort = (sessionId: string, thinkingEffort: string | null) =>
  invokeTyped("set_session_thinking_effort", { sessionId, thinkingEffort });
export const getSessionContextSnapshot = (sessionId: string) =>
  invokeTyped("get_session_context_snapshot", { sessionId });
export const getSessionUsage = (sessionId: string) =>
  invokeTyped("get_session_usage", { sessionId });
export const getSessionUsageBreakdown = (sessionId: string) =>
  invokeTyped("get_session_usage_breakdown", { sessionId });
export const compactConversation = (sessionId: string) =>
  invokeTyped("compact_conversation", { sessionId });
export const isSessionCompacting = (sessionId: string) =>
  invokeTyped("is_session_compacting", { sessionId });

// === 对话主链路、历史消息与撤回 ===
export const getSessionMessages = (sessionId: string) =>
  invokeTyped("get_session_messages", { sessionId });
export const getSessionMessagesPaged = (
  sessionId: string,
  beforeSeq: number | null,
  limit = 5,
) => invokeTyped("get_session_messages_paged", { sessionId, beforeSeq, limit });
export const recoverInterruptedSessionMessages = (sessionId: string) =>
  invokeTyped("recover_interrupted_session_messages", { sessionId });
export const askJarvis = (args: CommandMap["ask_jarvis"]["args"]) =>
  invokeTyped("ask_jarvis", args);
export const resumeJarvis = (sessionId: string, reason: string) =>
  invokeTyped("resume_jarvis", { sessionId, reason });
export const cancelJarvis = (sessionId: string) => invokeTyped("cancel_jarvis", { sessionId });
export const recallLastMessage = (sessionId: string) =>
  invokeTyped("recall_last_message", { sessionId });
export const recallMessage = (args: CommandMap["recall_message"]["args"]) =>
  invokeTyped("recall_message", args);

// === Agent 运行态、子代理、待办与后台任务 ===
export const listAgentRuns = (sessionId: string | null) =>
  invokeTyped("list_agent_runs", { sessionId });
export const listAgentRunEvents = (sessionId: string | null, runId: string | null = null) =>
  invokeTyped("list_agent_run_events", { sessionId, runId });
export const prepareResumeAgentRun = (runId: string) =>
  invokeTyped("prepare_resume_agent_run", { runId });
export const getSessionTodos = (sessionId: string) =>
  invokeTyped("get_session_todos", { sessionId });
export const dismissTodoGroup = (sessionId: string, groupId: string) =>
  invokeTyped("dismiss_todo_group", { sessionId, groupId });
export const getSubagentRuns = (sessionId?: string | null) =>
  invokeTyped("get_subagent_runs", { sessionId });
export const listSubagents = (sessionId: string | null) =>
  invokeTyped("list_subagents", { sessionId });
export const listSubagentTraceRuns = (sessionId: string) =>
  invokeTyped("list_subagent_trace_runs", { sessionId });
export const listSubagentTraceEvents = (runId: string) =>
  invokeTyped("list_subagent_trace_events", { runId });
export const cancelSubagentRun = (runId: string) =>
  invokeTyped("cancel_subagent_run", { runId });
export const getBackgroundTasks = (sessionId?: string | null) =>
  invokeTyped("get_background_tasks", { sessionId });
export const dismissBackgroundTask = (taskId: string) =>
  invokeTyped("dismiss_background_task", { taskId });
export const killBackgroundTask = (taskId: string) =>
  invokeTyped("kill_background_task", { taskId });
export const clearSessionBackgroundTasks = (sessionId: string) =>
  invokeTyped("clear_session_background_tasks", { sessionId });

// === 项目管理与工作区 ===
export const listProjects = () => invokeTyped("list_projects");
export const openProject = (path: string) => invokeTyped("open_project", { path });
export const renameProject = (id: string, name: string) =>
  invokeTyped("rename_project", { id, name });
export const archiveProject = (id: string) => invokeTyped("archive_project", { id });
export const getWorkspaceDir = (sessionId: string) =>
  invokeTyped("get_workspace_dir", { sessionId });
