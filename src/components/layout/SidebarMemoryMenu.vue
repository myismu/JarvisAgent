<!--
# SidebarMemoryMenu.vue — 侧边栏底部内存占用微标与明细浮层

挂载于 `Sidebar.vue` 的 `.sidebar-footer`（「设置」按钮右侧），以紧凑胶囊展示应用及托管子进程
的实时内存占用（支持 MB / 宿主机总内存占比切换）；点击后经 Teleport 向上弹出分类明细浮层，
并提供「停空闲 LSP」「停空闲 MCP」「清缓存」三项安全联动释放操作。

## Key Exports
- `SidebarMemoryMenu`: 侧边栏内存微标与明细浮层组件

## Dependencies
- Internal: `@/composables/useAppMemory`, `@/composables/usePreferences`, `@/composables/useToast`, `@/utils/commandError`

## Constraints
- 浮层经 `<Teleport to="body">` 渲染，避免被侧栏 `overflow: hidden` 裁切；
- 侧栏折叠或外观设置关闭时立即暂停采样，零后台 IPC 消耗。
-->
<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import type {
  MemoryCategoryBreakdown,
  MemoryCategoryKind,
  MemoryReclaimTarget,
} from "../../types";
import {
  formatMemoryBytes,
  formatMemoryPercent,
  useAppMemory,
} from "../../composables/useAppMemory";
import { usePreferences } from "../../composables/usePreferences";
import { showToast } from "../../composables/useToast";
import { extractCommandErrorMessage } from "../../utils/commandError";

const props = defineProps<{
  /** 侧边栏是否处于折叠状态（折叠时自动暂停采样并关闭浮层） */
  sidebarCollapsed: boolean;
}>();

const { t } = useI18n();
const prefs = usePreferences();

const POPOVER_WIDTH = 324;
const VIEWPORT_MARGIN = 8;

const open = ref(false);
const triggerRef = ref<HTMLButtonElement | null>(null);
const popoverRef = ref<HTMLElement | null>(null);
const popoverCoords = ref<{ left: number; bottom: number }>({ left: 10, bottom: 52 });

const enabled = computed(() => prefs.showMemoryIndicator);
const active = computed(() => !props.sidebarCollapsed);

const { snapshot, refreshing, reclaimingTarget, memoryLevel, refreshNow, reclaim } =
  useAppMemory({
    enabled,
    active,
    expanded: open,
  });

/** 分类对应的堆叠条与圆点颜色（高对比、兼顾浅色与深色模式） */
const CATEGORY_COLORS: Record<MemoryCategoryKind, string> = {
  webview: "#2563eb",
  lsp: "#d97706",
  mcp: "#7c3aed",
  rust_main: "#16a34a",
  background: "#64748b",
};

/** 微标胶囊主读数：默认按 MB/GB 显示，也可在外观设置中切为宿主机总内存占比 */
const pillLabel = computed(() => {
  const snap = snapshot.value;
  if (!snap) return "--";
  if (prefs.memoryIndicatorUnit === "percent") {
    return formatMemoryPercent(snap.appPercent);
  }
  return formatMemoryBytes(snap.appBytes);
});

/** 鼠标悬停微标时的完整数值提示 */
const pillTooltip = computed(() => {
  const snap = snapshot.value;
  if (!snap) return t("memory.loading");
  return t("memory.pillTooltip", {
    app: formatMemoryBytes(snap.appBytes),
    total: formatMemoryBytes(snap.hostTotalBytes),
    percent: snap.appPercent.toFixed(1),
  });
});

/** 宿主机整体内存摘要 */
const hostSummaryText = computed(() => {
  const snap = snapshot.value;
  if (!snap) return "";
  return t("memory.hostSummary", {
    used: formatMemoryBytes(snap.hostUsedBytes),
    total: formatMemoryBytes(snap.hostTotalBytes),
  });
});

/** 底层统计口径说明 */
const metricKindLabel = computed(() => {
  const kind = snapshot.value?.metricKind;
  if (kind === "private_working_set") return t("memory.metricPrivateWorkingSet");
  if (kind === "pss") return t("memory.metricPss");
  return t("memory.metricRss");
});

