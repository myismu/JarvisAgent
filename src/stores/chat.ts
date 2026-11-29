/**
 * # chat.ts — 核心对话交互、历史分页与流式渲染节流 Store 门面
 *
 * 组合 `stores/chat/` 下四个高内聚子域模块（渲染节流 / 会话装载与分页 / 执行主流程 / 权限与方案审批），
 * 对外保持 `useChatStore()` 完整稳定的响应式状态与动作契约。
 *
 * ## Key Exports
 * - `useChatStore()`: 对话主流程 Pinia Store
 *
 * ## Dependencies
 * - Internal: `./session`, `./chat/renderThrottle`, `./chat/hydration`, `./chat/execution`, `./chat/governance`
 * - External: `pinia`, `vue`
 */
import { defineStore } from "pinia";
import { ref, computed } from "vue";
import { useSessionStore, type LatestCheckpoint } from "./session";
import type { ChatViewMessage } from "../types";
import { createRenderThrottleController } from "./chat/renderThrottle";
import { createSessionHydrationController } from "./chat/hydration";
import { createChatExecutionActions } from "./chat/execution";
import { createChatGovernanceActions } from "./chat/governance";

export const useChatStore = defineStore("chat", () => {
  const rollbackRecalledMessage = ref("");
  const memoryNotice = ref<string | null>(null);
  // 渲染 tick，用于驱动流式滚动与节流刷新
  const renderTick = ref(0);

  // 以下 8 个 computed 代理当前活跃会话视图（SessionViewState），读写时自动对齐 activeSessionId
  const toolBuffer = computed({
    get: () => useSessionStore().currentSessionView.toolBuffer,
    set: (value: string) => {
      const session = useSessionStore();
      session.getSessionView(session.activeSessionId).toolBuffer = value;
      session.markSessionReady(session.activeSessionId);
    },
  });

  const contentBuffer = computed({
    get: () => useSessionStore().currentSessionView.contentBuffer,
    set: (value: string) => {
      const session = useSessionStore();
      session.getSessionView(session.activeSessionId).contentBuffer = value;
      session.markSessionReady(session.activeSessionId);
    },
  });

  const tempBuffer = computed({
    get: () => useSessionStore().currentSessionView.tempBuffer,
    set: (value: string) => {
      const session = useSessionStore();
      session.getSessionView(session.activeSessionId).tempBuffer = value;
      session.markSessionReady(session.activeSessionId);
    },
  });

  const thinkingBuffer = computed({
    get: () => useSessionStore().currentSessionView.thinkingBuffer,
    set: (value: string) => {
      const session = useSessionStore();
      session.getSessionView(session.activeSessionId).thinkingBuffer = value;
      session.markSessionReady(session.activeSessionId);
    },
  });

  const lastUserMessage = computed({
    get: () => useSessionStore().currentSessionView.lastUserMessage,
    set: (value: string) => {
      const session = useSessionStore();
      session.getSessionView(session.activeSessionId).lastUserMessage = value;
      session.markSessionReady(session.activeSessionId);
    },
  });

  const showRecallEdit = computed({
    get: () => useSessionStore().currentSessionView.showRecallEdit,
    set: (value: boolean) => {
      const session = useSessionStore();
      session.getSessionView(session.activeSessionId).showRecallEdit = value;
      session.markSessionReady(session.activeSessionId);
    },
  });

  const latestCheckpoint = computed({
    get: () => useSessionStore().currentSessionView.latestCheckpoint,
    set: (value: LatestCheckpoint | null) => {
      const session = useSessionStore();
      session.getSessionView(session.activeSessionId).latestCheckpoint = value;
      session.markSessionReady(session.activeSessionId);
    },
  });

  const messages = computed({
    get: () => useSessionStore().currentSessionView.messages,
    set: (value: ChatViewMessage[]) => {
      const session = useSessionStore();
      session.getSessionView(session.activeSessionId).messages = value;
      session.markSessionReady(session.activeSessionId);
    },
  });

  const renderThrottle = createRenderThrottleController(renderTick);
  const hydration = createSessionHydrationController();
  const execution = createChatExecutionActions({ renderThrottle, hydration });
  const governance = createChatGovernanceActions({
    resetRenderState: renderThrottle.resetRenderState,
    sendToJarvis: execution.sendToJarvis,
  });

  function dismissRecallEdit() {
    showRecallEdit.value = false;
  }

  return {
    renderTick,
    rollbackRecalledMessage,
    memoryNotice,
    toolBuffer,
    contentBuffer,
    tempBuffer,
    thinkingBuffer,
    lastUserMessage,
    showRecallEdit,
    latestCheckpoint,
    messages,
    resetRenderState: renderThrottle.resetRenderState,
    registerScrollCb: renderThrottle.registerScrollCb,
    unregisterScrollCb: renderThrottle.unregisterScrollCb,
    forceScrollToBottom: renderThrottle.forceScrollToBottom,
    followScrollToBottom: renderThrottle.followScrollToBottom,
    triggerRender: renderThrottle.triggerRender,
    resolvePermission: governance.resolvePermission,
    resolvePlan: governance.resolvePlan,
    continueFromApprovedPlan: governance.continueFromApprovedPlan,
    requestPlanRevision: governance.requestPlanRevision,
    resumeFromPlan: governance.resumeFromPlan,
    sendToJarvis: execution.sendToJarvis,
    cancelJarvis: execution.cancelJarvis,
    recallAndEdit: execution.recallAndEdit,
    dismissRecallEdit,
    cancelSubAgentRun: execution.cancelSubAgentRun,
    resumeAgentRun: execution.resumeAgentRun,
    /**
     * @internal 仅供本 store 内部与迁移期使用；新调用方必须走
     * `ensureSessionViewLoaded` / `markSessionViewStale` / `reloadSessionView`。
     */
    loadSessionMessagesReset: hydration.loadSessionMessagesReset,
    loadSessionMessagesOlder: hydration.loadSessionMessagesOlder,
    ensureSessionViewLoaded: hydration.ensureSessionViewLoaded,
    markSessionViewStale: hydration.markSessionViewStale,
    reloadSessionView: hydration.reloadSessionView,
  };
});
