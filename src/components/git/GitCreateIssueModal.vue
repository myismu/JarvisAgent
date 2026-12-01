<!--
# GitCreateIssueModal.vue — 新建 GitHub Issue 弹窗（动态仓库标签 + AI 辅助起草）

在 GitHub Issues 面板内直接为当前关联仓库创建新 Issue：
1. 打开时通过 `GET /repos/{owner}/{repo}/labels` 动态拉取当前仓库在 GitHub 上真实配置的全部标签（含颜色与说明），不再写死静态按钮；
2. 将「缺陷 Bug / 新功能 / 优化改进」明确归属在「AI 辅助起草」区块内作为起草模板，并向模型透传仓库真实标签供优先匹配；
3. 保留自定义新标签输入与透明提示，默认勾选「创建后指派给我」，创建完成后刷新列表并自动选中，直接衔接「建分支交给 Jarvis 解决」。

## Key Exports
- `GitCreateIssueModal`: 新建 GitHub Issue 模态窗组件

## Dependencies
- Internal: `@/stores/github`, `@/stores/git`, `@/composables/useToast`, `@/utils/commandError`, `@/types`
-->
<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import { useGitHubStore } from '../../stores/github';
import { useGitStore } from '../../stores/git';
import { showToast } from '../../composables/useToast';
import { extractCommandErrorMessage } from '../../utils/commandError';
import type { GitHubIssueLabel, GitHubIssueSummary } from '../../types';

type IssueDraftTemplate = 'bug' | 'feature' | 'improvement';

const props = defineProps<{
  open: boolean;
}>();

const emit = defineEmits<{
  (e: 'close'): void;
  (e: 'created', issue: GitHubIssueSummary): void;
}>();

const { t } = useI18n();
const github = useGitHubStore();
const git = useGitStore();

const draftTemplate = ref<IssueDraftTemplate>('bug');
const aiIdea = ref('');
const title = ref('');
const body = ref('');
/** 已选中的仓库现有标签名列表（精确保持仓库原始大小写） */
const selectedRepoLabels = ref<string[]>([]);
const customLabelsInput = ref('');
const assignToSelf = ref(true);
const localError = ref('');
const labelsLoadError = ref('');

const creating = computed(() => github.busyAction === 'createIssue');
const drafting = computed(() => github.draftingIssue);
const busy = computed(() => creating.value || drafting.value);

const formattedCountdown = computed(() => {
  const secs = github.remainingSecs;
  const m = Math.floor(secs / 60);
  const s = secs % 60;
  return `${String(m).padStart(2, '0')}:${String(s).padStart(2, '0')}`;
});

/** 合并已勾选的仓库真实标签与手动输入的自定义标签，按忽略大小写去重并限制最多 10 个 */
const finalLabels = computed<string[]>(() => {
  const merged: string[] = [];
  const pushUnique = (raw: string) => {
    const clean = raw.trim();
    if (!clean) return;
    if (!merged.some((item) => item.toLowerCase() === clean.toLowerCase())) {
      merged.push(clean);
    }
  };
  for (const label of selectedRepoLabels.value) {
    pushUnique(label);
  }
  for (const part of customLabelsInput.value.split(/[,，]/)) {
    pushUnique(part);
  }
  return merged.slice(0, 10);
});

const canSubmit = computed(
  () =>
    github.loggedIn &&
    github.hasRepoScope &&
    Boolean(github.currentRepoRef) &&
    !busy.value &&
    title.value.trim().length > 0,
);

function resetForm() {
  draftTemplate.value = 'bug';
  aiIdea.value = '';
  title.value = '';
  body.value = '';
  selectedRepoLabels.value = [];
  customLabelsInput.value = '';
  assignToSelf.value = true;
  localError.value = '';
  labelsLoadError.value = '';
}

function isRepoLabelSelected(name: string): boolean {
  return selectedRepoLabels.value.some((item) => item.toLowerCase() === name.toLowerCase());
}