/** 内存压力状态徽标文案 */
const levelLabel = computed(() => {
  if (memoryLevel.value === "high") return t("memory.levelHigh");
  if (memoryLevel.value === "warn") return t("memory.levelWarn");
  return t("memory.levelNormal");
});

/** 分类副标题（优先展示活跃服务名标签，其次展示进程数） */
function categorySubtitle(item: MemoryCategoryBreakdown): string {
  if (item.detailTags.length > 0) {
    return item.detailTags.slice(0, 2).join(" / ");
  }
  if (item.processCount > 0) {
    return t("memory.processCount", { count: item.processCount });
  }
  return t("memory.notRunning");
}

function categoryName(kind: MemoryCategoryKind): string {
  return t(`memory.categories.${kind}`);
}

function categoryColor(kind: MemoryCategoryKind): string {
  return CATEGORY_COLORS[kind] ?? "#64748b";
}

function updatePopoverPosition() {
  const el = triggerRef.value;
  if (!el || typeof window === "undefined") return;
  const rect = el.getBoundingClientRect();
  const maxLeft = Math.max(VIEWPORT_MARGIN, window.innerWidth - POPOVER_WIDTH - VIEWPORT_MARGIN);
  // 贴近侧栏左缘向上展开，既不超出左边界也避免窄窗口裁切右边界
  const left = Math.max(VIEWPORT_MARGIN, Math.min(10, maxLeft));
  const bottom = Math.max(VIEWPORT_MARGIN, window.innerHeight - rect.top + 8);
  popoverCoords.value = { left, bottom };
}

function togglePopover() {
  if (open.value) {
    open.value = false;
    return;
  }
  updatePopoverPosition();
  open.value = true;
  void nextTick(updatePopoverPosition);
}

function closePopover() {
  open.value = false;
}

async function handleReclaim(target: MemoryReclaimTarget) {
  try {
    const res = await reclaim(target);
    if (target === "lsp") {
      if (res.stoppedLspCount > 0) {
        showToast(t("memory.reclaimLspDone", { count: res.stoppedLspCount }), "info");
      } else {
        showToast(t("memory.reclaimNothing"), "info");
      }
      return;
    }
    if (target === "mcp") {
      if (res.stoppedMcpCount > 0) {
        showToast(t("memory.reclaimMcpDone", { count: res.stoppedMcpCount }), "info");
      } else {
        showToast(t("memory.reclaimNothing"), "info");
      }
      return;
    }
    if (target === "cache") {
      if (res.evictedSessionCount > 0 || res.evictedSnapshotCount > 0) {
        showToast(
          t("memory.reclaimCacheDone", {
            sessions: res.evictedSessionCount,
            snapshots: res.evictedSnapshotCount,
          }),
          "info",
        );
      } else {
        showToast(t("memory.reclaimNothing"), "info");
      }
    }
  } catch (err) {
    showToast(
      t("memory.reclaimFailed", { error: extractCommandErrorMessage(err) }),
      "error",
    );
  }
}

function handleDocumentMouseDown(event: MouseEvent) {
  if (!open.value) return;
  const target = event.target as Node | null;
  if (!target) return;
  if (triggerRef.value?.contains(target)) return;
  if (popoverRef.value?.contains(target)) return;
  closePopover();
}

function handleKeydown(event: KeyboardEvent) {
  if (event.key === "Escape" && open.value) {
    closePopover();
  }
}

function handleWindowResize() {
  if (open.value) {
    updatePopoverPosition();
  }
}

watch(
  () => props.sidebarCollapsed,
  (collapsed) => {
    if (collapsed && open.value) {
      closePopover();
    }
  },
);

onMounted(() => {
  window.addEventListener("mousedown", handleDocumentMouseDown);
  window.addEventListener("keydown", handleKeydown);
  window.addEventListener("resize", handleWindowResize);
});

onBeforeUnmount(() => {
  window.removeEventListener("mousedown", handleDocumentMouseDown);
  window.removeEventListener("keydown", handleKeydown);
  window.removeEventListener("resize", handleWindowResize);
});
</script>

