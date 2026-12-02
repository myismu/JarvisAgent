<!--
# TitlebarCloneMenu.vue — 标题栏右上角后台 Git 克隆微标与浮层管理面板

与 `TitlebarUpdateMenu` 保持同一套视觉体系（24px 胶囊微标 + Codex 11px 实心浮层卡片），
平时无克隆任务时完全隐藏，仅在存在进行中或近期结束的后台克隆任务时于标题栏右侧显现。
支持查看多任务实时阶段/百分比/速率、随时取消正在进行的克隆（清理残留目录）、
失败重试、以及一键打开已克隆完成的项目（不强制打断用户当前页面）。

## Key Exports
- 默认导出组件：标题栏后台克隆胶囊微标与下拉管理面板

## Dependencies
- Internal: `@/stores/github`, `@/composables/useToast`, `@/utils/commandError`, `@/types`
- External: `vue`, `vue-i18n`

## Constraints
- 微标与弹层均需声明 `-webkit-app-region: no-drag`，避免拦截窗口标题栏拖拽
- 点击「打开项目」通过 `open-project` 事件交由根组件调用侧边栏激活逻辑，不直接耦合侧边栏内部实现
-->
<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import { useGitHubStore } from '../../stores/github';
import { showToast } from '../../composables/useToast';
import { extractCommandErrorMessage } from '../../utils/commandError';
import type { GitHubClonePhase, GitHubCloneTask, ProjectMeta } from '../../types';

const emit = defineEmits<{
  (e: 'open-project', project: ProjectMeta): void;
}>();

const { t } = useI18n();
const github = useGitHubStore();

const open = ref(false);
const rootRef = ref<HTMLElement | null>(null);
const busyTaskIds = ref<Record<string, boolean>>({});

const activeTasks = computed(() => github.activeCloneTasks);
const finishedTasks = computed(() => github.finishedCloneTasks);
const primaryActiveTask = computed<GitHubCloneTask | null>(() => activeTasks.value[0] ?? null);

const failedCount = computed(
  () => github.cloneTasks.filter((item) => item.status === 'failed').length,
);
const completedTasks = computed(() =>
  github.cloneTasks.filter((item) => item.status === 'completed'),
);

/** 标题栏紧凑微标状态语义类 */
const pillStateClass = computed(() => {
  if (activeTasks.value.length > 0) return 'is-progress';
  if (failedCount.value > 0) return 'is-error';
  if (completedTasks.value.length > 0) return 'is-ready';
  return 'is-neutral';
});

/** 标题栏紧凑微标文案（控制字符长度，避免挤压标题栏居中标识） */
const pillText = computed(() => {
  if (activeTasks.value.length > 1) {
    return t('github.clonePillActiveMany', { count: activeTasks.value.length });
  }
  const active = primaryActiveTask.value;
  if (active) {
    if (active.status === 'cancelling') {
      return t('github.clonePillCancelling', { name: active.repoName });
    }
    if (typeof active.percent === 'number') {
      return t('github.clonePillActivePercent', {
        name: active.repoName,
        percent: active.percent,
      });
    }
    return t('github.clonePillActiveOne', { name: active.repoName });
  }
  if (failedCount.value > 0) {
    return failedCount.value > 1
      ? t('github.clonePillFailedMany', { count: failedCount.value })
      : t('github.clonePillFailedOne');
  }
  if (completedTasks.value.length === 1) {
    return t('github.clonePillDoneOne', {
      name: completedTasks.value[0].project?.name ?? completedTasks.value[0].repoName,
    });
  }
  if (completedTasks.value.length > 1) {
    return t('github.clonePillDoneMany', { count: completedTasks.value.length });
  }
  return t('github.clonePillCancelled');
});

const pillTooltip = computed(() => {
  const active = primaryActiveTask.value;
  if (active) {
    const phaseLabel = formatPhase(active.phase);
    const pct = typeof active.percent === 'number' ? ` ${active.percent}%` : '';
    const speed = active.speed ? ` · ${active.speed}` : '';
    return `${active.repoName} - ${phaseLabel}${pct}${speed}`;
  }
  return t('github.clonePopoverTitle');
});

function formatPhase(phase: GitHubClonePhase): string {
  switch (phase) {
    case 'preparing':
      return t('github.clonePhasePreparing');
    case 'counting':
      return t('github.clonePhaseCounting');
    case 'compressing':
      return t('github.clonePhaseCompressing');
    case 'receiving':
      return t('github.clonePhaseReceiving');
    case 'resolving':
      return t('github.clonePhaseResolving');
    case 'updating':
      return t('github.clonePhaseUpdating');
    case 'registering':
      return t('github.clonePhaseRegistering');
    case 'done':
      return t('github.clonePhaseDone');
  }
}

