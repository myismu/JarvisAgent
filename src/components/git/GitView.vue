<!--
# GitView.vue — Git 可视化整页主视图

对齐 ExtensionHub 的顶部视觉结构：左上角「返回对话」、居中「变更 / 历史」双分页胶囊、
右上角提供远程同步（Fetch / Pull / Push）与刷新操作，并展示冲突告警条。

## Key Exports
- `GitView`: Git 整页视图主组件
-->
<script setup lang="ts">
import { onMounted, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import { useAppViewStore } from '../../stores/appView';
import { useGitStore } from '../../stores/git';
import { showToast } from '../../composables/useToast';
import { extractCommandErrorMessage } from '../../utils/commandError';
import GitChangesTab from './GitChangesTab.vue';
import GitLogTab from './GitLogTab.vue';

const { t } = useI18n();
const appView = useAppViewStore();
const git = useGitStore();

type GitTab = 'changes' | 'log';
// 有未提交改动时默认落在「变更」页，工作区干净时默认落在「历史」页
const activeTab = ref<GitTab>((git.summary?.totalChanges ?? 0) > 0 ? 'changes' : 'log');

onMounted(() => {
  void git.refreshAll();
});

watch(
  () => git.workingDir,
  (dir) => {
    if (dir) {
      void git.refreshAll();
    }
  },
);

async function handleFetch() {
  try {
    const res = await git.fetch();
    showToast(res.message, 'info');
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
  }
}

async function handlePull() {
  try {
    const res = await git.pull();
    showToast(res.message, 'info');
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
  }
}

async function handlePush() {
  try {
    const res = await git.push();
    showToast(res.message, 'info');
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
  }
}
</script>

<template>
  <div class="git-view">
    <header class="git-view-header">
      <div class="header-left">
        <button type="button" class="back-btn" @click="appView.showChat()">
          <svg viewBox="0 0 24 24" width="16" height="16" stroke="currentColor" stroke-width="2" fill="none">
            <polyline points="15 18 9 12 15 6"></polyline>
          </svg>
          <span>{{ t('skillManager.backToChat') }}</span>
        </button>

        <span v-if="git.summary?.branch" class="current-branch-chip" :title="git.summary.repoRoot">
          <svg viewBox="0 0 24 24" width="13" height="13" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round">
            <line x1="6" y1="3" x2="6" y2="15"></line>
            <circle cx="18" cy="6" r="3"></circle>
            <circle cx="6" cy="18" r="3"></circle>
            <path d="M18 9a9 9 0 0 1-9 9"></path>
          </svg>
          <span>{{ git.summary.branch }}</span>
        </span>
      </div>

      <div class="header-center">
        <div class="tab-switcher" role="tablist">
          <button
            type="button"
            class="tab-btn"
            :class="{ active: activeTab === 'changes' }"
            role="tab"
            :aria-selected="activeTab === 'changes'"
            @click="activeTab = 'changes'"
          >
            <span>{{ t('git.tabChanges') }}</span>
            <span v-if="(git.summary?.totalChanges ?? 0) > 0" class="tab-badge">
              {{ git.summary?.totalChanges }}
            </span>
          </button>
          <button
            type="button"
            class="tab-btn"
            :class="{ active: activeTab === 'log' }"
            role="tab"
            :aria-selected="activeTab === 'log'"
            @click="activeTab = 'log'"
          >
            <span>{{ t('git.tabLog') }}</span>
          </button>
        </div>
      </div>

      <div class="header-right">
        <button
          type="button"
          class="sync-btn"
          :disabled="!!git.busyAction || !git.summary?.isRepo"
          :title="t('git.fetchTooltip')"
          @click="handleFetch"
        >
          {{ git.busyAction === 'fetch' ? t('git.syncing') : t('git.fetch') }}
        </button>
        <button
          type="button"
          class="sync-btn"
          :disabled="!!git.busyAction || !git.summary?.isRepo"
          :title="t('git.pullTooltip')"
          @click="handlePull"
        >
          <span>{{ git.busyAction === 'pull' ? t('git.pulling') : t('git.pull') }}</span>
          <span v-if="(git.summary?.behind ?? 0) > 0" class="sync-count down">↓{{ git.summary?.behind }}</span>
        </button>
        <button
          type="button"
          class="sync-btn primary"
          :disabled="!!git.busyAction || !git.summary?.isRepo"
          :title="t('git.pushTooltip')"
          @click="handlePush"
        >
          <span>{{ git.busyAction === 'push' ? t('git.pushing') : t('git.push') }}</span>
          <span v-if="(git.summary?.ahead ?? 0) > 0" class="sync-count up">↑{{ git.summary?.ahead }}</span>
        </button>
        <button
          type="button"
          class="icon-refresh-btn"
          :disabled="git.loadingStatus || git.loadingLog"
          :title="t('git.refresh')"
          @click="git.refreshAll()"
        >
          <svg viewBox="0 0 24 24" width="14" height="14" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round">
            <polyline points="23 4 23 10 17 10"></polyline>
            <path d="M20.49 15a9 9 0 1 1-2.12-9.36L23 10"></path>
          </svg>
        </button>
      </div>
    </header>

    <!-- 合并冲突提示条（不手搓三路编辑器，直接引导回到对话让 Jarvis 协助处理） -->
    <div v-if="(git.summary?.conflictCount ?? 0) > 0" class="conflict-banner">
      <span>{{ t('git.conflictBanner', { count: git.summary?.conflictCount }) }}</span>
      <button type="button" class="banner-btn" @click="appView.showChat()">
        {{ t('git.backToChatForConflict') }}
      </button>
    </div>

    <div v-if="!git.summary?.isRepo" class="git-empty-state">
      {{ t('git.notAGitRepo') }}
    </div>

    <div v-else class="git-view-body">
      <GitChangesTab v-if="activeTab === 'changes'" />
      <GitLogTab v-else />
    </div>
  </div>
</template>

<style scoped>
.git-view {
  display: flex;
  flex-direction: column;
  height: 100%;
  min-height: 0;
  padding: 12px 16px 14px;
  gap: 12px;
  overflow: hidden;
}

.git-view-header {
  display: grid;
  grid-template-columns: 1fr auto 1fr;
  align-items: center;
  gap: 12px;
  flex-shrink: 0;
}

.header-left {
  display: flex;
  align-items: center;
  gap: 10px;
  min-width: 0;
}

.back-btn {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  height: 30px;
  padding: 0 12px;
  border: 1px solid var(--glass-border);
  border-radius: var(--radius-md);
  background: var(--bg-panel);
  color: var(--text-main);
  font-size: 0.82rem;
  cursor: pointer;
}

.back-btn:hover {
  background: var(--bg-hover);
}

.current-branch-chip {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  height: 26px;
  padding: 0 9px;
  border-radius: 999px;
  background: var(--surface-1);
  border: 1px solid var(--glass-border-subtle);
  color: var(--text-main);
  font-family: var(--font-mono);
  font-size: 0.75rem;
  font-weight: 600;
  max-width: 180px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.header-center {
  display: flex;
  justify-content: center;
}

.tab-switcher {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  padding: 3px;
  border-radius: var(--radius-md);
  background: var(--surface-1);
  border: 1px solid var(--glass-border-subtle);
}

.tab-btn {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  height: 28px;
  padding: 0 14px;
  border: none;
  border-radius: calc(var(--radius-md) - 2px);
  background: transparent;
  color: var(--text-muted);
  font-size: 0.82rem;
  font-weight: 500;
  cursor: pointer;
}

.tab-btn.active {
  background: var(--bg-panel);
  color: var(--text-main);
  font-weight: 600;
  box-shadow: 0 1px 2px rgba(0, 0, 0, 0.06);
}

.tab-badge {
  font-family: var(--font-mono);
  font-size: 0.7rem;
  padding: 0 6px;
  border-radius: 999px;
  background: color-mix(in srgb, var(--accent-blue) 14%, transparent);
  color: var(--accent-blue);
}

.header-right {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  gap: 6px;
}

.sync-btn {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  height: 30px;
  padding: 0 11px;
  border: 1px solid var(--glass-border);
  border-radius: var(--radius-md);
  background: var(--bg-panel);
  color: var(--text-main);
  font-size: 0.78rem;
  font-weight: 500;
  cursor: pointer;
}

.sync-btn:hover:not(:disabled) {
  background: var(--bg-hover);
}

.sync-btn.primary {
  border-color: color-mix(in srgb, var(--accent-blue) 45%, transparent);
  color: var(--accent-blue);
}

.sync-btn:disabled,
.icon-refresh-btn:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}

.sync-count {
  font-family: var(--font-mono);
  font-size: 0.72rem;
  font-weight: 700;
}

.sync-count.up { color: #16a34a; }
.sync-count.down { color: #d97706; }

.icon-refresh-btn {
  width: 30px;
  height: 30px;
  border: 1px solid var(--glass-border);
  border-radius: var(--radius-md);
  background: var(--bg-panel);
  color: var(--text-muted);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
}

.icon-refresh-btn:hover:not(:disabled) {
  color: var(--text-main);
  background: var(--bg-hover);
}

.conflict-banner {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 8px 12px;
  border-radius: var(--radius-md);
  background: rgba(220, 38, 38, 0.1);
  border: 1px solid rgba(220, 38, 38, 0.3);
  color: #b91c1c;
  font-size: 0.8rem;
  flex-shrink: 0;
}

.banner-btn {
  border: 1px solid rgba(220, 38, 38, 0.4);
  background: var(--bg-panel);
  color: #b91c1c;
  border-radius: var(--radius-sm);
  padding: 3px 10px;
  font-size: 0.76rem;
  cursor: pointer;
}

.git-view-body {
  flex: 1;
  min-height: 0;
  display: flex;
}

.git-empty-state {
  flex: 1;
  display: flex;
  align-items: center;
  justify-content: center;
  color: var(--text-muted);
  font-size: 0.88rem;
}
</style>