<template>
  <div class="sidebar-memory-menu">
    <button
      ref="triggerRef"
      type="button"
      class="memory-pill"
      :class="[`is-${memoryLevel}`, { active: open }]"
      :title="pillTooltip"
      :aria-expanded="open"
      aria-haspopup="dialog"
      @click="togglePopover"
    >
      <svg
        class="memory-icon"
        viewBox="0 0 16 16"
        width="12"
        height="12"
        fill="none"
        stroke="currentColor"
        stroke-width="1.5"
        stroke-linecap="round"
        stroke-linejoin="round"
        aria-hidden="true"
      >
        <rect x="4" y="4" width="8" height="8" rx="1.5"></rect>
        <path d="M6.5 1.5v2.5M9.5 1.5v2.5M6.5 12v2.5M9.5 12v2.5M1.5 6.5H4M1.5 9.5H4M12 6.5h2.5M12 9.5h2.5"></path>
      </svg>
      <span class="memory-pill-text">{{ pillLabel }}</span>
    </button>

    <Teleport to="body">
      <div
        v-if="open"
        ref="popoverRef"
        class="memory-popover"
        role="dialog"
        :aria-label="t('memory.title')"
        :style="{ left: `${popoverCoords.left}px`, bottom: `${popoverCoords.bottom}px` }"
      >
        <header class="memory-popover-header">
          <div class="memory-header-title-group">
            <span class="memory-popover-title">{{ t('memory.title') }}</span>
            <span v-if="hostSummaryText" class="memory-host-summary">{{ hostSummaryText }}</span>
          </div>
          <button
            type="button"
            class="memory-refresh-btn"
            :class="{ spinning: refreshing }"
            :title="t('memory.refresh')"
            :disabled="refreshing"
            @click="refreshNow"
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
              <polyline points="23 4 23 10 17 10"></polyline>
              <path d="M20.49 15a9 9 0 1 1-2.12-9.36L23 10"></path>
            </svg>
          </button>
        </header>

        <section v-if="snapshot" class="memory-overview">
          <div class="memory-overview-top">
            <div class="memory-overview-numbers">
              <span class="memory-total-bytes">{{ formatMemoryBytes(snapshot.appBytes) }}</span>
              <span class="memory-total-share">
                {{ t('memory.appShare', { percent: snapshot.appPercent.toFixed(1) }) }}
              </span>
            </div>
            <span class="memory-level-badge" :class="`is-${memoryLevel}`">{{ levelLabel }}</span>
          </div>

          <div class="memory-stacked-bar" aria-hidden="true">
            <span
              v-for="cat in snapshot.categories"
              :key="cat.kind"
              class="memory-bar-segment"
              :style="{
                width: `${cat.shareOfApp}%`,
                backgroundColor: categoryColor(cat.kind),
              }"
            ></span>
          </div>

          <div class="memory-breakdown-list">
            <div
              v-for="cat in snapshot.categories"
              :key="cat.kind"
              class="memory-breakdown-row"
              :class="{ 'is-zero': cat.bytes === 0 }"
            >
              <div class="memory-row-left">
                <span
                  class="memory-row-swatch"
                  :style="cat.bytes > 0 ? { backgroundColor: categoryColor(cat.kind) } : undefined"
                  aria-hidden="true"
                ></span>
                <span class="memory-row-name">{{ categoryName(cat.kind) }}</span>
                <span class="memory-row-sub" :title="categorySubtitle(cat)">
                  {{ categorySubtitle(cat) }}
                </span>
              </div>
              <div class="memory-row-right">
                <span class="memory-row-bytes">{{ formatMemoryBytes(cat.bytes) }}</span>
                <span class="memory-row-pct">{{ Math.round(cat.shareOfApp) }}%</span>
              </div>
            </div>
          </div>

          <div class="memory-metric-footnote">
            <span>{{ metricKindLabel }}</span>
            <span>{{ t('memory.processCount', { count: snapshot.processCount }) }}</span>
          </div>
        </section>

        <div v-else class="memory-empty-state">
          {{ t('memory.loading') }}
        </div>

        <footer class="memory-actions">
          <button
            type="button"
            class="memory-action-btn"
            :disabled="!snapshot || snapshot.idleLspCount === 0 || reclaimingTarget !== null"
            @click="handleReclaim('lsp')"
          >
            {{
              snapshot && snapshot.idleLspCount > 0
                ? t('memory.reclaimLspCount', { count: snapshot.idleLspCount })
                : t('memory.reclaimLsp')
            }}
          </button>
          <button
            type="button"
            class="memory-action-btn"
            :disabled="!snapshot || snapshot.idleMcpCount === 0 || reclaimingTarget !== null"
            @click="handleReclaim('mcp')"
          >
            {{
              snapshot && snapshot.idleMcpCount > 0
                ? t('memory.reclaimMcpCount', { count: snapshot.idleMcpCount })
                : t('memory.reclaimMcp')
            }}
          </button>
          <button
            type="button"
            class="memory-action-btn"
            :disabled="!snapshot || snapshot.evictableCacheCount === 0 || reclaimingTarget !== null"
            @click="handleReclaim('cache')"
          >
            {{
              snapshot && snapshot.evictableCacheCount > 0
                ? t('memory.reclaimCacheCount', { count: snapshot.evictableCacheCount })
                : t('memory.reclaimCache')
            }}
          </button>
        </footer>
      </div>
    </Teleport>
  </div>
