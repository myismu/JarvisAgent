// @vitest-environment happy-dom
/**
 * GitActionsModal.vue 与 githubActions.ts 单元测试
 *
 * 覆盖核心行为：
 * 1. 默认拉取全仓库全部流水线（branch = null），同时展示分支 CI 与标签 Release 活跃运行，避免遗漏发版任务
 * 2. 主标题突出显示 displayTitle，副行展示工作流/编号/短提交哈希/触发人，且已取消等状态完整中文化
 * 3. 支持切换「当前分支」筛选、展开查看 Jobs/Steps 精确耗时明细
 * 4. 点击「停止」弹出二次确认并调用标准取消接口，受理后显示绿色提示条且对仍在活跃的运行升级为「强制停止」
 */
import { nextTick } from "vue";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { invoke } from "@tauri-apps/api/core";
import GitActionsModal from "../GitActionsModal.vue";
import { useGitStore } from "../../../stores/git";
import { useGitHubStore } from "../../../stores/github";
import { createTestPlugins } from "../../../test-utils/componentTestHelper";
import {
  computeWorkflowRunDurationMs,
  formatDurationCompact,
} from "../../../utils/githubActions";
import type { GitHubWorkflowJob, GitHubWorkflowRun } from "../../../types";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const mockedInvoke = vi.mocked(invoke);

function makeRun(overrides: Partial<GitHubWorkflowRun> = {}): GitHubWorkflowRun {
  return {
    id: 1001,
    name: "Release",
    displayTitle: "chore(release): 发布 v0.13.1",
    headBranch: "v0.13.1",
    headSha: "b0dae1e987654321",
    event: "push",
    actorLogin: "myismu",
    actorAvatar: "",
    status: "in_progress",
    conclusion: null,
    htmlUrl: "https://github.com/myismu/JarvisAgent/actions/runs/1001",
    createdAt: "2026-12-03T06:30:00Z",
    runStartedAt: "2026-12-03T06:30:05Z",
    updatedAt: "2026-12-03T06:33:00Z",
    runNumber: 30,
    runAttempt: 1,
    ...overrides,
  };
}