function toggleRepoLabel(label: GitHubIssueLabel) {
  if (busy.value) return;
  if (isRepoLabelSelected(label.name)) {
    selectedRepoLabels.value = selectedRepoLabels.value.filter(
      (item) => item.toLowerCase() !== label.name.toLowerCase(),
    );
  } else {
    selectedRepoLabels.value = [...selectedRepoLabels.value, label.name];
  }
}

function normalizeHexColor(raw: string): string | null {
  const clean = raw.replace(/^#/, '').trim();
  return /^[0-9a-fA-F]{6}$/.test(clean) ? `#${clean}` : null;
}

function labelDotStyle(hexColor: string): Record<string, string> {
  const hex = normalizeHexColor(hexColor);
  return hex ? { backgroundColor: hex } : {};
}

function labelChipStyle(label: GitHubIssueLabel): Record<string, string> {
  const hex = normalizeHexColor(label.color);
  if (!hex) return {};
  if (isRepoLabelSelected(label.name)) {
    return {
      borderColor: `${hex}99`,
      backgroundColor: `${hex}26`,
    };
  }
  return {
    borderColor: `${hex}44`,
  };
}

/** 从 GitHub 动态拉取当前仓库的真实标签列表 */
async function fetchCurrentRepoLabels() {
  const repoRef = github.currentRepoRef;
  if (!github.loggedIn || !repoRef) return;
  labelsLoadError.value = '';
  try {
    await github.loadRepoLabels(repoRef.owner, repoRef.repo);
  } catch (err) {
    labelsLoadError.value = extractCommandErrorMessage(err);
  }
}

function handleClose() {
  if (busy.value) return;
  emit('close');
}

function onKeydown(e: KeyboardEvent) {
  if (!props.open || busy.value || e.repeat) return;
  if (e.key === 'Escape') {
    e.preventDefault();
    handleClose();
  }
}

watch(
  () => props.open,
  async (open) => {
    if (open) {
      resetForm();
      window.addEventListener('keydown', onKeydown);
      try {
        await github.loadAuthState();
      } catch {
        // 忽略初始拉取异常
      }
      if (github.loggedIn && github.currentRepoRef) {
        void fetchCurrentRepoLabels();
      }
    } else {
      window.removeEventListener('keydown', onKeydown);
    }
  },
  { immediate: true },
);

watch(
  () => [props.open, github.loggedIn, github.currentRepoRef?.fullName ?? null] as const,
  ([open, loggedIn, fullName], [prevOpen, prevLoggedIn, prevFullName]) => {
    if (!open || !loggedIn || !fullName) return;
    // 在弹窗打开期间刚完成登录授权或切换了仓库时，自动补拉真实标签
    if (prevOpen && (!prevLoggedIn || fullName !== prevFullName)) {
      selectedRepoLabels.value = [];
      void fetchCurrentRepoLabels();
    }
  },
);

onBeforeUnmount(() => {
  window.removeEventListener('keydown', onKeydown);
});

async function handleStartLogin() {
  localError.value = '';
  try {
    await github.startDeviceLogin(true);
  } catch (err) {
    localError.value = extractCommandErrorMessage(err);
  }
}

async function handleCopyCode() {
  const code = github.pendingFlow?.userCode;
  if (!code) return;
  try {
    await navigator.clipboard.writeText(code);
    showToast(t('github.codeCopied'), 'info');
  } catch {
    // 忽略剪贴板权限异常
  }
}

async function handleOpenVerifyPage() {
  const url = github.pendingFlow?.verificationUri;
  if (!url) return;
  try {
    await github.openExternalUrl(url);
  } catch (err) {
    localError.value = extractCommandErrorMessage(err);
  }
}

/** 调用辅助模型将简短想法按选定模板扩写为结构化 Issue 草稿，并优先勾选仓库已有标签 */
async function handleAiDraft() {
  const idea = aiIdea.value.trim();
  if (!idea || busy.value) return;
  localError.value = '';
  try {
    const availableLabelNames = github.repoLabels.map((lb) => lb.name);
    const draft = await github.generateIssueDraft(
      git.workingDir?.trim() || null,
      idea,
      draftTemplate.value,
      availableLabelNames.length > 0 ? availableLabelNames : null,
    );
    title.value = draft.title;
    body.value = draft.body;

    // 命中当前仓库已有标签则高亮勾选（保持仓库原名大小写），其余并入自定义标签栏
    const nextSelected: string[] = [];
    const extraCustom: string[] = [];
    for (const rawLb of draft.suggestedLabels) {
      const clean = rawLb.trim();
      if (!clean) continue;
      const matchedRepoLabel = github.repoLabels.find(
        (repoLb) => repoLb.name.toLowerCase() === clean.toLowerCase(),
      );
      if (matchedRepoLabel) {
        if (!nextSelected.some((x) => x.toLowerCase() === matchedRepoLabel.name.toLowerCase())) {
          nextSelected.push(matchedRepoLabel.name);
        }
      } else if (!extraCustom.some((x) => x.toLowerCase() === clean.toLowerCase())) {
        extraCustom.push(clean);
      }
    }

    if (nextSelected.length > 0) {
      selectedRepoLabels.value = nextSelected;
    }
    if (extraCustom.length > 0) {
      const existingCustom = customLabelsInput.value
        .split(/[,，]/)
        .map((s) => s.trim())
        .filter(Boolean);
      for (const item of extraCustom) {
        if (!existingCustom.some((x) => x.toLowerCase() === item.toLowerCase())) {
          existingCustom.push(item);
        }
      }
      customLabelsInput.value = existingCustom.join(', ');
    }

    showToast(t('github.issueAiDraftSuccess', { model: draft.model }), 'info');
  } catch (err) {
    localError.value = extractCommandErrorMessage(err);
  }
}

async function handleCreateIssue() {
  const repoRef = github.currentRepoRef;
  if (!canSubmit.value || !repoRef) return;
  localError.value = '';
  try {
    const created = await github.createIssue(
      repoRef.owner,
      repoRef.repo,
      title.value.trim(),
      body.value.trim(),
      finalLabels.value,
      assignToSelf.value,
    );
    showToast(t('github.issueCreatedToast', { number: created.number }), 'info');
    emit('created', created);
    emit('close');
  } catch (err) {
    localError.value = extractCommandErrorMessage(err);
  }
}
</script>

<template>
  <Teleport to="body">
    <Transition name="issue-fade">
      <div v-if="open" class="issue-modal-overlay" @click="handleClose">
        <div
          class="issue-modal"
          role="dialog"
          aria-modal="true"
          :aria-label="t('github.createIssueModalTitle')"
          @click.stop
        >
          <header class="issue-header">
            <div class="issue-header-left">
              <span class="issue-dot" aria-hidden="true"></span>
              <h3>{{ t('github.createIssueModalTitle') }}</h3>
            </div>
            <button
              type="button"
              class="issue-close-btn"
              :disabled="busy"
              :aria-label="t('settings.actions.cancel')"
              @click="handleClose"
            >
              <svg
                viewBox="0 0 24 24"
                width="14"
                height="14"
                fill="none"
                stroke="currentColor"
                stroke-width="2"
                stroke-linecap="round"
                aria-hidden="true"
              >
                <line x1="18" y1="6" x2="6" y2="18"></line>
                <line x1="6" y1="6" x2="18" y2="18"></line>
              </svg>
            </button>
          </header>

          <!-- 未登录或缺少 repo 仓库写权限门禁 -->
          <div v-if="!github.loggedIn || !github.hasRepoScope" class="issue-body">
            <p class="issue-desc">
              {{
                !github.loggedIn
                  ? t('github.issuesNeedLoginHint')
                  : t('github.issueNeedRepoScopeDesc')
              }}
            </p>
            <div v-if="github.pendingFlow" class="inline-device-box">
              <div class="code-line">
                <span class="user-code">{{ github.pendingFlow.userCode }}</span>
                <button type="button" class="mini-btn" @click="handleCopyCode">
                  {{ t('github.copyCodeBtn') }}
                </button>
                <button type="button" class="mini-btn primary" @click="handleOpenVerifyPage">
                  {{ t('github.openVerifyPageBtn') }}
                </button>
              </div>
              <div class="code-footer">
                <span>{{ t('github.waitingAuthorize', { time: formattedCountdown }) }}</span>
                <button type="button" class="mini-btn" @click="github.cancelDeviceLogin()">
                  {{ t('settings.actions.cancel') }}
                </button>
              </div>
            </div>
            <p v-if="localError" class="issue-error" role="alert">{{ localError }}</p>
            <footer class="issue-actions">
              <button type="button" class="cancel-btn" @click="handleClose">
                {{ t('settings.actions.cancel') }}
              </button>
              <button
                v-if="!github.pendingFlow"
                type="button"
                class="confirm-btn"
                :disabled="!!github.busyAction"
                @click="handleStartLogin"
              >
                {{
                  github.busyAction === 'startLogin'
                    ? t('github.startingLogin')
                    : t('github.loginBtn')
                }}
              </button>
            </footer>
          </div>

          <!-- 新建 Issue 表单 -->
          <form v-else class="issue-body" @submit.prevent="handleCreateIssue">
            <div class="repo-meta-bar">
              <span class="repo-name-pill">{{ github.currentRepoRef?.fullName }}</span>
              <span class="repo-required-hint">{{ t('github.issueRequiredHint') }}</span>
            </div>

            <!-- AI 辅助起草区块（起草模板仅作用于 AI 文本结构，非 GitHub 必填字段） -->
            <div class="ai-assist-bar">
              <div class="ai-assist-head">
                <label class="ai-assist-label" for="gh-issue-idea">
                  {{ t('github.issueAiIdeaLabel') }}
                </label>
                <div class="template-group">
                  <span class="template-caption">{{ t('github.issueAiTemplateLabel') }}</span>
                  <div class="kind-pills" role="group" :aria-label="t('github.issueAiTemplateLabel')">
                    <button
                      type="button"
                      class="kind-pill"
                      :class="{ active: draftTemplate === 'bug' }"
                      :disabled="busy"
                      @click="draftTemplate = 'bug'"
                    >
                      {{ t('github.issueKindBug') }}
                    </button>
                    <button
                      type="button"
                      class="kind-pill"
                      :class="{ active: draftTemplate === 'feature' }"
                      :disabled="busy"
                      @click="draftTemplate = 'feature'"
                    >
                      {{ t('github.issueKindFeature') }}
                    </button>
                    <button
                      type="button"
                      class="kind-pill"
                      :class="{ active: draftTemplate === 'improvement' }"
                      :disabled="busy"
                      @click="draftTemplate = 'improvement'"
                    >
                      {{ t('github.issueKindImprovement') }}
                    </button>
                  </div>
                </div>
              </div>
              <div class="ai-assist-row">
                <input
                  id="gh-issue-idea"
                  v-model="aiIdea"
                  type="text"
                  class="field-input ai-idea-input"
                  :disabled="busy"
                  :placeholder="t('github.issueAiIdeaPlaceholder')"
                  @keydown.enter.prevent="handleAiDraft"
                />
                <button
                  type="button"
                  class="ai-draft-btn"
                  :disabled="busy || !aiIdea.trim()"
                  @click="handleAiDraft"
                >
                  {{ drafting ? t('github.issueAiDrafting') : t('github.issueAiDraftBtn') }}
                </button>
              </div>
            </div>

            <div class="field-group">
              <label class="field-label" for="gh-issue-title">
                {{ t('github.issueTitleLabel') }}
              </label>
              <input
                id="gh-issue-title"
                v-model="title"
                type="text"
                class="field-input"
                :disabled="busy"
                :placeholder="t('github.issueTitlePlaceholder')"
              />
            </div>

            <div class="field-group">
              <label class="field-label" for="gh-issue-body">
                {{ t('github.issueBodyLabel') }}
              </label>
              <textarea
                id="gh-issue-body"
                v-model="body"
                class="field-textarea"
                rows="6"
                :disabled="busy"
                :placeholder="t('github.issueBodyPlaceholder')"
              ></textarea>
            </div>

            <!-- 动态拉取当前仓库在 GitHub 上的真实标签列表 -->
            <div class="field-group">
              <div class="labels-head-row">
                <label class="field-label" for="gh-issue-custom-labels">
                  {{ t('github.issueLabelsLabel') }}
                </label>
                <span v-if="github.loadingRepoLabels" class="labels-meta-hint">
                  {{ t('github.issueLabelsLoading') }}
                </span>
                <span v-else-if="github.repoLabels.length > 0" class="labels-meta-hint">
                  {{ t('github.issueLabelsSyncedCount', { count: github.repoLabels.length }) }}
                </span>
              </div>

              <div v-if="labelsLoadError" class="labels-inline-error">
                <span>{{ t('github.issueLabelsLoadFailed') }}</span>
                <button
                  type="button"
                  class="inline-retry-btn"
                  :disabled="github.loadingRepoLabels"
                  @click="fetchCurrentRepoLabels"
                >
                  {{ t('github.refreshBtn') }}
                </button>
              </div>
              <div v-else-if="github.repoLabels.length > 0" class="repo-labels-pool">
                <button
                  v-for="label in github.repoLabels"
                  :key="label.name"
                  type="button"
                  class="repo-label-chip"
                  :class="{ active: isRepoLabelSelected(label.name) }"
                  :style="labelChipStyle(label)"
                  :title="label.description || label.name"
                  :disabled="busy"
                  @click="toggleRepoLabel(label)"
                >
                  <span
                    class="label-color-dot"
                    :style="labelDotStyle(label.color)"
                    aria-hidden="true"
                  ></span>
                  <span>{{ label.name }}</span>
                </button>
              </div>
              <div v-else-if="!github.loadingRepoLabels" class="labels-empty-hint">
                {{ t('github.issueLabelsEmptyHint') }}
              </div>

              <input
                id="gh-issue-custom-labels"
                v-model="customLabelsInput"
                type="text"
                class="field-input"
                :disabled="busy"
                :placeholder="t('github.issueCustomLabelsPlaceholder')"
              />
              <span class="labels-sub-hint">{{ t('github.issueCustomLabelsHint') }}</span>
            </div>

            <label class="assign-check">
              <input v-model="assignToSelf" type="checkbox" :disabled="busy" />
              <span>
                {{
                  github.profile?.login
                    ? t('github.issueAssignSelfOption', { login: github.profile.login })
                    : t('github.issueAssignSelfOptionSimple')
                }}
              </span>
            </label>

            <p v-if="localError" class="issue-error" role="alert">{{ localError }}</p>

            <footer class="issue-actions">
              <button type="button" class="cancel-btn" :disabled="busy" @click="handleClose">
                {{ t('settings.actions.cancel') }}
              </button>
              <button type="submit" class="confirm-btn" :disabled="!canSubmit">
                {{ creating ? t('github.creatingIssueBtn') : t('github.createIssueConfirmBtn') }}
              </button>
            </footer>
          </form>
        </div>
      </div>
    </Transition>
  </Teleport>
</template>

<style scoped>
.issue-modal-overlay {
  position: fixed;
  inset: 0;
  background: rgba(0, 0, 0, 0.36);
  backdrop-filter: blur(4px);
  -webkit-backdrop-filter: blur(4px);
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 16px;
  z-index: 10000;
}

.issue-modal {
  background: var(--surface-strong, #fff);
  border: 1px solid var(--glass-border, rgba(0, 0, 0, 0.09));
  border-radius: 16px;
  width: min(94vw, 620px);
  max-height: 90vh;
  display: flex;
  flex-direction: column;
  box-shadow: 0 18px 48px rgba(0, 0, 0, 0.16), 0 2px 8px rgba(0, 0, 0, 0.06);
  overflow: hidden;
  color: var(--text-main);
}

.issue-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 16px 18px 12px;
  flex-shrink: 0;
}

.issue-header-left {
  display: flex;
  align-items: center;
  gap: 8px;
}

.issue-dot {
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: var(--accent-blue);
}

.issue-header h3 {
  margin: 0;
  font-size: 0.94rem;
  font-weight: 600;
}

.issue-close-btn {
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

.issue-close-btn:hover:not(:disabled) {
  background: color-mix(in srgb, var(--text-main) 6%, transparent);
  color: var(--text-main);
}

.issue-body {
  display: flex;
  flex-direction: column;
  gap: 11px;
  padding: 0 18px 0;
  overflow-y: auto;
}

.issue-desc {
  margin: 0;
  font-size: 0.82rem;
  line-height: 1.55;
  color: var(--text-soft);
}

.repo-meta-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 8px;
  padding: 8px 10px;
  border-radius: 9px;
  background: var(--surface-1);
  border: 1px solid var(--glass-border-subtle);
  font-size: 0.78rem;
}

.repo-name-pill {
  font-family: var(--font-mono);
  font-weight: 600;
  color: var(--text-main);
}

.repo-required-hint {
  font-size: 0.72rem;
  color: var(--text-muted);
}

.ai-assist-bar {
  display: flex;
  flex-direction: column;
  gap: 7px;
  padding: 9px 10px;
  border-radius: 9px;
  background: color-mix(in srgb, var(--accent-blue) 5%, var(--surface-1));
  border: 1px solid color-mix(in srgb, var(--accent-blue) 22%, transparent);
}

.ai-assist-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 6px;
}

