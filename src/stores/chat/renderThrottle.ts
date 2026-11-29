/**
 * # renderThrottle.ts — 按会话隔离的流式渲染节流与滚动回调控制器
 *
 * 将高频 SSE 流式增量收敛到 33ms / rAF 节拍更新 `renderTick`，
 * 并以引用匹配安全地管理聊天区滚动回调，避免切换会话导致节流态锁死或旧组件卸载误清回调。
 *
 * ## Key Exports
 * - `RenderThrottleController`: 控制器接口类型
 * - `createRenderThrottleController()`: 为单个 Pinia Store 实例创建隔离的节流与滚动控制器
 *
 * ## Dependencies
 * - Internal: `@/stores/session`
 * - External: `vue`
 */
import type { Ref } from "vue";
import { useSessionStore } from "../session";

interface RenderThrottleState {
  throttling: boolean;
  lastRenderAt: number;
  timerId: ReturnType<typeof setTimeout> | null;
  rafId: number | null;
}

export interface RenderThrottleController {
  resetRenderState: (sessionId?: string | null) => void;
  registerScrollCb: (cb: (force?: boolean) => void) => void;
  unregisterScrollCb: (cb: (force?: boolean) => void) => void;
  forceScrollToBottom: () => void;
  followScrollToBottom: () => void;
  invokeScrollToBottom: (force?: boolean) => void;
  triggerRender: (sessionId?: string | null) => void;
}

/**
 * 为 `useChatStore` 实例创建非响应式渲染节流与滚动回调控制器。
 *
 * 内部 Map 与回调引用严格限定在工厂闭包内，避免跨 Pinia 实例或单元测试用例互相污染。
 */
export function createRenderThrottleController(renderTick: Ref<number>): RenderThrottleController {
  let scrollToBottomCb: ((force?: boolean) => void) | null = null;
  const renderThrottleStates = new Map<string, RenderThrottleState>();

  function getRenderThrottleState(sessionKey: string): RenderThrottleState {
    let state = renderThrottleStates.get(sessionKey);
    if (!state) {
      state = { throttling: false, lastRenderAt: 0, timerId: null, rafId: null };
      renderThrottleStates.set(sessionKey, state);
    }
    return state;
  }

  function resetRenderState(sessionId?: string | null) {
    const session = useSessionStore();
    const key = session.getSessionKey(sessionId ?? session.activeSessionId);
    const state = renderThrottleStates.get(key);
    if (state) {
      if (state.timerId !== null) {
        clearTimeout(state.timerId);
        state.timerId = null;
      }
      if (state.rafId !== null && typeof cancelAnimationFrame === "function") {
        cancelAnimationFrame(state.rafId);
        state.rafId = null;
      }
      renderThrottleStates.delete(key);
    }
  }

  function registerScrollCb(cb: (force?: boolean) => void) {
    scrollToBottomCb = cb;
  }

  /** 注销滚动回调：仅当当前回调与传入引用一致时清除，避免旧实例卸载误清已挂载的新实例回调 */
  function unregisterScrollCb(cb: (force?: boolean) => void) {
    if (scrollToBottomCb === cb) {
      scrollToBottomCb = null;
    }
  }

  function forceScrollToBottom() {
    scrollToBottomCb?.(true);
  }

  function followScrollToBottom() {
    scrollToBottomCb?.(false);
  }

  function invokeScrollToBottom(force?: boolean) {
    scrollToBottomCb?.(force);
  }

  function triggerRender(sessionId?: string | null) {
    const session = useSessionStore();
    const targetKey = session.getSessionKey(sessionId ?? session.activeSessionId);
    const state = getRenderThrottleState(targetKey);
    if (state.throttling) return;
    const now = performance.now();
    const elapsed = now - state.lastRenderAt;
    const MIN_INTERVAL = 33;
    if (elapsed < MIN_INTERVAL) {
      state.throttling = true;
      state.timerId = setTimeout(() => {
        state.timerId = null;
        state.lastRenderAt = performance.now();
        // 无论期间是否切换了活跃会话，都必须复位发起时的原会话状态
        state.throttling = false;
        if (session.getSessionKey(session.activeSessionId) === targetKey) {
          renderTick.value++;
        }
      }, MIN_INTERVAL - elapsed);
    } else {
      state.throttling = true;
      state.lastRenderAt = now;
      state.rafId = requestAnimationFrame(() => {
        state.rafId = null;
        state.throttling = false;
        if (session.getSessionKey(session.activeSessionId) === targetKey) {
          renderTick.value++;
        }
      });
    }
  }

  return {
    resetRenderState,
    registerScrollCb,
    unregisterScrollCb,
    forceScrollToBottom,
    followScrollToBottom,
    invokeScrollToBottom,
    triggerRender,
  };
}
