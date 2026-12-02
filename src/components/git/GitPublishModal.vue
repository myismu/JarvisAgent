<!--
# GitPublishModal.vue — 一键发布本地 Git 仓库到 GitHub 弹窗

支持未登录时原地通过 GitHub Device Flow 完成登录，已登录时填写仓库名称、描述与可见性
（默认私有仓库，可选公开），自动创建 GitHub 远程仓库、绑定 `origin` 并推送当前分支。

## Key Exports
- `GitPublishModal`: 一键发布本地仓库到 GitHub 模态窗组件

## Dependencies
- Internal: `@/stores/github`, `@/stores/git`, `@/composables/useToast`, `@/utils/commandError`
-->
<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import { useGitHubStore } from '../../stores/github';
import { useGitStore } from '../../stores/git';
import { showToast } from '../../composables/useToast';
import { extractCommandErrorMessage } from '../../utils/commandError';
import type { GitHubPublishResult } from '../../types';

const props = defineProps<{
  open: boolean;
}>();

const emit = defineEmits<{
  (e: 'close'): void;
}>();

const { t } = useI18n();
const github = useGitHubStore();
const git = useGitStore();

const nameInputRef = ref<HTMLInputElement | null>(null);
const repoName = ref('');
const description = ref('');
const isPrivate = ref(true);
const localError = ref('');
const published = ref<GitHubPublishResult | null>(null);

const publishing = computed(() => github.busyAction === 'publish');
const retryingPush = computed(() => git.busyAction === 'push');
const busy = computed(() => publishing.value || retryingPush.value);
const canPublish = computed(
  () =>
    github.loggedIn &&
    github.hasRepoScope &&
    repoName.value.trim().length > 0 &&
    !busy.value &&
    !git.summary?.isUnborn,
);

const formattedCountdown = computed(() => {
  const secs = github.remainingSecs;
  const m = Math.floor(secs / 60);
  const s = secs % 60;
  return `${String(m).padStart(2, '0')}:${String(s).padStart(2, '0')}`;
});

/** 从当前项目目录末级文件夹名推导出合法的默认 GitHub 仓库名 */
function suggestRepoName(): string {
  const raw = git.summary?.repoRoot || git.workingDir || '';
  const parts = raw.replace(/\\/g, '/').split('/').filter(Boolean);
  const base = parts[parts.length - 1] ?? '';
  const sanitized = base.replace(/[^A-Za-z0-9._-]+/g, '-').replace(/^-+|-+$/g, '');
  return sanitized || 'my-project';
}

function resetForm() {
  repoName.value = suggestRepoName();
  description.value = '';
  isPrivate.value = true;
  localError.value = '';
  published.value = null;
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
        // 忽略初始拉取异常，界面按未登录兜底
      }
      nextTick(() => nameInputRef.value?.focus());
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

async function handlePublish() {
  const dir = git.workingDir;
  if (!dir || !canPublish.value) return;
  localError.value = '';
  try {
    const res = await github.publishRepo(
      dir,
      repoName.value.trim(),
      description.value.trim() || null,
      isPrivate.value,
    );
    published.value = res;
    if (res.pushed) {
      showToast(res.message, 'info');
    } else {
      localError.value = res.pushError ?? res.message;
    }
    await git.refreshAll();
  } catch (err) {
    localError.value = extractCommandErrorMessage(err);
    await git.refreshAll();
  }
}

/** 仓库已建好并绑定 origin 但首次推送失败时，在弹窗内原地重试推送 */
async function handleRetryPush() {
  if (!published.value || retryingPush.value) return;
  localError.value = '';
  try {
    const pushRes = await git.push();
    published.value = {
      ...published.value,
      pushed: true,
      pushError: null,
      summary: pushRes.summary,
    };
    showToast(pushRes.message, 'info');
  } catch (err) {
    const msg = extractCommandErrorMessage(err);
    localError.value = msg;
    published.value = {
      ...published.value,
      pushed: false,
      pushError: msg,
    };
  }
}

async function handleOpenCreatedRepo() {
  if (!published.value?.htmlUrl) return;
  try {
    await github.openExternalUrl(published.value.htmlUrl);
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
  }
}
</script>

