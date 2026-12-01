<!--
# GitCreatePrModal.vue — 一键发起 GitHub Pull Request 弹窗

支持在当前分支上选择目标基准分支、一键调用 AI 基于分支提交与代码差异起草 PR 标题与正文、
切换 Draft 草稿模式，并在创建前由后端自动补推未同步的源分支提交。

## Key Exports
- `GitCreatePrModal`: 创建 Pull Request 模态窗组件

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
import type { GitHubPrSummary } from '../../types';

const props = defineProps<{
  open: boolean;
}>();

const emit = defineEmits<{
  (e: 'close'): void;
  (e: 'created', pr: GitHubPrSummary): void;
}>();

const { t } = useI18n();
const github = useGitHubStore();
const git = useGitStore();

const title = ref('');
const body = ref('');
const baseBranch = ref('');
const isDraft = ref(false);
const localError = ref('');
const createdPr = ref<GitHubPrSummary | null>(null);

const currentBranch = computed(() => git.summary?.branch ?? '');
const creating = computed(() => github.busyAction === 'createPr');
const drafting = computed(() => github.draftingPr);
const busy = computed(() => creating.value || drafting.value);

const formattedCountdown = computed(() => {
  const secs = github.remainingSecs;
  const m = Math.floor(secs / 60);
  const s = secs % 60;
  return `${String(m).padStart(2, '0')}:${String(s).padStart(2, '0')}`;
});

/** 可选目标基准分支列表：默认分支置顶，合并本地与远程已知分支去重 */
const baseBranchOptions = computed(() => {
  const set = new Set<string>();
  const def = github.currentRepoRef?.defaultBranch;
  if (def) set.add(def);
  for (const br of git.refs.localBranches) {
    if (!br.isUnborn && br.name) set.add(br.name);
  }
  for (const br of git.refs.remoteBranches) {
    const clean = br.name.replace(/^origin\//, '');
    if (clean && clean !== 'HEAD') set.add(clean);
  }
  return [...set];
});

const sameBranchWarning = computed(
  () => Boolean(currentBranch.value) && currentBranch.value === baseBranch.value,
);

const canSubmit = computed(
  () =>
    github.loggedIn &&
    github.hasRepoScope &&
    Boolean(github.currentRepoRef) &&
    Boolean(git.workingDir) &&
    !busy.value &&
    !sameBranchWarning.value &&
    title.value.trim().length > 0 &&
    baseBranch.value.trim().length > 0,
);

function resetForm() {
  const def = github.currentRepoRef?.defaultBranch || 'main';
  baseBranch.value = def;
  title.value = '';
  body.value = '';
  isDraft.value = false;
  localError.value = '';
  createdPr.value = null;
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
    } else {
      window.removeEventListener('keydown', onKeydown);
    }
  },
  { immediate: true },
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

async function handleAiDraft() {
  if (!git.workingDir || !baseBranch.value || busy.value) return;
  localError.value = '';
  try {
    const draft = await github.generatePrDraft(git.workingDir, baseBranch.value);
    title.value = draft.title;
    body.value = draft.body;
    showToast(t('github.prAiDraftSuccess', { model: draft.model }), 'info');
  } catch (err) {
    localError.value = extractCommandErrorMessage(err);
  }
}

async function handleCreatePr() {
  if (!canSubmit.value || !git.workingDir) return;
  localError.value = '';
  try {
    const pr = await github.createPr(
      git.workingDir,
      title.value.trim(),
      body.value.trim(),
      currentBranch.value,
      baseBranch.value.trim(),
      isDraft.value,
    );
    createdPr.value = pr;
    showToast(t('github.prCreatedToast', { number: pr.number }), 'info');
    await git.refreshAll();
  } catch (err) {
    localError.value = extractCommandErrorMessage(err);
  }
}

async function handleOpenPrInBrowser() {
  if (!createdPr.value?.htmlUrl) return;
  try {
    await github.openExternalUrl(createdPr.value.htmlUrl);
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
  }
}

function handleInspectCreatedPr() {
  if (!createdPr.value) return;
  emit('created', createdPr.value);
  emit('close');
}
</script>

