<!--
# AccountTab.vue — 设置中心「账号」分页（GitHub OAuth Device Flow 管理）

提供 GitHub 账号登录、8 位设备验证码复制与跳转、账号资料与已验证邮箱展示、
一键同步至本机 Git 全局身份配置，以及高级折叠区自定义 OAuth Client ID 管理。

## Key Exports
- `AccountTab`: 设置中心账号与集成管理分页组件

## Dependencies
- Internal: `@/stores/github`, `@/stores/git`, `@/composables/useToast`, `@/utils/commandError`
-->
<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import { useGitHubStore } from '../../stores/github';
import { useGitStore } from '../../stores/git';
import { showToast } from '../../composables/useToast';
import { extractCommandErrorMessage } from '../../utils/commandError';

const { t } = useI18n();
const github = useGitHubStore();
const git = useGitStore();

const selectedEmail = ref('');
const showAdvanced = ref(false);
const clientIdDraft = ref('');

const formattedCountdown = computed(() => {
  const secs = github.remainingSecs;
  const m = Math.floor(secs / 60);
  const s = secs % 60;
  return `${String(m).padStart(2, '0')}:${String(s).padStart(2, '0')}`;
});

function syncSelectionsFromState() {
  const p = github.profile;
  if (p) {
    if (!selectedEmail.value || !p.emails.some((e) => e.email === selectedEmail.value)) {
      selectedEmail.value = p.recommendedEmail || p.emails[0]?.email || '';
    }
  } else {
    selectedEmail.value = '';
  }
  clientIdDraft.value = github.authState.customClientId ? github.authState.clientId : '';
}

onMounted(async () => {
  try {
    await github.loadAuthState();
    syncSelectionsFromState();
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
  }
});

watch(
  () => github.authState,
  () => syncSelectionsFromState(),
  { deep: true },
);

async function handleStartLogin() {
  try {
    await github.startDeviceLogin(true);
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
  }
}

async function handleCancelLogin() {
  try {
    await github.cancelDeviceLogin();
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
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
    showToast(extractCommandErrorMessage(err), 'error');
  }
}

async function handleOpenProfilePage() {
  const url = github.profile?.htmlUrl;
  if (!url) return;
  try {
    await github.openExternalUrl(url);
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
  }
}

async function handleRefreshProfile() {
  try {
    await github.refreshProfile();
    showToast(t('github.profileRefreshed'), 'info');
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
  }
}

async function handleLogout() {
  try {
    await github.logout();
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
  }
}

async function handleSyncGlobalGitIdentity() {
  const p = github.profile;
  if (!p) return;
  const email = selectedEmail.value.trim() || p.recommendedEmail;
  if (!email) {
    showToast(t('github.noVerifiedEmail'), 'error');
    return;
  }
  try {
    await github.syncToGlobalGitIdentity(p.name || p.login, email, git.workingDir ?? '');
    if (git.workingDir) {
      await git.refreshIdentity();
    }
    showToast(t('github.syncedGlobalIdentity', { name: p.name || p.login, email }), 'info');
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
  }
}

async function handleSaveClientId() {
  try {
    await github.saveCustomClientId(clientIdDraft.value.trim() || null);
    showToast(t('github.clientIdSaved'), 'info');
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
  }
}

async function handleResetClientId() {
  try {
    clientIdDraft.value = '';
    await github.saveCustomClientId(null);
    showToast(t('github.clientIdReset'), 'info');
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
  }
}

function emailOptionLabel(email: string, primary: boolean, isNoReply: boolean): string {
  const tags: string[] = [];
  if (primary) tags.push(t('github.emailTagPrimary'));
  if (isNoReply) tags.push(t('github.emailTagNoReply'));
  return tags.length > 0 ? `${email} (${tags.join(' / ')})` : email;
}
</script>

