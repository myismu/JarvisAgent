// @vitest-environment happy-dom
/**
 * composables/snapshot/useSessionSnapshotTree.ts 单元测试
 *
 * 覆盖核心场景：
 * 1. 会话快照树自动加载、摘要映射与节点总数去重统计；
 * 2. 选中快照详情懒加载与清空选中态；
 * 3. 分支切换（switchBranch）与新建分支（createBranch）后强制刷新树；
 * 4. 回滚（rollback）的工作区路径三层兜底（显式覆盖 / options.workspacePath / get_workspace_dir）与缺路径报错保护；
 * 5. 切换会话 ID 或清空会话时状态正确重置。
 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { defineComponent, nextTick, ref } from "vue";
import { mount, type VueWrapper } from "@vue/test-utils";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
  useSessionSnapshotTree,
  type UseSessionSnapshotTreeOptions,
} from "../snapshot/useSessionSnapshotTree";
import type { Snapshot, SnapshotSummary, SnapshotTreeView } from "../../types";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(),
}));

const mockedInvoke = vi.mocked(invoke);
const mockedListen = vi.mocked(listen);

/** 构造测试用快照树：包含 main 与 feature 两个分支，共 3 个去重节点（snap-1 在两分支共享） */
function createMockTree(overrides?: Partial<SnapshotTreeView>): SnapshotTreeView {
  return {
    currentBranch: "main",
    currentSnapshotId: "snap-2",
    branches: [
      {
        name: "main",
        description: "主分支",
        agentId: null,
        isActive: true,
        root: {
          id: "snap-1",
          message: "初始化文件",
          timestamp: 1700000001,
          isCheckpoint: false,
          agentId: null,
          branchName: "main",
          children: [
            {
              id: "snap-2",
              message: "更新配置",
              timestamp: 1700000002,
              isCheckpoint: true,
              agentId: null,
              branchName: "main",
              children: [],
            },
          ],
        },
      },
      {
        name: "feature",
        description: "特性分支",
        agentId: null,
        isActive: false,
        root: {
          id: "snap-1",
          message: "初始化文件",
          timestamp: 1700000001,
          isCheckpoint: false,
          agentId: null,
          branchName: "main",
          children: [
            {
              id: "snap-3",
              message: "实验改动",
              timestamp: 1700000003,
              isCheckpoint: false,
              agentId: null,
              branchName: "feature",
              children: [],
            },
          ],
        },
      },
    ],
    ...overrides,
  };
}

function createMockSummaries(): SnapshotSummary[] {
  return [
    {
      id: "snap-1",
      message: "初始化文件",
      timestamp: 1700000001,
      isCheckpoint: false,
      agentId: null,
      patchCount: 1,
      patchSummary: [],
    },
    {
      id: "snap-2",
      message: "更新配置",
      timestamp: 1700000002,
      isCheckpoint: true,
      agentId: null,
      patchCount: 2,
      patchSummary: [],
    },
    {
      id: "snap-3",
      message: "实验改动",
      timestamp: 1700000003,
      isCheckpoint: false,
      agentId: null,
      patchCount: 1,
      patchSummary: [],
    },
  ];
}

function createMockDetail(id: string): Snapshot {
  return {
    id,
    parentId: "snap-1",
    branchName: "main",
    message: "更新配置",
    isCheckpoint: true,
    workspaceState: null,
    agentId: null,
    workspaceId: null,
    createdAt: 1700000002,
    metadata: {},
    patches: [],
  };
}

/** 等待微任务队列清空，确保异步 watch / loadTree 执行完毕 */
async function flushPromises(): Promise<void> {
  await Promise.resolve();
  await Promise.resolve();
  await nextTick();
  await Promise.resolve();
}

