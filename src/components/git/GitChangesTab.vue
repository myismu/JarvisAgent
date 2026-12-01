<!--
# GitChangesTab.vue — Git 工作区变更检查、储藏与 AI 提交页

左栏展示已暂存 / 未暂存文件列表、工作区储藏栈（Git Stash）与提交输入区（支持单文件暂存/取消暂存、
放弃修改确认、全部暂存、储藏/恢复/丢弃、AI 生成提交说明草稿与 UTF-8 多行提交），右栏联动渲染选中文件的 Diff。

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
import type {
  GitCommitFile,
  GitDiffResponse,
  GitFileChange,
  GitStashDetail,
  GitStashItem,
} from '../../types';

const { t } = useI18n();
const git = useGitStore();

const commitMessage = ref('');
const selectedKey = ref<string | null>(null);
const selectedFile = ref<{ file: GitFileChange; stagedView: boolean } | null>(null);
const currentDiff = ref<GitDiffResponse | null>(null);
const diffLoading = ref(false);
const discardTarget = ref<GitFileChange | null>(null);

// 工作区储藏（Git Stash）交互与预览状态
const stashExpanded = ref(false);
const showStashForm = ref(false);
const stashMessage = ref('');
const stashIncludeUntracked = ref(true);
const pendingDropStash = ref<GitStashItem | null>(null);
/** 当前点击展开查看文件清单的储藏索引（null 表示未展开任何储藏详情） */
const expandedStashIndex = ref<number | null>(null);
const selectedStashDetail = ref<GitStashDetail | null>(null);
const loadingStashDetail = ref(false);
/** 当前在右侧 Diff 面板中预览的储藏内文件路径（非 null 时右侧显示储藏 Diff） */
const selectedStashFilePath = ref<string | null>(null);

let diffSeq = 0;
let stashDetailSeq = 0;

const previewingStash = computed<GitStashItem | null>(() => {
  if (expandedStashIndex.value === null || selectedStashFilePath.value === null) return null;
  return (
    selectedStashDetail.value?.stash ??
    git.stashes.find((s) => s.index === expandedStashIndex.value) ??
    null
  );
});

const stagedFiles = computed(() => git.files.filter((f) => f.staged));
const unstagedFiles = computed(() =>
  git.files.filter((f) => f.unstaged || f.untracked || f.conflicted),
);

const canCommit = computed(
  () =>
    commitMessage.value.trim().length > 0 &&
    git.files.length > 0 &&
    (git.summary?.conflictCount ?? 0) === 0 &&
    !git.busyAction &&
    !git.generatingCommit,
);

const canGenerateCommit = computed(
  () =>
    git.files.length > 0 &&
    (git.summary?.conflictCount ?? 0) === 0 &&
    !git.busyAction &&
    !git.generatingCommit,
);

const canPushStash = computed(
  () =>
    git.files.length > 0 &&
    !git.summary?.isUnborn &&
    (git.summary?.conflictCount ?? 0) === 0 &&
    !git.busyAction,
);

// 存在储藏记录时自动展开一次，方便用户看到已有储藏
watch(
  () => git.stashes.length,
  (len, prev) => {
    if (len > 0 && (prev === undefined || prev === 0)) {
      stashExpanded.value = true;
    }
  },
  { immediate: true },
);

const itemKey = (path: string, stagedView: boolean) => `${stagedView ? 'S' : 'U'}:${path}`;

async function selectFile(file: GitFileChange, stagedView: boolean) {
  const seq = ++diffSeq;
  // 切换回工作区文件预览时退出储藏文件选中态
  selectedStashFilePath.value = null;
  selectedKey.value = itemKey(file.path, stagedView);
  selectedFile.value = { file, stagedView };
  diffLoading.value = true;
  try {
    const res = await git.fetchWorkingDiff(file.path, stagedView, file.untracked);
    if (seq === diffSeq) {
      currentDiff.value = res;
    }
  } catch (err) {
    if (seq === diffSeq) {
      currentDiff.value = null;
      showToast(extractCommandErrorMessage(err), 'error');
    }
  } finally {
    if (seq === diffSeq) {
      diffLoading.value = false;
    }
  }
}

