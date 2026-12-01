<!--
# ArchiveManager.vue — 归档管理页

列出已归档（软删除）的会话，支持按关键词实时搜索、按项目筛选、按归档时间/最后活跃排序、
多选与浮动上下文批量「取消归档」「彻底删除」。采用 Codex 实心表面分层设计：浅灰画布承托
圆角实色边框项目分组卡片，分组头全选框与行内复选框严格左对齐，多列网格等宽数字排布。

## Key Exports
- `ArchiveManager`: 归档管理页面主组件（`App.vue` 在 `archive` 视图下挂载）

## Dependencies
- Internal: `../../types`、`../../stores/appView`、`../../stores/session`、
  `../../composables/useToast`、`../../utils/tokenDisplay`、`../common/ConfirmModal`
- External: `vue-i18n`、`@tauri-apps/api/event`

## 后端契约（唯一来源，改签名必须同步这里）
- `list_deleted_sessions()` → `SessionMeta[]`（含 `deletedAt` / `projectName`）
- `restore_sessions(ids)` → `BatchOpResult`
- `purge_sessions(ids)` → `BatchOpResult`
- `BatchOpResult = { succeededIds, failed: [{ id, reason }], restoredProjectIds }`

## Constraints
- 彻底删除不可恢复，**必须**经 `ConfirmModal` 确认，单条与批量共用同一条命令
- 批量操作不允许整批回滚：失败项逐条汇总展示，不静默吞掉
- 全选分两级：工具条「全选」作用于当前筛选结果的全部可见行，分区头全选只作用于本组
   （见 `selectAllVisible` 与 `toggleGroupSelect`）
-->
<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from 'vue';
import { useI18n } from 'vue-i18n';
import type { UnlistenFn } from '@tauri-apps/api/event';
import {
  listDeletedSessions,
  listenTyped,
  purgeSessions,
  restoreSessions,
} from '../../api';
import type { BatchOpResult, SessionMeta } from '../../types';
import { useAppViewStore } from '../../stores/appView';
import { useSessionStore } from '../../stores/session';
import { extractCommandErrorMessage } from '../../utils/commandError';
import { showToast } from '../../composables/useToast';
import { formatTokenCount } from '../../utils/tokenDisplay';
import ConfirmModal from '../common/ConfirmModal.vue';

const { t } = useI18n();
const appView = useAppViewStore();
const sessionStore = useSessionStore();

/** 本页只有两类批量动作，命令名与提示语各自成对 */
type BatchOpKind = 'restore' | 'purge';

/** 排序模式：归档时间倒序 / 最后活跃倒序 */
type SortMode = 'archived' | 'lastActive';

// ───────────────────────────── 状态 ─────────────────────────────

const sessions = ref<SessionMeta[]>([]);
const loading = ref(true);
const error = ref<string | null>(null);
/** 有批量命令在跑：期间禁用所有会改数据的按钮，避免连续点击打出多批请求 */
const busy = ref(false);
/** 已勾选的会话 id（跨筛选保留：切走再切回不会丢选择） */
const selectedIds = ref<Set<string>>(new Set());
/** 待确认彻底删除的 id；非空 = 确认框打开 */
const pendingPurgeIds = ref<string[]>([]);
/** 确认框里的确认按钮 loading，与 `busy` 分开是为了让弹窗按钮自己显示「处理中」 */
const purgeLoading = ref(false);

/** 组件卸载后不再写状态：`listen` / `invoke` 的回调可能在卸载后才回来 */
let disposed = false;
let unlistenUpdated: UnlistenFn | null = null;

// ───────────────────────────── 搜索、筛选与排序 ─────────────────────────────

/**
 * 筛选项哨兵值。
 *
 * 不能用空串或「全部项目」这类可读文本当值：项目名完全可能就叫「全部项目」，
 * 用固定前缀的哨兵可以保证与真实项目名永不冲突。
 */
const FILTER_ALL = '__all__';
const FILTER_STANDALONE = '__standalone__';

const searchQuery = ref('');
const projectFilter = ref<string>(FILTER_ALL);
const sortMode = ref<SortMode>('archived');

const hasActiveFilters = computed(
  () => searchQuery.value.trim().length > 0 || projectFilter.value !== FILTER_ALL,
);

function resetFilters() {
  searchQuery.value = '';
  projectFilter.value = FILTER_ALL;
}

/**
 * 筛选下拉的选项：按 `projectName` 去重。
 *
 * 项目归档后已从项目列表消失，所以这里只能从会话数据本身反推项目名；
 * 没有项目的会话归到「独立会话」这一虚拟分组（`hasStandalone` 决定是否显示）。
 */
const projectOptions = computed(() => {
  const names = new Set<string>();
  let hasStandalone = false;
  for (const session of sessions.value) {
    if (session.projectName) names.add(session.projectName);
    else hasStandalone = true;
  }
  return {
    names: [...names].sort((a, b) => a.localeCompare(b)),
    hasStandalone,
  };
});

/** 顶栏汇总统计：归档总数、涉及项目数与累计 Token 用量 */
const overviewStats = computed(() => {
  const projectSet = new Set<string>();
  let totalTokens = 0;
  for (const session of sessions.value) {
    if (session.projectName) projectSet.add(session.projectName);
    totalTokens += sessionTotalTokens(session);
  }
  return {
    sessionCount: sessions.value.length,
    projectCount: projectSet.size,
    totalTokens,
  };
});

/**
 * 当前可见行：先按项目与关键词筛选，再在内存里排序（本轮不做分页，量级可控）。
 *
 * 默认「归档时间倒序」——刚归档的排最上面，符合「最近操作优先」的直觉。
 * 「最后活跃」用 `updatedAt` 倒序，用来找出归档前仍在被使用、更可能想取回的会话。
 */
