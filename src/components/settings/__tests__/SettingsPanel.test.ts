// @vitest-environment happy-dom
/**
 * SettingsPanel.vue 组件测试
 *
 * 重点验证设置面板的高频交互、中国主流厂商预设建档与配置保存链路：
 * 1. modelValue=false 时不渲染弹窗；modelValue=true 时渲染八页签导航，点击关闭触发 update:modelValue(false)
 * 2. 切到“模型预设”页签可复制与保存预设并调用 save_config_cmd
 * 3. 点击“+”弹出厂商预设选择器，选择 DeepSeek / Kimi 自动填充官方端点与推荐模型；切换协议自动联动 Base URL，但不覆盖自定义代理地址
 * 4. 模型组合框自动过滤 retired 退役模型、按当前厂商置顶，且仅预览厂商模板未填 API Key 时关闭弹窗不阻断
 */
import { afterEach, describe, expect, it, vi } from "vitest";
import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { nextTick } from "vue";
import SettingsPanel from "../SettingsPanel.vue";
import { createTestPlugins } from "../../../test-utils/componentTestHelper";

const mockProviderPresets = [
  {
    id: "deepseek",
    registryProvider: "DeepSeek",
    region: "cn",
    name: "DeepSeek（深度求索）",
    nameEn: "DeepSeek",
    defaultProfileName: "DeepSeek 官方",
    defaultProfileNameEn: "DeepSeek Official",
    description: "1M 上下文、384K 输出与深度思考",
    descriptionEn: "1M context and deep reasoning",
    defaultApiFormat: "openai",
    endpoints: [
      { apiFormat: "openai", baseUrl: "https://api.deepseek.com" },
      { apiFormat: "anthropic", baseUrl: "https://api.deepseek.com/anthropic" },
    ],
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
    id: "moonshot",
    registryProvider: "Moonshot",
    region: "cn",
    name: "Kimi（月之暗面）",
    nameEn: "Kimi (Moonshot)",
    defaultProfileName: "Kimi 官方",
    defaultProfileNameEn: "Kimi Official",
    description: "Kimi K3.1 旗舰 1M 原生多模态",
    descriptionEn: "Kimi K3.1 1M native multimodal",
    defaultApiFormat: "openai",
    endpoints: [
      { apiFormat: "openai", baseUrl: "https://api.moonshot.cn/v1" },
      {
        apiFormat: "anthropic",
        baseUrl: "https://api.moonshot.cn/anthropic",
        note: "如使用 Kimi Code 订阅套餐，请将 Base URL 改为 https://api.kimi.com/coding",
        noteEn: "For Kimi Code plans, use https://api.kimi.com/coding",
      },
    ],
    recommendedMainModel: "kimi-k3.1-pro",
    recommendedUtilityModel: "kimi-k3.1-pro-highspeed",
    docsUrl: "https://platform.moonshot.cn/console/api-keys",
  },
];

const mockModelRegistry = [
  {
    id: "deepseek-flash",
    provider: "DeepSeek",
    displayName: "DeepSeek Flash (V4.1-Flash)",
    apiFormat: "openai",
    capabilities: {
      streaming: true,
      thinking: true,
      temperature: false,
      vision: true,
      maxTokens: 384000,
      maxContextTokens: 1000000,
      contextWindowTiers: [],
      notes: "",
      thinkingForced: true,
      thinkingEffortValues: ["low", "high", "max"],
      status: "active",
    },
  },
  {
    id: "deepseek-v4-pro",
    provider: "DeepSeek",
    displayName: "DeepSeek V4 Pro",
    apiFormat: "openai",
    capabilities: {
      streaming: true,
      thinking: true,
      temperature: false,
      vision: false,
      maxTokens: 384000,
      maxContextTokens: 1000000,
      contextWindowTiers: [],
      notes: "",
      thinkingForced: true,
      thinkingEffortValues: ["low", "high", "max"],
      status: "active",
    },
  },
  {
    id: "deepseek-chat",
    provider: "DeepSeek",
    displayName: "DeepSeek V3 Chat (旧)",
    apiFormat: "openai",
    capabilities: {
      streaming: true,
      thinking: false,
      temperature: true,
      vision: false,
      maxTokens: 8192,
      maxContextTokens: 128000,
      contextWindowTiers: [],
      notes: "",
      thinkingForced: false,
      thinkingEffortValues: [],
      status: "retired",
      statusNote: "已退役",
    },
  },
  {
    id: "kimi-k3.1-pro",
    provider: "Moonshot",
    displayName: "Kimi K3.1 Pro",
    apiFormat: "openai",
    capabilities: {
      streaming: true,
      thinking: true,
      temperature: false,
      vision: true,
      maxTokens: 131072,
      maxContextTokens: 1048576,
      contextWindowTiers: [],
      notes: "",
      thinkingForced: true,
      thinkingEffortValues: ["low", "high", "max"],
      status: "active",
    },
  },
];

