<!--
# GitChangesTab.vue — Git 工作区变更检查、储藏与 AI 提交页

左栏按需展示已暂存 / 未暂存文件列表（支持分组全选与单行多选，勾选后于底部浮现批量操作条）、
工作区储藏栈（选中展开后显现弹出/应用/丢弃操作）与有变更时才显现的提交输入区；右栏联动渲染选中文件的 Diff。

## Key Exports
- `GitChangesTab`: 工作区变更分页组件
-->
<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import { useGitStore } from '../../stores/git';
import { showToast } from '../../composables/useToast';
import { useInfiniteScroll } from '../../composables/useInfiniteScroll';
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
/** 统一承接单文件或批量放弃修改的待确认清单（非空即打开确认弹窗） */
const discardTargets = ref<GitFileChange[]>([]);
/** 多选勾选集合：沿用 S:/U: 前缀键，精确区分同一文件同时存在于已暂存与未暂存区（MM 状态） */
const checkedKeys = ref<Set<string>>(new Set());
/** 变更列表滚动容器与底部无限加载哨兵元素 */
const changesListRef = ref<HTMLElement | null>(null);
const changesSentinelRef = ref<HTMLElement | null>(null);
let statusSearchTimer: ReturnType<typeof setTimeout> | null = null;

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
/** 仓库是否确实存在未提交变更（即使当前搜索筛选结果为空或仅加载首批，仍以 summary 总数为准） */
const hasAnyRepoChanges = computed(
  () => (git.summary?.totalChanges ?? 0) > 0 || git.files.length > 0,
);
const totalChangesForCommit = computed(() =>
  Math.max(git.summary?.totalChanges ?? 0, git.files.length),
);
const totalStagedForCommit = computed(() =>
  Math.max(git.summary?.stagedCount ?? 0, stagedFiles.value.length),
);
const hasActiveStatusSearch = computed(() => git.statusSearch.trim().length > 0);
/** 大仓库搜索框：有未提交变更或已输入检索词时显示，支持后端对全量变更直接过滤 */
const showStatusSearchBar = computed(
  () => hasAnyRepoChanges.value || hasActiveStatusSearch.value,
);

const canCommit = computed(
  () =>
    commitMessage.value.trim().length > 0 &&
    hasAnyRepoChanges.value &&
    (git.summary?.conflictCount ?? 0) === 0 &&
    !git.busyAction &&
    !git.generatingCommit,
);

const canGenerateCommit = computed(
  () =>
    hasAnyRepoChanges.value &&
    (git.summary?.conflictCount ?? 0) === 0 &&
    !git.busyAction &&
    !git.generatingCommit,
);

const canPushStash = computed(
  () =>
    hasAnyRepoChanges.value &&
    !git.summary?.isUnborn &&
    (git.summary?.conflictCount ?? 0) === 0 &&
    !git.busyAction,
);

function handleStatusSearchInput(e: Event) {
  git.statusSearch = (e.target as HTMLInputElement).value;
  if (statusSearchTimer) clearTimeout(statusSearchTimer);
  statusSearchTimer = setTimeout(() => {
    void git.refreshStatus(false);
  }, 240);
}

function clearStatusSearch() {
  if (statusSearchTimer) {
    clearTimeout(statusSearchTimer);
    statusSearchTimer = null;
  }
  if (!git.statusSearch) return;
  git.statusSearch = '';
  void git.refreshStatus(false);
}

useInfiniteScroll(changesListRef, changesSentinelRef, {
  canLoadMore: () => git.hasMoreFiles && !git.loadingStatus && !git.loadingMoreFiles,
  onLoadMore: () => git.refreshStatus(true),
});

onBeforeUnmount(() => {
  if (statusSearchTimer) {
    clearTimeout(statusSearchTimer);
    statusSearchTimer = null;
  }
});

/** 仅当存在历史储藏、可新建储藏或正在填写储藏表单时展示储藏分组，干净工作区零死控件 */
const showStashGroup = computed(
  () => git.stashes.length > 0 || canPushStash.value || showStashForm.value,
);

const itemKey = (path: string, stagedView: boolean) => `${stagedView ? 'S' : 'U'}:${path}`;