const visibleSessions = computed(() => {
  const kw = searchQuery.value.trim().toLowerCase();
  const filtered = sessions.value.filter((session) => {
    if (projectFilter.value === FILTER_STANDALONE && session.projectName) return false;
    if (
      projectFilter.value !== FILTER_ALL &&
      projectFilter.value !== FILTER_STANDALONE &&
      session.projectName !== projectFilter.value
    ) {
      return false;
    }
    if (!kw) return true;
    return (
      session.title.toLowerCase().includes(kw) ||
      (session.projectName?.toLowerCase().includes(kw) ?? false)
    );
  });

  const sorted = [...filtered];
  sorted.sort((a, b) => {
    if (sortMode.value === 'lastActive') return b.updatedAt - a.updatedAt;
    // 归档时间缺失（旧库）时退回最后活跃时间，避免这类行被排到列表末尾看不见
    const aArchivedAt = a.deletedAt ?? a.updatedAt;
    const bArchivedAt = b.deletedAt ?? b.updatedAt;
    return bArchivedAt - aArchivedAt;
  });
  return sorted;
});

// ───────────────────────────── 运行中判定 ─────────────────────────────

/**
 * 该会话是否正在执行。
 *
 * 只采信现有 session store 的内存状态（`isSessionRunning`），不臆造后端字段：
 * 归档页里的会话通常不在内存视图里，此时一律视为「未执行」，不阻塞操作。
 */
function isRunning(session: SessionMeta): boolean {
  return sessionStore.isSessionRunning(session.id);
}

// ───────────────────────────── 分区 ─────────────────────────────

/**
 * 独立会话分区的固定 key。
 *
 * 与筛选哨兵同一套思路：真实项目完全可能就叫「独立会话」，用固定前缀的 key
 * 才能保证虚拟分区与项目分区永不撞车（分区折叠状态按 key 记录，撞了就会一起折叠）。
 */
const STANDALONE_GROUP_KEY = '__standalone__';

/** 分区折叠状态：只存组件内存，不落用户偏好，避免下次进来列表全被折叠 */
const collapsedGroups = ref<Set<string>>(new Set());

const isCollapsed = (key: string): boolean => collapsedGroups.value.has(key);

/** 折叠/展开一个分区。整体替换 Set，保证依赖它的渲染被触发 */
function toggleGroupCollapsed(key: string) {
  const next = new Set(collapsedGroups.value);
  if (next.has(key)) next.delete(key);
  else next.add(key);
  collapsedGroups.value = next;
}

/** 归档时间（旧库可能缺 `deletedAt`，退回最后活跃时间，与列表排序口径一致） */
function archivedStamp(session: SessionMeta): number {
  return session.deletedAt ?? session.updatedAt;
}

/**
 * 一个分区（= 一个项目，或独立会话）。
 *
 * `selectableIds` 只是「本分区内允许勾选的行」，全选/半选都按它算，
 * 因此分区头的复选框永远不会波及别的分区，也不会选中运行中的行。
 */
interface ArchiveGroup {
  key: string;
  name: string;
  isStandalone: boolean;
  sessions: SessionMeta[];
  selectableIds: string[];
  selectedCount: number;
  allSelected: boolean;
  indeterminate: boolean;
}

/**
 * 分区数据：先沿用 `visibleSessions` 的筛选与排序，再按 `projectName` 切段。
 *
 * - 组内顺序：直接继承筛排结果（切段不重排）；
 * - 组间顺序：按组内最近一次归档时间倒序——刚被动过的项目排最上；
 * - 独立会话分区固定最后。
 */
const groupedSessions = computed<ArchiveGroup[]>(() => {
  const buckets = new Map<string, { name: string; sessions: SessionMeta[]; latest: number }>();
  for (const session of visibleSessions.value) {
    const key = session.projectName ? `project:${session.projectName}` : STANDALONE_GROUP_KEY;
    let bucket = buckets.get(key);
    if (!bucket) {
      bucket = {
        name: session.projectName || t('archiveManager.standaloneSession'),
        sessions: [],
        latest: 0,
      };
      buckets.set(key, bucket);
    }
    bucket.sessions.push(session);
    bucket.latest = Math.max(bucket.latest, archivedStamp(session));
  }

  const projectGroups = [...buckets.entries()].filter(([key]) => key !== STANDALONE_GROUP_KEY);
  projectGroups.sort((a, b) => b[1].latest - a[1].latest);

  const ordered = [...projectGroups];
  const standalone = buckets.get(STANDALONE_GROUP_KEY);
  if (standalone) ordered.push([STANDALONE_GROUP_KEY, standalone]);

  return ordered.map(([key, bucket]) => {
    const selectableIds = bucket.sessions
      .filter((session) => !isRunning(session))
      .map((session) => session.id);
    const selectedCount = selectableIds.filter((id) => selectedIds.value.has(id)).length;
    return {
      key,
      name: bucket.name,
      isStandalone: key === STANDALONE_GROUP_KEY,
      sessions: bucket.sessions,
      selectableIds,
      selectedCount,
      allSelected: selectableIds.length > 0 && selectedCount === selectableIds.length,
      indeterminate: selectedCount > 0 && selectedCount < selectableIds.length,
    };
  });
});

/**
 * 工具条「全选」的作用域：当前筛选结果里所有可勾选的行（跨分区）。
 *
 * 刻意不用「全部归档数据」：被筛掉的项目用户看不见，一个能选中看不见数据的批量入口，
 * 配上「彻底删除」就是灾难。运行中的行同样排除。
 */
const visibleSelectableIds = computed(() =>
  visibleSessions.value.filter((session) => !isRunning(session)).map((session) => session.id),
);

/** 当前可见行是否已全部勾选 */
const allVisibleSelected = computed(
  () =>
    visibleSelectableIds.value.length > 0 &&
    visibleSelectableIds.value.every((id) => selectedIds.value.has(id)),
);

/** 切换全选 / 取消全选当前可见行 */
function toggleSelectAllVisible() {
  const next = new Set(selectedIds.value);
  if (allVisibleSelected.value) {
    for (const id of visibleSelectableIds.value) next.delete(id);
  } else {
    for (const id of visibleSelectableIds.value) next.add(id);
  }
  selectedIds.value = next;
}

/** 所有可见分区是否都已折叠（决定工具条按钮文案：全部折叠 / 全部展开） */
const allCollapsed = computed(
  () =>
    groupedSessions.value.length > 0 &&
    groupedSessions.value.every((group) => collapsedGroups.value.has(group.key)),
);

/** 折叠或展开全部分区：纯视图操作，不影响已选集合 */
function toggleAllGroups() {
  collapsedGroups.value = allCollapsed.value
    ? new Set()
    : new Set(groupedSessions.value.map((group) => group.key));
}

