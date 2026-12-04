// @vitest-environment happy-dom
/**
 * # GitReleasePrepModal.test.ts — 一键发版向导弹窗组件测试
 *
 * 覆盖核心闭环：
 * 1. 打开弹窗自动探测多技术栈版本文件，展示当前版本、Patch/Minor/Major 快捷递增与锁文件同步提示
 * 2. 切换 Minor 递增同步联动版本号、标签名与提交信息；调用 AI 生成公告回填正文
 * 3. 执行发版时精准传递勾选文件、公告模式与推送标志，展示完成回执与「查看 CI 流水线」入口
 * 4. 工作区存在未提交改动时展示拦截警告并禁用提交按钮
 */
import { nextTick } from "vue";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import GitReleasePrepModal from "../GitReleasePrepModal.vue";
import { useGitStore } from "../../../stores/git";
import { useGitHubStore } from "../../../stores/github";
import { createTestPlugins } from "../../../test-utils/componentTestHelper";
import type { GitExecuteReleaseResult, GitReleasePrepSnapshot } from "../../../types";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(),
  emit: vi.fn(),
}));

const mockedInvoke = vi.mocked(invoke);
const mockedListen = vi.mocked(listen);

function makeSnapshot(overrides: Partial<GitReleasePrepSnapshot> = {}): GitReleasePrepSnapshot {
  return {
    repoRoot: "E:/demo/JarvisAgent",
    projectName: "JarvisAgent",
    currentBranch: "master",
    hasRemote: true,
    workingTreeDirty: false,
    dirtyFileCount: 0,
    identityConfigured: true,
    latestTag: "v0.17.1",
    currentVersion: "0.17.1",
    nextPatch: "0.17.2",
    nextMinor: "0.18.0",
    nextMajor: "1.0.0",
    hasTagReleaseWorkflow: true,
    hasCustomConfig: false,
    versionTargets: [
      {
        path: "package.json",
        kind: "package_json",
        label: "Node",
        currentVersion: "0.17.1",
        selectedByDefault: true,
        lockfilePath: null,
        preview: {
          lineNumber: 4,
          beforeLines: ['  "name": "jarvisagent",', '  "private": true,'],
          linePrefix: '  "version": "',
          lineSuffix: '",',
          afterLines: ['  "type": "module",'],
        },
        lockfilePreview: null,
      },
      {
        path: "src-tauri/Cargo.toml",
        kind: "cargo_toml",
        label: "Rust",
        currentVersion: "0.17.1",
        selectedByDefault: true,
        lockfilePath: "src-tauri/Cargo.lock",
        preview: {
          lineNumber: 3,
          beforeLines: ["[package]", 'name = "jarvisagent"'],
          linePrefix: 'version = "',
          lineSuffix: '"',
          afterLines: ['edition = "2021"'],
        },
        lockfilePreview: {
          lineNumber: 2107,
          beforeLines: ["[[package]]", 'name = "jarvisagent"'],
          linePrefix: 'version = "',
          lineSuffix: '"',
          afterLines: ["dependencies = ["],
        },
      },
    ],
    notesTarget: {
      path: "RELEASE_NOTES.md",
      mode: "overwrite",
      exists: true,
    },
    ...overrides,
  };
}

