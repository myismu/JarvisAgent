<!--
# GitActionsModal.vue — GitHub Actions（CI/CD）流水线状态监控、作业明细、停止运行与失败日志排错弹窗

对齐 GitHub Actions 官方列表层级展示全仓库或当前分支的流水线运行记录：
1. 主标题突出提交/运行标题，副行展示工作流名、编号、短提交哈希、触发人与事件；
2. 右侧独立列展示分支/标签徽章、触发时间与实时/已完成执行耗时；
3. 支持按需展开每条运行的作业（Jobs）与步骤（Steps）精确耗时明细；
4. 支持对活跃流水线发起二次确认停止（以及标准停止无响应时的强制停止兜底），并自动轮询刷新状态；
5. 对失败构建支持一键拉取失败作业尾部错误日志送入主对话区交由 Jarvis 排错。

## Key Exports
- `GitActionsModal`: GitHub Actions 流水线详情、管理与排错模态窗组件

## Dependencies
- Internal: `@/stores/github`, `@/stores/git`, `@/components/common/ConfirmModal`, `@/utils/githubActions`, `@/composables/useProjectChatDispatch`, `@/composables/useToast`, `@/utils/commandError`
-->
<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import { useGitHubStore } from '../../stores/github';
import { useGitStore } from '../../stores/git';
import { useProjectChatDispatch } from '../../composables/useProjectChatDispatch';
import { showToast } from '../../composables/useToast';
import { extractCommandErrorMessage } from '../../utils/commandError';
import {
  classifyWorkflowState,
  computeSpanDurationMs,
  computeWorkflowRunDurationMs,
  formatDurationCompact,
  formatFullLocalDateTime,
  formatRelativeWorkflowTime,
  getWorkflowEventI18nKey,
  getWorkflowStatusI18nKey,
  isWorkflowRunActive,
  isWorkflowStatusActive,
  shortCommitSha,
  type WorkflowVisualKind,
} from '../../utils/githubActions';
import CollapseDrawer from '../common/CollapseDrawer.vue';
import ConfirmModal from '../common/ConfirmModal.vue';
import GitActionJobLogViewer from './GitActionJobLogViewer.vue';
import type { GitHubWorkflowJob, GitHubWorkflowJobStep, GitHubWorkflowRun } from '../../types';

const props = defineProps<{
  open: boolean;
}>();

const emit = defineEmits<{
  (e: 'close'): void;
}>();

type FilterScope = 'all' | 'branch';

const AUTO_REFRESH_INTERVAL_MS = 15_000;

const { t } = useI18n();
const github = useGitHubStore();
const git = useGitStore();
const { dispatchPromptToNewProjectChat } = useProjectChatDispatch();

/** 筛选范围：默认「全部流水线」，确保标签触发的 Release 与各分支 CI 同时可见 */
const filterScope = ref<FilterScope>('all');
/** 有运行中任务时是否自动每 15 秒轮询刷新 */
const autoRefresh = ref(true);
/** 正在拉取失败日志送给 Jarvis 排错的运行 ID */
const fetchingRunId = ref<number | null>(null);
/** 顶部错误提示条与绿色操作反馈横幅（如请求停止成功） */
const localError = ref('');
const noticeMessage = ref('');
/** 当前时间戳（弹窗打开期间每秒刷新一次，驱动运行中任务耗时与相对时间实时更新） */
const nowMs = ref(Date.now());
/** 已展开查看 Jobs（作业）明细的运行 ID 集合 */
const expandedRunIds = ref<Record<number, boolean>>({});
/** 已展开查看 Steps（步骤）明细的作业 ID 集合 */
const expandedJobIds = ref<Record<number, boolean>>({});
/** 已展开「完整作业日志」面板的作业 ID 集合（作业头部按钮控制） */
const expandedFullLogJobIds = ref<Record<number, boolean>>({});
/** 各作业当前就地展开日志的步骤编号（点击某步在该步正下方手风琴式展开） */
const expandedStepByJob = ref<Record<number, number | null>>({});
/** 各作业原位日志拉取失败时的局部错误提示 */
const jobLogErrorById = ref<Record<number, string>>({});
/** 各运行加载 Jobs 失败时的局部错误提示 */
const jobErrorByRun = ref<Record<number, string>>({});
/** 已提交过标准停止请求、仍在等待 GitHub 落入 cancelled 终态的运行 ID 集合 */
const requestedCancelRunIds = ref<Record<number, boolean>>({});
/** 停止运行二次确认弹窗的目标上下文 */
const cancelDialog = ref<{ run: GitHubWorkflowRun; force: boolean } | null>(null);

let clockTimer: ReturnType<typeof setInterval> | null = null;
let autoRefreshTimer: ReturnType<typeof setInterval> | null = null;
const followUpTimers = new Set<ReturnType<typeof setTimeout>>();

const currentBranch = computed(() => git.summary?.branch?.trim() ?? '');
const activeRunsCount = computed(
  () => github.workflowRuns.filter((run) => isWorkflowRunActive(run)).length,
);
const isAutoPollingActive = computed(
  () => props.open && autoRefresh.value && activeRunsCount.value > 0,
);
const isCancellingDialogTarget = computed(() => {
  const target = cancelDialog.value;
  return target ? Boolean(github.cancellingRunIds[target.run.id]) : false;
});

function clearFollowUpTimers() {
  for (const timer of followUpTimers) {
    clearTimeout(timer);
  }
  followUpTimers.clear();
}

function stopClock() {
  if (clockTimer !== null) {
    clearInterval(clockTimer);
    clockTimer = null;
  }
}

function startClock() {
  stopClock();
  nowMs.value = Date.now();
  clockTimer = setInterval(() => {
    nowMs.value = Date.now();
  }, 1000);
}

function stopAutoRefreshTimer() {
  if (autoRefreshTimer !== null) {
    clearInterval(autoRefreshTimer);
    autoRefreshTimer = null;
  }
}

function syncAutoRefreshTimer() {
  stopAutoRefreshTimer();
  if (!isAutoPollingActive.value) return;
  autoRefreshTimer = setInterval(() => {
    void refreshRuns(true);
  }, AUTO_REFRESH_INTERVAL_MS);
}

function syncRequestedCancelFlags(runs: GitHubWorkflowRun[]) {
  const activeSet = new Set(runs.filter((r) => isWorkflowRunActive(r)).map((r) => r.id));
  const current = requestedCancelRunIds.value;
  let changed = false;
  const next: Record<number, boolean> = {};
  for (const rawId of Object.keys(current)) {
    const id = Number(rawId);
    if (activeSet.has(id)) {
      next[id] = true;
    } else {
      changed = true;
    }
  }
  if (changed) {
    requestedCancelRunIds.value = next;
  }
}

/** 刷新流水线运行列表；若处于静默轮询模式，同步刷新已展开且仍在运行中的作业明细 */
async function refreshRuns(silent = false) {
  const repoRef = github.currentRepoRef;
  if (!github.loggedIn || !repoRef) return;
  if (!silent) {
    localError.value = '';
  }
  try {
    const branch =
      filterScope.value === 'branch' && currentBranch.value ? currentBranch.value : null;
    const runs = await github.loadWorkflowRuns(repoRef.owner, repoRef.repo, branch, 30);
    nowMs.value = Date.now();
    syncRequestedCancelFlags(runs);

    // 对用户当前已展开的活跃运行同步拉取最新 Jobs/Steps，实时跟进步骤进度
    const expandedActive = runs.filter(
      (run) => expandedRunIds.value[run.id] && isWorkflowRunActive(run),
    );
    if (expandedActive.length > 0) {
      await Promise.allSettled(
        expandedActive.map((run) => loadRunJobs(run.id, true)),
      );
    }
  } catch (err) {
    if (!silent) {
      localError.value = extractCommandErrorMessage(err);
    }
  }
}

