<!--
# ChangeHistoryPane.vue — 主界面「改动记录」左右分栏工作区

面向主界面宽屏的会话级文件改动记录面板，基于 `useSessionSnapshotTree` 实现：
- 顶部工具栏：快照总数统计、分支切换下拉、新建分支入口、手动刷新
- 左侧栏：快照树可视化列表（支持层级缩进、折叠/展开、当前版本/检查点/Agent 标记）
- 右侧栏：选中快照的元信息、文件改动列表与内嵌 `DiffViewer` 代码差异预览
- 弹窗闭环：规范的新建分支弹窗（表单校验 + 快捷键）与红色回滚二次确认弹窗（复用 `ConfirmModal`）

## Props
- `sessionId`: 当前会话 ID（为 null 时展示无会话空态）
- `workspacePath`: 当前会话工作区路径（可选，回滚时传入兜底）

## Emits
- `rolled-back`: 工作区回滚成功后触发，载荷为目标快照 ID

## Constraints
- 严禁使用 emoji，所有图标均使用纯 SVG 描边图形
- 颜色与表面层级严格遵循 `global.css` 主题变量，兼容浅色/深色模式
- 回滚属于危险操作，确认按钮必须为红色（`confirm-kind="danger"`）
-->
<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, watch } from "vue";
import { useSessionSnapshotTree } from "../../composables/snapshot/useSessionSnapshotTree";
import type { BranchView, Patch, SnapshotNode, SnapshotSummary } from "../../types";
import ConfirmModal from "../common/ConfirmModal.vue";
import DiffViewer from "./DiffViewer.vue";
import FileOpIcon from "./FileOpIcon.vue";
import SnapshotGraphList from "./SnapshotGraphList.vue";

const props = defineProps<{
  /** 当前活跃会话 ID */
  sessionId: string | null;
  /** 当前工作区根目录路径（可选，回滚时作为首选目录） */
  workspacePath?: string | null;
}>();

const emit = defineEmits<{
  /** 回滚成功后通知父组件 */
  (e: "rolled-back", snapshotId: string): void;
}>();

// 接入会话级快照树状态管理（类似后端 Service + 响应式 ViewModel）
const {
  tree,
  summaries,
  selectedSnapshotId,
  selectedSnapshot,
  loading,
  detailLoading,
  mutating,
  error,
  currentBranch,
  currentSnapshotId,
  branches,
  totalSnapshots,
  hasSnapshots,
  refresh,
  selectSnapshot,
  switchBranch,
  createBranch,
  deleteBranch,
  rollback,
  clearError,
} = useSessionSnapshotTree({
  sessionId: () => props.sessionId,
  workspacePath: () => props.workspacePath,
});

// === 左侧快照树折叠与扁平化展示 ===

/** 记录已折叠的快照节点 ID 集合（默认全部展开，仅记录被用户主动收起的节点） */
const collapsedNodeIds = ref<Set<string>>(new Set());

/** 扁平化后的快照树行数据结构，便于在列表里按层级缩进渲染 */
interface FlatSnapshotRow {
  node: SnapshotNode;
  depth: number;
  isCurrent: boolean;
  hasChildren: boolean;
  isCollapsed: boolean;
  summary: SnapshotSummary | undefined;
}

/** 当前激活的分支视图（优先匹配 currentBranch，其次取 isActive，最后兜底首分支） */
const activeBranchView = computed<BranchView | null>(() => {
  const list = branches.value;
  if (!list.length) return null;
  return (
    list.find((b) => b.name === currentBranch.value) ??
    list.find((b) => b.isActive) ??
    list[0] ??
    null
  );
});

/**
 * 将当前分支的树形结构深度优先遍历为扁平列表。
 * 通过 depth 控制左侧缩进与树状引导线，避免递归组件带来的事件透传复杂度。
 */
const flatRows = computed<FlatSnapshotRow[]>(() => {
  const branch = activeBranchView.value;
  if (!branch?.root) return [];

  const result: FlatSnapshotRow[] = [];
  const collapsed = collapsedNodeIds.value;
  const summaryMap = summaries.value;
  const currentId = currentSnapshotId.value;

  const traverse = (node: SnapshotNode, depth: number) => {
    const hasChildren = Array.isArray(node.children) && node.children.length > 0;
    const isCollapsed = collapsed.has(node.id);
    result.push({
      node,
      depth,
      isCurrent: node.id === currentId,
      hasChildren,
      isCollapsed,
      summary: summaryMap.get(node.id),
    });

    if (hasChildren && !isCollapsed) {
      for (const child of node.children) {
        traverse(child, depth + 1);
      }
    }
  };

  traverse(branch.root, 0);
  return result;
});

// === 右侧文件列表与 Diff 预览 ===

/** 当前在右侧选中的 Patch 下标 */
const selectedPatchIndex = ref<number>(0);

/** 当前选中快照对应的摘要信息 */
const selectedSummary = computed<SnapshotSummary | undefined>(() => {
  if (!selectedSnapshotId.value) return undefined;
  return summaries.value.get(selectedSnapshotId.value);
});

/** 当前选中快照包含的 Patch 列表 */
const activePatches = computed<Patch[]>(() => selectedSnapshot.value?.patches ?? []);

/** 当前在 DiffViewer 中预览的 Patch 对象 */
const activePatch = computed<Patch | null>(() => {
  const list = activePatches.value;
  if (!list.length) return null;
  return list[selectedPatchIndex.value] ?? list[0] ?? null;
});