function formatProgressMeta(task: GitHubCloneTask): string {
  if (task.status === 'cancelling') {
    return t('github.cloneStatusCancelling');
  }
  const parts: string[] = [formatPhase(task.phase)];
  if (typeof task.percent === 'number') {
    parts.push(`${task.percent}%`);
  }
  if (task.transferred) {
    parts.push(task.transferred);
  }
  if (task.speed) {
    parts.push(task.speed);
  }
  return parts.join(' · ');
}

function isTaskActive(task: GitHubCloneTask): boolean {
  return task.status === 'running' || task.status === 'cancelling';
}

function isTaskBusy(taskId: string): boolean {
  return !!busyTaskIds.value[taskId];
}

function setTaskBusy(taskId: string, busy: boolean) {
  busyTaskIds.value = { ...busyTaskIds.value, [taskId]: busy };
}

function togglePopover() {
  open.value = !open.value;
}

async function handleCancel(task: GitHubCloneTask) {
  if (isTaskBusy(task.taskId)) return;
  setTaskBusy(task.taskId, true);
  try {
    await github.cancelClone(task.taskId);
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
  } finally {
    setTaskBusy(task.taskId, false);
  }
}

async function handleRetry(task: GitHubCloneTask) {
  if (isTaskBusy(task.taskId)) return;
  setTaskBusy(task.taskId, true);
  try {
    await github.retryCloneTask(task);
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
  } finally {
    setTaskBusy(task.taskId, false);
  }
}

async function handleDismiss(task: GitHubCloneTask) {
  if (isTaskBusy(task.taskId)) return;
  setTaskBusy(task.taskId, true);
  try {
    await github.dismissCloneTask(task.taskId);
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
  } finally {
    setTaskBusy(task.taskId, false);
  }
}

async function handleClearFinished() {
  try {
    await github.clearFinishedCloneTasks();
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
  }
}

function handleOpenProject(task: GitHubCloneTask) {
  if (!task.project) return;
  open.value = false;
  emit('open-project', task.project);
}

function handleOutsidePointer(e: MouseEvent) {
  if (!open.value) return;
  const el = rootRef.value;
  if (el && !el.contains(e.target as Node)) {
    open.value = false;
  }
}

function handleKeydown(e: KeyboardEvent) {
  if (e.key === 'Escape' && open.value) {
    open.value = false;
  }
}

watch(
  () => github.hasVisibleCloneTasks,
  (visible) => {
    if (!visible) open.value = false;
  },
);

onMounted(() => {
  void github.initCloneTracking();
  window.addEventListener('mousedown', handleOutsidePointer);
  window.addEventListener('keydown', handleKeydown);
});

onBeforeUnmount(() => {
  window.removeEventListener('mousedown', handleOutsidePointer);
  window.removeEventListener('keydown', handleKeydown);
});
</script>