/** 拉取并缓存指定运行的全部作业（Jobs）与步骤（Steps），自动展开失败/运行中的作业便于直接查看 */
async function loadRunJobs(runId: number, silent = false) {
  const repoRef = github.currentRepoRef;
  if (!repoRef) return;
  if (!silent) {
    const nextErrs = { ...jobErrorByRun.value };
    delete nextErrs[runId];
    jobErrorByRun.value = nextErrs;
  }
  try {
    const jobs = await github.loadWorkflowJobs(repoRef.owner, repoRef.repo, runId);
    // 首次展开或存在失败/运行中作业时自动展开其步骤列表，减少多余点击
    const nextExpandedJobs = { ...expandedJobIds.value };
    let changed = false;
    for (const job of jobs) {
      if (job.id in nextExpandedJobs) continue;
      const visual = classifyWorkflowState(job.status, job.conclusion);
      if (visual === 'failure' || visual === 'running' || jobs.length === 1) {
        nextExpandedJobs[job.id] = true;
        changed = true;
      }
    }
    if (changed) {
      expandedJobIds.value = nextExpandedJobs;
    }
  } catch (err) {
    if (!silent) {
      jobErrorByRun.value = {
        ...jobErrorByRun.value,
        [runId]: extractCommandErrorMessage(err),
      };
    }
  }
}

function toggleRunExpand(run: GitHubWorkflowRun) {
  const nextOpen = !expandedRunIds.value[run.id];
  expandedRunIds.value = {
    ...expandedRunIds.value,
    [run.id]: nextOpen,
  };
  if (nextOpen) {
    const cached = github.workflowJobsByRun[run.id];
    if (!cached || isWorkflowRunActive(run)) {
      void loadRunJobs(run.id);
    }
  }
}

function toggleJobExpand(jobId: number) {
  expandedJobIds.value = {
    ...expandedJobIds.value,
    [jobId]: !expandedJobIds.value[jobId],
  };
}

/** 按指定作业 ID 拉取原始日志供原位终端查看 */
async function loadJobLog(jobId: number, force = false) {
  const repoRef = github.currentRepoRef;
  if (!repoRef) return;
  const nextErrs = { ...jobLogErrorById.value };
  delete nextErrs[jobId];
  jobLogErrorById.value = nextErrs;
  try {
    await github.loadJobLogs(repoRef.owner, repoRef.repo, jobId, force);
  } catch (err) {
    jobLogErrorById.value = {
      ...jobLogErrorById.value,
      [jobId]: extractCommandErrorMessage(err),
    };
  }
}

/** 切换某作业「完整作业日志」面板的展开/收起（与单步就地展开互斥，避免重复占屏） */
function toggleFullJobLog(job: GitHubWorkflowJob) {
  const nextOpen = !expandedFullLogJobIds.value[job.id];
  expandedFullLogJobIds.value = {
    ...expandedFullLogJobIds.value,
    [job.id]: nextOpen,
  };
  if (nextOpen) {
    if (expandedStepByJob.value[job.id] != null) {
      expandedStepByJob.value = {
        ...expandedStepByJob.value,
        [job.id]: null,
      };
    }
    if (!github.jobLogsById[job.id]) {
      void loadJobLog(job.id);
    }
  }
}

/** 从步骤空态或工具条一键切到整份作业的完整日志 */
function openFullJobLog(job: GitHubWorkflowJob) {
  expandedStepByJob.value = {
    ...expandedStepByJob.value,
    [job.id]: null,
  };
  expandedFullLogJobIds.value = {
    ...expandedFullLogJobIds.value,
    [job.id]: true,
  };
  if (!github.jobLogsById[job.id]) {
    void loadJobLog(job.id);
  }
}

/** 点击某个步骤：直接在该步骤正下方就地展开/收起其终端日志 */
function toggleStepLog(job: GitHubWorkflowJob, step: GitHubWorkflowJobStep) {
  const isSameOpen = expandedStepByJob.value[job.id] === step.number;
  if (isSameOpen) {
    expandedStepByJob.value = {
      ...expandedStepByJob.value,
      [job.id]: null,
    };
    return;
  }
  expandedStepByJob.value = {
    ...expandedStepByJob.value,
    [job.id]: step.number,
  };
  // 打开单步就地日志时收起底部的完整作业日志，保持视线聚焦当前步骤
  if (expandedFullLogJobIds.value[job.id]) {
    expandedFullLogJobIds.value = {
      ...expandedFullLogJobIds.value,
      [job.id]: false,
    };
  }
  if (!github.jobLogsById[job.id]) {
    void loadJobLog(job.id);
  }
}

function runVisualKind(run: GitHubWorkflowRun): WorkflowVisualKind {
  return classifyWorkflowState(run.status, run.conclusion);
}

function statusLabel(status: string, conclusion?: string | null): string {
  const key = getWorkflowStatusI18nKey(status, conclusion);
  if (key) return t(key);
  return conclusion || status;
}

function eventLabel(event: string): string {
  const key = getWorkflowEventI18nKey(event);
  if (key) return t(key);
  return event;
}

function actorSummary(run: GitHubWorkflowRun): string {
  const actor = run.actorLogin.trim();
  const ev = eventLabel(run.event);
  if (actor && ev) {
    return t('github.ciTriggeredBy', { actor, event: ev });
  }
  if (actor) {
    return t('github.ciTriggeredBySimple', { actor });
  }
  return ev;
}

function runDurationText(run: GitHubWorkflowRun): string {
  const ms = computeWorkflowRunDurationMs(run, nowMs.value);
  const compact = formatDurationCompact(ms);
  if (!compact) return '';
  if (isWorkflowRunActive(run)) {
    if (requestedCancelRunIds.value[run.id]) {
      return t('github.ciDurationCancelling', { duration: compact });
    }
    const normStatus = run.status.trim().toLowerCase();
    if (normStatus === 'queued' || normStatus === 'waiting' || normStatus === 'pending' || normStatus === 'requested') {
      return t('github.ciDurationQueued', { duration: compact });
    }
    return t('github.ciDurationRunning', { duration: compact });
  }
  return compact;
}

function jobDurationText(job: GitHubWorkflowJob): string {
  const ms = computeSpanDurationMs(job.startedAt, job.completedAt, job.status, nowMs.value);
  return formatDurationCompact(ms);
}

function stepDurationText(startedAt?: string | null, completedAt?: string | null, status?: string): string {
  const ms = computeSpanDurationMs(startedAt, completedAt, status, nowMs.value);
  return formatDurationCompact(ms);
}

function completedJobsCount(jobs: GitHubWorkflowJob[]): number {
  return jobs.filter((job) => !isWorkflowStatusActive(job.status)).length;
}

function triggerTimeText(run: GitHubWorkflowRun): string {
  return formatRelativeWorkflowTime(run.createdAt || run.updatedAt, nowMs.value, t);
}

