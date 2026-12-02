<!--
# GitHubCloneModal.vue — 从 GitHub 拉取仓库列表并启动后台克隆弹窗

支持两种克隆方式：
1. 「我的 GitHub 仓库」：已登录时拉取个人/协作者有权限访问的仓库列表（含私有仓库）并支持即时搜索，
   未登录时支持弹窗内原地完成 GitHub Device Flow 登录；
2. 「粘贴仓库地址」：支持免登录粘贴任意公开 HTTPS/SSH Git 地址克隆到本地。
支持可选浅克隆（`--depth=1`），校验通过后立即派发后台异步任务并关闭弹窗，
在标题栏右上角实时展示进度与取消入口，克隆完成后静默注册加入侧边栏项目列表。

## Key Exports
- `GitHubCloneModal`: 克隆 GitHub 仓库模态窗组件

## Dependencies
- Internal: `@/stores/github`, `@/composables/useToast`, `@/utils/commandError`, `@/types`
- External: `@tauri-apps/plugin-dialog`
-->
<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import { open as openDialog } from '@tauri-apps/plugin-dialog';
import { useGitHubStore } from '../../stores/github';
import { showToast } from '../../composables/useToast';
import { extractCommandErrorMessage } from '../../utils/commandError';
import type { GitHubRepoItem } from '../../types';

const LAST_CLONE_DIR_KEY = 'jarvis_last_clone_parent_dir';

const props = defineProps<{
  open: boolean;
}>();

const emit = defineEmits<{
  (e: 'close'): void;
}>();

const { t } = useI18n();
const github = useGitHubStore();

type CloneMode = 'repos' | 'url';

const mode = ref<CloneMode>('repos');
const searchKeyword = ref('');
const selectedRepo = ref<GitHubRepoItem | null>(null);
const customUrl = ref('');
const parentDir = ref('');
const folderName = ref('');
const folderNameTouched = ref(false);
const shallowClone = ref(false);
const localError = ref('');

const starting = computed(() => github.startingClone);
const busy = computed(() => starting.value);

const formattedCountdown = computed(() => {
  const secs = github.remainingSecs;
  const m = Math.floor(secs / 60);
  const s = secs % 60;
  return `${String(m).padStart(2, '0')}:${String(s).padStart(2, '0')}`;
});

/** 本地即时过滤已拉取的 GitHub 仓库列表，避免每次敲击都等待网络往返 */
const filteredRepos = computed(() => {
  const kw = searchKeyword.value.trim().toLowerCase();
  if (!kw) return github.repos;
  return github.repos.filter(
    (r) =>
      r.fullName.toLowerCase().includes(kw) ||
      r.description.toLowerCase().includes(kw) ||
      (r.language?.toLowerCase().includes(kw) ?? false),
  );
});

const activeCloneUrl = computed(() => {
  if (mode.value === 'repos') {
    return selectedRepo.value?.cloneUrl ?? '';
  }
  return customUrl.value.trim();
});

const targetPathPreview = computed(() => {
  const base = parentDir.value.trim().replace(/[\\/]+$/, '');
  const folder = folderName.value.trim() || deriveFolderFromUrl(activeCloneUrl.value);
  if (!base) return '';
  if (!folder) return base;
  const sep = base.includes('\\') && !base.includes('/') ? '\\' : '/';
  return `${base}${sep}${folder}`;
});

const canSubmit = computed(
  () =>
    !busy.value &&
    activeCloneUrl.value.length > 0 &&
    parentDir.value.trim().length > 0 &&
    (folderName.value.trim().length > 0 || deriveFolderFromUrl(activeCloneUrl.value).length > 0),
);

function deriveFolderFromUrl(url: string): string {
  const trimmed = url.trim().replace(/\/+$/, '');
  if (!trimmed) return '';
  const tail = trimmed.split(/[/:]/).pop() ?? '';
  const stripped = tail.endsWith('.git') ? tail.slice(0, -4) : tail;
  return stripped.trim();
}

function formatUpdatedDate(iso: string): string {
  if (!iso) return '';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return '';
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
}

function selectRepo(repo: GitHubRepoItem) {
  selectedRepo.value = repo;
  folderName.value = repo.name;
  folderNameTouched.value = false;
  localError.value = '';
}

function handleCustomUrlInput() {
  localError.value = '';
  if (!folderNameTouched.value) {
    folderName.value = deriveFolderFromUrl(customUrl.value);
  }
}