const invokeMock = vi.fn(async (cmd: string, args?: Record<string, unknown>) => {
  if (cmd === "get_config") {
    return {
      activeProfileId: "p1",
      activeThinkingEffort: null,
      activeContextWindow: null,
      profiles: [
        {
          id: "p1",
          name: "主力预设",
          config: {
            apiKey: "sk-test",
            baseUrl: "https://api.example.com/v1",
            mainModel: "gpt-4o",
            utilityModel: "gpt-4o-mini",
            apiFormat: "openai",
            reflectionMode: "smart",
          },
        },
      ],
    };
  }
  if (cmd === "list_provider_presets") return mockProviderPresets;
  if (cmd === "list_model_registry") return mockModelRegistry;
  if (cmd === "get_model_capabilities") {
    const modelId = String(args?.modelId ?? "");
    const found = mockModelRegistry.find((m) => m.id === modelId);
    return found?.capabilities ?? null;
  }
  if (cmd === "save_config_cmd") return null;
  if (cmd === "query_draft_balance") {
    return {
      status: "ok",
      providerId: "deepseek",
      providerName: "DeepSeek（深度求索）",
      isAvailable: true,
      primary: {
        currency: "CNY",
        totalAvailable: 110.5,
        isAvailable: true,
        items: [
          { kind: "cash", amount: 100.5, currency: "CNY" },
          { kind: "granted", amount: 10, currency: "CNY" },
        ],
      },
      currencies: [
        {
          currency: "CNY",
          totalAvailable: 110.5,
          isAvailable: true,
          items: [
            { kind: "cash", amount: 100.5, currency: "CNY" },
            { kind: "granted", amount: 10, currency: "CNY" },
          ],
        },
      ],
      fetchedAtMs: Date.now(),
      fromCache: false,
      errorMessage: null,
      billingUrl: "https://platform.deepseek.com/top_up",
    };
  }
  return null;
});

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...(args as [string, Record<string, unknown>?])),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn().mockResolvedValue(() => {}),
}));

