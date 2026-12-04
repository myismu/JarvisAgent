// @vitest-environment happy-dom
/**
 * # GitRefFormModal.test.ts — Git 分支与标签居中表单弹窗测试
 *
 * 覆盖三类核心表单闭环：
 * 1. 新建本地分支：展示基准分支（分离头指针兜底 HEAD）、切换「创建后立即切换」复选框并提交 `git_create_branch`
 * 2. 新建标签：支持当前 HEAD 与指定历史提交（含「改回 HEAD」复位）、附注标签未配置身份时唤起身份窗且 Esc 不误关底层弹窗
 * 3. 重命名本地分支：兼容常规分支与未提交初始分支（`isUnborn`）、原名未变时禁用提交、改名后同步日志筛选器
 * 4. 异常反馈与键盘交互：后端报错时保留表单并在弹窗内展示 `.form-error`，重新输入时自动清空；支持 Esc 与点击遮罩关闭
 */
import { nextTick } from "vue";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import GitRefFormModal, {
  type GitRefFormMode,
  type GitRefTagTarget,
} from "../GitRefFormModal.vue";
import { useGitStore } from "../../../stores/git";
import { createTestPlugins } from "../../../test-utils/componentTestHelper";
import type { GitBranchItem } from "../../../types";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(),
  emit: vi.fn(),
}));

const mockedInvoke = vi.mocked(invoke);
const mockedListen = vi.mocked(listen);

const BASE_SUMMARY = {
  isRepo: true,
  repoRoot: "E:/demo/JarvisAgent",
  branch: "master",
  detached: false,
  isUnborn: false,
  upstream: "origin/master",
  ahead: 0,
  behind: 0,
  stagedCount: 0,
  unstagedCount: 0,
  untrackedCount: 0,
  conflictCount: 0,
  merging: false,
  hasRemote: true,
  lastError: null,
};

function setupDefaultInvokeMocks(
  overrides: Record<string, (args?: Record<string, unknown>) => unknown> = {},
) {
  mockedInvoke.mockImplementation(async (cmd: string, args?: unknown) => {
    const payload = (args ?? {}) as Record<string, unknown>;
    if (cmd in overrides) {
      return overrides[cmd](payload);
    }
    if (cmd === "git_status") {
      return {
        summary: BASE_SUMMARY,
        files: [],
        totalMatched: 0,
        hasMore: false,
      };
    }
    if (cmd === "git_refs") {
      return {
        localBranches: [],
        remoteBranches: [],
        remoteBranchesTotal: 0,
        tags: [],
        tagsTotal: 0,
      };
    }
    if (cmd === "git_log") {
      return { commits: [], hasMore: false };
    }
    if (cmd === "git_stash_list") {
      return [];
    }
    if (cmd === "git_get_identity") {
      return {
        configured: true,
        name: "Tester",
        email: "tester@example.com",
        nameScope: "global",
        emailScope: "global",
      };
    }
    return { message: "ok", summary: BASE_SUMMARY };
  });
}

