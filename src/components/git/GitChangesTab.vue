<!--
# GitChangesTab.vue — Git 工作区变更检查与提交页

左栏展示已暂存 / 未暂存文件列表与提交输入区（支持单文件暂存/取消暂存、放弃修改确认、
全部暂存、UTF-8 多行提交），右栏联动渲染选中文件的 Diff。

## Key Exports
- `GitChangesTab`: 工作区变更分页组件
-->
<script setup lang="ts">
import { computed, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import { useGitStore } from '../../stores/git';
import { showToast } from '../../composables/useToast';
import { extractCommandErrorCode, extractCommandErrorMessage } from '../../utils/commandError';
import ConfirmModal from '../common/ConfirmModal.vue';
import GitDiffViewer from './GitDiffViewer.vue';
import type { GitDiffResponse, GitFileChange } from '../../types';

const { t } = useI18n();
const git = useGitStore();

const commitMessage = ref('');
const selectedKey = ref<string | null>(null);
const selectedFile = ref<{ file: GitFileChange; stagedView: boolean } | null>(null);
const currentDiff = ref<GitDiffResponse | null>(null);
const diffLoading = ref(false);
const discardTarget = ref<GitFileChange | null>(null);

const stagedFiles = computed(() => git.files.filter((f) => f.staged));
const unstagedFiles = computed(() =>
  git.files.filter((f) => f.unstaged || f.untracked || f.conflicted),
);

const canCommit = computed(
  () =>
    commitMessage.value.trim().length > 0 &&
    git.files.length > 0 &&
    (git.summary?.conflictCount ?? 0) === 0 &&
    !git.busyAction,
);

const itemKey = (path: string, stagedView: boolean) => `${stagedView ? 'S' : 'U'}:${path}`;

async function selectFile(file: GitFileChange, stagedView: boolean) {
  selectedKey.value = itemKey(file.path, stagedView);
  selectedFile.value = { file, stagedView };
  diffLoading.value = true;
  try {
    currentDiff.value = await git.fetchWorkingDiff(file.path, stagedView, file.untracked);
  } catch (err) {
    currentDiff.value = null;
    showToast(extractCommandErrorMessage(err), 'error');
  } finally {
    diffLoading.value = false;
  }
}

// 文件列表刷新时自动保持或回退首项选中，避免展示已不存在的旧 Diff
watch(
  () => git.files,
  (nextFiles) => {
    if (nextFiles.length === 0) {
      selectedKey.value = null;
      selectedFile.value = null;
      currentDiff.value = null;
      return;
    }
    if (selectedFile.value) {
      const { file, stagedView } = selectedFile.value;
      const stillThere = nextFiles.find(
        (f) => f.path === file.path && (stagedView ? f.staged : f.unstaged || f.untracked || f.conflicted),
      );
      if (stillThere) {
        void selectFile(stillThere, stagedView);
        return;
      }
    }
    const firstStaged = stagedFiles.value[0];
    if (firstStaged) {
      void selectFile(firstStaged, true);
    } else if (unstagedFiles.value[0]) {
      void selectFile(unstagedFiles.value[0], false);
    }
  },
  { immediate: true },
);

async function handleStageOne(file: GitFileChange) {
  try {
    await git.stageFiles([file.path]);
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
  }
}

async function handleUnstageOne(file: GitFileChange) {
  try {
    await git.unstageFiles([file.path]);
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
  }
}

async function handleStageAll() {
  try {
    await git.stageAll();
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
  }
}

async function handleUnstageAll() {
  try {
    await git.unstageAll();
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
  }
}

async function confirmDiscard() {
  const target = discardTarget.value;
  if (!target) return;
  try {
    const res = await git.discardFile(target.path, target.untracked);
    showToast(res.message, 'info');
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
  } finally {
    discardTarget.value = null;
  }
}

/** 实际执行提交：若尚无已暂存文件则自动先暂存全部，随后提交并处理后端配置兜底 */
async function executeCommit() {
  if (!canCommit.value) return;
  try {
    if (stagedFiles.value.length === 0) {
      await git.stageAll();
    }
    const res = await git.commit(commitMessage.value);
    commitMessage.value = '';
    showToast(res.message, 'info');
  } catch (err) {
    // 兜底：若用户在外部清空了 Git 身份配置，后端返回 CONFIG_ERROR 时自动唤起配置弹窗并续接提交
    if (extractCommandErrorCode(err) === 'CONFIG_ERROR') {
      const latest = await git.refreshIdentity();
      if (!latest?.configured) {
        git.openIdentityModal('commit', executeCommit);
        return;
      }
    }
    showToast(extractCommandErrorMessage(err), 'error');
  }
}

/** 点击提交：前置确认 Git 提交者身份已就绪，未配置时弹窗引导并在保存后自动续接 */
async function handleCommit() {
  if (!canCommit.value) return;
  const ready = await git.ensureIdentityForAction('commit', executeCommit);
  if (!ready) return;
  await executeCommit();
}

function handleCommitKeydown(e: KeyboardEvent) {
  if ((e.ctrlKey || e.metaKey) && e.key === 'Enter') {
    e.preventDefault();
    void handleCommit();
  }
}

function fileDir(path: string): string {
  const idx = path.lastIndexOf('/');
  return idx > 0 ? path.slice(0, idx) : '';
}

function fileBase(path: string): string {
  const idx = path.lastIndexOf('/');
  return idx >= 0 ? path.slice(idx + 1) : path;
}
</script>

<template>
  <div class="git-changes-tab">
    <aside class="changes-sidebar">
      <div class="changes-lists">
        <!-- 已暂存分组 -->
        <section class="change-group">
          <div class="group-header">
            <span class="group-title">
              {{ t('git.stagedChanges') }}
              <span class="group-count">{{ stagedFiles.length }}</span>
            </span>
            <button
              v-if="stagedFiles.length > 0"
              type="button"
              class="mini-action-btn"
              :disabled="!!git.busyAction"
              :title="t('git.unstageAll')"
              @click="handleUnstageAll"
            >
              {{ t('git.unstageAll') }}
            </button>
          </div>
          <div v-if="stagedFiles.length === 0" class="group-empty">
            {{ t('git.noStagedFiles') }}
          </div>
          <div
            v-for="file in stagedFiles"
            :key="itemKey(file.path, true)"
            class="file-row"
            :class="{ active: selectedKey === itemKey(file.path, true) }"
            @click="selectFile(file, true)"
          >
            <span class="status-pill" :class="`st-${(file.stagedStatus || file.status).toLowerCase()}`">
              {{ file.stagedStatus || file.status }}
            </span>
            <div class="file-name-wrap" :title="file.path">
              <span class="file-base">{{ fileBase(file.path) }}</span>
              <span v-if="fileDir(file.path)" class="file-dir">{{ fileDir(file.path) }}</span>
            </div>
            <div class="row-actions" @click.stop>
              <button
                type="button"
                class="row-icon-btn"
                :title="t('git.unstage')"
                :disabled="!!git.busyAction"
                @click="handleUnstageOne(file)"
              >
                -
              </button>
            </div>
          </div>
        </section>

        <!-- 未暂存 / 新增分组 -->
        <section class="change-group">
          <div class="group-header">
            <span class="group-title">
              {{ t('git.unstagedChanges') }}
              <span class="group-count">{{ unstagedFiles.length }}</span>
            </span>
            <button
              v-if="unstagedFiles.length > 0"
              type="button"
              class="mini-action-btn"
              :disabled="!!git.busyAction"
              :title="t('git.stageAll')"
              @click="handleStageAll"
            >
              {{ t('git.stageAll') }}
            </button>
          </div>
          <div v-if="unstagedFiles.length === 0" class="group-empty">
            {{ t('git.workingTreeClean') }}
          </div>
          <div
            v-for="file in unstagedFiles"
            :key="itemKey(file.path, false)"
            class="file-row"
            :class="{ active: selectedKey === itemKey(file.path, false) }"
            @click="selectFile(file, false)"
          >
            <span
              class="status-pill"
              :class="file.conflicted ? 'st-u' : `st-${(file.unstagedStatus || file.status).toLowerCase()}`"
            >
              {{ file.conflicted ? 'U' : (file.unstagedStatus || file.status) }}
            </span>
            <div class="file-name-wrap" :title="file.path">
              <span class="file-base">{{ fileBase(file.path) }}</span>
              <span v-if="fileDir(file.path)" class="file-dir">{{ fileDir(file.path) }}</span>
            </div>
            <div class="row-actions" @click.stop>
              <button
                v-if="!file.conflicted"
                type="button"
                class="row-icon-btn danger"
                :title="t('git.discard')"
                :disabled="!!git.busyAction"
                @click="discardTarget = file"
              >
                <svg viewBox="0 0 24 24" width="12" height="12" stroke="currentColor" stroke-width="2" fill="none">
                  <path d="M3 7v6h6"></path>
                  <path d="M21 17a9 9 0 0 0-9-9 9 9 0 0 0-6 2.3L3 13"></path>
                </svg>
              </button>
              <button
                type="button"
                class="row-icon-btn"
                :title="t('git.stage')"
                :disabled="!!git.busyAction"
                @click="handleStageOne(file)"
              >
                +
              </button>
            </div>
          </div>
        </section>
      </div>

      <!-- 提交操作区 -->
      <div class="commit-box">
        <textarea
          v-model="commitMessage"
          class="commit-input"
          rows="3"
          :placeholder="t('git.commitPlaceholder')"
          @keydown="handleCommitKeydown"
        ></textarea>
        <button
          type="button"
          class="commit-btn"
          :disabled="!canCommit"
          @click="handleCommit"
        >
          {{
            git.busyAction === 'commit'
              ? t('git.committing')
              : stagedFiles.length > 0
                ? t('git.commitStaged', { count: stagedFiles.length })
                : t('git.commitAll', { count: git.files.length })
          }}
        </button>
      </div>
    </aside>

    <main class="changes-diff-pane">
      <GitDiffViewer
        :diff="currentDiff"
        :loading="diffLoading"
        :empty-hint="git.files.length === 0 ? t('git.workingTreeClean') : t('git.selectFileToDiff')"
      />
    </main>

    <ConfirmModal
      :open="!!discardTarget"
      :title="t('git.discardConfirmTitle')"
      :message="t('git.discardConfirmMsg', { path: discardTarget?.path ?? '' })"
      :warning="discardTarget?.untracked ? t('git.discardUntrackedWarn') : t('git.discardTrackedWarn')"
      :confirm-text="t('git.discard')"
      :cancel-text="t('settings.actions.cancel')"
      confirm-kind="danger"
      :loading="git.busyAction === 'discard'"
      @cancel="discardTarget = null"
      @confirm="confirmDiscard"
    />
  </div>
</template>

<style scoped>
.git-changes-tab {
  display: flex;
  gap: 12px;
  flex: 1;
  min-height: 0;
  overflow: hidden;
}

.changes-sidebar {
  width: 310px;
  flex-shrink: 0;
  display: flex;
  flex-direction: column;
  gap: 10px;
  min-height: 0;
}

.changes-lists {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  display: flex;
  flex-direction: column;
  gap: 12px;
  padding-right: 2px;
}

.change-group {
  background: var(--bg-panel);
  border: 1px solid var(--glass-border-subtle);
  border-radius: var(--radius-md);
  padding: 8px;
  display: flex;
  flex-direction: column;
  gap: 2px;
}

.group-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 2px 4px 6px;
}

