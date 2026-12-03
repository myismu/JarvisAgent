// @vitest-environment happy-dom
/**
 * # useBackgroundTasks.test.ts — 后台任务面板会话即时同步、防竞态与折叠态单测
 *
 * 覆盖：
 * 1. 新建对话（activeSessionId = null）时立刻清空旧列表，且绝不传 null 拉取全量其他会话任务；
 * 2. 切换会话时瞬间清空旧任务并立即拉取新会话任务（不等 3 秒轮询）；
 * 3. 旧会话慢响应晚到时被版本号拦截，不会反写覆盖新会话列表；
 * 4. 展开态在同会话定时刷新期间保持稳定不消失。
 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { defineComponent, nextTick, ref } from "vue";
import { mount, type VueWrapper } from "@vue/test-utils";
import { createPinia, setActivePinia } from "pinia";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useSessionStore } from "../../../stores/session";
import { useBackgroundTasks } from "../useBackgroundTasks";
import type { BackgroundTask } from "../../../types";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(),
}));

const mockedInvoke = vi.mocked(invoke);
const mockedListen = vi.mocked(listen);

function makeTask(id: string, sessionId: string, command = "cargo test"): BackgroundTask {
  return {
    id,
    session_id: sessionId,
    command,
    status: "running",
    result: "compiling...",
    port: null,
    task_type: "backend",
    pid: 1234,
    pids: [1234],
    started_at_ms: 1000,
    finished_at_ms: null,
  };
}

async function flushMicrotasks() {
  await Promise.resolve();
  await Promise.resolve();
  await nextTick();
  await Promise.resolve();
}

describe("useBackgroundTasks 会话即时同步与折叠态", () => {
  const wrappers: VueWrapper[] = [];

  function mountComposable(visible = true) {
    const panelVisible = ref(visible);
    let exposed!: ReturnType<typeof useBackgroundTasks>;
    const Host = defineComponent({
      setup() {
        exposed = useBackgroundTasks(panelVisible);
        return () => null;
      },
    });
    const wrapper = mount(Host);
    wrappers.push(wrapper);
    return { state: exposed, panelVisible, wrapper };
  }

  beforeEach(() => {
    setActivePinia(createPinia());
    mockedInvoke.mockReset();
    mockedListen.mockReset();
    mockedListen.mockResolvedValue(() => {});
  });

  afterEach(() => {
    while (wrappers.length > 0) {
      wrappers.pop()?.unmount();
    }
  });

  it("切换对话与新建对话时瞬间清空旧任务并立即拉取新会话，新建态不传 null 拉全量", async () => {
    const session = useSessionStore();
    session.activeSessionId = "s-a";

    mockedInvoke.mockImplementation(async (cmd: string, args) => {
      if (cmd === "get_background_tasks") {
        const sid = (args as { sessionId?: string | null } | undefined)?.sessionId;
        if (sid === "s-a") return [makeTask("t-a", "s-a")];
        if (sid === "s-b") return [makeTask("t-b", "s-b", "pnpm test")];
        return [makeTask("t-leak", "s-other")];
      }
      return undefined;
    });

    const { state } = mountComposable(true);
    await flushMicrotasks();

    expect(state.backgroundTasks.value.map((t) => t.id)).toEqual(["t-a"]);

    // 1. 新建对话（activeSessionId = null）：瞬间清空且绝不再调 get_background_tasks(null)
    mockedInvoke.mockClear();
    session.activeSessionId = null;
    await flushMicrotasks();

    expect(state.backgroundTasks.value).toEqual([]);
    expect(mockedInvoke).not.toHaveBeenCalledWith("get_background_tasks", expect.anything());

    // 2. 切到会话 B：不等 3 秒轮询，立刻拉取 B 的任务
    session.activeSessionId = "s-b";
    await flushMicrotasks();

    expect(mockedInvoke).toHaveBeenCalledWith("get_background_tasks", { sessionId: "s-b" });
    expect(state.backgroundTasks.value.map((t) => t.id)).toEqual(["t-b"]);
  });

  it("旧会话慢响应晚于新会话返回时被版本号拦截，不会反写覆盖", async () => {
    const session = useSessionStore();
    session.activeSessionId = "s-a";

    let resolveSlowA!: (tasks: BackgroundTask[]) => void;
    mockedInvoke.mockImplementation((cmd: string, args) => {
      if (cmd === "get_background_tasks") {
        const sid = (args as { sessionId?: string | null } | undefined)?.sessionId;
        if (sid === "s-a") {
          return new Promise<BackgroundTask[]>((resolve) => {
            resolveSlowA = resolve;
          });
        }
        if (sid === "s-b") {
          return Promise.resolve([makeTask("t-b", "s-b")]);
        }
      }
      return Promise.resolve(undefined);
    });

    const { state } = mountComposable(true);
    await nextTick();

    // s-a 请求尚未返回，用户立刻切到 s-b
    session.activeSessionId = "s-b";
    await flushMicrotasks();
    expect(state.backgroundTasks.value.map((t) => t.id)).toEqual(["t-b"]);

    // s-a 的过期慢响应此时才到达，应被直接丢弃
    resolveSlowA([makeTask("t-a-stale", "s-a")]);
    await flushMicrotasks();
    expect(state.backgroundTasks.value.map((t) => t.id)).toEqual(["t-b"]);
  });

  it("展开态在同会话刷新期间保持稳定不消失，切会话时自动重置", async () => {
    const session = useSessionStore();
    session.activeSessionId = "s-a";

    mockedInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === "get_background_tasks") return [makeTask("t-1", "s-a")];
      return undefined;
    });

    const { state } = mountComposable(true);
    await flushMicrotasks();

    expect(state.isTaskExpanded("t-1")).toBe(false);
    state.toggleTaskExpand("t-1");
    expect(state.isTaskExpanded("t-1")).toBe(true);

    // 同会话再次刷新后，展开态保持不变
    await state.refreshBackgroundTasks();
    expect(state.isTaskExpanded("t-1")).toBe(true);

    // 切换会话后自动收起重置
    session.activeSessionId = "s-b";
    await flushMicrotasks();
    expect(state.isTaskExpanded("t-1")).toBe(false);
  });
});
