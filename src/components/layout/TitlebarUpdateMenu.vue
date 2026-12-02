<!--
# TitlebarUpdateMenu.vue — 标题栏右上角应用更新微标与下拉小面板

将应用更新提示收口到标题栏右侧（最小化按钮旁）的紧凑胶囊微标，彻底消除通栏横幅导致的
页面整体下移（Layout Shift）。点击微标展开紧凑浮层，展示版本变更、下载进度、失败原因与操作选项。

## Key Exports
- 默认导出组件：标题栏更新微标与下拉小面板

## Dependencies
- Internal: `@/composables/useUpdater`
- External: `vue`, `vue-i18n`

## Constraints
- 状态全部来自 `useUpdater` 单例；「安装并重启」统一走 `updater.requestInstall()`，
  保留运行中任务的二次确认弹窗保护（由 `UpdatePrompt` 渲染）
- 微标与弹层均需声明 `-webkit-app-region: no-drag`，避免拦截窗口标题栏拖拽
-->
<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import { useUpdater } from '../../composables/useUpdater';

const { t } = useI18n();
const updater = useUpdater();

const open = ref(false);
const rootRef = ref<HTMLElement | null>(null);

const version = computed(() => updater.update.value?.version ?? '');
const currentVersion = computed(() => updater.currentVersion.value);
const phase = computed(() => updater.phase.value);
const hasError = computed(() => !!updater.error.value && updater.error.value !== 'dev');

const versionRangeText = computed(() => {
  if (!version.value) return '';
  return currentVersion.value ? `v${currentVersion.value} -> v${version.value}` : `v${version.value}`;
});

/** 标题栏紧凑微标文案：按更新阶段与错误态简洁呈现 */
const pillText = computed(() => {
  if (hasError.value) return t('update.pill.error');
  if (phase.value === 'downloading') {
    return updater.progress.value >= 0
      ? t('update.pill.downloading', { percent: updater.progress.value })
      : t('update.pill.downloadingUnknown');
  }
  if (phase.value === 'ready') return t('update.pill.ready');
  if (phase.value === 'installing') return t('update.pill.installing');
  return t('update.pill.available', { version: version.value });
});

/** 标题栏微标语义样式类 */
const pillStateClass = computed(() => {
  if (hasError.value) return 'is-error';
  if (phase.value === 'ready') return 'is-ready';
  if (phase.value === 'downloading' || phase.value === 'installing') return 'is-progress';
  return 'is-available';
});

/** 弹层顶部标题 */
const popoverTitle = computed(() => {
  if (hasError.value) return t('update.pill.error');
  if (phase.value === 'downloading') return t('update.banner.downloading', { version: version.value });
  if (phase.value === 'ready') return t('update.banner.ready', { version: version.value });
  if (phase.value === 'installing') return t('update.banner.installing');
  return t('update.banner.available', { version: version.value });
});

const progressText = computed(() =>
  updater.progress.value >= 0
    ? t('settings.about.downloading', { percent: updater.progress.value })
    : t('settings.about.downloadingUnknown'),
);

const barWidth = computed(() => (updater.progress.value < 0 ? 18 : updater.progress.value));

function togglePopover() {
  open.value = !open.value;
}

function handleOpenDetails() {
  open.value = false;
  updater.showModal();
}

function handleInstall() {
  open.value = false;
  updater.requestInstall();
}

function handleDismiss() {
  open.value = false;
  updater.dismiss();
}

function handleSkipVersion() {
  open.value = false;
  updater.skipVersion();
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
  () => updater.bannerVisible.value,
  (visible) => {
    if (!visible) open.value = false;
  },
);

onMounted(() => {
  window.addEventListener('mousedown', handleOutsidePointer);
  window.addEventListener('keydown', handleKeydown);
});

onBeforeUnmount(() => {
  window.removeEventListener('mousedown', handleOutsidePointer);
  window.removeEventListener('keydown', handleKeydown);
});
</script>