function triggerTimeTooltip(run: GitHubWorkflowRun): string {
  const created = formatFullLocalDateTime(run.createdAt);
  const started = formatFullLocalDateTime(run.runStartedAt);
  const updated = formatFullLocalDateTime(run.updatedAt);
  const parts: string[] = [];
  if (created) parts.push(`${created}`);
  if (started && started !== created) parts.push(`Start: ${started}`);
  if (!isWorkflowRunActive(run) && updated && updated !== created) {
    parts.push(`End: ${updated}`);
  }
  return parts.join(' | ');
}

function openCancelConfirm(run: GitHubWorkflowRun) {
  const force = Boolean(requestedCancelRunIds.value[run.id]);
  cancelDialog.value = { run, force };
}

function closeCancelConfirm() {
  if (isCancellingDialogTarget.value) return;
  cancelDialog.value = null;
}

function scheduleFollowUpRefresh(delayMs: number) {
  const timer = setTimeout(() => {
    followUpTimers.delete(timer);
    if (props.open) {
      void refreshRuns(true);
    }
  }, delayMs);
  followUpTimers.add(timer);
}

async function confirmCancelWorkflow() {
  const target = cancelDialog.value;
  const repoRef = github.currentRepoRef;
  if (!target || !repoRef) return;

  localError.value = '';
  try {
    await github.cancelWorkflowRun(repoRef.owner, repoRef.repo, target.run.id, target.force);
    requestedCancelRunIds.value = {
      ...requestedCancelRunIds.value,
      [target.run.id]: true,
    };
    noticeMessage.value = t(
      target.force ? 'github.ciForceCancelRequestedBanner' : 'github.ciCancelRequestedBanner',
      { name: target.run.name, num: target.run.runNumber },
    );
    cancelDialog.value = null;
    // GitHub 取消属于异步受理（202 Accepted），分别在 2.5 秒与 6 秒后静默拉取最新终态
    scheduleFollowUpRefresh(2500);
    scheduleFollowUpRefresh(6000);
  } catch (err) {
    cancelDialog.value = null;
    localError.value = extractCommandErrorMessage(err);
    void refreshRuns(true);
  }
}

async function handleTroubleshootRun(run: GitHubWorkflowRun) {
  const repoRef = github.currentRepoRef;
  if (!repoRef || fetchingRunId.value !== null) return;
  fetchingRunId.value = run.id;
  localError.value = '';
  try {
    const failedLog = await github.fetchFailedJobLogs(repoRef.owner, repoRef.repo, run.id);
    const lines = [
      `GitHub Actions 流水线「${run.name}」（来源 \`${run.headBranch}\`，Run #${run.runNumber}，标题：${run.displayTitle}）构建失败，请帮我排查根因并修复：`,
      `- 失败作业：${failedLog.jobName}`,
    ];
    if (failedLog.failedSteps.length > 0) {
      lines.push(`- 失败步骤：${failedLog.failedSteps.join('、')}`);
    }
    lines.push(
      '',
      '### 尾部错误日志',
      '```text',
      failedLog.logExcerpt,
      '```',
      '',
      '请结合当前工作区代码定位报错原因，提出或实施修复方案并在本地跑通对应验证命令。',
    );
    emit('close');
    await dispatchPromptToNewProjectChat(lines.join('\n'), git.workingDir);
  } catch (err) {
    localError.value = extractCommandErrorMessage(err);
  } finally {
    fetchingRunId.value = null;
  }
}

async function handleOpenUrl(url: string) {
  try {
    await github.openExternalUrl(url);
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
  }
}

function handleRequestClose() {
  if (fetchingRunId.value !== null || cancelDialog.value !== null) return;
  emit('close');
}

function onKeydown(e: KeyboardEvent) {
  if (!props.open || fetchingRunId.value !== null || cancelDialog.value !== null || e.repeat) {
    return;
  }
  if (e.key === 'Escape') {
    e.preventDefault();
    emit('close');
  }
}

watch(
  () => props.open,
  (open) => {
    if (open) {
      window.addEventListener('keydown', onKeydown);
      localError.value = '';
      noticeMessage.value = '';
      startClock();
      void refreshRuns();
      syncAutoRefreshTimer();
    } else {
      window.removeEventListener('keydown', onKeydown);
      stopClock();
      stopAutoRefreshTimer();
      clearFollowUpTimers();
      cancelDialog.value = null;
      // 若关闭前用户在弹窗内切到了单分支筛选，后台静默恢复全仓库快照供顶栏 CI 状态灯准确汇总
      if (filterScope.value === 'branch' && github.loggedIn && github.currentRepoRef) {
        void github
          .loadWorkflowRuns(github.currentRepoRef.owner, github.currentRepoRef.repo, null, 30)
          .catch(() => {});
      }
    }
  },
  { immediate: true },
);

watch(filterScope, () => {
  if (props.open) {
    void refreshRuns();
  }
});

watch(isAutoPollingActive, () => {
  syncAutoRefreshTimer();
});

watch(
  () => github.currentRepoRef?.fullName,
  () => {
    expandedRunIds.value = {};
    expandedJobIds.value = {};
    expandedFullLogJobIds.value = {};
    expandedStepByJob.value = {};
    jobLogErrorById.value = {};
    jobErrorByRun.value = {};
    requestedCancelRunIds.value = {};
    noticeMessage.value = '';
    localError.value = '';
  },
);

onBeforeUnmount(() => {
  window.removeEventListener('keydown', onKeydown);
  stopClock();
  stopAutoRefreshTimer();
  clearFollowUpTimers();
});
</script>