.ai-assist-label {
  font-size: 0.73rem;
  font-weight: 600;
  color: var(--accent-blue);
}

.template-group {
  display: inline-flex;
  align-items: center;
  gap: 5px;
}

.template-caption {
  font-size: 0.7rem;
  color: var(--text-muted);
}

.kind-pills {
  display: inline-flex;
  gap: 4px;
}

.kind-pill {
  height: 22px;
  padding: 0 7px;
  border-radius: 5px;
  border: 1px solid var(--glass-border-subtle);
  background: var(--bg-panel);
  color: var(--text-muted);
  font-size: 0.7rem;
  cursor: pointer;
}

.kind-pill.active {
  background: color-mix(in srgb, var(--accent-blue) 14%, transparent);
  border-color: color-mix(in srgb, var(--accent-blue) 48%, transparent);
  color: var(--accent-blue);
  font-weight: 600;
}

.ai-assist-row {
  display: flex;
  align-items: center;
  gap: 8px;
}

.ai-idea-input {
  flex: 1;
  min-width: 0;
  background: var(--bg-panel);
}

.ai-draft-btn {
  height: 34px;
  padding: 0 12px;
  border-radius: 8px;
  border: 1px solid color-mix(in srgb, var(--accent-blue) 42%, transparent);
  background: color-mix(in srgb, var(--accent-blue) 12%, transparent);
  color: var(--accent-blue);
  font-size: 0.76rem;
  font-weight: 600;
  cursor: pointer;
  white-space: nowrap;
}

