/**
 * # noticeCountdown.ts — 会话级异常/等待提示通用倒计时管理器
 *
 * 将后端一次性下发的带时间参数提示（如 API 失败重试、上游静默等待超时等）
 * 在前端按真实经过时间逐秒驱动刷新，避免界面停留在静态初始秒数上。
 *
 * ## Key Exports
 * - `createNoticeCountdownManager()`: 创建按 `sessionId` 隔离的倒计时管理器
 * - `NoticeCountdownSpec` / `NoticeCountdownManager`: 倒计时描述与控制器类型
 *
 * ## Dependencies
 * - Internal: 无（纯前端定时器管理，方便独立单测）
 *
 * ## Constraints
 * - 以 `Date.now()` 为真实时间锚点计算已过/剩余秒数，避免后台标签页节流导致计时漂移
 * - 同一 `sessionId` 任意时刻至多存在一个活跃倒计时；归零、被覆盖、清除或销毁时立即回收
 */

export interface NoticeCountdownSpec {
  /** 提示来源标识（如 "retry" / "waiting_hint"），与 `notice_clear` 精确匹配 */
  kind: string;
  /** 倒计时总秒数；达到该秒数完成最后一次渲染后自动停表 */
  durationSecs: number;
  /**
   * 每次刷新回调：传入已过秒数 `elapsedSecs` 与剩余秒数 `remainSecs`。
   * 返回 `false` 表示当前提示已被其他状态替换或轮次已结束，管理器将立即停表。
   */
  render: (elapsedSecs: number, remainSecs: number, isInitial: boolean) => boolean;
}

export interface NoticeCountdownManager {
  /** 为指定会话启动（或替换）一个倒计时提示，并立即执行首帧渲染 */
  start(sessionId: string, spec: NoticeCountdownSpec): void;
  /** 停止指定会话的倒计时；若传入 `kinds`，仅当当前倒计时来源命中时才停止 */
  stop(sessionId: string, kinds?: readonly string[]): void;
  /** 清理所有会话的活跃倒计时（用于监听器卸载 / HMR 销毁） */
  stopAll(): void;
}

interface ActiveCountdown {
  kind: string;
  timer: ReturnType<typeof setInterval>;
}

/**
 * 创建会话级通用提示倒计时管理器。
 *
 * @param now 可注入时钟函数（默认 `Date.now`，便于单元测试）
 */
export function createNoticeCountdownManager(
  now: () => number = () => Date.now(),
): NoticeCountdownManager {
  const activeBySession = new Map<string, ActiveCountdown>();

  function stop(sessionId: string, kinds?: readonly string[]): void {
    const entry = activeBySession.get(sessionId);
    if (!entry) return;
    if (kinds && !kinds.includes(entry.kind)) return;
    clearInterval(entry.timer);
    activeBySession.delete(sessionId);
  }

  function start(sessionId: string, spec: NoticeCountdownSpec): void {
    // 先清理该会话的旧倒计时，防止同会话叠加多个定时器
    stop(sessionId);

    const totalSecs = Math.max(0, Math.round(spec.durationSecs));
    const startedAt = now();
    let lastElapsed = 0;

    // 首帧立即同步渲染，保持事件到达瞬间即可见
    const keepRunning = spec.render(0, totalSecs, true);
    if (!keepRunning || totalSecs <= 0) {
      return;
    }

    const timer = setInterval(() => {
      const elapsed = Math.max(0, Math.floor((now() - startedAt) / 1000));
      if (elapsed === lastElapsed) return;
      lastElapsed = elapsed;

      const remain = Math.max(0, totalSecs - elapsed);
      const shouldContinue = spec.render(elapsed, remain, false);
      if (!shouldContinue || remain <= 0) {
        stop(sessionId);
      }
    }, 1000);

    activeBySession.set(sessionId, { kind: spec.kind, timer });
  }

  function stopAll(): void {
    for (const entry of activeBySession.values()) {
      clearInterval(entry.timer);
    }
    activeBySession.clear();
  }

  return { start, stop, stopAll };
}
