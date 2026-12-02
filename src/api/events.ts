/**
 * # events.ts — 前端强类型 Tauri 事件契约层
 *
 * 集中声明 Rust 后端推送事件与前端跨窗口业务事件的「事件名 -> 载荷类型」映射表 `EventMap`，
 * 并提供强类型监听封装 `listenTyped()` 与强类型广播封装 `emitTyped()`，消灭散落各处的裸 `listen<any>`。
 *
 * ## Key Exports
 * - `EventMap`: 事件名 -> 强类型载荷映射表（与 Rust 侧事件源和跨窗口通信 100% 对齐）
 * - `AgentEventName`: 合法业务事件名联合类型
 * - `listenTyped()`: 强类型 Tauri `listen` 封装（按事件名自动推导 handler 载荷类型）
 * - `emitTyped()`: 强类型 Tauri `emit` 封装（用于前端跨窗口事件广播）
 *
 * ## Dependencies
 * - Internal: `@/types`
 * - External: `@tauri-apps/api/event`
 */
import { emit, listen } from "@tauri-apps/api/event";
import type { Event, UnlistenFn } from "@tauri-apps/api/event";
import type {
  AgentReadOnlyChangedEvent,
  AgentRun,
  AgentStep,
  AgentStepEvent,
  AgentWorkModeChangedEvent,
  ApprovalModeChangedEvent,
  BackgroundFailedEvent,
  BackgroundTaskNotification,
  BgCompactingChangedEvent,
  ChatContentEvent,
  ChatStreamEvent,
  ChatThinkingEvent,
  ChatToolDebugEvent,
  ChatToolStartEvent,
  ChatTurnEndEvent,
  ChatTurnStartEvent,
  CheckpointCreatedEvent,
  GitHubAuthChangedEvent,
  GitHubCloneTask,
  LspInstallProgressEvent,
  McpServerStatusEvent,
  MemoryUpdatedEvent,
  PermissionRequest,
  PermissionResolvedPayload,
  PlanDocument,
  PlanProposal,
  PlanProposalStreamEvent,
  SessionAllowancesChangedEvent,
  SessionContextSnapshot,
  SessionMessagesChangedEvent,
  SessionThinkingModeChangedEvent,
  SessionThinkingSnapshot,
  SessionUsageUpdatedPayload,
  SnapshotCreatedEvent,
  SubAgentRun,
  SubagentTraceUpdatedEvent,
  TodoUpdatePayload,
  UserQuestionRequestEvent,
  UserQuestionResolvedEvent,
} from "../types";

/** 兼容流式事件上可能附带的历史轮次别名与子代理标记 */
interface StreamLoopCompat {
  loop?: number;
  loop_count?: number;
  isSubAgent?: boolean;
}

/** `active-session-changed` 事件载荷（会话删除/归档切走时触发） */
export interface ActiveSessionChangedEvent {
  deletedSessionId?: string | null;
  activeSessionId?: string | null;
}

/** `session-branch-changed` 事件载荷（会话切换或创建分支后触发，用于同步主对话流与快照树） */
export interface SessionBranchChangedEvent {
  sessionId: string;
  branchName: string;
  previousBranch?: string | null;
}

/**
 * `agent-step` 事件载荷：覆盖 Rust 侧 `AgentStepEvent` 判别联合与前端扩展过程步骤。
 * 使用联合类型后，在 `streamEvents.ts` 中按 `step.type` 判断可自动收窄各分支字段类型。
 */
export type AgentStepEventPayload =
  | (AgentStepEvent & { isSubAgent?: boolean })
  | (Omit<AgentStep, "timestamp"> & { sessionId?: string; isSubAgent?: boolean });

/** `session-compacted` 跨窗口事件载荷（上下文压缩完成后通知主窗口刷新） */
export interface SessionCompactedEvent {
  sessionId: string;
}

/** `open-subagent-chat` 跨窗口事件载荷（监控窗口点击子代理时通知主窗口定位对话） */
export interface OpenSubAgentChatEvent {
  runId: string;
  sessionId: string;
}

/** `monitor-session-changed` 跨窗口事件载荷（主窗口切换会话时同步监控窗口） */
export interface MonitorSessionChangedEvent {
  sessionId: string | null;
}

/** `monitor-theme-changed` 跨窗口事件载荷（主窗口切换明暗主题时同步监控窗口） */
export interface MonitorThemeChangedEvent {
  isDark: boolean;
}

/** `monitor-locale-changed` 跨窗口事件载荷（主窗口切换语言时同步监控窗口） */
export interface MonitorLocaleChangedEvent {
  locale: string;
}

/**
 * 全局跨端与跨窗口事件契约映射表（类似 Java 中集中注册的 EventClass 路由表）。
 * 键为 `app.emit("event-name", ...)` 或前端跨窗口 `emit("event-name", ...)` 的事件名，值为对应载荷类型。
 */
