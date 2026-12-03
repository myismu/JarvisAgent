// @vitest-environment happy-dom
/**
 * # GitView.test.ts — GitView 顶栏渐进式显露与溢出菜单组件测试
 *
 * 覆盖顶栏三层降噪核心规则：
 * 1. 已同步主分支、已配置身份、无 CI 记录时，右侧仅展示刷新与「···」菜单，不常驻推送/拉取/PR/身份按钮
 * 2. 存在待推送提交、落后远端、非默认分支关联 GitHub 或未配置身份时，对应操作按状态自动浮现
 * 3. 「···」仓库菜单收纳 Fetch / Pull / Push / PR / CI / 身份设置并支持点击触发
 */
import { nextTick } from "vue";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { mount, type VueWrapper } from "@vue/test-utils";
import { invoke } from "@tauri-apps/api/core";
import GitView from "../GitView.vue";
import { useGitStore } from "../../../stores/git";
import { useGitHubStore } from "../../../stores/github";
import { createTestPlugins } from "../../../test-utils/componentTestHelper";
import type { GitIdentity, GitRepoSummary } from "../../../types";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const mockedInvoke = vi.mocked(invoke);

function makeSummary(overrides: Partial<GitRepoSummary> = {}): GitRepoSummary {
  return {
    isRepo: true,
    repoRoot: "E:/demo/JarvisAgent",
    branch: "master",
    detached: false,
    isUnborn: false,
    upstream: "origin/master",
    hasRemote: true,
    remoteUrl: "https://github.com/test/JarvisAgent.git",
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

function makeIdentity(configured = true): GitIdentity {
  return configured
    ? {
        name: "mufeng",
        email: "mufeng@example.com",
        nameScope: "global",
        emailScope: "global",
        configured: true,
      }
    : {
        name: "",
        email: "",
        nameScope: null,
        emailScope: null,
        configured: false,
      };
}

describe("GitView.vue 顶栏渐进式显露与溢出菜单", () => {
  const wrappers: VueWrapper[] = [];

  beforeEach(() => {
    mockedInvoke.mockReset();
    mockedInvoke.mockResolvedValue([]);
  });

  afterEach(() => {
    while (wrappers.length > 0) {
      wrappers.pop()?.unmount();
    }
  });

  function mountGitView(setup?: (git: ReturnType<typeof useGitStore>, github: ReturnType<typeof useGitHubStore>) => void) {
    const { plugins, pinia } = createTestPlugins();
    const git = useGitStore(pinia);
    const github = useGitHubStore(pinia);
    // 屏蔽挂载时的后端刷新调用，精准控制 store 状态
    vi.spyOn(git, "refreshAll").mockResolvedValue();
    vi.spyOn(github, "loadAuthState").mockResolvedValue({
      loggedIn: false,
      profile: null,
      pendingFlow: null,
      clientId: "",
      customClientId: false,
      hasRepoScope: false,
    });
    vi.spyOn(github, "detectRepoFromDir").mockResolvedValue(null);
    vi.spyOn(github, "loadWorkflowRuns").mockResolvedValue([]);

    git.workingDir = "E:/demo/JarvisAgent";
    git.summary = makeSummary();
    git.identity = makeIdentity(true);
    setup?.(git, github);

    const wrapper = mount(GitView, {
      global: {
        plugins,
        stubs: {
          GitChangesTab: true,
          GitLogTab: true,
          GitReviewTab: true,
          GitIssuesTab: true,
          GitIdentityModal: true,
          GitPublishModal: true,
          GitCreatePrModal: true,
          GitActionsModal: true,
          ConfirmModal: true,
        },
      },
    });
    wrappers.push(wrapper);
    return { wrapper, git, github };
  }

  it("已同步主分支、已配置身份且无 CI 记录时，顶栏隐藏推送/拉取/PR/身份/CI 常驻按钮", () => {
    const { wrapper } = mountGitView((_git, github) => {
      github.authState.loggedIn = true;
      github.currentRepoRef = {
        owner: "test",
        repo: "JarvisAgent",
        fullName: "test/JarvisAgent",
        defaultBranch: "master",
        remoteUrl: "https://github.com/test/JarvisAgent.git",
      };
      github.workflowRuns = [];
    });

    const headerRight = wrapper.find(".header-right");
    expect(headerRight.findAll(".sync-btn")).toHaveLength(0);
    expect(wrapper.find(".ci-status-btn").exists()).toBe(false);
    expect(headerRight.find(".icon-refresh-btn").exists()).toBe(true);
    expect(headerRight.find(".icon-more-btn").exists()).toBe(true);
  });

  it("有待推送提交、落后远端、非默认分支关联 GitHub 且未配置身份时，按需浮现对应顶栏操作", async () => {
    const { wrapper, git } = mountGitView((g, github) => {
      g.summary = makeSummary({
        branch: "feat/git-ux",
        upstream: "origin/feat/git-ux",
        ahead: 2,
        behind: 1,
      });
      g.identity = makeIdentity(false);
      github.authState.loggedIn = true;
      github.currentRepoRef = {
        owner: "test",
        repo: "JarvisAgent",
        fullName: "test/JarvisAgent",
        defaultBranch: "master",
        remoteUrl: "https://github.com/test/JarvisAgent.git",
      };
      github.workflowRuns = [
        {
          id: 1,
          name: "CI",
          displayTitle: "CI",
          headBranch: "feat/git-ux",
          headSha: "abc123456789",
          event: "push",
          actorLogin: "myismu",
          actorAvatar: "",
          runNumber: 42,
          runAttempt: 1,
          status: "completed",
          conclusion: "success",
          htmlUrl: "https://github.com/test/JarvisAgent/actions/runs/1",
          createdAt: "2026-12-01T00:00:00Z",
          runStartedAt: "2026-12-01T00:00:05Z",
          updatedAt: "2026-12-01T00:01:00Z",
        },
      ];
    });

    await nextTick();
    expect(wrapper.find(".ci-status-btn").exists()).toBe(true);

    const texts = wrapper.findAll(".header-right .sync-btn").map((b) => b.text());
    expect(texts.some((s) => s.includes("配置身份"))).toBe(true);
    expect(texts.some((s) => s.includes("发起 PR"))).toBe(true);
    expect(texts.some((s) => s.includes("拉取") && s.includes("↓1"))).toBe(true);
    expect(texts.some((s) => s.includes("推送") && s.includes("↑2"))).toBe(true);

    // 推送清零且切回主分支后，推送与发起 PR 自动隐身
    git.summary = makeSummary({ branch: "master", ahead: 0, behind: 0 });
    git.identity = makeIdentity(true);
    await nextTick();
    expect(wrapper.findAll(".header-right .sync-btn")).toHaveLength(0);
  });

  it("点击「···」展开仓库溢出菜单，可触发获取远端（Fetch）与打开身份配置", async () => {
    const { wrapper, git } = mountGitView();
    const fetchSpy = vi
      .spyOn(git, "fetch")
      .mockResolvedValue({ message: "已同步", summary: makeSummary() });
    const identitySpy = vi.spyOn(git, "openIdentityModal");

    await wrapper.find(".icon-more-btn").trigger("click");
    const menu = wrapper.find(".repo-more-menu");
    expect(menu.exists()).toBe(true);
    expect(menu.text()).toContain("mufeng <mufeng@example.com>");

    // 点击「获取远端更新（Fetch）」后自动关闭菜单
    const items = menu.findAll(".more-menu-item");
    await items[0].trigger("click");
    expect(fetchSpy).toHaveBeenCalledTimes(1);
    expect(wrapper.find(".repo-more-menu").exists()).toBe(false);

    // 再次打开菜单点击「提交者身份」
    await wrapper.find(".icon-more-btn").trigger("click");
    const identityItem = wrapper
      .findAll(".repo-more-menu .more-menu-item")
      .find((b) => b.text().includes("提交者身份"));
    expect(identityItem).toBeDefined();
    await identityItem!.trigger("click");
    expect(identitySpy).toHaveBeenCalledWith("manage");
  });

  it("真实挂载 GitIdentityModal：从「··· -> 提交者身份」打开弹窗可正常回显身份并在缺资料时提供同步入口", async () => {
    const { plugins, pinia } = createTestPlugins();
    const git = useGitStore(pinia);
    const github = useGitHubStore(pinia);

    vi.spyOn(git, "refreshAll").mockResolvedValue();
    vi.spyOn(git, "refreshIdentity").mockResolvedValue(makeIdentity(true));
    vi.spyOn(github, "loadAuthState").mockResolvedValue({
      loggedIn: true,
      profile: null,
      pendingFlow: null,
      clientId: "Ov23lil6pctEgV4U2X9x",
      customClientId: false,
      hasRepoScope: true,
    });
    vi.spyOn(github, "detectRepoFromDir").mockResolvedValue(null);
    vi.spyOn(github, "loadWorkflowRuns").mockResolvedValue([]);

    git.workingDir = "E:/demo/JarvisAgent";
    git.summary = makeSummary();
    git.identity = makeIdentity(true);
    github.authState = {
      loggedIn: true,
      profile: null,
      pendingFlow: null,
      clientId: "Ov23lil6pctEgV4U2X9x",
      customClientId: false,
      hasRepoScope: true,
    };

    const wrapper = mount(GitView, {
      attachTo: document.body,
      global: {
        plugins,
        stubs: {
          GitChangesTab: true,
          GitLogTab: true,
          GitReviewTab: true,
          GitIssuesTab: true,
          GitPublishModal: true,
          GitCreatePrModal: true,
          GitActionsModal: true,
          ConfirmModal: true,
        },
      },
    });
    wrappers.push(wrapper);
    await nextTick();

    await wrapper.find(".icon-more-btn").trigger("click");
    const identityItem = wrapper
      .findAll(".repo-more-menu .more-menu-item")
      .find((b) => b.text().includes("提交者身份"));
    expect(identityItem).toBeDefined();
    await identityItem!.trigger("click");
    await nextTick();

    const modalEl = document.body.querySelector(".identity-modal");
    expect(modalEl).not.toBeNull();
    expect(modalEl?.textContent).toContain("配置 Git 提交者身份");
    // 已登录但本地缺 profile 时应引导「同步资料」而非「登录 GitHub 填充」
    expect(modalEl?.textContent).toContain("同步资料");
    expect(modalEl?.textContent).not.toContain("登录 GitHub 填充");
    const nameInput = document.body.querySelector("#git-identity-name") as HTMLInputElement | null;
    expect(nameInput?.value).toBe("mufeng");
  });

  it("仓库内存在多条活跃流水线（含分支 CI 与标签 Release）时，顶栏 CI 状态灯优先亮运行中黄灯并展示总数", async () => {
    const { wrapper } = mountGitView((_git, github) => {
      github.authState.loggedIn = true;
      github.currentRepoRef = {
        owner: "myismu",
        repo: "JarvisAgent",
        fullName: "myismu/JarvisAgent",
        defaultBranch: "master",
        remoteUrl: "https://github.com/myismu/JarvisAgent.git",
      };
      github.workflowRuns = [
        {
          id: 101,
          name: "Release",
          displayTitle: "chore(release): 发布 v0.13.1",
          headBranch: "v0.13.1",
          headSha: "b0dae1e000",
          event: "push",
          actorLogin: "myismu",
          actorAvatar: "",
          runNumber: 30,
          runAttempt: 1,
          status: "in_progress",
          conclusion: null,
          htmlUrl: "https://github.com/myismu/JarvisAgent/actions/runs/101",
          createdAt: "2026-12-03T06:30:00Z",
          runStartedAt: "2026-12-03T06:30:05Z",
          updatedAt: "2026-12-03T06:31:00Z",
        },
        {
          id: 102,
          name: "CI",
          displayTitle: "chore(release): 发布 v0.13.1",
          headBranch: "master",
          headSha: "b0dae1e000",
          event: "push",
          actorLogin: "myismu",
          actorAvatar: "",
          runNumber: 40,
          runAttempt: 1,
          status: "in_progress",
          conclusion: null,
          htmlUrl: "https://github.com/myismu/JarvisAgent/actions/runs/102",
          createdAt: "2026-12-03T06:30:00Z",
          runStartedAt: "2026-12-03T06:30:03Z",
          updatedAt: "2026-12-03T06:31:00Z",
        },
        {
          id: 103,
          name: "Release",
          displayTitle: "chore(release): 发布 v0.13.0",
          headBranch: "v0.13.0",
          headSha: "283d864000",
          event: "push",
          actorLogin: "myismu",
          actorAvatar: "",
          runNumber: 29,
          runAttempt: 1,
          status: "queued",
          conclusion: null,
          htmlUrl: "https://github.com/myismu/JarvisAgent/actions/runs/103",
          createdAt: "2026-12-03T06:22:00Z",
          runStartedAt: null,
          updatedAt: "2026-12-03T06:22:00Z",
        },
      ];
    });

    await nextTick();
    const ciBtn = wrapper.find(".ci-status-btn");
    expect(ciBtn.exists()).toBe(true);
    expect(ciBtn.classes()).toContain("kind-running");
    expect(wrapper.find(".ci-active-count").text()).toBe("3");
  });
});
