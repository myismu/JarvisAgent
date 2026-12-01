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

    await git.syncWorkingDir("E:/demo/repo-a");
    git.openIdentityModal("commit", vi.fn());
    expect(git.identityModalOpen).toBe(true);

    await git.syncWorkingDir("E:/demo/repo-b");
    expect(git.identityModalOpen).toBe(false);
    expect(git.identity).toBeNull();
  });
});