// ───────────────────────────── 选择状态 ─────────────────────────────

const selectedCount = computed(() => selectedIds.value.size);
const hasSelection = computed(() => selectedIds.value.size > 0);
const batchActionsDisabled = computed(() => !hasSelection.value || busy.value);
const isSelected = (id: string): boolean => selectedIds.value.has(id);

/** 单行勾选：整体替换 Set，保证依赖 `selectedIds` 的计算属性被触发 */
function toggleOne(id: string, checked: boolean) {
  const next = new Set(selectedIds.value);
  if (checked) next.add(id);
  else next.delete(id);
  selectedIds.value = next;
}

/** 点击整行空白区域快捷切换勾选态（运行中会话忽略） */
function handleRowClick(session: SessionMeta) {
  if (isRunning(session)) return;
  toggleOne(session.id, !isSelected(session.id));
}

/** 分区头全选：作用域严格限制在「该分区内当前可见且可勾选」的行 */
function toggleGroupSelect(group: ArchiveGroup, checked: boolean) {
  const next = new Set(selectedIds.value);
  for (const id of group.selectableIds) {
    if (checked) next.add(id);
    else next.delete(id);
  }
  selectedIds.value = next;
}

function clearSelection() {
  selectedIds.value = new Set();
}

// ───────────────────────────── 展示格式化 ─────────────────────────────

/** 归档时间 / 最后活跃展示格式：`M/D HH:mm`，配合 `tabular-nums` 横向整齐对齐 */
function formatStamp(timestamp?: number | null): string {
  if (typeof timestamp !== 'number' || !Number.isFinite(timestamp) || timestamp <= 0) return '--';
  const date = new Date(timestamp);
  const month = date.getMonth() + 1;
  const day = date.getDate();
  const hours = String(date.getHours()).padStart(2, '0');
  const minutes = String(date.getMinutes()).padStart(2, '0');
  return `${month}/${day} ${hours}:${minutes}`;
}

/** 会话累计 token（输入 + 输出）。0 表示后端从未上报过用量，此时不渲染 */
function sessionTotalTokens(session: SessionMeta): number {
  return (session.totalInputTokens || 0) + (session.totalOutputTokens || 0);
}

/** 构造时间列悬停提示（同时展示归档时间与最后活跃时间） */
function timeColumnTooltip(session: SessionMeta): string {
  return `${t('archiveManager.archivedAt')} ${formatStamp(session.deletedAt)} · ${t('archiveManager.lastActive')} ${formatStamp(session.updatedAt)}`;
}

function formatError(err: unknown): string {
  return extractCommandErrorMessage(err);
}

// ───────────────────────────── 数据加载 ─────────────────────────────

async function loadSessions() {
  try {
    const list = await listDeletedSessions();
    if (disposed) return;
    sessions.value = list;
    const existingIds = new Set(list.map((session) => session.id));
    selectedIds.value = new Set([...selectedIds.value].filter((id) => existingIds.has(id)));
    error.value = null;
  } catch (err) {
    if (disposed) return;
    error.value = formatError(err);
    console.error('加载归档会话失败:', err);
  } finally {
    if (!disposed) loading.value = false;
  }
}

onMounted(async () => {
  // 先挂监听再拉数据：防止挂载瞬间其他窗口的归档/恢复事件漏掉
  unlistenUpdated = await listenTyped('session-updated', () => {
    void loadSessions();
  });
  if (disposed) {
    unlistenUpdated?.();
    unlistenUpdated = null;
    return;
  }
  await loadSessions();
});

onBeforeUnmount(() => {
  disposed = true;
  unlistenUpdated?.();
  unlistenUpdated = null;
});

// ───────────────────────────── 批量操作 ─────────────────────────────

function captureTitles(): Map<string, string> {
  const titles = new Map<string, string>();
  for (const session of sessions.value) titles.set(session.id, session.title);
  return titles;
}

function reportBatchResult(kind: BatchOpKind, result: BatchOpResult, titles: Map<string, string>) {
  const succeeded = result.succeededIds.length;
  if (succeeded > 0) {
    showToast(
      t(kind === 'restore' ? 'archiveManager.restoreResult' : 'archiveManager.purgeResult', {
        count: succeeded,
      }),
    );
  }

  if (kind === 'restore' && result.restoredProjectIds.length > 0) {
    showToast(t('archiveManager.restoredProjectHint'));
  }

  if (result.failed.length > 0) {
    const detail = result.failed
      .map((failure) => `${titles.get(failure.id) ?? failure.id}: ${failure.reason}`)
      .join('；');
    showToast(
      t(kind === 'restore' ? 'archiveManager.restoreFailed' : 'archiveManager.purgeFailed', {
        count: result.failed.length,
        detail,
      }),
      'error',
    );
  }
}

async function runBatch(kind: BatchOpKind, ids: string[]): Promise<boolean> {
  if (ids.length === 0 || busy.value) return false;

  const titles = captureTitles();
  busy.value = true;
  try {
    const result = kind === 'restore'
      ? await restoreSessions(ids)
      : await purgeSessions(ids);
    clearSelection();
    await loadSessions();
    reportBatchResult(kind, result, titles);
    return true;
  } catch (err) {
    console.error(kind === 'restore' ? '批量取消归档失败:' : '批量彻底删除失败:', err);
    showToast(formatError(err), 'error');
    return false;
  } finally {
    busy.value = false;
  }
}

function restoreOne(session: SessionMeta) {
  void runBatch('restore', [session.id]);
}

function restoreSelected() {
  void runBatch('restore', [...selectedIds.value]);
}

function requestPurge(ids: string[]) {
  if (ids.length === 0 || busy.value) return;
  pendingPurgeIds.value = [...ids];
}

function requestPurgeSelected() {
  requestPurge([...selectedIds.value]);
}

function cancelPurge() {
  if (purgeLoading.value) return;
  pendingPurgeIds.value = [];
}

const purgeOpen = computed(() => pendingPurgeIds.value.length > 0);
const purgeCount = computed(() => pendingPurgeIds.value.length);

async function confirmPurge() {
  const ids = pendingPurgeIds.value;
  if (ids.length === 0 || purgeLoading.value) return;
  purgeLoading.value = true;
  try {
    const ok = await runBatch('purge', ids);
    if (ok) pendingPurgeIds.value = [];
  } finally {
    purgeLoading.value = false;
  }
}
</script>

