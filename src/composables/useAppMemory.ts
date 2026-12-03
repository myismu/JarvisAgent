/**
 * # useAppMemory.ts — 应用实时内存采样与空闲资源联动释放组合式函数
 *
 * 为侧边栏内存微标和明细浮层提供可见性感知的低频采样控制器：
 * - 浮层收起时每 5 秒采样一次，浮层展开时每 2 秒采样一次；
 * - 开关关闭、侧栏折叠或窗口切到后台时立即停表（零 IPC 开销），恢复可见时立即补采；
 * - 封装内存字节格式化、警戒色分级判定与手动空闲释放（释放后延迟复采反映真实回落）。
 *
 * ## Key Exports
 * - `MemoryLevel`: 警戒分级（`"normal"` | `"warn"` | `"high"`）
 * - `formatMemoryBytes()` / `formatMemoryPercent()` / `resolveMemoryLevel()`
 * - `useAppMemory()`: 带生命周期感知的内存采样与释放控制器
 *
 * ## Dependencies
 * - Internal: `@/api/system`
 *
 * ## Constraints
 * - 需在组件 `setup` 内调用，内部自动注册/清理定时器和 `visibilitychange` 监听
 */
import { computed, onBeforeUnmount, onMounted, ref, watch, type Ref } from "vue";
import { getAppMemoryMetrics, reclaimIdleMemory } from "../api";
import type {
  AppMemorySnapshot,
  MemoryReclaimResult,
  MemoryReclaimTarget,
} from "../types";

/** 警戒色分级（normal = 正常，warn = 偏高，high = 较高） */
export type MemoryLevel = "normal" | "warn" | "high";

const BYTES_PER_MIB = 1024 * 1024;
const BYTES_PER_GIB = 1024 * BYTES_PER_MIB;

/** 警戒阈值：>= 1.5 GiB 或 >= 15% 进入琥珀色预警；>= 3.0 GiB 或 >= 30% 进入红色高位预警 */
const WARN_BYTES = 1.5 * BYTES_PER_GIB;
const WARN_PERCENT = 15;
const HIGH_BYTES = 3.0 * BYTES_PER_GIB;
const HIGH_PERCENT = 30;

/** 轮询周期（毫秒）：微标常驻走 5s 低频，浮层打开走 2s 便于观察实时波动 */
const COLLAPSED_POLL_MS = 5000;
const EXPANDED_POLL_MS = 2000;
/** 释放子进程后等待 OS 回收页表的短延迟，保证复采读数准确反映回落 */
const POST_RECLAIM_REFRESH_DELAY_MS = 260;

/**
 * 将字节数格式化为紧凑可读文案：
 * - 0 -> `"0 MB"`
 * - < 1024 MB -> 四舍五入整数 MB（如 `"418 MB"`）
 * - >= 1024 MB -> 保留两位小数的 GB（如 `"1.52 GB"`，整 10 GB 以上保留 1 位小数）
 */
export function formatMemoryBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) {
    return "0 MB";
  }
  const mib = bytes / BYTES_PER_MIB;
  if (mib < 1024) {
    return `${Math.round(mib)} MB`;
  }
  const gib = bytes / BYTES_PER_GIB;
  return gib >= 10 ? `${gib.toFixed(1)} GB` : `${gib.toFixed(2)} GB`;
}

/** 格式化百分比为固定 1 位小数（如 `"2.6%"`） */
export function formatMemoryPercent(percent: number): string {
  if (!Number.isFinite(percent) || percent < 0) {
    return "0.0%";
  }
  return `${percent.toFixed(1)}%`;
}

/** 根据应用总占用与宿主机占比计算当前内存压力等级 */
export function resolveMemoryLevel(
  snapshot: Pick<AppMemorySnapshot, "appBytes" | "appPercent"> | null,
): MemoryLevel {
  if (!snapshot) return "normal";
  if (snapshot.appBytes >= HIGH_BYTES || snapshot.appPercent >= HIGH_PERCENT) {
    return "high";
  }
  if (snapshot.appBytes >= WARN_BYTES || snapshot.appPercent >= WARN_PERCENT) {
    return "warn";
  }
  return "normal";
}

export interface UseAppMemoryOptions {
  /** 是否启用（对应外观设置开关 showMemoryIndicator） */
  enabled: Ref<boolean>;
  /** 微标当前是否处于可见区域（例如侧边栏未折叠） */
  active: Ref<boolean>;
  /** 明细浮层是否处于展开状态（展开时加快采样频率） */
  expanded: Ref<boolean>;
}