export interface EventMap {
  // === 对话流式事件域 ===
  "chat-turn-start": ChatTurnStartEvent & StreamLoopCompat;
  "chat-content": ChatContentEvent & StreamLoopCompat;
  "chat-thinking": ChatThinkingEvent & StreamLoopCompat;
  "chat-tool-start": ChatToolStartEvent & StreamLoopCompat;
  "chat-tool-debug": ChatToolDebugEvent & StreamLoopCompat;
  "chat-stream": ChatStreamEvent & StreamLoopCompat;
  "chat-turn-end": ChatTurnEndEvent;
  "agent-step": AgentStepEventPayload;

  // === 权限与方案审批事件域 ===
  "permission-request": PermissionRequest;
  "permission-resolved": PermissionResolvedPayload;
  "user-question-request": UserQuestionRequestEvent;
  "user-question-resolved": UserQuestionResolvedEvent;
  "plan-proposal-stream": Omit<PlanProposalStreamEvent, "sessionId"> & { sessionId?: string };
  "plan-proposal": PlanProposal;
  "plan-document-updated": PlanDocument;
  "approval-mode-changed": ApprovalModeChangedEvent;
  "agent-read-only-changed": AgentReadOnlyChangedEvent;
  "agent-work-mode-changed": AgentWorkModeChangedEvent;
  "session-allowances-changed": SessionAllowancesChangedEvent;

  // === 运行态、指标与会话生命周期事件域 ===
  "todo-update": TodoUpdatePayload;
  "memory-updated": Omit<MemoryUpdatedEvent, "sessionId"> & { sessionId?: string };
  "background-failed": Omit<BackgroundFailedEvent, "sessionId" | "port" | "taskType"> & {
    sessionId?: string | null;
    port?: number | null;
    taskType?: string | null;
  };
  "bg-task-done": BackgroundTaskNotification;
  "agent-run-updated": AgentRun;
  "context-snapshot-updated": SessionContextSnapshot;
  "session-usage-updated": SessionUsageUpdatedPayload;
  "subagent-updated": SubAgentRun;
  "subagent-trace-updated": Omit<SubagentTraceUpdatedEvent, "loopIndex"> & { loopIndex?: number };
  "checkpoint-created": Omit<CheckpointCreatedEvent, "message"> & {
    message?: string;
    hasOperations?: boolean;
  };
  "session-messages-changed": SessionMessagesChangedEvent;
  "session-branch-changed": SessionBranchChangedEvent;
  "active-session-changed": ActiveSessionChangedEvent;
  /**
   * 后端两处发送点：`set_session_thinking_enabled` 发完整 `SessionThinkingSnapshot`，
   * `pipeline` 初始化时发精简 `SessionThinkingModeChangedEvent`（不含裁决明细字段）。
   */
  "session-thinking-mode-changed": SessionThinkingModeChangedEvent &
    Partial<Omit<SessionThinkingSnapshot, "sessionId" | "thinkingEnabled">>;
  "bg-compacting-changed": BgCompactingChangedEvent;
  "snapshot-created": SnapshotCreatedEvent;

  // === 扩展服务与语言服务事件域 ===
  "mcp-server-status": McpServerStatusEvent;
  "lsp-install-progress": LspInstallProgressEvent;
  "github-auth-changed": GitHubAuthChangedEvent;
  "github-clone-progress": GitHubCloneTask;

  // === 无载荷后端通知事件 ===
  "session-updated": void;
  "session-renamed": void;
  "config-updated": void;
  "ui-preferences-changed": void;

  // === 前端跨窗口协同事件域 ===
  "session-compacted": SessionCompactedEvent;
  "open-subagent-chat": OpenSubAgentChatEvent;
  "monitor-window-closed": void;
  "monitor-session-changed": MonitorSessionChangedEvent;
  "monitor-theme-changed": MonitorThemeChangedEvent;
  "monitor-locale-changed": MonitorLocaleChangedEvent;
}

export type AgentEventName = keyof EventMap;

type VoidPayloadEvents = {
  [K in AgentEventName]: EventMap[K] extends void ? K : never;
}[AgentEventName];

type PayloadEvents = Exclude<AgentEventName, VoidPayloadEvents>;

/**
 * 强类型 Tauri 事件监听封装。
 * 传入事件名后，TypeScript 会自动推导 `handler` 的 `event.payload` 类型，禁止手写 `<any>`。
 */
export function listenTyped<K extends AgentEventName>(
  event: K,
  handler: (event: Event<EventMap[K]>) => void | Promise<void>,
): Promise<UnlistenFn> {
  return listen<EventMap[K]>(event, handler);
}

/**
 * 强类型 Tauri 事件广播封装（用于前端跨窗口通信，无载荷事件省略第二个参数）。
 */
export function emitTyped<K extends VoidPayloadEvents>(event: K): Promise<void>;
export function emitTyped<K extends PayloadEvents>(
  event: K,
  payload: EventMap[K],
): Promise<void>;
export function emitTyped<K extends AgentEventName>(
  event: K,
  payload?: EventMap[K],
): Promise<void> {
  if (payload === undefined) {
    return emit(event);
  }
  return emit(event, payload);
}