<template>
  <Teleport to="body">
    <Transition name="publish-fade">
      <div v-if="open" class="publish-modal-overlay" @click="handleClose">
        <div
          class="publish-modal"
          role="dialog"
          aria-modal="true"
          :aria-label="t('github.publishModalTitle')"
          @click.stop
        >
          <header class="publish-header">
            <div class="publish-header-left">
              <span class="publish-dot" aria-hidden="true"></span>
              <h3>{{ t('github.publishModalTitle') }}</h3>
            </div>
            <button
              type="button"
              class="publish-close-btn"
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

          <!-- 发布完全成功态 -->
          <div v-if="published && published.pushed" class="publish-body">
            <div class="publish-success-box">
              <div class="success-title">{{ t('github.publishSuccessTitle') }}</div>
              <div class="success-repo">{{ published.fullName }}</div>
              <div class="success-url">{{ published.htmlUrl }}</div>
            </div>
            <footer class="publish-actions">
              <button type="button" class="cancel-btn" @click="handleClose">
                {{ t('github.doneBtn') }}
              </button>
              <button type="button" class="confirm-btn" @click="handleOpenCreatedRepo">
                {{ t('github.openRepoInBrowserBtn') }}
              </button>
            </footer>
          </div>

          <!-- 半成功态：远程仓库已建好并绑定 origin，仅首次推送因网络失败，原地支持一键重试推送 -->
          <div v-else-if="published && !published.pushed" class="publish-body">
            <div class="publish-partial-box">
              <div class="partial-title">{{ t('github.publishPartialTitle') }}</div>
              <div class="success-repo">{{ published.fullName }}</div>
              <button type="button" class="partial-link-btn" @click="handleOpenCreatedRepo">
                {{ published.htmlUrl }}
              </button>
            </div>
            <p class="publish-error" role="alert">
              {{ localError || published.pushError || published.message }}
            </p>
            <footer class="publish-actions">
              <button type="button" class="cancel-btn" :disabled="retryingPush" @click="handleClose">
                {{ t('github.pushLaterBtn') }}
              </button>
              <button
                type="button"
                class="confirm-btn"
                :disabled="retryingPush"
                @click="handleRetryPush"
              >
                {{ retryingPush ? t('github.retryingPushBtn') : t('github.retryPushBtn') }}
              </button>
            </footer>
          </div>

          <!-- 未登录或缺少 repo 权限态 -->
          <div v-else-if="!github.loggedIn || !github.hasRepoScope" class="publish-body">
            <p class="publish-desc">
              {{
                !github.loggedIn
                  ? t('github.publishNeedLoginDesc')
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

            <p v-if="localError" class="publish-error" role="alert">{{ localError }}</p>

            <footer class="publish-actions">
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

          <!-- 已登录：仓库信息表单 -->
          <form v-else class="publish-body" @submit.prevent="handlePublish">
            <div class="account-banner">
              <img
                v-if="github.profile?.avatarUrl"
                :src="github.profile.avatarUrl"
                :alt="github.profile.login"
                class="mini-avatar"
              />
              <span>
                {{
                  github.profile?.login
                    ? t('github.publishTargetAccount', {
                        login: github.profile.login,
                        branch: git.summary?.branch ?? '',
                      })
                    : t('github.publishTargetAccountFallback', {
                        branch: git.summary?.branch ?? '',
                      })
                }}
              </span>
            </div>

            <div class="field-group">
              <label class="field-label" for="gh-publish-name">
                {{ t('github.publishRepoNameLabel') }}
              </label>
              <input
                id="gh-publish-name"
                ref="nameInputRef"
                v-model="repoName"
                type="text"
                class="field-input"
                :disabled="publishing"
                :placeholder="t('github.publishRepoNamePlaceholder')"
              />
            </div>

            <div class="field-group">
              <label class="field-label" for="gh-publish-desc">
                {{ t('github.publishRepoDescLabel') }}
              </label>
              <input
                id="gh-publish-desc"
                v-model="description"
                type="text"
                class="field-input"
                :disabled="publishing"
                :placeholder="t('github.publishRepoDescPlaceholder')"
              />
            </div>

            <div class="field-group">
              <span class="field-label">{{ t('github.publishVisibilityLabel') }}</span>
              <div class="visibility-options">
                <label class="vis-card" :class="{ active: isPrivate }">
                  <input
                    v-model="isPrivate"
                    type="radio"
                    name="gh-publish-vis"
                    :value="true"
                    :disabled="publishing"
                  />
                  <div class="vis-text">
                    <span class="vis-title">{{ t('github.publishPrivateOption') }}</span>
                    <span class="vis-desc">{{ t('github.publishPrivateDesc') }}</span>
                  </div>
                </label>

                <label class="vis-card" :class="{ active: !isPrivate }">
                  <input
                    v-model="isPrivate"
                    type="radio"
                    name="gh-publish-vis"
                    :value="false"
                    :disabled="publishing"
                  />
                  <div class="vis-text">
                    <span class="vis-title">{{ t('github.publishPublicOption') }}</span>
                    <span class="vis-desc">{{ t('github.publishPublicDesc') }}</span>
                  </div>
                </label>
              </div>
            </div>

            <p v-if="localError" class="publish-error" role="alert">{{ localError }}</p>

            <footer class="publish-actions">
              <button type="button" class="cancel-btn" :disabled="publishing" @click="handleClose">
                {{ t('settings.actions.cancel') }}
              </button>
              <button type="submit" class="confirm-btn" :disabled="!canPublish">
                {{ publishing ? t('github.publishingBtn') : t('github.publishConfirmBtn') }}
              </button>
            </footer>
          </form>
        </div>
      </div>
    </Transition>
  </Teleport>
</template>

<style scoped>
.publish-modal-overlay {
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

.publish-modal {
  background: var(--surface-strong, #fff);
  border: 1px solid var(--glass-border, rgba(0, 0, 0, 0.09));
  border-radius: 16px;
  width: min(92vw, 476px);
  box-shadow: 0 18px 48px rgba(0, 0, 0, 0.16), 0 2px 8px rgba(0, 0, 0, 0.06);
  overflow: hidden;
  color: var(--text-main);
}

.publish-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 16px 18px 12px;
}

.publish-header-left {
  display: flex;
  align-items: center;
  gap: 8px;
}

.publish-dot {
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: var(--accent-blue);
}

.publish-header h3 {
  margin: 0;
  font-size: 0.94rem;
  font-weight: 600;
}

.publish-close-btn {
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

.publish-close-btn:hover:not(:disabled) {
  background: color-mix(in srgb, var(--text-main) 6%, transparent);
  color: var(--text-main);
}

.publish-body {
  display: flex;
  flex-direction: column;
  gap: 12px;
  padding: 0 18px 0;
}

.publish-desc {
  margin: 0;
  font-size: 0.82rem;
  line-height: 1.55;
  color: var(--text-soft);
}

.account-banner {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 7px 10px;
  border-radius: 8px;
  background: var(--surface-1);
  border: 1px solid var(--glass-border-subtle);
  font-size: 0.78rem;
  color: var(--text-main);
}

.mini-avatar {
  width: 20px;
  height: 20px;
  border-radius: 50%;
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

.field-input {
  height: 34px;
  border: 1px solid var(--glass-border);
  border-radius: 8px;
  background: var(--surface-1);
  color: var(--text-main);
  padding: 0 10px;
  font-size: 0.82rem;
  font-family: inherit;
}

.field-input:focus {
  outline: none;
  border-color: var(--accent-blue);
}

.visibility-options {
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.vis-card {
  display: flex;
  align-items: flex-start;
  gap: 9px;
  padding: 9px 11px;
  border-radius: 9px;
  border: 1px solid var(--glass-border);
  background: var(--surface-1);
  cursor: pointer;
}

.vis-card.active {
  border-color: color-mix(in srgb, var(--accent-blue) 55%, transparent);
  background: color-mix(in srgb, var(--accent-blue) 7%, transparent);
}

.vis-text {
  display: flex;
  flex-direction: column;
  gap: 2px;
}

.vis-title {
  font-size: 0.8rem;
  font-weight: 600;
}

.vis-desc {
  font-size: 0.74rem;
  color: var(--text-muted);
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
  font-size: 1.12rem;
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

.publish-success-box {
  padding: 14px;
  border-radius: 10px;
  background: rgba(22, 163, 74, 0.08);
  border: 1px solid rgba(22, 163, 74, 0.25);
  display: flex;
  flex-direction: column;
  gap: 5px;
}

.publish-partial-box {
  padding: 14px;
  border-radius: 10px;
  background: rgba(217, 119, 6, 0.08);
  border: 1px solid rgba(217, 119, 6, 0.28);
  display: flex;
  flex-direction: column;
  gap: 5px;
}

.partial-title {
  font-size: 0.84rem;
  font-weight: 600;
  color: #b45309;
}

.partial-link-btn {
  align-self: flex-start;
  border: none;
  background: transparent;
  padding: 0;
  color: var(--accent-blue);
  font-family: var(--font-mono);
  font-size: 0.74rem;
  cursor: pointer;
  text-align: left;
  word-break: break-all;
}

.partial-link-btn:hover {
  text-decoration: underline;
}

.success-title {
  font-size: 0.84rem;
  font-weight: 600;
  color: #15803d;
}

.success-repo {
  font-family: var(--font-mono);
  font-size: 0.86rem;
  font-weight: 600;
}

.success-url {
  font-family: var(--font-mono);
  font-size: 0.74rem;
  color: var(--text-muted);
  word-break: break-all;
}

.publish-error {
  margin: 0;
  padding: 7px 10px;
  border-radius: 8px;
  border: 1px solid rgba(220, 38, 38, 0.25);
  background: rgba(220, 38, 38, 0.08);
  color: #b91c1c;
  font-size: 0.78rem;
  line-height: 1.45;
}

.publish-actions {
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

.publish-fade-enter-active,
.publish-fade-leave-active {
  transition: opacity 0.16s ease;
}

.publish-fade-enter-from,
.publish-fade-leave-to {
  opacity: 0;
}
</style>
