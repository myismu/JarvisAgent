<!--
# GitActionsModal.vue — GitHub Actions（CI/CD）流水线状态监控与失败日志一键排错弹窗

展示当前分支或全仓库的最近 GitHub Actions 运行状态（绿/黄/红），对失败构建支持一键拉取
失败作业尾部错误日志并自动构造排错上下文送入主对话区，交由 Jarvis 定位修复。

## Key Exports
- `GitActionsModal`: GitHub Actions 流水线详情与排错模态窗组件

## Dependencies
- Internal: `@/stores/github`, `@/stores/git`, `@/composables/useProjectChatDispatch`, `@/composables/useToast`, `@/utils/commandError`
-->
<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import { useGitHubStore } from '../../stores/github';
import { useGitStore } from '../../stores/git';
import { useProjectChatDispatch } from '../../composables/useProjectChatDispatch';
import { showToast } from '../../composables/useToast';
import { extractCommandErrorMessage } from '../../utils/commandError';
import type { GitHubWorkflowRun } from '../../types';

const props = defineProps<{
  open: boolean;
}>();

const emit = defineEmits<{
  (e: 'close'): void;
}>();

const { t } = useI18n();
const github = useGitHubStore();
const git = useGitStore();
const { dispatchPromptToNewProjectChat } = useProjectChatDispatch();

const filterCurrentBranch = ref(true);
const fetchingRunId = ref<number | null>(null);
const localError = ref('');

const currentBranch = computed(() => git.summary?.branch ?? '');

async function refreshRuns() {
  const repoRef = github.currentRepoRef;
  if (!github.loggedIn || !repoRef) return;
  localError.value = '';
  try {
    const branch = filterCurrentBranch.value && currentBranch.value ? currentBranch.value : null;
    await github.loadWorkflowRuns(repoRef.owner, repoRef.repo, branch);
  } catch (err) {
    localError.value = extractCommandErrorMessage(err);
  }
}

function runStatusKind(run: GitHubWorkflowRun): 'success' | 'failure' | 'running' | 'neutral' {
  if (run.status === 'queued' || run.status === 'in_progress' || run.status === 'waiting') {
    return 'running';
  }
  if (run.conclusion === 'success') return 'success';
  if (run.conclusion === 'failure' || run.conclusion === 'timed_out') return 'failure';
  return 'neutral';
}

function runStatusLabel(run: GitHubWorkflowRun): string {
  const kind = runStatusKind(run);
  if (kind === 'running') return t('github.ciStatusRunning');
  if (kind === 'success') return t('github.ciStatusSuccess');
  if (kind === 'failure') return t('github.ciStatusFailure');
  return run.conclusion || run.status;
}

