/**
 * stores/git.ts 单元测试
 *
 * 覆盖本次根源修复的核心前端状态流：
 * 1. 提交/附注标签前的身份前置检查：未配置时自动唤起弹窗，保存后无缝续接原操作
 * 2. 缓存未配置但外部已配置时，实时复检直接放行而不弹窗
 * 3. 空仓库初始分支重命名（git_rename_initial_branch）与状态全量刷新
 * 4. 切换项目目录时自动清空旧身份并关闭未完成的弹窗，杜绝跨项目串台
 */
import { beforeEach, describe, expect, it, vi } from "vitest";
import { createPinia, setActivePinia } from "pinia";
import { invoke } from "@tauri-apps/api/core";
import { useGitStore } from "../git";
import type { GitIdentity, GitRepoSummary } from "../../types";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const mockedInvoke = vi.mocked(invoke);

function makeSummary(overrides: Partial<GitRepoSummary> = {}): GitRepoSummary {
  return {
    isRepo: true,
    repoRoot: "E:/demo/test-repo",
    branch: "master",
    detached: false,
    isUnborn: true,
    upstream: null,
    hasRemote: false,
    remoteUrl: null,
    ahead: 0,
    behind: 0,
    stagedCount: 0,
    unstagedCount: 0,
    untrackedCount: 1,
    conflictCount: 0,
    totalChanges: 1,
    ...overrides,
  };
}

function makeIdentity(overrides: Partial<GitIdentity> = {}): GitIdentity {
  return {
    name: "",
    email: "",
    nameScope: null,
    emailScope: null,
    configured: false,
    ...overrides,
  };
}

