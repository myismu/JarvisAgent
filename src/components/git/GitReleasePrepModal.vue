<!--
# GitReleasePrepModal.vue — 跨技术栈一键发版向导弹窗

支持在 Git 工作台内一站式完成：
1. 自动探测仓库版本声明文件（Node / Tauri / Rust / Python / Maven / Gradle / Flutter 及 .jarvis/release.json 自定义规则）；
2. SemVer 快捷递增（Patch / Minor / Major）与逐文件「旧版本 -> 新版本」勾选预览；
3. 调用 AI 基于上一标签到当前 HEAD 的提交记录一键起草中文公告，支持覆盖 RELEASE_NOTES.md 或顶部追加 CHANGELOG.md；
4. 自动执行无损改版号、离线同步 Cargo.lock、写入公告、提交、打附注标签、推送分支与标签，并按需联动 GitHub Release 或跳转查看 CI 流水线。

## Key Exports
- `GitReleasePrepModal`: 一键发版向导模态窗组件
-->
<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import { useGitStore } from '../../stores/git';
import { useGitHubStore } from '../../stores/github';
import { showToast } from '../../composables/useToast';
import { extractCommandErrorMessage } from '../../utils/commandError';
import type {
  GitExecuteReleaseResult,
  GitReleasePrepSnapshot,
  ReleaseNotesMode,
} from '../../types';

const props = defineProps<{
  open: boolean;
}>();

const emit = defineEmits<{
  (e: 'close'): void;
  (e: 'open-actions'): void;
}>();

const { t } = useI18n();
const git = useGitStore();
const github = useGitHubStore();

const loadingPrep = ref(false);
const snapshot = ref<GitReleasePrepSnapshot | null>(null);
const localError = ref('');

const version = ref('');
const tagName = ref('');
const tagEditedManually = ref(false);
const selectedPaths = ref<string[]>([]);
const notesMode = ref<ReleaseNotesMode>('overwrite');
const notesPath = ref('RELEASE_NOTES.md');
const notesContent = ref('');
const commitMessage = ref('');
const commitEditedManually = ref(false);
const pushAfter = ref(true);
const alsoCreateGithubRelease = ref(false);
const releaseResult = ref<GitExecuteReleaseResult | null>(null);

const executing = computed(
  () => git.busyAction === 'executeRelease' || github.busyAction === 'createRelease',
);
const drafting = computed(() => github.draftingRelease);
const busy = computed(() => loadingPrep.value || executing.value || drafting.value);

const canCreateGithubRelease = computed(
  () => Boolean(github.currentRepoRef && github.loggedIn && github.hasRepoScope),
);

const canSubmit = computed(() => {
  if (!snapshot.value || busy.value) return false;
  if (snapshot.value.workingTreeDirty || !snapshot.value.identityConfigured) return false;
  if (!version.value.trim() || !tagName.value.trim()) return false;
  if (notesMode.value !== 'none' && !notesPath.value.trim()) return false;
  return true;
});

function syncDerivedFieldsFromVersion(nextVersion: string) {
  const clean = nextVersion.trim().replace(/^v/i, '');
  if (!tagEditedManually.value) {
    tagName.value = clean ? `v${clean}` : '';
  }
  if (!commitEditedManually.value) {
    const derivedTag = tagName.value.trim() || (clean ? `v${clean}` : '');
    commitMessage.value = derivedTag ? `chore(release): ${derivedTag}` : '';
  }
}

function handleVersionInput(raw: string) {
  version.value = raw;
  syncDerivedFieldsFromVersion(raw);
}

function applyBumpCandidate(candidate: string) {
  tagEditedManually.value = false;
  commitEditedManually.value = false;
  version.value = candidate;
  syncDerivedFieldsFromVersion(candidate);
}

function handleTagInput(raw: string) {
  tagEditedManually.value = true;
  tagName.value = raw;
  if (!commitEditedManually.value) {
    commitMessage.value = raw.trim() ? `chore(release): ${raw.trim()}` : '';
  }
}

function handleCommitInput(raw: string) {
  commitEditedManually.value = true;
  commitMessage.value = raw;
}

function toggleFilePath(path: string) {
  if (selectedPaths.value.includes(path)) {
    selectedPaths.value = selectedPaths.value.filter((p) => p !== path);
  } else {
    selectedPaths.value = [...selectedPaths.value, path];
  }
}

