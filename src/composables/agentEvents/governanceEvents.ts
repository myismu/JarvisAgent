/**
 * # governanceEvents.ts — 权限确认与运行期咨询事件域
 *
 * 注册并处理权限请求队列（`permission-request` / `permission-resolved`）与运行期咨询
 * （`user-question-request` / `user-question-resolved`）。
 *
 * ## Key Exports
 * - `registerGovernanceEvents()`: 注册权限与咨询域全部事件监听
 *
 * ## Dependencies
 * - Internal: `./types`, `@/composables/useNotificationSound`
 */
import { notifyAgentCue } from "../useNotificationSound";
import type { AgentEventsContext, EventRegisterFn } from "./types";

export async function registerGovernanceEvents(
  on: EventRegisterFn,
  ctx: AgentEventsContext,
): Promise<void> {
  const { session, perm } = ctx;

  // permission
  await on("permission-request", (event) => {
    // 入队而不是覆盖：并行子代理可能同时发起多个权限请求
    perm.enqueuePermission(event.payload);
    // 等待用户授权：若用户已切出软件窗口，触发等待提示音与任务栏闪烁
    void notifyAgentCue("attention");
  });

  await on("permission-resolved", (event) => {
    const sid = event.payload.sessionId ?? session.activeSessionId;
    // 按 id 精确移除：一张卡的决议不能把排在它后面的请求一起抹掉
    perm.removePermission(sid, event.payload.id);
  });

  // 运行期用户咨询（AskUser 工具）
  await on("user-question-request", (event) => {
    perm.enqueueUserQuestion(event.payload);
    // 启用咨询卡片等待回答：若用户已切出软件窗口，触发等待提示音与任务栏闪烁
    void notifyAgentCue("attention");
  });

  await on("user-question-resolved", (event) => {
    const sid = event.payload.sessionId ?? session.activeSessionId;
    perm.removeUserQuestion(sid, event.payload.id);
  });
}