function handleFolderInput() {
  folderNameTouched.value = true;
}

async function fetchRepoList() {
  if (!github.loggedIn) return;
  localError.value = '';
  try {
    await github.loadRepos(null, 1, 80);
  } catch (err) {
    localError.value = extractCommandErrorMessage(err);
  }
}

function resetState() {
  searchKeyword.value = '';
  selectedRepo.value = null;
  customUrl.value = '';
  folderName.value = '';
  folderNameTouched.value = false;
  shallowClone.value = false;
  localError.value = '';
  try {
    parentDir.value = localStorage.getItem(LAST_CLONE_DIR_KEY) ?? '';
  } catch {
    parentDir.value = '';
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
      resetState();
      window.addEventListener('keydown', onKeydown);
      try {
        await github.loadAuthState();
      } catch {
        // 拉取认证状态失败时允许用户继续使用 URL 模式
      }
      if (github.loggedIn) {
        mode.value = 'repos';
        if (!github.reposLoaded || github.repos.length === 0) {
          void fetchRepoList();
        }
      } else {
        mode.value = 'repos';
      }
    } else {
      window.removeEventListener('keydown', onKeydown);
    }
  },
  { immediate: true },
);

// 弹窗打开期间完成原地登录授权后，自动拉取仓库列表
watch(
  () => github.loggedIn,
  (loggedIn) => {
    if (props.open && loggedIn) {
      void fetchRepoList();
    }
  },
);

onBeforeUnmount(() => {
  window.removeEventListener('keydown', onKeydown);
});

async function handlePickParentDir() {
  try {
    const selected = await openDialog({
      directory: true,
      multiple: false,
      title: t('github.clonePickParentDirTitle'),
    });
    const picked = typeof selected === 'string' ? selected.trim() : '';
    if (picked) {
      parentDir.value = picked;
      localError.value = '';
      try {
        localStorage.setItem(LAST_CLONE_DIR_KEY, picked);
      } catch {
        // 忽略本地存储配额异常
      }
    }
  } catch (err) {
    localError.value = extractCommandErrorMessage(err);
  }
}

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

async function handleClone() {
  if (!canSubmit.value) return;
  const url = activeCloneUrl.value;
  const dir = parentDir.value.trim();
  const folder = folderName.value.trim() || null;
  localError.value = '';
  try {
    localStorage.setItem(LAST_CLONE_DIR_KEY, dir);
  } catch {
    // 忽略存储异常
  }
  try {
    const task = await github.startClone(url, dir, folder, shallowClone.value);
    showToast(t('github.cloneStartedToast', { name: task.repoName }), 'info');
    emit('close');
  } catch (err) {
    localError.value = extractCommandErrorMessage(err);
  }
}
</script>