function switchNotesMode(mode: ReleaseNotesMode) {
  notesMode.value = mode;
  if (mode === 'prepend' && notesPath.value.trim() === 'RELEASE_NOTES.md') {
    notesPath.value = 'CHANGELOG.md';
  } else if (mode === 'overwrite' && notesPath.value.trim() === 'CHANGELOG.md') {
    notesPath.value = 'RELEASE_NOTES.md';
  }
}

async function loadPrepSnapshot() {
  loadingPrep.value = true;
  localError.value = '';
  releaseResult.value = null;
  tagEditedManually.value = false;
  commitEditedManually.value = false;
  try {
    const snap = await git.inspectReleasePrep();
    snapshot.value = snap;
    version.value = snap.nextPatch;
    tagName.value = `v${snap.nextPatch}`;
    commitMessage.value = `chore(release): v${snap.nextPatch}`;
    selectedPaths.value = snap.versionTargets
      .filter((item) => item.selectedByDefault)
      .map((item) => item.path);
    notesMode.value = snap.notesTarget.mode;
    notesPath.value = snap.notesTarget.path;
    notesContent.value = '';
    pushAfter.value = snap.hasRemote;
    // 检测到仓库配有 v* 标签 CI 发版流水线时默认关闭额外 API 建 Release，避免撞车
    alsoCreateGithubRelease.value = false;
  } catch (err) {
    snapshot.value = null;
    localError.value = extractCommandErrorMessage(err);
  } finally {
    loadingPrep.value = false;
  }
}

async function handleGenerateNotes() {
  if (!git.workingDir || !tagName.value.trim() || busy.value) return;
  localError.value = '';
  try {
    const draft = await github.generateReleaseNotes(
      git.workingDir,
      tagName.value.trim(),
      snapshot.value?.latestTag ?? null,
    );
    notesContent.value = draft.body;
    showToast(t('github.releaseNotesDraftedToast', { model: draft.model }), 'info');
  } catch (err) {
    localError.value = extractCommandErrorMessage(err);
  }
}

async function handleExecuteRelease() {
  if (!canSubmit.value || !snapshot.value) return;
  localError.value = '';
  try {
    const cleanTag = tagName.value.trim();
    const res = await git.executeRelease({
      version: version.value.trim(),
      tagName: cleanTag,
      selectedVersionPaths: [...selectedPaths.value],
      notesMode: notesMode.value,
      notesPath: notesPath.value.trim(),
      notesContent: notesContent.value,
      commitMessage: commitMessage.value.trim(),
      tagMessage: `Release ${cleanTag}`,
      pushAfter: pushAfter.value,
    });

    // 无自动发版 CI 时，若用户勾选了同时创建 GitHub Release，推送完成后继续调 API 创建
    if (
      res.pushed &&
      alsoCreateGithubRelease.value &&
      canCreateGithubRelease.value &&
      github.currentRepoRef
    ) {
      await github.createRelease(
        github.currentRepoRef.owner,
        github.currentRepoRef.repo,
        res.tagName,
        `${snapshot.value.projectName} ${res.tagName}`,
        notesContent.value.trim(),
        false,
        /-(alpha|beta|rc)/i.test(res.tagName),
      );
    }

    releaseResult.value = res;
    showToast(res.message, 'info');
    // 若已推送且关联 GitHub，后台刷新一次 Actions 列表以便立即看到新触发的发版流水线
    if (res.pushed && github.currentRepoRef && github.loggedIn) {
      void github
        .loadWorkflowRuns(github.currentRepoRef.owner, github.currentRepoRef.repo, null, 30)
        .catch(() => {});
    }
  } catch (err) {
    localError.value = extractCommandErrorMessage(err);
  }
}

function handleClose() {
  if (executing.value) return;
  emit('close');
}

function handleOpenActions() {
  emit('close');
  emit('open-actions');
}

function onKeydown(e: KeyboardEvent) {
  if (!props.open || executing.value || e.repeat) return;
  if (e.key === 'Escape') {
    e.preventDefault();
    handleClose();
  }
}

watch(
  () => props.open,
  (open) => {
    if (open) {
      window.addEventListener('keydown', onKeydown);
      void loadPrepSnapshot();
    } else {
      window.removeEventListener('keydown', onKeydown);
    }
  },
  { immediate: true },
);