</template>

<style scoped>
.sidebar-memory-menu {
  flex: 0 0 auto;
  display: inline-flex;
  align-items: center;
}

.memory-pill {
  height: 26px;
  padding: 0 8px;
  border-radius: 999px;
  border: 1px solid var(--glass-border-subtle);
  background: var(--surface-1);
  color: var(--text-soft);
  display: inline-flex;
  align-items: center;
  gap: 5px;
  font-family: var(--font-mono);
  font-size: 0.72rem;
  font-weight: 500;
  font-variant-numeric: tabular-nums;
  cursor: pointer;
  white-space: nowrap;
  transition: background var(--transition-fast), border-color var(--transition-fast), color var(--transition-fast);
}

.memory-pill:hover,
.memory-pill.active {
  background: var(--bg-panel);
  border-color: var(--border-color);
  color: var(--text-main);
}

.memory-icon {
  flex-shrink: 0;
  color: var(--text-muted);
  transition: color var(--transition-fast);
}

.memory-pill:hover .memory-icon,
.memory-pill.active .memory-icon {
  color: var(--text-main);
}

.memory-pill.is-warn {
  border-color: var(--border-warning);
  color: var(--text-warning);
}

.memory-pill.is-warn .memory-icon {
  color: var(--text-warning);
}

.memory-pill.is-high {
  border-color: var(--border-danger);
  color: var(--accent-red);
}

.memory-pill.is-high .memory-icon {
  color: var(--accent-red);
}

.memory-pill-text {
  line-height: 1;
}
</style>

<style>
/* 浮层经 Teleport 挂入 body，需用非 scoped 样式但全量使用 memory-* 前缀隔离 */
.memory-popover {
  position: fixed;
  z-index: 950;
  width: 324px;
  max-width: calc(100vw - 16px);
  border-radius: var(--radius-lg, 11px);
  border: 1px solid var(--border-color);
  background: var(--surface-overlay, var(--bg-panel));
  color: var(--text-main);
  box-shadow: var(--shadow-lg);
  overflow: hidden;
  font-family: var(--font-sans);
}

.memory-popover-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 9px 12px;
  border-bottom: 1px solid var(--glass-border-subtle);
  background: var(--bg-sidebar);
}

.memory-header-title-group {
  display: flex;
  align-items: baseline;
  gap: 8px;
  min-width: 0;
}

.memory-popover-title {
  font-size: 0.78rem;
  font-weight: 600;
  color: var(--text-main);
  white-space: nowrap;
}