export function useAppMemory(options: UseAppMemoryOptions) {
  const snapshot = ref<AppMemorySnapshot | null>(null);
  const refreshing = ref(false);
  const reclaimingTarget = ref<MemoryReclaimTarget | null>(null);
  const pageVisible = ref(
    typeof document === "undefined" ? true : document.visibilityState !== "hidden",
  );

  let timer: ReturnType<typeof setTimeout> | null = null;
  let postReclaimTimer: ReturnType<typeof setTimeout> | null = null;
  let inFlight = false;
  let disposed = false;

  const shouldPoll = computed(
    () => options.enabled.value && options.active.value && pageVisible.value,
  );

  const memoryLevel = computed<MemoryLevel>(() => resolveMemoryLevel(snapshot.value));

  function clearPollTimer() {
    if (timer !== null) {
      clearTimeout(timer);
      timer = null;
    }
  }

  function scheduleNextPoll() {
    clearPollTimer();
    if (disposed || !shouldPoll.value) return;
    const interval = options.expanded.value ? EXPANDED_POLL_MS : COLLAPSED_POLL_MS;
    timer = setTimeout(() => {
      timer = null;
      void pollOnce(false);
    }, interval);
  }

  async function pollOnce(manual = false): Promise<AppMemorySnapshot | null> {
    if (disposed) return null;
    if (inFlight) return snapshot.value;
    inFlight = true;
    if (manual) {
      refreshing.value = true;
    }
    try {
      const data = await getAppMemoryMetrics();
      // 兼容单测 mock 返回 null/undefined 或非 Tauri 浏览器预览环境
      if (data && typeof data === "object" && typeof data.appBytes === "number") {
        snapshot.value = data;
      }
      return snapshot.value;
    } catch {
      // 非 Tauri 预览或窗口关闭瞬间静默保底，不干扰主流程
      return snapshot.value;
    } finally {
      inFlight = false;
      if (manual) {
        refreshing.value = false;
      }
      scheduleNextPoll();
    }
  }

  async function refreshNow(): Promise<AppMemorySnapshot | null> {
    clearPollTimer();
    return pollOnce(true);
  }

  async function reclaim(target: MemoryReclaimTarget): Promise<MemoryReclaimResult> {
    if (reclaimingTarget.value !== null) {
      return {
        stoppedLspCount: 0,
        stoppedMcpCount: 0,
        evictedSessionCount: 0,
        evictedSnapshotCount: 0,
      };
    }
    reclaimingTarget.value = target;
    try {
      const result = await reclaimIdleMemory(target);
      // 给操作系统留出短暂释放窗口后立刻补采一次，让用户马上看到内存回落
      if (postReclaimTimer !== null) {
        clearTimeout(postReclaimTimer);
      }
      postReclaimTimer = setTimeout(() => {
        postReclaimTimer = null;
        void refreshNow();
      }, POST_RECLAIM_REFRESH_DELAY_MS);
      return result;
    } finally {
      reclaimingTarget.value = null;
    }
  }

  function handleVisibilityChange() {
    pageVisible.value =
      typeof document === "undefined" ? true : document.visibilityState !== "hidden";
  }

  // 采样激活态变化：从暂停变为活跃时立即补采一次；转为暂停时立刻清空定时器
  watch(
    shouldPoll,
    (active) => {
      if (active) {
        void pollOnce(false);
      } else {
        clearPollTimer();
      }
    },
    { immediate: false },
  );

  // 浮层展开瞬间立刻刷一次最新数据并切到 2s 周期；收起时回到 5s 周期
  watch(
    () => options.expanded.value,
    (isOpen) => {
      if (!shouldPoll.value) return;
      if (isOpen) {
        void refreshNow();
      } else {
        scheduleNextPoll();
      }
    },
  );

  onMounted(() => {
    if (typeof document !== "undefined") {
      document.addEventListener("visibilitychange", handleVisibilityChange);
    }
    if (shouldPoll.value) {
      void pollOnce(false);
    }
  });

  onBeforeUnmount(() => {
    disposed = true;
    clearPollTimer();
    if (postReclaimTimer !== null) {
      clearTimeout(postReclaimTimer);
      postReclaimTimer = null;
    }
    if (typeof document !== "undefined") {
      document.removeEventListener("visibilitychange", handleVisibilityChange);
    }
  });

  return {
    snapshot,
    refreshing,
    reclaimingTarget,
    memoryLevel,
    refreshNow,
    reclaim,
  };
}
