// @vitest-environment happy-dom
/**
 * ModelSelectorMenu.vue 组件测试
 *
 * 覆盖核心行为与架构约定：
 * 1. 触发器以双色无框排版展示预设名与注册表原文思考强度（不改写厂商原文）
 * 2. 主菜单单行渲染、活跃项单色对勾、仅存在可配置子菜单的模型显示右箭头
 * 3. 右侧级联子菜单以竖向单选列表原样渲染厂商思考强度与上下文窗口档位
 * 4. 底部「管理模型预设」快捷入口与 Escape 关闭事件
 */
import { afterEach, describe, expect, it } from "vitest";
import { mount, type VueWrapper } from "@vue/test-utils";
import ModelSelectorMenu from "../ModelSelectorMenu.vue";
import { createTestPlugins } from "../../../test-utils/componentTestHelper";
import type { ProfileMenuRowMeta } from "../../../composables/input/useProfileSwitcher";
import type { ModelProfile } from "../../../types";

function makeProfile(id: string, name: string, mainModel: string): ModelProfile {
  return {
    id,
    name,
    config: {
      apiKey: "k",
      baseUrl: "https://example.com",
      mainModel,
      utilityModel: mainModel,
      apiFormat: "openai",
      reflectionMode: "smart",
      maxTokens: 0,
      temperature: null,
      thinkingEffort: null,
      balanceQueryEnabled: true,
    },
  };
}

describe("ModelSelectorMenu.vue", () => {
  const wrappers: VueWrapper[] = [];

  afterEach(() => {
    while (wrappers.length > 0) {
      wrappers.pop()?.unmount();
    }
  });

  const profiles = [
    makeProfile("p1", "Claude Sonnet 5", "claude-sonnet-5"),
    makeProfile("p2", "轻量对话", "gpt-4o-mini"),
  ];

  const metaMap: Record<string, ProfileMenuRowMeta> = {
    p1: {
      secondaryText: "xhigh",
      pillText: "1M",
      pillKind: "neutral",
      hasSubmenu: true,
      tooltip: "claude-sonnet-5 · 1M",
    },
    p2: {
      secondaryText: "gpt-4o-mini",
      pillText: "128K",
      pillKind: "neutral",
      hasSubmenu: false,
      tooltip: "gpt-4o-mini · 128K",
    },
  };

  function mountMenu(overrides: Record<string, unknown> = {}) {
    const { plugins } = createTestPlugins();
    const wrapper = mount(ModelSelectorMenu, {
      global: { plugins },
      props: {
        open: true,
        profiles,
        activeProfileId: "p1",
        activeBadge: "xhigh",
        hoveredProfile: profiles[0],
        hoveredProfileId: "p1",
        hoveredContextWindowOptions: [
          { value: 200_000, label: "200K" },
          { value: null, label: "1M" },
        ],
        hoveredContextWindowLabel: "1M",
        hoveredThinkingEffortValues: ["low", "medium", "high", "xhigh"],
        isHoveredActiveProfile: true,
        hasHoveredSubmenuContent: true,
        isThinkingActive: true,
        isThinkingForced: false,
        getProfileRowMeta: (p: ModelProfile) => metaMap[p.id],
        isHoveredContextActive: (val: number | null) => val === null,
        isHoveredEffortActive: (level: string | null) => level === "xhigh",
        ...overrides,
      },
    });
    wrappers.push(wrapper);
    return wrapper;
  }

  it("触发器与主菜单原样展示注册表思考强度原文，且仅无可配置项的模型隐藏右箭头", () => {
    const wrapper = mountMenu();

    // 触发器双色排版：厂商头像 + 主预设名 + 原文档位 xhigh
    expect(wrapper.find(".profile-btn .provider-avatar.brand-anthropic").exists()).toBe(true);
    expect(wrapper.find(".trigger-name").text()).toBe("Claude Sonnet 5");
    expect(wrapper.find(".trigger-sub").text()).toBe("xhigh");

    const rows = wrapper.findAll(".model-menu-row");
    expect(rows).toHaveLength(2);
    expect(rows[0].find(".provider-avatar.brand-anthropic").exists()).toBe(true);
    expect(rows[1].find(".provider-avatar.brand-openai").exists()).toBe(true);

    // 第 1 项活跃且有子菜单：展示对勾与右箭头
    expect(rows[0].classes()).toContain("active");
    expect(rows[0].find(".model-row-secondary").text()).toBe("xhigh");
    expect(rows[0].find(".model-row-pill").text()).toBe("1M");
    expect(rows[0].find(".row-check-icon").exists()).toBe(true);
    expect(rows[0].find(".row-chevron-icon").exists()).toBe(true);

    // 第 2 项非活跃且无子菜单：不显示对勾也不显示多余的右箭头
    expect(rows[1].find(".model-row-secondary").text()).toBe("gpt-4o-mini");
    expect(rows[1].find(".row-check-icon").exists()).toBe(false);
    expect(rows[1].find(".row-chevron-icon").exists()).toBe(false);
  });

  it("右侧级联子菜单原样渲染厂商思考强度与上下文档位，并正确触发选择事件", async () => {
    const wrapper = mountMenu();

    const submenu = wrapper.find(".model-submenu-card");
    expect(submenu.exists()).toBe(true);

    const labels = submenu.findAll(".submenu-option-label").map((n) => n.text());
    // 5 个思考强度项（默认 + 4 个厂商原文）+ 2 个上下文窗口项
    expect(labels).toEqual(["默认", "low", "medium", "high", "xhigh", "200K", "1M"]);

    const optionButtons = submenu.findAll(".submenu-option-row");
    // 点击 medium
    await optionButtons[2].trigger("click");
    expect(wrapper.emitted("select-thinking-effort")?.[0]).toEqual(["medium"]);

    // 点击 200K
    await optionButtons[5].trigger("click");
    expect(wrapper.emitted("select-context-window")?.[0]).toEqual([200_000]);
  });

  it("点击底部预设管理入口与按 Escape 正确抛出对应事件", async () => {
    const wrapper = mountMenu();

    const footerBtns = wrapper.findAll(".model-footer-row");
    expect(footerBtns).toHaveLength(1);

    await footerBtns[0].trigger("click");
    expect(wrapper.emitted("open-presets")).toHaveLength(1);

    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    expect(wrapper.emitted("close")).toHaveLength(1);
  });

  it("悬停思考强度与上下文窗口的说明图标时立即展示自定义提示浮层", async () => {
    const wrapper = mountMenu();
    const anchors = wrapper.findAll(".submenu-info-anchor");
    expect(anchors).toHaveLength(2);
    expect(wrapper.find(".submenu-info-tooltip").exists()).toBe(false);

    await anchors[0].trigger("mouseenter");
    expect(wrapper.find(".submenu-info-tooltip").text()).toContain("厂商原文");

    await anchors[0].trigger("mouseleave");
    expect(wrapper.find(".submenu-info-tooltip").exists()).toBe(false);

    await anchors[1].trigger("mouseenter");
    expect(wrapper.find(".submenu-info-tooltip").text()).toContain("上下文窗口");
  });
});
