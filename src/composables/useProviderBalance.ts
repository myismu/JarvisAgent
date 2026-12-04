/**
 * # useProviderBalance.ts — 模型平台官方余额查询状态机与格式化工具
 *
 * 为主聊天输入栏遥测条（当前激活预设）与设置页模型预设卡片（当前编辑预设）提供
 * 统一的余额查询、防竞态调度、单轮对话结束后自动刷新及金额格式化能力。
 *
 * ## Key Exports
 * - `BalanceLevel`: 余额告警分级（`"normal" | "low" | "depleted" | "error"`）
 * - `extractUrlHost()` / `findBalanceCapabilityForUrl()`: 与后端同源的官方余额域名白名单匹配
 * - `formatCurrencyAmount()` / `resolveBalanceLevel()` / `isBalanceErrorStatus()`: 金额与状态投影工具
 * - `useActiveProfileBalance()`: 聊天输入栏当前激活预设余额控制器（事件驱动，零轮询）
 * - `useDraftProfileBalance()`: 设置页编辑态预设余额控制器（支持未保存草稿即时查询）
 *
 * ## Dependencies
 * - Internal: `@/api/config`, `@/types`
 * - External: `vue`
 *
 * ## Constraints
 * - 全程使用单调递增 `requestSeq` 防竞态，避免快速切换预设时旧请求慢返回覆盖新预设余额
 * - 不做高频定时轮询，仅在预设变更、开关开启、单轮对话结束与用户手动刷新时触发
 */
import { computed, onBeforeUnmount, ref, watch, type ComputedRef, type Ref } from "vue";
import { getProfileBalance, queryDraftBalance } from "../api";
import type {
  BalanceQueryStatus,
  ModelProfile,
  ProviderBalanceCapability,
  ProviderBalanceSnapshot,
  ProviderPreset,
} from "../types";

/** 余额显示告警分级（用于微标与浮层的语义色投影） */
export type BalanceLevel = "normal" | "low" | "depleted" | "error";

/** 低余额预警阈值（主币种可用余额低于 1.00 时切为琥珀色提示） */
export const LOW_BALANCE_THRESHOLD = 1.0;

/** 单轮对话结束后的短延迟（毫秒）：等待上游计费落账后再查余额，避免拿到扣费前旧值 */
const POST_TURN_REFRESH_DELAY_MS = 900;