<template>
  <Teleport to="body">
    <Transition name="ci-fade">
      <div v-if="open" class="ci-modal-overlay" @click="handleRequestClose">
        <div
          class="ci-modal"
          role="dialog"
          aria-modal="true"
          :aria-label="t('github.ciModalTitle')"
          @click.stop
        >
          <header class="ci-header">
            <div class="ci-header-left">
              <span class="ci-dot-title" :class="{ running: activeRunsCount > 0 }" aria-hidden="true"></span>
              <h3>{{ t('github.ciModalTitle') }}</h3>
              <span v-if="github.currentRepoRef" class="repo-badge">
                {{ github.currentRepoRef.fullName }}
              </span>
              <span v-if="activeRunsCount > 0" class="running-summary-pill">
                <span class="running-summary-dot" aria-hidden="true"></span>
                {{ t('github.ciRunningCountBadge', { count: activeRunsCount }) }}
              </span>
            </div>
            <button
              type="button"
              class="ci-close-btn"
              :disabled="fetchingRunId !== null"
              :aria-label="t('settings.actions.cancel')"
              @click="handleRequestClose"
            >
              <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round">
                <line x1="18" y1="6" x2="6" y2="18"></line>
                <line x1="6" y1="6" x2="18" y2="18"></line>
              </svg>
            </button>
          </header>

          <div class="ci-toolbar">
            <div class="ci-toolbar-left">
              <div class="scope-segmented" role="tablist">
                <button
                  type="button"
                  role="tab"
                  class="scope-tab"
                  :class="{ active: filterScope === 'all' }"
                  :aria-selected="filterScope === 'all'"
                  @click="filterScope = 'all'"
                >
                  {{ t('github.ciFilterAll') }}
                </button>
                <button
                  v-if="currentBranch"
                  type="button"
                  role="tab"
                  class="scope-tab"
                  :class="{ active: filterScope === 'branch' }"
                  :aria-selected="filterScope === 'branch'"
                  @click="filterScope = 'branch'"
                >
                  {{ t('github.ciFilterCurrentBranch', { branch: currentBranch }) }}
                </button>
              </div>
              <span v-if="github.workflowRuns.length > 0" class="runs-count-text">
                {{ t('github.ciTotalCountBadge', { count: github.workflowRuns.length }) }}
              </span>
            </div>

            <div class="ci-toolbar-right">
              <label class="auto-refresh-toggle">
                <input v-model="autoRefresh" type="checkbox" />
                <span class="auto-refresh-dot" :class="{ active: isAutoPollingActive }" aria-hidden="true"></span>
                <span>{{ t('github.ciAutoRefreshLabel') }}</span>
              </label>
              <button
                type="button"
                class="mini-btn refresh-btn"
                :disabled="github.loadingWorkflowRuns"
                @click="refreshRuns(false)"
              >
                <svg
                  class="btn-svg"
                  :class="{ spinning: github.loadingWorkflowRuns }"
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
                  <polyline points="23 4 23 10 17 10"></polyline>
                  <path d="M20.49 15a9 9 0 1 1-2.12-9.36L23 10"></path>
                </svg>
                <span>{{ github.loadingWorkflowRuns ? t('git.syncing') : t('github.ciRefreshBtn') }}</span>
              </button>
            </div>
          </div>

          <!-- 类 GitHub 顶部绿色受理提示横幅 -->
          <div v-if="noticeMessage" class="ci-notice" role="status">
            <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <circle cx="12" cy="12" r="10"></circle>
              <polyline points="8.5 12.5 11 15 16 9.5"></polyline>
            </svg>
            <span class="ci-notice-text">{{ noticeMessage }}</span>
            <button
              type="button"
              class="ci-notice-dismiss"
              :aria-label="t('settings.actions.cancel')"
              @click="noticeMessage = ''"
            >
              <svg viewBox="0 0 24 24" width="12" height="12" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round">
                <line x1="18" y1="6" x2="6" y2="18"></line>
                <line x1="6" y1="6" x2="18" y2="18"></line>
              </svg>
            </button>
          </div>

          <p v-if="localError" class="ci-error" role="alert">{{ localError }}</p>

          <div class="ci-list">
            <div v-if="github.loadingWorkflowRuns && github.workflowRuns.length === 0" class="ci-empty">
              {{ t('github.ciLoadingRuns') }}
            </div>
            <div v-else-if="github.workflowRuns.length === 0" class="ci-empty">
              {{ t('github.ciNoRuns') }}
            </div>

            <article
              v-for="run in github.workflowRuns"
              :key="run.id"
              class="run-card"
              :class="[`kind-${runVisualKind(run)}`, { expanded: Boolean(expandedRunIds[run.id]) }]"
            >
              <div
                class="run-row-main"
                role="button"
                tabindex="0"
                :aria-expanded="Boolean(expandedRunIds[run.id])"
                :title="
                  expandedRunIds[run.id]
                    ? t('github.ciCollapseJobsTooltip')
                    : t('github.ciExpandJobsTooltip')
                "
                @click="toggleRunExpand(run)"
                @keydown.enter.prevent="toggleRunExpand(run)"
                @keydown.space.prevent="toggleRunExpand(run)"
              >
                <!-- 列 1：展开/收起作业明细箭头 -->
                <span class="expand-chevron" :class="{ open: Boolean(expandedRunIds[run.id]) }" aria-hidden="true">
                  <svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round">
                    <polyline points="9 18 15 12 9 6"></polyline>
                  </svg>
                </span>

                <!-- 列 2：状态矢量图标（对应 GitHub Actions 风格） -->
                <span class="status-icon" :class="`kind-${runVisualKind(run)}`" :title="statusLabel(run.status, run.conclusion)">
                  <svg v-if="runVisualKind(run) === 'running'" class="spinning" viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2.2">
                    <circle cx="12" cy="12" r="8.5" stroke-opacity="0.25"></circle>
                    <path d="M12 3.5a8.5 8.5 0 0 1 8.5 8.5" stroke-linecap="round"></path>
                  </svg>
                  <svg v-else-if="runVisualKind(run) === 'success'" viewBox="0 0 24 24" width="16" height="16" fill="currentColor">
                    <path d="M12 2a10 10 0 1 0 10 10A10 10 0 0 0 12 2Zm4.7 8.3-5.2 5.2a1 1 0 0 1-1.4 0l-2.4-2.4a1 1 0 1 1 1.4-1.4l1.7 1.7 4.5-4.5a1 1 0 0 1 1.4 1.4Z" />
                  </svg>
                  <svg v-else-if="runVisualKind(run) === 'failure'" viewBox="0 0 24 24" width="16" height="16" fill="currentColor">
                    <path d="M12 2a10 10 0 1 0 10 10A10 10 0 0 0 12 2Zm3.7 12.3a1 1 0 0 1-1.4 1.4L12 13.4l-2.3 2.3a1 1 0 1 1-1.4-1.4l2.3-2.3-2.3-2.3a1 1 0 0 1 1.4-1.4L12 10.6l2.3-2.3a1 1 0 0 1 1.4 1.4L13.4 12Z" />
                  </svg>
                  <svg v-else-if="runVisualKind(run) === 'cancelled'" viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2">
                    <circle cx="12" cy="12" r="9"></circle>
                    <line x1="12" y1="8" x2="12" y2="12.5" stroke-linecap="round"></line>
                    <circle cx="12" cy="16" r="0.9" fill="currentColor" stroke="none"></circle>
                  </svg>
                  <svg v-else viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2">
                    <circle cx="12" cy="12" r="9"></circle>
                    <line x1="8.5" y1="15.5" x2="15.5" y2="8.5" stroke-linecap="round"></line>
                  </svg>
                </span>

                <!-- 列 3：主标题（提交标题）+ 元数据副行（工作流、编号、短 SHA、触发人） -->
                <div class="run-main">
                  <div class="run-title-primary" :title="run.displayTitle">
                    {{ run.displayTitle }}
                  </div>
                  <div class="run-meta-line">
                    <span class="meta-workflow">{{ run.name }}</span>
                    <span class="meta-num">#{{ run.runNumber }}</span>
                    <span class="run-status-pill" :class="`kind-${runVisualKind(run)}`">
                      {{ statusLabel(run.status, run.conclusion) }}
                    </span>
                    <template v-if="shortCommitSha(run.headSha)">
                      <span class="meta-sep" aria-hidden="true">·</span>
                      <span class="meta-sha" :title="run.headSha">
                        {{ t('github.ciCommitPrefix') }} {{ shortCommitSha(run.headSha) }}
                      </span>
                    </template>
                    <template v-if="actorSummary(run)">
                      <span class="meta-sep" aria-hidden="true">·</span>
                      <span class="meta-actor">{{ actorSummary(run) }}</span>
                    </template>
                    <span v-if="run.runAttempt > 1" class="meta-attempt">
                      {{ t('github.ciAttemptBadge', { attempt: run.runAttempt }) }}
                    </span>
                  </div>
                </div>

                <!-- 列 4：分支 / 标签独立徽章 -->
                <div class="run-ref-col">
                  <span v-if="run.headBranch" class="run-ref-pill" :title="run.headBranch">
                    {{ run.headBranch }}
                  </span>
                </div>

                <!-- 列 5：触发时间与执行耗时（双行右对齐） -->
                <div class="run-timing-col" :title="triggerTimeTooltip(run)">
                  <span class="timing-row timing-created">
                    <svg viewBox="0 0 24 24" width="12" height="12" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                      <rect x="3" y="4" width="18" height="18" rx="2"></rect>
                      <line x1="16" y1="2" x2="16" y2="6"></line>
                      <line x1="8" y1="2" x2="8" y2="6"></line>
                      <line x1="3" y1="10" x2="21" y2="10"></line>
                    </svg>
                    <span>{{ triggerTimeText(run) }}</span>
                  </span>
                  <span
                    v-if="runDurationText(run)"
                    class="timing-row timing-duration"
                    :class="{ active: isWorkflowRunActive(run) }"
                  >
                    <svg viewBox="0 0 24 24" width="12" height="12" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                      <circle cx="12" cy="13" r="8"></circle>
                      <polyline points="12 9 12 13 14.5 14.5"></polyline>
                      <line x1="9" y1="2" x2="15" y2="2"></line>
                    </svg>
                    <span>{{ runDurationText(run) }}</span>
                  </span>
                </div>

                <!-- 列 6：紧凑操作区（停止 / AI 排错 / GitHub 外链图标） -->
                <div class="run-actions" @click.stop>
                  <button
                    v-if="isWorkflowRunActive(run)"
                    type="button"
                    class="cancel-run-btn"
                    :class="{ force: Boolean(requestedCancelRunIds[run.id]) }"
                    :disabled="Boolean(github.cancellingRunIds[run.id])"
                    @click="openCancelConfirm(run)"
                  >
                    {{
                      github.cancellingRunIds[run.id]
                        ? t('github.ciCancellingBtn')
                        : requestedCancelRunIds[run.id]
                          ? t('github.ciForceCancelBtn')
                          : t('github.ciCancelBtn')
                    }}
                  </button>
                  <button
                    v-else-if="runVisualKind(run) === 'failure'"
                    type="button"
                    class="troubleshoot-btn"
                    :disabled="fetchingRunId !== null"
                    :title="t('github.ciSendLogsToJarvis')"
                    @click="handleTroubleshootRun(run)"
                  >
                    {{
                      fetchingRunId === run.id
                        ? t('github.ciFetchingLogs')
                        : t('github.ciTroubleshootShort')
                    }}
                  </button>
                  <button
                    type="button"
                    class="icon-action-btn"
                    :title="t('github.openInGitHub')"
                    :aria-label="t('github.openInGitHub')"
                    @click="handleOpenUrl(run.htmlUrl)"
                  >
                    <svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                      <path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"></path>
                      <polyline points="15 3 21 3 21 9"></polyline>
                      <line x1="10" y1="14" x2="21" y2="3"></line>
                    </svg>
                  </button>
                </div>
              </div>

              <!-- 可展开的作业（Jobs）与步骤（Steps）精确耗时明细面板 -->
              <div v-if="expandedRunIds[run.id]" class="run-jobs-panel">
                <div class="jobs-panel-head">
                  <span class="jobs-summary-text">
                    <template v-if="github.workflowJobsByRun[run.id]">
                      {{
                        t('github.ciJobsSummary', {
                          completed: completedJobsCount(github.workflowJobsByRun[run.id]),
                          total: github.workflowJobsByRun[run.id].length,
                        })
                      }}
                    </template>
                    <template v-else-if="github.loadingWorkflowJobsByRun[run.id]">
                      {{ t('github.ciLoadingJobs') }}
                    </template>
                  </span>
                  <button
                    type="button"
                    class="jobs-refresh-btn"
                    :disabled="Boolean(github.loadingWorkflowJobsByRun[run.id])"
                    @click="loadRunJobs(run.id)"
                  >
                    {{ t('github.ciRefreshJobsBtn') }}
                  </button>
                </div>

                <p v-if="jobErrorByRun[run.id]" class="jobs-error" role="alert">
                  {{ jobErrorByRun[run.id] }}
                </p>

                <div
                  v-else-if="github.loadingWorkflowJobsByRun[run.id] && !github.workflowJobsByRun[run.id]"
                  class="jobs-empty"
                >
                  {{ t('github.ciLoadingJobs') }}
                </div>

                <div
                  v-else-if="(github.workflowJobsByRun[run.id]?.length ?? 0) === 0"
                  class="jobs-empty"
                >
                  {{ t('github.ciNoJobs') }}
                </div>

                <div v-else class="jobs-list">
                  <div
                    v-for="job in github.workflowJobsByRun[run.id]"
                    :key="job.id"
                    class="job-item"
                  >
                    <div
                      class="job-header"
                      role="button"
                      tabindex="0"
                      :aria-expanded="Boolean(expandedJobIds[job.id])"
                      @click="toggleJobExpand(job.id)"
                      @keydown.enter.prevent="toggleJobExpand(job.id)"
                      @keydown.space.prevent="toggleJobExpand(job.id)"
                    >
                      <span
                        class="expand-chevron small"
                        :class="{ open: Boolean(expandedJobIds[job.id]) }"
                        aria-hidden="true"
                      >
                        <svg viewBox="0 0 24 24" width="11" height="11" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round">
                          <polyline points="9 18 15 12 9 6"></polyline>
                        </svg>
                      </span>
                      <span
                        class="status-dot-sm"
                        :class="`kind-${classifyWorkflowState(job.status, job.conclusion)}`"
                        :title="statusLabel(job.status, job.conclusion)"
                      ></span>
                      <span class="job-name" :title="job.name">{{ job.name }}</span>
                      <span
                        v-for="label in job.labels.slice(0, 2)"
                        :key="label"
                        class="job-runner-pill"
                      >
                        {{ label }}
                      </span>
                      <span class="job-status-text">
                        {{ statusLabel(job.status, job.conclusion) }}
                      </span>
                      <span v-if="jobDurationText(job)" class="job-duration">
                        {{ jobDurationText(job) }}
                      </span>
                      <button
                        type="button"
                        class="job-log-toggle-btn"
                        :class="{ active: Boolean(expandedFullLogJobIds[job.id]) }"
                        :aria-expanded="Boolean(expandedFullLogJobIds[job.id])"
                        @click.stop="toggleFullJobLog(job)"
                      >
                        {{
                          expandedFullLogJobIds[job.id]
                            ? t('github.ciHideJobLogsBtn')
                            : t('github.ciViewJobLogsBtn')
                        }}
                      </button>
                      <button
                        type="button"
                        class="job-link-btn"
                        :title="t('github.ciOpenJobInGitHub')"
                        :aria-label="t('github.ciOpenJobInGitHub')"
                        @click.stop="handleOpenUrl(job.htmlUrl)"
                      >
                        <svg viewBox="0 0 24 24" width="11" height="11" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                          <path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"></path>
                          <polyline points="15 3 21 3 21 9"></polyline>
                          <line x1="10" y1="14" x2="21" y2="3"></line>
                        </svg>
                      </button>
                    </div>

                    <div v-if="expandedJobIds[job.id] && job.steps.length > 0" class="steps-list">
                      <div
                        v-for="step in job.steps"
                        :key="`${job.id}-${step.number}`"
                        class="step-item"
                      >
                        <div
                          class="step-row clickable"
                          :class="[
                            `kind-${classifyWorkflowState(step.status, step.conclusion)}`,
                            { 'is-focused': expandedStepByJob[job.id] === step.number },
                          ]"
                          role="button"
                          tabindex="0"
                          :aria-expanded="expandedStepByJob[job.id] === step.number"
                          :title="`${step.name} — ${t('github.ciStepClickToViewLogsTooltip')}`"
                          @click="toggleStepLog(job, step)"
                          @keydown.enter.prevent="toggleStepLog(job, step)"
                          @keydown.space.prevent="toggleStepLog(job, step)"
                        >
                          <span
                            class="step-chevron"
                            :class="{ open: expandedStepByJob[job.id] === step.number }"
                            aria-hidden="true"
                          >
                            <svg viewBox="0 0 24 24" width="10" height="10" fill="none" stroke="currentColor" stroke-width="2.3" stroke-linecap="round" stroke-linejoin="round">
                              <polyline points="9 18 15 12 9 6"></polyline>
                            </svg>
                          </span>
                          <span class="step-num">{{ step.number }}</span>
                          <span
                            class="status-dot-xs"
                            :class="`kind-${classifyWorkflowState(step.status, step.conclusion)}`"
                            :title="statusLabel(step.status, step.conclusion)"
                          ></span>
                          <span class="step-name">{{ step.name }}</span>
                          <span class="step-duration">
                            {{
                              stepDurationText(step.startedAt, step.completedAt, step.status) ||
                              statusLabel(step.status, step.conclusion)
                            }}
                          </span>
                        </div>

                        <!-- 点哪一步，直接在该步骤正下方以抽屉动画就地展开终端日志 -->
                        <CollapseDrawer>
                          <GitActionJobLogViewer
                            v-if="expandedStepByJob[job.id] === step.number"
                            inline
                            :job-id="job.id"
                            :step="step"
                            :all-steps="job.steps"
                            :log="github.jobLogsById[job.id] ?? null"
                            :loading="Boolean(github.loadingJobLogsById[job.id])"
                            :error="jobLogErrorById[job.id] ?? ''"
                            @reload="loadJobLog(job.id, true)"
                            @show-full-log="openFullJobLog(job)"
                          />
                        </CollapseDrawer>
                      </div>
                    </div>

                    <!-- 作业完整日志面板（点击作业头部「完整日志」或步骤内「查看全部日志」时展开） -->
                    <CollapseDrawer>
                      <GitActionJobLogViewer
                        v-if="expandedFullLogJobIds[job.id]"
                        :job-id="job.id"
                        :log="github.jobLogsById[job.id] ?? null"
                        :loading="Boolean(github.loadingJobLogsById[job.id])"
                        :error="jobLogErrorById[job.id] ?? ''"
                        @reload="loadJobLog(job.id, true)"
                      />
                    </CollapseDrawer>
                  </div>
                </div>
              </div>
            </article>
          </div>
        </div>
      </div>
    </Transition>
  </Teleport>

  <!-- 停止 / 强制停止流水线二次确认弹窗 -->
  <ConfirmModal
    :open="Boolean(cancelDialog)"
    :title="
      cancelDialog?.force
        ? t('github.ciForceCancelConfirmTitle')
        : t('github.ciCancelConfirmTitle')
    "
    :message="
      cancelDialog
        ? t('github.ciCancelConfirmMsg', {
            name: cancelDialog.run.name,
            num: cancelDialog.run.runNumber,
            title: cancelDialog.run.displayTitle,
            ref: cancelDialog.run.headBranch || '-',
          })
        : ''
    "
    :warning="
      cancelDialog?.force
        ? t('github.ciForceCancelConfirmWarning')
        : t('github.ciCancelConfirmWarning')
    "
    :confirm-text="
      cancelDialog?.force
        ? t('github.ciForceCancelConfirmBtn')
        : t('github.ciCancelConfirmBtn')
    "
    :cancel-text="t('settings.actions.cancel')"
    confirm-kind="danger"
    :loading="isCancellingDialogTarget"
    @cancel="closeCancelConfirm"
    @confirm="confirmCancelWorkflow"
  />