describe("GitRefFormModal.vue 分支与标签居中弹窗", () => {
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

  function mountModal(props: {
    mode: GitRefFormMode | null;
    baseBranch?: string | null;
    tagTarget?: GitRefTagTarget | null;
    renameTarget?: GitBranchItem | null;
  }) {
    const { plugins, pinia } = createTestPlugins();
    const git = useGitStore(pinia);
    git.workingDir = "E:/demo/JarvisAgent";

    const wrapper = mount(GitRefFormModal, {
      props,
      global: { plugins },
      attachTo: document.body,
    });
    wrappers.push(wrapper);
    return { wrapper, git };
  }

  it("新建本地分支：展示只读基准分支并可切换创建后立即切换选项", async () => {
    setupDefaultInvokeMocks({
      git_create_branch: () => ({
        message: "已创建分支 feat/modal-dialog",
        summary: BASE_SUMMARY,
      }),
    });

    const { wrapper } = mountModal({
      mode: "create-branch",
      baseBranch: "master",
    });
    await nextTick();

    const modal = document.body.querySelector(".ref-form-modal");
    expect(modal).not.toBeNull();
    expect(modal?.textContent).toContain("新建本地分支");
    expect(document.body.querySelector(".form-readonly-value")?.textContent?.trim()).toBe("master");

    const submitBtn = document.body.querySelector<HTMLButtonElement>('button[type="submit"]')!;
    expect(submitBtn.disabled).toBe(true);

    const input = document.body.querySelector<HTMLInputElement>("#git-ref-branch-name")!;
    input.value = "  feat/modal-dialog  ";
    input.dispatchEvent(new Event("input"));
    await nextTick();
    expect(submitBtn.disabled).toBe(false);

    // 取消勾选「创建后立即切换」
    const checkbox = document.body.querySelector<HTMLInputElement>('input[type="checkbox"]')!;
    expect(checkbox.checked).toBe(true);
    checkbox.checked = false;
    checkbox.dispatchEvent(new Event("change"));
    await nextTick();

    const form = document.body.querySelector("form")!;
    form.dispatchEvent(new Event("submit", { cancelable: true }));
    await flushPromises();

    expect(mockedInvoke).toHaveBeenCalledWith("git_create_branch", {
      workingDir: "E:/demo/JarvisAgent",
      name: "feat/modal-dialog",
      startPoint: null,
      checkout: false,
    });
    expect(wrapper.emitted("close")).toHaveLength(1);
  });

  it("新建标签：支持指定历史提交、一键改回 HEAD 及轻量标签创建", async () => {
    setupDefaultInvokeMocks({
      git_create_tag: () => ({
        message: "已创建标签 v0.18.0",
        summary: BASE_SUMMARY,
      }),
    });

    const { wrapper } = mountModal({
      mode: "create-tag",
      tagTarget: { hash: "abcdef1234567890", shortHash: "abcdef1" },
    });
    await nextTick();

    expect(document.body.querySelector(".readonly-text")?.textContent?.trim()).toBe("abcdef1");
    const resetBtn = document.body.querySelector<HTMLButtonElement>(".inline-reset-btn");
    expect(resetBtn).not.toBeNull();

    // 点击「改回 HEAD」后目标恢复为当前 HEAD，按钮消失
    resetBtn!.click();
    await nextTick();
    expect(document.body.querySelector(".readonly-text")?.textContent?.trim()).toBe("当前 HEAD");
    expect(document.body.querySelector(".inline-reset-btn")).toBeNull();

    const tagInput = document.body.querySelector<HTMLInputElement>("#git-ref-tag-name")!;
    tagInput.value = "v0.18.0";
    tagInput.dispatchEvent(new Event("input"));
    await nextTick();

    document.body.querySelector("form")!.dispatchEvent(new Event("submit", { cancelable: true }));
    await flushPromises();

    expect(mockedInvoke).toHaveBeenCalledWith("git_create_tag", {
      workingDir: "E:/demo/JarvisAgent",
      name: "v0.18.0",
      target: null,
      message: null,
    });
    expect(wrapper.emitted("created-tag")).toHaveLength(1);
    expect(wrapper.emitted("close")).toHaveLength(1);
  });

  it("新建附注标签未配置提交者身份时唤起身份弹窗，且 Esc 不关闭底层表单窗", async () => {
    setupDefaultInvokeMocks({
      git_get_identity: () => ({
        configured: false,
        name: null,
        email: null,
        nameScope: null,
        emailScope: null,
      }),
    });

    const { wrapper, git } = mountModal({
      mode: "create-tag",
      tagTarget: { hash: "1122334455", shortHash: "1122334" },
    });
    await nextTick();

    const tagInput = document.body.querySelector<HTMLInputElement>("#git-ref-tag-name")!;
    tagInput.value = "v0.18.1";
    tagInput.dispatchEvent(new Event("input"));

    const msgInput = document.body.querySelector<HTMLInputElement>("#git-ref-tag-message")!;
    msgInput.value = "Release v0.18.1";
    msgInput.dispatchEvent(new Event("input"));
    await nextTick();

    document.body.querySelector("form")!.dispatchEvent(new Event("submit", { cancelable: true }));
    await flushPromises();

    expect(git.identityModalOpen).toBe(true);
    expect(git.identityModalReason).toBe("tag");
    expect(wrapper.emitted("close")).toBeUndefined();

    // 上层身份弹窗打开时按 Esc，底层 Ref 弹窗不得被连带关闭
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    await nextTick();
    expect(wrapper.emitted("close")).toBeUndefined();
  });

  it("重命名本地分支：原名未变时禁用提交，改名成功后同步当前筛选分支", async () => {
    setupDefaultInvokeMocks({
      git_rename_branch: () => ({
        message: "已将分支 feat/old 重命名为 feat/new",
        summary: BASE_SUMMARY,
      }),
    });

    const targetBranch: GitBranchItem = {
      name: "feat/old",
      isCurrent: false,
      isRemote: false,
      isUnborn: false,
      upstream: null,
      ahead: 0,
      behind: 0,
      commitHash: "abc1234",
      subject: "wip",
    };

    const { wrapper, git } = mountModal({
      mode: "rename-branch",
      renameTarget: targetBranch,
    });
    git.filterBranch = "feat/old";
    await nextTick();

    expect(document.body.querySelector(".modal-header h3")?.textContent?.trim()).toBe("重命名本地分支");
    expect(document.body.querySelector(".form-readonly-value")?.textContent?.trim()).toBe("feat/old");

    const renameInput = document.body.querySelector<HTMLInputElement>("#git-ref-rename-name")!;
    const submitBtn = document.body.querySelector<HTMLButtonElement>('button[type="submit"]')!;
    expect(renameInput.value).toBe("feat/old");
    expect(submitBtn.disabled).toBe(true);

    renameInput.value = "feat/new";
    renameInput.dispatchEvent(new Event("input"));
    await nextTick();
    expect(submitBtn.disabled).toBe(false);

    document.body.querySelector("form")!.dispatchEvent(new Event("submit", { cancelable: true }));
    await flushPromises();

    expect(mockedInvoke).toHaveBeenCalledWith("git_rename_branch", {
      workingDir: "E:/demo/JarvisAgent",
      oldName: "feat/old",
      newName: "feat/new",
    });
    expect(git.filterBranch).toBe("feat/new");
    expect(wrapper.emitted("close")).toHaveLength(1);
  });

  it("重命名未提交初始分支调用 git_rename_initial_branch 并展示专属说明", async () => {
    setupDefaultInvokeMocks({
      git_rename_initial_branch: () => ({
        message: "已将初始分支重命名为 main",
        summary: { ...BASE_SUMMARY, branch: "main", isUnborn: true },
      }),
    });

    const unbornBranch: GitBranchItem = {
      name: "master",
      isCurrent: true,
      isRemote: false,
      isUnborn: true,
      upstream: null,
      ahead: 0,
      behind: 0,
      commitHash: "",
      subject: "",
    };

    const { wrapper, git } = mountModal({
      mode: "rename-branch",
      renameTarget: unbornBranch,
    });
    git.filterBranch = "master";
    await nextTick();

    expect(document.body.querySelector(".modal-header h3")?.textContent?.trim()).toBe("重命名初始分支");
    expect(document.body.querySelector(".form-hint")).not.toBeNull();

    const renameInput = document.body.querySelector<HTMLInputElement>("#git-ref-rename-name")!;
    renameInput.value = "main";
    renameInput.dispatchEvent(new Event("input"));
    await nextTick();

    document.body.querySelector("form")!.dispatchEvent(new Event("submit", { cancelable: true }));
    await flushPromises();

    expect(mockedInvoke).toHaveBeenCalledWith("git_rename_initial_branch", {
      workingDir: "E:/demo/JarvisAgent",
      name: "main",
    });
    expect(git.filterBranch).toBeNull();
    expect(wrapper.emitted("close")).toHaveLength(1);
  });

  it("后端校验失败时在弹窗内显示错误并保留输入，支持重新输入清空与 Esc 关闭", async () => {
    setupDefaultInvokeMocks({
      git_create_branch: () => Promise.reject(new Error("分支名称包含非法字符")),
    });

    const { wrapper } = mountModal({
      mode: "create-branch",
      baseBranch: null,
    });
    await nextTick();

    // 分离头指针态兜底显示 HEAD
    expect(document.body.querySelector(".form-readonly-value")?.textContent?.trim()).toBe("HEAD");

    const input = document.body.querySelector<HTMLInputElement>("#git-ref-branch-name")!;
    input.value = "bad..branch";
    input.dispatchEvent(new Event("input"));
    await nextTick();

    document.body.querySelector("form")!.dispatchEvent(new Event("submit", { cancelable: true }));
    await flushPromises();

    expect(wrapper.emitted("close")).toBeUndefined();
    expect(document.body.querySelector(".form-error")?.textContent).toContain("分支名称包含非法字符");

    // 修改输入自动清除报错提示
    input.value = "feat/good";
    input.dispatchEvent(new Event("input"));
    await nextTick();
    expect(document.body.querySelector(".form-error")).toBeNull();

    // 按 Esc 关闭弹窗
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    await nextTick();
    expect(wrapper.emitted("close")).toHaveLength(1);
  });

  it("重命名分支失败时回滚日志筛选器并在弹窗内提示错误", async () => {
    setupDefaultInvokeMocks({
      git_rename_branch: () => Promise.reject(new Error("目标分支名称已存在")),
    });

    const targetBranch: GitBranchItem = {
      name: "feat/old",
      isCurrent: false,
      isRemote: false,
      isUnborn: false,
      upstream: null,
      ahead: 0,
      behind: 0,
      commitHash: "abc1234",
      subject: "wip",
    };

    const { wrapper, git } = mountModal({
      mode: "rename-branch",
      renameTarget: targetBranch,
    });
    git.filterBranch = "feat/old";
    await nextTick();

    const renameInput = document.body.querySelector<HTMLInputElement>("#git-ref-rename-name")!;
    renameInput.value = "master";
    renameInput.dispatchEvent(new Event("input"));
    await nextTick();

    document.body.querySelector("form")!.dispatchEvent(new Event("submit", { cancelable: true }));
    await flushPromises();

    expect(git.filterBranch).toBe("feat/old");
    expect(wrapper.emitted("close")).toBeUndefined();
    expect(document.body.querySelector(".form-error")?.textContent).toContain("目标分支名称已存在");
  });
});
