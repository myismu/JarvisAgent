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
import type { GitHubAuthChangedEvent, GitHubAuthState } from "../../types";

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

  beforeEach(() => {
    setActivePinia(createPinia());
    mockedInvoke.mockReset();
    mockedListen.mockReset();
    capturedHandler = null;
    mockedListen.mockImplementation(async (_event, cb) => {
      capturedHandler = cb as (ev: { payload: GitHubAuthChangedEvent }) => void;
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

  it("退出登录清空登录状态与权限标记", async () => {
    const github = useGitHubStore();
    mockedInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === "github_logout") return makeAuthState();
      return null;
    });

    const next = await github.logout();
    expect(next.loggedIn).toBe(false);
    expect(github.loggedIn).toBe(false);
    expect(github.profile).toBeNull();
    expect(github.hasRepoScope).toBe(false);
  });
});
