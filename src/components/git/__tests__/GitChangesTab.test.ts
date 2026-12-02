// @vitest-environment happy-dom
/**
 * # GitChangesTab.test.ts — Git 变更页多选浮动条与空态收敛测试
 *
 * 覆盖核心交互：
 * 1. 工作区干净（0 改动、0 储藏）时收起空分区、储藏区与提交表单，仅展示简洁干净状态卡
 * 2. 勾选变更文件后底部滑出浮动上下文操作条，支持批量暂存、批量取消暂存与取消选择
 * 3. 储藏条目的弹出/应用/丢弃按钮仅在点击选中展开该条储藏后显现
 */
import { nextTick } from "vue";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { mount, type VueWrapper } from "@vue/test-utils";
import GitChangesTab from "../GitChangesTab.vue";
import { useGitStore } from "../../../stores/git";
import { createTestPlugins } from "../../../test-utils/componentTestHelper";
import type { GitFileChange, GitRepoSummary, GitStashItem } from "../../../types";

function makeSummary(overrides: Partial<GitRepoSummary> = {}): GitRepoSummary {
  return {
    isRepo: true,
    repoRoot: "E:/demo/JarvisAgent",
    branch: "master",
    detached: false,
    isUnborn: false,
    upstream: "origin/master",
    hasRemote: true,
    remoteUrl: null,
    ahead: 0,
    behind: 0,
    stagedCount: 0,
    unstagedCount: 0,
    untrackedCount: 0,
    conflictCount: 0,
    totalChanges: 0,
    ...overrides,
  };
}

function makeFile(overrides: Partial<GitFileChange> = {}): GitFileChange {
  return {
    path: "src/app.ts",
    status: "M",
    staged: false,
    unstaged: true,
    stagedStatus: "",
    unstagedStatus: "M",
    untracked: false,
    conflicted: false,
    ...overrides,
  };
}

function makeStash(overrides: Partial<GitStashItem> = {}): GitStashItem {
  return {
    index: 0,
    refName: "stash@{0}",
    message: "WIP: 临时改动",
    branch: "master",
    timestamp: 1700000000,
    fileCount: 2,
    additions: 10,
    deletions: 3,
    sampleFiles: ["src/a.ts"],
    ...overrides,
  };
}

describe("GitChangesTab.vue 多选浮动条与空态收敛", () => {
  const wrappers: VueWrapper[] = [];

  beforeEach(() => {
    vi.clearAllMocks();
  });

  afterEach(() => {
    while (wrappers.length > 0) {
      wrappers.pop()?.unmount();
    }
  });

  function mountTab(setup?: (git: ReturnType<typeof useGitStore>) => void) {
    const { plugins, pinia } = createTestPlugins();
    const git = useGitStore(pinia);
    vi.spyOn(git, "fetchWorkingDiff").mockResolvedValue({
      path: "src/app.ts",
      diff: "",
      additions: 0,
      deletions: 0,
      isBinary: false,
      truncated: false,
    });
    vi.spyOn(git, "fetchStashDetail").mockResolvedValue({
      stash: makeStash(),
      files: [],
    });

    git.workingDir = "E:/demo/JarvisAgent";
    git.summary = makeSummary();
    git.files = [];
    git.stashes = [];
    setup?.(git);

    const wrapper = mount(GitChangesTab, {
      global: {
        plugins,
        stubs: {
          GitDiffViewer: true,
          ConfirmModal: true,
        },
      },
    });
    wrappers.push(wrapper);
    return { wrapper, git };
  }

  it("工作区干净且无储藏时展示简洁状态卡，自动收起空分组、储藏区与提交表单", () => {
    const { wrapper } = mountTab();

    expect(wrapper.find(".clean-workspace-card").exists()).toBe(true);
    expect(wrapper.find(".commit-box").exists()).toBe(false);
    expect(wrapper.find(".stash-group").exists()).toBe(false);
    expect(wrapper.find(".floating-batch-bar").exists()).toBe(false);
  });

  it("勾选未暂存文件后底部浮现批量操作条，可一键批量暂存并清空勾选", async () => {
    const { wrapper, git } = mountTab((g) => {
      g.summary = makeSummary({ unstagedCount: 2, totalChanges: 2 });
      g.files = [
        makeFile({ path: "src/a.ts" }),
        makeFile({ path: "src/b.ts" }),
      ];
    });
    const stageSpy = vi
      .spyOn(git, "stageFiles")
      .mockResolvedValue({ message: "ok", summary: makeSummary() });

    // 未勾选时底部浮动条不渲染，仅渲染未暂存分区与提交表单
    expect(wrapper.find(".floating-batch-bar").exists()).toBe(false);
    expect(wrapper.find(".commit-box").exists()).toBe(true);

    // 勾选分组头全选框
    const groupCheckbox = wrapper.find(".group-header .file-checkbox");
    await groupCheckbox.setValue(true);
    await nextTick();

    const dock = wrapper.find(".floating-batch-bar");
    expect(dock.exists()).toBe(true);
    expect(dock.text()).toContain("已选择 2 个文件");
    expect(dock.text()).toContain("批量暂存");
    expect(dock.text()).toContain("批量丢弃");

    // 点击批量暂存
    await dock.find(".dock-btn.primary").trigger("click");
    expect(stageSpy).toHaveBeenCalledWith(["src/a.ts", "src/b.ts"]);
    await nextTick();
    expect(wrapper.find(".floating-batch-bar").exists()).toBe(false);
  });

  it("储藏条目的操作按钮默认隐藏，点击展开该条储藏后才显现弹出/应用/丢弃按钮", async () => {
    const { wrapper } = mountTab((g) => {
      g.stashes = [makeStash()];
    });

    await nextTick();
    expect(wrapper.find(".stash-row").exists()).toBe(true);
    expect(wrapper.find(".stash-row-actions").exists()).toBe(false);

    // 点击该条储藏主体展开后，弹出/应用/丢弃操作显现
    await wrapper.find(".stash-main").trigger("click");
    await nextTick();
    const actions = wrapper.find(".stash-row-actions");
    expect(actions.exists()).toBe(true);
    expect(actions.text()).toContain("弹出");
    expect(actions.text()).toContain("应用");
    expect(actions.text()).toContain("丢弃");
  });

  it("工作区储藏区独立停靠于变更列表滚动容器之外，存在大量变更时默认单行折叠且不被挤压", async () => {
    const { wrapper } = mountTab((g) => {
      g.summary = makeSummary({ unstagedCount: 500, totalChanges: 28134 });
      g.files = [makeFile({ path: "src/a.ts" }), makeFile({ path: "src/b.ts" })];
      g.statusTotalMatched = 28134;
      g.hasMoreFiles = true;
      g.stashes = [makeStash()];
    });

    await nextTick();
    // 储藏区必须独立于 .changes-lists 滚动容器，避免被无限滚动变更列表顶出视野
    expect(wrapper.find(".changes-lists .stash-group").exists()).toBe(false);
    expect(wrapper.find(".changes-sidebar > .stash-group").exists()).toBe(true);
    // 存在未提交变更时默认保持单行折叠，把可视高度留给变更列表
    expect(wrapper.find(".stash-body").exists()).toBe(false);

    // 点击储藏栏即可展开，且内部自带滚动面板
    await wrapper.find(".stash-header").trigger("click");
    await nextTick();
    expect(wrapper.find(".stash-body").exists()).toBe(true);
    expect(wrapper.find(".stash-row").exists()).toBe(true);
  });
});
