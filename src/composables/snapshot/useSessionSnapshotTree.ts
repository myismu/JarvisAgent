/**
 * # useSessionSnapshotTree.ts — 会话级快照树状态管理 Composable
 *
 * 封装 `SnapshotTimelineService` 的会话级响应式状态管理，提供：
 * - 快照树结构、摘要映射、单节点详情懒加载与节点总数统计
 * - `snapshot-created` 跨端事件的会话过滤与防抖刷新
 * - 分支切换、新建分支与回滚操作（含工作区路径多层兜底）
 *
 * ## Key Exports
 * - `UseSessionSnapshotTreeOptions`: Composable 入参配置接口
 * - `useSessionSnapshotTree()`: 会话快照树状态与操作封装函数
 *
 * ## Dependencies
 * - Internal: `@/api`, `@/services/snapshotService`, `@/types`, `@/utils/commandError`
 * - External: `vue`
 */
import {
  computed,
  onMounted,
  onUnmounted,
  ref,
  toValue,
  watch,
  type MaybeRefOrGetter,
} from "vue";
import { getWorkspaceDir, listenTyped } from "../../api";
import {
  SnapshotTimelineService,
  collectAllIdsFromTree,
} from "../../services/snapshotService";
import type {
  Snapshot,
  SnapshotSummary,
  SnapshotTreeView,
} from "../../types";
import { extractCommandErrorMessage } from "../../utils/commandError";
import { buildSnapshotGraphLayout } from "../../utils/snapshotGraphLayout";

/** `useSessionSnapshotTree` 入参配置 */
export interface UseSessionSnapshotTreeOptions {
  /** 当前会话 ID（支持 ref、computed 或 getter 函数） */
  sessionId: MaybeRefOrGetter<string | null>;
  /** 当前会话关联的工作区路径（可选，回滚时若缺失会自动调用后端接口兜底） */
  workspacePath?: MaybeRefOrGetter<string | null | undefined>;
  /** `snapshot-created` 事件防抖延迟（毫秒），默认 250ms */
  debounceMs?: number;
  /** 是否自动监听 `snapshot-created` 事件，默认 true */
  autoListen?: boolean;
}

const DEFAULT_DEBOUNCE_MS = 250;

/**
 * 会话级快照树状态管理 Composable（类似 Java 后端按 sessionId 维护的状态服务）。
 */