describe("SettingsPanel.vue", () => {
  const wrappers: VueWrapper[] = [];

  afterEach(() => {
    while (wrappers.length > 0) {
      wrappers.pop()?.unmount();
    }
    invokeMock.mockClear();
  });

  const mountSettings = async (modelValue: boolean) => {
    const { plugins } = createTestPlugins();
    const wrapper = mount(SettingsPanel, {
      props: { modelValue },
      global: {
        plugins,
        stubs: {
          GeneralTab: true,
          AppearanceTab: true,
          PromptsTab: true,
          ToolsPanel: true,
          LspTab: true,
          AccountTab: true,
          AboutTab: true,
          ConfirmModal: true,
        },
      },
    });
    wrappers.push(wrapper);
    await flushPromises();
    await nextTick();
    return wrapper;
  };

  const openPresetsTab = async () => {
    const wrapper = await mountSettings(false);
    await wrapper.setProps({ modelValue: true });
    await flushPromises();
    await nextTick();

    const navItems = wrapper.findAll(".sidebar-nav .nav-item");
    await navItems[2].trigger("click");
    await flushPromises();
    await nextTick();
    return wrapper;
  };

  it("modelValue=false 时不渲染；打开后展示八页签，点击关闭抛出 update:modelValue(false)", async () => {
    const hidden = await mountSettings(false);
    expect(hidden.find(".settings-overlay").exists()).toBe(false);

    const wrapper = await mountSettings(true);
    expect(wrapper.find(".settings-overlay").exists()).toBe(true);
    // 八页签：常规 / 外观 / 预设 / 提示词 / 工具 / 语言服务 / 账号 / 关于
    expect(wrapper.findAll(".sidebar-nav .nav-item")).toHaveLength(8);

    await wrapper.find(".close-btn").trigger("click");
    expect(wrapper.emitted("update:modelValue")).toEqual([[false]]);
  });

  it("切换到预设页签后可复制预设并调用 save_config_cmd 持久化", async () => {
    const wrapper = await openPresetsTab();

    expect(wrapper.findAll(".profile-list .profile-item")).toHaveLength(1);
    expect(wrapper.find(".sidebar-switch").exists()).toBe(false);

    await wrapper.find(".copy-btn").trigger("click");
    await flushPromises();
    await nextTick();
    expect(wrapper.findAll(".profile-list .profile-item")).toHaveLength(2);

    await wrapper.find(".save-btn").trigger("click");
    await flushPromises();

    const saveCalls = invokeMock.mock.calls.filter(([cmd]) => cmd === "save_config_cmd");
    expect(saveCalls.length).toBeGreaterThanOrEqual(1);
  });

  it("点击 + 弹出厂商预设选择器，选择 DeepSeek 自动填满端点与模型，且协议切换自动联动官方 Base URL", async () => {
    const wrapper = await openPresetsTab();

    // 点击左侧 + 应打开中国厂商预设选择器弹窗
    await wrapper.find(".add-btn").trigger("click");
    await nextTick();
    expect(wrapper.find(".picker-modal").exists()).toBe(true);
    expect(wrapper.findAll(".provider-card")).toHaveLength(2);

    // 选择 DeepSeek 卡片
    await wrapper.findAll(".provider-card")[0].trigger("click");
    await flushPromises();
    await nextTick();

    expect(wrapper.find(".picker-modal").exists()).toBe(false);
    expect(wrapper.findAll(".profile-list .profile-item")).toHaveLength(2);

    // 验证自动填充的 Base URL 与推荐模型，以及顶部宫格和左侧列表均渲染厂商官方头像
    const baseUrlInput = wrapper.find('input[placeholder="https://..."]');
    expect((baseUrlInput.element as HTMLInputElement).value).toBe("https://api.deepseek.com");
    const comboInputs = wrapper.findAll(".model-combo-input");
    expect((comboInputs[0].element as HTMLInputElement).value).toBe("deepseek-flash");
    expect((comboInputs[1].element as HTMLInputElement).value).toBe("deepseek-flash");
    expect(wrapper.findAll(".provider-tile")).toHaveLength(3);
    expect(wrapper.findAll(".provider-tile")[0].classes()).toContain("active");
    expect(wrapper.findAll(".profile-list .provider-avatar").length).toBe(2);

    // 切换 API 风格为 Anthropic 原生 -> Base URL 应自动联动为 DeepSeek Anthropic 官方地址
    const apiFormatSelect = wrapper.find("select.format-select");
    await apiFormatSelect.setValue("anthropic");
    await nextTick();
    expect((baseUrlInput.element as HTMLInputElement).value).toBe(
      "https://api.deepseek.com/anthropic",
    );

    // 在顶部厂商宫格直接点击 Kimi，应无缝套用 Kimi 端点与推荐模型且保留已填 API Key
    const apiKeyInput = wrapper.find('input[placeholder="sk-..."]');
    await apiKeyInput.setValue("sk-keep-me");
    await wrapper.findAll(".provider-tile")[1].trigger("click");
    await flushPromises();
    await nextTick();
    expect((baseUrlInput.element as HTMLInputElement).value).toBe(
      "https://api.moonshot.cn/anthropic",
    );
    expect((apiKeyInput.element as HTMLInputElement).value).toBe("sk-keep-me");
    expect((comboInputs[0].element as HTMLInputElement).value).toBe("kimi-k3.1-pro");

    // 点击「自定义」宫格应清空官方端点并保留 API Key，便于输入第三方代理
    await wrapper.find(".provider-tile.is-custom").trigger("click");
    await nextTick();
    expect((baseUrlInput.element as HTMLInputElement).value).toBe("");
    expect((apiKeyInput.element as HTMLInputElement).value).toBe("sk-keep-me");

    // 若用户改成第三方自定义代理 URL，再切协议不得覆盖用户的自定义地址
    await baseUrlInput.setValue("https://my-proxy.internal.company/v1");
    await apiFormatSelect.setValue("openai");
    await nextTick();
    expect((baseUrlInput.element as HTMLInputElement).value).toBe(
      "https://my-proxy.internal.company/v1",
    );
  });

  it("模型组合框应过滤 retired 退役模型，且仅预览模板未填 API Key 时可直接关闭弹窗", async () => {
    const wrapper = await openPresetsTab();

    // 打开选择器并选择 DeepSeek（API Key 为空）
    await wrapper.find(".add-btn").trigger("click");
    await nextTick();
    await wrapper.findAll(".provider-card")[0].trigger("click");
    await flushPromises();
    await nextTick();

    // 展开主模型下拉，验证在售模型可见、退役模型 deepseek-chat 被过滤
    await wrapper.find(".model-combo-toggle").trigger("mousedown");
    await nextTick();
    const optionIds = wrapper.findAll(".model-combo-option .option-id").map((el) => el.text());
    expect(optionIds).toContain("deepseek-flash");
    expect(optionIds).toContain("deepseek-v4-pro");
    expect(optionIds).not.toContain("deepseek-chat");

    // 选中 deepseek-v4-pro
    const v4Option = wrapper
      .findAll(".model-combo-option")
      .find((opt) => opt.text().includes("deepseek-v4-pro"));
    expect(v4Option).toBeDefined();
    await v4Option!.trigger("mousedown");
    await flushPromises();
    const mainCombo = wrapper.findAll(".model-combo-input")[0];
    expect((mainCombo.element as HTMLInputElement).value).toBe("deepseek-v4-pro");

    // 未填 API Key 直接点关闭：不应调用 save_config_cmd 报错卡死，应正常触发关闭
    await wrapper.find(".close-btn").trigger("click");
    await flushPromises();
    const saveCalls = invokeMock.mock.calls.filter(([cmd]) => cmd === "save_config_cmd");
    expect(saveCalls).toHaveLength(0);
    expect(wrapper.emitted("update:modelValue")).toEqual([[false]]);
  });

  it("预设列表支持全局平滑拖拽排序、实时兄弟让位与 Escape 取消，且仅更新草稿不自动落盘", async () => {
    const wrapper = await openPresetsTab();

    // 先复制两条，构造 3 条预设：主力预设 -> 主力预设 - 副本 -> 主力预设 - 副本 - 副本
    await wrapper.find(".copy-btn").trigger("click");
    await nextTick();
    await wrapper.findAll(".copy-btn")[1].trigger("click");
    await nextTick();

    const readNames = () => wrapper.findAll(".profile-item .profile-name").map((el) => el.text());
    const initialOrder = readNames();
    expect(initialOrder).toHaveLength(3);
    expect(wrapper.findAll(".profile-item .drag-grip")).toHaveLength(3);

    // 1. 从第 0 项按下左键并在 window 上向下拖动 80px（跨过两行），验证兄弟项实时让位且松手落位到末尾
    const firstItem = wrapper.findAll(".profile-item")[0];
    await firstItem.trigger("pointerdown", { button: 0, clientY: 100 });
    window.dispatchEvent(new PointerEvent("pointermove", { clientY: 180 }));
    await nextTick();

    expect(wrapper.find(".profile-list").classes()).toContain("is-sorting");
    expect(wrapper.findAll(".profile-item")[0].classes()).toContain("dragging");
    expect(wrapper.findAll(".profile-item")[1].attributes("style")).toContain("translate3d(0, -");

    window.dispatchEvent(new PointerEvent("pointerup", { clientY: 180 }));
    await nextTick();

    expect(wrapper.find(".profile-list").classes()).not.toContain("is-sorting");
    expect(readNames()).toEqual([initialOrder[1], initialOrder[2], initialOrder[0]]);
    // 拖拽仅更新草稿顺序，不自动调用 save_config_cmd
    expect(invokeMock.mock.calls.filter(([cmd]) => cmd === "save_config_cmd")).toHaveLength(0);

    // 2. 拖拽中途按 Escape 应立即取消并保持原顺序不变
    const orderBeforeCancel = readNames();
    await wrapper.findAll(".profile-item")[0].trigger("pointerdown", { button: 0, clientY: 100 });
    window.dispatchEvent(new PointerEvent("pointermove", { clientY: 150 }));
    await nextTick();
    expect(wrapper.find(".profile-list").classes()).toContain("is-sorting");

    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    await nextTick();
    expect(wrapper.find(".profile-list").classes()).not.toContain("is-sorting");
    expect(readNames()).toEqual(orderBeforeCancel);
  });

  it("主模型徽章不显示“已识别”，手动输入期间保旧换新且空输入保留槽位与输出上限不晃动", async () => {
    const wrapper = await openPresetsTab();

    // 1. 初始预设主模型 gpt-4o 未在 mockModelRegistry 中收录（后端返回 null），应准确显示“未知模型”
    const initialBadges = wrapper
      .findAll(".main-model-badges .badge")
      .map((el) => el.text().trim());
    expect(initialBadges).toEqual(["未知模型"]);

    // 2. 通过“+”选择 DeepSeek 预设（deepseek-flash 命中注册表），应直接展示能力徽章且不含“已识别”或“未知模型”
    await wrapper.find(".add-btn").trigger("click");
    await nextTick();
    await wrapper.findAll(".provider-card")[0].trigger("click");
    await flushPromises();
    await nextTick();

    const recognizedBadges = wrapper
      .findAll(".main-model-badges .badge")
      .map((el) => el.text().trim());
    expect(recognizedBadges).not.toContain("已识别");
    expect(recognizedBadges).not.toContain("未知模型");
    expect(recognizedBadges).toContain("深度思考");
    expect(recognizedBadges).toContain("多模态");
    expect(recognizedBadges).toContain("上下文 1M");
    expect(recognizedBadges).toContain("输出 384K");

    // 3. 非空打字防抖期间应保留已有徽章与「输出上限」原地不动（不闪灭、不塌陷）
    const mainCombo = wrapper.findAll(".model-combo-input")[0];
    await mainCombo.setValue("deepseek-flash1");
    await nextTick();
    expect(wrapper.findAll(".main-model-badges .badge").map((el) => el.text().trim())).toEqual(
      recognizedBadges,
    );
    expect(wrapper.text()).toContain("输出上限 (max_tokens)");

    // 4. 彻底清空输入时：清除徽章内容，但保留主模型徽章占位容器与「输出上限」常驻（0px 上下位移）
    await mainCombo.setValue("");
    await nextTick();
    expect(wrapper.find(".main-model-badges").exists()).toBe(true);
    expect(wrapper.findAll(".main-model-badges .badge")).toHaveLength(0);
    expect(wrapper.text()).toContain("输出上限 (max_tokens)");
  });

  it("新建尚未保存的空白或厂商预设点删除可直接移除；复制但未保存的预设确认后也能移除", async () => {
    const wrapper = await openPresetsTab();
    expect(wrapper.findAll(".profile-item")).toHaveLength(1);

    // 1. 新建 DeepSeek 模板预设（未填 API Key，未落盘）
    await wrapper.find(".add-btn").trigger("click");
    await nextTick();
    await wrapper.findAll(".provider-card")[0].trigger("click");
    await flushPromises();
    await nextTick();
    expect(wrapper.findAll(".profile-item")).toHaveLength(2);

    // 直接点击新建预设的删除按钮：应立即从列表中移除，不调用 save_config_cmd
    const deleteBtns = wrapper.findAll(".profile-item .delete-btn");
    await deleteBtns[1].trigger("click");
    await nextTick();
    expect(wrapper.findAll(".profile-item")).toHaveLength(1);
    expect(invokeMock.mock.calls.filter(([cmd]) => cmd === "save_config_cmd")).toHaveLength(0);

    // 2. 复制已有预设（带 API Key 但未保存）：点删除弹确认框，确认后应从草稿列表彻底移除
    await wrapper.find(".copy-btn").trigger("click");
    await nextTick();
    expect(wrapper.findAll(".profile-item")).toHaveLength(2);

    await wrapper.findAll(".profile-item .delete-btn")[1].trigger("click");
    await nextTick();
    const confirmModal = wrapper.findComponent({ name: "ConfirmModal" });
    expect(confirmModal.props("open")).toBe(true);
    confirmModal.vm.$emit("confirm");
    await flushPromises();
    await nextTick();

    expect(wrapper.findAll(".profile-item")).toHaveLength(1);
    expect(invokeMock.mock.calls.filter(([cmd]) => cmd === "save_config_cmd")).toHaveLength(0);
  });

  it("支持余额查询的官方预设在填入 API Key 后可手动刷新并展示余额明细", async () => {
    const wrapper = await openPresetsTab();

    // 通过“+”新建 DeepSeek 预设（默认未填 API Key）
    await wrapper.find(".add-btn").trigger("click");
    await nextTick();
    await wrapper.findAll(".provider-card")[0].trigger("click");
    await flushPromises();
    await nextTick();

    expect(wrapper.text()).toContain("填写上方 API Key 后");

    // 填入 API Key 后点击刷新按钮，应调用 query_draft_balance 并展示余额和明细
    const apiKeyInput = wrapper.find('input[placeholder="sk-..."]');
    await apiKeyInput.setValue("sk-deepseek-demo");
    await nextTick();

    const refreshBtn = wrapper.find(".balance-action-btn.primary");
    await refreshBtn.trigger("click");
    await flushPromises();
    await nextTick();

    expect(invokeMock).toHaveBeenCalledWith("query_draft_balance", {
      baseUrl: "https://api.deepseek.com",
      apiKey: "sk-deepseek-demo",
      forceRefresh: true,
    });
    expect(wrapper.find(".balance-amount").text()).toBe("¥110.50");
    expect(wrapper.text()).toContain("现金余额");
    expect(wrapper.text()).toContain("赠送余额");
  });
});
