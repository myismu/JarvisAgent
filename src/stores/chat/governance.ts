/**
 * # governance.ts — 权限审批决策与方案审批续跑动作模块
 *
 * 承载用户权限审批提交（含循环上限授权续跑）、方案审批决策、方案通过后切模式调度、
 * 方案修改意见回传及续跑消息发送。
 *
 * ## Key Exports
 * - `createChatGovernanceActions()`: 构建权限与方案审批相关 Store actions
 *
 * ## Dependencies
 * - Internal: `@/api`, `@/stores/session`, `@/stores/permission`, `@/utils/agentTurnState`, `@/utils/agentTurnRender`, `./helpers`
 */
import { resolvePermission as resolvePermissionApi, resumeJarvis } from "../../api";
import { useSessionStore } from "../session";
import { usePermissionStore } from "../permission";
import { buildAgentTurnSnapshot } from "../../utils/agentTurnState";
import { stripPseudoToolCalls } from "../../utils/agentTurnRender";
import { agentMessageId, type SendToJarvisOutcome } from "./helpers";

export interface ChatGovernanceDeps {
  resetRenderState: (sessionId?: string | null) => void;
  sendToJarvis: (
    msg: string,
    thinkingOverride?: boolean | null,
    imageBase64List?: string[],
    resumeOnly?: boolean,
    skipRunningCheck?: boolean,
    uiDisplayMsg?: string,
  ) => Promise<SendToJarvisOutcome | undefined>;
}

/** 创建权限决策与方案审批流转动作集合 */
export function createChatGovernanceActions(deps: ChatGovernanceDeps) {
  /**
   * 提交权限决策。
   * @param decision allow | allow_session | reject
   * @param feedback 可选的用户附言：允许时附在工具结果尾部透传给模型；拒绝时回灌给模型并禁止等价重试
   */
  async function resolvePermission(decision: string, feedback?: string) {
    const perm = usePermissionStore();
    const session = useSessionStore();
    const request = perm.permissionRequest;
    if (!request) return;

    const reqId = request.id;
    const sid = request.sessionId ?? session.activeSessionId;
    const trimmed = feedback?.trim() ?? "";
    const result = await resolvePermissionApi({
      id: reqId,
      sessionId: sid,
      decision,
      content: trimmed ? trimmed : null,
    });
    if (sid) perm.removePermission(sid, reqId);

    // 循环上限超时后续跑：用 resume_jarvis 续跑，不注入新的用户消息
    if (result?.needsResume && result?.resumeWith && sid) {
      const requestView = session.getSessionView(sid);
      requestView.status = "RUNNING";
      requestView.streamActive = false;
      // 续跑是新一轮：重新生成本轮 live 标识，收尾消息与它保持同一个 vnode key
      requestView.liveTurnId = `live_${crypto.randomUUID()}`;
      const res = await resumeJarvis(sid, result.resumeWith);
      if (res.status !== "PAUSED_LOOP_LIMIT") {
        const resumeContent = stripPseudoToolCalls(res.content);
        const snapshot = buildAgentTurnSnapshot(
          requestView.currentTurn,
          resumeContent,
          "",
          res.status,
          res.notice_i18n_key ?? undefined,
          res.notice_detail ?? undefined,
        );
        session.appendSessionMessage(sid, {
          role: "agent",
          id: agentMessageId(requestView),
          snapshot,
        });
        session.clearSessionBuffers(sid);
        deps.resetRenderState(sid);
      }
    }
  }

  async function resolvePlan(
    decision: string,
    modifiedContent?: string,
    planDoc?: { id: string; sessionId?: string },
  ) {
    const perm = usePermissionStore();
    const session = useSessionStore();
    const planId = perm.planProposal?.id || planDoc?.id;
    const sid = perm.planProposal?.sessionId || planDoc?.sessionId || session.activeSessionId;
    if (!planId || !sid) return null;

    const result = await resolvePermissionApi({
      id: planId,
      sessionId: sid,
      decision,
      content: modifiedContent ?? null,
    });
    if (sid && perm.planProposals[sid]?.id === planId) {
      delete perm.planProposals[sid];
    }
    return result;
  }

  async function continueFromApprovedPlan(title: string, _content: string, tasksCreated = false) {
    // 任务图已由后端在审批动作里建好：续跑只负责切换模式和调度，禁止再 CreateTask
    const fullMsg = tasksCreated
      ? [
          `用户已同意方案「${title}」。任务清单已由系统生成到待办清单，**不要再调用 CreateTask**。`,
          `严格按以下步骤执行，禁止自己直接执行任务：`,
          `1. 用 ExecuteTool 执行 SwitchWorkMode(mode="edit", reason="方案已审批通过，切回编辑模式执行")`,
          `2. 用 ExecuteTool 执行 RunSubagentsSequentially，启动调度器由子 Agent 执行任务`,
          `3. 调度完成后读取报告，向用户汇报结果`,
        ].join("\n")
      : [
          `用户已同意方案「${title}」。严格按以下步骤执行，禁止自己直接执行任务：`,
          `1. 用 ExecuteTool 执行 SwitchWorkMode(mode="edit", reason="方案已审批通过，切回编辑模式执行")`,
          `2. 用 ExecuteTool 执行 CreateTask，批量创建方案中所有任务（传 tasks 数组，含 depends_on 依赖关系）`,
          `3. 用 ExecuteTool 执行 RunSubagentsSequentially，启动调度器由子 Agent 执行任务`,
          `4. 调度完成后读取报告，向用户汇报结果`,
        ].join("\n");
    return deps.sendToJarvis(
      fullMsg,
      undefined,
      undefined,
      false,
      true, // skipRunningCheck — 方案审批续跑是新的用户轮次，不应取消前一轮
      `已同意方案「${title}」`,
    );
  }

  async function requestPlanRevision(title: string, feedback: string) {
    return deps.sendToJarvis(
      `用户要求修改方案「${title}」。修改意见：${feedback}\n\n请根据以上意见重新提交一份可审批方案，不要直接执行。`,
      undefined,
      undefined,
      false,
      true, // skipRunningCheck
    );
  }

  async function resumeFromPlan(resumeMessage: string) {
    return deps.sendToJarvis(resumeMessage);
  }

  return {
    resolvePermission,
    resolvePlan,
    continueFromApprovedPlan,
    requestPlanRevision,
    resumeFromPlan,
  };
}
