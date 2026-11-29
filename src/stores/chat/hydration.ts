/**
 * # hydration.ts — 会话消息首屏装载状态机、并发去重与懒加载分页控制器
 *
 * 统一管理三入口（`ensureSessionViewLoaded` / `markSessionViewStale` / `reloadSessionView`）
 * 与上滑翻页（`loadSessionMessagesOlder`），通过 `inFlightSessionLoads` 对同一会话的并发首屏请求去重。
 *
 * ## Key Exports
 * - `SessionHydrationController`: 控制器接口类型
 * - `createSessionHydrationController()`: 为单个 Pinia Store 实例创建隔离的装载控制器
 *
 * ## Dependencies
 * - Internal: `@/api`, `@/stores/session`
 */
import { getSessionMessagesPaged, getSessionUsage } from "../../api";
import { useSessionStore } from "../session";

export interface SessionHydrationController {
  loadSessionMessagesReset: (sessionId: string, reason?: string) => Promise<void>;
  ensureSessionViewLoaded: (sessionId: string, reason: string) => Promise<void>;
  markSessionViewStale: (sessionId: string, reason: string) => void;
  reloadSessionView: (sessionId: string, reason: string) => Promise<void>;
  loadSessionMessagesOlder: (sessionId: string) => Promise<boolean>;
}