/** 切换选中快照后，自动重置文件预览下标到第一个改动文件 */
watch(
  () => selectedSnapshot.value?.id,
  () => {
    selectedPatchIndex.value = 0;
  },
);

/** 当快照树加载完成且尚未选中任何节点时，自动选中当前版本（或列表首节点） */
watch(
  [() => flatRows.value, () => currentSnapshotId.value],
  ([rows, currentId]) => {
    if (!rows.length) return;
    if (selectedSnapshotId.value && rows.some((r) => r.node.id === selectedSnapshotId.value)) {
      return;
    }
    const targetId =
      (currentId && rows.some((r) => r.node.id === currentId) ? currentId : rows[rows.length - 1]?.node.id) ??
      null;
    if (targetId) {
      void selectSnapshot(targetId);
    }
  },
  { immediate: true },
);

/** 切换会话时重置局部 UI 状态 */
watch(
  () => props.sessionId,
  () => {
    collapsedNodeIds.value = new Set();
    selectedPatchIndex.value = 0;
    closeCreateBranchModal();
    rollbackTarget.value = null;
    branchMenuOpen.value = false;
    deleteBranchTarget.value = null;
  },
);

// === 辅助格式化函数 ===

/** 截取快照短 ID（前 8 位），便于界面紧凑展示 */
function shortId(id: string | null | undefined): string {
  if (!id) return "--";
  return id.slice(0, 8);
}

/** 获取 Patch 展示路径 */
function getPatchPath(patch: Patch): string {
  if (patch.type === "rename_file") {
    return `${patch.old_path} -> ${patch.new_path}`;
  }
  return patch.path;
}

/** 将 Patch 类型映射为 FileOpIcon 可识别的操作名 */
function getPatchOpType(patch: Patch): string {
  switch (patch.type) {
    case "create_file":
      return "create";
    case "delete_file":
      return "delete";
    case "update_file":
      return "update";
    case "rename_file":
      return "rename";
    default:
      return "update";
  }
}

/** 获取 Patch 操作的中文短标签 */
function getPatchOpLabel(patch: Patch): string {
  switch (patch.type) {
    case "create_file":
      return "新增";
    case "delete_file":
      return "删除";
    case "update_file":
      return "修改";
    case "rename_file":
      return "重命名";
    default:
      return "变更";
  }
}

/** 计算单个 Patch 的增删行数（优先匹配 summary 中的精确统计） */
function getPatchLineStats(patch: Patch, index: number): { added: number; removed: number } {
  const fromSummary = selectedSummary.value?.patchSummary?.[index];
  if (fromSummary) {
    return {
      added: fromSummary.linesAdded || 0,
      removed: fromSummary.linesRemoved || 0,
    };
  }
  if (patch.type === "create_file") {
    const lines = patch.content ? patch.content.split("\n").length : 0;
    return { added: lines, removed: 0 };
  }
  return { added: 0, removed: 0 };
}