/** 多选派生集合：按已暂存 / 未暂存 / 可丢弃三类拆分，驱动底部悬浮上下文操作条 */
const checkedStagedFiles = computed(() =>
  stagedFiles.value.filter((f) => checkedKeys.value.has(itemKey(f.path, true))),
);
const checkedUnstagedFiles = computed(() =>
  unstagedFiles.value.filter((f) => checkedKeys.value.has(itemKey(f.path, false))),
);
const checkedDiscardableFiles = computed(() =>
  checkedUnstagedFiles.value.filter((f) => !f.conflicted),
);
const checkedTotalCount = computed(
  () => checkedStagedFiles.value.length + checkedUnstagedFiles.value.length,
);
const hasSelection = computed(() => checkedTotalCount.value > 0);
const allStagedChecked = computed(
  () => stagedFiles.value.length > 0 && checkedStagedFiles.value.length === stagedFiles.value.length,
);
const stagedIndeterminate = computed(
  () => checkedStagedFiles.value.length > 0 && checkedStagedFiles.value.length < stagedFiles.value.length,
);
const allUnstagedChecked = computed(
  () =>
    unstagedFiles.value.length > 0 &&
    checkedUnstagedFiles.value.length === unstagedFiles.value.length,
);
const unstagedIndeterminate = computed(
  () =>
    checkedUnstagedFiles.value.length > 0 &&
    checkedUnstagedFiles.value.length < unstagedFiles.value.length,
);

function isFileChecked(path: string, stagedView: boolean): boolean {
  return checkedKeys.value.has(itemKey(path, stagedView));
}

function toggleFileCheck(path: string, stagedView: boolean, checked: boolean) {
  const key = itemKey(path, stagedView);
  const next = new Set(checkedKeys.value);
  if (checked) {
    next.add(key);
  } else {
    next.delete(key);
  }
  checkedKeys.value = next;
}

function toggleGroupCheck(stagedView: boolean, checked: boolean) {
  const list = stagedView ? stagedFiles.value : unstagedFiles.value;
  const next = new Set(checkedKeys.value);
  for (const file of list) {
    const key = itemKey(file.path, stagedView);
    if (checked) {
      next.add(key);
    } else {
      next.delete(key);
    }
  }
  checkedKeys.value = next;
}

function clearSelection() {
  if (checkedKeys.value.size === 0) return;
  checkedKeys.value = new Set();
}

const discardModalTitle = computed(() =>
  discardTargets.value.length > 1
    ? t('git.discardBatchConfirmTitle', { count: discardTargets.value.length })
    : t('git.discardConfirmTitle'),
);

const discardModalMessage = computed(() => {
  const targets = discardTargets.value;
  if (targets.length === 0) return '';
  if (targets.length === 1) {
    return t('git.discardConfirmMsg', { path: targets[0].path });
  }
  const preview = targets.slice(0, 5).map((f) => f.path);
  const suffix =
    targets.length > 5 ? `\n${t('git.discardBatchPreviewMore', { count: targets.length - 5 })}` : '';
  return `${t('git.discardBatchConfirmMsg', { count: targets.length })}\n\n${preview.join('\n')}${suffix}`;
});

const discardModalWarning = computed(() => {
  const targets = discardTargets.value;
  if (targets.length === 0) return '';
  if (targets.length === 1) {
    return targets[0].untracked ? t('git.discardUntrackedWarn') : t('git.discardTrackedWarn');
  }
  const hasUntracked = targets.some((f) => f.untracked);
  return hasUntracked ? t('git.discardBatchMixedWarn') : t('git.discardTrackedWarn');
});

// 仅在工作区干净且存在储藏记录时自动展开；存在未提交变更时保持单行停靠折叠，把可视高度留给变更列表
watch(
  () => git.stashes.length,
  (len, prev) => {
    if (len > 0 && (prev === undefined || prev === 0) && !hasAnyRepoChanges.value) {
      stashExpanded.value = true;
    }
  },
  { immediate: true },
);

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
    discardTargets.value = [];
    checkedKeys.value = new Set();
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