/** 退出储藏 Diff 预览，若工作区有变更则自动回到首个工作区文件 */
function exitStashPreview() {
  stashDetailSeq += 1;
  expandedStashIndex.value = null;
  selectedStashDetail.value = null;
  selectedStashFilePath.value = null;
  loadingStashDetail.value = false;
  if (stagedFiles.value[0]) {
    void selectFile(stagedFiles.value[0], true);
  } else if (unstagedFiles.value[0]) {
    void selectFile(unstagedFiles.value[0], false);
  } else {
    selectedKey.value = null;
    selectedFile.value = null;
    currentDiff.value = null;
  }
}

/** 预览某条储藏中的指定文件 Diff（兼容已跟踪修改与 `-u` 未跟踪新文件） */
async function selectStashFile(stashIndex: number, file: GitCommitFile) {
  const seq = ++diffSeq;
  selectedKey.value = null;
  selectedFile.value = null;
  selectedStashFilePath.value = file.path;
  diffLoading.value = true;
  try {
    const res = await git.fetchStashFileDiff(stashIndex, file.path);
    if (seq === diffSeq) {
      currentDiff.value = res;
    }
  } catch (err) {
    if (seq === diffSeq) {
      currentDiff.value = null;
      showToast(extractCommandErrorMessage(err), 'error');
    }
  } finally {
    if (seq === diffSeq) {
      diffLoading.value = false;
    }
  }
}

/** 点击储藏卡片：展开/收起该条储藏的完整文件列表，并在展开后自动预览首个文件 Diff */
async function toggleSelectStash(item: GitStashItem) {
  if (expandedStashIndex.value === item.index) {
    exitStashPreview();
    return;
  }
  const seq = ++stashDetailSeq;
  expandedStashIndex.value = item.index;
  selectedStashDetail.value = null;
  selectedStashFilePath.value = null;
  loadingStashDetail.value = true;
  try {
    const detail = await git.fetchStashDetail(item.index);
    if (seq !== stashDetailSeq) return;
    selectedStashDetail.value = detail;
    if (detail && detail.files.length > 0) {
      await selectStashFile(item.index, detail.files[0]);
    }
  } catch (err) {
    if (seq === stashDetailSeq) {
      showToast(extractCommandErrorMessage(err), 'error');
    }
  } finally {
    if (seq === stashDetailSeq) {
      loadingStashDetail.value = false;
    }
  }
}

/** 格式化储藏卡片上的代表文件名摘要（仅展示 basename 以适配侧栏宽度） */
function formatStashSampleFiles(item: GitStashItem): string {
  if (!item.sampleFiles || item.sampleFiles.length === 0) return '';
  const names = item.sampleFiles.map((p) => fileBase(p));
  const joined = names.join(', ');
  return item.fileCount > item.sampleFiles.length
    ? t('git.stashSampleFilesMore', { files: joined })
    : joined;
}

// 切换项目目录时清空本地未提交的提交说明草稿与储藏弹窗/预览态，避免跨项目串入文本
watch(
  () => git.workingDir,
  () => {
    diffSeq += 1;
    stashDetailSeq += 1;
    commitMessage.value = '';
    stashMessage.value = '';
    showStashForm.value = false;
    discardTarget.value = null;
    pendingDropStash.value = null;
    expandedStashIndex.value = null;
    selectedStashDetail.value = null;
    selectedStashFilePath.value = null;
    loadingStashDetail.value = false;
  },
);

// 储藏栈变更（如弹出/丢弃/新增导致索引变化）时校验当前预览项，避免展示已错位的旧储藏
watch(
  () => git.stashes,
  (nextStashes) => {
    if (expandedStashIndex.value === null) return;
    const stillExists = nextStashes.some((s) => s.index === expandedStashIndex.value);
    if (!stillExists) {
      exitStashPreview();
    }
  },
);