.group-title {
  font-size: 0.78rem;
  font-weight: 600;
  color: var(--text-muted);
  display: inline-flex;
  align-items: center;
  gap: 6px;
}

.group-count {
  font-family: var(--font-mono);
  font-size: 0.72rem;
  padding: 0 6px;
  border-radius: 999px;
  background: var(--surface-1);
  color: var(--text-main);
}

.mini-action-btn {
  border: none;
  background: transparent;
  color: var(--accent-blue);
  font-size: 0.73rem;
  cursor: pointer;
  padding: 2px 6px;
  border-radius: var(--radius-sm);
}

.mini-action-btn:hover:not(:disabled) {
  background: color-mix(in srgb, var(--accent-blue) 10%, transparent);
}

.group-empty {
  padding: 8px 6px;
  font-size: 0.76rem;
  color: var(--text-muted);
  opacity: 0.75;
}

.file-row {
  display: flex;
  align-items: center;
  gap: 7px;
  padding: 6px 6px;
  border-radius: var(--radius-sm);
  cursor: pointer;
  transition: background var(--transition-fast);
}

.file-row:hover {
  background: var(--bg-hover);
}

.file-row.active {
  background: color-mix(in srgb, var(--accent-blue) 11%, transparent);
}

.status-pill {
  width: 18px;
  height: 18px;
  border-radius: 4px;
  font-family: var(--font-mono);
  font-size: 0.7rem;
  font-weight: 700;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  flex-shrink: 0;
}