/** 格式化完整时间戳（用于右侧详情头展示） */
function formatFullTime(timestamp: number | null | undefined): string {
  if (!timestamp) return "--";
  const ms = timestamp < 1_000_000_000_000 ? timestamp * 1000 : timestamp;
  const date = new Date(ms);
  if (Number.isNaN(date.getTime())) return "--";
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`;
}

// === 分支切换与新建分支弹窗 ===

/** 新建分支弹窗状态 */
const branchModalOpen = ref(false);
const branchNameInput = ref("");
const branchDescInput = ref("");
const branchBaseSnapshotId = ref<string | undefined>(undefined);
const branchFormError = ref<string | null>(null);
const branchNameInputRef = ref<HTMLInputElement | null>(null);

/** 打开新建分支弹窗（可指定基准快照 ID，默认取当前选中快照或当前版本） */
function openCreateBranchModal(fromSnapshotId?: string): void {
  branchBaseSnapshotId.value = fromSnapshotId || selectedSnapshotId.value || currentSnapshotId.value || undefined;
  branchNameInput.value = "";
  branchDescInput.value = "";
  branchFormError.value = null;
  branchModalOpen.value = true;
  void nextTick(() => {
    branchNameInputRef.value?.focus();
  });
}

/** 关闭新建分支弹窗 */
function closeCreateBranchModal(): void {
  if (mutating.value) return;
  branchModalOpen.value = false;
  branchFormError.value = null;
}

/** 校验并提交新建分支表单 */
async function submitCreateBranch(): Promise<void> {
  const name = branchNameInput.value.trim();
  if (!name) {
    branchFormError.value = "请输入分支名称";
    return;
  }
  if (/\s/.test(name)) {
    branchFormError.value = "分支名称不能包含空格";
    return;
  }
  if (branches.value.some((b) => b.name === name)) {
    branchFormError.value = `分支 "${name}" 已存在，请换一个名称`;
    return;
  }

  branchFormError.value = null;
  const ok = await createBranch(
    name,
    branchBaseSnapshotId.value,
    branchDescInput.value.trim() || undefined,
  );
  if (ok) {
    branchModalOpen.value = false;
  }
}

/** 监听 ESC 关闭新建分支弹窗 */
function handleWindowKeydown(event: KeyboardEvent): void {
  if (event.key === "Escape" && branchModalOpen.value && !mutating.value) {
    event.preventDefault();
    closeCreateBranchModal();
  }
}

watch(branchModalOpen, (open) => {
  if (open) {
    window.addEventListener("keydown", handleWindowKeydown);
  } else {
    window.removeEventListener("keydown", handleWindowKeydown);
  }
});

onBeforeUnmount(() => {
  window.removeEventListener("keydown", handleWindowKeydown);
  window.removeEventListener("mousedown", handleDocumentClick);
});

// === 红色回滚二次确认弹窗 ===

/** 待确认回滚的目标快照信息 */
const rollbackTarget = ref<{ id: string; label: string } | null>(null);

/** 打开回滚二次确认弹窗 */
function requestRollback(snapshotId: string, message?: string | null): void {
  if (!snapshotId || mutating.value) return;
  rollbackTarget.value = {
    id: snapshotId,
    label: message?.trim() || `快照 ${shortId(snapshotId)}`,
  };
}

/** 取消回滚确认 */
function cancelRollback(): void {
  if (mutating.value) return;
  rollbackTarget.value = null;
}

/** 自定义分支下拉菜单开关与容器引用 */
const branchMenuOpen = ref(false);
const branchDropdownRef = ref<HTMLElement | null>(null);

function toggleBranchMenu(): void {
  if (loading.value || mutating.value) return;
  branchMenuOpen.value = !branchMenuOpen.value;
}

async function handleSelectBranchItem(targetBranch: string): Promise<void> {
  branchMenuOpen.value = false;
  if (!targetBranch || targetBranch === currentBranch.value) return;
  await switchBranch(targetBranch);
}

/** 待确认删除的分支名 */
const deleteBranchTarget = ref<string | null>(null);

function requestDeleteBranch(branchName: string): void {
  if (!branchName || branchName === "main" || mutating.value) return;
  branchMenuOpen.value = false;
  deleteBranchTarget.value = branchName;
}

function cancelDeleteBranch(): void {
  if (mutating.value) return;
  deleteBranchTarget.value = null;
}

async function confirmDeleteBranch(): Promise<void> {
  if (!deleteBranchTarget.value) return;
  const targetName = deleteBranchTarget.value;
  const ok = await deleteBranch(targetName);
  if (ok) {
    deleteBranchTarget.value = null;
  }
}

function handleDocumentClick(event: MouseEvent): void {
  if (!branchMenuOpen.value) return;
  const el = branchDropdownRef.value;
  if (el && !el.contains(event.target as Node)) {
    branchMenuOpen.value = false;
  }
}

watch(branchMenuOpen, (open) => {
  if (open) {
    window.addEventListener("mousedown", handleDocumentClick);
  } else {
    window.removeEventListener("mousedown", handleDocumentClick);
  }
});

/** 执行确认回滚 */
async function confirmRollback(): Promise<void> {
  if (!rollbackTarget.value) return;
  const targetId = rollbackTarget.value.id;
  const ok = await rollback(targetId);
  if (ok) {
    rollbackTarget.value = null;
    emit("rolled-back", targetId);
  }
}
</script>

<template>
  <section class="change-history-pane" aria-label="改动记录">
    <!-- 顶部工具栏：标题、总数、分支切换、新建分支、刷新 -->
    <header class="pane-toolbar">
      <div class="toolbar-left">
        <div class="toolbar-title-group">
          <svg
            class="toolbar-icon"
            width="16"
            height="16"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            stroke-width="2"
            stroke-linecap="round"
            stroke-linejoin="round"
            aria-hidden="true"
          >
            <circle cx="12" cy="12" r="9" />
            <polyline points="12 7 12 12 15 15" />
          </svg>
          <h2 class="toolbar-title">改动记录</h2>
          <span v-if="hasSnapshots" class="count-badge">{{ totalSnapshots }} 个快照</span>
        </div>
      </div>

      <div class="toolbar-actions">
        <!-- 分支切换与删除下拉菜单 -->
        <div
          v-if="branches.length > 0"
          ref="branchDropdownRef"
          class="branch-dropdown"
        >
          <button
            type="button"
            class="branch-switcher branch-trigger"
            :disabled="loading || mutating"
            aria-label="切换或管理快照分支"
            :aria-expanded="branchMenuOpen"
            @click="toggleBranchMenu"
          >
            <svg
              class="branch-icon"
              width="14"
              height="14"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              stroke-width="2"
              stroke-linecap="round"
              stroke-linejoin="round"
              aria-hidden="true"
            >
              <line x1="6" y1="3" x2="6" y2="15" />
              <circle cx="18" cy="6" r="3" />
              <circle cx="6" cy="18" r="3" />
              <path d="M18 9a9 9 0 0 1-9 9" />
            </svg>
            <span class="branch-trigger-label">{{ currentBranch }}</span>
            <svg
              class="branch-chevron"
              :class="{ open: branchMenuOpen }"
              width="12"
              height="12"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              stroke-width="2"
              stroke-linecap="round"
              stroke-linejoin="round"
              aria-hidden="true"
            >
              <polyline points="6 9 12 15 18 9" />
            </svg>
          </button>

          <div v-if="branchMenuOpen" class="branch-menu" role="menu">
            <div
              v-for="branch in branches"
              :key="branch.name"
              class="branch-menu-item"
              :class="{ active: branch.name === currentBranch }"
              role="menuitem"
              @click="handleSelectBranchItem(branch.name)"
            >
              <span class="branch-menu-name" :title="branch.name">{{ branch.name }}</span>
              <span v-if="branch.name === currentBranch" class="branch-menu-active-tag">当前</span>
              <button
                v-if="branch.name !== 'main'"
                type="button"
                class="branch-delete-btn"
                title="删除此分支"
                aria-label="删除分支"
                :disabled="mutating"
                @click.stop="requestDeleteBranch(branch.name)"
              >
                <svg
                  width="12"
                  height="12"
                  viewBox="0 0 24 24"
                  fill="none"
                  stroke="currentColor"
                  stroke-width="2"
                  stroke-linecap="round"
                  stroke-linejoin="round"
                  aria-hidden="true"
                >
                  <polyline points="3 6 5 6 21 6" />
                  <path d="M19 6l-1 14a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2L5 6" />
                  <path d="M10 11v6" />
                  <path d="M14 11v6" />
                  <path d="M9 6V4a1 1 0 0 1 1-1h4a1 1 0 0 1 1 1v2" />
                </svg>
              </button>
            </div>
          </div>
        </div>

        <!-- 刷新按钮 -->
        <button
          type="button"
          class="toolbar-btn"
          :disabled="!sessionId || loading || mutating"
          @click="refresh()"
        >
          <svg
            class="refresh-icon"
            :class="{ spinning: loading }"
            width="14"
            height="14"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            stroke-width="2"
            stroke-linecap="round"
            stroke-linejoin="round"
            aria-hidden="true"
          >
            <polyline points="23 4 23 10 17 10" />
            <polyline points="1 20 1 14 7 14" />
            <path d="M3.51 9a9 9 0 0 1 14.85-3.36L23 10M1 14l4.64 4.36A9 9 0 0 0 20.49 15" />
          </svg>
          <span>{{ loading ? "刷新中" : "刷新" }}</span>
        </button>
      </div>
    </header>

    <!-- 错误提示条 -->
    <div v-if="error" class="error-banner" role="alert">
      <span class="error-text">{{ error }}</span>
      <button type="button" class="error-dismiss" aria-label="关闭错误提示" @click="clearError()">
        <svg
          width="14"
          height="14"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          stroke-width="2"
          stroke-linecap="round"
          aria-hidden="true"
        >
          <line x1="18" y1="6" x2="6" y2="18" />
          <line x1="6" y1="6" x2="18" y2="18" />
        </svg>
      </button>
    </div>

    <!-- 空态：无活跃会话 -->
    <div v-if="!sessionId" class="pane-empty-state">
      <p class="empty-title">暂无活跃会话</p>
      <p class="empty-desc">请先在左侧选择一个会话，即可查看该会话下的文件改动历史与快照树。</p>
    </div>

    <!-- 首次加载态 -->
    <div v-else-if="loading && !tree" class="pane-empty-state">
      <p class="empty-title">正在加载改动记录...</p>
    </div>

    <!-- 空态：当前会话尚无快照 -->
    <div v-else-if="!hasSnapshots" class="pane-empty-state">
      <p class="empty-title">暂无文件改动快照</p>
      <p class="empty-desc">当 Agent 对工作区文件执行创建、修改、删除或重命名操作后，改动快照会自动记录在这里。</p>
    </div>

    <!-- 主体：左右分栏工作区 -->
    <div v-else class="pane-split">
      <!-- 左栏：Git 轨道风格快照分支树 -->
      <aside class="tree-sidebar" aria-label="快照分支轨道树">
        <SnapshotGraphList
          :tree="tree"
          :summaries="summaries"
          :selected-snapshot-id="selectedSnapshotId"
          :mutating="mutating"
          @select="selectSnapshot"
          @switch-branch="switchBranch"
          @create-branch="openCreateBranchModal"
          @rollback="(payload) => { rollbackTarget = payload; }"
        />
      </aside>

      <!-- 右栏：快照详情、文件改动列表与内嵌 DiffViewer -->
      <main class="detail-panel" aria-label="快照改动详情">
        <div v-if="detailLoading" class="detail-placeholder">
          <p class="empty-title">正在加载快照详情...</p>
        </div>

        <div v-else-if="!selectedSnapshot" class="detail-placeholder">
          <p class="empty-title">请选择左侧快照节点</p>
          <p class="empty-desc">点击任意快照节点即可查看文件改动列表与逐行代码差异。</p>
        </div>

        <template v-else>
          <!-- 快照详情头部 -->
          <div class="detail-header">
            <div class="detail-header-info">
              <div class="detail-title-line">
                <h3 class="detail-title">
                  {{ selectedSnapshot.message || `快照 ${shortId(selectedSnapshot.id)}` }}
                </h3>
                <span class="snapshot-id-pill">{{ shortId(selectedSnapshot.id) }}</span>
                <span v-if="selectedSnapshot.id === currentSnapshotId" class="badge badge-current">
                  当前版本
                </span>
                <span v-if="selectedSnapshot.isCheckpoint" class="badge badge-checkpoint">
                  检查点
                </span>
              </div>
              <div class="detail-submeta">
                <span>分支: {{ selectedSnapshot.branchName }}</span>
                <span class="meta-sep">/</span>
                <span>{{ formatFullTime(selectedSnapshot.createdAt) }}</span>
                <span class="meta-sep">/</span>
                <span>共 {{ activePatches.length }} 项文件改动</span>
              </div>
            </div>

            <div class="detail-header-actions">
              <button
                type="button"
                class="toolbar-btn"
                :disabled="mutating"
                @click="openCreateBranchModal(selectedSnapshot.id)"
              >
                从此新建分支
              </button>
              <button
                type="button"
                class="danger-outline-btn"
                :disabled="mutating || selectedSnapshot.id === currentSnapshotId"
                :title="
                  selectedSnapshot.id === currentSnapshotId
                    ? '当前工作区已处于此快照版本'
                    : '将工作区文件恢复到此快照状态'
                "
                @click="requestRollback(selectedSnapshot.id, selectedSnapshot.message)"
              >
                回滚到此版本
              </button>
            </div>
          </div>

          <!-- 无文件变更时的提示 -->
          <div v-if="activePatches.length === 0" class="detail-placeholder">
            <p class="empty-title">该快照没有文件改动记录</p>
            <p class="empty-desc">这可能是一个初始基线快照或仅包含元信息的检查点。</p>
          </div>

          <!-- 文件改动列表 + 内嵌 DiffViewer -->
          <div v-else class="detail-body">
            <!-- 文件改动列表 -->
            <div class="changed-files-bar" role="listbox" aria-label="改动文件列表">
              <button
                v-for="(patch, idx) in activePatches"
                :key="`${getPatchPath(patch)}-${idx}`"
                type="button"
                class="file-item"
                :class="{ active: idx === selectedPatchIndex }"
                role="option"
                :aria-selected="idx === selectedPatchIndex"
                @click="selectedPatchIndex = idx"
              >
                <span class="file-op-badge" :class="`op-${getPatchOpType(patch)}`">
                  <FileOpIcon :op="getPatchOpType(patch)" :size="13" />
                  <span>{{ getPatchOpLabel(patch) }}</span>
                </span>
                <span class="file-path" :title="getPatchPath(patch)">
                  {{ getPatchPath(patch) }}
                </span>
                <span class="file-stats">
                  <span v-if="getPatchLineStats(patch, idx).added > 0" class="meta-added">
                    +{{ getPatchLineStats(patch, idx).added }}
                  </span>
                  <span v-if="getPatchLineStats(patch, idx).removed > 0" class="meta-removed">
                    -{{ getPatchLineStats(patch, idx).removed }}
                  </span>
                </span>
              </button>
            </div>

            <!-- 内嵌 DiffViewer 区域 -->
            <div class="diff-container">
              <DiffViewer v-if="activePatch" :patch="activePatch" />
            </div>
          </div>
        </template>
      </main>
    </div>

    <!-- 规范的新建分支弹窗 -->
    <Teleport to="body">
      <div
        v-if="branchModalOpen"
        class="modal-overlay"
        @click="closeCreateBranchModal"
      >
        <div
          class="branch-modal"
          role="dialog"
          aria-modal="true"
          aria-label="新建快照分支"
          @click.stop
        >
          <header class="modal-header">
            <h3>新建快照分支</h3>
            <button
              type="button"
              class="modal-close-btn"
              :disabled="mutating"
              aria-label="关闭弹窗"
              @click="closeCreateBranchModal"
            >
              <svg
                width="14"
                height="14"
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                stroke-width="2"
                stroke-linecap="round"
                aria-hidden="true"
              >
                <line x1="18" y1="6" x2="6" y2="18" />
                <line x1="6" y1="6" x2="18" y2="18" />
              </svg>
            </button>
          </header>

          <form class="modal-form" @submit.prevent="submitCreateBranch">
            <div class="form-field">
              <label for="new-branch-name" class="form-label">分支名称</label>
              <input
                id="new-branch-name"
                ref="branchNameInputRef"
                v-model="branchNameInput"
                type="text"
                class="form-input"
                placeholder="例如：experiment-refactor"
                :disabled="mutating"
                autocomplete="off"
              />
            </div>

            <div class="form-field">
              <label class="form-label">基准快照</label>
              <div class="form-readonly-value">
                {{ branchBaseSnapshotId ? shortId(branchBaseSnapshotId) : "当前最新快照" }}
              </div>
            </div>

            <div class="form-field">
              <label for="new-branch-desc" class="form-label">分支说明（可选）</label>
              <input
                id="new-branch-desc"
                v-model="branchDescInput"
                type="text"
                class="form-input"
                placeholder="简述该分支的实验目的"
                :disabled="mutating"
                autocomplete="off"
              />
            </div>

            <p v-if="branchFormError" class="form-error" role="alert">
              {{ branchFormError }}
            </p>

            <footer class="modal-footer">
              <button
                type="button"
                class="toolbar-btn"
                :disabled="mutating"
                @click="closeCreateBranchModal"
              >
                取消
              </button>
              <button
                type="submit"
                class="primary-btn"
                :disabled="mutating"
              >
                {{ mutating ? "创建中..." : "创建分支" }}
              </button>
            </footer>
          </form>
        </div>
      </div>
    </Teleport>

    <!-- 红色回滚二次确认弹窗（复用通用 ConfirmModal） -->
    <ConfirmModal
      :open="Boolean(rollbackTarget)"
      title="确认回滚工作区"
      :message="`即将把工作区文件恢复到「${rollbackTarget?.label ?? ''}」(${shortId(rollbackTarget?.id)}) 对应的状态。`"
      warning="当前工作区中的后续文件修改将被覆盖；回滚完成后仍可在快照树中切换到其他历史版本。"
      confirm-text="确认回滚"
      cancel-text="取消"
      confirm-kind="danger"
      :loading="mutating"
      @confirm="confirmRollback"
      @cancel="cancelRollback"
    />

    <!-- 删除分支二次确认弹窗 -->
    <ConfirmModal
      :open="Boolean(deleteBranchTarget)"
      title="确认删除分支"
      :message="`即将删除分支「${deleteBranchTarget ?? ''}」。`"
      warning="将同步移除该分支专属的对话记录、AI 记忆与代码快照（不影响公共历史）；若当前正处于此分支，将自动切回父分支。"
      confirm-text="确认删除"
      cancel-text="取消"
      confirm-kind="danger"
      :loading="mutating"
      @confirm="confirmDeleteBranch"
      @cancel="cancelDeleteBranch"
    />
  </section>
</template>

<style scoped>
.change-history-pane {
  flex: 1 1 100%;
  width: 100%;
  min-width: 0;
  display: flex;
  flex-direction: column;
  height: 100%;
  min-height: 0;
  overflow: hidden;
  background: var(--bg-panel);
  color: var(--text-main);
}

/* === 顶部工具栏 === */
.pane-toolbar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 8px 12px;
  padding: 10px 16px;
  border-bottom: 1px solid var(--border-color);
  background: var(--bg-panel);
  flex-shrink: 0;
}

.toolbar-left {
  display: flex;
  align-items: center;
  min-width: 0;
}

.toolbar-title-group {
  display: flex;
  align-items: center;
  gap: 8px;
}

.toolbar-icon {
  color: var(--text-muted);
  flex-shrink: 0;
}

.toolbar-title {
  margin: 0;
  font-size: 0.95rem;
  font-weight: var(--fw-semibold);
  color: var(--text-main);
}

.count-badge {
  font-size: 0.75rem;
  color: var(--text-muted);
  background: var(--surface-1);
  border: 1px solid var(--border-color);
  border-radius: 999px;
  padding: 2px 8px;
}

.toolbar-actions {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}

.branch-switcher {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 0 8px;
  height: 30px;
  background: var(--surface-1);
  border: 1px solid var(--border-color);
  border-radius: 6px;
  color: var(--text-soft);
}

.branch-icon {
  color: var(--text-muted);
  flex-shrink: 0;
}

.branch-select {
  border: none;
  background: transparent;
  color: var(--text-main);
  font-size: 0.82rem;
  font-family: var(--font-mono);
  outline: none;
  cursor: pointer;
  max-width: 180px;
}

.toolbar-btn {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  height: 30px;
  padding: 0 10px;
  border-radius: 6px;
  border: 1px solid var(--border-color);
  background: var(--bg-panel);
  color: var(--text-soft);
  font-size: 0.82rem;
  font-weight: 500;
  cursor: pointer;
  transition: background 0.15s ease, border-color 0.15s ease, color 0.15s ease;
}

.toolbar-btn:hover:not(:disabled) {
  background: var(--surface-1);
  border-color: var(--border-strong);
  color: var(--text-main);
}

.toolbar-btn:disabled {
  opacity: 0.5;
  cursor: not-allowed;
}

.primary-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  height: 32px;
  padding: 0 14px;
  border-radius: 6px;
  border: 1px solid var(--btn-primary-bg);
  background: var(--btn-primary-bg);
  color: var(--btn-primary-fg);
  font-size: 0.82rem;
  font-weight: var(--fw-semibold);
  cursor: pointer;
  transition: background 0.15s ease;
}

.primary-btn:hover:not(:disabled) {
  background: var(--btn-primary-bg-hover);
}

.primary-btn:disabled {
  opacity: 0.5;
  cursor: not-allowed;
}

.danger-outline-btn {
  display: inline-flex;
  align-items: center;
  height: 30px;
  padding: 0 10px;
  border-radius: 6px;
  border: 1px solid var(--border-danger);
  background: transparent;
  color: var(--accent-red);
  font-size: 0.82rem;
  font-weight: var(--fw-semibold);
  cursor: pointer;
  transition: background 0.15s ease, color 0.15s ease;
}

.danger-outline-btn:hover:not(:disabled) {
  background: var(--surface-danger);
  color: var(--text-on-danger);
}

.danger-outline-btn:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}

.refresh-icon.spinning {
  animation: spin 0.9s linear infinite;
}

@keyframes spin {
  from {
    transform: rotate(0deg);
  }
  to {
    transform: rotate(360deg);
  }
}

/* === 错误提示条 === */
.error-banner {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 8px 16px;
  background: var(--surface-1);
  border-bottom: 1px solid var(--border-danger);
  color: var(--accent-red);
  font-size: 0.82rem;
  flex-shrink: 0;
}

.error-text {
  min-width: 0;
  word-break: break-word;
}

.error-dismiss {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 22px;
  height: 22px;
  border: none;
  background: transparent;
  color: var(--accent-red);
  border-radius: 4px;
  cursor: pointer;
}

.error-dismiss:hover {
  background: var(--surface-2);
}

/* === 空态与占位 === */
.pane-empty-state,
.detail-placeholder {
  flex: 1;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  padding: 32px 24px;
  text-align: center;
  color: var(--text-muted);
}

.empty-title {
  margin: 0 0 6px;
  font-size: 0.95rem;
  font-weight: var(--fw-semibold);
  color: var(--text-soft);
}

.empty-desc {
  margin: 0;
  max-width: 420px;
  font-size: 0.84rem;
  line-height: 1.5;
  color: var(--text-faint);
}

/* === 左右分栏主体 === */
.pane-split {
  flex: 1;
  display: flex;
  min-width: 0;
  min-height: 0;
  overflow: hidden;
}

/* 左栏：Git 轨道分支树 */
.tree-sidebar {
  flex: 0 0 clamp(280px, 38%, 460px);
  min-width: 0;
  display: flex;
  flex-direction: column;
  border-right: 1px solid var(--border-color);
  background: var(--bg-sidebar);
  min-height: 0;
}

.sidebar-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 10px 14px;
  border-bottom: 1px solid var(--border-color);
  flex-shrink: 0;
}

.sidebar-title {
  font-size: 0.82rem;
  font-weight: var(--fw-semibold);
  color: var(--text-soft);
}

.sidebar-branch-tag {
  font-size: 0.74rem;
  font-family: var(--font-mono);
  color: var(--text-muted);
  background: var(--surface-1);
  border: 1px solid var(--border-color);
  border-radius: 4px;
  padding: 1px 6px;
}

.tree-list {
  flex: 1;
  overflow-y: auto;
  padding: 6px 0;
}

.tree-row {
  display: flex;
  align-items: flex-start;
  gap: 6px;
  padding: 8px 12px;
  cursor: pointer;
  border-left: 2px solid transparent;
  transition: background 0.12s ease;
}

.tree-row:hover {
  background: var(--surface-1);
}

.tree-row.selected {
  background: var(--surface-2);
  border-left-color: var(--accent-blue);
}

.collapse-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 18px;
  height: 18px;
  margin-top: 1px;
  border: none;
  background: transparent;
  color: var(--text-muted);
  border-radius: 4px;
  cursor: pointer;
  flex-shrink: 0;
}

.collapse-btn:hover {
  background: var(--surface-2);
  color: var(--text-main);
}

.chevron-icon {
  transition: transform 0.15s ease;
}

.chevron-icon.collapsed {
  transform: rotate(-90deg);
}

.collapse-spacer {
  width: 18px;
  height: 18px;
  flex-shrink: 0;
}

.node-dot {
  width: 8px;
  height: 8px;
  border-radius: 50%;
  margin-top: 6px;
  background: var(--text-faint);
  flex-shrink: 0;
}

.node-dot.checkpoint {
  background: var(--accent-green);
}

.node-dot.current {
  background: var(--accent-blue);
  box-shadow: 0 0 0 3px var(--surface-1);
}

.node-content {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.node-title-row {
  display: flex;
  align-items: center;
  gap: 6px;
}

.node-message {
  font-size: 0.84rem;
  font-weight: 500;
  color: var(--text-main);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.node-badges {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 4px;
}

.badge {
  display: inline-flex;
  align-items: center;
  font-size: 0.7rem;
  font-weight: var(--fw-semibold);
  padding: 1px 6px;
  border-radius: 4px;
  border: 1px solid var(--border-color);
  background: var(--surface-1);
  color: var(--text-soft);
}

.badge-current {
  border-color: var(--accent-blue);
  color: var(--accent-blue);
  background: var(--bg-panel);
}

.badge-checkpoint {
  border-color: var(--accent-green);
  color: var(--accent-green);
  background: var(--bg-panel);
}

.badge-agent {
  font-family: var(--font-mono);
  color: var(--text-muted);
}

.node-meta {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: 0.74rem;
  color: var(--text-faint);
}

.meta-added {
  color: var(--accent-green);
  font-family: var(--font-mono);
  font-weight: var(--fw-semibold);
}

.meta-removed {
  color: var(--accent-red);
  font-family: var(--font-mono);
  font-weight: var(--fw-semibold);
}

/* 右栏：快照详情与 Diff */
.detail-panel {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  background: var(--bg-panel);
  min-height: 0;
}

.detail-header {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 12px;
  padding: 12px 16px;
  border-bottom: 1px solid var(--border-color);
  flex-shrink: 0;
}

.detail-header-info {
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.detail-title-line {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px;
}

.detail-title {
  margin: 0;
  font-size: 0.95rem;
  font-weight: var(--fw-semibold);
  color: var(--text-main);
}

.snapshot-id-pill {
  font-family: var(--font-mono);
  font-size: 0.74rem;
  color: var(--text-muted);
  background: var(--surface-1);
  border: 1px solid var(--border-color);
  border-radius: 4px;
  padding: 1px 6px;
}

.detail-submeta {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 6px;
  font-size: 0.78rem;
  color: var(--text-muted);
}

.meta-sep {
  color: var(--text-faint);
}

.detail-header-actions {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-shrink: 0;
}

.detail-body {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
  overflow: hidden;
}

/* 改动文件列表 */
.changed-files-bar {
  display: flex;
  flex-direction: column;
  max-height: 180px;
  overflow-y: auto;
  border-bottom: 1px solid var(--border-color);
  background: var(--bg-sidebar);
  flex-shrink: 0;
}

.file-item {
  display: flex;
  align-items: center;
  gap: 10px;
  width: 100%;
  padding: 7px 16px;
  border: none;
  border-bottom: 1px solid var(--border-color);
  background: transparent;
  color: var(--text-soft);
  text-align: left;
  cursor: pointer;
  font-size: 0.82rem;
  transition: background 0.12s ease;
}

.file-item:last-child {
  border-bottom: none;
}

.file-item:hover {
  background: var(--surface-1);
}

.file-item.active {
  background: var(--surface-2);
  color: var(--text-main);
  font-weight: var(--fw-semibold);
}

.file-op-badge {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  font-size: 0.74rem;
  padding: 1px 6px;
  border-radius: 4px;
  background: var(--bg-panel);
  border: 1px solid var(--border-color);
  flex-shrink: 0;
}

.file-op-badge.op-create {
  color: var(--accent-green);
}

.file-op-badge.op-delete {
  color: var(--accent-red);
}

.file-op-badge.op-update {
  color: var(--accent-blue);
}

.file-op-badge.op-rename {
  color: var(--text-warning);
}

.file-path {
  flex: 1;
  min-width: 0;
  font-family: var(--font-mono);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.file-stats {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-size: 0.76rem;
  flex-shrink: 0;
}

.diff-container {
  flex: 1;
  min-height: 0;
  overflow: auto;
  padding: 12px 16px;
  background: var(--bg-panel);
}

/* === 新建分支弹窗 === */
.modal-overlay {
  position: fixed;
  inset: 0;
  z-index: 1200;
  background: rgba(0, 0, 0, 0.45);
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 16px;
}

.branch-modal {
  width: 100%;
  max-width: 440px;
  background: var(--surface-overlay);
  border: 1px solid var(--border-color);
  border-radius: 10px;
  color: var(--text-main);
  box-shadow: 0 12px 32px rgba(0, 0, 0, 0.18);
  overflow: hidden;
}

.modal-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 14px 16px;
  border-bottom: 1px solid var(--border-color);
}

.modal-header h3 {
  margin: 0;
  font-size: 0.95rem;
  font-weight: var(--fw-semibold);
}

.modal-close-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 26px;
  height: 26px;
  border: none;
  background: transparent;
  color: var(--text-muted);
  border-radius: 6px;
  cursor: pointer;
}

.modal-close-btn:hover:not(:disabled) {
  background: var(--surface-1);
  color: var(--text-main);
}

.modal-form {
  padding: 16px;
  display: flex;
  flex-direction: column;
  gap: 14px;
}

.form-field {
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.form-label {
  font-size: 0.82rem;
  font-weight: var(--fw-semibold);
  color: var(--text-soft);
}

.form-input {
  height: 34px;
  padding: 0 10px;
  border-radius: 6px;
  border: 1px solid var(--border-color);
  background: var(--bg-panel);
  color: var(--text-main);
  font-size: 0.84rem;
  outline: none;
}

.form-input:focus {
  border-color: var(--accent-blue);
}

.form-readonly-value {
  height: 34px;
  padding: 0 10px;
  display: flex;
  align-items: center;
  border-radius: 6px;
  border: 1px solid var(--border-color);
  background: var(--surface-1);
  color: var(--text-muted);
  font-family: var(--font-mono);
  font-size: 0.82rem;
}

.form-error {
  margin: 0;
  font-size: 0.8rem;
  color: var(--accent-red);
}

.modal-footer {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  gap: 8px;
  padding-top: 4px;
}

/* 窄窗口响应式适配：切换为上下分栏，避免左右挤压截断 */
@media (max-width: 960px) {
  .pane-split {
    flex-direction: column;
  }

  .tree-sidebar {
    flex: 0 0 auto;
    max-height: 38%;
    border-right: none;
    border-bottom: 1px solid var(--border-color);
  }
}

/* 自定义分支切换与删除下拉菜单 */
.branch-dropdown {
  position: relative;
}

.branch-trigger {
  cursor: pointer;
  color: var(--text-primary);
  font-size: 12px;
  gap: 6px;
}

.branch-trigger-label {
  max-width: 140px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.branch-chevron {
  color: var(--text-tertiary);
  transition: transform 0.15s ease;
}

.branch-chevron.open {
  transform: rotate(180deg);
}

.branch-menu {
  position: absolute;
  top: calc(100% + 4px);
  right: 0;
  min-width: 180px;
  max-width: 260px;
  max-height: 280px;
  overflow-y: auto;
  padding: 4px;
  border-radius: 8px;
  border: 1px solid var(--border-color);
  background: var(--bg-panel);
  box-shadow: 0 8px 24px rgba(0, 0, 0, 0.14);
  z-index: 40;
}

.branch-menu-item {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 6px 8px;
  border-radius: 6px;
  font-size: 12px;
  color: var(--text-primary);
  cursor: pointer;
  transition: background-color 0.12s ease;
}

.branch-menu-item:hover {
  background: var(--bg-hover);
}

.branch-menu-item.active {
  font-weight: 600;
  color: var(--accent-primary, #2563eb);
}

.branch-menu-name {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.branch-menu-active-tag {
  font-size: 10px;
  font-weight: 500;
  padding: 1px 5px;
  border-radius: 4px;
  background: color-mix(in srgb, var(--accent-primary, #2563eb) 12%, transparent);
  color: var(--accent-primary, #2563eb);
}

.branch-delete-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 22px;
  height: 22px;
  padding: 0;
  border: none;
  border-radius: 4px;
  background: transparent;
  color: var(--text-tertiary);
  cursor: pointer;
  opacity: 0;
  transition: opacity 0.12s ease, background-color 0.12s ease, color 0.12s ease;
}

.branch-menu-item:hover .branch-delete-btn,
.branch-delete-btn:focus-visible {
  opacity: 1;
}

.branch-delete-btn:hover {
  background: color-mix(in srgb, #ef4444 12%, transparent);
  color: #ef4444;
}
</style>