<template>
  <div class="archive-manager">
    <!-- 顶栏：左返回 + 标题说明 / 右归档概览统计胶囊 -->
    <header class="archive-header">
      <div class="header-left">
        <button type="button" class="back-btn" @click="appView.showChat()">
          <svg
            viewBox="0 0 24 24"
            width="14"
            height="14"
            stroke="currentColor"
            stroke-width="2"
            fill="none"
            stroke-linecap="round"
            stroke-linejoin="round"
            aria-hidden="true"
          >
            <polyline points="15 18 9 12 15 6"></polyline>
          </svg>
          {{ t('archiveManager.backToChat') }}
        </button>
      </div>

      <div class="header-titles">
        <h2 class="archive-title">{{ t('archiveManager.title') }}</h2>
        <p class="archive-subtitle">{{ t('archiveManager.subtitle') }}</p>
      </div>

      <div v-if="!loading && !error" class="header-stats">
        <span class="stat-pill">
          {{ t('archiveManager.groupSessionCount', { count: overviewStats.sessionCount }) }}
        </span>
        <span v-if="overviewStats.projectCount > 0" class="stat-pill">
          {{ t('archiveManager.projectCount', { count: overviewStats.projectCount }) }}
        </span>
        <span v-if="overviewStats.totalTokens > 0" class="stat-pill mono">
          {{ formatTokenCount(overviewStats.totalTokens) }} tokens
        </span>
      </div>
    </header>

    <!-- 唯一滚动画布（浅灰底色承托居中收敛的内容区） -->
    <div class="archive-canvas">
      <div class="archive-shell">
        <!-- 工具控制栏：搜索 + 项目筛选 + 排序分段器 + 轻量视图操作（无选中态噪音） -->
        <div class="archive-toolbar">
          <div class="search-box">
            <svg
              class="search-icon"
              viewBox="0 0 24 24"
              width="14"
              height="14"
              stroke="currentColor"
              stroke-width="2"
              fill="none"
              stroke-linecap="round"
              stroke-linejoin="round"
              aria-hidden="true"
            >
              <circle cx="11" cy="11" r="8"></circle>
              <line x1="21" y1="21" x2="16.65" y2="16.65"></line>
            </svg>
            <input
              v-model="searchQuery"
              type="text"
              class="search-input"
              :placeholder="t('archiveManager.searchPlaceholder')"
              :aria-label="t('archiveManager.searchPlaceholder')"
            />
            <button
              v-if="searchQuery"
              type="button"
              class="search-clear-btn"
              :aria-label="t('archiveManager.clearSearch')"
              @click="searchQuery = ''"
            >
              <svg viewBox="0 0 24 24" width="12" height="12" stroke="currentColor" stroke-width="2.2" fill="none" aria-hidden="true">
                <line x1="18" y1="6" x2="6" y2="18"></line>
                <line x1="6" y1="6" x2="18" y2="18"></line>
              </svg>
            </button>
          </div>

          <div class="select-wrap">
            <select
              v-model="projectFilter"
              class="toolbar-select"
              :aria-label="t('archiveManager.filterByProject')"
              :title="t('archiveManager.filterByProject')"
            >
              <option :value="FILTER_ALL">{{ t('archiveManager.allProjects') }}</option>
              <option v-if="projectOptions.hasStandalone" :value="FILTER_STANDALONE">
                {{ t('archiveManager.standaloneSession') }}
              </option>
              <option v-for="name in projectOptions.names" :key="name" :value="name">{{ name }}</option>
            </select>
            <svg
              class="select-caret"
              viewBox="0 0 24 24"
              width="11"
              height="11"
              stroke="currentColor"
              stroke-width="2"
              fill="none"
              aria-hidden="true"
            >
              <polyline points="6 9 12 15 18 9"></polyline>
            </svg>
          </div>

          <!-- 排序分段胶囊：比下拉菜单少一次点击且当前状态一目了然 -->
          <div class="sort-segment" role="group" :aria-label="t('archiveManager.sortBy')">
            <button
              type="button"
              class="sort-pill"
              :class="{ active: sortMode === 'archived' }"
              @click="sortMode = 'archived'"
            >
              {{ t('archiveManager.archivedAt') }}
            </button>
            <button
              type="button"
              class="sort-pill"
              :class="{ active: sortMode === 'lastActive' }"
              @click="sortMode = 'lastActive'"
            >
              {{ t('archiveManager.lastActive') }}
            </button>
          </div>

          <div class="toolbar-right">
            <button
              type="button"
              class="toolbar-ghost-btn"
              :disabled="visibleSelectableIds.length === 0"
              @click="toggleSelectAllVisible"
            >
              {{ allVisibleSelected ? t('archiveManager.clearSelection') : t('archiveManager.selectAll') }}
            </button>
            <button
              type="button"
              class="toolbar-ghost-btn"
              :disabled="groupedSessions.length === 0"
              @click="toggleAllGroups"
            >
              {{ allCollapsed ? t('archiveManager.expandAllGroups') : t('archiveManager.collapseAllGroups') }}
            </button>
          </div>
        </div>

        <!-- 状态视图：加载 / 错误 / 空列表 / 筛选无结果 -->
        <div v-if="loading" class="state-card">
          <div class="loading-spinner"></div>
          <span>{{ t('archiveManager.loading') }}</span>
        </div>

        <div v-else-if="error" class="state-card">
          <svg viewBox="0 0 24 24" width="36" height="36" stroke="currentColor" stroke-width="1.5" fill="none" opacity="0.4" aria-hidden="true">
            <circle cx="12" cy="12" r="9"></circle>
            <path d="M12 8v5"></path>
            <path d="M12 16.5v.01"></path>
          </svg>
          <p>{{ t('archiveManager.loadError', { error }) }}</p>
        </div>

        <div v-else-if="sessions.length === 0" class="state-card">
          <svg viewBox="0 0 24 24" width="36" height="36" stroke="currentColor" stroke-width="1.5" fill="none" opacity="0.35" aria-hidden="true">
            <rect x="3" y="4" width="18" height="4" rx="1"></rect>
            <path d="M5 8v10a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8"></path>
            <line x1="10" y1="12" x2="14" y2="12"></line>
          </svg>
          <p>{{ t('archiveManager.empty') }}</p>
        </div>

        <div v-else-if="groupedSessions.length === 0" class="state-card">
          <svg viewBox="0 0 24 24" width="34" height="34" stroke="currentColor" stroke-width="1.5" fill="none" opacity="0.35" aria-hidden="true">
            <circle cx="11" cy="11" r="8"></circle>
            <line x1="21" y1="21" x2="16.65" y2="16.65"></line>
          </svg>
          <p>{{ t('archiveManager.noMatchingResults') }}</p>
          <button v-if="hasActiveFilters" type="button" class="reset-filter-btn" @click="resetFilters">
            {{ t('archiveManager.resetFilters') }}
          </button>
        </div>

        <!-- 项目分组实心卡片列表 -->
        <div v-else class="group-stack">
          <section v-for="group in groupedSessions" :key="group.key" class="archive-group">
            <!-- 分区头：复选框在最左与数据行垂直对齐，右侧展示列头标签 -->
            <div class="group-head">
              <input
                type="checkbox"
                class="row-checkbox"
                :checked="group.allSelected"
                :indeterminate="group.indeterminate"
                :disabled="group.selectableIds.length === 0"
                :aria-label="t('archiveManager.groupSelectAll')"
                :title="t('archiveManager.groupSelectAll')"
                @change="toggleGroupSelect(group, ($event.target as HTMLInputElement).checked)"
              />

              <button
                type="button"
                class="group-toggle"
                :aria-expanded="!isCollapsed(group.key)"
                @click="toggleGroupCollapsed(group.key)"
              >
                <svg
                  class="group-chevron"
                  :class="{ collapsed: isCollapsed(group.key) }"
                  viewBox="0 0 24 24"
                  width="12"
                  height="12"
                  stroke="currentColor"
                  stroke-width="2.2"
                  fill="none"
                  stroke-linecap="round"
                  stroke-linejoin="round"
                  aria-hidden="true"
                >
                  <polyline points="6 9 12 15 18 9"></polyline>
                </svg>

                <!-- 文件夹图标 / 独立对话图标 -->
                <svg
                  v-if="!group.isStandalone"
                  class="group-kind-icon"
                  viewBox="0 0 24 24"
                  width="14"
                  height="14"
                  stroke="currentColor"
                  stroke-width="1.8"
                  fill="none"
                  stroke-linecap="round"
                  stroke-linejoin="round"
                  aria-hidden="true"
                >
                  <path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z"></path>
                </svg>
                <svg
                  v-else
                  class="group-kind-icon"
                  viewBox="0 0 24 24"
                  width="14"
                  height="14"
                  stroke="currentColor"
                  stroke-width="1.8"
                  fill="none"
                  stroke-linecap="round"
                  stroke-linejoin="round"
                  aria-hidden="true"
                >
                  <path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z"></path>
                </svg>

                <span class="group-name">{{ group.name }}</span>
                <span class="group-count-badge">{{ group.sessions.length }}</span>
                <span v-if="group.selectedCount > 0" class="group-selected-pill">
                  {{ t('archiveManager.groupSelectedShort', { count: group.selectedCount }) }}
                </span>
              </button>

              <span class="col-label col-scale">{{ t('archiveManager.colScale') }}</span>
              <span class="col-label col-time">{{ t('archiveManager.archivedAt') }}</span>
              <span class="col-label col-actions">{{ t('archiveManager.colActions') }}</span>
            </div>

            <ul v-if="!isCollapsed(group.key)" class="session-rows">
              <li
                v-for="session in group.sessions"
                :key="session.id"
                class="session-row"
                :class="{ selected: isSelected(session.id), running: isRunning(session) }"
                @click="handleRowClick(session)"
              >
                <input
                  type="checkbox"
                  class="row-checkbox"
                  :checked="isSelected(session.id)"
                  :disabled="isRunning(session)"
                  :title="isRunning(session) ? t('archiveManager.runningCannotRestore') : ''"
                  :aria-label="session.title"
                  @click.stop
                  @change="toggleOne(session.id, ($event.target as HTMLInputElement).checked)"
                />

                <!-- 列 2：标题 + 最后活跃次级行 -->
                <div class="row-main">
                  <div class="row-title-line">
                    <span class="row-title" :title="session.title">{{ session.title }}</span>
                    <span v-if="isRunning(session)" class="running-badge">
                      {{ t('archiveManager.runningBadge') }}
                    </span>
                  </div>
                  <div class="row-sub">
                    {{ t('archiveManager.lastActive') }} {{ formatStamp(session.updatedAt) }}
                  </div>
                </div>

                <!-- 列 3：消息数与 Token 规模列（等宽数字对齐） -->
                <div class="row-scale">
                  <span class="scale-msg">
                    {{ t('archiveManager.messageCount', { count: session.messageCount }) }}
                  </span>
                  <span v-if="sessionTotalTokens(session) > 0" class="scale-token-pill">
                    {{ formatTokenCount(sessionTotalTokens(session)) }}
                  </span>
                </div>

                <!-- 列 4：归档时间列 -->
                <div class="row-time" :title="timeColumnTooltip(session)">
                  {{ formatStamp(session.deletedAt ?? session.updatedAt) }}
                </div>

                <!-- 列 5：行内动作（描边恢复按钮 + 低对比度垃圾桶图标按钮） -->
                <div class="row-actions" @click.stop>
                  <button
                    type="button"
                    class="row-btn restore"
                    :disabled="busy || isRunning(session)"
                    :title="isRunning(session) ? t('archiveManager.runningCannotRestore') : t('archiveManager.restore')"
                    @click="restoreOne(session)"
                  >
                    <svg
                      viewBox="0 0 24 24"
                      width="12"
                      height="12"
                      stroke="currentColor"
                      stroke-width="2"
                      fill="none"
                      stroke-linecap="round"
                      stroke-linejoin="round"
                      aria-hidden="true"
                    >
                      <polyline points="1 4 1 10 7 10"></polyline>
                      <path d="M3.51 15a9 9 0 1 0 2.13-9.36L1 10"></path>
                    </svg>
                    <span>{{ t('archiveManager.restore') }}</span>
                  </button>
                  <button
                    type="button"
                    class="row-btn purge-icon"
                    :disabled="busy || isRunning(session)"
                    :aria-label="t('archiveManager.purge')"
                    :title="isRunning(session) ? t('archiveManager.runningCannotRestore') : t('archiveManager.purge')"
                    @click="requestPurge([session.id])"
                  >
                    <svg
                      viewBox="0 0 24 24"
                      width="13"
                      height="13"
                      stroke="currentColor"
                      stroke-width="1.9"
                      fill="none"
                      stroke-linecap="round"
                      stroke-linejoin="round"
                      aria-hidden="true"
                    >
                      <polyline points="3 6 5 6 21 6"></polyline>
                      <path d="M19 6l-1 14a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2L5 6"></path>
                      <path d="M10 11v6"></path>
                      <path d="M14 11v6"></path>
                      <path d="M9 6V4a1 1 0 0 1 1-1h4a1 1 0 0 1 1 1v2"></path>
                    </svg>
                  </button>
                </div>
              </li>
            </ul>
          </section>
        </div>
      </div>
    </div>

    <!-- 底部上下文浮动批量操作条：仅当勾选 >= 1 条会话时滑入，未勾选时界面保持零噪音 -->
    <Transition name="batch-dock">
      <div v-if="hasSelection" class="floating-batch-bar" role="region" :aria-label="t('archiveManager.selectedCount', { count: selectedCount })">
        <span class="dock-count">{{ t('archiveManager.selectedCount', { count: selectedCount }) }}</span>
        <button type="button" class="dock-clear-btn" :disabled="busy" @click="clearSelection">
          {{ t('archiveManager.clearSelection') }}
        </button>
        <span class="dock-divider" aria-hidden="true"></span>
        <button
          type="button"
          class="dock-btn primary"
          :disabled="batchActionsDisabled"
          @click="restoreSelected"
        >
          <svg
            viewBox="0 0 24 24"
            width="13"
            height="13"
            stroke="currentColor"
            stroke-width="2"
            fill="none"
            stroke-linecap="round"
            stroke-linejoin="round"
            aria-hidden="true"
          >
            <polyline points="1 4 1 10 7 10"></polyline>
            <path d="M3.51 15a9 9 0 1 0 2.13-9.36L1 10"></path>
          </svg>
          {{ t('archiveManager.batchRestore') }}
        </button>
        <button
          type="button"
          class="dock-btn danger"
          :disabled="batchActionsDisabled"
          @click="requestPurgeSelected"
        >
          <svg
            viewBox="0 0 24 24"
            width="13"
            height="13"
            stroke="currentColor"
            stroke-width="2"
            fill="none"
            stroke-linecap="round"
            stroke-linejoin="round"
            aria-hidden="true"
          >
            <polyline points="3 6 5 6 21 6"></polyline>
            <path d="M19 6l-1 14a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2L5 6"></path>
            <path d="M10 11v6"></path>
            <path d="M14 11v6"></path>
          </svg>
          {{ t('archiveManager.batchPurge') }}
        </button>
      </div>
    </Transition>

    <!-- 彻底删除的唯一入口：单条与批量共用，不可绕过 -->
    <ConfirmModal
      :open="purgeOpen"
      :title="t('archiveManager.batchPurge')"
      :message="t('archiveManager.purgeConfirm', { count: purgeCount })"
      :confirm-text="t('archiveManager.purge')"
      confirm-kind="danger"
      :loading="purgeLoading"
      @confirm="confirmPurge"
      @cancel="cancelPurge"
    />
  </div>