</template>

<style scoped>
.ci-modal-overlay {
  position: fixed;
  inset: 0;
  background: rgba(0, 0, 0, 0.36);
  backdrop-filter: blur(4px);
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 16px;
  z-index: 9990;
}

.ci-modal {
  background: var(--surface-strong, #fff);
  border: 1px solid var(--glass-border, rgba(0, 0, 0, 0.09));
  border-radius: 16px;
  width: min(95vw, 920px);
  max-height: 86vh;
  display: flex;
  flex-direction: column;
  box-shadow: 0 18px 48px rgba(0, 0, 0, 0.16);
  overflow: hidden;
  color: var(--text-main);
}

.ci-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 14px 18px;
  border-bottom: 1px solid var(--glass-border-subtle);
}

.ci-header-left {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
  min-width: 0;
}

.ci-dot-title {
  width: 8px;
  height: 8px;
  border-radius: 50%;
  background: var(--accent-blue);
  flex-shrink: 0;
}

.ci-dot-title.running {
  background: #d97706;
  box-shadow: 0 0 0 3px rgba(217, 119, 6, 0.2);
}

.ci-header h3 {
  margin: 0;
  font-size: 0.96rem;
  font-weight: 600;
}

.repo-badge {
  font-family: var(--font-mono);
  font-size: 0.72rem;
  padding: 2px 8px;
  border-radius: 999px;
  background: var(--surface-1);
  border: 1px solid var(--glass-border-subtle);
  color: var(--text-muted);
}

