// @vitest-environment happy-dom
/**
 * # Sidebar.test.ts — 侧边栏项目行操作收纳与浮层菜单组件测试
 *
 * 覆盖核心行为：
 * 1. 项目行仅保留「+ 新建对话」与「··· 更多操作」2 个按钮，不再直接平铺 Git / 重命名 / 关闭按钮；会话行保持原样
 * 2. 点击「···」或右键项目行呼出 Teleport 浮层菜单，再次点击同一按钮或按 Escape 可关闭
 * 3. 通过浮层菜单分别执行「打开 Git 工作台」「重命名项目」「关闭项目（走 ConfirmModal 二次确认）」全链路
 */
import { nextTick } from "vue";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import Sidebar from "../Sidebar.vue";
import { useAppViewStore } from "../../../stores/appView";
import { useGitStore } from "../../../stores/git";
import { useGitHubStore } from "../../../stores/github";
import { clearToasts, toasts } from "../../../composables/useToast";
import { createTestPlugins } from "../../../test-utils/componentTestHelper";
import type { ProjectMeta, SessionMeta } from "../../../types";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(),
  emit: vi.fn(),
}));

vi.mock("@tauri-apps/plugin-dialog", () => ({
  open: vi.fn(),
}));

const mockedInvoke = vi.mocked(invoke);
const mockedListen = vi.mocked(listen);

const sampleProject: ProjectMeta = {
  id: "proj-1",
  name: "accumulate",
  path: "E:/demo/accumulate",
  createdAt: 1764739200000,
  updatedAt: 1764739260000,
  sessionCount: 1,
};

const sampleSession: SessionMeta = {
  id: "sess-1",
  title: "排查并发锁竞争",
  projectId: "proj-1",
  workingDirectory: "E:/demo/accumulate",
  profileId: null,
  createdAt: 1764739200000,
  updatedAt: 1764739260000,
  messageCount: 4,
  isSmartNamed: false,
  totalInputTokens: 1200,
  totalOutputTokens: 400,
  totalCacheHitTokens: 0,
  totalCacheMissTokens: 0,
  titleSource: "user",
  thinkingMode: false,
  deletedAt: null,
};