</template>

<style scoped>
.archive-manager {
  position: relative;
  display: flex;
  flex-direction: column;
  height: 100%;
  background: var(--bg-sidebar);
  overflow: hidden;
}

/* ── 顶栏：52px 实心面板 + 底部 1px 实色分界线 ── */
.archive-header {
  display: flex;
  align-items: center;
  gap: 16px;
  min-height: 52px;
  padding: 8px 20px;
  background: var(--bg-panel);
  border-bottom: 1px solid var(--border-color);
  flex-shrink: 0;
}

.header-left {
  display: flex;
  align-items: center;
  flex-shrink: 0;
}

.back-btn {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  height: 28px;
  padding: 0 10px;
  background: var(--bg-panel);
  border: 1px solid var(--border-color);
  border-radius: var(--radius-md);
  color: var(--text-soft);
  font-size: 0.76rem;
  font-weight: 500;
  cursor: pointer;
  white-space: nowrap;
  transition: background var(--transition-fast), color var(--transition-fast),
    border-color var(--transition-fast);
}

.back-btn:hover {
  background: var(--surface-1);
  color: var(--text-main);
  border-color: var(--border-strong);
}

.header-titles {
  display: flex;
  flex-direction: column;
  gap: 2px;
  flex: 1;
  min-width: 0;
}