.memory-host-summary {
  font-family: var(--font-mono);
  font-size: 0.7rem;
  color: var(--text-faint);
  font-variant-numeric: tabular-nums;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.memory-refresh-btn {
  width: 24px;
  height: 24px;
  border-radius: var(--radius-sm, 4px);
  border: 1px solid transparent;
  background: transparent;
  color: var(--text-muted);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  flex-shrink: 0;
  transition: background var(--transition-fast), color var(--transition-fast);
}

.memory-refresh-btn:hover:not(:disabled) {
  background: var(--surface-1);
  color: var(--text-main);
}

.memory-refresh-btn.spinning svg {
  animation: memory-spin 0.8s linear infinite;
}

@keyframes memory-spin {
  to {
    transform: rotate(360deg);
  }
}

.memory-overview {
  padding: 11px 12px 10px;
  display: flex;
  flex-direction: column;
  gap: 9px;
}

.memory-overview-top {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}

.memory-overview-numbers {
  display: flex;
  align-items: baseline;
  gap: 7px;
}

.memory-total-bytes {
  font-family: var(--font-mono);
  font-size: 0.96rem;
  font-weight: 700;
  color: var(--text-main);
  font-variant-numeric: tabular-nums;
}

.memory-total-share {
  font-family: var(--font-mono);
  font-size: 0.72rem;
  color: var(--text-muted);
  font-variant-numeric: tabular-nums;
}

.memory-level-badge {
  font-size: 0.68rem;
  font-weight: 600;
  padding: 2px 7px;
  border-radius: 999px;
  border: 1px solid var(--glass-border-subtle);
  background: var(--surface-1);
  color: var(--text-soft);
  white-space: nowrap;
}

.memory-level-badge.is-warn {
  color: var(--text-warning);
  border-color: var(--border-warning);
  background: var(--surface-warning);
}

.memory-level-badge.is-high {
  color: var(--accent-red);
  border-color: var(--border-danger);
  background: color-mix(in srgb, var(--accent-red) 10%, transparent);
}

.memory-stacked-bar {
  width: 100%;
  height: 7px;
  border-radius: 999px;
  background: var(--surface-1);
  overflow: hidden;
  display: flex;
}

.memory-bar-segment {
  height: 100%;
  transition: width 0.25s ease;
}

.memory-breakdown-list {
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.memory-breakdown-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  font-size: 0.74rem;
}

.memory-row-left {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
  flex: 1;
}

/* 图表图例竖条：与圆形状态灯形态明确区隔；0 MB 未运行项自动退为淡灰 */
.memory-row-swatch {
  width: 3px;
  height: 10px;
  border-radius: 2px;
  flex-shrink: 0;
  background: color-mix(in srgb, var(--text-muted) 24%, transparent);
}

.memory-breakdown-row.is-zero .memory-row-name {
  color: var(--text-muted);
}

.memory-row-name {
  color: var(--text-main);
  font-weight: 500;
  white-space: nowrap;
}

.memory-row-sub {
  color: var(--text-faint);
  font-size: 0.69rem;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.memory-row-right {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  flex-shrink: 0;
  font-family: var(--font-mono);
  font-variant-numeric: tabular-nums;
}

.memory-row-bytes {
  color: var(--text-soft);
  font-size: 0.72rem;
}

.memory-row-pct {
  color: var(--text-faint);
  font-size: 0.68rem;
  min-width: 28px;
  text-align: right;
}

.memory-metric-footnote {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding-top: 6px;
  border-top: 1px dashed var(--glass-border-subtle);
  font-size: 0.67rem;
  color: var(--text-faint);
}

.memory-empty-state {
  padding: 20px 12px;
  text-align: center;
  font-size: 0.75rem;
  color: var(--text-muted);
}

.memory-actions {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 9px 10px;
  border-top: 1px solid var(--glass-border-subtle);
  background: var(--bg-sidebar);
}

.memory-action-btn {
  flex: 1 1 0;
  min-width: 0;
  height: 27px;
  padding: 0 6px;
  border-radius: var(--radius-sm, 6px);
  border: 1px solid var(--border-color);
  background: var(--bg-panel);
  color: var(--text-main);
  font-size: 0.7rem;
  font-weight: 500;
  cursor: pointer;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  transition: background var(--transition-fast), border-color var(--transition-fast), color var(--transition-fast);
}

.memory-action-btn:hover:not(:disabled) {
  background: var(--surface-1);
  border-color: var(--border-strong);
}

.memory-action-btn:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}
</style>
