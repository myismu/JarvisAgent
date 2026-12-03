// @vitest-environment happy-dom
/**
 * # GitReviewTab.test.ts — Git 审查页当前仓库作用域与防跨仓库串台组件测试
 *
 * 覆盖核心行为：
 * 1. 切换「全部 / 我创建的 / 待我审查」三个视角时，均严格携带当前仓库全名调用 `github_list_prs`，杜绝查出其他仓库 PR
 * 2. 当前项目未关联 GitHub 远程仓库时，禁用筛选与刷新按钮并展示未关联提示，不发列表请求
 * 3. 通过顶部粘贴链接打开外部仓库 PR 时，中栏展示外部仓库标识，且右栏「在对话中让 Jarvis 修复」自动禁用防串台
 */
import { nextTick } from "vue";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { invoke } from "@tauri-apps/api/core";
import GitReviewTab from "../GitReviewTab.vue";
import { useGitStore } from "../../../stores/git";
import { useGitHubStore } from "../../../stores/github";
import { createTestPlugins } from "../../../test-utils/componentTestHelper";
import type { GitHubPrDetail, GitHubPrSummary, GitHubRepoRef } from "../../../types";

const dispatchPromptSpy = vi.fn().mockResolvedValue(undefined);

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("../../../composables/useProjectChatDispatch", () => ({
  useProjectChatDispatch: () => ({
    dispatchPromptToNewProjectChat: dispatchPromptSpy,
  }),
}));

const mockedInvoke = vi.mocked(invoke);

function makeRepoRef(owner: string, repo: string): GitHubRepoRef {
  return {
    owner,
    repo,
    fullName: `${owner}/${repo}`,
    defaultBranch: "master",
    remoteUrl: `https://github.com/${owner}/${repo}.git`,
  };
}

function makePrSummary(overrides: Partial<GitHubPrSummary> = {}): GitHubPrSummary {
  return {
    number: 1,
    title: "feat: 改进审查工作台",
    state: "open",
    draft: false,
    merged: false,
    authorLogin: "myismu",
    authorAvatar: "",
    repoFullName: "myismu/JarvisAgent",
    headBranch: "feat/review",
    baseBranch: "master",
    htmlUrl: "https://github.com/myismu/JarvisAgent/pull/1",
    updatedAt: "2026-12-03T05:00:00Z",
    additions: 10,
    deletions: 2,
    changedFiles: 1,
    ...overrides,
  };
}

function makePrDetail(summary: GitHubPrSummary): GitHubPrDetail {
  return {
    summary,
    body: "## 改动说明",
    files: [
      {
        filename: "src/app.ts",
        status: "modified",
        additions: 10,
        deletions: 2,
        patch: "@@ -1,2 +1,4 @@\n+const ok = true;",
      },
    ],
    comments: [],
    reviewComments: [],
  };
}