<template>
  <Teleport to="body">
    <Transition name="pr-fade">
      <div v-if="open" class="pr-modal-overlay" @click="handleClose">
        <div
          class="pr-modal"
          role="dialog"
          aria-modal="true"
          :aria-label="t('github.createPrModalTitle')"
          @click.stop
        >
          <header class="pr-header">
            <div class="pr-header-left">
              <span class="pr-dot" aria-hidden="true"></span>
              <h3>{{ t('github.createPrModalTitle') }}</h3>
            </div>
            <button
              type="button"
              class="pr-close-btn"
              :disabled="busy"
              :aria-label="t('settings.actions.cancel')"
              @click="handleClose"
            >
              <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true">
                <line x1="18" y1="6" x2="6" y2="18"></line>
                <line x1="6" y1="6" x2="18" y2="18"></line>
              </svg>
            </button>
          </header>

          <!-- 创建成功态 -->
          <div v-if="createdPr" class="pr-body">
            <div class="pr-success-box">
              <div class="success-title">
                {{ t('github.prCreatedSuccessTitle', { number: createdPr.number }) }}
              </div>
              <div class="success-name">{{ createdPr.title }}</div>
              <div class="success-url">{{ createdPr.htmlUrl }}</div>
            </div>
            <footer class="pr-actions">
              <button type="button" class="cancel-btn" @click="handleOpenPrInBrowser">
                {{ t('github.openInGitHub') }}
              </button>
              <button type="button" class="confirm-btn" @click="handleInspectCreatedPr">
                {{ t('github.openInReviewTabBtn') }}
              </button>
            </footer>
          </div>

          <!-- 未登录或缺少 repo 权限 -->
          <div v-else-if="!github.loggedIn || !github.hasRepoScope" class="pr-body">
            <p class="pr-desc">
              {{
                !github.loggedIn
                  ? t('github.prNeedLoginDesc')
                  : t('github.publishNeedRepoScopeDesc')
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
            <p v-if="localError" class="pr-error" role="alert">{{ localError }}</p>
            <footer class="pr-actions">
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

          <!-- PR 编辑表单 -->
          <form v-else class="pr-body" @submit.prevent="handleCreatePr">
            <div class="repo-flow-bar">
              <span class="repo-name-pill">{{ github.currentRepoRef?.fullName }}</span>
              <span class="branch-flow">
                <code>{{ currentBranch }}</code>
                <span>-></span>
                <select v-model="baseBranch" class="base-select" :disabled="busy">
                  <option v-for="br in baseBranchOptions" :key="br" :value="br">
                    {{ br }}
                  </option>
                </select>
              </span>
            </div>

            <p v-if="sameBranchWarning" class="pr-warn">
              {{ t('github.prSameBranchWarn') }}
            </p>

            <div class="field-group">
              <div class="field-header-row">
                <label class="field-label" for="gh-pr-title">
                  {{ t('github.prTitleLabel') }}
                </label>
                <button
                  type="button"
                  class="ai-draft-btn"
                  :disabled="busy || sameBranchWarning"
                  @click="handleAiDraft"
                >
                  {{ drafting ? t('github.prAiDrafting') : t('github.prAiDraftBtn') }}
                </button>
              </div>
              <input
                id="gh-pr-title"
                v-model="title"
                type="text"
                class="field-input"
                :disabled="busy"
                :placeholder="t('github.prTitlePlaceholder')"
              />
            </div>

            <div class="field-group">
              <label class="field-label" for="gh-pr-body">
                {{ t('github.prBodyLabel') }}
              </label>
              <textarea
                id="gh-pr-body"
                v-model="body"
                class="field-textarea"
                rows="8"
                :disabled="busy"
                :placeholder="t('github.prBodyPlaceholder')"
              ></textarea>
            </div>

            <label class="draft-check">
              <input v-model="isDraft" type="checkbox" :disabled="busy" />
              <span>{{ t('github.prDraftOption') }}</span>
            </label>

            <p v-if="localError" class="pr-error" role="alert">{{ localError }}</p>

            <footer class="pr-actions">
              <button type="button" class="cancel-btn" :disabled="busy" @click="handleClose">
                {{ t('settings.actions.cancel') }}
              </button>
              <button type="submit" class="confirm-btn" :disabled="!canSubmit">
                {{ creating ? t('github.creatingPrBtn') : t('github.createPrConfirmBtn') }}
              </button>
            </footer>
          </form>
        </div>
      </div>
    </Transition>
  </Teleport>
</template>

<style scoped>
.pr-modal-overlay {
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

.pr-modal {
  background: var(--surface-strong, #fff);
  border: 1px solid var(--glass-border, rgba(0, 0, 0, 0.09));
  border-radius: 16px;
  width: min(94vw, 580px);
  max-height: 88vh;
  display: flex;
  flex-direction: column;
  box-shadow: 0 18px 48px rgba(0, 0, 0, 0.16), 0 2px 8px rgba(0, 0, 0, 0.06);
  overflow: hidden;
  color: var(--text-main);
}

.pr-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 16px 18px 12px;
  flex-shrink: 0;
}

.pr-header-left {
  display: flex;
  align-items: center;
  gap: 8px;
}

.pr-dot {
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: var(--accent-blue);
}

.pr-header h3 {
  margin: 0;
  font-size: 0.94rem;
  font-weight: 600;
}

.pr-close-btn {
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

.pr-close-btn:hover:not(:disabled) {
  background: color-mix(in srgb, var(--text-main) 6%, transparent);
  color: var(--text-main);
}

.pr-body {
  display: flex;
  flex-direction: column;
  gap: 12px;
  padding: 0 18px 0;
  overflow-y: auto;
}

.pr-desc {
  margin: 0;
  font-size: 0.82rem;
  line-height: 1.55;
  color: var(--text-soft);
}

.repo-flow-bar {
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

.branch-flow {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-family: var(--font-mono);
  font-size: 0.76rem;
}

.base-select {
  height: 26px;
  border: 1px solid var(--glass-border);
  border-radius: 6px;
  background: var(--bg-panel);
  color: var(--text-main);
  padding: 0 6px;
  font-family: var(--font-mono);
  font-size: 0.75rem;
}

.pr-warn {
  margin: 0;
  padding: 7px 10px;
  border-radius: 8px;
  background: rgba(217, 119, 6, 0.09);
  border: 1px solid rgba(217, 119, 6, 0.3);
  color: #b45309;
  font-size: 0.76rem;
}

.field-group {
  display: flex;
  flex-direction: column;
  gap: 5px;
}

.field-header-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}

.field-label {
  font-size: 0.78rem;
  font-weight: 600;
}

.ai-draft-btn {
  height: 25px;
  padding: 0 9px;
  border-radius: 6px;
  border: 1px solid color-mix(in srgb, var(--accent-blue) 40%, transparent);
  background: color-mix(in srgb, var(--accent-blue) 9%, transparent);
  color: var(--accent-blue);
  font-size: 0.74rem;
  font-weight: 500;
  cursor: pointer;
}

.ai-draft-btn:hover:not(:disabled) {
  background: color-mix(in srgb, var(--accent-blue) 16%, transparent);
}

.ai-draft-btn:disabled {
  opacity: 0.45;
  cursor: not-allowed;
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

.draft-check {
  display: inline-flex;
  align-items: center;
  gap: 7px;
  font-size: 0.8rem;
  color: var(--text-soft);
  cursor: pointer;
}

.pr-success-box {
  padding: 14px;
  border-radius: 10px;
  background: rgba(22, 163, 74, 0.08);
  border: 1px solid rgba(22, 163, 74, 0.25);
  display: flex;
  flex-direction: column;
  gap: 5px;
}

.success-title {
  font-size: 0.84rem;
  font-weight: 600;
  color: #15803d;
}

.success-name {
  font-size: 0.86rem;
  font-weight: 600;
}

.success-url {
  font-family: var(--font-mono);
  font-size: 0.73rem;
  color: var(--text-muted);
  word-break: break-all;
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

.pr-error {
  margin: 0;
  padding: 7px 10px;
  border-radius: 8px;
  border: 1px solid rgba(220, 38, 38, 0.25);
  background: rgba(220, 38, 38, 0.08);
  color: #b91c1c;
  font-size: 0.78rem;
  line-height: 1.45;
}

.pr-actions {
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

.pr-fade-enter-active,
.pr-fade-leave-active {
  transition: opacity 0.16s ease;
}

.pr-fade-enter-from,
.pr-fade-leave-to {
  opacity: 0;
}
</style>