.ai-draft-btn:hover:not(:disabled) {
  background: color-mix(in srgb, var(--accent-blue) 20%, transparent);
}

.ai-draft-btn:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}

.field-group {
  display: flex;
  flex-direction: column;
  gap: 5px;
}

.field-label {
  font-size: 0.78rem;
  font-weight: 600;
}

.labels-head-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}

.labels-meta-hint {
  font-size: 0.7rem;
  color: var(--text-muted);
}

.labels-inline-error {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 6px 8px;
  border-radius: 7px;
  background: rgba(217, 119, 6, 0.08);
  border: 1px solid rgba(217, 119, 6, 0.25);
  color: #b45309;
  font-size: 0.73rem;
}

.inline-retry-btn {
  height: 22px;
  padding: 0 8px;
  border-radius: 5px;
  border: 1px solid currentColor;
  background: transparent;
  color: inherit;
  font-size: 0.7rem;
  cursor: pointer;
}

.repo-labels-pool {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
  max-height: 92px;
  overflow-y: auto;
  padding: 2px 1px;
}

.repo-label-chip {
  height: 25px;
  padding: 0 9px;
  border-radius: 999px;
  border: 1px solid var(--glass-border);
  background: var(--surface-1);
  color: var(--text-main);
  font-size: 0.73rem;
  display: inline-flex;
  align-items: center;
  gap: 5px;
  cursor: pointer;
  transition: border-color 0.14s ease, background-color 0.14s ease;
}