.running-summary-pill {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  font-size: 0.72rem;
  font-weight: 600;
  padding: 2px 8px;
  border-radius: 999px;
  background: rgba(217, 119, 6, 0.13);
  color: #b45309;
}

.running-summary-dot {
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: #d97706;
}

.ci-close-btn {
  width: 28px;
  height: 28px;
  border: none;
  border-radius: 7px;
  background: transparent;
  color: var(--text-muted);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  flex-shrink: 0;
}

.ci-close-btn:hover:not(:disabled) {
  background: var(--surface-1);
  color: var(--text-main);
}

.ci-toolbar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 10px;
  padding: 9px 18px;
  border-bottom: 1px solid var(--glass-border-subtle);
  background: var(--surface-1);
}

.ci-toolbar-left,
.ci-toolbar-right {
  display: flex;
  align-items: center;
  gap: 10px;
}

.scope-segmented {
  display: inline-flex;
  align-items: center;
  padding: 2px;
  border-radius: 8px;
  background: var(--bg-panel);
  border: 1px solid var(--glass-border-subtle);
  gap: 2px;
}

.scope-tab {
  height: 24px;
  padding: 0 10px;
  border: none;
  border-radius: 6px;
  background: transparent;
  color: var(--text-muted);
  font-size: 0.74rem;
  font-weight: 500;
  cursor: pointer;
  white-space: nowrap;
  transition: background 0.14s ease, color 0.14s ease;
}

.scope-tab:hover {
  color: var(--text-main);
}

