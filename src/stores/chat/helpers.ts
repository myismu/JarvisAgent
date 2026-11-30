/**
 * # helpers.ts — 对话主流程无状态辅助函数与会话前导准备
 *
 * 承载错误文本提取与 API 错误体分类、执行准入拒绝判定、终态文本与思考块归并、
 * 后端 run 净耗时换算，以及发送前的会话创建与待提交偏好落盘。
 *
 * ## Key Exports
 * - `SendToJarvisOutcome`: 发送失败需要保留草稿时的返回契约
 * - `extractErrorMessage()` / `tryParseApiErrorBody()` / `isExecutionAdmissionError()`: 错误归一化与准入判定
 * - `buildFinalResponseParts()` / `agentMessageId()` / `resolveRunDurationMs()`: 轮次收尾组装辅助
 * - `refreshContextSnapshot()` / `flushPendingSessionPrefs()` / `ensureActiveSessionForSend()`: 会话准备与快照刷新
 *
 * ## Dependencies
 * - Internal: `@/api`, `@/stores/session`, `@/stores/agent`, `@/utils/commandError`, `@/utils/agentTurnRender`
 */
import {
  createSession,
  getConfig,
  getSessionContextSnapshot,
  setAgentReadOnly,
  setSessionApprovalMode,
  setSessionContextWindow,
  setSessionThinkingEffort,
  setSessionThinkingEnabled,
  setSessionWorkMode,
  updateSessionProfile,
} from "../../api";
import { useSessionStore } from "../session";
import { useAgentStore } from "../agent";
import { isCommandError } from "../../utils/commandError";
import { stripPseudoToolCalls } from "../../utils/agentTurnRender";

export interface SendToJarvisOutcome {
  /** 只有后端尚未接收本轮时才返回；调用方应恢复输入，不把它当成已保存消息撤回。 */
  retryDraft?: { sessionId: string | null; text: string };
}

/** 尝试将上游 LLM 返回的 JSON 错误体解析为用户可读中文提示 */
export function tryParseApiErrorBody(body: string): string | null {
  try {
    const parsed = JSON.parse(body) as unknown;
    if (!parsed || typeof parsed !== "object") return null;
    const root = parsed as Record<string, unknown>;
    const errorObj = (
      typeof root.error === "object" && root.error !== null ? root.error : root
    ) as Record<string, unknown>;
    const message = typeof errorObj.message === "string" ? errorObj.message : "";
    const type = typeof errorObj.type === "string" ? errorObj.type : "";
    const code =
      typeof errorObj.code === "string" || typeof errorObj.code === "number"
        ? String(errorObj.code)
        : "";

    if (type === "insufficient_balance" || /balance|quota|计费|余额|欠费/i.test(message)) {
      return `账户余额不足，请前往 API 平台充值后重试。${code ? ` (HTTP ${code})` : ""}`;
    }
    if (/rate.?limit|频率|限流|too many requests/i.test(message)) {
      return `API 请求频率过高，请稍后重试。${code ? ` (HTTP ${code})` : ""}`;
    }
    if (/auth|unauthorized|key|token|权限|鉴权/i.test(message)) {
      return `API Key 无效或已过期，请在设置中检查密钥配置。${code ? ` (HTTP ${code})` : ""}`;
    }
    if (message) return message;
    return null;
  } catch {
    return null;
  }
}

/** 从 Tauri 序列化的 Rust 结构化错误（CommandError / AgentError）中提取人类可读消息 */
export function extractErrorMessage(err: unknown): string {
  if (typeof err === "string") {
    const parsed = tryParseApiErrorBody(err);
    if (parsed) return parsed;
    return err;
  }
  if (isCommandError(err)) {
    const parsed = tryParseApiErrorBody(err.message);
    return parsed || err.message;
  }
  if (err instanceof Error) return err.message;
  if (typeof err !== "object" || err === null) return String(err);
  const obj = err as Record<string, unknown>;
  const keys = Object.keys(obj);
  for (const key of keys) {
    const val = obj[key];
    if (key === "ExecutionBusy" || key === "ExecutionStopping") {
      return typeof val === "string" ? val : JSON.stringify(val);
    }
    if (typeof val === "string") {
      const parsed = tryParseApiErrorBody(val);
      return parsed || `${key}: ${val}`;
    }
    if (typeof val === "object" && val !== null) {
      const inner = val as Record<string, unknown>;
      if (typeof inner.body === "string" && inner.body.length > 0) {
        const parsed = tryParseApiErrorBody(inner.body);
        return parsed || inner.body;
      }
      if (typeof inner.last_error === "string") return inner.last_error;
      const nested = extractErrorMessage(val);
      if (nested && nested !== "[object Object]") return nested;
    }
    return `${key}: ${JSON.stringify(val)}`;
  }
  return JSON.stringify(err);
}

/** 判断本次发送是否在后端登记执行前被会话占用闸门拒绝。 */
export function isExecutionAdmissionError(err: unknown): boolean {
  if (typeof err !== "object" || err === null) return false;
  const obj = err as Record<string, unknown>;
  if ("ExecutionBusy" in obj || "ExecutionStopping" in obj) return true;
  return Object.values(obj).some(isExecutionAdmissionError);
}