.repo-label-chip:hover:not(:disabled) {
  background: var(--bg-hover);
}

.repo-label-chip.active {
  font-weight: 600;
  box-shadow: inset 0 0 0 1px color-mix(in srgb, var(--accent-blue) 35%, transparent);
}

.label-color-dot {
  width: 8px;
  height: 8px;
  border-radius: 50%;
  flex-shrink: 0;
  background: var(--text-muted);
}

.labels-empty-hint,
.labels-sub-hint {
  font-size: 0.71rem;
  color: var(--text-muted);
  line-height: 1.4;
}

.field-input,
.field-textarea {
  border: 1px solid var(--glass-border);
  border-radius: 8px;
  background: var(--surface-1);
  color: var(--text-main);
  padding: 8px 10px;
  font-size: 0.82rem;
  font-family: inherit;
}

.field-input {
  height: 34px;
  padding: 0 10px;
}

.field-textarea {
  resize: vertical;
  line-height: 1.5;
}

.field-input:focus,
.field-textarea:focus {
  outline: none;
  border-color: var(--accent-blue);
}

.assign-check {
  display: inline-flex;
  align-items: center;
  gap: 7px;
  font-size: 0.8rem;
  color: var(--text-soft);
  cursor: pointer;
}

.inline-device-box {
  padding: 12px;
  border-radius: 9px;
  background: color-mix(in srgb, var(--accent-blue) 6%, var(--surface-1));
  border: 1px solid color-mix(in srgb, var(--accent-blue) 28%, transparent);
  display: flex;
  flex-direction: column;
  gap: 10px;
}

