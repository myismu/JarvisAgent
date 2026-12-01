<!--
# GitLogTab.vue — Git 提交历史、SVG 分支拓扑图与分支管理页

三栏布局复刻主流 Git Log 体验：
- 左栏：本地分支（支持一键切换与新建分支）、远程分支、Tags 筛选树
- 中栏：搜索栏 + SVG 连续分支拓扑图（当前 HEAD 绿色双圈标识）+ 提交列表
- 右栏：选中提交的改动文件树、提交全文与单文件 Diff 切换预览

## Key Exports
- `GitLogTab`: 提交历史与分支管理分页组件
-->
<script setup lang="ts">
import { computed, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import { useGitStore } from '../../stores/git';
import { useGitHubStore } from '../../stores/github';
import { showToast } from '../../composables/useToast';
import { extractCommandErrorCode, extractCommandErrorMessage } from '../../utils/commandError';
import { computeGitGraphLayout } from './gitGraphLayout';
import ConfirmModal from '../common/ConfirmModal.vue';
import GitDiffViewer from './GitDiffViewer.vue';
import GitReleaseModal from './GitReleaseModal.vue';
import type { GitBranchItem, GitCommitFile, GitDiffResponse } from '../../types';

const ROW_HEIGHT = 34;
const LANE_WIDTH = 16;
const GRAPH_PAD_X = 12;

const emit = defineEmits<{
  (e: 'go-changes'): void;
}>();

const { t } = useI18n();
const git = useGitStore();
const github = useGitHubStore();

/** 当前仓库是否处于尚无首次提交的空仓库状态（unborn HEAD） */
const isUnbornRepo = computed(() => Boolean(git.summary?.isUnborn));

const selectedHash = ref<string | null>(null);
const selectedCommitFile = ref<GitCommitFile | null>(null);
const commitFileDiff = ref<GitDiffResponse | null>(null);
const diffLoading = ref(false);
const showCreateBranch = ref(false);
const newBranchName = ref('');
const newBranchCheckout = ref(true);
const renameTargetBranch = ref<GitBranchItem | null>(null);
const renameBranchName = ref('');
const pendingMergeBranch = ref<GitBranchItem | null>(null);
const mergeNoFf = ref(false);
const pendingDeleteBranch = ref<GitBranchItem | null>(null);
const deleteRemoteBranch = ref(false);
const forceDeletePending = ref(false);
const showCreateTag = ref(false);
const newTagName = ref('');
const newTagMessage = ref('');
const newTagTarget = ref<{ hash: string; shortHash: string } | null>(null);
const pendingPushTag = ref<GitBranchItem | null>(null);
const pendingDeleteTag = ref<GitBranchItem | null>(null);
const releaseTagTarget = ref<string | null>(null);
const tagsExpanded = ref(false);
const remotesExpanded = ref(true);
let searchTimer: ReturnType<typeof setTimeout> | null = null;

const graphLayout = computed(() => computeGitGraphLayout(git.commits));
const graphWidth = computed(() =>
  Math.max(40, Math.min(180, GRAPH_PAD_X * 2 + graphLayout.value.maxLanes * LANE_WIDTH)),
);

const laneX = (lane: number) => GRAPH_PAD_X + lane * LANE_WIDTH;

/** 生成上半段或下半段平滑路径（同列画直线，跨列画三次贝塞尔曲线） */
function edgePath(fromLane: number, toLane: number, half: 'top' | 'bottom'): string {
  const x1 = laneX(fromLane);
  const x2 = laneX(toLane);
  const midY = ROW_HEIGHT / 2;
  if (half === 'top') {
    if (x1 === x2) return `M ${x1} 0 L ${x2} ${midY}`;
    return `M ${x1} 0 C ${x1} ${midY * 0.55}, ${x2} ${midY * 0.45}, ${x2} ${midY}`;
  }
  if (x1 === x2) return `M ${x1} ${midY} L ${x2} ${ROW_HEIGHT}`;
  return `M ${x1} ${midY} C ${x1} ${midY + midY * 0.45}, ${x2} ${midY + midY * 0.55}, ${x2} ${ROW_HEIGHT}`;
}

async function selectCommit(hash: string) {
  selectedHash.value = hash;
  selectedCommitFile.value = null;
  commitFileDiff.value = null;
  try {
    await git.loadCommitDetail(hash);
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
  }
}

async function selectFileInCommit(file: GitCommitFile) {
  if (!selectedHash.value) return;
  selectedCommitFile.value = file;
  diffLoading.value = true;
  try {
    commitFileDiff.value = await git.fetchCommitFileDiff(selectedHash.value, file.path);
  } catch (err) {
    commitFileDiff.value = null;
    showToast(extractCommandErrorMessage(err), 'error');
  } finally {
    diffLoading.value = false;
  }
}

// 提交列表加载后默认选中首条，确保右栏不空着
watch(
  () => git.commits,
  (list) => {
    if (list.length === 0) {
      selectedHash.value = null;
      selectedCommitFile.value = null;
      commitFileDiff.value = null;
      return;
    }
    if (!selectedHash.value || !list.some((c) => c.hash === selectedHash.value)) {
      void selectCommit(list[0].hash);
    }
  },
  { immediate: true },
);

async function selectBranchFilter(branch: string | null) {
  git.filterBranch = branch;
  try {
    await git.refreshLog(false);
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
  }
}

function handleSearchInput(e: Event) {
  git.searchQuery = (e.target as HTMLInputElement).value;
  if (searchTimer) clearTimeout(searchTimer);
  searchTimer = setTimeout(() => {
    void git.refreshLog(false);
  }, 280);
}

async function handleCheckout(branch: GitBranchItem) {
  if (branch.isCurrent) return;
  try {
    const res = await git.checkoutBranch(branch.name, branch.isRemote);
    showToast(res.message, 'info');
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
  }
}

async function handleCreateBranch() {
  const name = newBranchName.value.trim();
  if (!name) return;
  try {
    const res = await git.createBranch(name, null, newBranchCheckout.value);
    showToast(res.message, 'info');
    newBranchName.value = '';
    showCreateBranch.value = false;
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
  }
}

function openCreateBranch() {
  if (isUnbornRepo.value) return;
  showCreateTag.value = false;
  renameTargetBranch.value = null;
  showCreateBranch.value = !showCreateBranch.value;
}

function openRenameBranch(branch: GitBranchItem) {
  showCreateBranch.value = false;
  showCreateTag.value = false;
  if (renameTargetBranch.value?.name === branch.name) {
    renameTargetBranch.value = null;
    renameBranchName.value = '';
    return;
  }
  renameTargetBranch.value = branch;
  renameBranchName.value = branch.name;
}

function closeRenameBranch() {
  renameTargetBranch.value = null;
  renameBranchName.value = '';
}

async function handleRenameBranch() {
  const target = renameTargetBranch.value;
  const nextName = renameBranchName.value.trim();
  if (!target || !nextName) return;
  if (nextName === target.name) {
    closeRenameBranch();
    return;
  }
  try {
    const res = target.isUnborn
      ? await git.renameInitialBranch(nextName)
      : await git.renameBranch(target.name, nextName);
    if (git.filterBranch === target.name) {
      git.filterBranch = target.isUnborn ? null : nextName;
    }
    showToast(res.message, 'info');
    closeRenameBranch();
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
  }
}

function openMergeBranch(branch: GitBranchItem) {
  if (branch.isCurrent || branch.isUnborn) return;
  pendingMergeBranch.value = branch;
  mergeNoFf.value = false;
}

function closeMergeBranch() {
  pendingMergeBranch.value = null;
  mergeNoFf.value = false;
}

async function executeMergeBranch() {
  const target = pendingMergeBranch.value;
  if (!target) return;
  try {
    const res = await git.mergeBranch(target.name, mergeNoFf.value);
    closeMergeBranch();
    if (res.status === 'conflicted') {
      showToast(res.message, 'error');
      emit('go-changes');
    } else {
      showToast(res.message, 'info');
    }
  } catch (err) {
    if (extractCommandErrorCode(err) === 'CONFIG_ERROR') {
      const latest = await git.refreshIdentity();
      if (!latest?.configured) {
        git.openIdentityModal('merge', executeMergeBranch);
        return;
      }
    }
    showToast(extractCommandErrorMessage(err), 'error');
  }
}

async function confirmMergeBranch() {
  if (!pendingMergeBranch.value) return;
  const ready = await git.ensureIdentityForAction('merge', executeMergeBranch);
  if (!ready) return;
  await executeMergeBranch();
}

function openDeleteBranch(branch: GitBranchItem) {
  if (branch.isCurrent || branch.isUnborn) return;
  pendingDeleteBranch.value = branch;
  deleteRemoteBranch.value = false;
  forceDeletePending.value = false;
}

function closeDeleteBranch() {
  pendingDeleteBranch.value = null;
  deleteRemoteBranch.value = false;
  forceDeletePending.value = false;
}

async function confirmDeleteBranch() {
  const target = pendingDeleteBranch.value;
  if (!target) return;
  const previousFilter = git.filterBranch;
  if (git.filterBranch === target.name) {
    git.filterBranch = null;
  }
  try {
    const res = await git.deleteBranch(
      target.name,
      forceDeletePending.value,
      Boolean(target.upstream) && deleteRemoteBranch.value,
    );
    showToast(res.message, 'info');
    closeDeleteBranch();
  } catch (err) {
    git.filterBranch = previousFilter;
    const msg = extractCommandErrorMessage(err);
    // 安全删除 `-d` 命中未合并提交时，在弹窗内升级为强制删除 `-D` 二次确认
    if (!forceDeletePending.value && msg.includes('NOT_FULLY_MERGED')) {
      forceDeletePending.value = true;
      return;
    }
    showToast(msg, 'error');
  }
}

function openCreateTagForHead() {
  if (isUnbornRepo.value) return;
  showCreateBranch.value = false;
  renameTargetBranch.value = null;
  newTagTarget.value = null;
  showCreateTag.value = true;
  tagsExpanded.value = true;
}

function openCreateTagForCommit(hash: string, shortHash: string) {
  showCreateBranch.value = false;
  renameTargetBranch.value = null;
  newTagTarget.value = { hash, shortHash };
  showCreateTag.value = true;
  tagsExpanded.value = true;
}

function closeCreateTag() {
  showCreateTag.value = false;
  newTagTarget.value = null;
}

async function executeCreateTag() {
  const name = newTagName.value.trim();
  if (!name) return;
  const msg = newTagMessage.value.trim() || null;
  try {
    const res = await git.createTag(name, newTagTarget.value?.hash ?? null, msg);
    showToast(res.message, 'info');
    newTagName.value = '';
    newTagMessage.value = '';
    newTagTarget.value = null;
    showCreateTag.value = false;
    tagsExpanded.value = true;
  } catch (err) {
    if (msg && extractCommandErrorCode(err) === 'CONFIG_ERROR') {
      const latest = await git.refreshIdentity();
      if (!latest?.configured) {
        git.openIdentityModal('tag', executeCreateTag);
        return;
      }
    }
    showToast(extractCommandErrorMessage(err), 'error');
  }
}

async function handleCreateTag() {
  const name = newTagName.value.trim();
  if (!name) return;
  // 附注标签（填写了说明）会写入 tagger 身份，前置检查并在未配置时弹窗引导
  if (newTagMessage.value.trim().length > 0) {
    const ready = await git.ensureIdentityForAction('tag', executeCreateTag);
    if (!ready) return;
  }
  await executeCreateTag();
}

async function confirmPushTag() {
  const target = pendingPushTag.value;
  if (!target) return;
  try {
    const res = await git.pushTag(target.name);
    showToast(res.message, 'info');
    pendingPushTag.value = null;
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
  }
}

async function confirmDeleteTag() {
  const target = pendingDeleteTag.value;
  if (!target) return;
  try {
    // 若当前正按该标签筛选提交历史，先复位筛选避免删除后刷新报错
    if (git.filterBranch === target.name) {
      git.filterBranch = null;
    }
    const res = await git.deleteTag(target.name);
    showToast(res.message, 'info');
    pendingDeleteTag.value = null;
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
  }
}

async function copyHash(hash: string) {
  try {
    await navigator.clipboard.writeText(hash);
    showToast(t('git.hashCopied'), 'info');
  } catch {
    // 忽略剪贴板权限异常
  }
}

function formatCommitTime(unixSec: number): string {
  if (!unixSec) return '';
  const date = new Date(unixSec * 1000);
  const diffSec = Math.floor((Date.now() - date.getTime()) / 1000);
  if (diffSec < 60) return t('git.justNow');
  if (diffSec < 3600) return t('git.minutesAgo', { count: Math.floor(diffSec / 60) });
  if (diffSec < 86400) return t('git.hoursAgo', { count: Math.floor(diffSec / 3600) });
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${date.getFullYear()}/${pad(date.getMonth() + 1)}/${pad(date.getDate())} ${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

/** 识别引用标签类型以区分视觉样式（HEAD/本地分支/远程分支/Tag） */
function refBadgeClass(raw: string): string {
  if (raw.startsWith('HEAD -> ')) return 'ref-head';
  if (raw.startsWith('tag: ')) return 'ref-tag';
  if (raw.includes('/')) return 'ref-remote';
  return 'ref-local';
}

function refBadgeText(raw: string): string {
  if (raw.startsWith('HEAD -> ')) return raw.slice(8);
  if (raw.startsWith('tag: ')) return raw.slice(5);
  return raw;
}
</script>

<template>
  <div class="git-log-tab">
    <!-- 左栏：分支与标签树 -->
    <aside class="refs-sidebar">
      <div class="refs-header">
        <span class="refs-title">{{ t('git.branchesTitle') }}</span>
      </div>

      <!-- 内联重命名本地分支表单（兼容未提交初始分支与常规本地分支） -->
      <div v-if="renameTargetBranch" class="new-branch-box kind-rename">
        <div class="inline-form-title rename">
          {{
            renameTargetBranch.isUnborn
              ? t('git.renameInitialBranchTitle')
              : t('git.renameBranchTitle', { branch: renameTargetBranch.name })
          }}
        </div>
        <div v-if="renameTargetBranch.isUnborn" class="inline-form-hint">
          {{ t('git.renameInitialBranchHint') }}
        </div>
        <input
          v-model="renameBranchName"
          type="text"
          class="new-branch-input"
          :placeholder="
            renameTargetBranch.isUnborn
              ? t('git.renameInitialBranchPlaceholder')
              : t('git.renameBranchPlaceholder')
          "
          @keydown.enter.prevent="handleRenameBranch"
        />
        <div class="new-branch-actions">
          <button type="button" class="mini-btn" @click="closeRenameBranch">
            {{ t('settings.actions.cancel') }}
          </button>
          <button
            type="button"
            class="mini-btn primary"
            :disabled="!renameBranchName.trim() || !!git.busyAction"
            @click="handleRenameBranch"
          >
            {{ t('git.save') }}
          </button>
        </div>
      </div>

      <!-- 内联新建分支表单 -->
      <div v-if="showCreateBranch && !isUnbornRepo" class="new-branch-box kind-branch">
        <div class="inline-form-title branch">{{ t('git.createBranchTitle') }}</div>
        <input
          v-model="newBranchName"
          type="text"
          class="new-branch-input"
          :placeholder="t('git.newBranchPlaceholder')"
          @keydown.enter.prevent="handleCreateBranch"
        />
        <label class="new-branch-check">
          <input v-model="newBranchCheckout" type="checkbox" />
          <span>{{ t('git.checkoutAfterCreate') }}</span>
        </label>
        <div class="new-branch-actions">
          <button type="button" class="mini-btn" @click="showCreateBranch = false">
            {{ t('settings.actions.cancel') }}
          </button>
          <button
            type="button"
            class="mini-btn primary"
            :disabled="!newBranchName.trim() || !!git.busyAction"
            @click="handleCreateBranch"
          >
            {{ t('git.create') }}
          </button>
        </div>
      </div>

      <!-- 内联新建标签表单（支持默认 HEAD 或指定某条历史提交） -->
      <div v-if="showCreateTag" class="new-branch-box kind-tag">
        <div class="inline-form-title tag">{{ t('git.createTagTitle') }}</div>
        <div class="tag-target-bar">
          <span class="tag-target-label">
            {{
              newTagTarget
                ? t('git.tagTargetCommit', { hash: newTagTarget.shortHash })
                : t('git.tagTargetHead')
            }}
          </span>
          <button
            v-if="newTagTarget"
            type="button"
            class="mini-link-btn"
            @click="newTagTarget = null"
          >
            {{ t('git.resetTagTargetHead') }}
          </button>
        </div>
        <input
          v-model="newTagName"
          type="text"
          class="new-branch-input"
          :placeholder="t('git.newTagPlaceholder')"
          @keydown.enter.prevent="handleCreateTag"
        />
        <input
          v-model="newTagMessage"
          type="text"
          class="new-branch-input"
          :placeholder="t('git.newTagMessagePlaceholder')"
          @keydown.enter.prevent="handleCreateTag"
        />
        <div class="new-branch-actions">
          <button type="button" class="mini-btn" @click="closeCreateTag">
            {{ t('settings.actions.cancel') }}
          </button>
          <button
            type="button"
            class="mini-btn primary"
            :disabled="!newTagName.trim() || !!git.busyAction"
            @click="handleCreateTag"
          >
            {{ t('git.create') }}
          </button>
        </div>
      </div>

      <div class="refs-scroll">
        <div
          class="ref-row all-branches-row"
          :class="{ active: git.filterBranch === null }"
          @click="selectBranchFilter(null)"
        >
          <span class="ref-name">{{ t('git.allBranches') }}</span>
        </div>

        <!-- 本地分支（新建分支入口与下方 Tags 的「+ 标签」保持对称；空仓库下禁用分叉并支持直接改名初始分支） -->
        <div class="ref-section-label">
          <span>{{ t('git.localBranches') }}</span>
          <button
            type="button"
            class="section-add-btn"
            :disabled="isUnbornRepo || !!git.busyAction"
            :title="isUnbornRepo ? t('git.newBranchDisabledUnborn') : t('git.newBranch')"
            @click="openCreateBranch"
          >
            + {{ t('git.newBranchShort') }}
          </button>
        </div>
        <div
          v-for="br in git.refs.localBranches"
          :key="`local:${br.name}`"
          class="ref-row"
          :class="{ active: git.filterBranch === br.name, current: br.isCurrent, unborn: br.isUnborn }"
          @click="selectBranchFilter(br.name)"
        >
          <span class="branch-dot" :class="{ current: br.isCurrent && !br.isUnborn, unborn: br.isUnborn }"></span>
          <span
            class="ref-name"
            :title="br.isUnborn ? `${br.name} - ${t('git.unbornBranchHint')}` : br.name"
          >
            {{ br.name }}
          </span>
          <span v-if="br.isUnborn" class="unborn-pill" :title="t('git.unbornBranchHint')">
            {{ t('git.unbornBadge') }}
          </span>
          <span v-if="br.ahead > 0" class="sync-tag up">↑{{ br.ahead }}</span>
          <span v-if="br.behind > 0" class="sync-tag down">↓{{ br.behind }}</span>
          <div class="branch-row-actions" :class="{ always: br.isUnborn }" @click.stop>
            <button
              v-if="br.isUnborn"
              type="button"
              class="row-mini-btn"
              :disabled="!!git.busyAction"
              :title="t('git.renameInitialBranchTooltip')"
              @click="openRenameBranch(br)"
            >
              {{ t('git.renameInitialBranchShort') }}
            </button>
            <template v-else-if="br.isCurrent">
              <button
                type="button"
                class="row-mini-btn"
                :disabled="!!git.busyAction"
                :title="t('git.renameBranchTooltip', { branch: br.name })"
                @click="openRenameBranch(br)"
              >
                {{ t('git.renameBranchShort') }}
              </button>
            </template>
            <template v-else>
              <button
                type="button"
                class="row-mini-btn"
                :disabled="!!git.busyAction"
                :title="t('git.switchBranch')"
                @click="handleCheckout(br)"
              >
                {{ t('git.switchShort') }}
              </button>
              <button
                type="button"
                class="row-mini-btn"
                :disabled="!!git.busyAction || Boolean(git.summary?.detached) || (git.summary?.conflictCount ?? 0) > 0"
                :title="t('git.mergeBranchTooltip', { source: br.name, target: git.summary?.branch ?? '' })"
                @click="openMergeBranch(br)"
              >
                {{ t('git.mergeShort') }}
              </button>
              <button
                type="button"
                class="row-mini-btn"
                :disabled="!!git.busyAction"
                :title="t('git.renameBranchTooltip', { branch: br.name })"
                @click="openRenameBranch(br)"
              >
                {{ t('git.renameBranchShort') }}
              </button>
              <button
                type="button"
                class="row-mini-btn danger"
                :disabled="!!git.busyAction"
                :title="t('git.deleteBranchTooltip', { branch: br.name })"
                @click="openDeleteBranch(br)"
              >
                {{ t('git.deleteBranchShort') }}
              </button>
            </template>
          </div>
        </div>

        <!-- 远程分支 -->
        <div
          v-if="git.refs.remoteBranches.length > 0"
          class="ref-section-label clickable"
          @click="remotesExpanded = !remotesExpanded"
        >
          <span>{{ t('git.remoteBranches') }} ({{ git.refs.remoteBranches.length }})</span>
          <span>{{ remotesExpanded ? '-' : '+' }}</span>
        </div>
        <template v-if="remotesExpanded">
          <div
            v-for="br in git.refs.remoteBranches"
            :key="`remote:${br.name}`"
            class="ref-row"
            :class="{ active: git.filterBranch === br.name }"
            @click="selectBranchFilter(br.name)"
          >
            <span class="ref-name muted" :title="br.name">{{ br.name }}</span>
            <button
              type="button"
              class="checkout-mini-btn"
              :disabled="!!git.busyAction"
              :title="t('git.checkoutRemote')"
              @click.stop="handleCheckout(br)"
            >
              {{ t('git.switchShort') }}
            </button>
          </div>
        </template>

        <!-- Tags（支持新建、按标签筛选、精准单标签推送与本地删除） -->
        <div
          class="ref-section-label clickable"
          @click="tagsExpanded = !tagsExpanded"
        >
          <span>Tags ({{ git.refs.tags.length }})</span>
          <span class="section-right-actions">
            <button
              type="button"
              class="section-add-btn"
              :disabled="isUnbornRepo || !!git.busyAction"
              :title="isUnbornRepo ? t('git.newTagDisabledUnborn') : t('git.newTagTooltip')"
              @click.stop="openCreateTagForHead"
            >
              + {{ t('git.newTagShort') }}
            </button>
            <span class="section-fold-sign">{{ tagsExpanded ? '-' : '+' }}</span>
          </span>
        </div>
        <template v-if="tagsExpanded">
          <div v-if="git.refs.tags.length === 0" class="ref-empty-hint">
            {{ t('git.noTags') }}
          </div>
          <div
            v-for="tag in git.refs.tags"
            :key="`tag:${tag.name}`"
            class="ref-row tag-row"
            :class="{ active: git.filterBranch === tag.name }"
            @click="selectBranchFilter(tag.name)"
          >
            <span class="tag-dot" aria-hidden="true"></span>
            <span
              class="ref-name muted"
              :title="tag.subject ? `${tag.name} (${tag.commitHash}) - ${tag.subject}` : `${tag.name} (${tag.commitHash})`"
            >
              {{ tag.name }}
            </span>
            <button
              v-if="github.currentRepoRef"
              type="button"
              class="checkout-mini-btn tag-push-btn"
              :disabled="!!git.busyAction"
              :title="t('github.releaseTagTooltip', { tag: tag.name })"
              @click.stop="releaseTagTarget = tag.name"
            >
              {{ t('github.releaseTagShort') }}
            </button>
            <button
              type="button"
              class="checkout-mini-btn tag-push-btn"
              :disabled="!!git.busyAction"
              :title="t('git.pushTagTooltip', { tag: tag.name })"
              @click.stop="pendingPushTag = tag"
            >
              {{ t('git.pushTagShort') }}
            </button>
            <button
              type="button"
              class="checkout-mini-btn tag-del-btn"
              :disabled="!!git.busyAction"
              :title="t('git.deleteTagTooltip', { tag: tag.name })"
              @click.stop="pendingDeleteTag = tag"
            >
              {{ t('git.deleteTagShort') }}
            </button>
          </div>
        </template>
      </div>
    </aside>

    <!-- 中栏：搜索栏 + SVG 分支拓扑图 + 提交列表 -->
    <section class="commits-pane">
      <div class="commits-toolbar">
        <input
          type="text"
          class="commits-search"
          :value="git.searchQuery"
          :placeholder="t('git.searchCommitsPlaceholder')"
          @input="handleSearchInput"
        />
        <span v-if="git.filterBranch" class="filter-chip">
          {{ git.filterBranch }}
          <button type="button" class="chip-clear" @click="selectBranchFilter(null)">x</button>
        </span>
      </div>

      <div class="commits-list">
        <div v-if="git.loadingLog && git.commits.length === 0" class="pane-empty">
          {{ t('git.loadingLog') }}
        </div>
        <div v-else-if="git.commits.length === 0 && isUnbornRepo" class="pane-empty empty-repo-guide">
          <p class="empty-guide-text">{{ t('git.emptyRepoLogHint') }}</p>
          <button type="button" class="go-changes-btn" @click="emit('go-changes')">
            {{ t('git.goToChanges') }}
          </button>
        </div>
        <div v-else-if="git.commits.length === 0" class="pane-empty">
          {{ t('git.noCommits') }}
        </div>

        <div
          v-for="row in graphLayout.rows"
          :key="row.commit.hash"
          class="commit-row"
          :class="{ active: selectedHash === row.commit.hash }"
          :style="{ height: `${ROW_HEIGHT}px` }"
          @click="selectCommit(row.commit.hash)"
        >
          <!-- SVG 分支拓扑切片 -->
          <svg
            class="graph-cell"
            :width="graphWidth"
            :height="ROW_HEIGHT"
            :viewBox="`0 0 ${graphWidth} ${ROW_HEIGHT}`"
            aria-hidden="true"
          >
            <path
              v-for="(e, idx) in row.topEdges"
              :key="`t-${idx}`"
              :d="edgePath(e.fromLane, e.toLane, 'top')"
              :stroke="e.color"
              stroke-width="2"
              fill="none"
              stroke-linecap="round"
            />
            <path
              v-for="(e, idx) in row.bottomEdges"
              :key="`b-${idx}`"
              :d="edgePath(e.fromLane, e.toLane, 'bottom')"
              :stroke="e.color"
              stroke-width="2"
              fill="none"
              stroke-linecap="round"
            />
            <!-- 当前 HEAD 节点用绿色双圈突出显示，普通节点用泳道实心圆点 -->
            <template v-if="row.commit.isHead">
              <circle
                :cx="laneX(row.lane)"
                :cy="ROW_HEIGHT / 2"
                r="6.2"
                fill="rgba(22, 163, 74, 0.2)"
                stroke="#16a34a"
                stroke-width="1.6"
              />
              <circle
                :cx="laneX(row.lane)"
                :cy="ROW_HEIGHT / 2"
                r="2.6"
                fill="#16a34a"
              />
            </template>
            <circle
              v-else
              :cx="laneX(row.lane)"
              :cy="ROW_HEIGHT / 2"
              r="3.8"
              :fill="row.color"
            />
          </svg>

          <div class="commit-main">
            <span
              v-for="refStr in row.commit.refs"
              :key="refStr"
              class="ref-badge"
              :class="refBadgeClass(refStr)"
            >
              {{ refBadgeText(refStr) }}
            </span>
            <span class="commit-subject" :title="row.commit.subject">{{ row.commit.subject }}</span>
          </div>

          <span class="commit-author">{{ row.commit.authorName }}</span>
          <span class="commit-time">{{ formatCommitTime(row.commit.authorTime) }}</span>
        </div>

        <button
          v-if="git.hasMoreCommits"
          type="button"
          class="load-more-btn"
          :disabled="git.loadingLog"
          @click="git.refreshLog(true)"
        >
          {{ git.loadingLog ? t('git.loadingLog') : t('git.loadMoreCommits') }}
        </button>
      </div>
    </section>

    <!-- 右栏：提交改动文件清单 + 详情/Diff 切换 -->
    <aside class="detail-pane">
      <div v-if="git.loadingDetail" class="pane-empty">{{ t('git.loadingDetail') }}</div>
      <div v-else-if="!git.selectedCommitDetail" class="pane-empty">
        {{ t('git.selectCommitHint') }}
      </div>

      <template v-else>
        <!-- 上半区：改动文件列表 -->
        <div class="detail-files-panel">
          <div class="detail-section-header">
            <span>{{ t('git.changedFiles') }} ({{ git.selectedCommitDetail.files.length }})</span>
            <button
              v-if="selectedCommitFile"
              type="button"
              class="mini-link-btn"
              @click="selectedCommitFile = null; commitFileDiff = null"
            >
              {{ t('git.backToCommitInfo') }}
            </button>
          </div>
          <div class="detail-files-list">
            <div
              v-for="f in git.selectedCommitDetail.files"
              :key="f.path"
              class="detail-file-row"
              :class="{ active: selectedCommitFile?.path === f.path }"
              @click="selectFileInCommit(f)"
            >
              <span class="status-pill" :class="`st-${f.status.toLowerCase()}`">{{ f.status }}</span>
              <span class="detail-file-path" :title="f.path">{{ f.path }}</span>
              <span class="detail-file-stats">
                <span v-if="f.additions > 0" class="stat-add">+{{ f.additions }}</span>
                <span v-if="f.deletions > 0" class="stat-del">-{{ f.deletions }}</span>
              </span>
            </div>
          </div>
        </div>

        <!-- 下半区：未选文件时显示提交元数据与全文，选中文件后显示该文件 Diff -->
        <div class="detail-bottom-panel">
          <GitDiffViewer
            v-if="selectedCommitFile"
            :diff="commitFileDiff"
            :loading="diffLoading"
          />
          <div v-else class="commit-info-card">
            <div class="commit-info-subject">{{ git.selectedCommitDetail.commit.subject }}</div>
            <div class="commit-info-meta">
              <button
                type="button"
                class="hash-pill"
                :title="t('git.copyHash')"
                @click="copyHash(git.selectedCommitDetail.commit.hash)"
              >
                {{ git.selectedCommitDetail.commit.shortHash }}
              </button>
              <button
                type="button"
                class="tag-commit-btn"
                :disabled="!!git.busyAction"
                :title="t('git.tagThisCommitTooltip')"
                @click="openCreateTagForCommit(git.selectedCommitDetail.commit.hash, git.selectedCommitDetail.commit.shortHash)"
              >
                + {{ t('git.tagThisCommit') }}
              </button>
              <span>{{ git.selectedCommitDetail.commit.authorName }}</span>
              <span>{{ formatCommitTime(git.selectedCommitDetail.commit.authorTime) }}</span>
            </div>
            <pre v-if="git.selectedCommitDetail.commit.body" class="commit-info-body">{{
              git.selectedCommitDetail.commit.body
            }}</pre>
            <div class="commit-info-tip">{{ t('git.clickFileForDiffHint') }}</div>
          </div>
        </div>
      </template>
    </aside>

    <!-- 单标签精准推送二次确认（防误触发发版 CI/CD） -->
    <ConfirmModal
      :open="!!pendingPushTag"
      :title="t('git.pushTagConfirmTitle')"
      :message="
        pendingPushTag
          ? t('git.pushTagConfirmMsg', {
              tag: pendingPushTag.name,
              hash: pendingPushTag.commitHash,
            }) + (pendingPushTag.subject ? `\n\n${pendingPushTag.subject}` : '')
          : ''
      "
      :warning="t('git.pushTagConfirmWarning')"
      :confirm-text="t('git.pushTagConfirmBtn')"
      confirm-kind="primary"
      :loading="git.busyAction === 'pushTag'"
      @confirm="confirmPushTag"
      @cancel="pendingPushTag = null"
    />

    <!-- 本地标签删除二次确认 -->
    <ConfirmModal
      :open="!!pendingDeleteTag"
      :title="t('git.deleteTagConfirmTitle')"
      :message="
        pendingDeleteTag ? t('git.deleteTagConfirmMsg', { tag: pendingDeleteTag.name }) : ''
      "
      :warning="t('git.deleteTagConfirmWarning')"
      :confirm-text="t('git.deleteTagConfirmBtn')"
      confirm-kind="danger"
      :loading="git.busyAction === 'deleteTag'"
      @confirm="confirmDeleteTag"
      @cancel="pendingDeleteTag = null"
    />

    <!-- 分支合并确认弹窗（支持勾选 --no-ff 保留合并记录） -->
    <ConfirmModal
      :open="!!pendingMergeBranch"
      :title="t('git.mergeBranchConfirmTitle')"
      message=""
      :warning="t('git.mergeBranchConfirmWarning')"
      :confirm-text="t('git.mergeBranchConfirmBtn')"
      :cancel-text="t('settings.actions.cancel')"
      confirm-kind="primary"
      :loading="git.busyAction === 'mergeBranch'"
      @confirm="confirmMergeBranch"
      @cancel="closeMergeBranch"
    >
      <template #message>
        <p class="modal-desc-text">
          {{
            pendingMergeBranch
              ? t('git.mergeBranchConfirmMsg', {
                  source: pendingMergeBranch.name,
                  target: git.summary?.branch ?? '',
                })
              : ''
          }}
        </p>
        <label class="modal-option-check">
          <input v-model="mergeNoFf" type="checkbox" :disabled="git.busyAction === 'mergeBranch'" />
          <span>{{ t('git.mergeNoFfOption') }}</span>
        </label>
      </template>
    </ConfirmModal>

    <!-- 分支删除确认弹窗（默认安全删除 -d，遇未合并提交时弹窗内升级为强制删除 -D 确认，可选同删远程分支） -->
    <ConfirmModal
      :open="!!pendingDeleteBranch"
      :title="
        forceDeletePending
          ? t('git.forceDeleteBranchTitle')
          : t('git.deleteBranchConfirmTitle')
      "
      message=""
      :warning="
        forceDeletePending
          ? t('git.forceDeleteBranchWarning', { branch: pendingDeleteBranch?.name ?? '' })
          : t('git.deleteBranchConfirmWarning')
      "
      :confirm-text="
        forceDeletePending
          ? t('git.forceDeleteBranchBtn')
          : t('git.deleteBranchConfirmBtn')
      "
      :cancel-text="t('settings.actions.cancel')"
      confirm-kind="danger"
      :loading="git.busyAction === 'deleteBranch'"
      @confirm="confirmDeleteBranch"
      @cancel="closeDeleteBranch"
    >
      <template #message>
        <p class="modal-desc-text">
          {{
            pendingDeleteBranch
              ? forceDeletePending
                ? t('git.forceDeleteBranchMsg', { branch: pendingDeleteBranch.name })
                : t('git.deleteBranchConfirmMsg', { branch: pendingDeleteBranch.name })
              : ''
          }}
        </p>
        <label v-if="pendingDeleteBranch?.upstream" class="modal-option-check">
          <input
            v-model="deleteRemoteBranch"
            type="checkbox"
            :disabled="git.busyAction === 'deleteBranch'"
          />
          <span>
            {{
              t('git.deleteRemoteBranchOption', {
                upstream: pendingDeleteBranch.upstream,
              })
            }}
          </span>
        </label>
      </template>
    </ConfirmModal>

    <GitReleaseModal
      :open="!!releaseTagTarget"
      :tag-name="releaseTagTarget ?? ''"
      @close="releaseTagTarget = null"
    />
  </div>
</template>

<style scoped>
.git-log-tab {
  display: flex;
  gap: 10px;
  flex: 1;
  min-height: 0;
  overflow: hidden;
}

/* 左栏：分支树 */
.refs-sidebar {
  width: 242px;
  flex-shrink: 0;
  background: var(--bg-panel);
  border: 1px solid var(--glass-border-subtle);
  border-radius: var(--radius-md);
  display: flex;
  flex-direction: column;
  min-height: 0;
  overflow: hidden;
}

.refs-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 8px 10px;
  border-bottom: 1px solid var(--glass-border-subtle);
}

.refs-title {
  font-size: 0.78rem;
  font-weight: 600;
  color: var(--text-main);
}

.new-branch-trigger {
  border: 1px solid var(--glass-border);
  background: var(--surface-1);
  color: var(--text-main);
  border-radius: var(--radius-sm);
  padding: 2px 7px;
  font-size: 0.72rem;
  cursor: pointer;
}

.new-branch-trigger:hover {
  border-color: var(--accent-blue);
  color: var(--accent-blue);
}

.new-branch-box {
  padding: 8px 10px;
  border-bottom: 1px solid var(--glass-border-subtle);
  background: var(--surface-1);
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.new-branch-input {
  height: 28px;
  border: 1px solid var(--glass-border);
  border-radius: var(--radius-sm);
  background: var(--bg-panel);
  color: var(--text-main);
  padding: 0 8px;
  font-size: 0.76rem;
}

.new-branch-check {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-size: 0.73rem;
  color: var(--text-muted);
}

.new-branch-actions {
  display: flex;
  justify-content: flex-end;
  gap: 6px;
}

.mini-btn {
  border: 1px solid var(--glass-border);
  background: var(--bg-panel);
  color: var(--text-main);
  border-radius: var(--radius-sm);
  padding: 2px 8px;
  font-size: 0.73rem;
  cursor: pointer;
}

.mini-btn.primary {
  background: var(--accent-blue);
  border-color: var(--accent-blue);
  color: #fff;
}

.mini-btn:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}

.refs-scroll {
  flex: 1;
  overflow-y: auto;
  padding: 6px;
}

.ref-section-label {
  display: flex;
  justify-content: space-between;
  padding: 8px 6px 4px;
  font-size: 0.7rem;
  font-weight: 600;
  color: var(--text-muted);
  text-transform: uppercase;
  letter-spacing: 0.03em;
}

.ref-section-label.clickable {
  cursor: pointer;
}

.ref-row {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 5px 6px;
  border-radius: var(--radius-sm);
  cursor: pointer;
  font-size: 0.78rem;
}

/* 分组下的子项（本地分支、远程分支、Tags）统一向右缩进，与分组标题拉开清晰层级 */
.ref-row:not(.all-branches-row) {
  padding-left: 16px;
}

.ref-row:hover {
  background: var(--bg-hover);
}

.ref-row.active {
  background: color-mix(in srgb, var(--accent-blue) 12%, transparent);
  color: var(--accent-blue);
}

.ref-row.current .ref-name {
  font-weight: 600;
}

.branch-dot {
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: var(--text-muted);
  opacity: 0.45;
  flex-shrink: 0;
}

.branch-dot.current {
  background: #16a34a;
  opacity: 1;
}

.branch-dot.unborn {
  background: transparent;
  border: 1.5px solid #d97706;
  opacity: 1;
}

.unborn-pill {
  font-size: 0.64rem;
  font-weight: 600;
  padding: 0 5px;
  border-radius: 999px;
  background: rgba(217, 119, 6, 0.14);
  color: #b45309;
  flex-shrink: 0;
  line-height: 1.45;
}

.rename-initial-btn {
  opacity: 1;
}

.ref-name {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-family: var(--font-mono);
  font-size: 0.75rem;
}

.ref-name.muted {
  color: var(--text-muted);
}

.sync-tag {
  font-family: var(--font-mono);
  font-size: 0.68rem;
  font-weight: 600;
  flex-shrink: 0;
}

.sync-tag.up {
  color: #16a34a;
}

.sync-tag.down {
  color: #d97706;
}

.branch-row-actions {
  display: none;
  align-items: center;
  gap: 3px;
  flex-shrink: 0;
}

.branch-row-actions.always,
.ref-row:hover .branch-row-actions {
  display: inline-flex;
}

.row-mini-btn {
  border: 1px solid var(--glass-border);
  background: var(--bg-panel);
  color: var(--text-muted);
  border-radius: 4px;
  padding: 1px 4px;
  font-size: 0.66rem;
  cursor: pointer;
  flex-shrink: 0;
}

.row-mini-btn:hover:not(:disabled) {
  color: var(--accent-blue);
  border-color: var(--accent-blue);
}

.row-mini-btn.danger:hover:not(:disabled) {
  color: #dc2626;
  border-color: #dc2626;
}

.row-mini-btn:disabled {
  opacity: 0.42;
  cursor: not-allowed;
}

.modal-desc-text {
  margin: 0;
  color: var(--text-soft);
  line-height: 1.65;
  font-size: 0.86rem;
  white-space: pre-wrap;
}

.modal-option-check {
  display: inline-flex;
  align-items: center;
  gap: 7px;
  font-size: 0.8rem;
  color: var(--text-main);
  cursor: pointer;
}

.checkout-mini-btn {
  border: 1px solid var(--glass-border);
  background: var(--bg-panel);
  color: var(--text-muted);
  border-radius: 4px;
  padding: 1px 5px;
  font-size: 0.68rem;
  cursor: pointer;
  opacity: 0;
  flex-shrink: 0;
}

.ref-row:hover .checkout-mini-btn {
  opacity: 1;
}

.checkout-mini-btn:hover:not(:disabled) {
  color: var(--accent-blue);
  border-color: var(--accent-blue);
}

/* 中栏：提交拓扑图 */
.commits-pane {
  flex: 1;
  min-width: 340px;
  background: var(--bg-panel);
  border: 1px solid var(--glass-border-subtle);
  border-radius: var(--radius-md);
  display: flex;
  flex-direction: column;
  min-height: 0;
  overflow: hidden;
}

.commits-toolbar {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 8px 10px;
  border-bottom: 1px solid var(--glass-border-subtle);
}

.commits-search {
  flex: 1;
  height: 28px;
  border: 1px solid var(--glass-border);
  border-radius: var(--radius-sm);
  background: var(--surface-1);
  color: var(--text-main);
  padding: 0 10px;
  font-size: 0.78rem;
}

.commits-search:focus {
  outline: none;
  border-color: var(--accent-blue);
}

.filter-chip {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  padding: 2px 8px;
  border-radius: 999px;
  background: color-mix(in srgb, var(--accent-blue) 12%, transparent);
  color: var(--accent-blue);
  font-family: var(--font-mono);
  font-size: 0.72rem;
}

.chip-clear {
  border: none;
  background: transparent;
  color: inherit;
  cursor: pointer;
  font-weight: 700;
  padding: 0 2px;
}

.commits-list {
  flex: 1;
  overflow-y: auto;
}

.commit-row {
  display: flex;
  align-items: center;
  gap: 8px;
  padding-right: 12px;
  cursor: pointer;
  border-bottom: 1px solid transparent;
}

.commit-row:hover {
  background: var(--bg-hover);
}

.commit-row.active {
  background: color-mix(in srgb, var(--accent-blue) 12%, transparent);
}

.graph-cell {
  flex-shrink: 0;
  display: block;
}

.commit-main {
  flex: 1;
  min-width: 0;
  display: flex;
  align-items: center;
  gap: 6px;
  overflow: hidden;
}

.ref-badge {
  font-family: var(--font-mono);
  font-size: 0.68rem;
  font-weight: 600;
  padding: 1px 6px;
  border-radius: 4px;
  flex-shrink: 0;
  white-space: nowrap;
}

.ref-badge.ref-head {
  background: rgba(22, 163, 74, 0.14);
  color: #15803d;
  border: 1px solid rgba(22, 163, 74, 0.35);
}

.ref-badge.ref-local {
  background: color-mix(in srgb, var(--accent-blue) 12%, transparent);
  color: var(--accent-blue);
}

.ref-badge.ref-remote {
  background: rgba(147, 51, 234, 0.12);
  color: #7e22ce;
}

.ref-badge.ref-tag {
  background: rgba(217, 119, 6, 0.14);
  color: #b45309;
}

.commit-subject {
  font-size: 0.8rem;
  color: var(--text-main);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.commit-author {
  font-size: 0.72rem;
  color: var(--text-muted);
  flex-shrink: 0;
  max-width: 90px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.commit-time {
  font-size: 0.71rem;
  color: var(--text-muted);
  font-family: var(--font-mono);
  flex-shrink: 0;
  width: 112px;
  text-align: right;
}

.load-more-btn {
  width: 100%;
  height: 34px;
  border: none;
  border-top: 1px solid var(--glass-border-subtle);
  background: transparent;
  color: var(--accent-blue);
  font-size: 0.78rem;
  cursor: pointer;
}

.load-more-btn:hover:not(:disabled) {
  background: var(--bg-hover);
}

/* 右栏：提交详情与 Diff */
.detail-pane {
  width: 380px;
  flex-shrink: 0;
  display: flex;
  flex-direction: column;
  gap: 10px;
  min-height: 0;
  overflow: hidden;
}

.detail-files-panel {
  height: 44%;
  min-height: 140px;
  background: var(--bg-panel);
  border: 1px solid var(--glass-border-subtle);
  border-radius: var(--radius-md);
  display: flex;
  flex-direction: column;
  overflow: hidden;
}

.detail-section-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 8px 10px;
  font-size: 0.76rem;
  font-weight: 600;
  color: var(--text-muted);
  border-bottom: 1px solid var(--glass-border-subtle);
}

.mini-link-btn {
  border: none;
  background: transparent;
  color: var(--accent-blue);
  font-size: 0.72rem;
  cursor: pointer;
}

.detail-files-list {
  flex: 1;
  overflow-y: auto;
  padding: 4px 6px;
}

.detail-file-row {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 5px 6px;
  border-radius: var(--radius-sm);
  cursor: pointer;
  font-size: 0.76rem;
}

.detail-file-row:hover {
  background: var(--bg-hover);
}

.detail-file-row.active {
  background: color-mix(in srgb, var(--accent-blue) 12%, transparent);
}

.status-pill {
  width: 17px;
  height: 17px;
  border-radius: 4px;
  font-family: var(--font-mono);
  font-size: 0.68rem;
  font-weight: 700;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  flex-shrink: 0;
}

.status-pill.st-m { background: rgba(217, 119, 6, 0.14); color: #b45309; }
.status-pill.st-a { background: rgba(22, 163, 74, 0.14); color: #15803d; }
.status-pill.st-d { background: rgba(220, 38, 38, 0.14); color: #b91c1c; }
.status-pill.st-r,
.status-pill.st-c { background: rgba(37, 99, 235, 0.14); color: #1d4ed8; }

.detail-file-path {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-family: var(--font-mono);
  font-size: 0.74rem;
  color: var(--text-main);
}

.detail-file-stats {
  display: inline-flex;
  gap: 5px;
  font-family: var(--font-mono);
  font-size: 0.7rem;
  flex-shrink: 0;
}

.stat-add { color: #16a34a; }
.stat-del { color: #dc2626; }

.detail-bottom-panel {
  flex: 1;
  min-height: 0;
  overflow: hidden;
}

.commit-info-card {
  height: 100%;
  overflow-y: auto;
  background: var(--bg-panel);
  border: 1px solid var(--glass-border-subtle);
  border-radius: var(--radius-md);
  padding: 12px;
  display: flex;
  flex-direction: column;
  gap: 10px;
}

.commit-info-subject {
  font-size: 0.88rem;
  font-weight: 600;
  color: var(--text-main);
  line-height: 1.45;
}

.commit-info-meta {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 10px;
  font-size: 0.74rem;
  color: var(--text-muted);
}

.hash-pill {
  border: 1px solid var(--glass-border);
  background: var(--surface-1);
  color: var(--text-main);
  border-radius: 4px;
  padding: 1px 6px;
  font-family: var(--font-mono);
  font-size: 0.72rem;
  cursor: pointer;
}

.hash-pill:hover {
  border-color: var(--accent-blue);
  color: var(--accent-blue);
}

.commit-info-body {
  margin: 0;
  padding-top: 8px;
  border-top: 1px solid var(--glass-border-subtle);
  white-space: pre-wrap;
  word-break: break-word;
  font-family: inherit;
  font-size: 0.78rem;
  line-height: 1.55;
  color: var(--text-main);
}

.commit-info-tip {
  margin-top: auto;
  font-size: 0.73rem;
  color: var(--text-muted);
  opacity: 0.8;
}

.new-branch-box.kind-branch {
  border-left: 3px solid var(--accent-blue);
}

.new-branch-box.kind-rename {
  border-left: 3px solid #d97706;
}

.new-branch-box.kind-tag {
  border-left: 3px solid #d97706;
}

.inline-form-title {
  font-size: 0.72rem;
  font-weight: 600;
}

.inline-form-title.branch {
  color: var(--accent-blue);
}

.inline-form-title.rename {
  color: #b45309;
}

.inline-form-title.tag {
  color: #b45309;
}

.inline-form-hint {
  font-size: 0.7rem;
  line-height: 1.45;
  color: var(--text-muted);
}

.tag-target-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
}

.tag-target-label {
  font-family: var(--font-mono);
  font-size: 0.7rem;
  color: var(--text-muted);
}

.section-right-actions {
  display: inline-flex;
  align-items: center;
  gap: 6px;
}

.section-add-btn {
  border: 1px solid var(--glass-border);
  background: var(--surface-1);
  color: var(--text-muted);
  border-radius: 4px;
  padding: 0 5px;
  height: 18px;
  font-size: 0.66rem;
  font-weight: 500;
  text-transform: none;
  cursor: pointer;
}

.section-add-btn:hover:not(:disabled) {
  border-color: var(--accent-blue);
  color: var(--accent-blue);
}

.section-add-btn:disabled {
  opacity: 0.42;
  cursor: not-allowed;
}

.section-fold-sign {
  width: 10px;
  text-align: center;
}

.ref-empty-hint {
  padding: 4px 8px;
  font-size: 0.72rem;
  color: var(--text-muted);
  opacity: 0.75;
}

.tag-dot {
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: #d97706;
  opacity: 0.85;
  flex-shrink: 0;
}

.tag-push-btn:hover:not(:disabled) {
  color: var(--accent-blue);
  border-color: var(--accent-blue);
}

.tag-del-btn:hover:not(:disabled) {
  color: #dc2626;
  border-color: #dc2626;
}

.tag-commit-btn {
  border: 1px solid rgba(217, 119, 6, 0.35);
  background: rgba(217, 119, 6, 0.08);
  color: #b45309;
  border-radius: 4px;
  padding: 1px 7px;
  font-size: 0.71rem;
  font-weight: 500;
  cursor: pointer;
}

.tag-commit-btn:hover:not(:disabled) {
  background: rgba(217, 119, 6, 0.16);
  border-color: rgba(217, 119, 6, 0.55);
}

.tag-commit-btn:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}

.pane-empty {
  flex: 1;
  display: flex;
  align-items: center;
  justify-content: center;
  color: var(--text-muted);
  font-size: 0.82rem;
  padding: 20px;
}

.empty-repo-guide {
  flex-direction: column;
  gap: 10px;
  text-align: center;
}

.empty-guide-text {
  margin: 0;
  max-width: 300px;
  line-height: 1.55;
}

.go-changes-btn {
  height: 30px;
  padding: 0 14px;
  border-radius: var(--radius-sm);
  border: 1px solid color-mix(in srgb, var(--accent-blue) 45%, transparent);
  background: color-mix(in srgb, var(--accent-blue) 10%, transparent);
  color: var(--accent-blue);
  font-size: 0.78rem;
  font-weight: 600;
  cursor: pointer;
}

.go-changes-btn:hover {
  background: color-mix(in srgb, var(--accent-blue) 18%, transparent);
}
</style>