describe("GitReviewTab.vue 当前仓库作用域与跨仓库防串台", () => {
  const wrappers: VueWrapper[] = [];

  beforeEach(() => {
    mockedInvoke.mockReset();
    dispatchPromptSpy.mockReset();
  });

  afterEach(() => {
    while (wrappers.length > 0) {
      wrappers.pop()?.unmount();
    }
  });

  function mountReviewTab(repoRef: GitHubRepoRef | null) {
    const { plugins, pinia } = createTestPlugins();
    const git = useGitStore(pinia);
    const github = useGitHubStore(pinia);

    git.workingDir = "E:/demo/JarvisAgent";
    github.authState = {
      loggedIn: true,
      profile: {
        id: 1,
        login: "myismu",
        name: "myismu",
        avatarUrl: "",
        htmlUrl: "https://github.com/myismu",
        emails: [
          {
            email: "myismu@example.com",
            primary: true,
            verified: true,
            isNoReply: false,
          },
        ],
        recommendedEmail: "myismu@example.com",
        scopes: ["repo", "read:user"],
        updatedAt: 1764739200,
      },
      pendingFlow: null,
      clientId: "test-client",
      customClientId: false,
      hasRepoScope: true,
    };
    github.activeRepoDir = "E:/demo/JarvisAgent";
    github.currentRepoRef = repoRef;

    vi.spyOn(github, "loadAuthState").mockResolvedValue(github.authState);
    vi.spyOn(github, "detectRepoFromDir").mockResolvedValue(repoRef);

    const wrapper = mount(GitReviewTab, {
      global: {
        plugins,
        stubs: {
          GitDiffViewer: true,
          StreamingMarkdown: true,
        },
      },
    });
    wrappers.push(wrapper);
    return { wrapper, git, github };
  }

  it("在全部、我创建的、待我审查三个视角下均严格传入当前仓库全名", async () => {
    const jarvisPr = makePrSummary({ repoFullName: "myismu/JarvisAgent", number: 12 });
    const jarvisDetail = makePrDetail(jarvisPr);

    mockedInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === "github_list_prs") {
        return { items: [jarvisPr], page: 1, perPage: 30, hasMore: false };
      }
      if (cmd === "github_get_pr_detail") {
        return jarvisDetail;
      }
      return null;
    });

    const { wrapper } = mountReviewTab(makeRepoRef("myismu", "JarvisAgent"));
    await flushPromises();

    // 首次挂载默认拉取当前仓库的全部开放中 PR
    expect(mockedInvoke).toHaveBeenCalledWith("github_list_prs", {
      scope: "repo",
      repoFullName: "myismu/JarvisAgent",
      page: 1,
      perPage: 30,
    });

    const scopeButtons = wrapper.findAll(".scope-pill");
    expect(scopeButtons).toHaveLength(3);

    // 切换到「我创建的」：仍必须携带当前仓库全名
    await scopeButtons[1].trigger("click");
    await flushPromises();
    expect(mockedInvoke).toHaveBeenCalledWith("github_list_prs", {
      scope: "created",
      repoFullName: "myismu/JarvisAgent",
      page: 1,
      perPage: 30,
    });

    // 切换到「待我审查」：同样必须携带当前仓库全名
    await scopeButtons[2].trigger("click");
    await flushPromises();
    expect(mockedInvoke).toHaveBeenCalledWith("github_list_prs", {
      scope: "review_requested",
      repoFullName: "myismu/JarvisAgent",
      page: 1,
      perPage: 30,
    });
  });

  it("当前项目未关联 GitHub 仓库时禁用三个筛选视角且不拉取外部仓库列表", async () => {
    mockedInvoke.mockResolvedValue(null);

    const { wrapper } = mountReviewTab(null);
    await flushPromises();

    const listCalls = mockedInvoke.mock.calls.filter(([cmd]) => cmd === "github_list_prs");
    expect(listCalls).toHaveLength(0);

    const scopeButtons = wrapper.findAll(".scope-pill");
    expect(scopeButtons).toHaveLength(3);
    for (const btn of scopeButtons) {
      expect((btn.element as HTMLButtonElement).disabled).toBe(true);
    }
    expect((wrapper.find(".scope-refresh-btn").element as HTMLButtonElement).disabled).toBe(true);
  });

  it("粘贴链接打开外部仓库 PR 时展示外部来源标识并禁用带入对话修复", async () => {
    const externalPr = makePrSummary({
      number: 1,
      title: "test: 新增测试文件",
      repoFullName: "myismu/test",
      htmlUrl: "https://github.com/myismu/test/pull/1",
    });
    const externalDetail = makePrDetail(externalPr);

    mockedInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === "github_list_prs") {
        return { items: [], page: 1, perPage: 30, hasMore: false };
      }
      if (cmd === "github_get_pr_detail") {
        return externalDetail;
      }
      return null;
    });

    const { wrapper, github } = mountReviewTab(makeRepoRef("myismu", "JarvisAgent"));
    await flushPromises();

    // 通过顶部 URL 输入框打开其他仓库（myismu/test）的 PR
    const urlInput = wrapper.find(".pr-url-input");
    await urlInput.setValue("https://github.com/myismu/test/pull/1");
    await wrapper.find(".pr-url-box .mini-btn").trigger("click");
    await flushPromises();

    // 中栏应显示外部仓库标识
    const crossBadge = wrapper.find(".cross-repo-badge");
    expect(crossBadge.exists()).toBe(true);
    expect(crossBadge.text()).toContain("myismu/test");

    // 注入一条 AI 审查发现，验证「在对话中让 Jarvis 修复」处于禁用状态且不会派发到当前工作区
    github.aiReviewResult = {
      summary: "发现 1 处风险",
      model: "claude-sonnet",
      findings: [
        {
          severity: "warning",
          file: "test/demo.txt",
          line: 1,
          title: "测试问题",
          explanation: "说明",
          suggestedFix: "修复思路",
        },
      ],
    };
    await nextTick();

    const fixBtn = wrapper.find(".fix-in-chat-btn");
    expect(fixBtn.exists()).toBe(true);
    expect((fixBtn.element as HTMLButtonElement).disabled).toBe(true);
    await fixBtn.trigger("click");
    expect(dispatchPromptSpy).not.toHaveBeenCalled();
  });
});