// 文件列表刷新时同步裁剪失效勾选项，并自动保持或回退首项选中（用户主动预览储藏时不抢占右侧视图）
watch(
  () => git.files,
  (nextFiles) => {
    if (checkedKeys.value.size > 0) {
      const validKeys = new Set<string>();
      for (const f of nextFiles) {
        if (f.staged) validKeys.add(itemKey(f.path, true));
        if (f.unstaged || f.untracked || f.conflicted) validKeys.add(itemKey(f.path, false));
      }
      let changed = false;
      const pruned = new Set<string>();
      for (const key of checkedKeys.value) {
        if (validKeys.has(key)) {
          pruned.add(key);
        } else {
          changed = true;
        }
      }
      if (changed) {
        checkedKeys.value = pruned;
      }
    }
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

async function handleBatchStageSelected() {
  const paths = checkedUnstagedFiles.value.map((f) => f.path);
  if (paths.length === 0) return;
  try {
    await git.stageFiles(paths);
    const next = new Set(checkedKeys.value);
    for (const path of paths) {
      next.delete(itemKey(path, false));
    }
    checkedKeys.value = next;
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
  }
}

async function handleBatchUnstageSelected() {
  const paths = checkedStagedFiles.value.map((f) => f.path);
  if (paths.length === 0) return;
  try {
    await git.unstageFiles(paths);
    const next = new Set(checkedKeys.value);
    for (const path of paths) {
      next.delete(itemKey(path, true));
    }
    checkedKeys.value = next;
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
  }
}

function requestDiscardFiles(targets: GitFileChange[]) {
  if (targets.length === 0) return;
  discardTargets.value = [...targets];
}

async function confirmDiscard() {
  const targets = discardTargets.value;
  if (targets.length === 0) return;
  try {
    if (targets.length === 1) {
      const target = targets[0];
      const res = await git.discardFile(target.path, target.untracked);
      showToast(res.message, 'info');
      const next = new Set(checkedKeys.value);
      next.delete(itemKey(target.path, false));
      checkedKeys.value = next;
    } else {
      const res = await git.discardFiles(
        targets.map((f) => ({ path: f.path, untracked: f.untracked })),
      );
      const failedPaths = new Set(res.failed.map((item) => item.path));
      const next = new Set(checkedKeys.value);
      for (const item of targets) {
        if (!failedPaths.has(item.path)) {
          next.delete(itemKey(item.path, false));
        }
      }
      checkedKeys.value = next;
      if (res.failed.length === 0) {
        showToast(t('git.discardBatchSuccess', { count: res.succeededCount }), 'info');
      } else {
        showToast(
          t('git.discardBatchPartial', {
            succeeded: res.succeededCount,
            failed: res.failed.length,
            firstReason: res.failed[0].reason,
          }),
          'error',
        );
      }
    }
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
  } finally {
    discardTargets.value = [];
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
      <!-- 变更路径服务端检索框：面对数万改动的大仓可直接由后端精准定位任意文件 -->
      <div v-if="showStatusSearchBar" class="changes-search-bar">
        <input
          type="text"
          class="changes-search-input"
          :value="git.statusSearch"
          :placeholder="t('git.searchChangesPlaceholder')"
          @input="handleStatusSearchInput"
        />
        <button
          v-if="hasActiveStatusSearch"
          type="button"
          class="changes-search-clear"
          :aria-label="t('git.clearSelection')"
          @click="clearStatusSearch"
        >
          x
        </button>
      </div>

      <div ref="changesListRef" class="changes-lists">
        <!-- 工作区完全干净时的极简状态卡：收起空的暂存/未暂存分区与提交表单，避免死控件占位 -->
        <section v-if="!hasAnyRepoChanges && !hasActiveStatusSearch" class="clean-workspace-card">
          <div class="clean-workspace-icon" aria-hidden="true">
            <svg viewBox="0 0 24 24" width="16" height="16" stroke="currentColor" stroke-width="2.2" fill="none" stroke-linecap="round" stroke-linejoin="round">
              <polyline points="20 6 9 17 4 12"></polyline>
            </svg>
          </div>
          <div class="clean-workspace-text">
            <div class="clean-workspace-title">{{ t('git.workingTreeClean') }}</div>
            <div class="clean-workspace-sub">{{ t('git.workingTreeCleanSub') }}</div>
          </div>
        </section>

        <!-- 搜索过滤无匹配结果时的轻量提示 -->
        <section v-else-if="hasActiveStatusSearch && git.files.length === 0 && !git.loadingStatus" class="clean-workspace-card">
          <div class="clean-workspace-text">
            <div class="clean-workspace-title">{{ t('git.noMatchingChanges') }}</div>
            <div class="clean-workspace-sub">{{ t('git.noMatchingChangesSub') }}</div>
          </div>
        </section>

        <!-- 已暂存分组（仅存在已暂存文件时显现） -->
        <section v-if="stagedFiles.length > 0" class="change-group">
          <div class="group-header has-checkbox">
            <input
              type="checkbox"
              class="file-checkbox"
              :checked="allStagedChecked"
              :indeterminate="stagedIndeterminate"
              :aria-label="t('git.selectAllStaged')"
              :title="t('git.selectAllStaged')"
              @change="toggleGroupCheck(true, ($event.target as HTMLInputElement).checked)"
            />
            <span class="group-title">
              {{ t('git.stagedChanges') }}
              <span class="group-count">{{ stagedFiles.length }}</span>
              <span v-if="checkedStagedFiles.length > 0" class="group-selected-pill">
                {{ t('git.groupSelectedShort', { count: checkedStagedFiles.length }) }}
              </span>
            </span>
            <button
              v-if="!hasSelection"
              type="button"
              class="mini-action-btn"
              :disabled="!!git.busyAction"
              :title="t('git.unstageAll')"
              @click="handleUnstageAll"
            >
              {{ t('git.unstageAll') }}
            </button>
          </div>
          <div
            v-for="file in stagedFiles"
            :key="itemKey(file.path, true)"
            class="file-row"
            :class="{
              active: selectedKey === itemKey(file.path, true),
              checked: isFileChecked(file.path, true),
            }"
            @click="selectFile(file, true)"
          >
            <input
              type="checkbox"
              class="file-checkbox"
              :checked="isFileChecked(file.path, true)"
              :aria-label="file.path"
              @click.stop
              @change="toggleFileCheck(file.path, true, ($event.target as HTMLInputElement).checked)"
            />
            <span class="status-pill" :class="`st-${(file.stagedStatus || file.status).toLowerCase()}`">
              {{ file.stagedStatus || file.status }}
            </span>
            <div class="file-name-wrap" :title="file.path">
              <span class="file-base">{{ fileBase(file.path) }}</span>
              <span v-if="fileDir(file.path)" class="file-dir">{{ fileDir(file.path) }}</span>
            </div>
            <div v-if="!hasSelection" class="row-actions" @click.stop>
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

        <!-- 未暂存 / 新增分组（仅存在未暂存文件时显现） -->
        <section v-if="unstagedFiles.length > 0" class="change-group">
          <div class="group-header has-checkbox">
            <input
              type="checkbox"
              class="file-checkbox"
              :checked="allUnstagedChecked"
              :indeterminate="unstagedIndeterminate"
              :aria-label="t('git.selectAllUnstaged')"
              :title="t('git.selectAllUnstaged')"
              @change="toggleGroupCheck(false, ($event.target as HTMLInputElement).checked)"
            />
            <span class="group-title">
              {{ t('git.unstagedChanges') }}
              <span class="group-count">{{ unstagedFiles.length }}</span>
              <span v-if="checkedUnstagedFiles.length > 0" class="group-selected-pill">
                {{ t('git.groupSelectedShort', { count: checkedUnstagedFiles.length }) }}
              </span>
            </span>
            <button
              v-if="!hasSelection"
              type="button"
              class="mini-action-btn"
              :disabled="!!git.busyAction"
              :title="t('git.stageAll')"
              @click="handleStageAll"
            >
              {{ t('git.stageAll') }}
            </button>
          </div>
          <div
            v-for="file in unstagedFiles"
            :key="itemKey(file.path, false)"
            class="file-row"
            :class="{
              active: selectedKey === itemKey(file.path, false),
              checked: isFileChecked(file.path, false),
            }"
            @click="selectFile(file, false)"
          >
            <input
              type="checkbox"
              class="file-checkbox"
              :checked="isFileChecked(file.path, false)"
              :aria-label="file.path"
              @click.stop
              @change="toggleFileCheck(file.path, false, ($event.target as HTMLInputElement).checked)"
            />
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
            <div v-if="!hasSelection" class="row-actions" @click.stop>
              <button
                v-if="!file.conflicted"
                type="button"
                class="row-icon-btn danger"
                :title="t('git.discard')"
                :disabled="!!git.busyAction"
                @click="requestDiscardFiles([file])"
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

        <!-- 无限滚动续载哨兵：仅当还有后续批次或正在续载时出现，滚到底自动拉取下一批 -->
        <div
          v-if="git.hasMoreFiles || git.loadingMoreFiles"
          ref="changesSentinelRef"
          class="infinite-sentinel"
        >
          {{
            git.loadingMoreFiles
              ? t('git.loadingMoreFiles')
              : t('git.filesLoadedProgress', {
                  loaded: git.files.length,
                  total: git.statusTotalMatched,
                })
          }}
        </div>
      </div>

      <!-- 工作区储藏（Git Stash）独立停靠区：脱离上方无限滚动流，默认单行折叠，展开自带内部滚动且限高 -->
      <section v-if="showStashGroup" class="change-group stash-group">
        <div class="group-header stash-header clickable" @click="stashExpanded = !stashExpanded">
          <span class="group-title">
            {{ t('git.stashTitle') }}
            <span class="group-count">{{ git.stashes.length }}</span>
          </span>
          <span class="stash-header-right" @click.stop>
            <button
              v-if="canPushStash"
              type="button"
              class="mini-action-btn"
              :title="t('git.stashPushTooltip')"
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

        <div
          v-if="showStashForm || stashExpanded"
          class="stash-body"
          :class="{ tall: !hasAnyRepoChanges }"
        >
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

              <!-- 仅当点击选中并展开该条储藏时才显现弹出/应用/丢弃操作按钮，平时保持摘要清爽 -->
              <div v-if="expandedStashIndex === item.index" class="stash-row-actions" @click.stop>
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
        </div>
      </section>

      <!-- 提交操作区：仅存在待提交文件改动时显现，工作区干净时不占底部空间 -->
      <div v-if="hasAnyRepoChanges" class="commit-box">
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
              : totalStagedForCommit > 0
                ? t('git.commitStaged', { count: totalStagedForCommit })
                : t('git.commitAll', { count: totalChangesForCommit })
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

      <!-- 底部上下文浮动批量操作条：对齐归档管理页交互，仅勾选 >= 1 个变更文件时滑入 -->
      <Transition name="batch-dock">
        <div
          v-if="hasSelection"
          class="floating-batch-bar"
          role="region"
          :aria-label="t('git.selectedFilesCount', { count: checkedTotalCount })"
        >
          <span class="dock-count">
            {{ t('git.selectedFilesCount', { count: checkedTotalCount }) }}
          </span>
          <button
            type="button"
            class="dock-clear-btn"
            :disabled="!!git.busyAction"
            @click="clearSelection"
          >
            {{ t('git.clearSelection') }}
          </button>
          <span class="dock-divider" aria-hidden="true"></span>
          <button
            v-if="checkedUnstagedFiles.length > 0"
            type="button"
            class="dock-btn primary"
            :disabled="!!git.busyAction"
            @click="handleBatchStageSelected"
          >
            <svg viewBox="0 0 24 24" width="13" height="13" stroke="currentColor" stroke-width="2.2" fill="none" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <line x1="12" y1="5" x2="12" y2="19"></line>
              <line x1="5" y1="12" x2="19" y2="12"></line>
            </svg>
            <span>
              {{
                checkedStagedFiles.length > 0
                  ? t('git.batchStageCount', { count: checkedUnstagedFiles.length })
                  : t('git.batchStage')
              }}
            </span>
          </button>
          <button
            v-if="checkedStagedFiles.length > 0"
            type="button"
            class="dock-btn"
            :class="checkedUnstagedFiles.length === 0 ? 'primary' : 'secondary'"
            :disabled="!!git.busyAction"
            @click="handleBatchUnstageSelected"
          >
            <svg viewBox="0 0 24 24" width="13" height="13" stroke="currentColor" stroke-width="2.2" fill="none" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <line x1="5" y1="12" x2="19" y2="12"></line>
            </svg>
            <span>
              {{
                checkedUnstagedFiles.length > 0
                  ? t('git.batchUnstageCount', { count: checkedStagedFiles.length })
                  : t('git.batchUnstage')
              }}
            </span>
          </button>
          <button
            v-if="checkedDiscardableFiles.length > 0"
            type="button"
            class="dock-btn danger"
            :disabled="!!git.busyAction"
            @click="requestDiscardFiles(checkedDiscardableFiles)"
          >
            <svg viewBox="0 0 24 24" width="13" height="13" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <path d="M3 7v6h6"></path>
              <path d="M21 17a9 9 0 0 0-9-9 9 9 0 0 0-6 2.3L3 13"></path>
            </svg>
            <span>
              {{
                checkedDiscardableFiles.length !== checkedTotalCount
                  ? t('git.batchDiscardCount', { count: checkedDiscardableFiles.length })
                  : t('git.batchDiscard')
              }}
            </span>
          </button>
        </div>
      </Transition>
    </main>

    <ConfirmModal
      :open="discardTargets.length > 0"
      :title="discardModalTitle"
      :message="discardModalMessage"
      :warning="discardModalWarning"
      :confirm-text="t('git.discard')"
      :cancel-text="t('settings.actions.cancel')"
      confirm-kind="danger"
      :loading="git.busyAction === 'discard'"
      @cancel="discardTargets = []"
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
  gap: 8px;
  min-height: 0;
}

.changes-search-bar {
  position: relative;
  display: flex;
  align-items: center;
  flex-shrink: 0;
}

.changes-search-input {
  width: 100%;
  height: 28px;
  padding: 0 24px 0 9px;
  border: 1px solid var(--glass-border);
  border-radius: var(--radius-sm);
  background: var(--bg-panel);
  color: var(--text-main);
  font-size: 0.76rem;
}

.changes-search-input:focus {
  outline: none;
  border-color: var(--accent-blue);
}

.changes-search-clear {
  position: absolute;
  right: 5px;
  width: 18px;
  height: 18px;
  border: none;
  border-radius: 4px;
  background: transparent;
  color: var(--text-muted);
  font-size: 0.74rem;
  cursor: pointer;
  display: inline-flex;
  align-items: center;
  justify-content: center;
}

.changes-search-clear:hover {
  background: var(--surface-1);
  color: var(--text-main);
}

.infinite-sentinel {
  padding: 8px 6px 10px;
  text-align: center;
  font-size: 0.71rem;
  color: var(--text-faint);
  font-variant-numeric: tabular-nums;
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

.clean-workspace-card {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 14px 12px;
  background: var(--bg-panel);
  border: 1px solid var(--glass-border-subtle);
  border-radius: var(--radius-md);
}

.clean-workspace-icon {
  width: 30px;
  height: 30px;
  border-radius: 999px;
  background: rgba(22, 163, 74, 0.12);
  color: #16a34a;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  flex-shrink: 0;
}

.clean-workspace-text {
  display: flex;
  flex-direction: column;
  gap: 2px;
  min-width: 0;
}

.clean-workspace-title {
  font-size: 0.8rem;
  font-weight: 600;
  color: var(--text-main);
}

.clean-workspace-sub {
  font-size: 0.72rem;
  color: var(--text-muted);
  line-height: 1.4;
}

.change-group {
  background: var(--bg-panel);
  border: 1px solid var(--glass-border-subtle);
  border-radius: var(--radius-md);
  padding: 0 8px 8px;
  display: flex;
  flex-direction: column;
  gap: 2px;
}

.change-group.stash-group {
  flex-shrink: 0;
  padding: 6px 8px;
}

.group-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 2px 4px 6px;
}

.group-header.stash-header {
  padding: 2px 4px;
}

.stash-body {
  margin-top: 6px;
  padding-top: 6px;
  border-top: 1px solid var(--glass-border-subtle);
  max-height: min(32vh, 220px);
  overflow-y: auto;
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.stash-body.tall {
  max-height: min(56vh, 420px);
}

.group-header.has-checkbox {
  position: sticky;
  top: 0;
  z-index: 2;
  background: var(--bg-panel);
  justify-content: flex-start;
  gap: 7px;
  padding: 9px 6px 7px;
  margin-bottom: 3px;
  border-bottom: 1px solid var(--glass-border-subtle);
  border-radius: var(--radius-md) var(--radius-md) 0 0;
}

.group-header.has-checkbox .group-title {
  flex: 1;
  min-width: 0;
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

.group-selected-pill {
  flex-shrink: 0;
  padding: 1px 6px;
  border-radius: 999px;
  background: color-mix(in srgb, var(--accent-blue) 12%, transparent);
  color: var(--accent-blue);
  font-size: 0.67rem;
  font-weight: 600;
}

.file-checkbox {
  width: 14px;
  height: 14px;
  margin: 0;
  flex-shrink: 0;
  accent-color: var(--btn-primary-bg);
  cursor: pointer;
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

.file-row.checked {
  background: var(--surface-1);
  box-shadow: inset 2px 0 0 var(--text-main);
}

.file-row.checked.active {
  background: color-mix(in srgb, var(--accent-blue) 12%, var(--surface-1));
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
  position: relative;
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

/* ── 底部上下文浮动批量操作条（对齐 ArchiveManager 归档管理页设计语言） ── */
.floating-batch-bar {
  position: absolute;
  left: 50%;
  bottom: 18px;
  transform: translateX(-50%);
  z-index: 25;
  display: inline-flex;
  align-items: center;
  gap: 10px;
  padding: 8px 14px;
  border-radius: 12px;
  background: var(--surface-overlay);
  border: 1px solid var(--border-strong);
  box-shadow: var(--shadow-lg);
  white-space: nowrap;
}

.dock-count {
  font-size: 0.78rem;
  font-weight: 600;
  color: var(--text-main);
  font-variant-numeric: tabular-nums;
}

.dock-clear-btn {
  padding: 2px 6px;
  border: none;
  border-radius: 5px;
  background: transparent;
  color: var(--text-muted);
  font-size: 0.74rem;
  cursor: pointer;
}

.dock-clear-btn:hover:not(:disabled) {
  color: var(--text-main);
  background: var(--surface-1);
}

.dock-divider {
  width: 1px;
  height: 16px;
  background: var(--border-color);
}

.dock-btn {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  height: 28px;
  padding: 0 11px;
  border-radius: 7px;
  font-size: 0.76rem;
  font-weight: 500;
  cursor: pointer;
  transition: background var(--transition-fast), border-color var(--transition-fast),
    color var(--transition-fast);
}

.dock-btn.primary {
  background: var(--btn-primary-bg);
  border: 1px solid transparent;
  color: var(--btn-primary-fg);
}

.dock-btn.primary:hover:not(:disabled) {
  background: var(--btn-primary-bg-hover);
}

.dock-btn.secondary {
  background: var(--bg-panel);
  border: 1px solid var(--border-color);
  color: var(--text-main);
}

.dock-btn.secondary:hover:not(:disabled) {
  background: var(--surface-1);
  border-color: var(--border-strong);
}

.dock-btn.danger {
  background: transparent;
  border: 1px solid var(--border-danger);
  color: var(--accent-red);
}

.dock-btn.danger:hover:not(:disabled) {
  background: var(--surface-danger);
  border-color: var(--surface-danger);
  color: var(--text-on-danger);
}

.dock-btn:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}

.batch-dock-enter-active,
.batch-dock-leave-active {
  transition: opacity 0.18s ease, transform 0.18s ease;
}

.batch-dock-enter-from,
.batch-dock-leave-to {
  opacity: 0;
  transform: translate(-50%, 10px);
}
</style>