onBeforeUnmount(() => {
  window.removeEventListener('keydown', onKeydown);
});
</script>

<template>
  <Teleport to="body">
    <Transition name="rel-prep-fade">
      <div v-if="open" class="prep-modal-overlay" @click="handleClose">
        <div
          class="prep-modal"
          role="dialog"
          aria-modal="true"
          :aria-label="t('git.releasePrepModalTitle')"
          @click.stop
        >
          <header class="prep-header">
            <div class="prep-header-main">
              <h3>{{ t('git.releasePrepModalTitle') }}</h3>
              <span v-if="snapshot" class="prep-meta-line">
                {{
                  t('git.releasePrepCurrentInfo', {
                    version: snapshot.currentVersion || t('git.releasePrepNoneValue'),
                    tag: snapshot.latestTag || t('git.releasePrepNoneValue'),
                    branch: snapshot.currentBranch || '-',
                  })
                }}
              </span>
            </div>
            <button
              type="button"
              class="prep-close-btn"
              :disabled="executing"
              :aria-label="t('settings.actions.cancel')"
              @click="handleClose"
            >
              ×
            </button>
          </header>

          <div v-if="loadingPrep" class="prep-loading">
            {{ t('git.releasePrepLoading') }}
          </div>

          <div v-else-if="releaseResult" class="prep-success-body">
            <div class="prep-success-title">
              {{ t('git.releasePrepSuccessTitle', { tag: releaseResult.tagName }) }}
            </div>
            <div class="prep-success-meta">
              <span v-if="releaseResult.commitHash" class="prep-badge mono">
                {{ t('git.releasePrepCommitHash', { hash: releaseResult.commitHash }) }}
              </span>
              <span class="prep-badge" :class="releaseResult.pushed ? 'ok' : 'neutral'">
                {{
                  releaseResult.pushed
                    ? t('git.releasePrepPushedBadge')
                    : t('git.releasePrepLocalOnlyBadge')
                }}
              </span>
            </div>
            <div v-if="releaseResult.updatedFiles.length > 0" class="prep-updated-box">
              <div class="prep-updated-label">
                {{ t('git.releasePrepUpdatedFiles', { files: releaseResult.updatedFiles.length }) }}
              </div>
              <ul class="prep-updated-list">
                <li v-for="file in releaseResult.updatedFiles" :key="file">{{ file }}</li>
              </ul>
            </div>
            <footer class="prep-footer">
              <button
                v-if="releaseResult.pushed && github.currentRepoRef && github.loggedIn"
                type="button"
                class="prep-btn"
                @click="handleOpenActions"
              >
                {{ t('git.releasePrepViewCiBtn') }}
              </button>
              <button type="button" class="prep-btn primary" @click="handleClose">
                {{ t('git.releasePrepDoneBtn') }}
              </button>
            </footer>
          </div>

          <div v-else-if="snapshot" class="prep-body">
            <p v-if="snapshot.workingTreeDirty" class="prep-banner warn" role="alert">
              {{ t('git.releasePrepDirtyWarn', { count: snapshot.dirtyFileCount }) }}
            </p>
            <p v-else-if="!snapshot.identityConfigured" class="prep-banner warn" role="alert">
              {{ t('git.releasePrepIdentityWarn') }}
            </p>
            <p v-if="localError" class="prep-banner error" role="alert">{{ localError }}</p>

            <!-- 1. 版本定号区 -->
            <section class="prep-section">
              <div class="prep-bump-row">
                <button
                  type="button"
                  class="bump-chip"
                  :class="{ active: version === snapshot.nextPatch }"
                  :disabled="busy"
                  @click="applyBumpCandidate(snapshot.nextPatch)"
                >
                  <span>{{ t('git.releasePrepBumpPatch') }}</span>
                  <code>{{ snapshot.nextPatch }}</code>
                </button>
                <button
                  type="button"
                  class="bump-chip"
                  :class="{ active: version === snapshot.nextMinor }"
                  :disabled="busy"
                  @click="applyBumpCandidate(snapshot.nextMinor)"
                >
                  <span>{{ t('git.releasePrepBumpMinor') }}</span>
                  <code>{{ snapshot.nextMinor }}</code>
                </button>
                <button
                  type="button"
                  class="bump-chip"
                  :class="{ active: version === snapshot.nextMajor }"
                  :disabled="busy"
                  @click="applyBumpCandidate(snapshot.nextMajor)"
                >
                  <span>{{ t('git.releasePrepBumpMajor') }}</span>
                  <code>{{ snapshot.nextMajor }}</code>
                </button>
              </div>

              <div class="prep-grid-2">
                <label class="prep-field">
                  <span class="prep-label">{{ t('git.releasePrepVersionLabel') }}</span>
                  <input
                    :value="version"
                    type="text"
                    class="prep-input mono"
                    :disabled="busy"
                    :placeholder="t('git.releasePrepVersionPlaceholder')"
                    @input="handleVersionInput(($event.target as HTMLInputElement).value)"
                  />
                </label>
                <label class="prep-field">
                  <span class="prep-label">{{ t('git.releasePrepTagLabel') }}</span>
                  <input
                    :value="tagName"
                    type="text"
                    class="prep-input mono"
                    :disabled="busy"
                    :placeholder="t('git.releasePrepTagPlaceholder')"
                    @input="handleTagInput(($event.target as HTMLInputElement).value)"
                  />
                </label>
              </div>
            </section>

            <!-- 2. 待同步版本号文件清单 -->
            <section class="prep-section">
              <div class="prep-section-head">
                <span class="prep-label">{{ t('git.releasePrepFilesLabel') }}</span>
                <span v-if="snapshot.versionTargets.length > 0" class="prep-sub-count">
                  {{
                    t('git.releasePrepFilesCount', {
                      selected: selectedPaths.length,
                      total: snapshot.versionTargets.length,
                    })
                  }}
                </span>
              </div>

              <div v-if="snapshot.versionTargets.length === 0" class="prep-empty-files">
                {{ t('git.releasePrepNoVersionFiles') }}
              </div>
              <div v-else class="prep-file-list">
                <label
                  v-for="item in snapshot.versionTargets"
                  :key="item.path"
                  class="prep-file-row"
                  :class="{ checked: selectedPaths.includes(item.path) }"
                >
                  <input
                    type="checkbox"
                    :checked="selectedPaths.includes(item.path)"
                    :disabled="busy"
                    @change="toggleFilePath(item.path)"
                  />
                  <span class="file-stack-tag">{{ item.label }}</span>
                  <span class="file-path mono" :title="item.path">{{ item.path }}</span>
                  <span v-if="item.lockfilePath" class="file-lock-hint">
                    + {{ t('git.releasePrepLockfileSync', { lock: item.lockfilePath }) }}
                  </span>
                  <span class="file-ver-diff mono">
                    {{ item.currentVersion }} → {{ version.trim() || '?' }}
                  </span>
                </label>
              </div>
              <div class="prep-config-hint" :class="{ active: snapshot.hasCustomConfig }">
                {{
                  snapshot.hasCustomConfig
                    ? t('git.releasePrepCustomConfigLoaded')
                    : t('git.releasePrepCustomConfigHint')
                }}
              </div>
            </section>

            <!-- 3. 公告编辑区 -->
            <section class="prep-section">
              <div class="prep-section-head">
                <span class="prep-label">{{ t('git.releasePrepNotesLabel') }}</span>
                <div class="notes-mode-tabs">
                  <button
                    type="button"
                    class="mode-tab"
                    :class="{ active: notesMode === 'overwrite' }"
                    :disabled="busy"
                    @click="switchNotesMode('overwrite')"
                  >
                    {{ t('git.releasePrepNotesModeOverwrite') }}
                  </button>
                  <button
                    type="button"
                    class="mode-tab"
                    :class="{ active: notesMode === 'prepend' }"
                    :disabled="busy"
                    @click="switchNotesMode('prepend')"
                  >
                    {{ t('git.releasePrepNotesModePrepend') }}
                  </button>
                  <button
                    type="button"
                    class="mode-tab"
                    :class="{ active: notesMode === 'none' }"
                    :disabled="busy"
                    @click="switchNotesMode('none')"
                  >
                    {{ t('git.releasePrepNotesModeNone') }}
                  </button>
                </div>
              </div>

              <template v-if="notesMode !== 'none'">
                <div class="notes-path-row">
                  <input
                    v-model="notesPath"
                    type="text"
                    class="prep-input mono"
                    :disabled="busy"
                    :placeholder="t('git.releasePrepNotesPathPlaceholder')"
                  />
                  <button
                    type="button"
                    class="prep-ai-btn"
                    :disabled="busy || !tagName.trim()"
                    @click="handleGenerateNotes"
                  >
                    {{ drafting ? t('git.releasePrepAiDrafting') : t('git.releasePrepAiDraftBtn') }}
                  </button>
                </div>
                <textarea
                  v-model="notesContent"
                  class="prep-textarea"
                  rows="5"
                  :disabled="busy"
                  :placeholder="t('git.releasePrepNotesPlaceholder')"
                ></textarea>
              </template>
            </section>

            <!-- 4. 提交信息与推送选项 -->
            <section class="prep-section">
              <label class="prep-field">
                <span class="prep-label">{{ t('git.releasePrepCommitLabel') }}</span>
                <input
                  :value="commitMessage"
                  type="text"
                  class="prep-input mono"
                  :disabled="busy"
                  @input="handleCommitInput(($event.target as HTMLInputElement).value)"
                />
              </label>

              <label v-if="snapshot.hasRemote" class="prep-check-row">
                <input v-model="pushAfter" type="checkbox" :disabled="busy" />
                <span>{{ t('git.releasePrepPushOption') }}</span>
              </label>

              <div v-if="snapshot.hasTagReleaseWorkflow && pushAfter" class="prep-ci-note">
                {{ t('git.releasePrepCiDetectedHint') }}
              </div>

              <label
                v-if="pushAfter && canCreateGithubRelease && !snapshot.hasTagReleaseWorkflow"
                class="prep-check-row"
              >
                <input v-model="alsoCreateGithubRelease" type="checkbox" :disabled="busy" />
                <span>{{ t('git.releasePrepAlsoGithubReleaseOption') }}</span>
              </label>
            </section>

            <footer class="prep-footer">
              <button type="button" class="prep-btn" :disabled="executing" @click="handleClose">
                {{ t('settings.actions.cancel') }}
              </button>
              <button
                type="button"
                class="prep-btn primary"
                :disabled="!canSubmit"
                @click="handleExecuteRelease"
              >
                {{ executing ? t('git.releasePrepSubmitting') : t('git.releasePrepSubmitBtn') }}
              </button>
            </footer>
          </div>

          <div v-else class="prep-body">
            <p v-if="localError" class="prep-banner error" role="alert">{{ localError }}</p>
            <footer class="prep-footer">
              <button type="button" class="prep-btn" @click="handleClose">
                {{ t('settings.actions.cancel') }}
              </button>
            </footer>
          </div>
        </div>
      </div>
    </Transition>
  </Teleport>