/** 创建会话消息装载与分页控制器（内部在途请求去重表按 Store 实例隔离） */
export function createSessionHydrationController(): SessionHydrationController {
  /**
   * 首屏/重载的并发去重表：sessionId → 在途 Promise。
   * 同一个会话同一时刻只允许一个首屏请求在途，避免重复 IPC 或乱序覆盖。
   */
  const inFlightSessionLoads = new Map<string, Promise<void>>();

  /**
   * 首屏/重载的唯一实现：拉取最新 5 个完整轮替换当前界面，并记录分页游标与用量分组快照。
   */
  async function loadSessionMessagesReset(sessionId: string, reason = "unspecified"): Promise<void> {
    const session = useSessionStore();
    const view = session.getSessionView(sessionId);

    const existing = inFlightSessionLoads.get(sessionId);
    if (existing) {
      console.debug(
        `[chat] session-view load deduped: session=${sessionId} reason=${reason} (in-flight, hydration=${view.hydration})`,
      );
      return existing;
    }

    // 首屏请求在途：idle/stale → loading（已是 ready 时不动，后台重拉不闪空白）
    const hydrationBefore = view.hydration;
    session.markSessionLoading(sessionId);
    const hydrationAfter = session.getSessionView(sessionId).hydration;
    console.debug(
      `[chat] session-view load start: session=${sessionId} reason=${reason} hydration=${hydrationBefore}->${hydrationAfter}`,
    );

    const task = (async () => {
      try {
        const [res, usage] = await Promise.all([
          getSessionMessagesPaged(sessionId, null, 5),
          // 用量视图与首屏并行回读；失败不能拖垮消息窗口，退回兜底值即可
          getSessionUsage(sessionId).catch((err) => {
            console.warn(`[chat] session-usage load failed: session=${sessionId}`, err);
            return null;
          }),
        ]);
        session.replaceSessionMessages(sessionId, res.messages);
        session.setSessionPaging(
          sessionId,
          res.oldestSeq ?? null,
          res.hasMore,
          res.newestSeq ?? null,
        );
        // 仅在视图尚无实时分组明细时回填，避免覆盖运行期事件推来的更新数据
        if (usage && !session.getSessionView(sessionId).sessionUsageBreakdown.hasDetail) {
          session.setSessionUsageTotals(sessionId, {
            input: usage.inputTokens || 0,
            output: usage.outputTokens || 0,
            cacheHit: usage.cacheHitTokens || 0,
            cacheMiss: usage.cacheMissTokens || 0,
          });
          session.setSessionUsageBreakdown(sessionId, usage.breakdown);
        }
        console.debug(
          `[chat] session-view load done: session=${sessionId} reason=${reason} messages=${res.messages.length} oldestSeq=${res.oldestSeq} newestSeq=${res.newestSeq} totalCount=${res.totalCount} hasMore=${res.hasMore} hydration=ready`,
        );
      } catch (err) {
        const failedView = session.getSessionView(sessionId);
        failedView.loadError = true;
        failedView.hydration = "idle";
        failedView.staleReason = null;
        console.error(
          `[chat] session-view load failed: session=${sessionId} reason=${reason} hydration->idle`,
          err,
        );
        throw err;
      }
    })();

    inFlightSessionLoads.set(sessionId, task);
    try {
      await task;
    } finally {
      if (inFlightSessionLoads.get(sessionId) === task) {
        inFlightSessionLoads.delete(sessionId);
      }
    }
  }

  /**
   * 入口一：确保会话视图已装载（幂等，日常唯一该用的加载入口）。
   * - `ready` 直接返回零 IPC；
   * - `loading` 复用在途 Promise；
   * - `idle` / `stale` 拉取最新首屏。
   */
  async function ensureSessionViewLoaded(sessionId: string, reason: string): Promise<void> {
    if (!sessionId) return;
    const session = useSessionStore();
    const view = session.getSessionView(sessionId);

    switch (view.hydration) {
      case "ready":
        console.debug(
          `[chat] ensureSessionViewLoaded: session=${sessionId} reason=${reason} hydration=ready (no-op)`,
        );
        return;
      case "loading": {
        const pending = inFlightSessionLoads.get(sessionId);
        console.debug(
          `[chat] ensureSessionViewLoaded: session=${sessionId} reason=${reason} hydration=loading (reuse in-flight=${!!pending})`,
        );
        if (pending) return pending;
        return loadSessionMessagesReset(sessionId, `ensure(loading-recover):${reason}`);
      }
      case "stale":
        console.debug(
          `[chat] ensureSessionViewLoaded: session=${sessionId} reason=${reason} hydration=stale (reload, staleReason=${view.staleReason ?? "unknown"})`,
        );
        return loadSessionMessagesReset(sessionId, `ensure(stale):${reason}`);
      default:
        console.debug(
          `[chat] ensureSessionViewLoaded: session=${sessionId} reason=${reason} hydration=idle (load)`,
        );
        return loadSessionMessagesReset(sessionId, `ensure(idle):${reason}`);
    }
  }

  /** 入口二：把会话视图标脏（只改状态与 staleReason，不发 IPC） */
  function markSessionViewStale(sessionId: string, reason: string): void {
    const session = useSessionStore();
    const hydrationBefore = session.getSessionView(sessionId).hydration;
    session.markSessionStale(sessionId, reason);
    const hydrationAfter = session.getSessionView(sessionId).hydration;
    console.debug(
      `[chat] markSessionViewStale: session=${sessionId} reason=${reason} hydration=${hydrationBefore}->${hydrationAfter}`,
    );
  }

  /** 入口三：强制重载会话视图（无视 ready 状态，仍复用同会话在途请求） */
  async function reloadSessionView(sessionId: string, reason: string): Promise<void> {
    if (!sessionId) return;
    console.debug(`[chat] reloadSessionView: session=${sessionId} reason=${reason} (forced)`);
    return loadSessionMessagesReset(sessionId, `force:${reason}`);
  }

  /**
   * 懒加载：向上翻页——以当前最老已加载 seq 为游标取更早 5 个完整轮并头部插入。
   * 返回是否真的加载了内容（调用方据此做滚动锚定）。
   */
  async function loadSessionMessagesOlder(sessionId: string): Promise<boolean> {
    const session = useSessionStore();
    const view = session.getSessionView(sessionId);
    if (!view.pagedHasMore || view.pagedLoadingOlder) return false;
    view.pagedLoadingOlder = true;
    const start = Date.now();
    try {
      const res = await getSessionMessagesPaged(sessionId, view.pagedOldestSeq, 5);
      if (!res.messages.length) {
        session.setSessionPaging(sessionId, null, false);
        return false;
      }
      // 最小展示 300ms：避免本地查询毫秒级完成导致加载提示闪烁
      const elapsed = Date.now() - start;
      if (elapsed < 300) {
        await new Promise((resolve) => setTimeout(resolve, 300 - elapsed));
      }
      session.prependSessionMessages(sessionId, res.messages);
      session.setSessionPaging(sessionId, res.oldestSeq ?? null, res.hasMore);
      return true;
    } finally {
      view.pagedLoadingOlder = false;
    }
  }

  return {
    loadSessionMessagesReset,
    ensureSessionViewLoaded,
    markSessionViewStale,
    reloadSessionView,
    loadSessionMessagesOlder,
  };
}
