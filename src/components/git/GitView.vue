<!--
# GitView.vue — Git 可视化整页主视图

对齐 ExtensionHub 的顶部视觉结构：左上角「返回对话」、居中「变更 / 历史」双分页胶囊、
右上角提供远程同步（Fetch / Pull / Push）与刷新操作，并展示冲突告警条。

## Key Exports
- `GitView`: Git 整页视图主组件
-->
<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import { useAppViewStore } from '../../stores/appView';
import { useGitStore } from '../../stores/git';
import { showToast } from '../../composables/useToast';
import { extractCommandErrorMessage } from '../../utils/commandError';
import ConfirmModal from '../common/ConfirmModal.vue';
import GitChangesTab from './GitChangesTab.vue';
import GitIdentityModal from './GitIdentityModal.vue';
import GitLogTab from './GitLogTab.vue';
import GitPublishModal from './GitPublishModal.vue';

const { t } = useI18n();
const appView = useAppViewStore();
const git = useGitStore();

type GitTab = 'changes' | 'log';
// 有未提交改动时默认落在「变更」页，工作区干净时默认落在「历史」页
const activeTab = ref<GitTab>((git.summary?.totalChanges ?? 0) > 0 ? 'changes' : 'log');
const showPushConfirm = ref(false);
const showPublishModal = ref(false);

/** 纯本地仓库尚未配置任何远程时展示「发布到 GitHub」入口 */
const canPublishToGitHub = computed(
  () =>
    Boolean(git.summary?.isRepo) &&
    !git.summary?.hasRemote &&
    !git.summary?.isUnborn &&
    !git.summary?.detached &&
    !git.busyAction,
);

/** 格式化当前生效身份的作用域标签（用于顶栏身份按钮悬停提示） */
const identityScopeText = computed(() => {
  const id = git.identity;
  if (!id?.configured) return '';
  if (id.nameScope && id.nameScope === id.emailScope) {
    if (id.nameScope === 'local') return t('git.identityScopeLocalShort');
    if (id.nameScope === 'global') return t('git.identityScopeGlobalShort');
    if (id.nameScope === 'system') return t('git.identityScopeSystemShort');
  }
  return t('git.identityScopeMixedShort');
});

const identityTooltip = computed(() => {
  const id = git.identity;
  if (id?.configured) {
    return t('git.identityBtnTooltipConfigured', {
      name: id.name,
      email: id.email,
      scope: identityScopeText.value,
    });
  }
  return t('git.identityBtnTooltipUnconfigured');
});

/** 已绑定上游且本地领先 0 条时禁推防误触；尚未绑定上游的新分支且有提交时允许首次推送 */
const canPush = computed(() => {
  const s = git.summary;
  if (!s?.isRepo || s.detached || git.busyAction) return false;
  if (s.upstream) {
    return s.ahead > 0;
  }
  return git.commits.length > 0;
});

/** 推送确认弹窗主描述：展示分支流向与待推送提交数 */
const pushConfirmMessage = computed(() => {
  const s = git.summary;
  if (!s) return '';
  if (s.upstream) {
    return t('git.pushConfirmWithUpstream', {
      branch: s.branch,
      upstream: s.upstream,
      count: s.ahead,
    });
  }
  return t('git.pushConfirmFirstTime', { branch: s.branch });
});

/** 推送确认弹窗预览清单：列出前 5 条即将上传至远程的本地提交摘要 */
const pushPreviewText = computed(() => {
  const ahead = git.summary?.ahead ?? 0;
  if (ahead <= 0 || git.commits.length === 0) return '';
  const previewCount = Math.min(ahead, 5);
  const lines = git.commits
    .slice(0, previewCount)
    .map((c) => `${c.shortHash}  ${c.subject}`);
  if (ahead > previewCount) {
    lines.push(t('git.pushPreviewMore', { count: ahead - previewCount }));
  }
  return lines.join('\n');
});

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