async function handleTroubleshootRun(run: GitHubWorkflowRun) {
  const repoRef = github.currentRepoRef;
  if (!repoRef || fetchingRunId.value !== null) return;
  fetchingRunId.value = run.id;
  localError.value = '';
  try {
    const failedLog = await github.fetchFailedJobLogs(repoRef.owner, repoRef.repo, run.id);
    const lines = [
      `GitHub Actions 流水线「${run.name}」（分支 \`${run.headBranch}\`，Run #${run.runNumber}）构建失败，请帮我排查根因并修复：`,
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

async function handleOpenRun(url: string) {
  try {
    await github.openExternalUrl(url);
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
  }
}

function formatDate(iso: string): string {
  if (!iso) return '';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return '';
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${d.getMonth() + 1}/${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

function onKeydown(e: KeyboardEvent) {
  if (!props.open || fetchingRunId.value !== null || e.repeat) return;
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
      void refreshRuns();
    } else {
      window.removeEventListener('keydown', onKeydown);
    }
  },
  { immediate: true },
);

watch(filterCurrentBranch, () => {
  if (props.open) {
    void refreshRuns();
  }
});

onBeforeUnmount(() => {
  window.removeEventListener('keydown', onKeydown);
});
</script>

<template>
  <Teleport to="body">
    <Transition name="ci-fade">
      <div v-if="open" class="ci-modal-overlay" @click="fetchingRunId === null && emit('close')">
        <div
          class="ci-modal"
          role="dialog"
          aria-modal="true"
          :aria-label="t('github.ciModalTitle')"
          @click.stop
        >
          <header class="ci-header">
            <div class="ci-header-left">
              <span class="ci-dot-title" aria-hidden="true"></span>
              <h3>{{ t('github.ciModalTitle') }}</h3>
              <span v-if="github.currentRepoRef" class="repo-badge">
                {{ github.currentRepoRef.fullName }}
              </span>
            </div>
            <button
              type="button"
              class="ci-close-btn"
              :disabled="fetchingRunId !== null"
              :aria-label="t('settings.actions.cancel')"
              @click="emit('close')"
            >
              <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round">
                <line x1="18" y1="6" x2="6" y2="18"></line>
                <line x1="6" y1="6" x2="18" y2="18"></line>
              </svg>
            </button>
          </header>

          <div class="ci-toolbar">
            <label class="branch-filter-check">
              <input v-model="filterCurrentBranch" type="checkbox" />
              <span>{{ t('github.ciOnlyCurrentBranch', { branch: currentBranch }) }}</span>
            </label>
            <button
              type="button"
              class="mini-btn"
              :disabled="github.loadingWorkflowRuns"
              @click="refreshRuns"
            >
              {{ github.loadingWorkflowRuns ? t('git.syncing') : t('github.refreshBtn') }}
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
            <div
              v-for="run in github.workflowRuns"
              :key="run.id"
              class="run-row"
            >
              <span class="run-indicator" :class="`kind-${runStatusKind(run)}`"></span>
              <div class="run-main">
                <div class="run-title-line">
                  <span class="run-name">{{ run.name }}</span>
                  <span class="run-num">#{{ run.runNumber }}</span>
                  <span class="run-status-pill" :class="`kind-${runStatusKind(run)}`">
                    {{ runStatusLabel(run) }}
                  </span>
                </div>
                <div class="run-sub-line">
                  <span class="run-display">{{ run.displayTitle }}</span>
                  <span class="run-branch">{{ run.headBranch }}</span>
                  <span class="run-time">{{ formatDate(run.updatedAt) }}</span>
                </div>
              </div>
              <div class="run-actions">
                <button
                  v-if="runStatusKind(run) === 'failure'"
                  type="button"
                  class="troubleshoot-btn"
                  :disabled="fetchingRunId !== null"
                  @click="handleTroubleshootRun(run)"
                >
                  {{
                    fetchingRunId === run.id
                      ? t('github.ciFetchingLogs')
                      : t('github.ciSendLogsToJarvis')
                  }}
                </button>
                <button
                  type="button"
                  class="mini-btn"
                  @click="handleOpenRun(run.htmlUrl)"
                >
                  {{ t('github.openInGitHub') }}
                </button>
              </div>
            </div>
          </div>
        </div>
      </div>
    </Transition>
  </Teleport>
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
  z-index: 10000;
}

.ci-modal {
  background: var(--surface-strong, #fff);
  border: 1px solid var(--glass-border, rgba(0, 0, 0, 0.09));
  border-radius: 16px;
  width: min(94vw, 640px);
  max-height: 82vh;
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
}

.ci-dot-title {
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: var(--accent-blue);
}

.ci-header h3 {
  margin: 0;
  font-size: 0.92rem;
  font-weight: 600;
}

.repo-badge {
  font-family: var(--font-mono);
  font-size: 0.72rem;
  padding: 1px 7px;
  border-radius: 999px;
  background: var(--surface-1);
  border: 1px solid var(--glass-border-subtle);
  color: var(--text-muted);
}

.ci-close-btn {
  width: 26px;
  height: 26px;
  border: none;
  border-radius: 7px;
  background: transparent;
  color: var(--text-muted);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
}

.ci-toolbar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 8px 18px;
  border-bottom: 1px solid var(--glass-border-subtle);
  background: var(--surface-1);
}

.branch-filter-check {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-size: 0.76rem;
  color: var(--text-soft);
  cursor: pointer;
}

.ci-error {
  margin: 8px 18px 0;
  padding: 7px 10px;
  border-radius: 8px;
  border: 1px solid rgba(220, 38, 38, 0.25);
  background: rgba(220, 38, 38, 0.08);
  color: #b91c1c;
  font-size: 0.78rem;
}

.ci-list {
  flex: 1;
  overflow-y: auto;
  padding: 10px 18px 16px;
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.ci-empty {
  padding: 32px 12px;
  text-align: center;
  color: var(--text-muted);
  font-size: 0.82rem;
}

.run-row {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 9px 11px;
  border-radius: 9px;
  background: var(--surface-1);
  border: 1px solid var(--glass-border-subtle);
}

.run-indicator {
  width: 8px;
  height: 8px;
  border-radius: 50%;
  flex-shrink: 0;
  background: var(--text-muted);
}

.run-indicator.kind-success { background: #16a34a; }
.run-indicator.kind-failure { background: #dc2626; }
.run-indicator.kind-running { background: #d97706; }

.run-main {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 3px;
}

.run-title-line {
  display: flex;
  align-items: center;
  gap: 6px;
}

.run-name {
  font-size: 0.8rem;
  font-weight: 600;
}

.run-num {
  font-family: var(--font-mono);
  font-size: 0.72rem;
  color: var(--text-muted);
}

.run-status-pill {
  font-size: 0.66rem;
  font-weight: 600;
  padding: 1px 6px;
  border-radius: 999px;
  background: var(--bg-panel);
  color: var(--text-muted);
}

.run-status-pill.kind-success {
  background: rgba(22, 163, 74, 0.14);
  color: #15803d;
}

.run-status-pill.kind-failure {
  background: rgba(220, 38, 38, 0.14);
  color: #b91c1c;
}

.run-status-pill.kind-running {
  background: rgba(217, 119, 6, 0.14);
  color: #b45309;
}

.run-sub-line {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: 0.72rem;
  color: var(--text-muted);
}

.run-display {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.run-branch {
  font-family: var(--font-mono);
  flex-shrink: 0;
}

.run-time {
  margin-left: auto;
  font-family: var(--font-mono);
  flex-shrink: 0;
}

.run-actions {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  flex-shrink: 0;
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

.mini-btn {
  height: 27px;
  padding: 0 9px;
  border-radius: 6px;
  border: 1px solid var(--glass-border);
  background: var(--bg-panel);
  color: var(--text-main);
  font-size: 0.73rem;
  cursor: pointer;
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