<template>
  <div v-if="github.hasVisibleCloneTasks" ref="rootRef" class="titlebar-clone-wrap">
    <!-- 标题栏右侧紧凑胶囊微标：与更新微标并排，同高 24px，零布局跳动 -->
    <button
      type="button"
      class="clone-pill"
      :class="[pillStateClass, { open }]"
      :aria-expanded="open"
      aria-haspopup="dialog"
      :title="pillTooltip"
      @click="togglePopover"
    >
      <svg
        v-if="activeTasks.length > 0"
        class="pill-spinner"
        viewBox="0 0 24 24"
        width="12"
        height="12"
        fill="none"
        stroke="currentColor"
        stroke-width="2.2"
        stroke-linecap="round"
        aria-hidden="true"
      >
        <circle cx="12" cy="12" r="9" stroke-opacity="0.25" />
        <path d="M12 3a9 9 0 0 1 9 9" />
      </svg>
      <span v-else class="pill-dot" aria-hidden="true" />

      <span class="pill-label">{{ pillText }}</span>

      <svg
        class="pill-caret"
        :class="{ open }"
        viewBox="0 0 24 24"
        width="10"
        height="10"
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

    <!-- 点击展开的后台克隆管理小面板 -->
    <div
      v-if="open"
      class="clone-popover"
      role="dialog"
      :aria-label="t('github.clonePopoverTitle')"
    >
      <div class="popover-head">
        <div class="popover-title-row">
          <span class="popover-title">{{ t('github.clonePopoverTitle') }}</span>
          <span v-if="activeTasks.length > 0" class="popover-count">
            {{ t('github.clonePopoverRunningBadge', { count: activeTasks.length }) }}
          </span>
        </div>
        <button
          v-if="finishedTasks.length > 0"
          type="button"
          class="popover-clear-btn"
          @click="handleClearFinished"
        >
          {{ t('github.cloneClearFinishedBtn') }}
        </button>
      </div>

      <div class="clone-task-list">
        <div
          v-for="task in github.cloneTasks"
          :key="task.taskId"
          class="clone-task-card"
          :class="`status-${task.status}`"
        >
          <div class="task-top-row">
            <div class="task-name-wrap">
              <span class="task-status-dot" :class="`status-${task.status}`" aria-hidden="true" />
              <span class="task-name" :title="task.repoName">
                {{ task.project?.name ?? task.repoName }}
              </span>
              <span v-if="task.shallow" class="task-shallow-tag">
                {{ t('github.cloneShallowBadge') }}
              </span>
            </div>

            <div class="task-inline-actions">
              <button
                v-if="task.status === 'running'"
                type="button"
                class="task-btn danger"
                :disabled="isTaskBusy(task.taskId)"
                @click="handleCancel(task)"
              >
                {{ t('settings.actions.cancel') }}
              </button>
              <span v-else-if="task.status === 'cancelling'" class="task-cancelling-label">
                {{ t('github.cloneStatusCancellingShort') }}
              </span>

              <template v-else-if="task.status === 'completed'">
                <button
                  v-if="task.project"
                  type="button"
                  class="task-btn primary"
                  @click="handleOpenProject(task)"
                >
                  {{ t('github.cloneOpenProjectBtn') }}
                </button>
                <button
                  type="button"
                  class="task-icon-btn"
                  :disabled="isTaskBusy(task.taskId)"
                  :title="t('github.cloneDismissTaskBtn')"
                  :aria-label="t('github.cloneDismissTaskBtn')"
                  @click="handleDismiss(task)"
                >
                  <svg viewBox="0 0 24 24" width="12" height="12" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true">
                    <line x1="18" y1="6" x2="6" y2="18" />
                    <line x1="6" y1="6" x2="18" y2="18" />
                  </svg>
                </button>
              </template>

              <template v-else>
                <button
                  type="button"
                  class="task-btn"
                  :disabled="isTaskBusy(task.taskId)"
                  @click="handleRetry(task)"
                >
                  {{ t('github.cloneRetryBtn') }}
                </button>
                <button
                  type="button"
                  class="task-icon-btn"
                  :disabled="isTaskBusy(task.taskId)"
                  :title="t('github.cloneDismissTaskBtn')"
                  :aria-label="t('github.cloneDismissTaskBtn')"
                  @click="handleDismiss(task)"
                >
                  <svg viewBox="0 0 24 24" width="12" height="12" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true">
                    <line x1="18" y1="6" x2="6" y2="18" />
                    <line x1="6" y1="6" x2="18" y2="18" />
                  </svg>
                </button>
              </template>
            </div>
          </div>

          <div class="task-target-dir" :title="task.targetDir">{{ task.targetDir }}</div>

          <!-- 进行中 / 取消中：进度条 + 阶段/体积/速率 -->
          <div v-if="isTaskActive(task)" class="task-progress-box">
            <div class="task-track">
              <span
                class="task-fill"
                :class="{ indeterminate: typeof task.percent !== 'number' }"
                :style="typeof task.percent === 'number' ? { width: `${task.percent}%` } : undefined"
              />
            </div>
            <div class="task-progress-meta">{{ formatProgressMeta(task) }}</div>
          </div>

          <!-- 失败详情 -->
          <p v-else-if="task.status === 'failed' && task.error" class="task-error-box">
            {{ task.error }}
          </p>

          <!-- 完成态低干扰说明 -->
          <p v-else-if="task.status === 'completed'" class="task-note success">
            {{ t('github.cloneTaskCompletedHint') }}
          </p>

          <!-- 取消态说明 -->
          <p v-else-if="task.status === 'cancelled'" class="task-note">
            {{ t('github.cloneTaskCancelledHint') }}
          </p>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.titlebar-clone-wrap {
  position: relative;
  display: inline-flex;
  align-items: center;
  margin-right: 6px;
  -webkit-app-region: no-drag;
}

/* 与 TitlebarUpdateMenu.vue 保持完全一致的 24px 胶囊尺寸与交互质感 */
.clone-pill {
  height: 24px;
  padding: 0 9px;
  border-radius: 999px;
  border: 1px solid var(--glass-border-subtle);
  background: var(--surface-1);
  color: var(--text-soft);
  display: inline-flex;
  align-items: center;
  gap: 5px;
  font-family: inherit;
  font-size: 0.72rem;
  font-weight: 500;
  cursor: pointer;
  transition: background var(--transition-fast), border-color var(--transition-fast), color var(--transition-fast);
  -webkit-app-region: no-drag;
}