<template>
  <div class="account-tab">
    <section class="account-card">
      <div class="card-top">
        <div class="card-title-group">
          <svg class="gh-mark" viewBox="0 0 24 24" width="22" height="22" fill="currentColor" aria-hidden="true">
            <path d="M12 2C6.477 2 2 6.484 2 12.017c0 4.425 2.865 8.18 6.839 9.504.5.092.682-.217.682-.483 0-.237-.008-.868-.013-1.703-2.782.605-3.369-1.343-3.369-1.343-.454-1.158-1.11-1.466-1.11-1.466-.908-.62.069-.608.069-.608 1.003.07 1.53 1.032 1.53 1.032.892 1.53 2.341 1.088 2.91.832.092-.647.35-1.088.636-1.338-2.22-.253-4.555-1.113-4.555-4.951 0-1.093.39-1.988 1.029-2.688-.103-.253-.446-1.272.098-2.65 0 0 .84-.27 2.75 1.026A9.564 9.564 0 0 1 12 6.844a9.59 9.59 0 0 1 2.504.337c1.909-1.296 2.747-1.027 2.747-1.027.546 1.379.202 2.398.1 2.651.64.7 1.028 1.595 1.028 2.688 0 3.848-2.339 4.695-4.566 4.943.359.309.678.92.678 1.855 0 1.338-.012 2.419-.012 2.747 0 .268.18.58.688.482A10.02 10.02 0 0 0 22 12.017C22 6.484 17.522 2 12 2Z" />
          </svg>
          <div>
            <h4>{{ t('github.accountCardTitle') }}</h4>
            <p class="card-subtitle">{{ t('github.accountCardDesc') }}</p>
          </div>
        </div>
        <span class="status-pill" :class="github.loggedIn ? 'connected' : 'idle'">
          {{ github.loggedIn ? t('github.statusConnected') : t('github.statusDisconnected') }}
        </span>
      </div>

      <!-- 状态 1：已登录 -->
      <div v-if="github.loggedIn && github.profile" class="profile-section">
        <div class="profile-row">
          <img
            v-if="github.profile.avatarUrl"
            :src="github.profile.avatarUrl"
            :alt="github.profile.login"
            class="profile-avatar"
          />
          <div class="profile-meta">
            <div class="profile-name-line">
              <span class="profile-name">{{ github.profile.name }}</span>
              <button type="button" class="profile-login-link" @click="handleOpenProfilePage">
                @{{ github.profile.login }}
              </button>
              <span v-if="github.hasRepoScope" class="scope-badge ok">
                {{ t('github.scopeRepoReady') }}
              </span>
              <span v-else class="scope-badge warn">
                {{ t('github.scopeRepoMissing') }}
              </span>
            </div>
            <div class="profile-sub">{{ t('github.tokenStoredSecurelyHint') }}</div>
          </div>
          <div class="profile-actions">
            <button
              type="button"
              class="acct-btn"
              :disabled="!!github.busyAction"
              @click="handleRefreshProfile"
            >
              {{ github.busyAction === 'refreshProfile' ? t('common.processing') : t('github.refreshBtn') }}
            </button>
            <button
              type="button"
              class="acct-btn danger"
              :disabled="!!github.busyAction"
              @click="handleLogout"
            >
              {{ t('github.logoutBtn') }}
            </button>
          </div>
        </div>

        <!-- 一键同步到本机 Git 全局身份 -->
        <div class="sync-identity-box">
          <div class="sync-identity-head">
            <span class="sync-title">{{ t('github.syncGitIdentityTitle') }}</span>
            <span class="sync-desc">{{ t('github.syncGitIdentityDesc') }}</span>
          </div>
          <div class="sync-identity-controls">
            <select v-model="selectedEmail" class="email-select" :disabled="!!github.busyAction">
              <option
                v-for="item in github.profile.emails"
                :key="item.email"
                :value="item.email"
              >
                {{ emailOptionLabel(item.email, item.primary, item.isNoReply) }}
              </option>
            </select>
            <button
              type="button"
              class="acct-btn primary"
              :disabled="!selectedEmail || !!github.busyAction"
              @click="handleSyncGlobalGitIdentity"
            >
              {{
                github.busyAction === 'syncGitIdentity'
                  ? t('common.processing')
                  : t('github.syncGlobalBtn')
              }}
            </button>
          </div>
        </div>
      </div>

      <!-- 状态 1.5：系统凭据已存在但当前数据目录尚未同步到资料（例如跨环境首次打开或离线启动） -->
      <div v-else-if="github.loggedIn" class="profile-section">
        <div class="profile-row">
          <div class="profile-meta">
            <div class="profile-name-line">
              <span class="profile-name">{{ t('github.profileMissingTitle') }}</span>
              <span v-if="github.hasRepoScope" class="scope-badge ok">
                {{ t('github.scopeRepoReady') }}
              </span>
              <span v-else class="scope-badge warn">
                {{ t('github.scopeRepoMissing') }}
              </span>
            </div>
            <div class="profile-sub">{{ t('github.profileMissingDesc') }}</div>
          </div>
          <div class="profile-actions">
            <button
              type="button"
              class="acct-btn primary"
              :disabled="!!github.busyAction"
              @click="handleRefreshProfile"
            >
              {{
                github.busyAction === 'refreshProfile'
                  ? t('common.processing')
                  : t('github.syncProfileNowBtn')
              }}
            </button>
            <button
              type="button"
              class="acct-btn danger"
              :disabled="!!github.busyAction"
              @click="handleLogout"
            >
              {{ t('github.logoutBtn') }}
            </button>
          </div>
        </div>
      </div>

      <!-- 状态 2：Device Flow 设备码等待浏览器确认 -->
      <div v-else-if="github.pendingFlow" class="device-flow-box">
        <p class="flow-guide">{{ t('github.deviceFlowGuide') }}</p>
        <div class="code-row">
          <span class="user-code">{{ github.pendingFlow.userCode }}</span>
          <button type="button" class="acct-btn" @click="handleCopyCode">
            {{ t('github.copyCodeBtn') }}
          </button>
          <button type="button" class="acct-btn primary" @click="handleOpenVerifyPage">
            {{ t('github.openVerifyPageBtn') }}
          </button>
        </div>
        <div class="flow-footer">
          <span class="flow-waiting">
            {{ t('github.waitingAuthorize', { time: formattedCountdown }) }}
          </span>
          <button
            type="button"
            class="acct-btn"
            :disabled="github.busyAction === 'cancelLogin'"
            @click="handleCancelLogin"
          >
            {{ t('settings.actions.cancel') }}
          </button>
        </div>
      </div>

      <!-- 状态 3：未登录 -->
      <div v-else class="login-prompt-box">
        <ul class="benefit-list">
          <li>{{ t('github.benefitSyncIdentity') }}</li>
          <li>{{ t('github.benefitPublishRepo') }}</li>
          <li>{{ t('github.benefitHttpsAuth') }}</li>
        </ul>
        <p v-if="github.lastAuthNotice" class="auth-notice" role="alert">
          {{ github.lastAuthNotice }}
        </p>
        <div class="login-action-row">
          <button
            type="button"
            class="acct-btn primary"
            :disabled="!!github.busyAction"
            @click="handleStartLogin"
          >
            {{
              github.busyAction === 'startLogin'
                ? t('github.startingLogin')
                : t('github.loginBtn')
            }}
          </button>
          <span class="login-security-note">{{ t('github.offlineOptionalNote') }}</span>
        </div>
      </div>
    </section>

    <!-- 高级折叠区：公开 OAuth Client ID 管理 -->
    <section class="account-card compact">
      <button type="button" class="advanced-toggle-btn" @click="showAdvanced = !showAdvanced">
        <span>{{ t('github.advancedClientIdTitle') }}</span>
        <span class="advanced-meta">
          {{
            github.authState.customClientId
              ? t('github.clientIdModeCustom')
              : t('github.clientIdModeBuiltin')
          }}
        </span>
      </button>

      <div v-if="showAdvanced" class="advanced-body">
        <p class="advanced-desc">{{ t('github.advancedClientIdDesc') }}</p>
        <div class="client-id-current">
          <span>{{ t('github.activeClientIdLabel') }}</span>
          <code>{{ github.authState.clientId || '—' }}</code>
        </div>
        <div class="client-id-row">
          <input
            v-model="clientIdDraft"
            type="text"
            class="client-id-input"
            :placeholder="t('github.customClientIdPlaceholder')"
            :disabled="!!github.busyAction"
          />
          <button
            type="button"
            class="acct-btn"
            :disabled="!!github.busyAction"
            @click="handleSaveClientId"
          >
            {{ t('git.save') }}
          </button>
          <button
            v-if="github.authState.customClientId"
            type="button"
            class="acct-btn"
            :disabled="!!github.busyAction"
            @click="handleResetClientId"
          >
            {{ t('github.resetDefaultBtn') }}
          </button>
        </div>
      </div>
    </section>
  </div>
