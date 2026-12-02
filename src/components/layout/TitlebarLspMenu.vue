<!--
# TitlebarLspMenu.vue — 标题栏右上角后台语言服务安装微标与浮层面板

与 `TitlebarCloneMenu` / `TitlebarUpdateMenu` 保持同一套视觉体系：
- 平时无安装任务时完全隐藏，不占标题栏空间；
- 有进行中或近期完成的 LSP 语言服务安装任务时，在标题栏右侧显现 24px 胶囊微标；
- 点击微标可展开浮层，查看实时安装日志流、失败重试或清除已完成记录。
-->
<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from 'vue';
import { useLspInstallStore, type LspInstallTask } from '../../stores/lspInstall';

const lspInstall = useLspInstallStore();

const open = ref(false);
const rootRef = ref<HTMLElement | null>(null);

const activeTasks = computed(() => lspInstall.activeTasks);
const finishedTasks = computed(() => lspInstall.finishedTasks);
const primaryActiveTask = computed<LspInstallTask | null>(() => activeTasks.value[0] ?? null);

const failedCount = computed(
  () => lspInstall.tasks.filter((item) => item.status === 'failed').length,
);
const completedCount = computed(
  () => lspInstall.tasks.filter((item) => item.status === 'completed').length,
);

const pillStateClass = computed(() => {
  if (activeTasks.value.length > 0) return 'is-progress';
  if (failedCount.value > 0) return 'is-error';
  if (completedCount.value > 0) return 'is-ready';
  return 'is-neutral';
});

const pillText = computed(() => {
  if (activeTasks.value.length > 1) {
    return `安装 ${activeTasks.value.length} 项语言服务`;
  }
  const active = primaryActiveTask.value;
  if (active) {
    return `安装 ${active.language}`;
  }
  if (failedCount.value > 0) {
    return failedCount.value > 1
      ? `${failedCount.value} 项语言服务安装失败`
      : '语言服务安装失败';
  }
  if (completedCount.value === 1) {
    const done = lspInstall.tasks.find((item) => item.status === 'completed');
    return `${done?.language ?? '语言服务'} 已就绪`;
  }
  return `${completedCount.value} 项语言服务已就绪`;
});

const pillTooltip = computed(() => {
  const active = primaryActiveTask.value;
  if (active) {
    return `${active.displayName} - ${active.latestMessage}`;
  }
  return '语言服务安装任务';
});

function togglePopover() {
  open.value = !open.value;
}

function handleRetry(task: LspInstallTask) {
  void lspInstall.startInstall(task.language, task.displayName);
}

function handleDocumentClick(event: MouseEvent) {
  if (!open.value) return;
  const el = rootRef.value;
  if (el && !el.contains(event.target as Node)) {
    open.value = false;
  }
}

function handleKeydown(event: KeyboardEvent) {
  if (event.key === 'Escape' && open.value) {
    open.value = false;
  }
}

onMounted(() => {
  window.addEventListener('mousedown', handleDocumentClick);
  window.addEventListener('keydown', handleKeydown);
});

onBeforeUnmount(() => {
  window.removeEventListener('mousedown', handleDocumentClick);
  window.removeEventListener('keydown', handleKeydown);
});
</script>

<template>
  <div v-if="lspInstall.hasAnyTask" ref="rootRef" class="titlebar-lsp-menu">
    <button
      type="button"
      class="lsp-pill"
      :class="pillStateClass"
      :title="pillTooltip"
      :aria-expanded="open"
      @click="togglePopover"
    >
      <span v-if="activeTasks.length > 0" class="lsp-spinner" aria-hidden="true" />
      <span v-else class="lsp-dot" aria-hidden="true" />
      <span class="lsp-pill-text">{{ pillText }}</span>
    </button>

    <div v-if="open" class="lsp-popover" role="dialog" aria-label="语言服务安装进度">
      <header class="lsp-popover-header">
        <span class="lsp-popover-title">语言服务安装</span>
        <button
          v-if="finishedTasks.length > 0"
          type="button"
          class="lsp-clear-btn"
          @click="lspInstall.clearFinishedTasks()"
        >
          清除已完成
        </button>
      </header>

      <div class="lsp-task-list">
        <div
          v-for="task in lspInstall.tasks"
          :key="task.language"
          class="lsp-task-card"
          :class="`is-${task.status}`"
        >
          <div class="lsp-task-top">
            <span class="lsp-task-name">{{ task.displayName }}</span>
            <span class="lsp-task-badge" :class="`is-${task.status}`">
              {{
                task.status === 'installing'
                  ? '安装中'
                  : task.status === 'completed'
                    ? '已完成'
                    : '失败'
              }}
            </span>
          </div>

          <div class="lsp-task-msg" :title="task.latestMessage">
            {{ task.latestMessage }}
          </div>

          <pre v-if="task.logs.length > 0" class="lsp-task-logs">{{
            task.logs.slice(-8).join('\n')
          }}</pre>

          <div v-if="task.status !== 'installing'" class="lsp-task-actions">
            <button
              v-if="task.status === 'failed'"
              type="button"
              class="lsp-action-btn primary"
              @click="handleRetry(task)"
            >
              重试
            </button>
            <button
              type="button"
              class="lsp-action-btn"
              @click="lspInstall.dismissTask(task.language)"
            >
              移除
            </button>
          </div>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.titlebar-lsp-menu {
  position: relative;
  display: inline-flex;
  align-items: center;
  -webkit-app-region: no-drag;
}