/** 与后端 `balance::extract_url_host` 保持一致的 URL 主机名提取 */
export function extractUrlHost(rawUrl: string): string | null {
  const trimmed = rawUrl.trim();
  if (!trimmed) return null;
  const schemeIdx = trimmed.indexOf("://");
  const withoutScheme = schemeIdx >= 0 ? trimmed.slice(schemeIdx + 3) : trimmed;
  const authority = withoutScheme.split(/[/?#]/)[0]?.trim() ?? "";
  if (!authority) return null;
  const atIdx = authority.lastIndexOf("@");
  const hostPort = atIdx >= 0 ? authority.slice(atIdx + 1) : authority;
  const host = hostPort.startsWith("[")
    ? hostPort.split("]")[0]
    : hostPort.split(":")[0];
  const normalized = host.trim().replace(/\.+$/, "").toLowerCase();
  return normalized || null;
}

/** 按官方按量域名白名单匹配当前 Base URL 对应的余额能力声明 */
export function findBalanceCapabilityForUrl(
  baseUrl: string,
  presets: ProviderPreset[],
): { preset: ProviderPreset; capability: ProviderBalanceCapability } | null {
  const host = extractUrlHost(baseUrl);
  if (!host || presets.length === 0) return null;
  for (const preset of presets) {
    const cap = preset.balanceCapability;
    if (!cap || !Array.isArray(cap.allowedHosts)) continue;
    if (cap.allowedHosts.some((allowed) => allowed.trim().toLowerCase() === host)) {
      return { preset, capability: cap };
    }
  }
  return null;
}

/** 常用货币符号映射表 */
const CURRENCY_SYMBOLS: Record<string, string> = {
  CNY: "¥",
  RMB: "¥",
  USD: "$",
  EUR: "€",
  GBP: "£",
  JPY: "¥",
  HKD: "HK$",
};

/**
 * 将金额与币种格式化为易读字符串（如 `¥49.59` / `$12.50`）。
 * 极小正余额（0 < amount < 0.01）保留 4 位小数，避免被四舍五入误读成 0.00。
 */
export function formatCurrencyAmount(amount: number, currency: string): string {
  const code = (currency || "CNY").trim().toUpperCase();
  const safeAmount = Number.isFinite(amount) ? amount : 0;
  const abs = Math.abs(safeAmount);
  const digits = abs > 0 && abs < 0.01 ? 4 : 2;
  const formattedNumber = safeAmount.toFixed(digits);
  const symbol = CURRENCY_SYMBOLS[code];
  if (symbol) {
    return safeAmount < 0 ? `-${symbol}${Math.abs(safeAmount).toFixed(digits)}` : `${symbol}${formattedNumber}`;
  }
  return `${code} ${formattedNumber}`;
}

/** 判断查询状态是否属于可重试的异常态（区别于正常不可用/未开启/不支持） */
export function isBalanceErrorStatus(status: BalanceQueryStatus | null | undefined): boolean {
  return (
    status === "auth_error" ||
    status === "rate_limited" ||
    status === "network_error" ||
    status === "parse_error"
  );
}

/** 根据余额快照推导视觉警戒等级 */
export function resolveBalanceLevel(snapshot: ProviderBalanceSnapshot | null): BalanceLevel {
  if (!snapshot || isBalanceErrorStatus(snapshot.status)) {
    return "error";
  }
  if (snapshot.status !== "ok") {
    return "normal";
  }
  const total = snapshot.primary?.totalAvailable ?? 0;
  if (snapshot.isAvailable === false || total <= 0) {
    return "depleted";
  }
  if (total < LOW_BALANCE_THRESHOLD) {
    return "low";
  }
  return "normal";
}

export interface UseActiveProfileBalanceOptions {
  /** 当前激活的模型预设 */
  activeProfile: ComputedRef<ModelProfile | null>;
  /** 全局总开关（来自 UiPreferences.showProviderBalance） */
  globalEnabled: ComputedRef<boolean>;
  /** 当前会话是否正在运行 Agent（用于感知单轮结束自动刷新） */
  isRunning: ComputedRef<boolean>;
}

/**
 * 聊天输入栏遥测条专用：跟踪当前激活预设的官方余额。
 *
 * 触发策略：
 * 1. 激活预设或开关变化时按缓存优先拉取；
 * 2. 一轮 Agent 执行从 RUNNING 落回空闲后延迟 900ms 静默强制刷新；
 * 3. 用户点击遥测条余额或浮层刷新按钮时立即强制刷新。
 */
export function useActiveProfileBalance(options: UseActiveProfileBalanceOptions) {
  const snapshot = ref<ProviderBalanceSnapshot | null>(null);
  const loading = ref(false);
  let requestSeq = 0;
  let postTurnTimer: ReturnType<typeof setTimeout> | null = null;
  let disposed = false;

  /** 单预设开关缺省视为 true（兼容历史未落盘该字段的旧对象） */
  const effectiveEnabled = computed(() => {
    const profile = options.activeProfile.value;
    if (!options.globalEnabled.value || !profile) return false;
    return profile.config.balanceQueryEnabled !== false;
  });

  const clearPostTurnTimer = () => {
    if (postTurnTimer !== null) {
      clearTimeout(postTurnTimer);
      postTurnTimer = null;
    }
  };

  const fetchBalance = async (forceRefresh = false): Promise<ProviderBalanceSnapshot | null> => {
    const profile = options.activeProfile.value;
    if (!effectiveEnabled.value || !profile) {
      requestSeq += 1;
      snapshot.value = null;
      loading.value = false;
      return null;
    }

    const seq = ++requestSeq;
    loading.value = true;
    try {
      const res = await getProfileBalance(profile.id, forceRefresh);
      if (disposed || seq !== requestSeq) return null;
      if (res && typeof res === "object" && "status" in res) {
        snapshot.value = res;
        return res;
      }
      snapshot.value = null;
      return null;
    } catch {
      if (disposed || seq !== requestSeq) return null;
      // 非 Tauri 预览或 IPC 异常时静默保底，不干扰主对话输入
      return snapshot.value;
    } finally {
      if (!disposed && seq === requestSeq) {
        loading.value = false;
      }
    }
  };

  /** 遥测条是否应当渲染余额微标（仅成功或可重试错误态显示；不支持/未启用/无 Key 完全隐藏） */
  const shouldShowInBar = computed(() => {
    if (!effectiveEnabled.value || !snapshot.value) return false;
    return snapshot.value.status === "ok" || isBalanceErrorStatus(snapshot.value.status);
  });

  const balanceLevel = computed<BalanceLevel>(() => resolveBalanceLevel(snapshot.value));

  const primaryBalanceText = computed(() => {
    const primary = snapshot.value?.primary;
    if (!primary || snapshot.value?.status !== "ok") return "";
    return formatCurrencyAmount(primary.totalAvailable, primary.currency);
  });

  // 监听激活预设的核心连接信息及双层开关：变更时立刻对齐（优先命中后端 60s 缓存）
  watch(
    () => {
      const p = options.activeProfile.value;
      return [
        options.globalEnabled.value,
        p?.id ?? "",
        p?.config.baseUrl ?? "",
        p?.config.apiKey ?? "",
        p?.config.balanceQueryEnabled !== false,
      ] as const;
    },
    () => {
      clearPostTurnTimer();
      if (!effectiveEnabled.value) {
        requestSeq += 1;
        snapshot.value = null;
        loading.value = false;
        return;
      }
      void fetchBalance(false);
    },
    { immediate: true },
  );

  // 单轮 Agent 运行结束（true -> false）后延迟静默刷新一次余额，反映刚产生的调用扣费
  watch(
    () => options.isRunning.value,
    (running, prevRunning) => {
      if (prevRunning === true && running === false && effectiveEnabled.value) {
        // 已知不支持的厂商无需在每轮结束重复调用 IPC
        if (snapshot.value?.status === "unsupported" || snapshot.value?.status === "missing_key") {
          return;
        }
        clearPostTurnTimer();
        postTurnTimer = setTimeout(() => {
          postTurnTimer = null;
          if (!disposed && effectiveEnabled.value) {
            void fetchBalance(true);
          }
        }, POST_TURN_REFRESH_DELAY_MS);
      }
    },
  );

  onBeforeUnmount(() => {
    disposed = true;
    clearPostTurnTimer();
  });

  return {
    snapshot,
    loading,
    effectiveEnabled,
    shouldShowInBar,
    balanceLevel,
    primaryBalanceText,
    refreshBalance: (forceRefresh = true) => fetchBalance(forceRefresh),
  };
}

export interface UseDraftProfileBalanceOptions {
  /** 当前设置页正在编辑的预设草稿 */
  editingProfile: ComputedRef<ModelProfile | undefined>;
  /** 厂商预设目录（提供官方余额白名单声明） */
  presets: Ref<ProviderPreset[]>;
  /** 全局总开关（来自 UiPreferences.showProviderBalance） */
  globalEnabled: ComputedRef<boolean>;
  /** 设置页当前是否处于打开且停留在模型预设页签状态 */
  active: ComputedRef<boolean>;
}

/**
 * 设置页「模型预设」单预设卡片专用：支持已保存预设与尚未落盘草稿的实时余额查看。
 */
export function useDraftProfileBalance(options: UseDraftProfileBalanceOptions) {
  const snapshot = ref<ProviderBalanceSnapshot | null>(null);
  const loading = ref(false);
  let requestSeq = 0;
  let disposed = false;

  const matchedBalanceTarget = computed(() => {
    const baseUrl = options.editingProfile.value?.config.baseUrl ?? "";
    return findBalanceCapabilityForUrl(baseUrl, options.presets.value);
  });

  const isSupported = computed(() => matchedBalanceTarget.value !== null);

  const profileEnabled = computed(() => {
    const profile = options.editingProfile.value;
    return profile ? profile.config.balanceQueryEnabled !== false : true;
  });

  const canQuery = computed(() => {
    const profile = options.editingProfile.value;
    if (!profile) return false;
    return (
      options.globalEnabled.value &&
      profileEnabled.value &&
      isSupported.value &&
      Boolean(profile.config.apiKey?.trim())
    );
  });

  const balanceLevel = computed<BalanceLevel>(() => resolveBalanceLevel(snapshot.value));

  const queryNow = async (forceRefresh = false): Promise<ProviderBalanceSnapshot | null> => {
    const profile = options.editingProfile.value;
    if (!profile || !options.globalEnabled.value || !profileEnabled.value || !isSupported.value) {
      requestSeq += 1;
      snapshot.value = null;
      loading.value = false;
      return null;
    }

    const apiKey = profile.config.apiKey?.trim() ?? "";
    if (!apiKey) {
      requestSeq += 1;
      snapshot.value = null;
      loading.value = false;
      return null;
    }

    const seq = ++requestSeq;
    loading.value = true;
    try {
      const res = await queryDraftBalance(profile.config.baseUrl, apiKey, forceRefresh);
      if (disposed || seq !== requestSeq) return null;
      if (res && typeof res === "object" && "status" in res) {
        snapshot.value = res;
        return res;
      }
      snapshot.value = null;
      return null;
    } catch {
      if (disposed || seq !== requestSeq) return null;
      return snapshot.value;
    } finally {
      if (!disposed && seq === requestSeq) {
        loading.value = false;
      }
    }
  };

  // 切换选中预设、进入页签、套用厂商模板或开关变化时自动加载（优先命中后端 60s 缓存）；
  // 刻意不监听 apiKey 逐字输入，避免用户粘贴/修改 Key 途中高频发请求，改由手动点击刷新触发
  watch(
    () => [
      options.active.value,
      options.editingProfile.value?.id ?? "",
      matchedBalanceTarget.value?.preset.id ?? "",
      options.globalEnabled.value,
      profileEnabled.value,
    ] as const,
    ([isActive]) => {
      if (!isActive || !canQuery.value) {
        requestSeq += 1;
        snapshot.value = null;
        loading.value = false;
        return;
      }
      void queryNow(false);
    },
    { immediate: true },
  );

  // 当用户清空当前草稿的 API Key 时，顺手清理旧余额展示避免误导
  watch(
    () => options.editingProfile.value?.config.apiKey?.trim() ?? "",
    (key) => {
      if (!key) {
        requestSeq += 1;
        snapshot.value = null;
        loading.value = false;
      }
    },
  );

  onBeforeUnmount(() => {
    disposed = true;
  });

  return {
    snapshot,
    loading,
    matchedBalanceTarget,
    isSupported,
    profileEnabled,
    canQuery,
    balanceLevel,
    refreshNow: () => queryNow(true),
  };
}
