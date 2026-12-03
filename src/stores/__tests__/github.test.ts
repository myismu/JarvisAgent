/**
 * stores/github.ts 单元测试
 *
 * 覆盖核心行为：
 * 1. 加载认证态与发起 Device Flow 后正确拉起浏览器并更新 pendingFlow
 * 2. 收到后端 `github-auth-changed` 授权成功事件后，状态切换为已登录并清空设备码
 * 3. 一键同步 GitHub 身份到全局 Git 配置与一键发布仓库 IPC 参数准确无误
 * 4. 退出登录后正确清空 profile 与 hasRepoScope
 */
import { beforeEach, describe, expect, it, vi } from "vitest";
import { createPinia, setActivePinia } from "pinia";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useGitHubStore } from "../github";
import { clearToasts, toasts } from "../../composables/useToast";
import type {
  GitHubAuthChangedEvent,
  GitHubAuthState,
  GitHubCloneTask,
} from "../../types";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(),
  emit: vi.fn(),
}));

const mockedInvoke = vi.mocked(invoke);
const mockedListen = vi.mocked(listen);

function makeAuthState(overrides: Partial<GitHubAuthState> = {}): GitHubAuthState {
  return {
    loggedIn: false,
    profile: null,
    pendingFlow: null,
    clientId: "Ov23lil6pctEgV4U2X9x",
    customClientId: false,
    hasRepoScope: false,
    ...overrides,
  };
}