.code-line {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px;
}

.user-code {
  font-family: var(--font-mono);
  font-size: 1.08rem;
  font-weight: 700;
  letter-spacing: 0.1em;
  padding: 4px 10px;
  border-radius: 7px;
  background: var(--bg-panel);
  border: 1px solid var(--glass-border);
  user-select: all;
}

.code-footer {
  display: flex;
  align-items: center;
  justify-content: space-between;
  font-size: 0.74rem;
  color: var(--text-muted);
}

.mini-btn {
  height: 28px;
  padding: 0 10px;
  border-radius: 6px;
  border: 1px solid var(--glass-border);
  background: var(--bg-panel);
  color: var(--text-main);
  font-size: 0.76rem;
  cursor: pointer;
}

.mini-btn.primary {
  background: var(--btn-primary-bg);
  color: var(--btn-primary-fg);
  border-color: transparent;
}

.issue-error {
  margin: 0;
  padding: 7px 10px;
  border-radius: 8px;
  border: 1px solid rgba(220, 38, 38, 0.25);
  background: rgba(220, 38, 38, 0.08);
  color: #b91c1c;
  font-size: 0.78rem;
  line-height: 1.45;
}

.issue-actions {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  gap: 8px;
  margin: 4px -18px 0;
  padding: 12px 18px;
  border-top: 1px solid color-mix(in srgb, var(--text-main) 7%, transparent);
  background: color-mix(in srgb, var(--text-main) 1.5%, transparent);
}

.cancel-btn,
.confirm-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  height: 32px;
  padding: 0 14px;
  border-radius: 8px;
  font-size: 0.82rem;
  font-weight: 500;
  cursor: pointer;
}

.cancel-btn {
  background: transparent;
  color: var(--text-main);
  border: 1px solid color-mix(in srgb, var(--text-main) 14%, transparent);
}

.confirm-btn {
  background: var(--btn-primary-bg);
  color: var(--btn-primary-fg);
  border: 1px solid transparent;
}

.cancel-btn:disabled,
.confirm-btn:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}

.issue-fade-enter-active,
.issue-fade-leave-active {
  transition: opacity 0.16s ease;
}

.issue-fade-enter-from,
.issue-fade-leave-to {
  opacity: 0;
}
</style>
