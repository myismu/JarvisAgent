// @vitest-environment happy-dom
/**
 * TodoPanel.vue 组件单元测试
 *
 * 验证核心交互：
 * 1. 已完成（仅内存态）的清单组在下拉行头展示关闭按钮；进行中/未完成的持久化清单组不展示关闭按钮
 * 2. 点击关闭按钮触发 `dismiss_todo_group` IPC，且不误触发该组展开，仅移除目标已完成清单
 * 3. 关闭最后一个已完成清单后，面板自动隐藏并复位下拉展开态
 * 4. 顶部收起胶囊在全部完成态下不额外显示关闭按钮（关闭入口统一收口于下拉列表各已完成清单行）
 */
import { afterEach, describe, expect, it, vi } from "vitest";
import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { nextTick } from "vue";
import TodoPanel from "../TodoPanel.vue";
import { useAgentStore } from "../../../stores/agent";
import { useSessionStore } from "../../../stores/session";
import type { TodoGroup } from "../../../types";
import { createTestPlugins } from "../../../test-utils/componentTestHelper";

const invokeMock = vi.fn();

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));

const showToastMock = vi.fn();
vi.mock("../../../composables/useToast", () => ({
  showToast: (...args: unknown[]) => showToastMock(...args),
}));

describe("TodoPanel.vue", () => {
  const wrappers: VueWrapper[] = [];

  afterEach(() => {
    while (wrappers.length > 0) {
      wrappers.pop()?.unmount();
    }
    invokeMock.mockReset();
    showToastMock.mockReset();
  });

  const setupPanel = (groups: TodoGroup[], sessionId = "s-todo") => {
    const { plugins } = createTestPlugins();
    const sessionStore = useSessionStore();
    const agentStore = useAgentStore();

    sessionStore.activeSessionId = sessionId;
    agentStore.todoGroupsBySession = { [sessionId]: groups };

    const wrapper = mount(TodoPanel, {
      global: { plugins },
    });
    wrappers.push(wrapper);

    return { wrapper, sessionStore, agentStore };
  };

  it("仅为已完成清单提供关闭按钮，执行中清单不渲染关闭按钮，且点击关闭不误触发展开", async () => {
    const activeGroup: TodoGroup = {
      id: "g-active",
      items: [
        { id: "b1", content: "实现后端接口", activeForm: "实现后端接口中", status: "in_progress" },
      ],
    };
    const doneGroup: TodoGroup = {
      id: "g-done",
      items: [
        { id: "a1", content: "调研代码", activeForm: "调研代码中", status: "completed" },
        { id: "a2", content: "输出方案", activeForm: "输出方案中", status: "completed" },
      ],
    };

    invokeMock.mockResolvedValueOnce([activeGroup]);
    const { wrapper, agentStore } = setupPanel([doneGroup, activeGroup], "s-1");

    // 顶部收起胶囊不应包含关闭按钮
    expect(wrapper.find(".todo-bar-inner .todo-group-close").exists()).toBe(false);

    // 展开下拉面板
    await wrapper.find(".todo-bar-inner").trigger("click");
    const groupEls = wrapper.findAll(".todo-group");
    expect(groupEls).toHaveLength(2);

    // 清单 1（已完成）显示关闭按钮，默认折叠不展示内部条目
    const doneCloseBtn = groupEls[0].find(".todo-group-close");
    expect(doneCloseBtn.exists()).toBe(true);
    expect(groupEls[0].findAll(".todo-item")).toHaveLength(0);

    // 清单 2（执行中）不显示关闭按钮
    expect(groupEls[1].find(".todo-group-close").exists()).toBe(false);

    // 点击清单 1 的关闭按钮
    await doneCloseBtn.trigger("click");
    await flushPromises();
    await nextTick();

    expect(invokeMock).toHaveBeenCalledTimes(1);
    expect(invokeMock).toHaveBeenCalledWith("dismiss_todo_group", {
      sessionId: "s-1",
      groupId: "g-done",
    });
    expect(agentStore.currentTodoGroups).toEqual([activeGroup]);
    expect(wrapper.findAll(".todo-group")).toHaveLength(1);
    expect(wrapper.find(".todo-group-close").exists()).toBe(false);
  });

  it("关闭唯一剩余的已完成清单后，面板隐藏并自动复位下拉展开态", async () => {
    const doneGroup: TodoGroup = {
      id: "g-only",
      items: [
        { id: "a1", content: "检查配置", activeForm: "检查配置中", status: "completed" },
      ],
    };
    invokeMock.mockResolvedValueOnce([]);
    const { wrapper, agentStore } = setupPanel([doneGroup], "s-2");

    // 全部完成态下，顶部胶囊不附带关闭按钮
    expect(wrapper.find(".todo-bar-inner .todo-group-close").exists()).toBe(false);

    // 点开下拉再关闭唯一已完成清单
    await wrapper.find(".todo-bar-inner").trigger("click");
    expect(wrapper.find(".todo-dropdown").exists()).toBe(true);
    await wrapper.find(".todo-group-close").trigger("click");
    await flushPromises();
    await nextTick();

    expect(wrapper.find(".todo-bar").exists()).toBe(false);

    // 后续新清单到来时，下拉应保持默认收起态
    agentStore.todoGroupsBySession = {
      "s-2": [
        {
          id: "g-next",
          items: [{ id: "n1", content: "新任务", activeForm: "执行新任务", status: "pending" }],
        },
      ],
    };
    await nextTick();
    expect(wrapper.find(".todo-bar").exists()).toBe(true);
    expect(wrapper.find(".todo-dropdown").exists()).toBe(false);
  });

  it("后端拒绝关闭时弹出错误提示且不破坏现有清单展示", async () => {
    const doneGroup: TodoGroup = {
      id: "g-race",
      items: [
        { id: "a1", content: "步骤一", activeForm: "步骤一", status: "completed" },
      ],
    };
    invokeMock.mockRejectedValueOnce({
      code: "INVALID_INPUT",
      message: "仅支持关闭已完成的内存态待办清单",
      retryable: false,
    });
    const { wrapper, agentStore } = setupPanel([doneGroup], "s-3");

    await wrapper.find(".todo-bar-inner").trigger("click");
    await wrapper.find(".todo-group-close").trigger("click");
    await flushPromises();

    expect(showToastMock).toHaveBeenCalledWith("仅支持关闭已完成的内存态待办清单", "error");
    expect(agentStore.currentTodoGroups).toEqual([doneGroup]);
  });
});