describe("useGitStore 空仓库与提交者身份闭环", () => {
  beforeEach(() => {
    setActivePinia(createPinia());
    mockedInvoke.mockReset();
  });

  it("未配置身份时拦截操作并打开弹窗，保存身份后自动续接待办回调", async () => {
    const git = useGitStore();
    const savedIdentity = makeIdentity({
      name: "mufeng",
      email: "mufeng@example.com",
      nameScope: "global",
      emailScope: "global",
      configured: true,
    });

    mockedInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === "git_repo_summary") return makeSummary();
      if (cmd === "git_get_identity") return makeIdentity();
      if (cmd === "git_set_identity") return savedIdentity;
      return null;
    });

    await git.syncWorkingDir("E:/demo/test-repo");
    const continuation = vi.fn();

    const ready = await git.ensureIdentityForAction("commit", continuation);
    expect(ready).toBe(false);
    expect(git.identityModalOpen).toBe(true);
    expect(git.identityModalReason).toBe("commit");
    expect(continuation).not.toHaveBeenCalled();

    // 用户在弹窗中填写并保存身份，应自动关闭弹窗并触发续接回调
    await git.saveIdentity("mufeng", "mufeng@example.com", "global");
    expect(mockedInvoke).toHaveBeenCalledWith("git_set_identity", {
      workingDir: "E:/demo/test-repo",
      name: "mufeng",
      email: "mufeng@example.com",
      scope: "global",
    });
    expect(git.identity?.configured).toBe(true);
    expect(git.identityModalOpen).toBe(false);
    expect(continuation).toHaveBeenCalledTimes(1);
  });

  it("缓存为空但外部命令行已配置身份时，复检直接放行不弹窗", async () => {
    const git = useGitStore();
    const configured = makeIdentity({
      name: "mufeng",
      email: "mufeng@example.com",
      nameScope: "local",
      emailScope: "local",
      configured: true,
    });

    mockedInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === "git_repo_summary") return makeSummary();
      if (cmd === "git_get_identity") return configured;
      return null;
    });

    await git.syncWorkingDir("E:/demo/test-repo");
    const continuation = vi.fn();
    const ready = await git.ensureIdentityForAction("tag", continuation);

    expect(ready).toBe(true);
    expect(git.identityModalOpen).toBe(false);
    expect(continuation).not.toHaveBeenCalled();
  });

  it("重命名未提交初始分支后，同步回填摘要并刷新分支列表与日志", async () => {
    const git = useGitStore();
    const renamedSummary = makeSummary({ branch: "main", isUnborn: true });

    mockedInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === "git_repo_summary") return makeSummary();
      if (cmd === "git_rename_initial_branch") {
        return { message: "已将初始分支重命名为 main（首次提交后正式生效）", summary: renamedSummary };
      }
      if (cmd === "git_status") return { summary: renamedSummary, files: [] };
      if (cmd === "git_refs") {
        return {
          localBranches: [
            {
              name: "main",
              isCurrent: true,
              isRemote: false,
              isUnborn: true,
              upstream: null,
              ahead: 0,
              behind: 0,
              commitHash: "",
              subject: "",
            },
          ],
          remoteBranches: [],
          tags: [],
        };
      }
      if (cmd === "git_log") return { commits: [], hasMore: false };
      if (cmd === "git_get_identity") return makeIdentity();
      return null;
    });

    await git.syncWorkingDir("E:/demo/test-repo");
    const res = await git.renameInitialBranch("main");

    expect(res.summary.branch).toBe("main");
    expect(git.summary?.branch).toBe("main");
    expect(git.summary?.isUnborn).toBe(true);
    expect(git.refs.localBranches).toHaveLength(1);
    expect(git.refs.localBranches[0].name).toBe("main");
    expect(git.refs.localBranches[0].isUnborn).toBe(true);
  });

  it("切换项目目录时自动关闭弹窗并清理旧目录身份快照", async () => {
    const git = useGitStore();
    mockedInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === "git_repo_summary") return makeSummary();
      if (cmd === "git_get_identity") return makeIdentity();
      return null;
    });

    await git.syncWorkingDir("E:/demo/repo-a", "项目甲");
    expect(git.workingDirLabel).toBe("项目甲");
    git.openIdentityModal("commit", vi.fn());
    expect(git.identityModalOpen).toBe(true);

    // 切换到新目录但不传 label 时，应清空旧项目名称，避免跨项目残留旧标题
    await git.syncWorkingDir("E:/demo/repo-b");
    expect(git.identityModalOpen).toBe(false);
    expect(git.identity).toBeNull();
    expect(git.workingDirLabel).toBeNull();

    // 单独刷新当前项目显示名（兼容侧边栏重命名项目）及清空目录时自动重置
    git.setWorkingDirLabel("  项目乙  ");
    expect(git.workingDirLabel).toBe("项目乙");
    await git.syncWorkingDir(null);
    expect(git.workingDir).toBeNull();
    expect(git.workingDirLabel).toBeNull();
  });

  it("支持分支重命名、删除、结构化合并冲突、Stash 储藏与 AI 提交说明起草", async () => {
    const git = useGitStore();
    const baseSummary = makeSummary({ branch: "main", isUnborn: false, totalChanges: 2 });
    const conflictSummary = makeSummary({
      branch: "main",
      isUnborn: false,
      conflictCount: 1,
      totalChanges: 1,
    });
    const stashesData = [
      {
        index: 0,
        refName: "stash@{0}",
        branch: "main",
        message: "WIP: 调试表单",
        timestamp: 1700000100,
        fileCount: 2,
        additions: 12,
        deletions: 3,
        sampleFiles: ["src/App.vue", "draft.txt"],
      },
    ];
    const stashDetailData = {
      stash: stashesData[0],
      files: [
        { path: "src/App.vue", origPath: null, status: "M", additions: 10, deletions: 3 },
        { path: "draft.txt", origPath: null, status: "A", additions: 2, deletions: 0 },
      ],
    };

    mockedInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === "git_repo_summary") return baseSummary;
      if (cmd === "git_status") return { summary: baseSummary, files: [] };
      if (cmd === "git_refs") {
        return { localBranches: [], remoteBranches: [], tags: [] };
      }
      if (cmd === "git_log") return { commits: [], hasMore: false };
      if (cmd === "git_get_identity") return makeIdentity({ configured: true, name: "mufeng", email: "m@example.com" });
      if (cmd === "git_stash_list") return stashesData;
      if (cmd === "git_stash_detail") return stashDetailData;
      if (cmd === "git_stash_file_diff") {
        return {
          path: "draft.txt",
          diff: "+hello stash\n",
          additions: 1,
          deletions: 0,
          isBinary: false,
          truncated: false,
        };
      }
      if (cmd === "git_stash_push") return { message: "已储藏当前工作区更改", summary: baseSummary };
      if (cmd === "git_stash_apply") return { message: "已弹出恢复 stash@{0}", summary: baseSummary };
      if (cmd === "git_stash_drop") return { message: "已丢弃储藏 stash@{0}", summary: baseSummary };
      if (cmd === "git_rename_branch") return { message: "已将分支重命名", summary: baseSummary };
      if (cmd === "git_delete_branch") return { message: "已删除本地分支 feat/a", summary: baseSummary };
      if (cmd === "git_abort_merge") return { message: "已放弃合并", summary: baseSummary };
      if (cmd === "git_merge_branch") {
        return {
          status: "conflicted",
          message: "合并分支 feat/a 时发现 1 个冲突文件",
          conflictedFiles: ["README.md"],
          summary: conflictSummary,
        };
      }
      if (cmd === "git_generate_commit_message") {
        return {
          message: "feat(git): 新增分支删除与储藏支持",
          model: "gpt-4o-mini",
          stagedOnly: true,
        };
      }
      return null;
    });

    await git.syncWorkingDir("E:/demo/test-repo");

    const draft = await git.generateCommitMessage();
    expect(draft.message).toBe("feat(git): 新增分支删除与储藏支持");
    expect(draft.stagedOnly).toBe(true);
    expect(git.generatingCommit).toBe(false);

    await git.stashPush("WIP: 调试表单", true);
    expect(mockedInvoke).toHaveBeenCalledWith("git_stash_push", {
      workingDir: "E:/demo/test-repo",
      message: "WIP: 调试表单",
      includeUntracked: true,
    });
    expect(git.stashes).toHaveLength(1);
    expect(git.stashes[0].refName).toBe("stash@{0}");
    expect(git.stashes[0].fileCount).toBe(2);
    expect(git.stashes[0].sampleFiles).toEqual(["src/App.vue", "draft.txt"]);

    const stashDetail = await git.fetchStashDetail(0);
    expect(stashDetail?.files).toHaveLength(2);
    expect(mockedInvoke).toHaveBeenCalledWith("git_stash_detail", {
      workingDir: "E:/demo/test-repo",
      index: 0,
    });

    const stashDiff = await git.fetchStashFileDiff(0, "draft.txt");
    expect(stashDiff?.diff).toContain("+hello stash");
    expect(mockedInvoke).toHaveBeenCalledWith("git_stash_file_diff", {
      workingDir: "E:/demo/test-repo",
      index: 0,
      path: "draft.txt",
    });

    await git.stashApply(0, true);
    expect(mockedInvoke).toHaveBeenCalledWith("git_stash_apply", {
      workingDir: "E:/demo/test-repo",
      index: 0,
      dropAfter: true,
    });

    await git.stashDrop(0);
    expect(mockedInvoke).toHaveBeenCalledWith("git_stash_drop", {
      workingDir: "E:/demo/test-repo",
      index: 0,
    });

    const mergeRes = await git.mergeBranch("feat/a", true);
    expect(mergeRes.status).toBe("conflicted");
    expect(mergeRes.conflictedFiles).toEqual(["README.md"]);
    expect(mockedInvoke).toHaveBeenCalledWith("git_merge_branch", {
      workingDir: "E:/demo/test-repo",
      sourceBranch: "feat/a",
      noFf: true,
    });

    await git.abortMerge();
    expect(mockedInvoke).toHaveBeenCalledWith("git_abort_merge", {
      workingDir: "E:/demo/test-repo",
    });

    await git.renameBranch("feat/a", "feat/b");
    expect(mockedInvoke).toHaveBeenCalledWith("git_rename_branch", {
      workingDir: "E:/demo/test-repo",
      oldName: "feat/a",
      newName: "feat/b",
    });

    await git.deleteBranch("feat/b", true, false);
    expect(mockedInvoke).toHaveBeenCalledWith("git_delete_branch", {
      workingDir: "E:/demo/test-repo",
      name: "feat/b",
      force: true,
      deleteRemote: false,
    });
  });

  it("discardFiles 单次加锁批量丢弃并在部分失败时汇总失败项，结束后仅刷新一次状态", async () => {
    const git = useGitStore();
    let statusRefreshCount = 0;

    mockedInvoke.mockImplementation(async (cmd: string, args?: unknown) => {
      if (cmd === "git_repo_summary") return makeSummary({ isUnborn: false, totalChanges: 2 });
      if (cmd === "git_discard_file") {
        const payload = args as { path: string };
        if (payload.path === "bad.ts") {
          throw new Error("permission denied");
        }
        return { message: "ok", summary: makeSummary({ isUnborn: false, totalChanges: 1 }) };
      }
      if (cmd === "git_status") {
        statusRefreshCount += 1;
        return { summary: makeSummary({ isUnborn: false, totalChanges: 1 }), files: [] };
      }
      return null;
    });

    await git.syncWorkingDir("E:/demo/test-repo");
    const result = await git.discardFiles([
      { path: "ok.ts", untracked: false },
      { path: "bad.ts", untracked: true },
    ]);

    expect(result.succeededCount).toBe(1);
    expect(result.failed).toEqual([{ path: "bad.ts", reason: "permission denied" }]);
    expect(statusRefreshCount).toBe(1);
    expect(git.busyAction).toBeNull();
  });

  it("refreshStatus 支持分批续载与服务端搜索过滤，防止万级变更仓库卡顿", async () => {
    const git = useGitStore();

    mockedInvoke.mockImplementation(async (cmd: string, args?: unknown) => {
      const payload = (args && typeof args === "object" ? args : {}) as Record<string, unknown>;
      if (cmd === "git_repo_summary") return makeSummary({ isUnborn: false, totalChanges: 28134 });
      if (cmd === "git_status") {
        const offset = Number(payload.offset ?? 0);
        if (payload.search === "Affine") {
          return {
            summary: makeSummary({ isUnborn: false, totalChanges: 28134 }),
            files: [
              {
                path: "java/AffineCipher.java",
                status: "M",
                staged: false,
                unstaged: true,
                unstagedStatus: "M",
                untracked: false,
                conflicted: false,
              },
            ],
            totalMatched: 1,
            hasMore: false,
          };
        }
        return {
          summary: makeSummary({ isUnborn: false, totalChanges: 28134 }),
          files: [
            {
              path: offset === 0 ? "src/file1.ts" : "src/file2.ts",
              status: "M",
              staged: false,
              unstaged: true,
              unstagedStatus: "M",
              untracked: false,
              conflicted: false,
            },
          ],
          totalMatched: 28134,
          hasMore: offset === 0,
        };
      }
      return null;
    });

    await git.syncWorkingDir("E:/demo/test-repo");
    await git.refreshStatus(false);
    expect(git.files.map((f) => f.path)).toEqual(["src/file1.ts"]);
    expect(git.statusTotalMatched).toBe(28134);
    expect(git.hasMoreFiles).toBe(true);

    // 滚动到底追加下一批
    await git.refreshStatus(true);
    expect(git.files.map((f) => f.path)).toEqual(["src/file1.ts", "src/file2.ts"]);
    expect(git.hasMoreFiles).toBe(false);

    // 服务端关键词搜索
    git.statusSearch = "Affine";
    await git.refreshStatus(false);
    expect(git.files.map((f) => f.path)).toEqual(["java/AffineCipher.java"]);
    expect(git.statusTotalMatched).toBe(1);
    expect(git.hasMoreFiles).toBe(false);
  });
});