<template>
  <Teleport to="body">
    <Transition name="clone-fade">
      <div v-if="open" class="clone-modal-overlay" @click="handleClose">
        <div
          class="clone-modal"
          role="dialog"
          aria-modal="true"
          :aria-label="t('github.cloneModalTitle')"
          @click.stop
        >
          <header class="clone-header">
            <div class="clone-header-left">
              <span class="clone-dot" aria-hidden="true"></span>
              <h3>{{ t('github.cloneModalTitle') }}</h3>
            </div>
            <button
              type="button"
              class="clone-close-btn"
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

          <div class="clone-body">
            <!-- 克隆来源切换（我的 GitHub 仓库 / 粘贴任意仓库地址） -->
            <div class="mode-tabs" role="tablist">
              <button
                type="button"
                class="mode-tab-btn"
                :class="{ active: mode === 'repos' }"
                role="tab"
                :aria-selected="mode === 'repos'"
                :disabled="busy"
                @click="mode = 'repos'"
              >
                {{ t('github.cloneTabMyRepos') }}
              </button>
              <button
                type="button"
                class="mode-tab-btn"
                :class="{ active: mode === 'url' }"
                role="tab"
                :aria-selected="mode === 'url'"
                :disabled="busy"
                @click="mode = 'url'"
              >
                {{ t('github.cloneTabCustomUrl') }}
              </button>
            </div>

            <!-- 模式一：我的 GitHub 仓库列表 -->
            <div v-if="mode === 'repos'" class="repos-section">
              <div v-if="!github.loggedIn" class="login-prompt-box">
                <p class="prompt-desc">{{ t('github.cloneNeedLoginDesc') }}</p>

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

                <div v-else class="prompt-actions">
                  <button
                    type="button"
                    class="mini-btn primary"
                    :disabled="!!github.busyAction"
                    @click="handleStartLogin"
                  >
                    {{
                      github.busyAction === 'startLogin'
                        ? t('github.startingLogin')
                        : t('github.loginBtn')
                    }}
                  </button>
                  <button type="button" class="mini-btn" @click="mode = 'url'">
                    {{ t('github.cloneUseUrlInstead') }}
                  </button>
                </div>
              </div>

              <template v-else>
                <div class="repo-search-bar">
                  <input
                    v-model="searchKeyword"
                    type="text"
                    class="field-input search-input"
                    :disabled="busy"
                    :placeholder="t('github.cloneSearchPlaceholder')"
                  />
                  <button
                    type="button"
                    class="mini-btn"
                    :disabled="github.loadingRepos || busy"
                    @click="fetchRepoList"
                  >
                    {{ github.loadingRepos ? t('github.loadingRepos') : t('github.refreshBtn') }}
                  </button>
                </div>

                <div class="repo-list-box">
                  <div v-if="github.loadingRepos && github.repos.length === 0" class="repo-empty">
                    {{ t('github.loadingRepos') }}
                  </div>
                  <div v-else-if="filteredRepos.length === 0" class="repo-empty">
                    {{ t('github.noMatchingRepos') }}
                  </div>
                  <button
                    v-for="repo in filteredRepos"
                    :key="repo.id"
                    type="button"
                    class="repo-item"
                    :class="{ active: selectedRepo?.id === repo.id }"
                    :disabled="busy"
                    @click="selectRepo(repo)"
                  >
                    <div class="repo-item-top">
                      <span class="repo-fullname">{{ repo.fullName }}</span>
                      <span class="repo-vis-pill" :class="{ private: repo.isPrivate }">
                        {{ repo.isPrivate ? t('github.repoBadgePrivate') : t('github.repoBadgePublic') }}
                      </span>
                    </div>
                    <div v-if="repo.description" class="repo-desc">{{ repo.description }}</div>
                    <div class="repo-meta">
                      <span v-if="repo.language" class="repo-meta-item">{{ repo.language }}</span>
                      <span class="repo-meta-item">{{ repo.defaultBranch }}</span>
                      <span v-if="repo.updatedAt" class="repo-meta-item">
                        {{ formatUpdatedDate(repo.updatedAt) }}
                      </span>
                    </div>
                  </button>
                </div>
              </template>
            </div>

            <!-- 模式二：粘贴仓库克隆地址 -->
            <div v-else class="field-group">
              <label class="field-label" for="gh-clone-custom-url">
                {{ t('github.cloneUrlLabel') }}
              </label>
              <input
                id="gh-clone-custom-url"
                v-model="customUrl"
                type="text"
                class="field-input mono-input"
                :disabled="busy"
                :placeholder="t('github.cloneUrlPlaceholder')"
                @input="handleCustomUrlInput"
              />
            </div>

            <!-- 公共区域：选择本地存放目录与文件夹名 -->
            <div class="target-config">
              <div class="field-group">
                <label class="field-label" for="gh-clone-parent-dir">
                  {{ t('github.cloneParentDirLabel') }}
                </label>
                <div class="dir-picker-row">
                  <input
                    id="gh-clone-parent-dir"
                    v-model="parentDir"
                    type="text"
                    class="field-input mono-input dir-input"
                    :disabled="busy"
                    :placeholder="t('github.cloneParentDirPlaceholder')"
                  />
                  <button
                    type="button"
                    class="mini-btn"
                    :disabled="busy"
                    @click="handlePickParentDir"
                  >
                    {{ t('github.cloneChooseDirBtn') }}
                  </button>
                </div>
              </div>

              <div class="field-group">
                <label class="field-label" for="gh-clone-folder-name">
                  {{ t('github.cloneFolderNameLabel') }}
                </label>
                <input
                  id="gh-clone-folder-name"
                  v-model="folderName"
                  type="text"
                  class="field-input mono-input"
                  :disabled="busy"
                  :placeholder="t('github.cloneFolderNamePlaceholder')"
                  @input="handleFolderInput"
                />
                <span v-if="targetPathPreview" class="target-preview" :title="targetPathPreview">
                  {{ t('github.cloneTargetPathPreview', { path: targetPathPreview }) }}
                </span>
              </div>

              <!-- 可选浅克隆（--depth=1）：默认关闭，大型仓库勾选可大幅提速 -->
              <label class="shallow-option" :class="{ disabled: busy }">
                <input
                  v-model="shallowClone"
                  type="checkbox"
                  class="shallow-checkbox"
                  :disabled="busy"
                />
                <span class="shallow-copy">
                  <span class="shallow-title">{{ t('github.cloneShallowOption') }}</span>
                  <span class="shallow-desc">{{ t('github.cloneShallowDesc') }}</span>
                </span>
              </label>
            </div>

            <p v-if="localError" class="clone-error" role="alert">{{ localError }}</p>

            <footer class="clone-actions">
              <button type="button" class="cancel-btn" :disabled="busy" @click="handleClose">
                {{ t('settings.actions.cancel') }}
              </button>
              <button
                type="button"
                class="confirm-btn"
                :disabled="!canSubmit"
                @click="handleClone"
              >
                {{ starting ? t('github.cloneStartingBtn') : t('github.cloneConfirmBtn') }}
              </button>
            </footer>
          </div>
        </div>
      </div>
    </Transition>
  </Teleport>