</template>

<style scoped>
.prep-modal-overlay {
  position: fixed;
  inset: 0;
  z-index: 1250;
  background: rgba(10, 14, 24, 0.56);
  backdrop-filter: blur(4px);
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 20px;
}

.prep-modal {
  width: min(680px, 100%);
  max-height: calc(100vh - 48px);
  display: flex;
  flex-direction: column;
  border-radius: 14px;
  background: var(--bg-panel);
  border: 1px solid var(--border-color);
  box-shadow: var(--shadow-lg);
  overflow: hidden;
  color: var(--text-main);
}

.prep-header {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 12px;
  padding: 14px 18px 12px;
  border-bottom: 1px solid var(--glass-border-subtle);
}

.prep-header-main {
  display: flex;
  flex-direction: column;
  gap: 3px;
  min-width: 0;
}

.prep-header h3 {
  margin: 0;
  font-size: 0.96rem;
  font-weight: 700;
}

.prep-meta-line {
  font-size: 0.72rem;
  color: var(--text-muted);
  font-family: var(--font-mono);
}

.prep-close-btn {
  width: 26px;
  height: 26px;
  border: none;
  border-radius: 7px;
  background: transparent;
  color: var(--text-muted);
  font-size: 1.15rem;
  line-height: 1;
  cursor: pointer;
}

