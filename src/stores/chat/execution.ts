/**
 * # execution.ts — 对话发送、并发代次防串台、取消、撤回与中断续跑执行引擎
 *
 * 承载 `sendToJarvis` 完整生命周期（会话前导、中断恢复、占位追加、IPC 调用与各终态收口）、
 * `cancelJarvis` 精准会话停止、`recallAndEdit` 原地撤回编辑，以及 `cancelSubAgentRun` / `resumeAgentRun`。
 *
 * ## Key Exports
 * - `createChatExecutionActions()`: 构建对话执行主流程 actions
 *
 * ## Dependencies
 * - Internal: `@/api`, `@/stores/session`, `@/stores/agent`, `@/stores/permission`, `@/composables/usePreferences`, `@/utils/agentTurnState`, `@/utils/agentTurnRender`, `./helpers`, `./renderThrottle`, `./hydration`
 */
import {
  askJarvis,
  cancelJarvis as cancelJarvisApi,
  cancelSubagentRun as cancelSubagentRunApi,
  prepareResumeAgentRun,
  recallMessage,
  recoverInterruptedSessionMessages,
  resumeJarvis,
} from "../../api";
import { useSessionStore, type SessionViewState } from "../session";
import { useAgentStore } from "../agent";
import { usePermissionStore } from "../permission";
import { usePreferences } from "../../composables/usePreferences";
import { buildAgentTurnSnapshot } from "../../utils/agentTurnState";
import { stripPseudoToolCalls } from "../../utils/agentTurnRender";
import type { JarvisResult, RecallMessageResult } from "../../types";
import {
  agentMessageId,
  buildFinalResponseParts,
  ensureActiveSessionForSend,
  extractErrorMessage,
  isExecutionAdmissionError,
  refreshContextSnapshot,
  resolveRunDurationMs,
  type SendToJarvisOutcome,
} from "./helpers";
import type { RenderThrottleController } from "./renderThrottle";
import type { SessionHydrationController } from "./hydration";

export interface ChatExecutionDeps {
  renderThrottle: RenderThrottleController;
  hydration: SessionHydrationController;
}

/** 回填本轮用户消息的后端 messageId 与文件检查点撤回模式，使撤回菜单立即生效 */
function backfillUserMessageFromResult(
  requestView: SessionViewState,
  pendingUserMessageId: string | null,
  res: JarvisResult,
) {
  if (!pendingUserMessageId) return;
  const msgs = requestView.messages;
  for (let i = msgs.length - 1; i >= 0; i--) {
    if (msgs[i].id === pendingUserMessageId) {
      if (res.user_message_id) msgs[i].messageId = res.user_message_id;
      if (res.checkpoint_has_patches === true) {
        msgs[i].rollbackMode = "both";
        msgs[i].rollbackCheckpointId = res.checkpoint_id ?? "";
      }
      break;
    }
  }
}