</template>

<style scoped>
.clone-modal-overlay {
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

.clone-modal {
  background: var(--surface-strong, #fff);
  border: 1px solid var(--glass-border, rgba(0, 0, 0, 0.09));
  border-radius: 16px;
  width: min(94vw, 560px);
  max-height: 88vh;
  display: flex;
  flex-direction: column;
  box-shadow: 0 18px 48px rgba(0, 0, 0, 0.16), 0 2px 8px rgba(0, 0, 0, 0.06);
  overflow: hidden;
  color: var(--text-main);
}

.clone-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 16px 18px 12px;
  flex-shrink: 0;
}

.clone-header-left {
  display: flex;
  align-items: center;
  gap: 8px;
}

.clone-dot {
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: var(--accent-blue);
}

.clone-header h3 {
  margin: 0;
  font-size: 0.94rem;
  font-weight: 600;
}

.clone-close-btn {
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

.clone-close-btn:hover:not(:disabled) {
  background: color-mix(in srgb, var(--text-main) 6%, transparent);
  color: var(--text-main);
}

.clone-body {
  display: flex;
  flex-direction: column;
  gap: 12px;
  padding: 0 18px 0;
  min-height: 0;
  overflow-y: auto;
}

.mode-tabs {
  display: inline-flex;
  align-self: flex-start;
  gap: 4px;
  padding: 3px;
  border-radius: 9px;
  background: var(--surface-1);
  border: 1px solid var(--glass-border-subtle);
}

.mode-tab-btn {
  height: 26px;
  padding: 0 12px;
  border: none;
  border-radius: 6px;
  background: transparent;
  color: var(--text-muted);
  font-size: 0.78rem;
  font-weight: 500;
  cursor: pointer;
}

.mode-tab-btn.active {
  background: var(--bg-panel);
  color: var(--text-main);
  font-weight: 600;
  box-shadow: 0 1px 2px rgba(0, 0, 0, 0.06);
}

.repos-section {
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.login-prompt-box {
  padding: 12px;
  border-radius: 10px;
  background: var(--surface-1);
  border: 1px solid var(--glass-border-subtle);
  display: flex;
  flex-direction: column;
  gap: 10px;
}

.prompt-desc {
  margin: 0;
  font-size: 0.8rem;
  line-height: 1.5;
  color: var(--text-soft);
}

.prompt-actions {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}

.inline-device-box {
  padding: 10px;
  border-radius: 8px;
  background: color-mix(in srgb, var(--accent-blue) 6%, var(--bg-panel));
  border: 1px solid color-mix(in srgb, var(--accent-blue) 28%, transparent);
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.code-line {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px;
}

.user-code {
  font-family: var(--font-mono);
  font-size: 1.05rem;
  font-weight: 700;
  letter-spacing: 0.1em;
  padding: 3px 9px;
  border-radius: 6px;
  background: var(--bg-panel);
  border: 1px solid var(--glass-border);
  user-select: all;
}

.code-footer {
  display: flex;
  align-items: center;
  justify-content: space-between;
  font-size: 0.73rem;
  color: var(--text-muted);
}

.repo-search-bar {
  display: flex;
  align-items: center;
  gap: 8px;
}

.search-input {
  flex: 1;
}

.repo-list-box {
  max-height: 210px;
  overflow-y: auto;
  border: 1px solid var(--glass-border);
  border-radius: 10px;
  background: var(--surface-1);
  padding: 6px;
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.repo-empty {
  padding: 24px 12px;
  text-align: center;
  font-size: 0.78rem;
  color: var(--text-muted);
}

.repo-item {
  width: 100%;
  text-align: left;
  padding: 8px 10px;
  border-radius: 8px;
  border: 1px solid transparent;
  background: transparent;
  color: var(--text-main);
  display: flex;
  flex-direction: column;
  gap: 3px;
  cursor: pointer;
}

.repo-item:hover:not(:disabled) {
  background: var(--bg-panel);
  border-color: var(--glass-border-subtle);
}

.repo-item.active {
  background: color-mix(in srgb, var(--accent-blue) 9%, var(--bg-panel));
  border-color: color-mix(in srgb, var(--accent-blue) 50%, transparent);
}

.repo-item-top {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}

.repo-fullname {
  font-family: var(--font-mono);
  font-size: 0.8rem;
  font-weight: 600;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.repo-vis-pill {
  font-size: 0.66rem;
  font-weight: 600;
  padding: 1px 6px;
  border-radius: 999px;
  background: rgba(22, 163, 74, 0.12);
  color: #15803d;
  flex-shrink: 0;
}

.repo-vis-pill.private {
  background: rgba(217, 119, 6, 0.14);
  color: #b45309;
}

.repo-desc {
  font-size: 0.74rem;
  color: var(--text-muted);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.repo-meta {
  display: flex;
  align-items: center;
  gap: 10px;
  font-family: var(--font-mono);
  font-size: 0.68rem;
  color: var(--text-muted);
}

.target-config {
  display: flex;
  flex-direction: column;
  gap: 10px;
  padding-top: 2px;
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

.mono-input {
  font-family: var(--font-mono);
  font-size: 0.78rem;
}

.dir-picker-row {
  display: flex;
  align-items: center;
  gap: 8px;
}

.dir-input {
  flex: 1;
  min-width: 0;
}

.target-preview {
  font-family: var(--font-mono);
  font-size: 0.71rem;
  color: var(--text-muted);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.shallow-option {
  display: flex;
  align-items: flex-start;
  gap: 8px;
  padding: 8px 10px;
  border-radius: 8px;
  border: 1px solid var(--glass-border);
  background: var(--surface-1);
  cursor: pointer;
  user-select: none;
  transition: border-color var(--transition-fast), background var(--transition-fast);
}

.shallow-option:hover:not(.disabled) {
  border-color: var(--border-strong);
  background: var(--bg-panel);
}

.shallow-option.disabled {
  opacity: 0.55;
  cursor: not-allowed;
}

.shallow-checkbox {
  margin-top: 2px;
  flex-shrink: 0;
  accent-color: var(--accent-blue);
  cursor: pointer;
}

.shallow-copy {
  display: flex;
  flex-direction: column;
  gap: 2px;
  min-width: 0;
}

.shallow-title {
  font-size: 0.78rem;
  font-weight: 500;
  color: var(--text-main);
  line-height: 1.35;
}

.shallow-desc {
  font-size: 0.71rem;
  color: var(--text-muted);
  line-height: 1.45;
}

.mini-btn {
  height: 32px;
  padding: 0 11px;
  border-radius: 7px;
  border: 1px solid var(--glass-border);
  background: var(--bg-panel);
  color: var(--text-main);
  font-size: 0.76rem;
  cursor: pointer;
  white-space: nowrap;
  flex-shrink: 0;
}

.mini-btn:hover:not(:disabled) {
  background: var(--bg-hover);
}

.mini-btn.primary {
  background: var(--btn-primary-bg);
  color: var(--btn-primary-fg);
  border-color: transparent;
}

.mini-btn:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}

.clone-error {
  margin: 0;
  padding: 7px 10px;
  border-radius: 8px;
  border: 1px solid rgba(220, 38, 38, 0.25);
  background: rgba(220, 38, 38, 0.08);
  color: #b91c1c;
  font-size: 0.78rem;
  line-height: 1.45;
}

.clone-actions {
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

.clone-fade-enter-active,
.clone-fade-leave-active {
  transition: opacity 0.16s ease;
}

.clone-fade-enter-from,
.clone-fade-leave-to {
  opacity: 0;
}
</style>
