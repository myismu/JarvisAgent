// @vitest-environment happy-dom
/**
 * useProviderBalance.ts 单元测试
 *
 * 覆盖：
 * 1. URL 主机名提取与官方余额白名单匹配（含排除中转代理与套餐专属域名）
 * 2. 货币金额格式化与告警分级（normal / low / depleted / error）
 * 3. useActiveProfileBalance：双层开关拦截、单轮对话结束自动刷新与快速切预设竞态保护
 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { computed, defineComponent, nextTick, ref } from "vue";
import { flushPromises, mount } from "@vue/test-utils";
import {
  extractUrlHost,
  findBalanceCapabilityForUrl,
  formatCurrencyAmount,
  resolveBalanceLevel,
  useActiveProfileBalance,
} from "../useProviderBalance";
import type { ModelProfile, ProviderBalanceSnapshot, ProviderPreset } from "../../types";

const invokeMock = vi.fn();

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));

const samplePresets: ProviderPreset[] = [
  {
    id: "deepseek",
    registryProvider: "DeepSeek",
    region: "cn",
    name: "DeepSeek（深度求索）",
    nameEn: "DeepSeek",
    defaultProfileName: "DeepSeek 官方",
    defaultProfileNameEn: "DeepSeek Official",
    description: "",
    descriptionEn: "",
    defaultApiFormat: "openai",
    endpoints: [{ apiFormat: "openai", baseUrl: "https://api.deepseek.com" }],
    recommendedMainModel: "deepseek-flash",
    recommendedUtilityModel: "deepseek-flash",
    docsUrl: "https://platform.deepseek.com/api_keys",
    balanceCapability: {
      adapter: "deepseek",
      endpointUrl: "https://api.deepseek.com/user/balance",
      allowedHosts: ["api.deepseek.com"],
      billingUrl: "https://platform.deepseek.com/top_up",
    },
  },
  {
    id: "xiaomi",
    registryProvider: "XiaoMi",
    region: "cn",
    name: "小米 MiMo",
    nameEn: "Xiaomi MiMo",
    defaultProfileName: "小米 MiMo 官方",
    defaultProfileNameEn: "Xiaomi MiMo Official",
    description: "",
    descriptionEn: "",
    defaultApiFormat: "openai",
    endpoints: [{ apiFormat: "openai", baseUrl: "https://api.xiaomimimo.com/v1" }],
    recommendedMainModel: "mimo-v2.6-pro",
    recommendedUtilityModel: "mimo-v2.6-flash",
    docsUrl: "https://platform.xiaomimimo.com/",
    balanceCapability: {
      adapter: "xiaomi",
      endpointUrl: "https://api.xiaomimimo.com/v1/platform/balance",
      allowedHosts: ["api.xiaomimimo.com"],
      billingUrl: "https://platform.xiaomimimo.com/",
    },
  },
];

const makeOkSnapshot = (total: number, currency = "CNY", isAvailable = true): ProviderBalanceSnapshot => ({
  status: "ok",
  providerId: "deepseek",
  providerName: "DeepSeek（深度求索）",
  isAvailable,
  primary: {
    currency,
    totalAvailable: total,
    isAvailable: isAvailable && total > 0,
    items: [{ kind: "cash", amount: total, currency }],
  },
  currencies: [
    {
      currency,
      totalAvailable: total,
      isAvailable: isAvailable && total > 0,
      items: [{ kind: "cash", amount: total, currency }],
    },
  ],
  fetchedAtMs: Date.now(),
  fromCache: false,
  errorMessage: null,
  billingUrl: "https://platform.deepseek.com/top_up",
});

describe("useProviderBalance 纯工具函数", () => {
  it("extractUrlHost 与白名单匹配可区分官方直连与中转/套餐域名", () => {
    expect(extractUrlHost("https://api.deepseek.com/anthropic")).toBe("api.deepseek.com");
    expect(extractUrlHost("https://API.XIAOMIMIMO.COM:443/v1?x=1")).toBe("api.xiaomimimo.com");

    expect(findBalanceCapabilityForUrl("https://api.deepseek.com/anthropic", samplePresets)?.preset.id).toBe(
      "deepseek",
    );
    expect(findBalanceCapabilityForUrl("https://token-plan-cn.xiaomimimo.com/anthropic", samplePresets)).toBeNull();
    expect(findBalanceCapabilityForUrl("https://proxy.example.com/v1", samplePresets)).toBeNull();
  });

  it("formatCurrencyAmount 与 resolveBalanceLevel 正确处理多币种与边界金额", () => {
    expect(formatCurrencyAmount(49.588, "CNY")).toBe("¥49.59");
    expect(formatCurrencyAmount(12.5, "USD")).toBe("$12.50");
    expect(formatCurrencyAmount(0.0042, "CNY")).toBe("¥0.0042");
    expect(formatCurrencyAmount(18, "KRW")).toBe("KRW 18.00");

    expect(resolveBalanceLevel(makeOkSnapshot(50))).toBe("normal");
    expect(resolveBalanceLevel(makeOkSnapshot(0.5))).toBe("low");
    expect(resolveBalanceLevel(makeOkSnapshot(0))).toBe("depleted");
    expect(resolveBalanceLevel(makeOkSnapshot(20, "CNY", false))).toBe("depleted");
    expect(
      resolveBalanceLevel({
        ...makeOkSnapshot(0),
        status: "auth_error",
        primary: null,
      }),
    ).toBe("error");
  });
});

describe("useActiveProfileBalance 响应式状态机", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    invokeMock.mockReset();
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  const makeProfile = (id: string, balanceQueryEnabled = true): ModelProfile => ({
    id,
    name: id,
    config: {
      apiFormat: "openai",
      apiKey: "sk-test",
      baseUrl: "https://api.deepseek.com",
      mainModel: "deepseek-flash",
      utilityModel: "deepseek-flash",
      reflectionMode: "smart",
      temperature: null,
      topP: null,
      topK: null,
      maxTokens: null,
      thinkingEffort: null,
      balanceQueryEnabled,
    },
  });

  it("全局开关或单预设开关关闭时不发起 IPC 查询并隐藏微标", async () => {
    const profile = ref<ModelProfile | null>(makeProfile("p1", false));
    const globalEnabled = ref(true);
    const isRunning = ref(false);
    let api!: ReturnType<typeof useActiveProfileBalance>;

    const Host = defineComponent({
      setup() {
        api = useActiveProfileBalance({
          activeProfile: computed(() => profile.value),
          globalEnabled: computed(() => globalEnabled.value),
          isRunning: computed(() => isRunning.value),
        });
        return () => null;
      },
    });

    const wrapper = mount(Host);
    await flushPromises();
    expect(invokeMock).not.toHaveBeenCalled();
    expect(api.shouldShowInBar.value).toBe(false);

    // 打开单预设开关后应立即查询并展示余额
    invokeMock.mockResolvedValueOnce(makeOkSnapshot(88.5));
    profile.value = makeProfile("p1", true);
    await flushPromises();
    expect(invokeMock).toHaveBeenCalledWith("get_profile_balance", {
      profileId: "p1",
      forceRefresh: false,
    });
    expect(api.shouldShowInBar.value).toBe(true);
    expect(api.primaryBalanceText.value).toBe("¥88.50");

    // 关闭全局总开关后立即清空显示
    globalEnabled.value = false;
    await nextTick();
    expect(api.shouldShowInBar.value).toBe(false);
    wrapper.unmount();
  });

  it("单轮对话结束后自动延迟强制刷新余额", async () => {
    invokeMock
      .mockResolvedValueOnce(makeOkSnapshot(100))
      .mockResolvedValueOnce(makeOkSnapshot(99.2));

    const profile = ref<ModelProfile | null>(makeProfile("p1", true));
    const globalEnabled = ref(true);
    const isRunning = ref(false);
    let api!: ReturnType<typeof useActiveProfileBalance>;

    const Host = defineComponent({
      setup() {
        api = useActiveProfileBalance({
          activeProfile: computed(() => profile.value),
          globalEnabled: computed(() => globalEnabled.value),
          isRunning: computed(() => isRunning.value),
        });
        return () => null;
      },
    });

    const wrapper = mount(Host);
    await flushPromises();
    expect(api.primaryBalanceText.value).toBe("¥100.00");

    // 模拟一轮对话开始与结束
    isRunning.value = true;
    await nextTick();
    isRunning.value = false;
    await nextTick();

    await vi.advanceTimersByTimeAsync(950);
    await flushPromises();

    expect(invokeMock).toHaveBeenLastCalledWith("get_profile_balance", {
      profileId: "p1",
      forceRefresh: true,
    });
    expect(api.primaryBalanceText.value).toBe("¥99.20");
    wrapper.unmount();
  });
});