// 文件列表刷新时自动保持或回退首项选中，避免展示已不存在的旧 Diff（用户主动预览储藏时不抢占右侧视图）
watch(
  () => git.files,
  (nextFiles) => {
    if (selectedStashFilePath.value !== null) {
      return;
    }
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

/** 调用当前辅助模型基于 Diff 生成规范提交信息草稿（仅填充文本框，绝不自动提交） */
async function handleGenerateCommitMessage() {
  if (!canGenerateCommit.value) return;
  const targetDir = git.workingDir;
  try {
    const draft = await git.generateCommitMessage();
    if (git.workingDir !== targetDir) return;
    commitMessage.value = draft.message;
    showToast(t('git.aiGenerateSuccess', { model: draft.model }), 'info');
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
  }
}

function openStashForm() {
  if (!canPushStash.value) return;
  stashExpanded.value = true;
  showStashForm.value = !showStashForm.value;
}

async function handlePushStash() {
  if (!canPushStash.value) return;
  try {
    const res = await git.stashPush(stashMessage.value.trim() || null, stashIncludeUntracked.value);
    showToast(res.message, 'info');
    stashMessage.value = '';
    showStashForm.value = false;
    stashExpanded.value = true;
    // 新增储藏会让旧索引整体下移 +1，清空旧预览态避免错位
    expandedStashIndex.value = null;
    selectedStashDetail.value = null;
    selectedStashFilePath.value = null;
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
  }
}

async function handleApplyStash(item: GitStashItem, dropAfter: boolean) {
  try {
    const res = await git.stashApply(item.index, dropAfter);
    showToast(res.message, 'info');
    // 恢复到工作区后自动退出储藏预览，展示最新工作区变更
    exitStashPreview();
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
  }
}

async function confirmDropStash() {
  const target = pendingDropStash.value;
  if (!target) return;
  try {
    const res = await git.stashDrop(target.index);
    showToast(res.message, 'info');
    pendingDropStash.value = null;
    if (expandedStashIndex.value !== null) {
      exitStashPreview();
    }
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
  }
}

function formatStashTime(unixSec: number): string {
  if (!unixSec) return '';
  const date = new Date(unixSec * 1000);
  const diffSec = Math.floor((Date.now() - date.getTime()) / 1000);
  if (diffSec < 60) return t('git.justNow');
  if (diffSec < 3600) return t('git.minutesAgo', { count: Math.floor(diffSec / 60) });
  if (diffSec < 86400) return t('git.hoursAgo', { count: Math.floor(diffSec / 3600) });
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${date.getMonth() + 1}/${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}`;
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

        <!-- 工作区储藏（Git Stash）分组 -->
        <section class="change-group stash-group">
          <div class="group-header clickable" @click="stashExpanded = !stashExpanded">
            <span class="group-title">
              {{ t('git.stashTitle') }}
              <span class="group-count">{{ git.stashes.length }}</span>
            </span>
            <span class="stash-header-right" @click.stop>
              <button
                type="button"
                class="mini-action-btn"
                :disabled="!canPushStash"
                :title="
                  git.summary?.isUnborn
                    ? t('git.stashDisabledUnborn')
                    : t('git.stashPushTooltip')
                "
                @click="openStashForm"
              >
                + {{ t('git.stashPushShort') }}
              </button>
              <button
                type="button"
                class="stash-fold-btn"
                :class="{ expanded: stashExpanded }"
                :aria-label="stashExpanded ? t('git.stashCollapse') : t('git.stashExpand')"
                :title="stashExpanded ? t('git.stashCollapse') : t('git.stashExpand')"
                @click="stashExpanded = !stashExpanded"
              >
                <svg
                  viewBox="0 0 24 24"
                  width="13"
                  height="13"
                  fill="none"
                  stroke="currentColor"
                  stroke-width="2"
                  stroke-linecap="round"
                  stroke-linejoin="round"
                  aria-hidden="true"
                >
                  <polyline points="9 6 15 12 9 18"></polyline>
                </svg>
              </button>
            </span>
          </div>

          <div v-if="showStashForm" class="stash-inline-form">
            <input
              v-model="stashMessage"
              type="text"
              class="stash-input"
              :placeholder="t('git.stashMessagePlaceholder')"
              @keydown.enter.prevent="handlePushStash"
            />
            <label class="stash-check">
              <input v-model="stashIncludeUntracked" type="checkbox" />
              <span>{{ t('git.stashIncludeUntracked') }}</span>
            </label>
            <div class="stash-form-actions">
              <button type="button" class="stash-mini-btn" @click="showStashForm = false">
                {{ t('settings.actions.cancel') }}
              </button>
              <button
                type="button"
                class="stash-mini-btn primary"
                :disabled="!canPushStash"
                @click="handlePushStash"
              >
                {{ git.busyAction === 'stashPush' ? t('git.stashing') : t('git.stashSaveBtn') }}
              </button>
            </div>
          </div>

          <template v-if="stashExpanded">
            <div v-if="git.stashes.length === 0" class="group-empty">
              {{ t('git.noStashes') }}
            </div>
            <div
              v-for="item in git.stashes"
              :key="item.refName"
              class="stash-row"
              :class="{ active: expandedStashIndex === item.index }"
            >
              <div
                class="stash-main clickable"
                :title="t('git.stashPreviewTooltip')"
                @click="toggleSelectStash(item)"
              >
                <div class="stash-top-line">
                  <span
                    class="stash-ref-badge"
                    :title="t('git.stashRefTooltip', { refName: item.refName, order: item.index + 1 })"
                  >
                    {{ item.refName }}
                  </span>
                  <span
                    v-if="item.branch"
                    class="stash-branch-tag"
                    :title="t('git.stashSourceBranchTooltip', { branch: item.branch })"
                  >
                    <svg
                      class="stash-branch-icon"
                      viewBox="0 0 24 24"
                      width="11"
                      height="11"
                      fill="none"
                      stroke="currentColor"
                      stroke-width="2"
                      stroke-linecap="round"
                      stroke-linejoin="round"
                      aria-hidden="true"
                    >
                      <line x1="6" y1="3" x2="6" y2="15"></line>
                      <circle cx="18" cy="6" r="3"></circle>
                      <circle cx="6" cy="18" r="3"></circle>
                      <path d="M18 9a9 9 0 0 1-9 9"></path>
                    </svg>
                    <span class="stash-branch-text">
                      {{ t('git.stashSourceBranch', { branch: item.branch }) }}
                    </span>
                  </span>
                  <span v-if="item.timestamp" class="stash-time">{{ formatStashTime(item.timestamp) }}</span>
                </div>
                <div class="stash-msg" :title="item.message">{{ item.message }}</div>
                <div v-if="item.fileCount > 0" class="stash-summary-line">
                  <span class="stash-file-count">
                    {{ t('git.stashFilesCount', { count: item.fileCount }) }}
                  </span>
                  <span class="stash-stat-add">+{{ item.additions }}</span>
                  <span class="stash-stat-del">-{{ item.deletions }}</span>
                </div>
                <div
                  v-if="item.sampleFiles.length > 0 && expandedStashIndex !== item.index"
                  class="stash-sample-files"
                  :title="item.sampleFiles.join('\n')"
                >
                  {{ formatStashSampleFiles(item) }}
                </div>
              </div>

              <!-- 展开后的完整储藏文件清单：点击单文件直接在右侧 Diff 面板预览 -->
              <div v-if="expandedStashIndex === item.index" class="stash-files-box">
                <div v-if="loadingStashDetail" class="stash-files-hint">
                  {{ t('git.stashLoadingFiles') }}
                </div>
                <div
                  v-else-if="!selectedStashDetail || selectedStashDetail.files.length === 0"
                  class="stash-files-hint"
                >
                  {{ t('git.stashNoFiles') }}
                </div>
                <button
                  v-for="file in selectedStashDetail?.files ?? []"
                  v-else
                  :key="file.path"
                  type="button"
                  class="stash-file-item"
                  :class="{ active: selectedStashFilePath === file.path }"
                  :title="file.path"
                  @click.stop="selectStashFile(item.index, file)"
                >
                  <span class="status-pill" :class="`st-${file.status.toLowerCase()}`">
                    {{ file.status }}
                  </span>
                  <span class="stash-file-name">{{ fileBase(file.path) }}</span>
                  <span class="stash-file-nums">
                    <span class="stash-stat-add">+{{ file.additions }}</span>
                    <span class="stash-stat-del">-{{ file.deletions }}</span>
                  </span>
                </button>
              </div>

              <div class="stash-row-actions" @click.stop>
                <button
                  type="button"
                  class="stash-op-btn"
                  :disabled="!!git.busyAction"
                  :title="t('git.stashPopTooltip')"
                  @click="handleApplyStash(item, true)"
                >
                  {{ t('git.stashPopShort') }}
                </button>
                <button
                  type="button"
                  class="stash-op-btn"
                  :disabled="!!git.busyAction"
                  :title="t('git.stashApplyTooltip')"
                  @click="handleApplyStash(item, false)"
                >
                  {{ t('git.stashApplyShort') }}
                </button>
                <button
                  type="button"
                  class="stash-op-btn danger"
                  :disabled="!!git.busyAction"
                  :title="t('git.stashDropTooltip')"
                  @click="pendingDropStash = item"
                >
                  {{ t('git.stashDropShort') }}
                </button>
              </div>
            </div>
          </template>
        </section>
      </div>

      <!-- 提交操作区 -->
      <div class="commit-box">
        <div class="commit-box-header">
          <span class="commit-box-label">{{ t('git.commitMessageLabel') }}</span>
          <button
            type="button"
            class="ai-commit-btn"
            :disabled="!canGenerateCommit"
            :title="t('git.aiGenerateCommitTooltip')"
            @click="handleGenerateCommitMessage"
          >
            <svg viewBox="0 0 24 24" width="12" height="12" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <path d="M12 3l1.9 5.1L19 10l-5.1 1.9L12 17l-1.9-5.1L5 10l5.1-1.9L12 3z"></path>
              <path d="M19 15l.8 2.2L22 18l-2.2.8L19 21l-.8-2.2L16 18l2.2-.8L19 15z"></path>
            </svg>
            <span>
              {{ git.generatingCommit ? t('git.aiGeneratingCommit') : t('git.aiGenerateCommit') }}
            </span>
          </button>
        </div>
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
      <div v-if="previewingStash" class="stash-preview-banner">
        <div class="stash-preview-info">
          <span
            class="stash-ref-badge"
            :title="
              t('git.stashRefTooltip', {
                refName: previewingStash.refName,
                order: previewingStash.index + 1,
              })
            "
          >
            {{ previewingStash.refName }}
          </span>
          <span
            v-if="previewingStash.branch"
            class="stash-branch-tag"
            :title="t('git.stashSourceBranchTooltip', { branch: previewingStash.branch })"
          >
            <svg
              class="stash-branch-icon"
              viewBox="0 0 24 24"
              width="11"
              height="11"
              fill="none"
              stroke="currentColor"
              stroke-width="2"
              stroke-linecap="round"
              stroke-linejoin="round"
              aria-hidden="true"
            >
              <line x1="6" y1="3" x2="6" y2="15"></line>
              <circle cx="18" cy="6" r="3"></circle>
              <circle cx="6" cy="18" r="3"></circle>
              <path d="M18 9a9 9 0 0 1-9 9"></path>
            </svg>
            <span class="stash-branch-text">
              {{ t('git.stashSourceBranch', { branch: previewingStash.branch }) }}
            </span>
          </span>
          <span class="stash-preview-title" :title="previewingStash.message">
            {{
              t('git.stashPreviewingBanner', {
                message: previewingStash.message,
                count: previewingStash.fileCount,
              })
            }}
          </span>
        </div>
        <button type="button" class="stash-exit-preview-btn" @click="exitStashPreview">
          {{ t('git.stashExitPreview') }}
        </button>
      </div>
      <div class="diff-viewer-wrap">
        <GitDiffViewer
          :diff="currentDiff"
          :loading="diffLoading"
          :empty-hint="git.files.length === 0 ? t('git.workingTreeClean') : t('git.selectFileToDiff')"
        />
      </div>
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

    <ConfirmModal
      :open="!!pendingDropStash"
      :title="t('git.stashDropConfirmTitle')"
      :message="
        pendingDropStash
          ? t('git.stashDropConfirmMsg', {
              refName: pendingDropStash.refName,
              message: pendingDropStash.message,
            })
          : ''
      "
      :warning="t('git.stashDropConfirmWarning')"
      :confirm-text="t('git.stashDropConfirmBtn')"
      :cancel-text="t('settings.actions.cancel')"
      confirm-kind="danger"
      :loading="git.busyAction === 'stashDrop'"
      @cancel="pendingDropStash = null"
      @confirm="confirmDropStash"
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

.commit-box-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}

.commit-box-label {
  font-size: 0.75rem;
  font-weight: 600;
  color: var(--text-muted);
}

.ai-commit-btn {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  height: 24px;
  padding: 0 8px;
  border-radius: var(--radius-sm);
  border: 1px solid color-mix(in srgb, var(--accent-blue) 35%, transparent);
  background: color-mix(in srgb, var(--accent-blue) 8%, transparent);
  color: var(--accent-blue);
  font-size: 0.72rem;
  font-weight: 500;
  cursor: pointer;
  transition: background var(--transition-fast), border-color var(--transition-fast);
}

.ai-commit-btn:hover:not(:disabled) {
  background: color-mix(in srgb, var(--accent-blue) 15%, transparent);
  border-color: color-mix(in srgb, var(--accent-blue) 55%, transparent);
}

.ai-commit-btn:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}

.group-header.clickable {
  cursor: pointer;
}

.stash-header-right {
  display: inline-flex;
  align-items: center;
  gap: 4px;
}

.stash-fold-btn {
  border: none;
  background: transparent;
  color: var(--text-muted);
  width: 20px;
  height: 20px;
  padding: 0;
  border-radius: 4px;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  transition: transform var(--transition-fast), color var(--transition-fast);
}

.stash-fold-btn:hover {
  color: var(--text-main);
  background: var(--bg-hover);
}

.stash-fold-btn.expanded svg {
  transform: rotate(90deg);
}

.stash-fold-btn svg {
  transition: transform 0.15s ease;
}

.stash-inline-form {
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding: 8px;
  margin-bottom: 6px;
  border-radius: var(--radius-sm);
  background: var(--surface-1);
  border: 1px solid var(--glass-border-subtle);
}

.stash-input {
  height: 28px;
  border: 1px solid var(--glass-border);
  border-radius: var(--radius-sm);
  background: var(--bg-panel);
  color: var(--text-main);
  padding: 0 8px;
  font-size: 0.76rem;
}

.stash-input:focus {
  outline: none;
  border-color: var(--accent-blue);
}

.stash-check {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-size: 0.72rem;
  color: var(--text-muted);
  cursor: pointer;
}

.stash-form-actions {
  display: flex;
  justify-content: flex-end;
  gap: 6px;
}

.stash-mini-btn {
  border: 1px solid var(--glass-border);
  background: var(--bg-panel);
  color: var(--text-main);
  border-radius: var(--radius-sm);
  padding: 2px 8px;
  font-size: 0.72rem;
  cursor: pointer;
}

.stash-mini-btn.primary {
  background: var(--accent-blue);
  border-color: var(--accent-blue);
  color: #fff;
}

.stash-mini-btn:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}

.stash-row {
  display: flex;
  flex-direction: column;
  gap: 5px;
  padding: 7px 6px;
  border-radius: var(--radius-sm);
  border: 1px solid transparent;
  transition: background var(--transition-fast), border-color var(--transition-fast);
}

.stash-row:hover {
  background: var(--bg-hover);
  border-color: var(--glass-border-subtle);
}

.stash-row.active {
  background: color-mix(in srgb, var(--accent-blue) 6%, var(--surface-1));
  border-color: color-mix(in srgb, var(--accent-blue) 35%, transparent);
}

.stash-main {
  display: flex;
  flex-direction: column;
  gap: 3px;
  min-width: 0;
}

.stash-main.clickable {
  cursor: pointer;
}

.stash-summary-line {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: 0.68rem;
  font-family: var(--font-mono);
}

.stash-file-count {
  font-family: inherit;
  color: var(--text-muted);
}

.stash-stat-add {
  color: #16a34a;
  font-weight: 600;
}

.stash-stat-del {
  color: #dc2626;
  font-weight: 600;
}

.stash-sample-files {
  font-family: var(--font-mono);
  font-size: 0.67rem;
  color: var(--text-muted);
  opacity: 0.85;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.stash-files-box {
  display: flex;
  flex-direction: column;
  gap: 2px;
  padding: 4px;
  border-radius: var(--radius-sm);
  background: var(--bg-panel);
  border: 1px solid var(--glass-border-subtle);
  max-height: 150px;
  overflow-y: auto;
}

.stash-files-hint {
  padding: 4px 6px;
  font-size: 0.7rem;
  color: var(--text-muted);
}

.stash-file-item {
  width: 100%;
  border: none;
  background: transparent;
  color: var(--text-main);
  padding: 4px 5px;
  border-radius: 5px;
  display: flex;
  align-items: center;
  gap: 6px;
  text-align: left;
  cursor: pointer;
}

.stash-file-item:hover {
  background: var(--bg-hover);
}

.stash-file-item.active {
  background: color-mix(in srgb, var(--accent-blue) 12%, transparent);
}

.stash-file-name {
  flex: 1;
  min-width: 0;
  font-size: 0.73rem;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.stash-file-nums {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  font-family: var(--font-mono);
  font-size: 0.66rem;
  flex-shrink: 0;
}

.stash-top-line {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: 0.68rem;
}

.stash-ref-badge {
  font-family: var(--font-mono);
  font-weight: 600;
  padding: 0 5px;
  border-radius: 4px;
  background: color-mix(in srgb, var(--accent-blue) 12%, transparent);
  color: var(--accent-blue);
}

.stash-branch-tag {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  min-width: 0;
  padding: 0 5px;
  border-radius: 4px;
  background: var(--surface-1);
  border: 1px solid var(--glass-border-subtle);
  color: var(--text-muted);
  font-size: 0.67rem;
}

.stash-branch-icon {
  flex-shrink: 0;
  opacity: 0.8;
}

.stash-branch-text {
  font-family: var(--font-mono);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.stash-time {
  margin-left: auto;
  color: var(--text-muted);
  flex-shrink: 0;
}

.stash-msg {
  font-size: 0.76rem;
  color: var(--text-main);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.stash-row-actions {
  display: flex;
  align-items: center;
  gap: 4px;
}

.stash-op-btn {
  border: 1px solid var(--glass-border);
  background: var(--bg-panel);
  color: var(--text-muted);
  border-radius: 4px;
  padding: 1px 6px;
  font-size: 0.68rem;
  cursor: pointer;
}

.stash-op-btn:hover:not(:disabled) {
  color: var(--accent-blue);
  border-color: var(--accent-blue);
}

.stash-op-btn.danger:hover:not(:disabled) {
  color: #dc2626;
  border-color: #dc2626;
}

.stash-op-btn:disabled {
  opacity: 0.45;
  cursor: not-allowed;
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
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.stash-preview-banner {
  flex-shrink: 0;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 7px 12px;
  border-radius: var(--radius-md);
  background: color-mix(in srgb, var(--accent-blue) 8%, var(--bg-panel));
  border: 1px solid color-mix(in srgb, var(--accent-blue) 30%, transparent);
}

.stash-preview-info {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}

.stash-preview-title {
  font-size: 0.78rem;
  font-weight: 500;
  color: var(--text-main);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.stash-exit-preview-btn {
  height: 24px;
  padding: 0 9px;
  border-radius: 6px;
  border: 1px solid var(--glass-border);
  background: var(--bg-panel);
  color: var(--text-main);
  font-size: 0.72rem;
  cursor: pointer;
  flex-shrink: 0;
}

.stash-exit-preview-btn:hover {
  border-color: var(--accent-blue);
  color: var(--accent-blue);
}

.diff-viewer-wrap {
  flex: 1;
  min-height: 0;
}
</style>
