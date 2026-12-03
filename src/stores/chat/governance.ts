/**
 * # governance.ts — 权限审批决策与循环续跑动作模块
 *
 * 承载用户工具权限审批提交（含循环上限授权续跑）。
 *
 * ## Key Exports
 * - `createChatGovernanceActions()`: 构建权限审批相关 Store actions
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

/** 创建权限决策动作集合 */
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

  return {
    resolvePermission,
  };
}