describe("useSessionSnapshotTree", () => {
  const mountedWrappers: VueWrapper[] = [];

  /** 在真实 Vue 组件 setup 生命周期内挂载 Composable，避免脱离实例告警并覆盖 onMounted/onUnmounted */
  function mountSnapshotTree(options: UseSessionSnapshotTreeOptions) {
    let exposed!: ReturnType<typeof useSessionSnapshotTree>;
    const Host = defineComponent({
      setup() {
        exposed = useSessionSnapshotTree(options);
        return () => null;
      },
    });
    const wrapper = mount(Host);
    mountedWrappers.push(wrapper);
    return { state: exposed, wrapper };
  }

  beforeEach(() => {
    mockedInvoke.mockReset();
    mockedListen.mockReset();
    mockedListen.mockResolvedValue(() => {});
  });

  afterEach(() => {
    while (mountedWrappers.length > 0) {
      mountedWrappers.pop()?.unmount();
    }
    vi.useRealTimers();
  });

  it("自动加载快照树与摘要，并正确统计去重节点数与派生状态", async () => {
    const mockTree = createMockTree();
    const mockSummaries = createMockSummaries();

    mockedInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === "snapshot_get_tree_view") return mockTree;
      if (cmd === "snapshot_get_summaries") return mockSummaries;
      return null;
    });

    const sessionId = ref<string | null>("session-1");
    const { state } = mountSnapshotTree({
      sessionId,
      autoListen: false,
    });

    await flushPromises();

    expect(state.loading.value).toBe(false);
    expect(state.error.value).toBeNull();
    expect(state.tree.value).toEqual(mockTree);
    expect(state.totalSnapshots.value).toBe(3);
    expect(state.hasSnapshots.value).toBe(true);
    expect(state.currentBranch.value).toBe("main");
    expect(state.currentSnapshotId.value).toBe("snap-2");
    expect(state.branches.value).toHaveLength(2);
    expect(state.summaries.value.get("snap-2")?.message).toBe("更新配置");
  });

  it("支持选中快照懒加载详情与清空选中态", async () => {
    const mockTree = createMockTree();
    const mockSummaries = createMockSummaries();
    const mockDetail = createMockDetail("snap-2");

    mockedInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === "snapshot_get_tree_view") return mockTree;
      if (cmd === "snapshot_get_summaries") return mockSummaries;
      if (cmd === "snapshot_get_detail") return mockDetail;
      return null;
    });

    const { state } = mountSnapshotTree({
      sessionId: ref("session-1"),
      autoListen: false,
    });
    await flushPromises();

    const detail = await state.selectSnapshot("snap-2");
    expect(detail).toEqual(mockDetail);
    expect(state.selectedSnapshotId.value).toBe("snap-2");
    expect(state.selectedSnapshot.value).toEqual(mockDetail);
    expect(state.detailLoading.value).toBe(false);

    await state.selectSnapshot(null);
    expect(state.selectedSnapshotId.value).toBeNull();
    expect(state.selectedSnapshot.value).toBeNull();
  });

  it("切换分支与新建分支成功后清空选中态并强制刷新快照树", async () => {
    let activeBranch = "main";
    let activeSnapshot = "snap-2";

    mockedInvoke.mockImplementation(async (cmd: string, args) => {
      if (cmd === "snapshot_get_tree_view") {
        return createMockTree({
          currentBranch: activeBranch,
          currentSnapshotId: activeSnapshot,
        });
      }
      if (cmd === "snapshot_get_summaries") return createMockSummaries();
      if (cmd === "snapshot_get_detail") return createMockDetail("snap-2");
      if (cmd === "snapshot_switch_branch") {
        const payload = args as Record<string, unknown> | undefined;
        activeBranch = String(payload?.branchName ?? "feature");
        activeSnapshot = "snap-3";
        return undefined;
      }
      if (cmd === "snapshot_create_branch") {
        return undefined;
      }
      return null;
    });

    const { state } = mountSnapshotTree({
      sessionId: ref("session-1"),
      autoListen: false,
    });
    await flushPromises();

    await state.selectSnapshot("snap-2");
    expect(state.selectedSnapshotId.value).toBe("snap-2");

    const switched = await state.switchBranch("feature");
    expect(switched).toBe(true);
    expect(mockedInvoke).toHaveBeenCalledWith("snapshot_switch_branch", {
      sessionId: "session-1",
      branchName: "feature",
    });
    expect(state.selectedSnapshotId.value).toBeNull();
    expect(state.currentBranch.value).toBe("feature");
    expect(state.currentSnapshotId.value).toBe("snap-3");

    const created = await state.createBranch("hotfix", "snap-3", "紧急修复");
    expect(created).toBe(true);
    expect(mockedInvoke).toHaveBeenCalledWith("snapshot_create_branch", {
      sessionId: "session-1",
      branchName: "hotfix",
      fromSnapshotId: "snap-3",
      agentId: undefined,
      description: "紧急修复",
    });
  });

  it("回滚支持工作区路径兜底（get_workspace_dir）且缺失路径时拒绝执行", async () => {
    let fallbackWorkspaceDir: string | null = "E:/demo/project";

    mockedInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === "snapshot_get_tree_view") return createMockTree();
      if (cmd === "snapshot_get_summaries") return createMockSummaries();
      if (cmd === "get_workspace_dir") return fallbackWorkspaceDir;
      if (cmd === "snapshot_checkout") return undefined;
      return null;
    });

    const { state } = mountSnapshotTree({
      sessionId: ref("session-1"),
      autoListen: false,
    });
    await flushPromises();

    // 未传入 workspacePath 与 targetDirOverride 时，自动调用 get_workspace_dir 兜底
    const ok = await state.rollback("snap-1");
    expect(ok).toBe(true);
    expect(mockedInvoke).toHaveBeenCalledWith("get_workspace_dir", {
      sessionId: "session-1",
    });
    expect(mockedInvoke).toHaveBeenCalledWith("snapshot_checkout", {
      sessionId: "session-1",
      snapshotId: "snap-1",
      targetDir: "E:/demo/project",
    });

    // 显式传入 targetDirOverride 时优先使用，不触发 get_workspace_dir
    mockedInvoke.mockClear();
    const okOverride = await state.rollback("snap-1", "E:/demo/override");
    expect(okOverride).toBe(true);
    expect(mockedInvoke).toHaveBeenCalledWith("snapshot_checkout", {
      sessionId: "session-1",
      snapshotId: "snap-1",
      targetDir: "E:/demo/override",
    });

    // 无法解析出工作区路径时写入 error 并中止回滚
    fallbackWorkspaceDir = null;
    mockedInvoke.mockClear();
    const failed = await state.rollback("snap-1");
    expect(failed).toBe(false);
    expect(state.error.value).toContain("无法确定工作区路径");
    expect(mockedInvoke).not.toHaveBeenCalledWith(
      "snapshot_checkout",
      expect.anything(),
    );
  });

  it("清空会话 ID 时重置全部状态", async () => {
    mockedInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === "snapshot_get_tree_view") return createMockTree();
      if (cmd === "snapshot_get_summaries") return createMockSummaries();
      return null;
    });

    const sessionId = ref<string | null>("session-1");
    const { state } = mountSnapshotTree({
      sessionId,
      autoListen: false,
    });
    await flushPromises();
    expect(state.totalSnapshots.value).toBe(3);

    sessionId.value = null;
    await flushPromises();

    expect(state.tree.value).toBeNull();
    expect(state.totalSnapshots.value).toBe(0);
    expect(state.hasSnapshots.value).toBe(false);
    expect(state.summaries.value.size).toBe(0);
  });

  it("autoListen 开启时按会话过滤 snapshot-created 防抖刷新，卸载时自动释放监听器", async () => {
    vi.useFakeTimers();
    const listenerHolder: {
      handler: ((event: { payload: { sessionId: string } }) => void) | null;
    } = { handler: null };
    const unlistenMock = vi.fn();

    mockedListen.mockImplementation(async (_eventName, handler) => {
      listenerHolder.handler = handler as (event: { payload: { sessionId: string } }) => void;
      return unlistenMock;
    });

    let treeLoads = 0;
    mockedInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === "snapshot_get_tree_view") {
        treeLoads += 1;
        return createMockTree();
      }
      if (cmd === "snapshot_get_summaries") return createMockSummaries();
      return null;
    });

    const { wrapper } = mountSnapshotTree({
      sessionId: ref("session-1"),
      autoListen: true,
      debounceMs: 100,
    });
    await flushPromises();
    expect(treeLoads).toBe(1);
    expect(listenerHolder.handler).not.toBeNull();

    // 非当前会话事件应被忽略
    listenerHolder.handler?.({ payload: { sessionId: "session-other" } });
    await vi.advanceTimersByTimeAsync(150);
    await flushPromises();
    expect(treeLoads).toBe(1);

    // 当前会话事件触发防抖刷新
    listenerHolder.handler?.({ payload: { sessionId: "session-1" } });
    await vi.advanceTimersByTimeAsync(150);
    await flushPromises();
    expect(treeLoads).toBe(2);

    // 卸载组件自动清理事件监听
    wrapper.unmount();
    expect(unlistenMock).toHaveBeenCalledTimes(1);
  });
});