.scope-tab.active {
  background: var(--surface-strong, #fff);
  color: var(--text-main);
  font-weight: 600;
  box-shadow: 0 1px 2px rgba(0, 0, 0, 0.08);
}

.runs-count-text {
  font-size: 0.73rem;
  color: var(--text-muted);
}

.auto-refresh-toggle {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  font-size: 0.73rem;
  color: var(--text-soft);
  cursor: pointer;
  user-select: none;
}

.auto-refresh-toggle input {
  margin: 0;
  cursor: pointer;
}

.auto-refresh-dot {
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: var(--text-muted);
  opacity: 0.35;
}

.auto-refresh-dot.active {
  background: #16a34a;
  opacity: 1;
}

.ci-notice {
  margin: 10px 18px 0;
  padding: 8px 12px;
  border-radius: 8px;
  border: 1px solid rgba(22, 163, 74, 0.3);
  background: rgba(22, 163, 74, 0.1);
  color: #15803d;
  font-size: 0.78rem;
  display: flex;
  align-items: center;
  gap: 8px;
}

.ci-notice-text {
  flex: 1;
}

.ci-notice-dismiss {
  width: 22px;
  height: 22px;
  border: none;
  border-radius: 5px;
  background: transparent;
  color: inherit;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  opacity: 0.75;
}

.ci-notice-dismiss:hover {
  opacity: 1;
  background: rgba(22, 163, 74, 0.14);
}

.ci-error {
  margin: 10px 18px 0;
  padding: 8px 12px;
  border-radius: 8px;
  border: 1px solid rgba(220, 38, 38, 0.28);
  background: rgba(220, 38, 38, 0.08);
  color: #b91c1c;
  font-size: 0.78rem;
}

.ci-list {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  padding: 12px 18px 18px;
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.ci-empty {
  padding: 36px 12px;
  text-align: center;
  color: var(--text-muted);
  font-size: 0.84rem;
}

.run-card {
  /* 禁止在纵向 flex 滚动列表中被压缩，否则 overflow:hidden 会把卡片裁成细条 */
  flex-shrink: 0;
  border-radius: 10px;
  background: var(--surface-1);
  border: 1px solid var(--glass-border-subtle);
  overflow: hidden;
  transition: border-color 0.14s ease, background 0.14s ease;
}

.run-card:hover {
  border-color: var(--glass-border);
}

.run-card.expanded {
  border-color: color-mix(in srgb, var(--accent-blue, #2563eb) 32%, var(--glass-border-subtle));
}

.run-row-main {
  display: grid;
  grid-template-columns: 16px 18px minmax(0, 1fr) minmax(68px, 146px) 136px auto;
  align-items: center;
  gap: 10px;
  padding: 11px 13px;
  cursor: pointer;
}

.run-row-main:hover {
  background: color-mix(in srgb, var(--text-main) 2.5%, transparent);
}

.run-row-main:focus-visible {
  outline: 2px solid var(--accent-blue);
  outline-offset: -2px;
}

.expand-chevron {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  color: var(--text-muted);
  transition: transform 0.16s ease, color 0.14s ease;
}

.expand-chevron.open {
  transform: rotate(90deg);
  color: var(--text-main);
}

.status-icon {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  flex-shrink: 0;
  color: var(--text-muted);
}

.status-icon.kind-success { color: #16a34a; }
.status-icon.kind-failure { color: #dc2626; }
.status-icon.kind-running { color: #d97706; }
.status-icon.kind-cancelled { color: var(--text-muted); }
.status-icon.kind-skipped { color: var(--text-muted); opacity: 0.72; }

.run-main {
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.run-title-primary {
  font-size: 0.88rem;
  font-weight: 600;
  line-height: 1.38;
  color: var(--text-main);
  display: -webkit-box;
  -webkit-line-clamp: 2;
  -webkit-box-orient: vertical;
  overflow: hidden;
  word-break: break-word;
}

.run-meta-line {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 5px;
  font-size: 0.73rem;
  color: var(--text-muted);
  line-height: 1.35;
}

.meta-workflow {
  font-weight: 600;
  color: var(--text-soft);
}

.meta-num,
.meta-sha {
  font-family: var(--font-mono);
}

.meta-sep {
  opacity: 0.55;
}

.meta-attempt {
  font-size: 0.68rem;
  padding: 0 5px;
  border-radius: 4px;
  background: var(--bg-panel);
  border: 1px solid var(--glass-border-subtle);
  color: var(--text-soft);
}

.run-status-pill {
  font-size: 0.67rem;
  font-weight: 600;
  padding: 1px 6px;
  border-radius: 999px;
  background: var(--bg-panel);
  color: var(--text-muted);
}

.run-status-pill.kind-success {
  background: rgba(22, 163, 74, 0.13);
  color: #15803d;
}

.run-status-pill.kind-failure {
  background: rgba(220, 38, 38, 0.13);
  color: #b91c1c;
}

.run-status-pill.kind-running {
  background: rgba(217, 119, 6, 0.14);
  color: #b45309;
}

.run-status-pill.kind-cancelled,
.run-status-pill.kind-skipped {
  background: color-mix(in srgb, var(--text-main) 7%, transparent);
  color: var(--text-muted);
}

.run-ref-col {
  display: flex;
  justify-content: flex-start;
  min-width: 0;
}

.run-ref-pill {
  display: inline-block;
  max-width: 100%;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-family: var(--font-mono);
  font-size: 0.71rem;
  font-weight: 500;
  padding: 2px 7px;
  border-radius: 6px;
  background: color-mix(in srgb, var(--accent-blue, #2563eb) 11%, transparent);
  color: var(--accent-blue, #2563eb);
  border: 1px solid color-mix(in srgb, var(--accent-blue, #2563eb) 22%, transparent);
}

.run-timing-col {
  display: flex;
  flex-direction: column;
  align-items: flex-end;
  gap: 3px;
  font-size: 0.72rem;
  color: var(--text-muted);
  white-space: nowrap;
}

.timing-row {
  display: inline-flex;
  align-items: center;
  gap: 4px;
}

.timing-duration {
  font-family: var(--font-mono);
  color: var(--text-soft);
}

.timing-duration.active {
  color: #b45309;
  font-weight: 600;
}

.run-actions {
  display: inline-flex;
  align-items: center;
  justify-content: flex-end;
  gap: 6px;
}

.cancel-run-btn {
  height: 27px;
  padding: 0 10px;
  border-radius: 6px;
  border: 1px solid rgba(220, 38, 38, 0.38);
  background: rgba(220, 38, 38, 0.08);
  color: #b91c1c;
  font-size: 0.72rem;
  font-weight: 600;
  cursor: pointer;
  white-space: nowrap;
}

.cancel-run-btn.force {
  border-color: rgba(185, 28, 28, 0.55);
  background: rgba(220, 38, 38, 0.16);
}

.cancel-run-btn:hover:not(:disabled) {
  background: rgba(220, 38, 38, 0.18);
}

.cancel-run-btn:disabled {
  opacity: 0.5;
  cursor: not-allowed;
}

.troubleshoot-btn {
  height: 27px;
  padding: 0 9px;
  border-radius: 6px;
  border: 1px solid rgba(220, 38, 38, 0.35);
  background: rgba(220, 38, 38, 0.09);
  color: #b91c1c;
  font-size: 0.72rem;
  font-weight: 600;
  cursor: pointer;
  white-space: nowrap;
}

.troubleshoot-btn:hover:not(:disabled) {
  background: rgba(220, 38, 38, 0.16);
}

.troubleshoot-btn:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}

.icon-action-btn {
  width: 27px;
  height: 27px;
  border-radius: 6px;
  border: 1px solid var(--glass-border);
  background: var(--bg-panel);
  color: var(--text-soft);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  flex-shrink: 0;
}

.icon-action-btn:hover {
  color: var(--text-main);
  background: var(--surface-strong, #fff);
}

.mini-btn {
  height: 27px;
  padding: 0 10px;
  border-radius: 6px;
  border: 1px solid var(--glass-border);
  background: var(--bg-panel);
  color: var(--text-main);
  font-size: 0.73rem;
  cursor: pointer;
  display: inline-flex;
  align-items: center;
  gap: 5px;
  white-space: nowrap;
}

.mini-btn:disabled {
  opacity: 0.55;
  cursor: not-allowed;
}

/* 可展开的作业与步骤明细抽屉 */
.run-jobs-panel {
  border-top: 1px solid var(--glass-border-subtle);
  background: var(--bg-panel);
  padding: 10px 14px 12px 36px;
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.jobs-panel-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}

.jobs-summary-text {
  font-size: 0.73rem;
  color: var(--text-muted);
  font-weight: 500;
}

.jobs-refresh-btn {
  height: 22px;
  padding: 0 8px;
  border-radius: 5px;
  border: 1px solid var(--glass-border-subtle);
  background: var(--surface-1);
  color: var(--text-soft);
  font-size: 0.7rem;
  cursor: pointer;
}

.jobs-refresh-btn:hover:not(:disabled) {
  color: var(--text-main);
}

.jobs-error {
  margin: 0;
  font-size: 0.74rem;
  color: #b91c1c;
}

.jobs-empty {
  font-size: 0.75rem;
  color: var(--text-muted);
  padding: 6px 0;
}

.jobs-list {
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.job-item {
  border: 1px solid var(--glass-border-subtle);
  border-radius: 8px;
  background: var(--surface-1);
  overflow: hidden;
}

.job-header {
  display: flex;
  align-items: center;
  gap: 7px;
  padding: 7px 10px;
  cursor: pointer;
  font-size: 0.76rem;
}

.job-header:hover {
  background: color-mix(in srgb, var(--text-main) 2.5%, transparent);
}

.job-name {
  font-weight: 600;
  color: var(--text-main);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  min-width: 0;
}

.job-runner-pill {
  font-family: var(--font-mono);
  font-size: 0.66rem;
  padding: 1px 6px;
  border-radius: 4px;
  background: var(--bg-panel);
  border: 1px solid var(--glass-border-subtle);
  color: var(--text-muted);
  flex-shrink: 0;
}

.job-status-text {
  margin-left: auto;
  font-size: 0.7rem;
  color: var(--text-muted);
  flex-shrink: 0;
}

.job-duration {
  font-family: var(--font-mono);
  font-size: 0.71rem;
  color: var(--text-soft);
  min-width: 52px;
  text-align: right;
  flex-shrink: 0;
}

.job-log-toggle-btn {
  height: 22px;
  padding: 0 8px;
  border-radius: 5px;
  border: 1px solid var(--glass-border-subtle);
  background: var(--bg-panel);
  color: var(--text-soft);
  font-size: 0.69rem;
  font-weight: 500;
  cursor: pointer;
  white-space: nowrap;
  flex-shrink: 0;
  transition: background 0.14s ease, border-color 0.14s ease, color 0.14s ease;
}

.job-log-toggle-btn:hover {
  background: var(--bg-hover);
  color: var(--text-main);
  border-color: var(--glass-border);
}

.job-log-toggle-btn.active {
  border-color: color-mix(in srgb, var(--accent-blue) 45%, transparent);
  background: color-mix(in srgb, var(--accent-blue) 12%, transparent);
  color: var(--accent-blue);
}

.job-link-btn {
  width: 22px;
  height: 22px;
  border-radius: 5px;
  border: none;
  background: transparent;
  color: var(--text-muted);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  flex-shrink: 0;
}

.job-link-btn:hover {
  background: var(--bg-panel);
  color: var(--text-main);
}

.steps-list {
  border-top: 1px solid var(--glass-border-subtle);
  padding: 6px 10px 8px 16px;
  display: flex;
  flex-direction: column;
  gap: 2px;
  background: color-mix(in srgb, var(--bg-panel) 55%, transparent);
}

.step-item {
  display: flex;
  flex-direction: column;
}

.step-chevron {
  width: 14px;
  height: 14px;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  color: var(--text-muted);
  flex-shrink: 0;
  transition: transform 220ms cubic-bezier(0.22, 1, 0.36, 1), color 0.14s ease;
}

.step-chevron.open {
  transform: rotate(90deg);
  color: var(--accent-blue);
}

.step-row {
  display: flex;
  align-items: center;
  gap: 7px;
  padding: 3px 6px;
  margin: 0 -6px;
  border-radius: 5px;
  font-size: 0.72rem;
  color: var(--text-soft);
  line-height: 1.4;
}

.step-row.clickable {
  cursor: pointer;
  transition: background 0.12s ease;
}

.step-row.clickable:hover {
  background: color-mix(in srgb, var(--text-muted) 10%, transparent);
}

.step-row.clickable.is-focused {
  background: color-mix(in srgb, var(--accent-blue) 12%, transparent);
}

.step-row.kind-failure {
  color: #b91c1c;
  font-weight: 600;
}

.step-row.kind-running {
  color: #b45309;
  font-weight: 500;
}

.step-num {
  font-family: var(--font-mono);
  font-size: 0.68rem;
  color: var(--text-muted);
  min-width: 18px;
  text-align: right;
  flex-shrink: 0;
}

.step-name {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.step-duration {
  font-family: var(--font-mono);
  font-size: 0.69rem;
  color: var(--text-muted);
  flex-shrink: 0;
}

.status-dot-sm {
  width: 8px;
  height: 8px;
  border-radius: 50%;
  flex-shrink: 0;
  background: var(--text-muted);
}

.status-dot-xs {
  width: 6px;
  height: 6px;
  border-radius: 50%;
  flex-shrink: 0;
  background: var(--text-muted);
}

.status-dot-sm.kind-success,
.status-dot-xs.kind-success { background: #16a34a; }
.status-dot-sm.kind-failure,
.status-dot-xs.kind-failure { background: #dc2626; }
.status-dot-sm.kind-running,
.status-dot-xs.kind-running { background: #d97706; }

.spinning {
  animation: ci-spin 1.1s linear infinite;
}

@keyframes ci-spin {
  from { transform: rotate(0deg); }
  to { transform: rotate(360deg); }
}

@media (max-width: 760px) {
  .run-row-main {
    grid-template-columns: 16px 18px minmax(0, 1fr) auto;
    row-gap: 6px;
  }

  .run-ref-col {
    grid-column: 3 / 4;
  }

  .run-timing-col {
    grid-column: 4 / 5;
  }

  .run-actions {
    grid-column: 3 / 5;
    justify-content: flex-start;
  }

  .run-jobs-panel {
    padding-left: 14px;
  }
}

.ci-fade-enter-active,
.ci-fade-leave-active {
  transition: opacity 0.16s ease;
}

.ci-fade-enter-from,
.ci-fade-leave-to {
  opacity: 0;
}
</style>