<template>
  <div v-if="updater.bannerVisible.value" ref="rootRef" class="titlebar-update-wrap">
    <!-- 标题栏右侧紧凑胶囊微标：与左侧 Git 状态胶囊同高对称，零布局跳动 -->
    <button
      type="button"
      class="update-pill"
      :class="[pillStateClass, { open }]"
      :aria-expanded="open"
      aria-haspopup="dialog"
      :title="popoverTitle"
      @click="togglePopover"
    >
      <svg
        v-if="phase === 'installing'"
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
      <svg
        v-else-if="phase === 'downloading'"
        class="pill-download-icon"
        viewBox="0 0 24 24"
        width="12"
        height="12"
        fill="none"
        stroke="currentColor"
        stroke-width="2.1"
        stroke-linecap="round"
        stroke-linejoin="round"
        aria-hidden="true"
      >
        <path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4" />
        <polyline points="7 10 12 15 17 10" />
        <line x1="12" y1="15" x2="12" y2="3" />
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

    <!-- 点击后展开的紧凑浮层小面板 -->
    <div v-if="open" class="update-popover" role="dialog" :aria-label="popoverTitle">
      <div class="popover-head">
        <div class="popover-title-row">
          <span class="popover-dot" :class="pillStateClass" aria-hidden="true" />
          <span class="popover-title">{{ popoverTitle }}</span>
        </div>
        <span v-if="versionRangeText" class="popover-version">{{ versionRangeText }}</span>
      </div>

      <div class="popover-body">
        <p v-if="hasError" class="popover-error">
          {{ t('settings.about.updateError', { error: updater.error.value }) }}
        </p>

        <template v-else-if="phase === 'downloading'">
          <div class="popover-progress-row">
            <span class="popover-track">
              <span class="popover-fill" :style="{ width: `${barWidth}%` }" />
            </span>
            <span class="popover-percent">{{ progressText }}</span>
          </div>
          <p class="popover-hint">{{ t('update.popover.downloadingHint') }}</p>
        </template>

        <p v-else-if="phase === 'ready'" class="popover-hint">
          {{ t('update.readyHint') }}
        </p>

        <p v-else-if="phase === 'installing'" class="popover-hint">
          {{ t('update.banner.installing') }}
        </p>

        <p v-else class="popover-hint">
          {{ t('update.popover.availableHint') }}
        </p>
      </div>

      <!-- 主操作按钮区 -->
      <div v-if="phase !== 'installing'" class="popover-actions">
        <template v-if="phase === 'available'">
          <button type="button" class="popover-btn primary" @click="updater.download">
            {{ hasError ? t('update.banner.retry') : t('update.banner.download') }}
          </button>
          <button type="button" class="popover-btn" @click="handleOpenDetails">
            {{ t('update.banner.details') }}
          </button>
        </template>

        <template v-else-if="phase === 'downloading'">
          <button type="button" class="popover-btn full" @click="handleOpenDetails">
            {{ t('update.banner.details') }}
          </button>
        </template>

        <template v-else-if="phase === 'ready'">
          <button type="button" class="popover-btn primary" @click="handleInstall">
            {{ hasError ? t('update.banner.retry') : t('update.banner.install') }}
          </button>
          <button type="button" class="popover-btn" @click="handleOpenDetails">
            {{ t('update.banner.details') }}
          </button>
        </template>
      </div>

      <!-- 底部低干扰次级操作（忽略本次 / 跳过此版本 / 稍后） -->
      <div v-if="phase === 'available' || phase === 'ready'" class="popover-footer">
        <template v-if="phase === 'available'">
          <button type="button" class="popover-link" @click="handleDismiss">
            {{ t('update.banner.dismiss') }}
          </button>
          <button type="button" class="popover-link" @click="handleSkipVersion">
            {{ t('update.banner.skip') }}
          </button>
        </template>
        <template v-else-if="phase === 'ready'">
          <button type="button" class="popover-link" @click="handleDismiss">
            {{ t('update.banner.later') }}
          </button>
        </template>
      </div>
    </div>
  </div>
</template>

<style scoped>
.titlebar-update-wrap {
  position: relative;
  display: inline-flex;
  align-items: center;
  margin-right: 6px;
  -webkit-app-region: no-drag;
}