</template>

<style scoped>
.account-tab {
  display: flex;
  flex-direction: column;
  gap: 14px;
}

.account-card {
  background: var(--bg-panel);
  border: 1px solid var(--glass-border-subtle);
  border-radius: 12px;
  padding: 16px 18px;
  display: flex;
  flex-direction: column;
  gap: 14px;
}

.account-card.compact {
  padding: 12px 16px;
  gap: 10px;
}

.card-top {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 12px;
}

.card-title-group {
  display: flex;
  align-items: flex-start;
  gap: 10px;
}

.gh-mark {
  flex-shrink: 0;
  color: var(--text-main);
  margin-top: 2px;
}

.card-title-group h4 {
  margin: 0;
  font-size: 0.92rem;
  font-weight: 600;
  color: var(--text-main);
}

.card-subtitle {
  margin: 3px 0 0;
  font-size: 0.78rem;
  color: var(--text-muted);
  line-height: 1.5;
}

.status-pill {
  font-size: 0.72rem;
  font-weight: 600;
  padding: 2px 9px;
  border-radius: 999px;
  flex-shrink: 0;
}

.status-pill.connected {
  background: rgba(22, 163, 74, 0.14);
  color: #15803d;
}

.status-pill.idle {
  background: var(--surface-1);
  color: var(--text-muted);
  border: 1px solid var(--glass-border-subtle);
}