/** 将本轮流式缓冲区与兜底正文合并为终态快照所需的正文与工具/思考日志文本 */
export function buildFinalResponseParts(
  view: { contentBuffer: string; tempBuffer: string; toolBuffer: string; thinkingBuffer: string },
  fallbackContent?: string,
) {
  const streamedContent = stripPseudoToolCalls(`${view.contentBuffer}${view.tempBuffer}`);
  const fallback = stripPseudoToolCalls(fallbackContent || "");
  const finalContent = streamedContent.trim() ? streamedContent : fallback;
  const liveThinking = view.thinkingBuffer.trim();
  let finalToolBuffer = view.toolBuffer;

  if (liveThinking && liveThinking !== finalContent.trim()) {
    finalToolBuffer = finalToolBuffer ? `${liveThinking}\n\n${finalToolBuffer}` : liveThinking;
  }

  return { finalContent, finalToolBuffer };
}

/**
 * 本轮 agent 消息的稳定 id。
 *
 * 必须与 ChatArea 给 live 轮次用的 vnode key 一致（`view.liveTurnId`）：
 * 收尾时正式消息沿用同一个 id，Vue 才会原地 patch 复用组件实例而不闪烁重挂载。
 */
export function agentMessageId(view: { liveTurnId: string | null }): string {
  return view.liveTurnId ?? `agent_${Date.now()}`;
}

/** agent 完成后拉取最新上下文快照，使监控面板显示完整的最后一轮回复 */
export async function refreshContextSnapshot(sessionId: string): Promise<void> {
  try {
    const snapshot = await getSessionContextSnapshot(sessionId);
    if (snapshot) {
      useAgentStore().upsertContextSnapshot(snapshot);
    }
  } catch {
    /* 快照拉取不影响主流程 */
  }
}

/**
 * 取本轮刚结束那次 run 的净时长（毫秒，已扣除等待用户审批的 `waitMs`）。
 *
 * 回查后端落库的 `agentRuns` 而非前端本地计时器，确保收尾值与刷新后的历史快照完全一致。
 */
export function resolveRunDurationMs(sessionId: string, messageId?: string | null): number | null {
  if (!messageId) return null;
  const runs = Object.values(useAgentStore().agentRuns).filter(
    (run) => run.sessionId === sessionId && run.messageId === messageId && run.finishedAt,
  );
  if (!runs.length) return null;
  // 续跑会基于同一条用户消息另起一个 run：最新开始的才是本轮的真实收尾
  const run = runs.reduce((latest, item) =>
    item.startedAt > latest.startedAt ? item : latest,
  );
  const waitMs = Math.max(0, run.waitMs ?? 0);
  const elapsed = (run.finishedAt ?? run.startedAt) - run.startedAt;
  return Math.max(0, elapsed - waitMs);
}

/**
 * 把无会话态期间用户在界面拨过的模式/权限档位/深度思考/只读选择（pending）转交给目标会话。
 *
 * 应用失败只记日志，不阻断消息发送。
 */
export async function flushPendingSessionPrefs(sessionId: string): Promise<void> {
  const session = useSessionStore();
  if (session.pendingWorkMode) {
    try {
      await setSessionWorkMode(sessionId, session.pendingWorkMode);
    } catch (e) {
      console.error("Failed to apply pending work mode:", e);
    }
    session.pendingWorkMode = null;
  }
  if (session.pendingApprovalMode) {
    try {
      await setSessionApprovalMode(sessionId, session.pendingApprovalMode);
    } catch (e) {
      console.error("Failed to apply pending approval mode:", e);
    }
    session.pendingApprovalMode = null;
  }
  if (session.pendingThinkingEnabled !== null) {
    try {
      await setSessionThinkingEnabled(sessionId, session.pendingThinkingEnabled);
    } catch (e) {
      console.error("Failed to apply pending thinking mode:", e);
    }
    session.pendingThinkingEnabled = null;
  }
  if (session.pendingReadOnly !== null) {
    try {
      await setAgentReadOnly(sessionId, session.pendingReadOnly);
    } catch (e) {
      console.error("Failed to apply pending read-only flag:", e);
    }
    session.pendingReadOnly = null;
  }
  if (session.pendingContextWindow !== null) {
    try {
      await setSessionContextWindow(sessionId, session.pendingContextWindow);
    } catch (e) {
      console.error("Failed to apply pending context window:", e);
    }
    session.pendingContextWindow = null;
  }
  if (session.pendingThinkingEffort !== null) {
    try {
      await setSessionThinkingEffort(sessionId, session.pendingThinkingEffort);
    } catch (e) {
      console.error("Failed to apply pending thinking effort:", e);
    }
    session.pendingThinkingEffort = null;
  }
}

/** 确保发送消息前存在活跃会话：已有会话则刷入 pending 偏好，无会话则创建并绑定默认模型预设 */
export async function ensureActiveSessionForSend(): Promise<string> {
  const session = useSessionStore();
  if (session.activeSessionId) {
    await flushPendingSessionPrefs(session.activeSessionId);
    return session.activeSessionId;
  }

  const meta = await createSession(session.pendingProjectId);
  await flushPendingSessionPrefs(meta.id);

  session.activeSessionId = meta.id;
  session.workingDirectory = meta.workingDirectory || null;
  session.pendingProjectId = null;
  session.resetSessionView(meta.id);
  session.setSessionUsageTotals(meta.id, {
    input: meta.totalInputTokens || 0,
    output: meta.totalOutputTokens || 0,
    cacheHit: meta.totalCacheHitTokens || 0,
    cacheMiss: meta.totalCacheMissTokens || 0,
  });

  // 记录新建会话使用的模型预设，后续切回来时自动恢复
  const config = await getConfig();
  if (config.activeProfileId) {
    await updateSessionProfile(meta.id, config.activeProfileId);
  }
  return meta.id;
}