.prep-close-btn:hover:not(:disabled) {
  background: var(--bg-hover);
  color: var(--text-main);
}

.prep-loading {
  padding: 36px 20px;
  text-align: center;
  font-size: 0.82rem;
  color: var(--text-muted);
}

.prep-body,
.prep-success-body {
  padding: 14px 18px 16px;
  overflow-y: auto;
  display: flex;
  flex-direction: column;
  gap: 14px;
}

.prep-banner {
  margin: 0;
  padding: 9px 12px;
  border-radius: 8px;
  font-size: 0.77rem;
  line-height: 1.45;
}

.prep-banner.warn {
  background: rgba(217, 119, 6, 0.11);
  border: 1px solid rgba(217, 119, 6, 0.32);
  color: #b45309;
}

body.dark-mode .prep-banner.warn {
  color: #fcd34d;
}

.prep-banner.error {
  background: rgba(220, 38, 38, 0.1);
  border: 1px solid rgba(220, 38, 38, 0.32);
  color: var(--accent-red);
}

.prep-section {
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.prep-section-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  flex-wrap: wrap;
}

.prep-label {
  font-size: 0.75rem;
  font-weight: 600;
  color: var(--text-soft);
}

.prep-sub-count {
  font-size: 0.7rem;
  color: var(--text-muted);
  font-family: var(--font-mono);
}