.clone-pill:hover,
.clone-pill.open {
  color: var(--text-main);
  background: var(--bg-panel);
  border-color: var(--border-strong);
}

.clone-pill.is-progress {
  color: var(--accent-blue);
  background: color-mix(in srgb, var(--accent-blue) 8%, transparent);
  border-color: color-mix(in srgb, var(--accent-blue) 30%, transparent);
}

.clone-pill.is-progress:hover,
.clone-pill.is-progress.open {
  background: color-mix(in srgb, var(--accent-blue) 14%, transparent);
  border-color: color-mix(in srgb, var(--accent-blue) 45%, transparent);
}

.clone-pill.is-ready {
  color: var(--accent-green);
  background: color-mix(in srgb, var(--accent-green) 9%, transparent);
  border-color: color-mix(in srgb, var(--accent-green) 32%, transparent);
}

.clone-pill.is-ready:hover,
.clone-pill.is-ready.open {
  background: color-mix(in srgb, var(--accent-green) 14%, transparent);
  border-color: color-mix(in srgb, var(--accent-green) 48%, transparent);
}

.clone-pill.is-error {
  color: var(--text-warning);
  background: color-mix(in srgb, var(--text-warning) 10%, transparent);
  border-color: color-mix(in srgb, var(--text-warning) 35%, transparent);
}

.pill-dot {
  width: 6px;
  height: 6px;
  border-radius: 50%;
  flex-shrink: 0;
  background: var(--text-muted);
}

.clone-pill.is-ready .pill-dot {
  background: var(--accent-green);
}

.clone-pill.is-error .pill-dot {
  background: var(--text-warning);
}

.pill-spinner {
  flex-shrink: 0;
  color: var(--accent-blue);
  animation: cloneSpin 0.9s linear infinite;
}

@keyframes cloneSpin {
  100% {
    transform: rotate(360deg);
  }
}

.pill-label {
  max-width: 170px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-variant-numeric: tabular-nums;
}

.pill-caret {
  color: var(--text-faint);
  flex-shrink: 0;
  transition: transform var(--transition-fast), color var(--transition-fast);
}

.clone-pill:hover .pill-caret,
.clone-pill.open .pill-caret {
  color: currentColor;
}

.pill-caret.open {
  transform: rotate(180deg);
}

/* ── 下拉小面板（对齐全站 Codex 11px 实心卡片口径） ── */
.clone-popover {
  position: absolute;
  top: calc(100% + 7px);
  right: 0;
  z-index: 220;
  width: 344px;
  max-height: min(440px, 72vh);
  padding: 12px;
  border-radius: 11px;
  background: var(--surface-overlay);
  border: 1px solid color-mix(in srgb, var(--border-color) 82%, transparent);
  box-shadow:
    0 10px 28px rgba(0, 0, 0, 0.1),
    0 2px 6px rgba(0, 0, 0, 0.04);
  display: flex;
  flex-direction: column;
  gap: 10px;
  text-align: left;
  animation: clonePopoverIn 130ms cubic-bezier(0.2, 0, 0, 1);
}

:global(body.dark-mode) .clone-popover {
  box-shadow:
    0 16px 36px rgba(0, 0, 0, 0.48),
    0 2px 8px rgba(0, 0, 0, 0.26);
}

@keyframes clonePopoverIn {
  from {
    opacity: 0;
    transform: translateY(-4px) scale(0.985);
  }
  to {
    opacity: 1;
    transform: translateY(0) scale(1);
  }
}

.popover-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}

.popover-title-row {
  display: flex;
  align-items: center;
  gap: 7px;
  min-width: 0;
}

.popover-title {
  font-size: 0.82rem;
  font-weight: 600;
  color: var(--text-main);
}

.popover-count {
  padding: 1px 6px;
  border-radius: 999px;
  font-size: 0.68rem;
  font-weight: 500;
  color: var(--accent-blue);
  background: color-mix(in srgb, var(--accent-blue) 12%, transparent);
}

.popover-clear-btn {
  padding: 2px 6px;
  border: none;
  border-radius: 5px;
  background: transparent;
  color: var(--text-muted);
  font-family: inherit;
  font-size: 0.72rem;
  cursor: pointer;
  transition: color var(--transition-fast), background var(--transition-fast);
}