async function confirmPush() {
  try {
    const res = await git.push();
    showToast(res.message, 'info');
    showPushConfirm.value = false;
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

        <span
          v-if="git.summary?.branch"
          class="current-branch-chip"
          :class="{ unborn: git.summary.isUnborn }"
          :title="
            git.summary.isUnborn
              ? t('git.unbornBranchChipTooltip', { root: git.summary.repoRoot })
              : git.summary.repoRoot
          "
        >
          <svg viewBox="0 0 24 24" width="13" height="13" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round">
            <line x1="6" y1="3" x2="6" y2="15"></line>
            <circle cx="18" cy="6" r="3"></circle>
            <circle cx="6" cy="18" r="3"></circle>
            <path d="M18 9a9 9 0 0 1-9 9"></path>
          </svg>
          <span class="chip-branch-name">{{ git.summary.branch }}</span>
          <span v-if="git.summary.isUnborn" class="chip-unborn-tag">{{ t('git.unbornBadge') }}</span>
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
          v-if="git.summary?.isRepo"
          type="button"
          class="sync-btn identity-btn"
          :class="{ warn: git.identity !== null && !git.identity.configured }"
          :disabled="!!git.busyAction"
          :title="identityTooltip"
          @click="git.openIdentityModal('manage')"
        >
          <span
            v-if="git.identity !== null && !git.identity.configured"
            class="identity-status-dot"
            aria-hidden="true"
          ></span>
          <svg v-else viewBox="0 0 24 24" width="13" height="13" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="M20 21v-2a4 4 0 0 0-4-4H8a4 4 0 0 0-4 4v2"></path>
            <circle cx="12" cy="7" r="4"></circle>
          </svg>
          <span class="identity-btn-label">
            {{
              git.identity?.configured
                ? git.identity.name
                : t('git.identityBtnUnconfigured')
            }}
          </span>
        </button>
        <button
          v-if="git.summary?.isRepo && !git.summary.hasRemote"
          type="button"
          class="sync-btn primary publish-gh-btn"
          :disabled="!canPublishToGitHub"
          :title="
            git.summary.isUnborn
              ? t('github.publishDisabledUnborn')
              : t('github.publishBtnTooltip')
          "
          @click="showPublishModal = true"
        >
          <svg viewBox="0 0 24 24" width="13" height="13" fill="currentColor" aria-hidden="true">
            <path d="M12 2C6.477 2 2 6.484 2 12.017c0 4.425 2.865 8.18 6.839 9.504.5.092.682-.217.682-.483 0-.237-.008-.868-.013-1.703-2.782.605-3.369-1.343-3.369-1.343-.454-1.158-1.11-1.466-1.11-1.466-.908-.62.069-.608.069-.608 1.003.07 1.53 1.032 1.53 1.032.892 1.53 2.341 1.088 2.91.832.092-.647.35-1.088.636-1.338-2.22-.253-4.555-1.113-4.555-4.951 0-1.093.39-1.988 1.029-2.688-.103-.253-.446-1.272.098-2.65 0 0 .84-.27 2.75 1.026A9.564 9.564 0 0 1 12 6.844a9.59 9.59 0 0 1 2.504.337c1.909-1.296 2.747-1.027 2.747-1.027.546 1.379.202 2.398.1 2.651.64.7 1.028 1.595 1.028 2.688 0 3.848-2.339 4.695-4.566 4.943.359.309.678.92.678 1.855 0 1.338-.012 2.419-.012 2.747 0 .268.18.58.688.482A10.02 10.02 0 0 0 22 12.017C22 6.484 17.522 2 12 2Z" />
          </svg>
          <span>{{ t('github.publishBtnShort') }}</span>
        </button>
        <template v-else>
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
            :disabled="!canPush"
            :title="canPush ? t('git.pushTooltip') : t('git.nothingToPush')"
            @click="showPushConfirm = true"
          >
            <span>{{ git.busyAction === 'push' ? t('git.pushing') : t('git.push') }}</span>
            <span v-if="(git.summary?.ahead ?? 0) > 0" class="sync-count up">↑{{ git.summary?.ahead }}</span>
          </button>
        </template>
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
      <GitLogTab v-else @go-changes="activeTab = 'changes'" />
    </div>

    <ConfirmModal
      :open="showPushConfirm"
      :title="t('git.pushConfirmTitle')"
      :message="pushConfirmMessage"
      :warning="pushPreviewText"
      :confirm-text="t('git.pushConfirmBtn')"
      :cancel-text="t('settings.actions.cancel')"
      :loading="git.busyAction === 'push'"
      @cancel="showPushConfirm = false"
      @confirm="confirmPush"
    />

    <GitIdentityModal />
    <GitPublishModal :open="showPublishModal" @close="showPublishModal = false" />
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
  max-width: 240px;
  overflow: hidden;
  white-space: nowrap;
}

.current-branch-chip.unborn {
  border-style: dashed;
  border-color: rgba(217, 119, 6, 0.45);
}

.chip-branch-name {
  overflow: hidden;
  text-overflow: ellipsis;
}

.chip-unborn-tag {
  font-family: inherit;
  font-size: 0.65rem;
  font-weight: 600;
  padding: 0 5px;
  border-radius: 999px;
  background: rgba(217, 119, 6, 0.14);
  color: #b45309;
  flex-shrink: 0;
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

.identity-btn.warn {
  border-color: rgba(217, 119, 6, 0.45);
  background: rgba(217, 119, 6, 0.08);
  color: #b45309;
}

.identity-status-dot {
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: #d97706;
  flex-shrink: 0;
}

.identity-btn-label {
  max-width: 96px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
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
