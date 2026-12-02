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
import TitlebarCloneMenu from './TitlebarCloneMenu.vue';
import TitlebarLspMenu from './TitlebarLspMenu.vue';
import TitlebarUpdateMenu from './TitlebarUpdateMenu.vue';
import type { GitRepoSummary, ProjectMeta } from '../../types';

const { t } = useI18n();
const { closeWindow, minimizeWindow, maximizeWindow } = useWindow();

defineProps<{
  sidebarCollapsed: boolean;
  gitSummary?: GitRepoSummary | null;
  gitProjectName?: string | null;
  gitActive?: boolean;
  canInitGit?: boolean;
}>();

const emit = defineEmits<{
  (e: 'toggle-sidebar'): void;
  (e: 'toggle-git'): void;
  (e: 'init-git'): void;
  (e: 'open-project', project: ProjectMeta): void;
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
    <!-- 侧边栏收放与项目 Git 状态微标（仅当前项目对话检测到 Git 仓库时显现） -->
    <div class="header-left-actions">
      <button
        class="sidebar-toggle"
        @click="emit('toggle-sidebar')"
        :title="sidebarCollapsed ? t('app.expandSidebar') : t('app.collapseSidebar')"
      >
        <svg viewBox="0 0 24 24" width="16" height="16" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round">
          <polyline :points="sidebarCollapsed ? '9 18 15 12 9 6' : '15 18 9 12 15 6'"></polyline>
        </svg>
      </button>

      <button
        v-if="gitSummary?.isRepo"
        type="button"
        class="titlebar-git-pill"
        :class="{ active: gitActive, dirty: gitSummary.totalChanges > 0 }"
        :title="
          gitProjectName
            ? t('git.titlebarTooltipWithProject', {
                project: gitProjectName,
                branch: gitSummary.branch,
              })
            : t('git.titlebarTooltip', { branch: gitSummary.branch })
        "
        @click="emit('toggle-git')"
      >
        <svg viewBox="0 0 24 24" width="13" height="13" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <line x1="6" y1="3" x2="6" y2="15"></line>
          <circle cx="18" cy="6" r="3"></circle>
          <circle cx="6" cy="18" r="3"></circle>
          <path d="M18 9a9 9 0 0 1-9 9"></path>
        </svg>
        <span v-if="gitProjectName" class="git-pill-project">{{ gitProjectName }}</span>
        <span v-if="gitProjectName" class="git-pill-sep" aria-hidden="true">/</span>
        <span class="git-pill-branch">{{ gitSummary.branch }}</span>
        <span v-if="gitSummary.totalChanges > 0" class="git-pill-changes">{{ gitSummary.totalChanges }}</span>
        <span v-if="gitSummary.ahead > 0" class="git-pill-sync up">↑{{ gitSummary.ahead }}</span>
        <span v-if="gitSummary.behind > 0" class="git-pill-sync down">↓{{ gitSummary.behind }}</span>
      </button>

      <!-- 绑定了项目目录但尚非 Git 仓库时，在同一位置显示极轻虚线初始化入口 -->
      <button
        v-else-if="canInitGit"
        type="button"
        class="titlebar-git-init-pill"
        :title="t('git.initGitTooltip')"
        @click="emit('init-git')"
      >
        <svg viewBox="0 0 24 24" width="12" height="12" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <line x1="6" y1="3" x2="6" y2="15"></line>
          <circle cx="18" cy="6" r="3"></circle>
          <circle cx="6" cy="18" r="3"></circle>
          <path d="M18 9a9 9 0 0 1-9 9"></path>
        </svg>
        <span>{{ t('git.initGitShort') }}</span>
      </button>
    </div>

    <!-- 相对整个窗口绝对居中，不受左右控件宽度或侧边栏展开状态影响 -->
    <div class="reactor-label" data-tauri-drag-region>
      <span class="label-char" style="--i:0">J</span><span class="label-dot">.</span>
      <span class="label-char" style="--i:1">A</span><span class="label-dot">.</span>
      <span class="label-char" style="--i:2">R</span><span class="label-dot">.</span>
      <span class="label-char" style="--i:3">V</span><span class="label-dot">.</span>
      <span class="label-char" style="--i:4">I</span><span class="label-dot">.</span>
      <span class="label-char" style="--i:5">S</span>
    </div>

    <!-- 右侧区域：后台克隆微标 + 应用更新微标（均在有状态时显现，零布局跳动）+ 标准 Windows 窗口控制按钮 -->
    <div class="header-right-actions">
      <TitlebarLspMenu />
      <TitlebarCloneMenu @open-project="emit('open-project', $event)" />
      <TitlebarUpdateMenu />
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
  </div>
</template>

<style scoped>
.editor-header {
  position: relative;
  z-index: 200;
  height: var(--header-height);
  background: var(--glass-bg);
  border-bottom: 1px solid var(--glass-border);
  display: flex;
  align-items: center;
  padding: 0 0 0 10px;
  user-select: none;
  transition: background var(--transition-normal);
}

.header-left-actions {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  -webkit-app-region: no-drag;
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

.titlebar-git-pill {
  height: 24px;
  padding: 0 9px;
  border-radius: 999px;
  border: 1px solid var(--glass-border-subtle);
  background: var(--surface-1);
  color: var(--text-soft);
  display: inline-flex;
  align-items: center;
  gap: 5px;
  font-size: 0.74rem;
  font-weight: 500;
  cursor: pointer;
  transition: all var(--transition-fast);
  -webkit-app-region: no-drag;
}

.titlebar-git-pill:hover {
  color: var(--text-main);
  border-color: color-mix(in srgb, var(--accent-blue) 40%, transparent);
  background: var(--bg-panel);
}

.titlebar-git-pill.active {
  color: var(--accent-blue);
  border-color: color-mix(in srgb, var(--accent-blue) 45%, transparent);
  background: color-mix(in srgb, var(--accent-blue) 10%, transparent);
}

.git-pill-project {
  font-weight: 600;
  color: var(--text-main);
  max-width: 112px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.git-pill-sep {
  color: var(--text-faint);
  font-size: 0.7rem;
  opacity: 0.7;
}

.git-pill-branch {
  font-family: var(--font-mono);
  font-weight: 600;
  max-width: 110px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.git-pill-changes {
  font-family: var(--font-mono);
  font-size: 0.68rem;
  font-weight: 700;
  padding: 0 5px;
  border-radius: 999px;
  background: rgba(217, 119, 6, 0.16);
  color: #b45309;
}

.git-pill-sync {
  font-family: var(--font-mono);
  font-size: 0.69rem;
  font-weight: 700;
}

.git-pill-sync.up {
  color: #16a34a;
}

.git-pill-sync.down {
  color: #d97706;
}

.titlebar-git-init-pill {
  height: 24px;
  padding: 0 9px;
  border-radius: 999px;
  border: 1px dashed var(--glass-border);
  background: transparent;
  color: var(--text-muted);
  display: inline-flex;
  align-items: center;
  gap: 5px;
  font-size: 0.72rem;
  font-weight: 500;
  cursor: pointer;
  opacity: 0.78;
  transition: all var(--transition-fast);
  -webkit-app-region: no-drag;
}

.titlebar-git-init-pill:hover {
  opacity: 1;
  color: var(--text-main);
  border-color: color-mix(in srgb, var(--accent-blue) 45%, transparent);
  background: var(--surface-1);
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

.header-right-actions {
  margin-left: auto;
  display: flex;
  align-items: center;
  height: 100%;
  -webkit-app-region: no-drag;
}

.window-controls {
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