/** 创建对话执行主流程动作集合（内部 sendGeneration 代次表按 Store 实例隔离） */
export function createChatExecutionActions(deps: ChatExecutionDeps) {
  const { renderThrottle, hydration } = deps;
  /** 按会话维护发送代次，拦截晚到的旧请求回执污染新一轮状态 */
  const sendGeneration: Record<string, number> = {};

  /** 停止指定会话的执行；缺省只针对当前活跃会话，绝不漂移到其他并行会话 */
  async function cancelJarvis(preferSessionId?: string): Promise<boolean> {
    const session = useSessionStore();
    const perm = usePermissionStore();
    const targetSid = preferSessionId ?? session.activeSessionId ?? undefined;
    if (!targetSid) return false;
    const view = session.sessionViews[targetSid];
    if (!view || (view.status !== "RUNNING" && !view.stopping)) return false;

    view.cancelHandled = false;
    view.stopping = true;
    perm.clearPermissions(targetSid);
    try {
      await cancelJarvisApi(targetSid);
      return true;
    } catch (err) {
      // 命令失败（IPC 异常等）时撤回「停止中」，否则按钮会永远禁用
      view.stopping = false;
      console.error("取消执行失败:", err);
      return false;
    }
  }

  /** 收口 CANCELLED 终态：若流式事件侧未提前处理，则补齐本地取消快照并复位运行态 */
  function finalizeCancelledTurn(params: {
    sessionIdAtStart: string;
    requestView: SessionViewState;
    res: JarvisResult;
    msg: string;
    resumeOnly: boolean;
    myGeneration: number;
    sessionSwitched: boolean;
  }) {
    const session = useSessionStore();
    const {
      sessionIdAtStart,
      requestView,
      res,
      msg,
      resumeOnly,
      myGeneration,
      sessionSwitched,
    } = params;

    if (!requestView.cancelHandled) {
      const cancellationFallback =
        res.content && res.content !== "用户已取消执行。" ? res.content : "";
      const cleanedFallback = stripPseudoToolCalls(cancellationFallback);
      const { finalContent, finalToolBuffer } = buildFinalResponseParts(
        requestView,
        cleanedFallback,
      );
      const hasPartialContent = finalContent || finalToolBuffer;
      if (hasPartialContent || cleanedFallback.trim()) {
        const canceledSnapshot = buildAgentTurnSnapshot(
          requestView.currentTurn,
          finalContent || cleanedFallback,
          finalToolBuffer,
          "CANCELLED",
          // 与后端中断收尾统一使用 notice.userCancel，确保不同刷新时机文案一致
          "notice.userCancel",
        );
        session.appendSessionMessage(sessionIdAtStart, {
          role: "agent",
          id: agentMessageId(requestView),
          snapshot: canceledSnapshot,
        });
      }
      requestView.latestCheckpoint = null;
      session.clearSessionBuffers(sessionIdAtStart);
      renderThrottle.resetRenderState(sessionIdAtStart);
      requestView.lastUserMessage = resumeOnly ? "" : msg;
      requestView.showRecallEdit = !resumeOnly;
      session.markSessionReady(sessionIdAtStart);
    }

    if (myGeneration === sendGeneration[sessionIdAtStart]) {
      requestView.runStartTime = null;
      requestView.streamActive = false;
      requestView.status = "IDLE";
      requestView.activeRunId = null;
      requestView.stopping = false;
      requestView.cancelHandled = false;
    }
    if (!sessionSwitched && myGeneration === sendGeneration[sessionIdAtStart]) {
      renderThrottle.triggerRender();
      renderThrottle.invokeScrollToBottom();
    }
  }

  /** 收口 CLARIFICATION_NEEDED 终态 */
  function finalizeClarificationTurn(params: {
    sessionIdAtStart: string;
    requestView: SessionViewState;
    res: JarvisResult;
    myGeneration: number;
    sessionSwitched: boolean;
  }) {
    const session = useSessionStore();
    const { sessionIdAtStart, requestView, res, myGeneration, sessionSwitched } = params;
    const clarificationSnapshot = buildAgentTurnSnapshot(
      requestView.currentTurn,
      stripPseudoToolCalls(res.content || ""),
      "",
      res.status,
    );
    requestView.latestCheckpoint = null;
    session.clearSessionBuffers(sessionIdAtStart);
    session.appendSessionMessage(sessionIdAtStart, {
      role: "agent",
      id: agentMessageId(requestView),
      snapshot: clarificationSnapshot,
    });
    renderThrottle.resetRenderState(sessionIdAtStart);
    if (myGeneration === sendGeneration[sessionIdAtStart]) {
      requestView.streamActive = false;
      requestView.status = "IDLE";
      requestView.activeRunId = null;
    }
    if (!sessionSwitched && myGeneration === sendGeneration[sessionIdAtStart]) {
      renderThrottle.triggerRender();
      renderThrottle.invokeScrollToBottom();
    }
  }

  /** 收口正常完成 / 阶段性中断终态：拍取终态快照、清缓冲、回写会话总用量并刷新上下文快照 */
  function finalizeCompletedTurn(params: {
    sessionIdAtStart: string;
    requestView: SessionViewState;
    res: JarvisResult;
    myGeneration: number;
    sessionSwitched: boolean;
  }) {
    const session = useSessionStore();
    const { sessionIdAtStart, requestView, res, myGeneration, sessionSwitched } = params;

    const { finalContent, finalToolBuffer: streamedToolBuffer } = buildFinalResponseParts(
      requestView,
      res.content,
    );
    const interruptedNoticeKey = res.notice_i18n_key ?? undefined;
    const interruptedNoticeDetail = res.notice_detail ?? undefined;
    // break_loop 时后端通过 tool_execution_summary（snake_case）传递工具结果摘要
    const finalToolBuffer = streamedToolBuffer || res.tool_execution_summary || "";
    const sessionInputTokens = res.session_input_tokens ?? 0;
    const sessionOutputTokens = res.session_output_tokens ?? 0;
    const sessionCacheHitTokens = res.session_cache_hit_tokens ?? 0;
    const sessionCacheMissTokens = res.session_cache_miss_tokens ?? 0;

    // 必须在 buildAgentTurnSnapshot 之前从后端 agentRuns 结算净时长
    const turnDurationMs = resolveRunDurationMs(sessionIdAtStart, res.user_message_id);
    const snapshot = buildAgentTurnSnapshot(
      requestView.currentTurn,
      finalContent,
      finalToolBuffer,
      res.status,
      interruptedNoticeKey,
      interruptedNoticeDetail,
      turnDurationMs,
    );
    session.clearSessionBuffers(sessionIdAtStart);

    if (myGeneration === sendGeneration[sessionIdAtStart]) {
      requestView.status = "IDLE";
      requestView.activeRunId = null;
      requestView.resumableRunId = null;
      requestView.streamActive = false;
      requestView.runStartTime = null;
      requestView.latestCheckpoint = null;
      requestView.stopping = false;
    }
    session.appendSessionMessage(sessionIdAtStart, {
      role: "agent",
      id: agentMessageId(requestView),
      snapshot,
    });
    renderThrottle.resetRenderState(sessionIdAtStart);

    if (!sessionSwitched && myGeneration === sendGeneration[sessionIdAtStart]) {
      renderThrottle.triggerRender();
      renderThrottle.invokeScrollToBottom();
    }

    const sessionAfterSave = useSessionStore();
    if (sessionIdAtStart === sessionAfterSave.activeSessionId) {
      sessionAfterSave.setSessionUsageTotals(sessionIdAtStart, {
        input: sessionInputTokens,
        output: sessionOutputTokens,
        cacheHit: sessionCacheHitTokens,
        cacheMiss: sessionCacheMissTokens,
      });
    }
    void refreshContextSnapshot(sessionIdAtStart);
  }

  /**
   * 发送用户消息（或续跑指令）到后端 Agent 流水线。
   *
   * @param thinkingOverride 单轮思考覆盖（正常路径传 null/undefined，由后端按会话档位裁决）
   */
  async function sendToJarvis(
    msg: string,
    thinkingOverride?: boolean | null,
    imageBase64List?: string[],
    resumeOnly = false,
    skipRunningCheck = false,
    uiDisplayMsg?: string,
  ): Promise<SendToJarvisOutcome | undefined> {
    const session = useSessionStore();

    if (!msg && (!imageBase64List || imageBase64List.length === 0)) return;

    if (!skipRunningCheck) {
      const currentView = session.getSessionView(session.activeSessionId);
      if (currentView.status === "RUNNING" || currentView.stopping) {
        const stopped = await cancelJarvis(session.activeSessionId ?? undefined);
        if (!stopped) {
          return { retryDraft: { sessionId: session.activeSessionId, text: msg } };
        }
      }
    }

    let sessionIdAtStart: string;
    try {
      sessionIdAtStart = await ensureActiveSessionForSend();
    } catch (err) {
      console.error("[chat] 创建会话失败:", err);
      const errMsg = extractErrorMessage(err) || "创建会话失败";
      const view = session.getSessionView(null);
      session.appendSessionMessage(null, {
        role: "agent",
        id: agentMessageId(view),
        snapshot: buildAgentTurnSnapshot(
          view.currentTurn,
          "",
          "",
          "ERROR",
          "notice.executionError",
          errMsg,
        ),
      });
      view.status = "ERROR";
      renderThrottle.triggerRender();
      renderThrottle.invokeScrollToBottom();
      return { retryDraft: { sessionId: session.activeSessionId, text: msg } };
    }

    sendGeneration[sessionIdAtStart] = (sendGeneration[sessionIdAtStart] || 0) + 1;
    const myGeneration = sendGeneration[sessionIdAtStart];
    const requestView = session.getSessionView(sessionIdAtStart);
    const pendingUserMessageId = resumeOnly ? null : `pending_${crypto.randomUUID()}`;
    requestView.liveTurnId = `live_${crypto.randomUUID()}`;

    try {
      const recovered = await recoverInterruptedSessionMessages(sessionIdAtStart);
      if (recovered) {
        await hydration.reloadSessionView(sessionIdAtStart, "interrupt-recovery");
        session.clearSessionBuffers(sessionIdAtStart);
        renderThrottle.resetRenderState(sessionIdAtStart);
      }
    } catch (err) {
      console.warn("恢复中断消息失败:", err);
    }

    requestView.latestCheckpoint = null;
    requestView.showRecallEdit = false;
    requestView.currentTurnStepsStart = requestView.agentSteps.length;
    session.markSessionReady(sessionIdAtStart);
    requestView.status = "RUNNING";
    requestView.activeRunId = null;
    requestView.resumableRunId = null;
    requestView.runStartTime = Date.now();
    requestView.streamActive = false;
    requestView.cancelHandled = false;
    requestView.stopping = false;
    session.clearSessionBuffers(sessionIdAtStart);
    renderThrottle.resetRenderState(sessionIdAtStart);

    if (!resumeOnly && pendingUserMessageId) {
      session.appendSessionMessage(sessionIdAtStart, {
        role: "user",
        id: pendingUserMessageId,
        text: (uiDisplayMsg ?? msg) || "",
        images: imageBase64List && imageBase64List.length > 0 ? [...imageBase64List] : null,
      });
    }

    requestView.lastUserMessage = resumeOnly ? "" : msg;
    if (sessionIdAtStart === session.activeSessionId) {
      renderThrottle.triggerRender();
      renderThrottle.invokeScrollToBottom(true);
    }

    try {
      const res = resumeOnly
        ? await resumeJarvis(sessionIdAtStart, msg)
        : await askJarvis({
            sessionId: sessionIdAtStart,
            msg,
            thinkingOverride: thinkingOverride ?? null,
            imageBase64List: imageBase64List ?? null,
            agentDisplayMode: usePreferences().agentAudience.value,
            reflectionMode: usePreferences().reflectionMode ?? "smart",
            displayMsg: uiDisplayMsg ?? null,
          });

      // 旧 IPC 回执不得覆盖更新一轮的用户消息或状态
      if (myGeneration !== sendGeneration[sessionIdAtStart]) return;

      if (!resumeOnly) {
        backfillUserMessageFromResult(requestView, pendingUserMessageId, res);
      }

      const sessionSwitched = sessionIdAtStart !== session.activeSessionId;
      if (!sessionSwitched) {
        session.setSessionUsageTotals(sessionIdAtStart, {
          input: res.session_input_tokens || 0,
          output: res.session_output_tokens || 0,
          cacheHit: res.session_cache_hit_tokens || 0,
          cacheMiss: res.session_cache_miss_tokens || 0,
        });
      }
      requestView.lastUserMessage = resumeOnly ? "" : msg;

      if (res.status === "CANCELLED") {
        finalizeCancelledTurn({
          sessionIdAtStart,
          requestView,
          res,
          msg,
          resumeOnly,
          myGeneration,
          sessionSwitched,
        });
        return;
      }

      if (res.status === "CLARIFICATION_NEEDED") {
        finalizeClarificationTurn({
          sessionIdAtStart,
          requestView,
          res,
          myGeneration,
          sessionSwitched,
        });
        return;
      }

      finalizeCompletedTurn({
        sessionIdAtStart,
        requestView,
        res,
        myGeneration,
        sessionSwitched,
      });
    } catch (err) {
      console.error("[chat] ask_jarvis 失败，原始错误:", err);
      const errMsg = extractErrorMessage(err) || "未知错误";
      console.error("[chat] 格式化后:", errMsg);
      const admissionRejected = isExecutionAdmissionError(err);

      // 占用闸门在后端落库前拒绝请求，只移除本次前端占位消息
      if (admissionRejected && pendingUserMessageId) {
        const pendingIndex = requestView.messages.findIndex(
          (message) => message.id === pendingUserMessageId,
        );
        if (pendingIndex >= 0) requestView.messages.splice(pendingIndex, 1);
      }

      if (myGeneration !== sendGeneration[sessionIdAtStart]) return;

      // 先折叠 live 缓冲区拍快照，再清空，确保已有执行过程与部分正文不丢失
      const { finalContent, finalToolBuffer } = buildFinalResponseParts(requestView);
      const snapshot = buildAgentTurnSnapshot(
        requestView.currentTurn,
        finalContent,
        finalToolBuffer,
        "ERROR",
        "notice.executionError",
        errMsg,
      );

      session.clearSessionBuffers(sessionIdAtStart);
      renderThrottle.resetRenderState(sessionIdAtStart);
      session.appendSessionMessage(sessionIdAtStart, {
        role: "agent",
        id: agentMessageId(requestView),
        snapshot,
      });

      if (myGeneration === sendGeneration[sessionIdAtStart]) {
        requestView.showRecallEdit = false;
        requestView.status = "ERROR";
        requestView.activeRunId = null;
        requestView.streamActive = false;
        requestView.runStartTime = null;
        requestView.stopping = false;
      }
      if (sessionIdAtStart === session.activeSessionId) {
        renderThrottle.triggerRender();
        renderThrottle.invokeScrollToBottom();
      }
      if (admissionRejected && !resumeOnly) {
        return { retryDraft: { sessionId: sessionIdAtStart, text: msg } };
      }
    }
  }

  /** 报错/取消后的快捷「撤回并编辑」：定位最新已落库用户消息，原地保留会话并退回原文与附带图片 */
  async function recallAndEdit(): Promise<RecallMessageResult | null> {
    const session = useSessionStore();
    const sessionId = session.activeSessionId;
    if (!sessionId) return null;
    const view = session.getSessionView(sessionId);
    const target = [...view.messages]
      .reverse()
      .find((message) => message.role === "user" && message.messageId);
    if (!target) {
      console.error("撤回失败：当前消息尚未保存，无法定位准确的撤回目标");
      return null;
    }

    try {
      const recalled = await recallMessage({
        sessionId,
        messageId: target.messageId ?? null,
        pruneMetadataCutoff: null,
        // 报错后点“撤回并编辑”原地保留会话，避免首条项目消息撤回后丢失项目绑定与配置
        keepEmptySession: true,
      });
      const targetIndex = view.messages.findIndex((message) => message.id === target.id);
      if (targetIndex >= 0) view.messages.splice(targetIndex);

      view.agentSteps = view.agentSteps.slice(0, view.currentTurnStepsStart);
      if (view.agentSteps.length === 0) {
        view.currentTurnStepsStart = 0;
      }
      view.showRecallEdit = false;
      view.lastUserMessage = "";
      renderThrottle.triggerRender();

      return {
        text: recalled?.text ?? "",
        images: Array.isArray(recalled?.images) ? recalled.images : [],
      };
    } catch (err) {
      console.error("撤回失败:", err);
      return null;
    }
  }

  async function cancelSubAgentRun(runId: string) {
    const agent = useAgentStore();
    try {
      const run = await cancelSubagentRunApi(runId);
      agent.subAgentRuns = {
        ...agent.subAgentRuns,
        [run.runId]: run,
      };
    } catch (err) {
      console.error("取消子 Agent 失败:", err);
    }
  }

  async function resumeAgentRun(runId: string) {
    const session = useSessionStore();
    try {
      const plan = await prepareResumeAgentRun(runId);
      if (plan.sessionId !== session.activeSessionId) {
        console.warn("恢复执行的会话不是当前会话", plan.sessionId);
        return;
      }
      try {
        await hydration.loadSessionMessagesReset(plan.sessionId, "resume-agent-run");
      } catch (err) {
        console.error("加载会话消息失败:", err);
        session.setSessionLoadError(plan.sessionId, true);
      }
      session.clearSessionBuffers(plan.sessionId);
      renderThrottle.resetRenderState(plan.sessionId);
      renderThrottle.triggerRender();
      await sendToJarvis(plan.prompt);
    } catch (err) {
      console.error("恢复执行失败:", err);
    }
  }

  return {
    sendToJarvis,
    cancelJarvis,
    recallAndEdit,
    cancelSubAgentRun,
    resumeAgentRun,
  };
}