describe("useGitHubStore 认证与发布状态流", () => {
  let capturedHandler: ((ev: { payload: GitHubAuthChangedEvent }) => void) | null = null;
  let capturedCloneHandler: ((ev: { payload: GitHubCloneTask }) => void) | null = null;

  beforeEach(() => {
    setActivePinia(createPinia());
    clearToasts();
    mockedInvoke.mockReset();
    mockedListen.mockReset();
    capturedHandler = null;
    capturedCloneHandler = null;
    mockedListen.mockImplementation(async (eventName, cb) => {
      if (eventName === "github-auth-changed") {
        capturedHandler = cb as (ev: { payload: GitHubAuthChangedEvent }) => void;
      } else if (eventName === "github-clone-progress") {
        capturedCloneHandler = cb as (ev: { payload: GitHubCloneTask }) => void;
      }
      return () => {};
    });
  });

  it("发起 Device Flow 获取设备码并打开验证页，收到 authorized 事件后完成登录", async () => {
    const github = useGitHubStore();
    const futureExp = Math.floor(Date.now() / 1000) + 900;

    mockedInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === "github_get_auth_state") return makeAuthState();
      if (cmd === "github_start_device_login") {
        return {
          userCode: "WDJB-MJHT",
          verificationUri: "https://github.com/login/device",
          expiresAt: futureExp,
          interval: 5,
        };
      }
      if (cmd === "github_open_url") return undefined;
      return null;
    });

    await github.loadAuthState();
    const flow = await github.startDeviceLogin(true);
    expect(flow.userCode).toBe("WDJB-MJHT");
    expect(github.pendingFlow?.userCode).toBe("WDJB-MJHT");
    expect(mockedInvoke).toHaveBeenCalledWith("github_open_url", {
      url: "https://github.com/login/device",
    });

    // 模拟后端推送授权完成事件
    expect(capturedHandler).not.toBeNull();
    capturedHandler?.({
      payload: {
        status: "authorized",
        message: "已登录 GitHub 账号 @myismu",
        state: makeAuthState({
          loggedIn: true,
          hasRepoScope: true,
          profile: {
            id: 42,
            login: "myismu",
            name: "mufeng",
            avatarUrl: "https://avatars.githubusercontent.com/u/42",
            htmlUrl: "https://github.com/myismu",
            emails: [
              {
                email: "42+myismu@users.noreply.github.com",
                primary: false,
                verified: true,
                isNoReply: true,
              },
            ],
            recommendedEmail: "42+myismu@users.noreply.github.com",
            scopes: ["read:user", "user:email", "repo"],
            updatedAt: 1700000000,
          },
        }),
      },
    });

    expect(github.loggedIn).toBe(true);
    expect(github.hasRepoScope).toBe(true);
    expect(github.pendingFlow).toBeNull();
    expect(github.profile?.login).toBe("myismu");
  });

  it("一键同步全局 Git 身份与发布本地仓库调用正确 IPC 参数", async () => {
    const github = useGitHubStore();
    mockedInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === "git_set_identity") {
        return {
          name: "mufeng",
          email: "42+myismu@users.noreply.github.com",
          nameScope: "global",
          emailScope: "global",
          configured: true,
        };
      }
      if (cmd === "github_publish_repo") {
        return {
          fullName: "myismu/demo",
          htmlUrl: "https://github.com/myismu/demo",
          cloneUrl: "https://github.com/myismu/demo.git",
          isPrivate: true,
          pushed: true,
          pushError: null,
          message: "已发布到 GitHub：myismu/demo",
          summary: {
            isRepo: true,
            repoRoot: "E:/demo/test",
            branch: "main",
            detached: false,
            isUnborn: false,
            upstream: "origin/main",
            hasRemote: true,
            remoteUrl: "https://github.com/myismu/demo.git",
            ahead: 0,
            behind: 0,
            stagedCount: 0,
            unstagedCount: 0,
            untrackedCount: 0,
            conflictCount: 0,
            totalChanges: 0,
          },
        };
      }
      return null;
    });

    await github.syncToGlobalGitIdentity("mufeng", "42+myismu@users.noreply.github.com");
    expect(mockedInvoke).toHaveBeenCalledWith("git_set_identity", {
      workingDir: "",
      name: "mufeng",
      email: "42+myismu@users.noreply.github.com",
      scope: "global",
    });

    const pub = await github.publishRepo("E:/demo/test", "demo", "测试项目", true);
    expect(pub.fullName).toBe("myismu/demo");
    expect(mockedInvoke).toHaveBeenCalledWith("github_publish_repo", {
      workingDir: "E:/demo/test",
      name: "demo",
      description: "测试项目",
      isPrivate: true,
    });
  });

  it("退出登录清空登录状态、权限标记与仓库列表缓存", async () => {
    const github = useGitHubStore();
    mockedInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === "github_list_repos") {
        return [
          {
            id: 1,
            name: "JarvisAgent",
            fullName: "myismu/JarvisAgent",
            description: "Desktop AI workspace",
            isPrivate: true,
            defaultBranch: "master",
            cloneUrl: "https://github.com/myismu/JarvisAgent.git",
            htmlUrl: "https://github.com/myismu/JarvisAgent",
            language: "Rust",
            updatedAt: "2026-12-01T10:00:00Z",
          },
        ];
      }
      if (cmd === "github_start_clone") {
        return {
          taskId: "clone-1-1700000000000",
          repoName: "JarvisAgent",
          cloneUrl: "https://github.com/myismu/JarvisAgent.git",
          targetDir: "E:/work/JarvisAgent",
          shallow: true,
          status: "running",
          phase: "preparing",
          percent: null,
          transferred: null,
          speed: null,
          detail: null,
          error: null,
          project: null,
          startedAt: 1700000000000,
          updatedAt: 1700000000000,
        } satisfies GitHubCloneTask;
      }
      if (cmd === "github_cancel_clone") {
        return {
          taskId: "clone-1-1700000000000",
          repoName: "JarvisAgent",
          cloneUrl: "https://github.com/myismu/JarvisAgent.git",
          targetDir: "E:/work/JarvisAgent",
          shallow: true,
          status: "cancelling",
          phase: "receiving",
          percent: 64,
          transferred: "42.30 MiB",
          speed: null,
          detail: null,
          error: null,
          project: null,
          startedAt: 1700000000000,
          updatedAt: 1700000002000,
        } satisfies GitHubCloneTask;
      }
      if (cmd === "github_dismiss_clone_task") return true;
      if (cmd === "github_clear_finished_clone_tasks") return 1;
      if (cmd === "github_logout") return makeAuthState();
      return null;
    });

    const list = await github.loadRepos("Jarvis", 1, 50);
    expect(list).toHaveLength(1);
    expect(github.repos).toHaveLength(1);
    expect(github.reposLoaded).toBe(true);
    expect(mockedInvoke).toHaveBeenCalledWith("github_list_repos", {
      query: "Jarvis",
      page: 1,
      perPage: 50,
    });

    const task = await github.startClone(
      "https://github.com/myismu/JarvisAgent.git",
      "E:/work",
      "JarvisAgent",
      true,
    );
    expect(task.taskId).toBe("clone-1-1700000000000");
    expect(github.activeCloneTasks).toHaveLength(1);
    expect(mockedInvoke).toHaveBeenCalledWith("github_start_clone", {
      cloneUrl: "https://github.com/myismu/JarvisAgent.git",
      parentDir: "E:/work",
      folderName: "JarvisAgent",
      shallow: true,
    });

    // 推送实时进度与完成终态，验证乱序旧包不会覆盖终态且仅提示一次
    capturedCloneHandler?.({
      payload: {
        ...task,
        phase: "receiving",
        percent: 64,
        transferred: "42.30 MiB",
        speed: "8.15 MiB/s",
        updatedAt: 1700000001000,
      },
    });
    expect(github.cloneTasks[0].percent).toBe(64);
    expect(github.cloneTasks[0].speed).toBe("8.15 MiB/s");

    capturedCloneHandler?.({
      payload: {
        ...task,
        status: "completed",
        phase: "done",
        percent: 100,
        project: {
          id: "proj-1",
          name: "JarvisAgent",
          path: "E:/work/JarvisAgent",
          createdAt: 1700000000,
          updatedAt: 1700000000,
          sessionCount: 0,
        },
        updatedAt: 1700000003000,
      },
    });
    expect(github.activeCloneTasks).toHaveLength(0);
    expect(github.finishedCloneTasks).toHaveLength(1);
    expect(toasts.value.some((item) => item.message.includes("JarvisAgent"))).toBe(true);

    // 乱序迟到的运行中进度包不得回退已完成的终态
    capturedCloneHandler?.({
      payload: {
        ...task,
        status: "running",
        phase: "receiving",
        percent: 80,
        updatedAt: 1700000001500,
      },
    });
    expect(github.cloneTasks[0].status).toBe("completed");

    await github.clearFinishedCloneTasks();
    expect(github.cloneTasks).toHaveLength(0);

    const next = await github.logout();
    expect(next.loggedIn).toBe(false);
    expect(github.loggedIn).toBe(false);
    expect(github.profile).toBeNull();
    expect(github.hasRepoScope).toBe(false);
    expect(github.repos).toHaveLength(0);
    expect(github.reposLoaded).toBe(false);
  });

  it("支持探测当前 GitHub 仓库、起草与创建 PR、拉取 PR 详情、AI 代码审查与提交评审", async () => {
    const github = useGitHubStore();
    const prSummary = {
      number: 42,
      title: "feat: add PR review",
      state: "open",
      draft: false,
      merged: false,
      authorLogin: "myismu",
      authorAvatar: "",
      repoFullName: "myismu/JarvisAgent",
      headBranch: "feat/review",
      baseBranch: "master",
      htmlUrl: "https://github.com/myismu/JarvisAgent/pull/42",
      updatedAt: "2026-12-02T03:00:00Z",
      additions: 120,
      deletions: 10,
      changedFiles: 3,
    };

    mockedInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === "github_parse_repo_from_dir") {
        return {
          owner: "myismu",
          repo: "JarvisAgent",
          fullName: "myismu/JarvisAgent",
          defaultBranch: "master",
          remoteUrl: "https://github.com/myismu/JarvisAgent.git",
        };
      }
      if (cmd === "github_generate_pr_draft") {
        return { title: "feat: add PR review", body: "## 改动", model: "gpt-4o-mini" };
      }
      if (cmd === "github_create_pr") return prSummary;
      if (cmd === "github_list_prs") {
        return { items: [prSummary], page: 1, perPage: 30, hasMore: false };
      }
      if (cmd === "github_get_pr_detail") {
        return {
          summary: prSummary,
          body: "## 改动",
          files: [
            {
              filename: "src/app.ts",
              status: "modified",
              additions: 5,
              deletions: 1,
              patch: "@@ -1,2 +1,6 @@\n+const x = 1;",
            },
          ],
          comments: [],
          reviewComments: [],
        };
      }
      if (cmd === "github_ai_review_pr") {
        return {
          summary: "整体良好",
          model: "claude-sonnet",
          findings: [
            {
              severity: "warning",
              file: "src/app.ts",
              line: 2,
              title: "缺少空值检查",
              explanation: "可能为 null",
              suggestedFix: "增加守卫判断",
            },
          ],
        };
      }
      if (cmd === "github_submit_pr_review") return undefined;
      return null;
    });

    const repoRef = await github.detectRepoFromDir("E:/demo/JarvisAgent");
    expect(repoRef?.fullName).toBe("myismu/JarvisAgent");
    expect(github.currentRepoRef?.defaultBranch).toBe("master");

    const draft = await github.generatePrDraft("E:/demo/JarvisAgent", "master");
    expect(draft.title).toBe("feat: add PR review");

    const created = await github.createPr(
      "E:/demo/JarvisAgent",
      "feat: add PR review",
      "## 改动",
      "feat/review",
      "master",
      false,
    );
    expect(created.number).toBe(42);

    await github.loadPrs("repo", "myismu/JarvisAgent");
    expect(github.prs).toHaveLength(1);
    expect(mockedInvoke).toHaveBeenCalledWith("github_list_prs", {
      scope: "repo",
      repoFullName: "myismu/JarvisAgent",
      page: 1,
      perPage: 30,
    });

    await github.loadPrs("created", "myismu/JarvisAgent");
    expect(mockedInvoke).toHaveBeenCalledWith("github_list_prs", {
      scope: "created",
      repoFullName: "myismu/JarvisAgent",
      page: 1,
      perPage: 30,
    });

    await github.loadPrDetail("myismu", "JarvisAgent", 42);
    expect(github.selectedPrDetail?.files).toHaveLength(1);

    const review = await github.runAiReviewPr("myismu", "JarvisAgent", 42, "关注安全");
    expect(review.findings).toHaveLength(1);
    expect(github.aiReviewResult?.model).toBe("claude-sonnet");

    await github.submitPrReview("myismu", "JarvisAgent", 42, "COMMENT", "LGTM", [
      { path: "src/app.ts", line: 2, body: "建议加空值检查" },
    ]);
    expect(mockedInvoke).toHaveBeenCalledWith("github_submit_pr_review", {
      owner: "myismu",
      repo: "JarvisAgent",
      number: 42,
      event: "COMMENT",
      body: "LGTM",
      inlineComments: [{ path: "src/app.ts", line: 2, body: "建议加空值检查" }],
    });
  });

  it("支持第三阶段 Issues 列表详情、Actions 流水线与失败日志、AI Release 发版日志与发布", async () => {
    const github = useGitHubStore();
    const issueSummary = {
      number: 7,
      title: "修复窗口缩放卡顿",
      state: "open",
      authorLogin: "myismu",
      authorAvatar: "",
      assignees: ["myismu"],
      labels: [{ name: "bug", color: "d73a4a" }],
      commentsCount: 1,
      htmlUrl: "https://github.com/myismu/JarvisAgent/issues/7",
      updatedAt: "2026-12-02T03:00:00Z",
      suggestedBranch: "fix/issue-7",
    };

    mockedInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === "github_list_issues") {
        return { items: [issueSummary], page: 1, perPage: 30, hasMore: false };
      }
      if (cmd === "github_get_issue_detail") {
        return { summary: issueSummary, body: "详细复现步骤", comments: [] };
      }
      if (cmd === "github_list_workflow_runs") {
        return [
          {
            id: 901,
            name: "CI",
            displayTitle: "feat: stage 3",
            headBranch: "master",
            headSha: "abcdef123456",
            event: "push",
            actorLogin: "myismu",
            actorAvatar: "",
            status: "completed",
            conclusion: "failure",
            htmlUrl: "https://github.com/myismu/JarvisAgent/actions/runs/901",
            createdAt: "2026-12-02T03:00:00Z",
            runStartedAt: "2026-12-02T03:00:10Z",
            updatedAt: "2026-12-02T03:05:00Z",
            runNumber: 12,
            runAttempt: 1,
          },
        ];
      }
      if (cmd === "github_get_failed_job_logs") {
        return {
          runId: 901,
          jobId: 9011,
          jobName: "rust-test",
          failedSteps: ["#4: cargo test"],
          logExcerpt: "assertion failed at line 42",
          htmlUrl: "https://github.com/myismu/JarvisAgent/actions/runs/901/job/9011",
        };
      }
      if (cmd === "github_generate_release_notes") {
        return {
          title: "v0.9.2 - GitHub 工作台",
          body: "## 新增功能\n- AI 代码审查与自动化闭环",
          previousTag: "v0.9.1",
          model: "gpt-4o-mini",
        };
      }
      if (cmd === "github_create_release") {
        return {
          id: 500,
          tagName: "v0.9.2",
          name: "v0.9.2 - GitHub 工作台",
          htmlUrl: "https://github.com/myismu/JarvisAgent/releases/tag/v0.9.2",
          draft: false,
          prerelease: false,
        };
      }
      if (cmd === "github_logout") return makeAuthState();
      return null;
    });

    await github.loadIssues("myismu", "JarvisAgent", "open", "myismu");
    expect(github.issues).toHaveLength(1);
    expect(github.issues[0].suggestedBranch).toBe("fix/issue-7");

    await github.loadIssueDetail("myismu", "JarvisAgent", 7);
    expect(github.selectedIssueDetail?.body).toBe("详细复现步骤");

    await github.loadWorkflowRuns("myismu", "JarvisAgent", "master");
    expect(github.workflowRuns).toHaveLength(1);
    expect(github.workflowRuns[0].conclusion).toBe("failure");

    const failedLog = await github.fetchFailedJobLogs("myismu", "JarvisAgent", 901);
    expect(failedLog.failedSteps).toEqual(["#4: cargo test"]);

    const notes = await github.generateReleaseNotes("E:/demo/JarvisAgent", "v0.9.2", "v0.9.1");
    expect(notes.previousTag).toBe("v0.9.1");

    const rel = await github.createRelease(
      "myismu",
      "JarvisAgent",
      "v0.9.2",
      notes.title,
      notes.body,
      false,
      false,
    );
    expect(rel.tagName).toBe("v0.9.2");

    await github.logout();
    expect(github.issues).toHaveLength(0);
    expect(github.workflowRuns).toHaveLength(0);
  });

  it("切换项目目录时立即清空旧仓库 PR/AI审查/Issue/CI 状态并丢弃旧仓库晚到响应", async () => {
    const github = useGitHubStore();
    const resolvers: {
      prDetail?: (val: unknown) => void;
      aiReview?: (val: unknown) => void;
      issueDetail?: (val: unknown) => void;
    } = {};

    const repoAPr = {
      number: 10201,
      title: "fix(mcp): retry only unfinished batch imports",
      state: "open",
      draft: false,
      merged: false,
      authorLogin: "alice",
      authorAvatar: "",
      repoFullName: "owner/cc-switch",
      headBranch: "fix/retry",
      baseBranch: "main",
      htmlUrl: "https://github.com/owner/cc-switch/pull/10201",
      updatedAt: "2026-12-02T03:00:00Z",
      additions: 64,
      deletions: 3,
      changedFiles: 2,
    };
    const repoAIssue = {
      number: 10193,
      title: "[Bug][Skills] 本地预览能找到技能",
      state: "open",
      authorLogin: "bob",
      authorAvatar: "",
      assignees: [],
      labels: [],
      commentsCount: 0,
      htmlUrl: "https://github.com/owner/cc-switch/issues/10193",
      updatedAt: "2026-12-02T03:00:00Z",
      suggestedBranch: "fix/issue-10193",
    };

    mockedInvoke.mockImplementation((cmd: string, args?: unknown) => {
      const payload = (args && typeof args === "object" ? args : {}) as Record<string, unknown>;
      if (cmd === "github_parse_repo_from_dir") {
        if (payload.workingDir === "E:/work/cc-switch") {
          return Promise.resolve({
            owner: "owner",
            repo: "cc-switch",
            fullName: "owner/cc-switch",
            defaultBranch: "main",
            remoteUrl: "https://github.com/owner/cc-switch.git",
          });
        }
        return Promise.resolve({
          owner: "myismu",
          repo: "test",
          fullName: "myismu/test",
          defaultBranch: "master",
          remoteUrl: "https://github.com/myismu/test.git",
        });
      }
      if (cmd === "github_list_prs") {
        return Promise.resolve({ items: [repoAPr], page: 1, perPage: 30, hasMore: true });
      }
      if (cmd === "github_list_issues") {
        return Promise.resolve({ items: [repoAIssue], page: 1, perPage: 30, hasMore: true });
      }
      if (cmd === "github_list_workflow_runs") {
        return Promise.resolve([
          {
            id: 1,
            name: "CI",
            displayTitle: "build",
            headBranch: "main",
            headSha: "1234567890",
            event: "push",
            actorLogin: "alice",
            actorAvatar: "",
            status: "completed",
            conclusion: "success",
            htmlUrl: "https://github.com/owner/cc-switch/actions/runs/1",
            createdAt: "2026-12-02T03:00:00Z",
            runStartedAt: "2026-12-02T03:00:02Z",
            updatedAt: "2026-12-02T03:01:00Z",
            runNumber: 1,
            runAttempt: 1,
          },
        ]);
      }
      if (cmd === "github_get_pr_detail") {
        return new Promise((resolve) => {
          resolvers.prDetail = resolve;
        });
      }
      if (cmd === "github_ai_review_pr") {
        return new Promise((resolve) => {
          resolvers.aiReview = resolve;
        });
      }
      if (cmd === "github_get_issue_detail") {
        return new Promise((resolve) => {
          resolvers.issueDetail = resolve;
        });
      }
      return Promise.resolve(null);
    });

    // 先在项目 A（cc-switch）中填充列表并发起三路慢请求
    await github.detectRepoFromDir("E:/work/cc-switch");
    await github.loadPrs("repo", "owner/cc-switch");
    await github.loadIssues("owner", "cc-switch", "open");
    await github.loadWorkflowRuns("owner", "cc-switch", "main");
    const slowPrPromise = github.loadPrDetail("owner", "cc-switch", 10201);
    const slowAiPromise = github.runAiReviewPr("owner", "cc-switch", 10201);
    const slowIssuePromise = github.loadIssueDetail("owner", "cc-switch", 10193);

    expect(github.prs).toHaveLength(1);
    expect(github.issues).toHaveLength(1);
    expect(github.workflowRuns).toHaveLength(1);

    // 切换到项目 B（myismu/test）：同步阶段就应清空全部旧仓库视图态
    const switchPromise = github.detectRepoFromDir("E:/work/test");
    expect(github.prs).toHaveLength(0);
    expect(github.selectedPrDetail).toBeNull();
    expect(github.aiReviewResult).toBeNull();
    expect(github.issues).toHaveLength(0);
    expect(github.selectedIssueDetail).toBeNull();
    expect(github.workflowRuns).toHaveLength(0);
    expect(github.loadingPrDetail).toBe(false);
    expect(github.reviewingPr).toBe(false);
    expect(github.loadingIssueDetail).toBe(false);

    await switchPromise;
    expect(github.currentRepoRef?.fullName).toBe("myismu/test");

    // 模拟项目 A 的慢请求在切换之后才晚到返回：不得污染项目 B 的状态
    resolvers.prDetail?.({
      summary: repoAPr,
      body: "stale pr",
      files: [],
      comments: [],
      reviewComments: [],
    });
    resolvers.aiReview?.({
      summary: "stale ai",
      model: "claude",
      findings: [],
    });
    resolvers.issueDetail?.({
      summary: repoAIssue,
      body: "stale issue",
      comments: [],
    });
    await Promise.all([slowPrPromise, slowAiPromise, slowIssuePromise]);

    expect(github.selectedPrDetail).toBeNull();
    expect(github.aiReviewResult).toBeNull();
    expect(github.selectedIssueDetail).toBeNull();
  });

  it("支持拉取仓库真实标签、AI 标签感知起草与创建新 Issue 并传递完整 IPC 参数", async () => {
    const github = useGitHubStore();
    const createdIssue = {
      number: 18,
      title: "fix: 修复审查面板讨论区长评论无法滚动",
      state: "open",
      authorLogin: "myismu",
      authorAvatar: "",
      assignees: ["myismu"],
      labels: [{ name: "bug", color: "d73a4a", description: "Something isn't working" }],
      commentsCount: 0,
      htmlUrl: "https://github.com/myismu/JarvisAgent/issues/18",
      updatedAt: "2026-12-02T06:00:00Z",
      suggestedBranch: "fix/issue-18",
    };

    mockedInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === "github_list_repo_labels") {
        return [
          { name: "bug", color: "d73a4a", description: "Something isn't working" },
          { name: "enhancement", color: "a2eeef", description: "New feature or request" },
        ];
      }
      if (cmd === "github_generate_issue_draft") {
        return {
          title: "fix: 修复审查面板讨论区长评论无法滚动",
          body: "## 问题描述\n长评论被底部面板挤压裁切",
          suggestedLabels: ["bug"],
          model: "deepseek-flash",
        };
      }
      if (cmd === "github_create_issue") {
        return createdIssue;
      }
      return null;
    });

    const labels = await github.loadRepoLabels("myismu", "JarvisAgent");
    expect(labels).toHaveLength(2);
    expect(github.repoLabels[0].description).toBe("Something isn't working");
    expect(mockedInvoke).toHaveBeenCalledWith("github_list_repo_labels", {
      owner: "myismu",
      repo: "JarvisAgent",
    });

    const draft = await github.generateIssueDraft(
      "E:/demo/JarvisAgent",
      "评论面板滑不动",
      "bug",
      ["bug", "enhancement"],
    );
    expect(draft.title).toContain("无法滚动");
    expect(draft.suggestedLabels).toEqual(["bug"]);
    expect(github.draftingIssue).toBe(false);
    expect(mockedInvoke).toHaveBeenCalledWith("github_generate_issue_draft", {
      workingDir: "E:/demo/JarvisAgent",
      rawIdea: "评论面板滑不动",
      kind: "bug",
      availableLabels: ["bug", "enhancement"],
    });

    const created = await github.createIssue(
      "myismu",
      "JarvisAgent",
      draft.title,
      draft.body,
      draft.suggestedLabels,
      true,
    );
    expect(created.number).toBe(18);
    expect(created.suggestedBranch).toBe("fix/issue-18");
    expect(github.busyAction).toBeNull();
    expect(mockedInvoke).toHaveBeenCalledWith("github_create_issue", {
      owner: "myismu",
      repo: "JarvisAgent",
      title: draft.title,
      body: draft.body,
      labels: ["bug"],
      assignToSelf: true,
    });

    // 重置仓库态时应同步清空仓库标签缓存，避免切项目串台
    github.resetRepoScopedState();
    expect(github.repoLabels).toHaveLength(0);
  });

  it("loadPrs 与 loadIssues 支持分页续载并按唯一键去重", async () => {
    const github = useGitHubStore();
    mockedInvoke.mockImplementation(async (cmd: string, args?: unknown) => {
      const payload = (args && typeof args === "object" ? args : {}) as Record<string, unknown>;
      if (cmd === "github_list_prs") {
        const page = Number(payload.page ?? 1);
        return {
          items: [
            {
              number: page,
              title: `PR #${page}`,
              state: "open",
              draft: false,
              merged: false,
              authorLogin: "alice",
              authorAvatar: "",
              repoFullName: "owner/repo",
              headBranch: `feat/${page}`,
              baseBranch: "main",
              htmlUrl: `https://github.com/owner/repo/pull/${page}`,
              updatedAt: "2026-12-02T03:00:00Z",
              additions: 1,
              deletions: 0,
              changedFiles: 1,
            },
          ],
          page,
          perPage: Number(payload.perPage ?? 30),
          hasMore: page === 1,
        };
      }
      if (cmd === "github_list_issues") {
        const page = Number(payload.page ?? 1);
        return {
          items: [
            {
              number: page * 10,
              title: `Issue #${page * 10}`,
              state: "open",
              authorLogin: "bob",
              authorAvatar: "",
              assignees: [],
              labels: [],
              commentsCount: 0,
              htmlUrl: `https://github.com/owner/repo/issues/${page * 10}`,
              updatedAt: "2026-12-02T03:00:00Z",
              suggestedBranch: `feat/issue-${page * 10}`,
            },
          ],
          page,
          perPage: Number(payload.perPage ?? 30),
          hasMore: page === 1,
        };
      }
      return null;
    });

    await github.loadPrs("repo", "owner/repo", false);
    expect(github.prs.map((p) => p.number)).toEqual([1]);
    expect(github.hasMorePrs).toBe(true);
    await github.loadPrs("repo", "owner/repo", true);
    expect(github.prs.map((p) => p.number)).toEqual([1, 2]);
    expect(github.hasMorePrs).toBe(false);

    await github.loadIssues("owner", "repo", "open", null, false);
    expect(github.issues.map((i) => i.number)).toEqual([10]);
    expect(github.hasMoreIssues).toBe(true);
    await github.loadIssues("owner", "repo", "open", null, true);
    expect(github.issues.map((i) => i.number)).toEqual([10, 20]);
    expect(github.hasMoreIssues).toBe(false);
  });

  it("支持拉取 Actions 作业明细、请求停止与强制停止流水线，并在切换仓库时清空缓存", async () => {
    const github = useGitHubStore();
    mockedInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === "github_list_workflow_jobs") {
        return [
          {
            id: 5001,
            name: "rust-check",
            status: "in_progress",
            conclusion: null,
            htmlUrl: "https://github.com/myismu/JarvisAgent/actions/runs/901/job/5001",
            startedAt: "2026-12-03T06:30:00Z",
            completedAt: null,
            labels: ["ubuntu-latest"],
            steps: [
              {
                name: "Checkout",
                status: "completed",
                conclusion: "success",
                number: 1,
                startedAt: "2026-12-03T06:30:00Z",
                completedAt: "2026-12-03T06:30:04Z",
              },
            ],
          },
        ];
      }
      if (cmd === "github_cancel_workflow_run") {
        return undefined;
      }
      return null;
    });

    const jobs = await github.loadWorkflowJobs("myismu", "JarvisAgent", 901);
    expect(jobs).toHaveLength(1);
    expect(github.workflowJobsByRun[901]?.[0].name).toBe("rust-check");
    expect(mockedInvoke).toHaveBeenCalledWith("github_list_workflow_jobs", {
      owner: "myismu",
      repo: "JarvisAgent",
      runId: 901,
    });

    await github.cancelWorkflowRun("myismu", "JarvisAgent", 901, false);
    expect(mockedInvoke).toHaveBeenCalledWith("github_cancel_workflow_run", {
      owner: "myismu",
      repo: "JarvisAgent",
      runId: 901,
      force: false,
    });

    await github.cancelWorkflowRun("myismu", "JarvisAgent", 901, true);
    expect(mockedInvoke).toHaveBeenCalledWith("github_cancel_workflow_run", {
      owner: "myismu",
      repo: "JarvisAgent",
      runId: 901,
      force: true,
    });
    expect(github.cancellingRunIds[901]).toBeUndefined();

    github.resetRepoScopedState();
    expect(github.workflowJobsByRun).toEqual({});
  });
});
