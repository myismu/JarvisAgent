// @vitest-environment happy-dom
/**
 * # PromptsTab.test.ts — 设置页「提示词」双语管理组件单测
 *
 * 验证系统提示词语言三段切换器（跟随界面 / 中文 / English）与前后端命令交互：
 * 1. 默认 `auto` 模式下根据 `locale` 自动解析生效语言（`zh-CN` -> `zh`），正确向 `list_prompts` 与 `get_prompt_detail` 透传 `lang`
 * 2. 手动切到 `English` 后立即刷新列表、详情内容与路径前缀（`en/base_p0.md`），并在预览弹窗透传 `lang: "en"`
 * 3. 编辑器存在未保存修改时切换语言，用户取消确认弹窗则中止切换并保留草稿
 *
 * ## Dependencies
 * - Internal: `../PromptsTab.vue`, `../../../test-utils/componentTestHelper`
 * - External: `vitest`, `@vue/test-utils`
 */
import { afterEach, describe, expect, it, vi } from "vitest";
import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { nextTick } from "vue";
import PromptsTab from "../PromptsTab.vue";
import { createTestPlugins } from "../../../test-utils/componentTestHelper";

const invokeMock = vi.fn(async (cmd: string, args?: Record<string, unknown>) => {
  if (cmd === "get_ui_preferences") {
    return {
      locale: "zh-CN",
      promptLanguage: "auto",
      agentAudience: "developer",
      agentWorkMode: "edit",
      agentApprovalMode: "request_approval",
    };
  }
  if (cmd === "save_ui_preferences") return null;
  if (cmd === "list_prompts") {
    const lang = String(args?.lang ?? "zh");
    return [
      {
        path: "custom_rules.md",
        displayName: "个人开发规范",
        description: "desc",
        category: "personal",
        goesIntoSystem: true,
        optional: true,
        customized: false,
        builtinState: "notApplicable",
        sizeChars: 0,
        isPlatformActive: false,
      },
      {
        path: "base_p0.md",
        displayName: "基础规则",
        description: "desc",
        category: "base",
        goesIntoSystem: true,
        optional: false,
        customized: lang === "zh",
        builtinState: lang === "zh" ? "upToDate" : "notCustomized",
        sizeChars: lang === "en" ? 2000 : 1800,
        isPlatformActive: false,
      },
    ];
  }
  if (cmd === "get_prompt_detail") {
    const path = String(args?.path ?? "");
    const lang = String(args?.lang ?? "zh");
    if (path === "custom_rules.md") {
      return {
        path,
        displayName: "个人开发规范",
        description: "desc",
        goesIntoSystem: true,
        optional: true,
        currentContent: "",
        embeddedContent: "",
        customized: false,
        builtinState: "notApplicable",
      };
    }
    return {
      path,
      displayName: "基础规则",
      description: "desc",
      goesIntoSystem: true,
      optional: false,
      currentContent: lang === "en" ? "You are Jarvis." : "你是 AI 管家贾维斯。",
      embeddedContent: lang === "en" ? "You are Jarvis." : "你是 AI 管家贾维斯。",
      customized: lang === "zh",
      builtinState: lang === "zh" ? "upToDate" : "notCustomized",
    };
  }
  if (cmd === "get_assembled_system_prompt") {
    const lang = String(args?.lang ?? "zh");
    return lang === "en" ? "## P0 · Critical Priority" : "## P0 · 最高优先级";
  }
  return null;
});

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...(args as [string, Record<string, unknown>?])),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn().mockResolvedValue(() => {}),
}));

describe("PromptsTab.vue", () => {
  const wrappers: VueWrapper[] = [];

  afterEach(() => {
    while (wrappers.length > 0) {
      wrappers.pop()?.unmount();
    }
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
    invokeMock.mockClear();
  });

  const mountTab = async () => {
    const { plugins } = createTestPlugins();
    const wrapper = mount(PromptsTab, {
      global: { plugins },
    });
    wrappers.push(wrapper);
    await flushPromises();
    await nextTick();
    return wrapper;
  };

  it("支持三段语言切换、未保存修改拦截，以及拼装预览透传当前生效语言", async () => {
    const wrapper = await mountTab();

    // 默认 auto + zh-CN 解析为 zh
    expect(invokeMock).toHaveBeenCalledWith("list_prompts", { lang: "zh" });

    // 选中 base_p0.md，展示中文内容与 zh/base_p0.md 路径
    const items = wrapper.findAll(".prompt-item");
    await items[1].trigger("click");
    await flushPromises();
    await nextTick();

    const textarea = wrapper.find(".editor-textarea");
    expect((textarea.element as HTMLTextAreaElement).value).toBe("你是 AI 管家贾维斯。");
    expect(wrapper.find(".editor-sub .mono").text()).toBe("zh/base_p0.md");

    // 编辑产生未保存改动后点击「English」：若用户取消 confirm，应中止切换并保留草稿
    const confirmSpy = vi.fn().mockReturnValue(false);
    vi.stubGlobal("confirm", confirmSpy);
    await textarea.setValue("未保存的中文草稿");
    await textarea.trigger("input");
    await nextTick();

    const langBtns = wrapper.findAll(".prompt-lang-btn");
    expect(langBtns).toHaveLength(3);
    await langBtns[2].trigger("click");
    await flushPromises();
    expect(confirmSpy).toHaveBeenCalledTimes(1);
    expect((textarea.element as HTMLTextAreaElement).value).toBe("未保存的中文草稿");

    // 用户同意放弃草稿并切到 English：应携带 lang="en" 重载列表与详情
    confirmSpy.mockReturnValue(true);
    await langBtns[2].trigger("click");
    await flushPromises();
    await nextTick();

    expect(invokeMock).toHaveBeenCalledWith("list_prompts", { lang: "en" });
    expect(invokeMock).toHaveBeenCalledWith("get_prompt_detail", {
      path: "base_p0.md",
      lang: "en",
    });
    expect(
      (wrapper.find(".editor-textarea").element as HTMLTextAreaElement).value,
    ).toBe("You are Jarvis.");
    expect(wrapper.find(".editor-sub .mono").text()).toBe("en/base_p0.md");

    // 打开拼装预览弹窗：应透传 lang="en" 并渲染英文预览
    await wrapper.find(".preview-entry-btn").trigger("click");
    await flushPromises();
    await nextTick();
    expect(invokeMock).toHaveBeenCalledWith(
      "get_assembled_system_prompt",
      expect.objectContaining({ target: "main", lang: "en" }),
    );
    expect(wrapper.find(".preview-body").text()).toContain("## P0 · Critical Priority");
  });
});