describe("GitActionsModal.vue 排版、耗时、作业展开与停止运行交互", () => {
  const wrappers: VueWrapper[] = [];

  beforeEach(() => {
    mockedInvoke.mockReset();
  });

  afterEach(() => {
    while (wrappers.length > 0) {
      wrappers.pop()?.unmount();
    }
    document.body.innerHTML = "";
  });

  async function mountModal(
    runs: GitHubWorkflowRun[],
    jobsByRun: Record<number, GitHubWorkflowJob[]> = {},
    jobLogsById: Record<number, { jobId: number; content: string; truncated: boolean; totalBytes: number }> = {},
  ) {
    const { plugins, pinia } = createTestPlugins();
    const git = useGitStore(pinia);
    const github = useGitHubStore(pinia);

    git.workingDir = "E:/demo/JarvisAgent";
    git.summary = {
      isRepo: true,
      repoRoot: "E:/demo/JarvisAgent",
      branch: "master",
      detached: false,
      isUnborn: false,
      upstream: "origin/master",
      hasRemote: true,
      remoteUrl: "https://github.com/myismu/JarvisAgent.git",
      ahead: 0,
      behind: 0,
      stagedCount: 0,
      unstagedCount: 0,
      untrackedCount: 0,
      conflictCount: 0,
      totalChanges: 0,
    };
    github.authState.loggedIn = true;
    github.authState.hasRepoScope = true;
    github.currentRepoRef = {
      owner: "myismu",
      repo: "JarvisAgent",
      fullName: "myismu/JarvisAgent",
      defaultBranch: "master",
      remoteUrl: "https://github.com/myismu/JarvisAgent.git",
    };

    mockedInvoke.mockImplementation(async (cmd: string, args?: unknown) => {
      const payload = (args && typeof args === "object" ? args : {}) as Record<string, unknown>;
      if (cmd === "github_list_workflow_runs") {
        const branch = payload.branch as string | null;
        return branch ? runs.filter((r) => r.headBranch === branch) : runs;
      }
      if (cmd === "github_list_workflow_jobs") {
        const runId = Number(payload.runId);
        return jobsByRun[runId] ?? [];
      }
      if (cmd === "github_cancel_workflow_run") {
        return undefined;
      }
      if (cmd === "github_get_job_logs") {
        const jobId = Number(payload.jobId);
        return jobLogsById[jobId] ?? { jobId, content: "", truncated: false, totalBytes: 0 };
      }
      return null;
    });

    const wrapper = mount(GitActionsModal, {
      attachTo: document.body,
      props: { open: true },
      global: { plugins },
    });
    wrappers.push(wrapper);
    await flushPromises();
    return { wrapper, git, github };
  }

  it("默认加载全部流水线，正确展示 3 条运行中任务、完整提交主标题、耗时与中文化状态", async () => {
    const sampleRuns: GitHubWorkflowRun[] = [
      makeRun({ id: 1001, name: "Release", runNumber: 30, headBranch: "v0.13.1", status: "in_progress" }),
      makeRun({ id: 1002, name: "CI", runNumber: 40, headBranch: "master", status: "in_progress" }),
      makeRun({
        id: 1003,
        name: "Release",
        runNumber: 29,
        displayTitle: "chore(release): 发布 v0.13.0",
        headBranch: "v0.13.0",
        headSha: "283d86400000",
        status: "in_progress",
      }),
      makeRun({
        id: 1004,
        name: "CI",
        runNumber: 39,
        displayTitle: "chore(release): 发布 v0.13.0",
        headBranch: "master",
        headSha: "283d86400000",
        status: "completed",
        conclusion: "failure",
        createdAt: "2026-12-03T06:22:00Z",
        runStartedAt: "2026-12-03T06:22:00Z",
        updatedAt: "2026-12-03T06:23:14Z",
      }),
      makeRun({
        id: 1005,
        name: "CI",
        runNumber: 38,
        displayTitle: "feat(sidebar): 收敛项目行悬停操作菜单并修复重命名无变更写入",
        headBranch: "master",
        headSha: "c27725100000",
        status: "completed",
        conclusion: "cancelled",
        createdAt: "2026-12-03T06:20:00Z",
        runStartedAt: "2026-12-03T06:20:03Z",
        updatedAt: "2026-12-03T06:21:00Z",
      }),
    ];

    await mountModal(sampleRuns);

    // 默认按全仓库查询（branch = null），一次性拿到全部 5 条含 3 条运行中任务
    expect(mockedInvoke).toHaveBeenCalledWith("github_list_workflow_runs", {
      owner: "myismu",
      repo: "JarvisAgent",
      branch: null,
      perPage: 30,
    });

    const modalEl = document.body.querySelector(".ci-modal")!;
    expect(modalEl.textContent).toContain("3 个运行中");

    const cards = modalEl.querySelectorAll(".run-card");
    expect(cards).toHaveLength(5);

    // 主标题区域直接展示提交标题，副行展示工作流、短 SHA 与触发人
    expect(cards[0].querySelector(".run-title-primary")?.textContent?.trim()).toBe(
      "chore(release): 发布 v0.13.1",
    );
    expect(cards[0].querySelector(".run-meta-line")?.textContent).toContain("Release");
    expect(cards[0].querySelector(".run-meta-line")?.textContent).toContain("b0dae1e");
    expect(cards[0].querySelector(".run-meta-line")?.textContent).toContain("myismu");
    expect(cards[0].querySelector(".run-ref-pill")?.textContent?.trim()).toBe("v0.13.1");

    // 已完成任务精确展示执行耗时（1m 14s）与中文「已取消」（不再残留英文 cancelled）
    expect(cards[3].querySelector(".timing-duration")?.textContent?.trim()).toBe("1m 14s");
    expect(cards[4].querySelector(".run-status-pill")?.textContent?.trim()).toBe("已取消");
    expect(cards[4].querySelector(".timing-duration")?.textContent?.trim()).toBe("57s");

    // 切换到「当前分支（master）」后按 master 过滤
    const scopeTabs = modalEl.querySelectorAll<HTMLButtonElement>(".scope-tab");
    scopeTabs[1].click();
    await flushPromises();
    expect(mockedInvoke).toHaveBeenCalledWith("github_list_workflow_runs", {
      owner: "myismu",
      repo: "JarvisAgent",
      branch: "master",
      perPage: 30,
    });
    expect(modalEl.querySelectorAll(".run-card")).toHaveLength(3);
  });

  it("点击运行行展开 Jobs 与 Steps 精确耗时明细，点击停止触发二次确认并支持升级为强制停止", async () => {
    const activeRun = makeRun({ id: 2001, name: "Release", runNumber: 30, status: "in_progress" });
    const jobsByRun: Record<number, GitHubWorkflowJob[]> = {
      2001: [
        {
          id: 9001,
          name: "build-windows",
          status: "in_progress",
          conclusion: null,
          htmlUrl: "https://github.com/myismu/JarvisAgent/actions/runs/2001/job/9001",
          startedAt: "2026-12-03T06:30:06Z",
          completedAt: null,
          labels: ["windows-latest"],
          steps: [
            {
              name: "Checkout repository",
              status: "completed",
              conclusion: "success",
              number: 1,
              startedAt: "2026-12-03T06:30:06Z",
              completedAt: "2026-12-03T06:30:18Z",
            },
            {
              name: "Build Tauri bundle",
              status: "in_progress",
              conclusion: null,
              number: 2,
              startedAt: "2026-12-03T06:30:18Z",
              completedAt: null,
            },
          ],
        },
      ],
    };

    await mountModal([activeRun], jobsByRun);

    const modalEl = document.body.querySelector(".ci-modal")!;
    const rowMain = modalEl.querySelector<HTMLElement>(".run-row-main")!;
    rowMain.click();
    await flushPromises();
    await nextTick();

    // 展开后自动加载 Jobs 并展开活跃作业的 Steps 明细
    expect(mockedInvoke).toHaveBeenCalledWith("github_list_workflow_jobs", {
      owner: "myismu",
      repo: "JarvisAgent",
      runId: 2001,
    });
    const jobsPanel = modalEl.querySelector(".run-jobs-panel")!;
    expect(jobsPanel.textContent).toContain("build-windows");
    expect(jobsPanel.textContent).toContain("windows-latest");
    expect(jobsPanel.textContent).toContain("Checkout repository");
    expect(jobsPanel.textContent).toContain("12s");

    // 点击「停止」弹出二次确认框（不直接调后端）
    const cancelBtn = modalEl.querySelector<HTMLButtonElement>(".cancel-run-btn")!;
    expect(cancelBtn.textContent?.trim()).toBe("停止");
    cancelBtn.click();
    await nextTick();

    const confirmBtn = document.body.querySelector<HTMLButtonElement>(".confirm-modal .confirm-btn")!;
    expect(confirmBtn).not.toBeNull();
    expect(document.body.querySelector(".confirm-modal")?.textContent).toContain("Release #30");

    // 确认后发送标准取消请求（force = false），展示绿色反馈横幅，并将按钮升级为「强制停止」
    confirmBtn.click();
    await flushPromises();

    expect(mockedInvoke).toHaveBeenCalledWith("github_cancel_workflow_run", {
      owner: "myismu",
      repo: "JarvisAgent",
      runId: 2001,
      force: false,
    });
    expect(modalEl.querySelector(".ci-notice")?.textContent).toContain("Release #30");
    expect(modalEl.querySelector(".cancel-run-btn")?.textContent?.trim()).toBe("强制停止");

    // 再次点击「强制停止」并确认，发送 force = true
    modalEl.querySelector<HTMLButtonElement>(".cancel-run-btn")!.click();
    await nextTick();
    document.body.querySelector<HTMLButtonElement>(".confirm-modal .confirm-btn")!.click();
    await flushPromises();

    expect(mockedInvoke).toHaveBeenCalledWith("github_cancel_workflow_run", {
      owner: "myismu",
      repo: "JarvisAgent",
      runId: 2001,
      force: true,
    });
  });

  it("纯函数耗时计算与格式化在运行中、已完成及小时级边界下均准确无误", () => {
    const finished = makeRun({
      status: "completed",
      conclusion: "success",
      runStartedAt: "2026-12-03T06:00:00Z",
      updatedAt: "2026-12-03T06:37:11Z",
    });
    expect(formatDurationCompact(computeWorkflowRunDurationMs(finished))).toBe("37m 11s");

    const running = makeRun({
      status: "in_progress",
      runStartedAt: "2026-12-03T06:30:00Z",
    });
    const now = Date.parse("2026-12-03T07:35:10Z");
    expect(formatDurationCompact(computeWorkflowRunDurationMs(running, now))).toBe("1h 5m");
  });

  it("点击任意步骤直接在其正下方就地展开日志，且同秒 0s 后置步骤绝不串入上一步日志", async () => {
    const failedRun = makeRun({
      id: 3001,
      name: "CI",
      runNumber: 52,
      status: "completed",
      conclusion: "failure",
      displayTitle: "chore(release): v0.17.0",
    });

    const jobsByRun: Record<number, GitHubWorkflowJob[]> = {
      3001: [
        {
          id: 9001,
          name: "Rust 格式与测试",
          status: "completed",
          conclusion: "failure",
          htmlUrl: "https://github.com/myismu/JarvisAgent/actions/runs/3001/job/9001",
          startedAt: "2026-12-03T22:56:00Z",
          completedAt: "2026-12-03T23:00:53Z",
          labels: ["windows-latest"],
          steps: [
            {
              name: "格式检查",
              status: "completed",
              conclusion: "success",
              number: 5,
              startedAt: "2026-12-03T22:57:00Z",
              completedAt: "2026-12-03T22:57:02Z",
            },
            {
              name: "单元测试",
              status: "completed",
              conclusion: "failure",
              number: 7,
              startedAt: "2026-12-03T22:58:20Z",
              completedAt: "2026-12-03T23:00:46Z",
            },
            {
              // 模拟与第 7 步在同一秒结束的 0s 后置清理步骤，且无独立日志输出
              name: "Post 安装 pnpm",
              status: "completed",
              conclusion: "success",
              number: 15,
              startedAt: "2026-12-03T23:00:46Z",
              completedAt: "2026-12-03T23:00:46Z",
            },
          ],
        },
      ],
    };

    const rawLog = [
      "2026-12-03T22:57:01.100Z ##[group]Run cargo fmt --check",
      "2026-12-03T22:57:01.200Z fmt ok",
      "2026-12-03T22:57:01.300Z ##[endgroup]",
      "2026-12-03T22:58:21.000Z running 897 tests",
      "2026-12-03T23:00:45.500Z failures:",
      "2026-12-03T23:00:45.600Z     progressive_run_hands_over_long_command_with_live_output",
      "2026-12-03T23:00:46.100Z ##[error]Process completed with exit code 1.",
    ].join("\n");

    await mountModal([failedRun], jobsByRun, {
      9001: {
        jobId: 9001,
        content: rawLog,
        truncated: false,
        totalBytes: rawLog.length,
      },
    });

    const modalEl = document.body.querySelector(".ci-modal")!;
    modalEl.querySelector<HTMLElement>(".run-row-main")!.click();
    await flushPromises();
    await nextTick();

    const stepItems = modalEl.querySelectorAll<HTMLElement>(".step-item");
    expect(stepItems.length).toBe(3);

    // 1. 点击第 7 步「单元测试」，日志应直接就地渲染在 stepItems[1] 内部正下方
    stepItems[1].querySelector<HTMLElement>(".step-row")!.click();
    await flushPromises();
    await nextTick();

    expect(mockedInvoke).toHaveBeenCalledWith("github_get_job_logs", {
      owner: "myismu",
      repo: "JarvisAgent",
      jobId: 9001,
    });

    const inlineViewer = stepItems[1].querySelector(".job-log-viewer.is-inline")!;
    expect(inlineViewer).not.toBeNull();
    expect(inlineViewer.textContent).toContain("progressive_run_hands_over_long_command_with_live_output");
    expect(inlineViewer.textContent).not.toContain("fmt ok");
    expect(inlineViewer.querySelector(".log-line.kind-error")).not.toBeNull();
    expect(inlineViewer.querySelector(".log-tool-btn.error-jump")).not.toBeNull();

    // 2. 点击同秒完成的 0s 步骤「Post 安装 pnpm」，绝不能串入第 7 步的报错日志，而应如实提示无独立日志
    stepItems[2].querySelector<HTMLElement>(".step-row")!.click();
    await nextTick();

    const postViewer = stepItems[2].querySelector(".job-log-viewer.is-inline")!;
    expect(postViewer).not.toBeNull();
    expect(postViewer.textContent).toContain("该步骤无独立日志输出");
    expect(postViewer.textContent).not.toContain("progressive_run_hands_over_long_command_with_live_output");

    // 3. 点击「查看全部日志」切到整份作业完整日志，fmt ok 与完整内容均可见
    postViewer.querySelector<HTMLButtonElement>(".log-inline-link")!.click();
    await nextTick();
    const fullViewer = modalEl.querySelector(".job-log-viewer:not(.is-inline)")!;
    expect(fullViewer).not.toBeNull();
    expect(fullViewer.textContent).toContain("fmt ok");
    expect(fullViewer.textContent).toContain("Run cargo fmt --check");
  });
});