/* 与左侧 .titlebar-git-pill 保持同高（24px）与圆角胶囊体系，左右平衡 */
.update-pill {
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

.update-pill:hover,
.update-pill.open {
  color: var(--text-main);
  background: var(--bg-panel);
  border-color: var(--border-strong);
}

.update-pill.is-ready {
  color: var(--accent-green);
  background: color-mix(in srgb, var(--accent-green) 9%, transparent);
  border-color: color-mix(in srgb, var(--accent-green) 32%, transparent);
}

.update-pill.is-ready:hover,
.update-pill.is-ready.open {
  background: color-mix(in srgb, var(--accent-green) 14%, transparent);
  border-color: color-mix(in srgb, var(--accent-green) 48%, transparent);
}

.update-pill.is-error {
  color: var(--text-warning);
  background: color-mix(in srgb, var(--text-warning) 10%, transparent);
  border-color: color-mix(in srgb, var(--text-warning) 35%, transparent);
}

.update-pill.is-progress {
  color: var(--accent-blue);
  background: color-mix(in srgb, var(--accent-blue) 8%, transparent);
  border-color: color-mix(in srgb, var(--accent-blue) 30%, transparent);
}

.pill-dot {
  width: 6px;
  height: 6px;
  border-radius: 50%;
  flex-shrink: 0;
  background: var(--accent-blue);
}

.update-pill.is-ready .pill-dot {
  background: var(--accent-green);
}

.update-pill.is-error .pill-dot {
  background: var(--text-warning);
}

.pill-download-icon {
  flex-shrink: 0;
  color: var(--accent-blue);
}

.pill-spinner {
  flex-shrink: 0;
  color: var(--accent-blue);
  animation: updateSpin 0.9s linear infinite;
}

@keyframes updateSpin {
  100% {
    transform: rotate(360deg);
  }
}

.pill-label {
  white-space: nowrap;
  font-variant-numeric: tabular-nums;
}

.pill-caret {
  color: var(--text-faint);
  flex-shrink: 0;
  transition: transform var(--transition-fast), color var(--transition-fast);
}

.update-pill:hover .pill-caret,
.update-pill.open .pill-caret {
  color: currentColor;
}

.pill-caret.open {
  transform: rotate(180deg);
}

/* ── 紧凑下拉小面板（对齐全站 Codex 11px 实心卡片口径） ── */
.update-popover {
  position: absolute;
  top: calc(100% + 7px);
  right: 0;
  z-index: 220;
  width: 288px;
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
  animation: updatePopoverIn 130ms cubic-bezier(0.2, 0, 0, 1);
}

:global(body.dark-mode) .update-popover {
  box-shadow:
    0 16px 36px rgba(0, 0, 0, 0.48),
    0 2px 8px rgba(0, 0, 0, 0.26);
}

@keyframes updatePopoverIn {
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
  flex-direction: column;
  gap: 3px;
}

.popover-title-row {
  display: flex;
  align-items: center;
  gap: 6px;
}

.popover-dot {
  width: 7px;
  height: 7px;
  border-radius: 50%;
  flex-shrink: 0;
  background: var(--accent-blue);
}

.popover-dot.is-ready {
  background: var(--accent-green);
}

.popover-dot.is-error {
  background: var(--text-warning);
}

.popover-title {
  font-size: 0.82rem;
  font-weight: 600;
  color: var(--text-main);
  line-height: 1.3;
}

.popover-version {
  font-family: var(--font-mono);
  font-size: 0.71rem;
  color: var(--text-muted);
  padding-left: 13px;
}

.popover-body {
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.popover-hint {
  margin: 0;
  font-size: 0.75rem;
  line-height: 1.5;
  color: var(--text-muted);
}

.popover-error {
  margin: 0;
  padding: 7px 9px;
  border-radius: 7px;
  background: color-mix(in srgb, var(--text-warning) 10%, transparent);
  border: 1px solid color-mix(in srgb, var(--text-warning) 28%, transparent);
  color: var(--text-warning);
  font-size: 0.73rem;
  line-height: 1.45;
  word-break: break-word;
}

.popover-progress-row {
  display: flex;
  align-items: center;
  gap: 8px;
}

.popover-track {
  flex: 1;
  height: 4px;
  border-radius: 999px;
  background: var(--surface-2);
  overflow: hidden;
}

.popover-fill {
  display: block;
  height: 100%;
  border-radius: 999px;
  background: var(--accent-blue);
  transition: width var(--transition-fast);
}

.popover-percent {
  flex-shrink: 0;
  font-family: var(--font-mono);
  font-size: 0.72rem;
  font-variant-numeric: tabular-nums;
  color: var(--text-soft);
}

.popover-actions {
  display: flex;
  align-items: center;
  gap: 6px;
}

.popover-btn {
  flex: 1;
  height: 29px;
  padding: 0 10px;
  border-radius: 7px;
  border: 1px solid var(--border-color);
  background: transparent;
  color: var(--text-main);
  font-family: inherit;
  font-size: 0.76rem;
  font-weight: 500;
  cursor: pointer;
  transition: background var(--transition-fast), border-color var(--transition-fast);
  white-space: nowrap;
}

.popover-btn:hover {
  background: var(--surface-1);
  border-color: var(--border-strong);
}

.popover-btn.primary {
  background: var(--btn-primary-bg);
  border-color: var(--btn-primary-bg);
  color: var(--btn-primary-fg);
}

.popover-btn.primary:hover {
  background: var(--btn-primary-bg-hover);
  border-color: var(--btn-primary-bg-hover);
}

.popover-btn.full {
  width: 100%;
}

.popover-footer {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  gap: 10px;
  padding-top: 8px;
  border-top: 1px solid var(--glass-border-subtle);
}

.popover-link {
  padding: 2px 4px;
  border: none;
  border-radius: 5px;
  background: transparent;
  color: var(--text-muted);
  font-family: inherit;
  font-size: 0.73rem;
  cursor: pointer;
  transition: color var(--transition-fast), background var(--transition-fast);
}

.popover-link:hover {
  color: var(--text-main);
  background: var(--surface-1);
}
</style>
