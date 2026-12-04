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
import type { ChatViewMessage, RecallMessageResult } from "../types";
import { createRenderThrottleController } from "./chat/renderThrottle";
import { createSessionHydrationController } from "./chat/hydration";
import { createChatExecutionActions } from "./chat/execution";
import { createChatGovernanceActions } from "./chat/governance";

export type InlineEditDropHandler = (paths: string[]) => Promise<boolean> | boolean;

export const useChatStore = defineStore("chat", () => {
  /** 撤回/回滚退回到底部输入框的结构化草稿（同时包含文本正文与还原的图片 Data URL 列表） */
  const recalledDraft = ref<RecallMessageResult | null>(null);
  const memoryNotice = ref<string | null>(null);
  /** 当前会话活跃模型是否支持多模态视觉输入（由输入区预设探测同步，供消息原地编辑共用） */
  const canModelVision = ref(true);
  /** 应用窗口当前是否处于原生文件拖拽悬停态（供消息原地编辑高亮投放区） */
  const isWindowDragging = ref(false);
  /** 当前处于原地编辑态的用户消息气泡注册的拖放处理器（优先承接拖入的图片，避免落入底部输入框） */
  let inlineEditDropHandler: InlineEditDropHandler | null = null;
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

  /** 注册当前处于原地编辑态的消息气泡拖放处理器 */
  function registerInlineEditDropHandler(handler: InlineEditDropHandler) {
    inlineEditDropHandler = handler;
  }

  /** 仅当注册者仍为当前处理器时注销，防止前后两个气泡切换编辑态时互相误清 */
  function unregisterInlineEditDropHandler(handler: InlineEditDropHandler) {
    if (inlineEditDropHandler === handler) {
      inlineEditDropHandler = null;
    }
  }

  /** 优先尝试把窗口拖入的文件路径交给当前正在原地编辑的消息气泡处理，返回 true 表示已消费 */
  async function dispatchInlineEditDrop(paths: string[]): Promise<boolean> {
    if (!inlineEditDropHandler || paths.length === 0) return false;
    return Boolean(await inlineEditDropHandler(paths));
  }

  return {
    renderTick,
    recalledDraft,
    memoryNotice,
    canModelVision,
    isWindowDragging,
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
    sendToJarvis: execution.sendToJarvis,
    cancelJarvis: execution.cancelJarvis,
    recallAndEdit: execution.recallAndEdit,
    dismissRecallEdit,
    registerInlineEditDropHandler,
    unregisterInlineEditDropHandler,
    dispatchInlineEditDrop,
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
