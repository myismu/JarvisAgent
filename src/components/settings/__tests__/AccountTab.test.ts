// @vitest-environment happy-dom
/**
 * # AccountTab.test.ts — 设置页「账号」GitHub 登录态与缺资料兜底容错测试
 *
 * 覆盖核心边界场景：
 * 1. 系统凭据管理器存在有效令牌，但当前环境尚未缓存 `profile`（例如跨 dev/正式版首次启动或离线）：
 *    展示「已登录」徽标与专属「已检测到 GitHub 安全凭据」同步/登出卡片，绝不回落到未登录的「使用 GitHub 登录」界面
 * 2. 点击「同步资料」触发 `github_refresh_profile` 后平滑切换为完整账号资料与邮箱选择区
 */
import { nextTick } from "vue";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { mount, type VueWrapper } from "@vue/test-utils";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import AccountTab from "../AccountTab.vue";
import { createTestPlugins } from "../../../test-utils/componentTestHelper";
import type { GitHubAuthState } from "../../../types";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(),
  emit: vi.fn(),
}));

const mockedInvoke = vi.mocked(invoke);
const mockedListen = vi.mocked(listen);

function makeProfileMissingState(): GitHubAuthState {
  return {
    loggedIn: true,
    profile: null,
    pendingFlow: null,
    clientId: "Ov23lil6pctEgV4U2X9x",
    customClientId: false,
    hasRepoScope: true,
  };
}

function makeHydratedState(): GitHubAuthState {
  return {
    loggedIn: true,
    profile: {
      id: 123456,
      login: "myismu",
      name: "Mufeng",
      avatarUrl: "https://avatars.githubusercontent.com/u/123456",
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
      scopes: ["read:user", "user:email", "repo"],
      updatedAt: 1700000000,
    },
    pendingFlow: null,
    clientId: "Ov23lil6pctEgV4U2X9x",
    customClientId: false,
    hasRepoScope: true,
  };
}

describe("AccountTab.vue", () => {
  let wrapper: VueWrapper | null = null;

  beforeEach(() => {
    mockedInvoke.mockReset();
    mockedListen.mockReset();
    mockedListen.mockResolvedValue(() => {});
  });

  afterEach(() => {
    wrapper?.unmount();
    wrapper = null;
  });

  it("已检测到凭据但本地缺少资料缓存时，展示同步/登出兜底卡片而非未登录按钮，点击同步可补齐资料", async () => {
    mockedInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === "github_get_auth_state") return makeProfileMissingState();
      if (cmd === "github_refresh_profile") return makeHydratedState();
      return null;
    });

    const { plugins } = createTestPlugins();
    wrapper = mount(AccountTab, {
      global: { plugins },
    });

    // 等待 onMounted 内 loadAuthState 完成
    await new Promise((r) => setTimeout(r, 0));
    await nextTick();

    expect(wrapper.find(".status-pill").text()).toContain("已登录");
    // 绝不可出现未登录引导区与「使用 GitHub 登录」按钮
    expect(wrapper.find(".login-prompt-box").exists()).toBe(false);
    expect(wrapper.text()).not.toContain("使用 GitHub 登录");
    // 应展示专属兜底态与「同步资料」「退出登录」操作
    expect(wrapper.text()).toContain("已检测到 GitHub 安全凭据");
    const syncBtn = wrapper.find(".profile-actions .acct-btn.primary");
    expect(syncBtn.exists()).toBe(true);
    expect(syncBtn.text()).toContain("同步资料");
    expect(wrapper.find(".profile-actions .acct-btn.danger").text()).toContain("退出登录");

    // 点击「同步资料」后切换为完整资料视图
    await syncBtn.trigger("click");
    await new Promise((r) => setTimeout(r, 0));
    await nextTick();

    expect(mockedInvoke).toHaveBeenCalledWith("github_refresh_profile");
    expect(wrapper.text()).toContain("@myismu");
    expect(wrapper.find(".sync-identity-box").exists()).toBe(true);
  });
});
