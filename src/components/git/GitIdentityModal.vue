<!--
# GitIdentityModal.vue — Git 提交者身份配置弹窗

提供可视化表单配置 Git 的 `user.name` 与 `user.email`，支持选择写入「全局默认（--global）」
或「仅当前仓库（--local）」，并在由提交或附注标签拦截唤起时支持保存后自动续接原操作。

## Key Exports
- `GitIdentityModal`: Git 提交者身份配置模态窗组件

## Dependencies
- Internal: `@/stores/git`, `@/stores/github`, `@/composables/useToast`, `@/utils/commandError`
-->
<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import { useGitStore } from '../../stores/git';
import { useGitHubStore } from '../../stores/github';
import { showToast } from '../../composables/useToast';
import { extractCommandErrorMessage } from '../../utils/commandError';
import type { GitIdentityScope } from '../../types';

const { t } = useI18n();
const git = useGitStore();
const github = useGitHubStore();

const nameInputRef = ref<HTMLInputElement | null>(null);
const name = ref('');
const email = ref('');
const scope = ref<GitIdentityScope>('global');
const localError = ref('');
const selectedGitHubEmail = ref('');
const pendingAutoFillAfterLogin = ref(false);

const saving = computed(() => git.busyAction === 'setIdentity');
const isContinuation = computed(() => git.identityModalReason !== 'manage');
const canSubmit = computed(
  () => name.value.trim().length > 0 && email.value.trim().length > 0 && !saving.value,
);

const formattedCountdown = computed(() => {
  const secs = github.remainingSecs;
  const m = Math.floor(secs / 60);
  const s = secs % 60;
  return `${String(m).padStart(2, '0')}:${String(s).padStart(2, '0')}`;
});

function syncGitHubEmailChoice() {
  const p = github.profile;
  if (!p) {
    selectedGitHubEmail.value = '';
    return;
  }
  if (!selectedGitHubEmail.value || !p.emails.some((e) => e.email === selectedGitHubEmail.value)) {
    selectedGitHubEmail.value = p.recommendedEmail || p.emails[0]?.email || '';
  }
}

function applyGitHubIdentityToForm() {
  const p = github.profile;
  if (!p) return;
  syncGitHubEmailChoice();
  name.value = p.name || p.login;
  email.value = selectedGitHubEmail.value || p.recommendedEmail || '';
  localError.value = '';
}

async function handleInlineGitHubLogin() {
  localError.value = '';
  pendingAutoFillAfterLogin.value = true;
  try {
    await github.startDeviceLogin(true);
  } catch (err) {
    pendingAutoFillAfterLogin.value = false;
    localError.value = extractCommandErrorMessage(err);
  }
}

async function handleRefreshGitHubProfile() {
  localError.value = '';
  try {
    await github.refreshProfile();
    syncGitHubEmailChoice();
  } catch (err) {
    localError.value = extractCommandErrorMessage(err);
  }
}