.profile-section {
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.profile-row {
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 10px 12px;
  border-radius: 10px;
  background: var(--surface-1);
  border: 1px solid var(--glass-border-subtle);
}

.profile-avatar {
  width: 40px;
  height: 40px;
  border-radius: 50%;
  flex-shrink: 0;
  border: 1px solid var(--glass-border);
}

.profile-meta {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 3px;
}

.profile-name-line {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 7px;
}

.profile-name {
  font-size: 0.88rem;
  font-weight: 600;
  color: var(--text-main);
}

.profile-login-link {
  border: none;
  background: transparent;
  padding: 0;
  color: var(--accent-blue);
  font-family: var(--font-mono);
  font-size: 0.78rem;
  cursor: pointer;
}

.profile-login-link:hover {
  text-decoration: underline;
}

.scope-badge {
  font-size: 0.68rem;
  font-weight: 600;
  padding: 1px 6px;
  border-radius: 999px;
}

.scope-badge.ok {
  background: rgba(22, 163, 74, 0.12);
  color: #15803d;
}

.scope-badge.warn {
  background: rgba(217, 119, 6, 0.14);
  color: #b45309;
}

.profile-sub {
  font-size: 0.74rem;
  color: var(--text-muted);
}

.profile-actions {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-shrink: 0;
}

.sync-identity-box {
  padding: 12px;
  border-radius: 10px;
  background: var(--surface-1);
  border: 1px solid var(--glass-border-subtle);
  display: flex;
  flex-direction: column;
  gap: 9px;
}

.sync-identity-head {
  display: flex;
  flex-direction: column;
  gap: 2px;
}

.sync-title {
  font-size: 0.8rem;
  font-weight: 600;
  color: var(--text-main);
}

.sync-desc {
  font-size: 0.74rem;
  color: var(--text-muted);
}

.sync-identity-controls {
  display: flex;
  align-items: center;
  gap: 8px;
}

.email-select,
.client-id-input {
  flex: 1;
  min-width: 0;
  height: 32px;
  border: 1px solid var(--glass-border);
  border-radius: 8px;
  background: var(--bg-panel);
  color: var(--text-main);
  padding: 0 10px;
  font-size: 0.8rem;
  font-family: var(--font-mono);
}

.email-select:focus,
.client-id-input:focus {
  outline: none;
  border-color: var(--accent-blue);
}

.device-flow-box {
  padding: 14px;
  border-radius: 10px;
  background: color-mix(in srgb, var(--accent-blue) 6%, var(--surface-1));
  border: 1px solid color-mix(in srgb, var(--accent-blue) 28%, transparent);
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.flow-guide {
  margin: 0;
  font-size: 0.8rem;
  color: var(--text-main);
  line-height: 1.5;
}

.code-row {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px;
}

.user-code {
  font-family: var(--font-mono);
  font-size: 1.25rem;
  font-weight: 700;
  letter-spacing: 0.12em;
  padding: 6px 14px;
  border-radius: 8px;
  background: var(--bg-panel);
  border: 1px solid var(--glass-border);
  color: var(--text-main);
  user-select: all;
}

.flow-footer {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
}

.flow-waiting {
  font-size: 0.76rem;
  color: var(--text-muted);
  font-family: var(--font-mono);
}

.login-prompt-box {
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.benefit-list {
  margin: 0;
  padding-left: 18px;
  display: flex;
  flex-direction: column;
  gap: 5px;
  font-size: 0.79rem;
  color: var(--text-soft);
  line-height: 1.5;
}

.auth-notice {
  margin: 0;
  padding: 8px 10px;
  border-radius: 8px;
  background: rgba(220, 38, 38, 0.08);
  border: 1px solid rgba(220, 38, 38, 0.24);
  color: #b91c1c;
  font-size: 0.78rem;
}

.login-action-row {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 12px;
}

.login-security-note {
  font-size: 0.74rem;
  color: var(--text-muted);
}

.acct-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  height: 32px;
  padding: 0 13px;
  border-radius: 8px;
  border: 1px solid var(--glass-border);
  background: var(--bg-panel);
  color: var(--text-main);
  font-size: 0.8rem;
  font-weight: 500;
  cursor: pointer;
  white-space: nowrap;
}

.acct-btn:hover:not(:disabled) {
  background: var(--bg-hover);
}

.acct-btn.primary {
  background: var(--btn-primary-bg);
  color: var(--btn-primary-fg);
  border-color: transparent;
}

.acct-btn.primary:hover:not(:disabled) {
  background: var(--btn-primary-bg-hover);
}

.acct-btn.danger:hover:not(:disabled) {
  color: #dc2626;
  border-color: rgba(220, 38, 38, 0.4);
}

.acct-btn:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}

.advanced-toggle-btn {
  width: 100%;
  border: none;
  background: transparent;
  padding: 2px 0;
  display: flex;
  align-items: center;
  justify-content: space-between;
  color: var(--text-main);
  font-size: 0.8rem;
  font-weight: 600;
  cursor: pointer;
}

.advanced-meta {
  font-size: 0.72rem;
  font-weight: 500;
  color: var(--text-muted);
}

.advanced-body {
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding-top: 6px;
  border-top: 1px solid var(--glass-border-subtle);
}

.advanced-desc {
  margin: 0;
  font-size: 0.75rem;
  color: var(--text-muted);
  line-height: 1.5;
}

.client-id-current {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: 0.76rem;
  color: var(--text-muted);
}

.client-id-current code {
  font-family: var(--font-mono);
  padding: 2px 6px;
  border-radius: 5px;
  background: var(--surface-1);
  color: var(--text-main);
}

.client-id-row {
  display: flex;
  align-items: center;
  gap: 8px;
}
</style>