.lsp-pill {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  height: 24px;
  padding: 0 9px;
  border-radius: 999px;
  border: 1px solid var(--border-color);
  background: var(--bg-panel);
  color: var(--text-main);
  font-size: 11px;
  font-weight: 500;
  cursor: pointer;
  transition: background-color 0.15s ease, border-color 0.15s ease;
}

.lsp-pill:hover {
  background: var(--bg-hover);
}

.lsp-pill.is-progress {
  border-color: color-mix(in srgb, var(--accent-blue, #2563eb) 35%, transparent);
  color: var(--accent-blue, #2563eb);
}

.lsp-pill.is-ready {
  border-color: color-mix(in srgb, #16a34a 35%, transparent);
  color: #16a34a;
}

.lsp-pill.is-error {
  border-color: color-mix(in srgb, #ef4444 40%, transparent);
  color: #ef4444;
}

.lsp-pill-text {
  max-width: 140px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.lsp-spinner {
  width: 10px;
  height: 10px;
  border-radius: 50%;
  border: 1.5px solid currentColor;
  border-top-color: transparent;
  animation: lsp-spin 0.8s linear infinite;
}

.lsp-dot {
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: currentColor;
}

@keyframes lsp-spin {
  to {
    transform: rotate(360deg);
  }
}

.lsp-popover {
  position: absolute;
  top: calc(100% + 8px);
  right: 0;
  width: 340px;
  max-height: 440px;
  display: flex;
  flex-direction: column;
  border-radius: 11px;
  border: 1px solid var(--border-color);
  background: var(--bg-panel);
  box-shadow: 0 12px 32px rgba(0, 0, 0, 0.18);
  z-index: 900;
  overflow: hidden;
}

.lsp-popover-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 10px 12px;
  border-bottom: 1px solid var(--border-color);
  background: var(--surface-1);
}

.lsp-popover-title {
  font-size: 12px;
  font-weight: 600;
  color: var(--text-main);
}

.lsp-clear-btn {
  border: none;
  background: transparent;
  color: var(--text-muted);
  font-size: 11px;
  cursor: pointer;
}

.lsp-clear-btn:hover {
  color: var(--text-main);
}

.lsp-task-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding: 10px;
  overflow-y: auto;
}

.lsp-task-card {
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding: 10px;
  border-radius: 8px;
  border: 1px solid var(--border-color);
  background: var(--surface-1);
}

.lsp-task-top {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}

.lsp-task-name {
  font-size: 12px;
  font-weight: 600;
  color: var(--text-main);
}

.lsp-task-badge {
  font-size: 10px;
  padding: 1px 6px;
  border-radius: 4px;
  font-weight: 500;
}

.lsp-task-badge.is-installing {
  background: color-mix(in srgb, var(--accent-blue, #2563eb) 14%, transparent);
  color: var(--accent-blue, #2563eb);
}

.lsp-task-badge.is-completed {
  background: color-mix(in srgb, #16a34a 14%, transparent);
  color: #16a34a;
}

.lsp-task-badge.is-failed {
  background: color-mix(in srgb, #ef4444 14%, transparent);
  color: #ef4444;
}

.lsp-task-msg {
  font-size: 11px;
  color: var(--text-muted);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.lsp-task-logs {
  margin: 0;
  padding: 6px 8px;
  max-height: 110px;
  overflow-y: auto;
  border-radius: 6px;
  background: var(--bg-panel);
  border: 1px solid var(--border-color);
  font-family: var(--font-mono);
  font-size: 10.5px;
  line-height: 1.45;
  color: var(--text-soft);
  white-space: pre-wrap;
  word-break: break-all;
}

.lsp-task-actions {
  display: flex;
  justify-content: flex-end;
  gap: 6px;
}

.lsp-action-btn {
  padding: 3px 9px;
  border-radius: 5px;
  border: 1px solid var(--border-color);
  background: var(--bg-panel);
  color: var(--text-main);
  font-size: 11px;
  cursor: pointer;
}

.lsp-action-btn:hover {
  background: var(--bg-hover);
}

.lsp-action-btn.primary {
  border-color: var(--accent-blue, #2563eb);
  color: var(--accent-blue, #2563eb);
}
</style>