describe("Sidebar.vue 项目行操作收纳与浮层菜单", () => {
  const wrappers: VueWrapper[] = [];

  beforeEach(() => {
    mockedInvoke.mockReset();
    mockedListen.mockReset();
    mockedListen.mockResolvedValue(() => {});
    mockedInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === "list_projects") return [sampleProject];
      if (cmd === "list_sessions") return [sampleSession];
      if (cmd === "count_deleted_sessions") return 0;
      if (cmd === "get_active_session_id") return null;
      if (cmd === "archive_project") return undefined;
      if (cmd === "rename_project") return undefined;
      if (cmd === "rename_session") return undefined;
      if (cmd === "set_session_pinned") return { ...sampleSession, pinnedAt: 1764740000000 };
      if (cmd === "purge_session") return undefined;
      if (cmd === "get_session_meta") return sampleSession;
      if (cmd === "get_config") {
        return {
          activeProfileId: "p1",
          profiles: [],
        };
      }
      if (cmd === "get_ui_preferences") return {};
      if (
        cmd === "list_agent_runs" ||
        cmd === "list_agent_run_events" ||
        cmd === "list_subagents" ||
        cmd === "list_subagent_trace_runs" ||
        cmd === "list_plan_documents"
      ) {
        return [];
      }
      return null;
    });
  });

  afterEach(() => {
    while (wrappers.length > 0) {
      wrappers.pop()?.unmount();
    }
    document.body.innerHTML = "";
  });

  async function mountSidebar() {
    const { plugins, pinia } = createTestPlugins();
    const appView = useAppViewStore(pinia);
    const git = useGitStore(pinia);
    const github = useGitHubStore(pinia);
    vi.spyOn(git, "syncWorkingDir").mockResolvedValue();
    vi.spyOn(github, "detectRepoFromDir").mockResolvedValue(null);

    const wrapper = mount(Sidebar, {
      props: { collapsed: false },
      global: {
        plugins,
        stubs: {
          GitHubCloneModal: true,
        },
      },
      attachTo: document.body,
    });
    wrappers.push(wrapper);
    await flushPromises();
    await nextTick();
    return { wrapper, appView, git, github };
  }

  it("项目行保留新建对话与更多操作，会话行收敛为单行并展示固定、归档与更多操作 3 个按钮", async () => {
    const { wrapper } = await mountSidebar();

    const projectHeader = wrapper.find(".project-group-header");
    expect(projectHeader.exists()).toBe(true);
    expect(projectHeader.find(".project-new-btn").exists()).toBe(true);
    expect(projectHeader.find(".project-more-btn").exists()).toBe(true);
    // 已收敛进浮层菜单的旧平铺按钮不应再直接出现在项目行中
    expect(projectHeader.find(".project-git-btn").exists()).toBe(false);
    expect(projectHeader.find(".project-rename-btn").exists()).toBe(false);
    expect(projectHeader.find(".project-delete-btn").exists()).toBe(false);

    // 会话行已收敛为单行：不再渲染时间/token 第二行，悬停操作区按 [固定][归档][···] 展示
    const sessionRow = wrapper.find(".session-item");
    expect(sessionRow.exists()).toBe(true);
    expect(sessionRow.find(".session-meta-row").exists()).toBe(false);
    expect(sessionRow.find(".session-pin-btn").exists()).toBe(true);
    expect(sessionRow.find(".session-archive-btn").exists()).toBe(true);
    expect(sessionRow.find(".session-more-btn").exists()).toBe(true);
  });

  it("点击「···」或右键项目行可呼出浮层菜单，再次点击同按钮或按 Escape 可关闭", async () => {
    const { wrapper } = await mountSidebar();

    const moreBtn = wrapper.find(".project-more-btn");
    await moreBtn.trigger("click");
    await nextTick();

    const menu = document.body.querySelector(".project-context-menu");
    expect(menu).not.toBeNull();
    expect(menu?.querySelectorAll(".project-menu-item").length).toBe(3);

    // 模拟真实点击序列（mousedown -> click）再次点击触发按钮，应稳定收起而不闪烁重开
    moreBtn.element.dispatchEvent(new MouseEvent("mousedown", { bubbles: true }));
    await moreBtn.trigger("click");
    await nextTick();
    expect(document.body.querySelector(".project-context-menu")).toBeNull();

    // 右键项目行可直接呼出同一个浮层菜单
    await wrapper.find(".project-group-header").trigger("contextmenu", {
      clientX: 120,
      clientY: 200,
    });
    await nextTick();
    expect(document.body.querySelector(".project-context-menu")).not.toBeNull();

    // 按 Escape 关闭菜单
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    await nextTick();
    expect(document.body.querySelector(".project-context-menu")).toBeNull();
  });

  it("菜单内可执行打开 Git 工作台、行内重命名与 ConfirmModal 二次确认关闭项目", async () => {
    const { wrapper, appView, git } = await mountSidebar();

    // 1. 打开 Git 工作台
    await wrapper.find(".project-more-btn").trigger("click");
    await nextTick();
    const items1 = document.body.querySelectorAll<HTMLButtonElement>(".project-menu-item");
    items1[0].click();
    await flushPromises();
    expect(git.syncWorkingDir).toHaveBeenCalledWith("E:/demo/accumulate", "accumulate");
    expect(appView.isGitView).toBe(true);

    // 2. 重命名项目：关闭菜单并进入行内编辑态
    await wrapper.find(".project-more-btn").trigger("click");
    await nextTick();
    const items2 = document.body.querySelectorAll<HTMLButtonElement>(".project-menu-item");
    items2[1].click();
    await nextTick();
    expect(document.body.querySelector(".project-context-menu")).toBeNull();
    expect(wrapper.find(".project-group-header").classes()).toContain("is-editing");
    const renameInput = wrapper.find<HTMLInputElement>(".project-group-header .session-title-input");
    expect(renameInput.exists()).toBe(true);
    await renameInput.trigger("keydown.esc");
    await nextTick();

    // 3. 关闭项目：弹出 ConfirmModal 二次确认，点确认后触发 archive_project
    await wrapper.find(".project-more-btn").trigger("click");
    await nextTick();
    const items3 = document.body.querySelectorAll<HTMLButtonElement>(".project-menu-item");
    items3[2].click();
    await nextTick();

    const confirmBtn = document.body.querySelector<HTMLButtonElement>(".confirm-modal .confirm-btn");
    expect(confirmBtn).not.toBeNull();
    confirmBtn?.click();
    await flushPromises();

    expect(mockedInvoke).toHaveBeenCalledWith("archive_project", { id: "proj-1" });
    expect(document.body.querySelector(".confirm-modal")).toBeNull();
  });

  it("项目与会话重命名未修改内容时不发 IPC 且不弹提示；修改后 Enter 与 blur 仅提交一次", async () => {
    const { wrapper } = await mountSidebar();
    clearToasts();

    // 1. 项目重命名未改字直接失焦：零 rename_project 调用、零 Toast
    await wrapper.find(".project-more-btn").trigger("click");
    await nextTick();
    document.body.querySelectorAll<HTMLButtonElement>(".project-menu-item")[1].click();
    await nextTick();
    const projectInput = wrapper.find<HTMLInputElement>(".project-group-header .session-title-input");
    await projectInput.trigger("blur");
    await flushPromises();
    expect(mockedInvoke.mock.calls.filter(([cmd]) => cmd === "rename_project")).toHaveLength(0);
    expect(toasts.value).toHaveLength(0);

    // 2. 会话重命名未改字（仅首尾空格）直接回车：零 rename_session 调用、零 Toast
    await wrapper.find(".session-item .session-more-btn").trigger("click");
    await nextTick();
    document.body.querySelectorAll<HTMLButtonElement>(".session-context-menu .project-menu-item")[1].click();
    await nextTick();
    const sessionInput = wrapper.find<HTMLInputElement>(".session-item .session-title-input");
    await sessionInput.setValue("  排查并发锁竞争  ");
    await sessionInput.trigger("keydown.enter");
    await flushPromises();
    expect(mockedInvoke.mock.calls.filter(([cmd]) => cmd === "rename_session")).toHaveLength(0);
    expect(toasts.value).toHaveLength(0);

    // 3. 会话重命名实际改名，连续触发 Enter 与 blur：仅发一次 rename_session
    await wrapper.find(".session-item .session-more-btn").trigger("click");
    await nextTick();
    document.body.querySelectorAll<HTMLButtonElement>(".session-context-menu .project-menu-item")[1].click();
    await nextTick();
    const sessionInput2 = wrapper.find<HTMLInputElement>(".session-item .session-title-input");
    await sessionInput2.setValue("定位并发死锁根因");
    await sessionInput2.trigger("keydown.enter");
    await sessionInput2.trigger("blur");
    await flushPromises();
    const renameCalls = mockedInvoke.mock.calls.filter(([cmd]) => cmd === "rename_session");
    expect(renameCalls).toHaveLength(1);
    expect(renameCalls[0]).toEqual(["rename_session", { id: "sess-1", title: "定位并发死锁根因" }]);
    expect(toasts.value).toHaveLength(1);
    clearToasts();
  });

  it("会话行支持固定置顶、右键/更多菜单查看对话信息弹窗以及带二次确认的彻底删除", async () => {
    const { wrapper } = await mountSidebar();
    clearToasts();

    // 1. 点击固定按钮应触发 set_session_pinned(id, true)
    await wrapper.find(".session-item .session-pin-btn").trigger("click");
    await flushPromises();
    expect(mockedInvoke).toHaveBeenCalledWith("set_session_pinned", {
      id: "sess-1",
      pinned: true,
    });

    // 2. 右键会话行打开「···」浮层菜单并点击「对话信息」，应弹出 SessionInfoModal 展示明细
    await wrapper.find(".session-item").trigger("contextmenu", { clientX: 110, clientY: 180 });
    await nextTick();
    const sessionMenuItems = document.body.querySelectorAll<HTMLButtonElement>(
      ".session-context-menu .project-menu-item",
    );
    expect(sessionMenuItems.length).toBe(3);
    sessionMenuItems[0].click();
    await flushPromises();
    await nextTick();

    const infoModal = document.body.querySelector(".session-info-modal");
    expect(infoModal).not.toBeNull();
    expect(infoModal?.textContent).toContain("排查并发锁竞争");
    expect(infoModal?.textContent).toContain("sess-1");
    // 关闭对话信息弹窗
    document.body.querySelector<HTMLButtonElement>(".info-done-btn")?.click();
    await nextTick();
    expect(document.body.querySelector(".session-info-modal")).toBeNull();

    // 3. 点击「···」菜单里的「彻底删除」，须经 ConfirmModal 二次确认后才调用 purge_session
    await wrapper.find(".session-item .session-more-btn").trigger("click");
    await nextTick();
    document.body.querySelectorAll<HTMLButtonElement>(".session-context-menu .project-menu-item")[2].click();
    await nextTick();

    expect(mockedInvoke).not.toHaveBeenCalledWith("purge_session", expect.anything());
    const purgeConfirmBtn = document.body.querySelector<HTMLButtonElement>(".confirm-modal .confirm-btn");
    expect(purgeConfirmBtn).not.toBeNull();
    purgeConfirmBtn?.click();
    await flushPromises();

    expect(mockedInvoke).toHaveBeenCalledWith("purge_session", { id: "sess-1" });
    expect(document.body.querySelector(".confirm-modal")).toBeNull();
    clearToasts();
  });
});