.status-pill.st-m { background: rgba(217, 119, 6, 0.14); color: #b45309; }
.status-pill.st-a,
.status-pill.st-\? { background: rgba(22, 163, 74, 0.14); color: #15803d; }
.status-pill.st-d { background: rgba(220, 38, 38, 0.14); color: #b91c1c; }
.status-pill.st-r,
.status-pill.st-c { background: rgba(37, 99, 235, 0.14); color: #1d4ed8; }
.status-pill.st-u { background: rgba(220, 38, 38, 0.22); color: #dc2626; }

.file-name-wrap {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
}

.file-base {
  font-size: 0.8rem;
  font-weight: 500;
  color: var(--text-main);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.file-dir {
  font-size: 0.7rem;
  color: var(--text-muted);
  font-family: var(--font-mono);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.row-actions {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  opacity: 0;
  transition: opacity var(--transition-fast);
}

.file-row:hover .row-actions,
.file-row.active .row-actions {
  opacity: 1;
}

.row-icon-btn {
  width: 22px;
  height: 22px;
  border: 1px solid var(--glass-border-subtle);
  background: var(--bg-panel);
  color: var(--text-main);
  border-radius: 5px;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  font-size: 0.85rem;
  font-weight: 600;
  cursor: pointer;
}

.row-icon-btn:hover:not(:disabled) {
  background: var(--surface-1);
}

.row-icon-btn.danger:hover:not(:disabled) {
  color: #dc2626;
  border-color: rgba(220, 38, 38, 0.4);
}

.commit-box {
  background: var(--bg-panel);
  border: 1px solid var(--glass-border-subtle);
  border-radius: var(--radius-md);
  padding: 10px;
  display: flex;
  flex-direction: column;
  gap: 8px;
  flex-shrink: 0;
}

.commit-input {
  width: 100%;
  resize: none;
  border: 1px solid var(--glass-border);
  border-radius: var(--radius-sm);
  background: var(--surface-1);
  color: var(--text-main);
  padding: 8px 10px;
  font-size: 0.82rem;
  line-height: 1.45;
  font-family: inherit;
}

.commit-input:focus {
  outline: none;
  border-color: var(--accent-blue);
}

.commit-btn {
  height: 32px;
  border: none;
  border-radius: var(--radius-sm);
  background: var(--accent-blue);
  color: #fff;
  font-size: 0.82rem;
  font-weight: 600;
  cursor: pointer;
  transition: opacity var(--transition-fast);
}

.commit-btn:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}

.changes-diff-pane {
  flex: 1;
  min-width: 0;
  min-height: 0;
}
</style>