.prep-bump-row {
  display: flex;
  align-items: center;
  gap: 7px;
  flex-wrap: wrap;
}

.bump-chip {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  height: 28px;
  padding: 0 10px;
  border-radius: 7px;
  border: 1px solid var(--border-color);
  background: var(--surface-1);
  color: var(--text-soft);
  font-size: 0.74rem;
  cursor: pointer;
  transition: all 0.14s ease;
}

.bump-chip code {
  font-family: var(--font-mono);
  font-size: 0.72rem;
  font-weight: 600;
  color: var(--text-main);
}

.bump-chip:hover:not(:disabled) {
  border-color: var(--border-strong);
  background: var(--bg-hover);
}

.bump-chip.active {
  border-color: color-mix(in srgb, var(--accent-blue) 55%, transparent);
  background: color-mix(in srgb, var(--accent-blue) 12%, transparent);
  color: var(--accent-blue);
}

.bump-chip.active code {
  color: var(--accent-blue);
}

.prep-grid-2 {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 10px;
}

.prep-field {
  display: flex;
  flex-direction: column;
  gap: 5px;
}

.prep-input,
.prep-textarea {
  width: 100%;
  box-sizing: border-box;
  border-radius: 8px;
  border: 1px solid var(--border-color);
  background: var(--surface-1);
  color: var(--text-main);
  font-size: 0.79rem;
  padding: 7px 10px;
  outline: none;
  transition: border-color 0.14s ease;
}

.prep-input:focus,
.prep-textarea:focus {
  border-color: var(--accent-blue);
}

.prep-textarea {
  resize: vertical;
  min-height: 96px;
  line-height: 1.5;
  font-family: var(--font-sans);
}

.mono {
  font-family: var(--font-mono);
}

.prep-empty-files {
  padding: 10px 12px;
  border-radius: 8px;
  border: 1px dashed var(--glass-border);
  font-size: 0.74rem;
  color: var(--text-muted);
}

.prep-file-list {
  display: flex;
  flex-direction: column;
  gap: 5px;
  max-height: 170px;
  overflow-y: auto;
}

.prep-file-row {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 7px 10px;
  border-radius: 8px;
  border: 1px solid var(--glass-border-subtle);
  background: var(--surface-1);
  cursor: pointer;
  font-size: 0.74rem;
  transition: border-color 0.12s ease, background 0.12s ease;
}

.prep-file-row.checked {
  border-color: color-mix(in srgb, var(--accent-blue) 35%, var(--glass-border-subtle));
  background: color-mix(in srgb, var(--accent-blue) 5%, var(--surface-1));
}

.file-stack-tag {
  flex-shrink: 0;
  padding: 1px 6px;
  border-radius: 4px;
  background: var(--bg-panel);
  border: 1px solid var(--glass-border-subtle);
  color: var(--text-soft);
  font-size: 0.66rem;
  font-weight: 600;
}

.file-path {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--text-main);
}

.file-lock-hint {
  flex-shrink: 0;
  font-size: 0.67rem;
  color: var(--text-muted);
}

.file-ver-diff {
  flex-shrink: 0;
  font-size: 0.71rem;
  color: var(--accent-blue);
  font-weight: 600;
}