describe("GitReleasePrepModal.vue 一键发版向导", () => {
  const wrappers: VueWrapper[] = [];

  beforeEach(() => {
    mockedInvoke.mockReset();
    mockedListen.mockReset();
    mockedListen.mockResolvedValue(() => {});
  });

  afterEach(() => {
    while (wrappers.length > 0) {
      wrappers.pop()?.unmount();
    }
    document.body.innerHTML = "";
  });

  async function mountWizard(snap: GitReleasePrepSnapshot, execResult?: GitExecuteReleaseResult) {
    const { plugins, pinia } = createTestPlugins();
    const git = useGitStore(pinia);
    const github = useGitHubStore(pinia);
    git.workingDir = "E:/demo/JarvisAgent";
    github.authState.loggedIn = true;
    github.authState.hasRepoScope = true;
    github.currentRepoRef = {
      owner: "myismu",
      repo: "JarvisAgent",
      fullName: "myismu/JarvisAgent",
      defaultBranch: "master",
      remoteUrl: "https://github.com/myismu/JarvisAgent.git",
    };

    const finalExec: GitExecuteReleaseResult = execResult ?? {
      version: "0.18.0",
      tagName: "v0.18.0",
      updatedFiles: ["package.json", "src-tauri/Cargo.toml", "src-tauri/Cargo.lock", "RELEASE_NOTES.md"],
      commitHash: "abc1234",
      pushed: true,
      message: "已完成 v0.18.0 发版并推送分支与标签到远程",
      summary: {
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
      },
    };

    mockedInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === "git_inspect_release_prep") return snap;
      if (cmd === "github_generate_release_notes") {
        return {
          title: "v0.18.0",
          body: "## 新增功能\n\n- 支持跨技术栈一键发版向导",
          previousTag: "v0.17.1",
          model: "gpt-4o-mini",
        };
      }
      if (cmd === "git_execute_release") return finalExec;
      if (cmd === "github_list_workflow_runs") return [];
      if (cmd === "git_status") {
        return { summary: finalExec.summary, files: [], totalMatched: 0, hasMore: false };
      }
      if (cmd === "git_refs") {
        return { localBranches: [], remoteBranches: [], tags: [], remoteBranchesTotal: 0, tagsTotal: 0 };
      }
      if (cmd === "git_log") return { commits: [], hasMore: false };
      if (cmd === "git_stash_list") return [];
      return null;
    });

    const wrapper = mount(GitReleasePrepModal, {
      attachTo: document.body,
      props: { open: true },
      global: { plugins },
    });
    wrappers.push(wrapper);
    await flushPromises();
    await nextTick();
    return { wrapper, git, github };
  }

  it("自动探测多技术栈清单，支持 Minor 递增、AI 起草公告并完成一键发版回执", async () => {
    const { wrapper } = await mountWizard(makeSnapshot());

    const modalEl = document.body.querySelector(".prep-modal")!;
    expect(modalEl.textContent).toContain("package.json");
    expect(modalEl.textContent).toContain("src-tauri/Cargo.toml");
    expect(modalEl.textContent).toContain("src-tauri/Cargo.lock");
    expect(modalEl.textContent).toContain("v* 标签自动发版流水线");

    // 切换到次版本 +1（0.18.0）
    const bumpBtns = modalEl.querySelectorAll<HTMLButtonElement>(".bump-chip");
    bumpBtns[1].click();
    await nextTick();

    // 点击 AI 生成公告
    modalEl.querySelector<HTMLButtonElement>(".prep-ai-btn")!.click();
    await flushPromises();
    await nextTick();
    expect(mockedInvoke).toHaveBeenCalledWith("github_generate_release_notes", {
      workingDir: "E:/demo/JarvisAgent",
      targetTag: "v0.18.0",
      previousTag: "v0.17.1",
    });

    // 执行发版
    modalEl.querySelector<HTMLButtonElement>(".prep-btn.primary")!.click();
    await flushPromises();
    await nextTick();

    expect(mockedInvoke).toHaveBeenCalledWith("git_execute_release", {
      workingDir: "E:/demo/JarvisAgent",
      request: {
        version: "0.18.0",
        tagName: "v0.18.0",
        selectedVersionPaths: ["package.json", "src-tauri/Cargo.toml"],
        notesMode: "overwrite",
        notesPath: "RELEASE_NOTES.md",
        notesContent: "## 新增功能\n\n- 支持跨技术栈一键发版向导",
        commitMessage: "chore(release): v0.18.0",
        tagMessage: "Release v0.18.0",
        pushAfter: true,
      },
    });

    // 校验成功回执与跳转 CI 按钮
    expect(modalEl.textContent).toContain("发版完成：v0.18.0");
    expect(modalEl.textContent).toContain("abc1234");
    const ciBtn = Array.from(modalEl.querySelectorAll<HTMLButtonElement>(".prep-btn")).find((b) =>
      b.textContent?.includes("查看 CI 流水线"),
    );
    expect(ciBtn).toBeDefined();
    ciBtn!.click();
    expect(wrapper.emitted("open-actions")).toHaveLength(1);
  });

  it("工作区存在未提交改动时展示警告并禁用执行按钮", async () => {
    await mountWizard(
      makeSnapshot({
        workingTreeDirty: true,
        dirtyFileCount: 3,
      }),
    );

    const modalEl = document.body.querySelector(".prep-modal")!;
    expect(modalEl.textContent).toContain("3 项未提交改动");
    const submitBtn = modalEl.querySelector<HTMLButtonElement>(".prep-btn.primary")!;
    expect(submitBtn.disabled).toBe(true);
  });

  it("支持逐项或一键折叠展开版本文件实时 Diff 预览（含 Cargo.lock 联动预览）", async () => {
    await mountWizard(makeSnapshot());

    const modalEl = document.body.querySelector(".prep-modal")!;
    // 默认折叠，不展示抽屉内容
    expect(modalEl.querySelectorAll(".file-diff-drawer")).toHaveLength(0);

    // 点击勾选框只改选中态，不误触发展开 Diff
    const checkboxes = modalEl.querySelectorAll<HTMLInputElement>('.file-check-hit input[type="checkbox"]');
    checkboxes[0].click();
    await nextTick();
    expect(modalEl.querySelectorAll(".file-diff-drawer")).toHaveLength(0);
    // 复原勾选
    checkboxes[0].click();
    await nextTick();

    // 点击第二项（Cargo.toml）行本体，展开同时展示 Cargo.toml 与 Cargo.lock 两段 Diff
    const triggers = modalEl.querySelectorAll<HTMLButtonElement>(".file-row-trigger");
    triggers[1].click();
    await nextTick();

    const drawers = modalEl.querySelectorAll(".file-diff-drawer");
    expect(drawers).toHaveLength(1);
    expect(drawers[0].textContent).toContain("2107");
    expect(drawers[0].textContent).toContain('version = "0.17.1"');
    expect(drawers[0].textContent).toContain('version = "0.17.2"');

    // 切换顶部「次版本 +1」到 0.18.0，展开的 Diff 绿色新增行实时联动更新
    const bumpBtns = modalEl.querySelectorAll<HTMLButtonElement>(".bump-chip");
    bumpBtns[1].click();
    await nextTick();
    const addedMarks = Array.from(modalEl.querySelectorAll(".diff-hl-add")).map((el) =>
      el.textContent?.trim(),
    );
    expect(addedMarks).toEqual(["0.18.0", "0.18.0"]);

    // 点击「展开全部 Diff」后两项全部展开，再点「收起全部 Diff」全部收起
    const toggleAllBtn = modalEl.querySelector<HTMLButtonElement>(".prep-link-btn")!;
    expect(toggleAllBtn.textContent?.trim()).toBe("展开全部 Diff");
    toggleAllBtn.click();
    await nextTick();
    expect(modalEl.querySelectorAll(".file-diff-drawer")).toHaveLength(2);
    expect(toggleAllBtn.textContent?.trim()).toBe("收起全部 Diff");

    toggleAllBtn.click();
    await nextTick();
    expect(modalEl.querySelectorAll(".file-diff-drawer")).toHaveLength(0);
  });
});