async function handleCopyDeviceCode() {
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

function emailOptionLabel(addr: string, primary: boolean, isNoReply: boolean): string {
  const tags: string[] = [];
  if (primary) tags.push(t('github.emailTagPrimary'));
  if (isNoReply) tags.push(t('github.emailTagNoReply'));
  return tags.length > 0 ? `${addr} (${tags.join(' / ')})` : addr;
}

/** 根据唤起原因渲染对应的引导文案 */
const reasonMessage = computed(() => {
  if (git.identityModalReason === 'commit') return t('git.identityModalReasonCommit');
  if (git.identityModalReason === 'tag') return t('git.identityModalReasonTag');
  if (git.identityModalReason === 'merge') return t('git.identityModalReasonMerge');
  return t('git.identityModalReasonManage');
});

/** 展示当前已生效身份的配置来源（全局 / 当前仓库 / 系统 / 混合） */
const currentSourceText = computed(() => {
  const id = git.identity;
  if (!id?.configured) return '';
  const ns = id.nameScope;
  const es = id.emailScope;
  if (ns && ns === es) {
    if (ns === 'local') return t('git.identityScopeLocalShort');
    if (ns === 'global') return t('git.identityScopeGlobalShort');
    if (ns === 'system') return t('git.identityScopeSystemShort');
  }
  return t('git.identityScopeMixedShort');
});

/** 从当前 store 身份快照初始化表单字段（未配置或全局配置时默认推荐写入全局） */
function hydrateForm() {
  const id = git.identity;
  name.value = id?.name ?? '';
  email.value = id?.email ?? '';
  if (id?.configured && id.nameScope === 'local' && id.emailScope === 'local') {
    scope.value = 'local';
  } else {
    scope.value = 'global';
  }
  localError.value = '';
}

function handleClose() {
  if (saving.value) return;
  git.closeIdentityModal();
}

function onKeydown(e: KeyboardEvent) {
  if (!git.identityModalOpen || saving.value || e.repeat) return;
  if (e.key === 'Escape') {
    e.preventDefault();
    handleClose();
  }
}

watch(
  () => git.identityModalOpen,
  async (open) => {
    if (open) {
      hydrateForm();
      pendingAutoFillAfterLogin.value = false;
      window.addEventListener('keydown', onKeydown);
      try {
        await github.loadAuthState();
        syncGitHubEmailChoice();
      } catch {
        // 离线或无凭据时静默忽略，不影响手动配置
      }
      nextTick(() => nameInputRef.value?.focus());
    } else {
      pendingAutoFillAfterLogin.value = false;
      window.removeEventListener('keydown', onKeydown);
    }
  },
  { immediate: true },
);

// 若用户在弹窗内完成了 GitHub 登录授权，自动把拉回来的姓名与推荐邮箱填入下方表单
watch(
  () => github.profile,
  (next) => {
    syncGitHubEmailChoice();
    if (git.identityModalOpen && next && pendingAutoFillAfterLogin.value) {
      pendingAutoFillAfterLogin.value = false;
      applyGitHubIdentityToForm();
    }
  },
);

// 弹窗打开期间若异步刷新回来了最新身份且用户尚未输入，自动补填
watch(
  () => git.identity,
  (next) => {
    if (!git.identityModalOpen || !next) return;
    if (!name.value && next.name) name.value = next.name;
    if (!email.value && next.email) email.value = next.email;
    if (next.configured && next.nameScope === 'local' && next.emailScope === 'local') {
      scope.value = 'local';
    }
  },
);

onBeforeUnmount(() => {
  window.removeEventListener('keydown', onKeydown);
});

async function handleSubmit() {
  const cleanName = name.value.trim();
  const cleanEmail = email.value.trim();
  if (!cleanName || !cleanEmail) {
    localError.value = t('git.identityInvalidHint');
    return;
  }
  localError.value = '';
  const willContinue = isContinuation.value;
  const chosenScope = scope.value;
  try {
    await git.saveIdentity(cleanName, cleanEmail, chosenScope);
    // 仅在普通管理模式下弹“已保存”提示；若由提交/打标签唤起，由续接操作本身反馈结果避免重复弹窗
    if (!willContinue) {
      const scopeLabel =
        chosenScope === 'global'
          ? t('git.identityScopeGlobalShort')
          : t('git.identityScopeLocalShort');
      showToast(t('git.identitySavedToast', { scope: scopeLabel }), 'info');
    }
  } catch (err) {
    localError.value = extractCommandErrorMessage(err);
  }
}
</script>

<template>
  <Teleport to="body">
    <Transition name="identity-fade">
      <div v-if="git.identityModalOpen" class="identity-modal-overlay" @click="handleClose">
        <div
          class="identity-modal"
          role="dialog"
          aria-modal="true"
          :aria-label="t('git.identityModalTitle')"
          @click.stop
        >
          <header class="identity-header">
            <div class="identity-header-left">
              <span class="identity-dot" :class="{ warn: isContinuation }" aria-hidden="true"></span>
              <h3>{{ t('git.identityModalTitle') }}</h3>
            </div>
            <button
              type="button"
              class="identity-close-btn"
              :disabled="saving"
              :aria-label="t('settings.actions.cancel')"
              @click="handleClose"
            >
              <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true">
                <line x1="18" y1="6" x2="6" y2="18"></line>
                <line x1="6" y1="6" x2="18" y2="18"></line>
              </svg>
            </button>
          </header>

          <form class="identity-body" @submit.prevent="handleSubmit">
            <p class="identity-desc">{{ reasonMessage }}</p>

            <!-- GitHub 账号快捷填充区（可选增强，离线或纯本地可忽略直接手填） -->
            <div class="gh-quick-box">
              <template v-if="github.loggedIn && github.profile">
                <div class="gh-quick-row">
                  <div class="gh-quick-user">
                    <img
                      v-if="github.profile.avatarUrl"
                      :src="github.profile.avatarUrl"
                      :alt="github.profile.login"
                      class="gh-mini-avatar"
                    />
                    <span class="gh-quick-label">
                      {{ t('github.quickFillConnected', { login: github.profile.login }) }}
                    </span>
                  </div>
                  <button
                    type="button"
                    class="gh-mini-btn primary"
                    :disabled="saving"
                    @click="applyGitHubIdentityToForm"
                  >
                    {{ t('github.quickFillApplyBtn') }}
                  </button>
                </div>
                <select
                  v-if="github.profile.emails.length > 0"
                  v-model="selectedGitHubEmail"
                  class="gh-email-select"
                  :disabled="saving"
                >
                  <option
                    v-for="item in github.profile.emails"
                    :key="item.email"
                    :value="item.email"
                  >
                    {{ emailOptionLabel(item.email, item.primary, item.isNoReply) }}
                  </option>
                </select>
              </template>

              <div v-else-if="github.loggedIn" class="gh-quick-row">
                <span class="gh-quick-hint">{{ t('github.quickFillProfileMissingHint') }}</span>
                <button
                  type="button"
                  class="gh-mini-btn primary"
                  :disabled="saving || !!github.busyAction"
                  @click="handleRefreshGitHubProfile"
                >
                  {{
                    github.busyAction === 'refreshProfile'
                      ? t('common.processing')
                      : t('github.syncProfileNowBtn')
                  }}
                </button>
              </div>

              <template v-else-if="github.pendingFlow">
                <div class="gh-flow-line">
                  <span class="gh-user-code">{{ github.pendingFlow.userCode }}</span>
                  <button type="button" class="gh-mini-btn" @click="handleCopyDeviceCode">
                    {{ t('github.copyCodeBtn') }}
                  </button>
                  <button type="button" class="gh-mini-btn primary" @click="handleOpenVerifyPage">
                    {{ t('github.openVerifyPageBtn') }}
                  </button>
                </div>
                <div class="gh-flow-sub">
                  <span>{{ t('github.waitingAuthorize', { time: formattedCountdown }) }}</span>
                  <button
                    type="button"
                    class="gh-link-btn"
                    @click="github.cancelDeviceLogin()"
                  >
                    {{ t('settings.actions.cancel') }}
                  </button>
                </div>
              </template>

              <div v-else class="gh-quick-row">
                <span class="gh-quick-hint">{{ t('github.quickFillUnconnectedHint') }}</span>
                <button
                  type="button"
                  class="gh-mini-btn"
                  :disabled="saving || !!github.busyAction"
                  @click="handleInlineGitHubLogin"
                >
                  {{
                    github.busyAction === 'startLogin'
                      ? t('github.startingLogin')
                      : t('github.quickFillLoginBtn')
                  }}
                </button>
              </div>
            </div>

            <div v-if="currentSourceText" class="identity-source-banner">
              {{ t('git.identityCurrentSource', { scope: currentSourceText }) }}
            </div>

            <div class="field-group">
              <label class="field-label" for="git-identity-name">
                {{ t('git.identityNameLabel') }}
              </label>
              <input
                id="git-identity-name"
                ref="nameInputRef"
                v-model="name"
                type="text"
                class="field-input"
                :disabled="saving"
                :placeholder="t('git.identityNamePlaceholder')"
                autocomplete="name"
              />
            </div>

            <div class="field-group">
              <label class="field-label" for="git-identity-email">
                {{ t('git.identityEmailLabel') }}
              </label>
              <input
                id="git-identity-email"
                v-model="email"
                type="text"
                class="field-input"
                :disabled="saving"
                :placeholder="t('git.identityEmailPlaceholder')"
                autocomplete="email"
              />
            </div>

            <div class="field-group">
              <span class="field-label">{{ t('git.identityScopeLabel') }}</span>
              <div class="scope-options">
                <label class="scope-card" :class="{ active: scope === 'global' }">
                  <input
                    v-model="scope"
                    type="radio"
                    name="git-identity-scope"
                    value="global"
                    :disabled="saving"
                  />
                  <div class="scope-card-text">
                    <span class="scope-card-title">{{ t('git.identityScopeGlobalOption') }}</span>
                    <span class="scope-card-desc">{{ t('git.identityScopeGlobalDesc') }}</span>
                  </div>
                </label>

                <label class="scope-card" :class="{ active: scope === 'local' }">
                  <input
                    v-model="scope"
                    type="radio"
                    name="git-identity-scope"
                    value="local"
                    :disabled="saving"
                  />
                  <div class="scope-card-text">
                    <span class="scope-card-title">{{ t('git.identityScopeLocalOption') }}</span>
                    <span class="scope-card-desc">{{ t('git.identityScopeLocalDesc') }}</span>
                  </div>
                </label>
              </div>
            </div>

            <p v-if="localError" class="identity-error" role="alert">{{ localError }}</p>

            <footer class="identity-actions">
              <button type="button" class="cancel-btn" :disabled="saving" @click="handleClose">
                {{ t('settings.actions.cancel') }}
              </button>
              <button type="submit" class="confirm-btn" :disabled="!canSubmit">
                {{
                  saving
                    ? t('common.processing')
                    : isContinuation
                      ? t('git.identitySaveAndContinueBtn')
                      : t('git.identitySaveBtn')
                }}
              </button>
            </footer>
          </form>
        </div>
      </div>
    </Transition>
  </Teleport>
</template>

<style scoped>
.identity-modal-overlay {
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

.identity-modal {
  background: var(--surface-strong, #fff);
  border: 1px solid var(--glass-border, rgba(0, 0, 0, 0.09));
  border-radius: 16px;
  width: min(92vw, 464px);
  box-shadow: 0 18px 48px rgba(0, 0, 0, 0.16), 0 2px 8px rgba(0, 0, 0, 0.06);
  overflow: hidden;
  color: var(--text-main);
}

.identity-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 16px 18px 12px;
}

.identity-header-left {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}

.identity-dot {
  flex-shrink: 0;
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: var(--accent-blue);
}

.identity-dot.warn {
  background: #d97706;
}

.identity-header h3 {
  margin: 0;
  font-size: 0.94rem;
  font-weight: 600;
  letter-spacing: -0.01em;
  color: var(--text-main);
  line-height: 1.35;
}

.identity-close-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 26px;
  height: 26px;
  padding: 0;
  border: none;
  border-radius: 7px;
  background: transparent;
  color: var(--text-muted);
  cursor: pointer;
  flex-shrink: 0;
}

.identity-close-btn:hover:not(:disabled) {
  background: color-mix(in srgb, var(--text-main) 6%, transparent);
  color: var(--text-main);
}

.identity-close-btn:disabled {
  opacity: 0.4;
  cursor: not-allowed;
}

.identity-body {
  display: flex;
  flex-direction: column;
  gap: 12px;
  padding: 0 18px 0;
}

.identity-desc {
  margin: 0;
  color: var(--text-soft);
  line-height: 1.55;
  font-size: 0.82rem;
}

.gh-quick-box {
  padding: 9px 11px;
  border-radius: 9px;
  background: var(--surface-1);
  border: 1px solid var(--glass-border-subtle);
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.gh-quick-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}

.gh-quick-user {
  display: flex;
  align-items: center;
  gap: 7px;
  min-width: 0;
}

.gh-mini-avatar {
  width: 20px;
  height: 20px;
  border-radius: 50%;
  flex-shrink: 0;
}

.gh-quick-label {
  font-size: 0.76rem;
  font-weight: 600;
  color: var(--text-main);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.gh-quick-hint {
  font-size: 0.75rem;
  color: var(--text-muted);
  line-height: 1.4;
}

.gh-email-select {
  width: 100%;
  height: 28px;
  border: 1px solid var(--glass-border);
  border-radius: 6px;
  background: var(--bg-panel);
  color: var(--text-main);
  padding: 0 8px;
  font-size: 0.75rem;
  font-family: var(--font-mono);
}

.gh-flow-line {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 6px;
}

.gh-user-code {
  font-family: var(--font-mono);
  font-size: 0.96rem;
  font-weight: 700;
  letter-spacing: 0.08em;
  padding: 2px 8px;
  border-radius: 6px;
  background: var(--bg-panel);
  border: 1px solid var(--glass-border);
  user-select: all;
}

.gh-flow-sub {
  display: flex;
  align-items: center;
  justify-content: space-between;
  font-size: 0.72rem;
  color: var(--text-muted);
}

.gh-mini-btn {
  height: 26px;
  padding: 0 9px;
  border-radius: 6px;
  border: 1px solid var(--glass-border);
  background: var(--bg-panel);
  color: var(--text-main);
  font-size: 0.74rem;
  font-weight: 500;
  cursor: pointer;
  white-space: nowrap;
  flex-shrink: 0;
}

.gh-mini-btn.primary {
  background: var(--btn-primary-bg);
  color: var(--btn-primary-fg);
  border-color: transparent;
}

.gh-mini-btn:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}

.gh-link-btn {
  border: none;
  background: transparent;
  color: var(--accent-blue);
  font-size: 0.72rem;
  cursor: pointer;
  padding: 0;
}

.identity-source-banner {
  padding: 6px 10px;
  border-radius: 8px;
  background: color-mix(in srgb, var(--accent-blue) 8%, transparent);
  border: 1px solid color-mix(in srgb, var(--accent-blue) 22%, transparent);
  color: var(--accent-blue);
  font-size: 0.76rem;
  font-weight: 500;
}

.field-group {
  display: flex;
  flex-direction: column;
  gap: 5px;
}

.field-label {
  font-size: 0.78rem;
  font-weight: 600;
  color: var(--text-main);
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

.field-input:disabled {
  opacity: 0.6;
}

.scope-options {
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.scope-card {
  display: flex;
  align-items: flex-start;
  gap: 9px;
  padding: 9px 11px;
  border-radius: 9px;
  border: 1px solid var(--glass-border);
  background: var(--surface-1);
  cursor: pointer;
  transition: border-color 0.14s ease, background 0.14s ease;
}

.scope-card input[type='radio'] {
  margin-top: 2px;
  flex-shrink: 0;
}

.scope-card.active {
  border-color: color-mix(in srgb, var(--accent-blue) 55%, transparent);
  background: color-mix(in srgb, var(--accent-blue) 7%, transparent);
}

.scope-card-text {
  display: flex;
  flex-direction: column;
  gap: 2px;
  min-width: 0;
}

.scope-card-title {
  font-size: 0.8rem;
  font-weight: 600;
  color: var(--text-main);
}

.scope-card-desc {
  font-size: 0.74rem;
  color: var(--text-muted);
  line-height: 1.4;
}

.identity-error {
  margin: 0;
  padding: 7px 10px;
  border-radius: 8px;
  border: 1px solid rgba(220, 38, 38, 0.25);
  background: rgba(220, 38, 38, 0.08);
  color: #b91c1c;
  font-size: 0.78rem;
  line-height: 1.45;
}

.identity-actions {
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
  white-space: nowrap;
}

.cancel-btn {
  background: transparent;
  color: var(--text-main);
  border: 1px solid color-mix(in srgb, var(--text-main) 14%, transparent);
}

.cancel-btn:hover:not(:disabled) {
  background: color-mix(in srgb, var(--text-main) 5%, transparent);
}

.confirm-btn {
  background: var(--btn-primary-bg);
  color: var(--btn-primary-fg);
  border: 1px solid transparent;
}

.confirm-btn:hover:not(:disabled) {
  background: var(--btn-primary-bg-hover);
}

.cancel-btn:disabled,
.confirm-btn:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}

.identity-fade-enter-active,
.identity-fade-leave-active {
  transition: opacity 0.16s ease;
}

.identity-fade-enter-active .identity-modal,
.identity-fade-leave-active .identity-modal {
  transition: transform 0.16s ease, opacity 0.16s ease;
}

.identity-fade-enter-from,
.identity-fade-leave-to {
  opacity: 0;
}

.identity-fade-enter-from .identity-modal,
.identity-fade-leave-to .identity-modal {
  transform: translateY(6px) scale(0.985);
  opacity: 0;
}
</style>