.archive-title {
  margin: 0;
  font-size: 0.9rem;
  font-weight: 600;
  color: var(--text-main);
  line-height: 1.25;
}

.archive-subtitle {
  margin: 0;
  font-size: 0.72rem;
  color: var(--text-muted);
  line-height: 1.3;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.header-stats {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  flex-shrink: 0;
}

.stat-pill {
  display: inline-flex;
  align-items: center;
  height: 24px;
  padding: 0 9px;
  border-radius: 999px;
  background: var(--surface-1);
  border: 1px solid var(--glass-border-subtle);
  color: var(--text-muted);
  font-size: 0.71rem;
  font-weight: 500;
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}

.stat-pill.mono {
  font-family: var(--font-mono);
  font-size: 0.69rem;
}

/* ── 浅灰滚动画布 + 居中收敛容器 ── */
.archive-canvas {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
}

.archive-shell {
  width: 100%;
  max-width: 980px;
  margin: 0 auto;
  padding: 18px 24px 88px;
  display: flex;
  flex-direction: column;
  gap: 14px;
}

/* ── 工具控制栏 ── */
.archive-toolbar {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px;
}

.search-box {
  position: relative;
  display: flex;
  align-items: center;
  flex: 1;
  min-width: 200px;
  max-width: 320px;
}

.search-icon {
  position: absolute;
  left: 10px;
  color: var(--text-faint);
  pointer-events: none;
}

.search-input {
  width: 100%;
  height: 30px;
  padding: 0 28px 0 30px;
  background: var(--bg-panel);
  border: 1px solid var(--border-color);
  border-radius: var(--radius-md);
  color: var(--text-main);
  font-size: 0.78rem;
  font-family: inherit;
  outline: none;
  transition: border-color var(--transition-fast);
}

.search-input::placeholder {
  color: var(--text-faint);
}

.search-input:hover {
  border-color: var(--border-strong);
}

.search-input:focus {
  border-color: var(--accent-blue);
}

.search-clear-btn {
  position: absolute;
  right: 6px;
  width: 20px;
  height: 20px;
  padding: 0;
  border: none;
  border-radius: 4px;
  background: transparent;
  color: var(--text-faint);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
}

.search-clear-btn:hover {
  color: var(--text-main);
  background: var(--surface-1);
}

.select-wrap {
  position: relative;
  display: inline-flex;
  align-items: center;
}

.toolbar-select {
  appearance: none;
  -webkit-appearance: none;
  height: 30px;
  max-width: 190px;
  padding: 0 26px 0 10px;
  background: var(--bg-panel);
  color: var(--text-soft);
  border: 1px solid var(--border-color);
  border-radius: var(--radius-md);
  font-size: 0.76rem;
  font-family: inherit;
  cursor: pointer;
  outline: none;
  transition: border-color var(--transition-fast);
}

.toolbar-select:hover {
  border-color: var(--border-strong);
}

.toolbar-select:focus {
  border-color: var(--accent-blue);
}

.select-caret {
  position: absolute;
  right: 8px;
  top: 50%;
  transform: translateY(-50%);
  color: var(--text-faint);
  pointer-events: none;
}

/* 排序分段器 */
.sort-segment {
  display: inline-flex;
  align-items: center;
  height: 30px;
  padding: 2px;
  border-radius: var(--radius-md);
  background: var(--surface-1);
  border: 1px solid var(--glass-border-subtle);
}

.sort-pill {
  height: 24px;
  padding: 0 10px;
  border: none;
  border-radius: 6px;
  background: transparent;
  color: var(--text-muted);
  font-size: 0.74rem;
  font-weight: 500;
  cursor: pointer;
  white-space: nowrap;
  transition: background var(--transition-fast), color var(--transition-fast);
}

.sort-pill:hover:not(.active) {
  color: var(--text-main);
}

.sort-pill.active {
  background: var(--bg-panel);
  color: var(--text-main);
  font-weight: 600;
  box-shadow: var(--shadow-sm);
}

.toolbar-right {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  margin-left: auto;
}

.toolbar-ghost-btn {
  height: 28px;
  padding: 0 9px;
  border-radius: 6px;
  border: 1px solid transparent;
  background: transparent;
  color: var(--text-muted);
  font-size: 0.75rem;
  font-weight: 500;
  cursor: pointer;
  white-space: nowrap;
  transition: background var(--transition-fast), color var(--transition-fast),
    border-color var(--transition-fast);
}

.toolbar-ghost-btn:hover:not(:disabled) {
  background: var(--bg-panel);
  border-color: var(--border-color);
  color: var(--text-main);
}

.toolbar-ghost-btn:disabled {
  opacity: 0.4;
  cursor: not-allowed;
}

/* ── 状态卡片 ── */
.state-card {
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 12px;
  padding: 56px 24px;
  background: var(--bg-panel);
  border: 1px solid var(--border-color);
  border-radius: 10px;
  color: var(--text-muted);
  font-size: 0.82rem;
  text-align: center;
}

.state-card p {
  margin: 0;
  max-width: 480px;
  line-height: 1.6;
  color: var(--text-muted);
}

.reset-filter-btn {
  height: 28px;
  padding: 0 12px;
  border-radius: var(--radius-md);
  border: 1px solid var(--border-color);
  background: var(--bg-panel);
  color: var(--text-main);
  font-size: 0.76rem;
  font-weight: 500;
  cursor: pointer;
}

.reset-filter-btn:hover {
  background: var(--surface-1);
  border-color: var(--border-strong);
}

.loading-spinner {
  width: 22px;
  height: 22px;
  border: 2px solid var(--border-color);
  border-top-color: var(--text-main);
  border-radius: 50%;
  animation: spin 0.9s linear infinite;
}

@keyframes spin {
  to {
    transform: rotate(360deg);
  }
}

/* ── 项目分组实心卡片 ── */
.group-stack {
  display: flex;
  flex-direction: column;
  gap: 14px;
}

.archive-group {
  background: var(--bg-panel);
  border: 1px solid var(--border-color);
  border-radius: 10px;
  overflow: hidden;
}

/* 分区头与下方数据行共用完全一致的 5 列网格，保证复选框与数据列垂直对齐 */
.group-head,
.session-row {
  display: grid;
  grid-template-columns: 20px minmax(0, 1fr) 152px 104px 128px;
  gap: 12px;
  align-items: center;
  padding-left: 16px;
  padding-right: 16px;
}

.group-head {
  height: 38px;
  background: color-mix(in srgb, var(--surface-1) 50%, var(--bg-panel));
  border-bottom: 1px solid var(--glass-border-subtle);
}

.group-toggle {
  display: inline-flex;
  align-items: center;
  gap: 7px;
  min-width: 0;
  padding: 0;
  background: transparent;
  border: none;
  color: var(--text-main);
  font-size: 0.8rem;
  font-weight: 600;
  cursor: pointer;
  text-align: left;
}

.group-toggle:hover .group-name {
  color: var(--text-main);
}

.group-chevron {
  flex-shrink: 0;
  color: var(--text-muted);
  transition: transform var(--transition-fast);
}

.group-chevron.collapsed {
  transform: rotate(-90deg);
}

.group-kind-icon {
  flex-shrink: 0;
  color: var(--text-muted);
}

.group-name {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.group-count-badge {
  flex-shrink: 0;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  min-width: 20px;
  height: 18px;
  padding: 0 6px;
  border-radius: 999px;
  background: var(--surface-1);
  border: 1px solid var(--glass-border-subtle);
  color: var(--text-muted);
  font-family: var(--font-mono);
  font-size: 0.68rem;
  font-weight: 600;
  font-variant-numeric: tabular-nums;
}

.group-selected-pill {
  flex-shrink: 0;
  padding: 1px 6px;
  border-radius: 999px;
  background: color-mix(in srgb, var(--accent-blue) 12%, transparent);
  color: var(--accent-blue);
  font-size: 0.68rem;
  font-weight: 600;
}

.col-label {
  font-size: 0.69rem;
  font-weight: 500;
  color: var(--text-faint);
  text-align: right;
  white-space: nowrap;
  user-select: none;
}

/* ── 会话行 ── */
.session-rows {
  list-style: none;
  margin: 0;
  padding: 0;
}

.session-row {
  min-height: 54px;
  padding-top: 8px;
  padding-bottom: 8px;
  border-bottom: 1px solid var(--glass-border-subtle);
  cursor: pointer;
  transition: background var(--transition-fast), box-shadow var(--transition-fast);
}

.session-row:last-child {
  border-bottom: none;
}

.session-row:hover {
  background: color-mix(in srgb, var(--surface-1) 55%, var(--bg-panel));
}

.session-row.selected {
  background: var(--surface-1);
  box-shadow: inset 2px 0 0 var(--text-main);
}

.session-row.running {
  opacity: 0.55;
  cursor: not-allowed;
}

.row-checkbox {
  width: 15px;
  height: 15px;
  margin: 0;
  accent-color: var(--btn-primary-bg);
  cursor: pointer;
}

.row-checkbox:disabled {
  cursor: not-allowed;
}

.row-main {
  display: flex;
  flex-direction: column;
  gap: 3px;
  min-width: 0;
}

.row-title-line {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
}

.row-title {
  color: var(--text-main);
  font-size: 0.84rem;
  font-weight: 500;
  line-height: 1.3;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.running-badge {
  flex-shrink: 0;
  padding: 1px 6px;
  border-radius: 4px;
  background: var(--surface-warning);
  color: var(--text-warning);
  font-size: 0.66rem;
  font-weight: 600;
}

.row-sub {
  color: var(--text-faint);
  font-size: 0.71rem;
  line-height: 1.25;
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.row-scale {
  display: inline-flex;
  align-items: center;
  justify-content: flex-end;
  gap: 6px;
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}

.scale-msg {
  font-size: 0.74rem;
  color: var(--text-muted);
}

.scale-token-pill {
  padding: 1px 6px;
  border-radius: 5px;
  background: var(--surface-1);
  border: 1px solid var(--glass-border-subtle);
  color: var(--text-soft);
  font-family: var(--font-mono);
  font-size: 0.69rem;
  font-weight: 500;
}

.row-time {
  text-align: right;
  font-family: var(--font-mono);
  font-size: 0.73rem;
  color: var(--text-muted);
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}

.row-actions {
  display: inline-flex;
  align-items: center;
  justify-content: flex-end;
  gap: 6px;
}

.row-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 4px;
  height: 26px;
  border-radius: 6px;
  font-size: 0.73rem;
  font-weight: 500;
  cursor: pointer;
  white-space: nowrap;
  transition: background var(--transition-fast), color var(--transition-fast),
    border-color var(--transition-fast);
}

.row-btn.restore {
  padding: 0 9px;
  background: var(--bg-panel);
  border: 1px solid var(--border-color);
  color: var(--text-soft);
}

.row-btn.restore:hover:not(:disabled) {
  background: var(--surface-1);
  border-color: var(--border-strong);
  color: var(--text-main);
}

.row-btn.purge-icon {
  width: 26px;
  padding: 0;
  background: transparent;
  border: 1px solid transparent;
  color: var(--text-faint);
}

.row-btn.purge-icon:hover:not(:disabled) {
  background: color-mix(in srgb, var(--accent-red) 10%, transparent);
  border-color: var(--border-danger);
  color: var(--accent-red);
}

.row-btn:disabled {
  opacity: 0.4;
  cursor: not-allowed;
}

/* ── 底部上下文浮动批量操作条 ── */
.floating-batch-bar {
  position: absolute;
  left: 50%;
  bottom: 20px;
  transform: translateX(-50%);
  z-index: 20;
  display: inline-flex;
  align-items: center;
  gap: 10px;
  padding: 8px 14px;
  border-radius: 12px;
  background: var(--surface-overlay);
  border: 1px solid var(--border-strong);
  box-shadow: var(--shadow-lg);
  white-space: nowrap;
}

.dock-count {
  font-size: 0.78rem;
  font-weight: 600;
  color: var(--text-main);
  font-variant-numeric: tabular-nums;
}

.dock-clear-btn {
  padding: 2px 6px;
  border: none;
  border-radius: 5px;
  background: transparent;
  color: var(--text-muted);
  font-size: 0.74rem;
  cursor: pointer;
}

.dock-clear-btn:hover:not(:disabled) {
  color: var(--text-main);
  background: var(--surface-1);
}

.dock-divider {
  width: 1px;
  height: 16px;
  background: var(--border-color);
}

.dock-btn {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  height: 28px;
  padding: 0 11px;
  border-radius: 7px;
  font-size: 0.76rem;
  font-weight: 500;
  cursor: pointer;
  transition: background var(--transition-fast), border-color var(--transition-fast),
    color var(--transition-fast);
}

.dock-btn.primary {
  background: var(--btn-primary-bg);
  border: 1px solid transparent;
  color: var(--btn-primary-fg);
}

.dock-btn.primary:hover:not(:disabled) {
  background: var(--btn-primary-bg-hover);
}

.dock-btn.danger {
  background: transparent;
  border: 1px solid var(--border-danger);
  color: var(--accent-red);
}

.dock-btn.danger:hover:not(:disabled) {
  background: var(--surface-danger);
  border-color: var(--surface-danger);
  color: var(--text-on-danger);
}

.dock-btn:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}

.batch-dock-enter-active,
.batch-dock-leave-active {
  transition: opacity 0.18s ease, transform 0.18s ease;
}

.batch-dock-enter-from,
.batch-dock-leave-to {
  opacity: 0;
  transform: translate(-50%, 10px);
}

@media (max-width: 820px) {
  .archive-shell {
    padding: 14px 12px 84px;
  }

  .archive-subtitle,
  .header-stats,
  .col-scale,
  .col-time,
  .col-actions,
  .row-scale,
  .row-time {
    display: none;
  }

  .group-head,
  .session-row {
    grid-template-columns: 20px minmax(0, 1fr) auto;
  }
}
</style>
