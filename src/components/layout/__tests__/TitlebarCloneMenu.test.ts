// @vitest-environment happy-dom
/**
 * # TitlebarCloneMenu.test.ts — 标题栏后台克隆微标与浮层面板组件测试
 *
 * 覆盖核心交互：
 * 1. 无后台克隆任务时不渲染任何微标，保持标题栏零视觉噪音
 * 2. 运行中任务实时显示进度百分比、浅克隆标记与取消按钮，点击取消触发 `github_cancel_clone`
 * 3. 克隆完成后展示绿色微标与「打开」按钮，点击通过 `open-project` 事件交由根组件打开，不强行切屏
 * 4. 失败任务展示错误详情与「重试」按钮，点击复用原地址、父目录与浅克隆设置重启任务
 */
import { nextTick } from "vue";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { mount, type VueWrapper } from "@vue/test-utils";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import TitlebarCloneMenu from "../TitlebarCloneMenu.vue";
import { useGitHubStore } from "../../../stores/github";
import { createTestPlugins } from "../../../test-utils/componentTestHelper";
import type { GitHubCloneTask, ProjectMeta } from "../../../types";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(),
  emit: vi.fn(),
}));

const mockedInvoke = vi.mocked(invoke);
const mockedListen = vi.mocked(listen);

function makeTask(overrides: Partial<GitHubCloneTask> = {}): GitHubCloneTask {
  return {
    taskId: "clone-1-1700000000000",
    repoName: "Codewhale",
    cloneUrl: "https://github.com/codewhale-hq/Codewhale.git",
    targetDir: "C:\\Users\\demo\\GitHubdemo\\Codewhale",
    shallow: false,
    status: "running",
    phase: "receiving",
    percent: 64,
    transferred: "42.30 MiB",
    speed: "8.15 MiB/s",
    detail: "Receiving objects:  64% (9292/14520), 42.30 MiB | 8.15 MiB/s",
    error: null,
    project: null,
    startedAt: 1700000000000,
    updatedAt: 1700000001000,
    ...overrides,
  };
}

describe("TitlebarCloneMenu", () => {
  let wrapper: VueWrapper | null = null;

  beforeEach(() => {
    mockedInvoke.mockReset();
    mockedListen.mockReset();
    mockedListen.mockResolvedValue(() => {});
    mockedInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === "github_list_clone_tasks") return [];
      return null;
    });
  });

  afterEach(() => {
    wrapper?.unmount();
    wrapper = null;
  });

  it("无克隆任务时保持完全隐藏；存在运行中任务时展示紧凑胶囊并支持取消", async () => {
    const { plugins } = createTestPlugins();
    wrapper = mount(TitlebarCloneMenu, {
      global: { plugins },
    });
    const github = useGitHubStore();
    await nextTick();

    expect(wrapper.find(".clone-pill").exists()).toBe(false);

    const runningTask = makeTask({ shallow: true });
    github.cloneTasks = [runningTask];
    await nextTick();

    const pill = wrapper.find(".clone-pill");
    expect(pill.exists()).toBe(true);
    expect(pill.classes()).toContain("is-progress");
    expect(pill.text()).toContain("Codewhale");
    expect(pill.text()).toContain("64%");

    // 展开小面板并验证阶段、浅克隆标记与取消动作
    await pill.trigger("click");
    expect(wrapper.find(".clone-popover").exists()).toBe(true);
    expect(wrapper.find(".task-shallow-tag").exists()).toBe(true);
    expect(wrapper.find(".task-progress-meta").text()).toContain("8.15 MiB/s");

    mockedInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === "github_cancel_clone") {
        return makeTask({ status: "cancelling", updatedAt: 1700000002000 });
      }
      return null;
    });

    await wrapper.find(".task-btn.danger").trigger("click");
    await nextTick();

    expect(mockedInvoke).toHaveBeenCalledWith("github_cancel_clone", {
      taskId: runningTask.taskId,
    });
  });

  it("克隆完成后点击「打开」向上派发 open-project 事件，并支持失败重试", async () => {
    const { plugins } = createTestPlugins();
    wrapper = mount(TitlebarCloneMenu, {
      global: { plugins },
    });
    const github = useGitHubStore();

    const project: ProjectMeta = {
      id: "proj-cw",
      name: "Codewhale",
      path: "C:/Users/demo/GitHubdemo/Codewhale",
      createdAt: 1700000000,
      updatedAt: 1700000000,
      sessionCount: 0,
    };

    github.cloneTasks = [
      makeTask({
        status: "completed",
        phase: "done",
        percent: 100,
        project,
      }),
    ];
    await nextTick();

    const pill = wrapper.find(".clone-pill");
    expect(pill.classes()).toContain("is-ready");
    await pill.trigger("click");

    await wrapper.find(".task-btn.primary").trigger("click");
    expect(wrapper.emitted("open-project")?.[0]).toEqual([project]);
    expect(wrapper.find(".clone-popover").exists()).toBe(false);

    // 切换为失败任务，点击「重试」应清理旧记录并用原父目录重新启动克隆
    const failedTask = makeTask({
      taskId: "clone-2-1700000005000",
      status: "failed",
      error: "fatal: unable to access repository",
      shallow: true,
    });
    github.cloneTasks = [failedTask];
    await nextTick();

    mockedInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === "github_dismiss_clone_task") return true;
      if (cmd === "github_start_clone") {
        return makeTask({
          taskId: "clone-3-1700000006000",
          shallow: true,
          status: "running",
          phase: "preparing",
          percent: null,
        });
      }
      return null;
    });

    await wrapper.find(".clone-pill").trigger("click");
    expect(wrapper.find(".task-error-box").text()).toContain("fatal: unable to access repository");

    await wrapper.find(".task-btn").trigger("click");
    await nextTick();

    expect(mockedInvoke).toHaveBeenCalledWith("github_start_clone", {
      cloneUrl: failedTask.cloneUrl,
      parentDir: "C:\\Users\\demo\\GitHubdemo",
      folderName: "Codewhale",
      shallow: true,
    });
  });
});
