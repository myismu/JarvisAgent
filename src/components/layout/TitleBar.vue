<!--
# TitleBar.vue — 自定义应用标题栏

提供左侧侧边栏折叠入口、相对整个窗口绝对居中的 `J.A.R.V.I.S` 标识，
以及右侧标准 Windows 风格窗口控制按钮（最小化 / 最大化或还原 / 关闭）。
-->
<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref } from 'vue';
import { useI18n } from 'vue-i18n';
import { getCurrentWindow } from '@tauri-apps/api/window';
import type { UnlistenFn } from '@tauri-apps/api/event';
import { useWindow } from '../../composables/useWindow';

const { t } = useI18n();
const { closeWindow, minimizeWindow, maximizeWindow } = useWindow();

defineProps<{
  sidebarCollapsed: boolean;
}>();

const emit = defineEmits<{
  (e: 'toggle-sidebar'): void;
}>();

const isMaximized = ref(false);
let unlistenResized: UnlistenFn | null = null;

async function syncMaximizedState() {
  try {
    isMaximized.value = await getCurrentWindow().isMaximized();
  } catch {
    // 非 Tauri 预览/测试环境静默忽略
  }
}

async function handleMaximizeClick() {
  await maximizeWindow();
  await syncMaximizedState();
}

onMounted(async () => {
  await syncMaximizedState();
  try {
    unlistenResized = await getCurrentWindow().onResized(() => {
      void syncMaximizedState();
    });
  } catch {
    // 非 Tauri 预览/测试环境静默忽略
  }
});

onBeforeUnmount(() => {
  unlistenResized?.();
  unlistenResized = null;
});
</script>

<template>
  <div class="editor-header" data-tauri-drag-region>
    <!-- 侧边栏收放属于全局窗口层，与窗口控制同层；不放进会话工具栏 -->
    <button
      class="sidebar-toggle"
      @click="emit('toggle-sidebar')"
      :title="sidebarCollapsed ? t('app.expandSidebar') : t('app.collapseSidebar')"
    >
      <svg viewBox="0 0 24 24" width="16" height="16" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round">
        <polyline :points="sidebarCollapsed ? '9 18 15 12 9 6' : '15 18 9 12 15 6'"></polyline>
      </svg>
    </button>

    <!-- 相对整个窗口绝对居中，不受左右控件宽度或侧边栏展开状态影响 -->
    <div class="reactor-label" data-tauri-drag-region>
      <span class="label-char" style="--i:0">J</span><span class="label-dot">.</span>
      <span class="label-char" style="--i:1">A</span><span class="label-dot">.</span>
      <span class="label-char" style="--i:2">R</span><span class="label-dot">.</span>
      <span class="label-char" style="--i:3">V</span><span class="label-dot">.</span>
      <span class="label-char" style="--i:4">I</span><span class="label-dot">.</span>
      <span class="label-char" style="--i:5">S</span>
    </div>

    <!-- 标准 Windows 右侧窗口控制按钮：贴紧右上角，符合桌面端操作习惯 -->
    <div class="window-controls">
      <button
        type="button"
        class="win-btn minimize"
        aria-label="最小化"
        title="最小化"
        @click="minimizeWindow"
      >
        <svg viewBox="0 0 10 10" width="10" height="10" aria-hidden="true">
          <path d="M0 5h10" stroke="currentColor" stroke-width="1" fill="none" />
        </svg>
      </button>
      <button
        type="button"
        class="win-btn maximize"
        :aria-label="isMaximized ? '向下还原' : '最大化'"
        :title="isMaximized ? '向下还原' : '最大化'"
        @click="handleMaximizeClick"
      >
        <svg v-if="isMaximized" viewBox="0 0 10 10" width="10" height="10" aria-hidden="true">
          <path d="M2.5 2.5V0.5h7v7h-2" stroke="currentColor" stroke-width="1" fill="none" />
          <rect x="0.5" y="2.5" width="7" height="7" stroke="currentColor" stroke-width="1" fill="none" />
        </svg>
        <svg v-else viewBox="0 0 10 10" width="10" height="10" aria-hidden="true">
          <rect x="0.5" y="0.5" width="9" height="9" stroke="currentColor" stroke-width="1" fill="none" />
        </svg>
      </button>
      <button
        type="button"
        class="win-btn close"
        aria-label="关闭"
        title="关闭"
        @click="closeWindow"
      >
        <svg viewBox="0 0 10 10" width="10" height="10" aria-hidden="true">
          <path d="M1 1l8 8M9 1l-8 8" stroke="currentColor" stroke-width="1.1" fill="none" />
        </svg>
      </button>
    </div>
  </div>
</template>

<style scoped>
.editor-header {
  position: relative;
  height: var(--header-height);
  background: var(--glass-bg);
  border-bottom: 1px solid var(--glass-border);
  display: flex;
  align-items: center;
  padding: 0 0 0 10px;
  user-select: none;
  transition: background var(--transition-normal);
}

/* 侧边栏收放：全局窗口层控件（与会话工具栏同一行的“沙箱徽标”等不同层） */
.sidebar-toggle {
  background: transparent;
  border: 1px solid transparent;
  color: var(--text-muted);
  cursor: pointer;
  padding: 4px 8px;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  border-radius: var(--radius-md);
  transition: all var(--transition-fast);
  -webkit-app-region: no-drag;
}
.sidebar-toggle:hover {
  color: var(--accent-blue);
  background: var(--glass-bg-light);
  border-color: var(--glass-border-subtle);
}

.reactor-label {
  position: absolute;
  top: 50%;
  left: 50%;
  transform: translate(-50%, -50%);
  display: inline-flex;
  align-items: center;
  gap: 0;
  line-height: 1;
  font-size: 0.85rem;
  font-weight: 600;
  color: var(--text-soft);
  letter-spacing: 0.02em;
  pointer-events: none;
}

.label-char {
  display: inline-block;
  animation: charPulse 3s ease-in-out infinite;
  animation-delay: calc(var(--i) * 0.2s);
}
.label-dot {
  display: inline-block;
  opacity: 0.4;
  font-size: 0.7em;
  margin: 0 1px;
}
@keyframes charPulse {
  0%, 100% { opacity: 0.7; }
  50% { opacity: 1; }
}

.window-controls {
  margin-left: auto;
  display: flex;
  align-items: stretch;
  height: 100%;
  -webkit-app-region: no-drag;
}

.win-btn {
  width: 46px;
  height: 100%;
  border: 0;
  padding: 0;
  margin: 0;
  background: transparent;
  color: var(--text-soft);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  transition: background-color 0.12s ease, color 0.12s ease;
  -webkit-app-region: no-drag;
}

.win-btn:hover {
  background-color: color-mix(in srgb, var(--text-main) 8%, transparent);
  color: var(--text-main);
}

.win-btn:active {
  background-color: color-mix(in srgb, var(--text-main) 14%, transparent);
}

.win-btn.close:hover {
  background-color: #e81123;
  color: #ffffff;
}

.win-btn.close:active {
  background-color: #c50f1f;
  color: #ffffff;
}
</style>