.prep-config-hint {
  font-size: 0.69rem;
  color: var(--text-faint);
}

.prep-config-hint.active {
  color: var(--accent-green);
}

.notes-mode-tabs {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  padding: 2px;
  border-radius: 7px;
  background: var(--surface-1);
  border: 1px solid var(--glass-border-subtle);
}

.mode-tab {
  height: 22px;
  padding: 0 8px;
  border: none;
  border-radius: 5px;
  background: transparent;
  color: var(--text-muted);
  font-size: 0.69rem;
  font-weight: 500;
  cursor: pointer;
}

.mode-tab.active {
  background: var(--bg-panel);
  color: var(--text-main);
  font-weight: 600;
  box-shadow: 0 1px 2px rgba(0, 0, 0, 0.06);
}

.notes-path-row {
  display: flex;
  align-items: center;
  gap: 8px;
}

.prep-ai-btn {
  flex-shrink: 0;
  height: 32px;
  padding: 0 11px;
  border-radius: 8px;
  border: 1px solid color-mix(in srgb, var(--accent-blue) 45%, transparent);
  background: color-mix(in srgb, var(--accent-blue) 10%, transparent);
  color: var(--accent-blue);
  font-size: 0.74rem;
  font-weight: 600;
  cursor: pointer;
  white-space: nowrap;
}

.prep-ai-btn:hover:not(:disabled) {
  background: color-mix(in srgb, var(--accent-blue) 18%, transparent);
}

.prep-ai-btn:disabled {
  opacity: 0.5;
  cursor: not-allowed;
}

.prep-check-row {
  display: inline-flex;
  align-items: center;
  gap: 7px;
  font-size: 0.77rem;
  color: var(--text-main);
  cursor: pointer;
}

.prep-ci-note {
  padding: 7px 10px;
  border-radius: 7px;
  background: color-mix(in srgb, var(--accent-blue) 8%, transparent);
  border: 1px solid color-mix(in srgb, var(--accent-blue) 22%, transparent);
  font-size: 0.72rem;
  color: var(--text-soft);
  line-height: 1.45;
}

.prep-footer {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  gap: 8px;
  padding-top: 6px;
  border-top: 1px solid var(--glass-border-subtle);
}

.prep-btn {
  height: 32px;
  padding: 0 14px;
  border-radius: 8px;
  border: 1px solid var(--border-color);
  background: var(--bg-panel);
  color: var(--text-main);
  font-size: 0.78rem;
  font-weight: 500;
  cursor: pointer;
}

.prep-btn:hover:not(:disabled) {
  background: var(--bg-hover);
}

.prep-btn.primary {
  border-color: var(--btn-primary-bg);
  background: var(--btn-primary-bg);
  color: var(--btn-primary-fg);
  font-weight: 600;
}

.prep-btn.primary:hover:not(:disabled) {
  background: var(--btn-primary-bg-hover);
}

.prep-btn:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}

.prep-success-title {
  font-size: 0.96rem;
  font-weight: 700;
  color: var(--accent-green);
}

.prep-success-meta {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}

.prep-badge {
  padding: 2px 8px;
  border-radius: 999px;
  font-size: 0.71rem;
  font-weight: 600;
  border: 1px solid var(--glass-border-subtle);
  background: var(--surface-1);
  color: var(--text-soft);
}

.prep-badge.ok {
  border-color: rgba(22, 163, 74, 0.35);
  background: rgba(22, 163, 74, 0.1);
  color: var(--accent-green);
}

.prep-updated-box {
  padding: 10px 12px;
  border-radius: 8px;
  background: var(--surface-1);
  border: 1px solid var(--glass-border-subtle);
}

.prep-updated-label {
  font-size: 0.73rem;
  font-weight: 600;
  color: var(--text-soft);
  margin-bottom: 6px;
}

.prep-updated-list {
  margin: 0;
  padding-left: 16px;
  font-family: var(--font-mono);
  font-size: 0.73rem;
  color: var(--text-main);
  display: flex;
  flex-direction: column;
  gap: 3px;
}

.rel-prep-fade-enter-active,
.rel-prep-fade-leave-active {
  transition: opacity 0.16s ease;
}

.rel-prep-fade-enter-from,
.rel-prep-fade-leave-to {
  opacity: 0;
}
</style>
