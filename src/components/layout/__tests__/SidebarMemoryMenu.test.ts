// @vitest-environment happy-dom
/**
 * # SidebarMemoryMenu.test.ts — 侧边栏底部内存微标、浮层与空闲资源联动释放测试
 *
 * 覆盖核心行为：
 * 1. 默认按 MB 展示应用内存占用，切换外观偏好为 percent 时即时切为宿主机百分比
 * 2. 点击微标经 Teleport 弹出 5 类明细浮层，按 Escape 或折叠侧栏自动关闭
 * 3. 点击「停空闲 LSP」「停空闲 MCP」「清缓存」触发对应后端释放命令并弹出 Toast 反馈
 * 4. 侧边栏折叠时不发起首次采样与轮询
 */
import { nextTick } from "vue";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import SidebarMemoryMenu from "../SidebarMemoryMenu.vue";
import { usePreferences } from "../../../composables/usePreferences";
import { clearToasts, toasts } from "../../../composables/useToast";
import { createTestPlugins } from "../../../test-utils/componentTestHelper";
import type { AppMemorySnapshot } from "../../../types";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(),
  emit: vi.fn(),
}));

const mockedInvoke = vi.mocked(invoke);
const mockedListen = vi.mocked(listen);

const MIB = 1024 * 1024;

function makeSnapshot(overrides: Partial<AppMemorySnapshot> = {}): AppMemorySnapshot {
  return {
    appBytes: 762 * MIB,
    hostTotalBytes: 16 * 1024 * MIB,
    hostUsedBytes: 8 * 1024 * MIB,
    appPercent: 4.76,
    hostPercent: 50.0,
    processCount: 9,
    metricKind: "private_working_set",
    categories: [
      { kind: "webview", bytes: 268 * MIB, shareOfApp: 35.17, processCount: 5, detailTags: [] },
      { kind: "lsp", bytes: 344 * MIB, shareOfApp: 45.14, processCount: 2, detailTags: ["jdtls"] },
      { kind: "mcp", bytes: 96 * MIB, shareOfApp: 12.6, processCount: 1, detailTags: ["filesystem"] },
      { kind: "rust_main", bytes: 42 * MIB, shareOfApp: 5.51, processCount: 1, detailTags: [] },
      { kind: "background", bytes: 12 * MIB, shareOfApp: 1.58, processCount: 0, detailTags: [] },
    ],
    idleLspCount: 1,
    activeLspCount: 1,
    idleMcpCount: 2,
    activeMcpCount: 2,
    evictableCacheCount: 3,
    sampledAtMs: 1764739200000,
    ...overrides,
  };
}

describe("SidebarMemoryMenu.vue 侧边栏内存微标与联动释放", () => {
  const wrappers: VueWrapper[] = [];

  beforeEach(() => {
    clearToasts();
    mockedInvoke.mockReset();
    mockedListen.mockReset();
    mockedListen.mockResolvedValue(() => {});

    mockedInvoke.mockImplementation(async (cmd: string, args?: unknown) => {
      if (cmd === "get_ui_preferences") return {};
      if (cmd === "save_ui_preferences") return undefined;
      if (cmd === "get_app_memory_metrics") return makeSnapshot();
      if (cmd === "reclaim_idle_memory") {
        const target = (args as { target?: string } | undefined)?.target;
        if (target === "lsp") {
          return { stoppedLspCount: 1, stoppedMcpCount: 0, evictedSessionCount: 0, evictedSnapshotCount: 0 };
        }
        if (target === "mcp") {
          return { stoppedLspCount: 0, stoppedMcpCount: 2, evictedSessionCount: 0, evictedSnapshotCount: 0 };
        }
        if (target === "cache") {
          return { stoppedLspCount: 0, stoppedMcpCount: 0, evictedSessionCount: 2, evictedSnapshotCount: 1 };
        }
      }
      return null;
    });

    const prefs = usePreferences();
    prefs.setShowMemoryIndicator(true);
    prefs.setMemoryIndicatorUnit("mb");
  });

  afterEach(() => {
    while (wrappers.length > 0) {
      wrappers.pop()?.unmount();
    }
    clearToasts();
    document.body.innerHTML = "";
  });

  async function mountMenu(sidebarCollapsed = false) {
    const { plugins } = createTestPlugins();
    const wrapper = mount(SidebarMemoryMenu, {
      props: { sidebarCollapsed },
      global: { plugins },
      attachTo: document.body,
    });
    wrappers.push(wrapper);
    await flushPromises();
    await nextTick();
    return wrapper;
  }

  it("默认显示 MB 单位，并随偏好切换即时显示百分比", async () => {
    const wrapper = await mountMenu(false);
    const pill = wrapper.get(".memory-pill");
    expect(pill.text()).toContain("762 MB");

    const prefs = usePreferences();
    prefs.setMemoryIndicatorUnit("percent");
    await nextTick();
    expect(pill.text()).toContain("4.8%");
  });

  it("侧边栏折叠时不触发采样，且已展开的浮层在折叠后自动关闭", async () => {
    const collapsedWrapper = await mountMenu(true);
    const metricCallsWhenCollapsed = mockedInvoke.mock.calls.filter(
      ([cmd]) => cmd === "get_app_memory_metrics",
    );
    expect(metricCallsWhenCollapsed.length).toBe(0);
    expect(collapsedWrapper.get(".memory-pill").text()).toBe("--");

    await collapsedWrapper.setProps({ sidebarCollapsed: false });
    await flushPromises();
    await nextTick();
    expect(collapsedWrapper.get(".memory-pill").text()).toContain("762 MB");

    await collapsedWrapper.get(".memory-pill").trigger("click");
    await flushPromises();
    expect(document.body.querySelector(".memory-popover")).not.toBeNull();

    await collapsedWrapper.setProps({ sidebarCollapsed: true });
    await nextTick();
    expect(document.body.querySelector(".memory-popover")).toBeNull();
  });

  it("点击微标展开明细浮层，并支持停空闲 LSP / 停空闲 MCP / 清缓存联动", async () => {
    const wrapper = await mountMenu(false);
    await wrapper.get(".memory-pill").trigger("click");
    await flushPromises();

    const popover = document.body.querySelector(".memory-popover");
    expect(popover).not.toBeNull();
    expect(popover?.textContent).toContain("762 MB");
    expect(popover?.textContent).toContain("jdtls");
    expect(popover?.textContent).toContain("filesystem");

    const actionButtons = Array.from(
      popover!.querySelectorAll<HTMLButtonElement>(".memory-action-btn"),
    );
    expect(actionButtons).toHaveLength(3);

    // 1. 停空闲 LSP
    actionButtons[0].click();
    await flushPromises();
    expect(mockedInvoke).toHaveBeenCalledWith("reclaim_idle_memory", { target: "lsp" });
    expect(toasts.value.some((item) => item.message.includes("1"))).toBe(true);

    // 2. 停空闲 MCP
    clearToasts();
    actionButtons[1].click();
    await flushPromises();
    expect(mockedInvoke).toHaveBeenCalledWith("reclaim_idle_memory", { target: "mcp" });
    expect(toasts.value.some((item) => item.message.includes("2"))).toBe(true);

    // 3. 清缓存
    clearToasts();
    actionButtons[2].click();
    await flushPromises();
    expect(mockedInvoke).toHaveBeenCalledWith("reclaim_idle_memory", { target: "cache" });
    expect(toasts.value.length).toBe(1);

    // 按 Escape 关闭浮层
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    await nextTick();
    expect(document.body.querySelector(".memory-popover")).toBeNull();
  });
});