export function useSessionSnapshotTree(options: UseSessionSnapshotTreeOptions) {
  const debounceMs = options.debounceMs ?? DEFAULT_DEBOUNCE_MS;
  const autoListen = options.autoListen ?? true;

  // === 核心响应式状态 ===
  const tree = ref<SnapshotTreeView | null>(null);
  const summaries = ref<Map<string, SnapshotSummary>>(new Map());
  const selectedSnapshotId = ref<string | null>(null);
  const selectedSnapshot = ref<Snapshot | null>(null);
  const loading = ref(false);
  const detailLoading = ref(false);
  const mutating = ref(false);
  const error = ref<string | null>(null);

  // === 内部实例与并发/生命周期控制 ===
  let service: SnapshotTimelineService | null = null;
  let activeSessionId: string | null = null;
  let loadVersion = 0;
  let detailVersion = 0;
  let unlistenSnapshot: (() => void) | null = null;
  let debounceTimer: ReturnType<typeof setTimeout> | null = null;
  let disposed = false;

  // === 派生计算属性 ===
  const currentBranch = computed(() => tree.value?.currentBranch ?? "");
  const currentSnapshotId = computed(() => tree.value?.currentSnapshotId ?? "");
  const branches = computed<SnapshotTreeView["branches"]>(() => tree.value?.branches ?? []);

  /** 快照树中去重后的有效快照节点总数 */
  const totalSnapshots = computed(() => {
    if (!tree.value) return 0;
    return new Set(collectAllIdsFromTree(tree.value)).size;
  });

  /** 当前会话是否存在至少一条快照记录 */
  const hasSnapshots = computed(() => totalSnapshots.value > 0);

  /** 清理挂起的防抖定时器 */
  function clearDebounceTimer(): void {
    if (debounceTimer !== null) {
      clearTimeout(debounceTimer);
      debounceTimer = null;
    }
  }

  /** 重置全部响应式状态（用于切换会话或清空会话时） */
  function resetState(): void {
    tree.value = null;
    summaries.value = new Map();
    selectedSnapshotId.value = null;
    selectedSnapshot.value = null;
    error.value = null;
    loading.value = false;
    detailLoading.value = false;
  }

  /**
   * 加载当前会话的快照树与全部节点摘要。
   * 使用递增版本号 `loadVersion` 防止切换会话或高频刷新时的旧请求回写覆盖。
   */
  async function loadTree(loadOptions?: {
    force?: boolean;
  }): Promise<SnapshotTreeView | null> {
    const sid = activeSessionId;
    const currentService = service;
    if (!sid || !currentService) {
      return null;
    }

    if (loadOptions?.force) {
      currentService.clearCache();
    }

    const requestVersion = ++loadVersion;
    loading.value = true;
    error.value = null;

    try {
      const nextTree = await currentService.loadTree();
      // 若期间已切换会话或有更新的加载请求发出，则直接丢弃过期结果
      if (requestVersion !== loadVersion || sid !== activeSessionId) {
        return null;
      }

      tree.value = nextTree;

      const allIds = Array.from(new Set(collectAllIdsFromTree(nextTree)));
      if (allIds.length > 0) {
        const summaryList = await currentService.loadSummaries(allIds);
        if (requestVersion !== loadVersion || sid !== activeSessionId) {
          return null;
        }
        const nextMap = new Map<string, SnapshotSummary>();
        for (const item of summaryList) {
          nextMap.set(item.id, item);
        }
        summaries.value = nextMap;
      } else {
        summaries.value = new Map();
      }

      // 若当前选中的快照已不在最新树中，则自动清空选中态
      if (selectedSnapshotId.value && !allIds.includes(selectedSnapshotId.value)) {
        selectedSnapshotId.value = null;
        selectedSnapshot.value = null;
      }

      return nextTree;
    } catch (err) {
      if (requestVersion === loadVersion && sid === activeSessionId) {
        error.value = extractCommandErrorMessage(err);
      }
      return null;
    } finally {
      if (requestVersion === loadVersion && sid === activeSessionId) {
        loading.value = false;
      }
    }
  }

  /** 强制清理本地缓存并重新拉取快照树 */
  async function refresh(): Promise<SnapshotTreeView | null> {
    return loadTree({ force: true });
  }

  /**
   * 选中指定快照并懒加载其完整详情（含文件补丁列表）。
   * 传入 `null` 可清空当前选中态。
   */
  async function selectSnapshot(snapshotId: string | null): Promise<Snapshot | null> {
    selectedSnapshotId.value = snapshotId;
    const requestVersion = ++detailVersion;

    if (!snapshotId || !service) {
      selectedSnapshot.value = null;
      detailLoading.value = false;
      return null;
    }

    const sid = activeSessionId;
    detailLoading.value = true;

    try {
      const detail = await service.loadDetail(snapshotId);
      if (requestVersion !== detailVersion || sid !== activeSessionId) {
        return null;
      }
      selectedSnapshot.value = detail;
      return detail;
    } catch (err) {
      if (requestVersion === detailVersion && sid === activeSessionId) {
        error.value = extractCommandErrorMessage(err);
      }
      return null;
    } finally {
      if (requestVersion === detailVersion && sid === activeSessionId) {
        detailLoading.value = false;
      }
    }
  }

  /**
   * 解析回滚目标工作区目录（三层兜底）：
   * 1. 调用方显式传入的 `targetDirOverride`
   * 2. Composable 入参 `options.workspacePath`
   * 3. 后端 `getWorkspaceDir(sessionId)` 兜底查询
   */
  async function resolveTargetDir(targetDirOverride?: string): Promise<string | null> {
    const explicitDir = targetDirOverride?.trim();
    if (explicitDir) {
      return explicitDir;
    }

    const optionDir = toValue(options.workspacePath)?.trim();
    if (optionDir) {
      return optionDir;
    }

    if (!activeSessionId) {
      return null;
    }

    try {
      const workspaceDir = await getWorkspaceDir(activeSessionId);
      const normalized = workspaceDir?.trim();
      return normalized || null;
    } catch {
      return null;
    }
  }

  /** 切换到指定快照分支：优先检出该分支最新节点以同步磁盘与指针，空分支时回退到纯指针切换 */
  async function switchBranch(branchName: string): Promise<boolean> {
    const trimmedName = branchName.trim();
    if (!service || !trimmedName) {
      return false;
    }

    mutating.value = true;
    error.value = null;

    try {
      const targetDir = await resolveTargetDir();
      const layout = buildSnapshotGraphLayout(tree.value);
      const branchTip = layout.rows.find((row) => row.branchName === trimmedName);

      if (targetDir && branchTip) {
        await service.checkout(branchTip.node.id, targetDir);
        selectedSnapshotId.value = branchTip.node.id;
      } else {
        await service.switchBranch(trimmedName);
        selectedSnapshotId.value = null;
      }
      selectedSnapshot.value = null;
      await loadTree({ force: true });
      return true;
    } catch (err) {
      error.value = extractCommandErrorMessage(err);
      return false;
    } finally {
      mutating.value = false;
    }
  }

  /** 基于指定快照（或当前快照）创建新分支，成功后自动刷新快照树 */
  async function createBranch(
    branchName: string,
    fromSnapshotId?: string,
    description?: string,
  ): Promise<boolean> {
    const trimmedName = branchName.trim();
    if (!service || !trimmedName) {
      return false;
    }

    mutating.value = true;
    error.value = null;

    try {
      await service.createBranch(trimmedName, fromSnapshotId, undefined, description);
      await loadTree({ force: true });
      return true;
    } catch (err) {
      error.value = extractCommandErrorMessage(err);
      return false;
    } finally {
      mutating.value = false;
    }
  }

  /**
   * 删除指定分支（禁止删除 main 或存在子分支的分支）。
   * 若删除的是当前活跃分支，后端会自动切回父分支并同步恢复工作区代码与对话流。
   */
  async function deleteBranch(branchName: string): Promise<boolean> {
    if (!service || !branchName || branchName === "main") {
      return false;
    }

    mutating.value = true;
    error.value = null;

    try {
      const targetDir = await resolveTargetDir();
      await service.deleteBranch(branchName, targetDir);
      await loadTree({ force: true });
      return true;
    } catch (err) {
      error.value = extractCommandErrorMessage(err);
      return false;
    } finally {
      mutating.value = false;
    }
  }

  /**
   * 将工作区文件回滚到指定快照状态。
   * 若无法解析出有效工作区路径，会写入 `error` 并中止操作，避免误写错误目录。
   */
  async function rollback(
    snapshotId: string,
    targetDirOverride?: string,
  ): Promise<boolean> {
    if (!service || !snapshotId) {
      return false;
    }

    const targetDir = await resolveTargetDir(targetDirOverride);
    if (!targetDir) {
      error.value = "无法确定工作区路径，请先设置工作目录";
      return false;
    }

    mutating.value = true;
    error.value = null;

    try {
      // 使用 checkout 支持任意节点间前进、后退与跨分支切换工作区文件
      await service.checkout(snapshotId, targetDir);
      selectedSnapshotId.value = snapshotId;
      selectedSnapshot.value = null;
      await loadTree({ force: true });
      return true;
    } catch (err) {
      error.value = extractCommandErrorMessage(err);
      return false;
    } finally {
      mutating.value = false;
    }
  }

  /** 清除当前错误提示 */
  function clearError(): void {
    error.value = null;
  }

  /** 防抖触发快照树强制刷新（合并短时间内连续到达的 `snapshot-created` 事件） */
  function scheduleDebouncedRefresh(): void {
    clearDebounceTimer();
    debounceTimer = setTimeout(() => {
      debounceTimer = null;
      if (!disposed && service) {
        void loadTree({ force: true });
      }
    }, debounceMs);
  }

  /** 释放事件监听与防抖定时器资源 */
  function dispose(): void {
    disposed = true;
    clearDebounceTimer();
    if (unlistenSnapshot) {
      unlistenSnapshot();
      unlistenSnapshot = null;
    }
  }

  // 监听会话 ID 变化：重建会话级服务实例并刷新快照树
  watch(
    () => toValue(options.sessionId),
    (newSessionId) => {
      clearDebounceTimer();
      loadVersion++;
      detailVersion++;
      activeSessionId = newSessionId;

      if (newSessionId) {
        service = new SnapshotTimelineService(newSessionId);
        resetState();
        void loadTree();
      } else {
        service = null;
        resetState();
      }
    },
    { immediate: true },
  );

  // 挂载时订阅后端 `snapshot-created` 事件，仅响应当前会话的快照变更
  onMounted(async () => {
    if (!autoListen) return;

    const unlisten = await listenTyped("snapshot-created", (event) => {
      if (!activeSessionId || event.payload.sessionId !== activeSessionId) {
        return;
      }
      scheduleDebouncedRefresh();
    });

    // 若异步订阅完成前组件已卸载，立即解除监听防止内存泄漏
    if (disposed) {
      unlisten();
      return;
    }
    unlistenSnapshot = unlisten;
  });

  onUnmounted(() => {
    dispose();
  });

  return {
    // 状态
    tree,
    summaries,
    selectedSnapshotId,
    selectedSnapshot,
    loading,
    detailLoading,
    mutating,
    error,
    // 派生属性
    currentBranch,
    currentSnapshotId,
    branches,
    totalSnapshots,
    hasSnapshots,
    // 操作方法
    loadTree,
    refresh,
    selectSnapshot,
    switchBranch,
    createBranch,
    deleteBranch,
    rollback,
    clearError,
    dispose,
  };
}