.popover-clear-btn:hover {
  color: var(--text-main);
  background: var(--surface-1);
}

.clone-task-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
  overflow-y: auto;
  max-height: min(360px, 58vh);
  padding-right: 2px;
}

.clone-task-card {
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding: 9px 10px;
  border-radius: 8px;
  border: 1px solid var(--glass-border-subtle);
  background: var(--surface-1);
}

.task-top-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}

.task-name-wrap {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
  flex: 1;
}

.task-status-dot {
  width: 6px;
  height: 6px;
  border-radius: 50%;
  flex-shrink: 0;
  background: var(--text-muted);
}

.task-status-dot.status-running,
.task-status-dot.status-cancelling {
  background: var(--accent-blue);
}

.task-status-dot.status-completed {
  background: var(--accent-green);
}

.task-status-dot.status-failed {
  background: var(--text-warning);
}

.task-name {
  font-size: 0.8rem;
  font-weight: 600;
  color: var(--text-main);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.task-shallow-tag {
  flex-shrink: 0;
  padding: 1px 5px;
  border-radius: 4px;
  font-size: 0.65rem;
  font-weight: 500;
  color: var(--text-muted);
  background: var(--surface-2);
  border: 1px solid var(--glass-border-subtle);
}

.task-inline-actions {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  flex-shrink: 0;
}

.task-btn {
  height: 23px;
  padding: 0 8px;
  border-radius: 6px;
  border: 1px solid var(--border-color);
  background: transparent;
  color: var(--text-main);
  font-family: inherit;
  font-size: 0.71rem;
  font-weight: 500;
  cursor: pointer;
  transition: background var(--transition-fast), border-color var(--transition-fast), color var(--transition-fast);
  white-space: nowrap;
}

.task-btn:hover:not(:disabled) {
  background: var(--bg-panel);
  border-color: var(--border-strong);
}

.task-btn.primary {
  background: var(--btn-primary-bg);
  border-color: var(--btn-primary-bg);
  color: var(--btn-primary-fg);
}

.task-btn.primary:hover:not(:disabled) {
  background: var(--btn-primary-bg-hover);
  border-color: var(--btn-primary-bg-hover);
}

.task-btn.danger:hover:not(:disabled) {
  color: var(--accent-red);
  border-color: color-mix(in srgb, var(--accent-red) 45%, transparent);
  background: color-mix(in srgb, var(--accent-red) 8%, transparent);
}

.task-btn:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}

.task-cancelling-label {
  font-size: 0.71rem;
  color: var(--text-muted);
}

.task-icon-btn {
  width: 22px;
  height: 22px;
  padding: 0;
  border: none;
  border-radius: 5px;
  background: transparent;
  color: var(--text-muted);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  transition: color var(--transition-fast), background var(--transition-fast);
}

.task-icon-btn:hover:not(:disabled) {
  color: var(--text-main);
  background: var(--surface-2);
}

.task-icon-btn:disabled {
  opacity: 0.4;
  cursor: not-allowed;
}

.task-target-dir {
  font-family: var(--font-mono);
  font-size: 0.69rem;
  color: var(--text-muted);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.task-progress-box {
  display: flex;
  flex-direction: column;
  gap: 5px;
}

.task-track {
  position: relative;
  height: 4px;
  border-radius: 999px;
  background: var(--surface-2);
  overflow: hidden;
}

.task-fill {
  display: block;
  height: 100%;
  border-radius: 999px;
  background: var(--accent-blue);
  transition: width 140ms ease-out;
}

.task-fill.indeterminate {
  position: absolute;
  top: 0;
  left: 0;
  width: 34%;
  animation: cloneIndeterminate 1.25s ease-in-out infinite;
}

@keyframes cloneIndeterminate {
  0% {
    transform: translateX(-110%);
  }
  100% {
    transform: translateX(320%);
  }
}

.task-progress-meta {
  font-family: var(--font-mono);
  font-size: 0.7rem;
  font-variant-numeric: tabular-nums;
  color: var(--text-soft);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.task-error-box {
  margin: 0;
  padding: 6px 8px;
  border-radius: 6px;
  background: color-mix(in srgb, var(--text-warning) 10%, transparent);
  border: 1px solid color-mix(in srgb, var(--text-warning) 28%, transparent);
  color: var(--text-warning);
  font-size: 0.71rem;
  line-height: 1.45;
  word-break: break-word;
  max-height: 76px;
  overflow-y: auto;
}

.task-note {
  margin: 0;
  font-size: 0.71rem;
  color: var(--text-muted);
}

.task-note.success {
  color: var(--accent-green);
}
</style>
