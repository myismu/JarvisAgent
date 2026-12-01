<!--
# GitReleaseModal.vue — 基于 Git Tag 一键发布 GitHub Release 弹窗

支持对比目标标签与上一版本标签自动调用 AI 生成规范发版日志（Changelog），
可选在发版前自动将本地标签推送至远程，并支持正式版 / 草稿 / 预发布（Pre-release）选项。

## Key Exports
- `GitReleaseModal`: GitHub Release 一键发版模态窗组件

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
import type { GitHubReleaseResult } from '../../types';

const props = defineProps<{
  open: boolean;
  tagName: string;
}>();

const emit = defineEmits<{
  (e: 'close'): void;
}>();

const { t } = useI18n();
const github = useGitHubStore();
const git = useGitStore();

const previousTag = ref('');
const title = ref('');
const body = ref('');
const pushTagFirst = ref(true);
const isDraft = ref(false);
const isPrerelease = ref(false);
const localError = ref('');
const createdRelease = ref<GitHubReleaseResult | null>(null);

const publishing = computed(
  () => github.busyAction === 'createRelease' || git.busyAction === 'pushTag',
);
const drafting = computed(() => github.draftingRelease);
const busy = computed(() => publishing.value || drafting.value);

const otherTags = computed(() =>
  git.refs.tags.map((tag) => tag.name).filter((name) => name !== props.tagName),
);

const canPublish = computed(
  () =>
    github.loggedIn &&
    github.hasRepoScope &&
    Boolean(github.currentRepoRef) &&
    Boolean(props.tagName.trim()) &&
    !busy.value,
);

function resetForm() {
  previousTag.value = '';
  title.value = props.tagName || '';
  body.value = '';
  pushTagFirst.value = true;
  isDraft.value = false;
  isPrerelease.value = /-(alpha|beta|rc)/i.test(props.tagName);
  localError.value = '';
  createdRelease.value = null;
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
        // 忽略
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

async function handleGenerateNotes() {
  if (!git.workingDir || !props.tagName || busy.value) return;
  localError.value = '';
  try {
    const draft = await github.generateReleaseNotes(
      git.workingDir,
      props.tagName,
      previousTag.value.trim() || null,
    );
    title.value = draft.title;
    body.value = draft.body;
    if (draft.previousTag) {
      previousTag.value = draft.previousTag;
    }
    showToast(t('github.releaseNotesDraftedToast', { model: draft.model }), 'info');
  } catch (err) {
    localError.value = extractCommandErrorMessage(err);
  }
}

async function handlePublishRelease() {
  const repoRef = github.currentRepoRef;
  if (!canPublish.value || !repoRef) return;
  localError.value = '';
  try {
    if (pushTagFirst.value) {
      await git.pushTag(props.tagName);
    }
    const res = await github.createRelease(
      repoRef.owner,
      repoRef.repo,
      props.tagName,
      title.value.trim() || props.tagName,
      body.value.trim(),
      isDraft.value,
      isPrerelease.value,
    );
    createdRelease.value = res;
    showToast(t('github.releaseCreatedToast', { tag: res.tagName }), 'info');
  } catch (err) {
    localError.value = extractCommandErrorMessage(err);
  }
}

async function handleOpenReleaseExternal() {
  if (!createdRelease.value?.htmlUrl) return;
  try {
    await github.openExternalUrl(createdRelease.value.htmlUrl);
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
  }
}
</script>

<template>
  <Teleport to="body">
    <Transition name="rel-fade">
      <div v-if="open" class="rel-modal-overlay" @click="handleClose">
        <div
          class="rel-modal"
          role="dialog"
          aria-modal="true"
          :aria-label="t('github.releaseModalTitle')"
          @click.stop
        >
          <header class="rel-header">
            <div class="rel-header-left">
              <span class="rel-dot" aria-hidden="true"></span>
              <h3>{{ t('github.releaseModalTitle') }}</h3>
              <span class="tag-pill">{{ tagName }}</span>
            </div>
            <button
              type="button"
              class="rel-close-btn"
              :disabled="busy"
              :aria-label="t('settings.actions.cancel')"
              @click="handleClose"
            >
              <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round">
                <line x1="18" y1="6" x2="6" y2="18"></line>
                <line x1="6" y1="6" x2="18" y2="18"></line>
              </svg>
            </button>
          </header>

          <!-- 发版成功态 -->
          <div v-if="createdRelease" class="rel-body">
            <div class="rel-success-box">
              <div class="success-title">
                {{ t('github.releaseSuccessTitle', { tag: createdRelease.tagName }) }}
              </div>
              <div class="success-name">{{ createdRelease.name }}</div>
              <div class="success-url">{{ createdRelease.htmlUrl }}</div>
            </div>
            <footer class="rel-actions">
              <button type="button" class="cancel-btn" @click="handleClose">
                {{ t('github.doneBtn') }}
              </button>
              <button type="button" class="confirm-btn" @click="handleOpenReleaseExternal">
                {{ t('github.openInGitHub') }}
              </button>
            </footer>
          </div>

          <!-- 发版表单 -->
          <form v-else class="rel-body" @submit.prevent="handlePublishRelease">
            <div class="rel-meta-bar">
              <span class="repo-name">{{ github.currentRepoRef?.fullName }}</span>
              <div class="prev-tag-wrap">
                <label for="gh-rel-prev">{{ t('github.releasePrevTagLabel') }}</label>
                <select id="gh-rel-prev" v-model="previousTag" class="prev-select" :disabled="busy">
                  <option value="">{{ t('github.releasePrevTagAuto') }}</option>
                  <option v-for="tg in otherTags" :key="tg" :value="tg">{{ tg }}</option>
                </select>
              </div>
            </div>

            <div class="field-group">
              <div class="field-header-row">
                <label class="field-label" for="gh-rel-title">
                  {{ t('github.releaseTitleLabel') }}
                </label>
                <button
                  type="button"
                  class="ai-notes-btn"
                  :disabled="busy"
                  @click="handleGenerateNotes"
                >
                  {{ drafting ? t('github.releaseDraftingNotes') : t('github.releaseAiNotesBtn') }}
                </button>
              </div>
              <input
                id="gh-rel-title"
                v-model="title"
                type="text"
                class="field-input"
                :disabled="busy"
                :placeholder="t('github.releaseTitlePlaceholder')"
              />
            </div>

            <div class="field-group">
              <label class="field-label" for="gh-rel-body">
                {{ t('github.releaseBodyLabel') }}
              </label>
              <textarea
                id="gh-rel-body"
                v-model="body"
                class="field-textarea"
                rows="8"
                :disabled="busy"
                :placeholder="t('github.releaseBodyPlaceholder')"
              ></textarea>
            </div>

            <div class="options-col">
              <label class="opt-check">
                <input v-model="pushTagFirst" type="checkbox" :disabled="busy" />
                <span>{{ t('github.releasePushTagFirstOption', { tag: tagName }) }}</span>
              </label>
              <label class="opt-check">
                <input v-model="isDraft" type="checkbox" :disabled="busy" />
                <span>{{ t('github.releaseDraftOption') }}</span>
              </label>
              <label class="opt-check">
                <input v-model="isPrerelease" type="checkbox" :disabled="busy" />
                <span>{{ t('github.releasePrereleaseOption') }}</span>
              </label>
            </div>

            <p v-if="!github.loggedIn || !github.hasRepoScope" class="rel-error">
              {{ t('github.releaseNeedLoginHint') }}
            </p>
            <p v-if="localError" class="rel-error" role="alert">{{ localError }}</p>

            <footer class="rel-actions">
              <button type="button" class="cancel-btn" :disabled="busy" @click="handleClose">
                {{ t('settings.actions.cancel') }}
              </button>
              <button type="submit" class="confirm-btn" :disabled="!canPublish">
                {{ publishing ? t('github.releasePublishingBtn') : t('github.releasePublishBtn') }}
              </button>
            </footer>
          </form>
        </div>
      </div>
    </Transition>
  </Teleport>
</template>

<style scoped>
.rel-modal-overlay {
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

.rel-modal {
  background: var(--surface-strong, #fff);
  border: 1px solid var(--glass-border, rgba(0, 0, 0, 0.09));
  border-radius: 16px;
  width: min(94vw, 580px);
  max-height: 88vh;
  display: flex;
  flex-direction: column;
  box-shadow: 0 18px 48px rgba(0, 0, 0, 0.16);
  overflow: hidden;
  color: var(--text-main);
}

.rel-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 16px 18px 12px;
}

.rel-header-left {
  display: flex;
  align-items: center;
  gap: 8px;
}

.rel-dot {
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: #d97706;
}

.rel-header h3 {
  margin: 0;
  font-size: 0.94rem;
  font-weight: 600;
}

.tag-pill {
  font-family: var(--font-mono);
  font-size: 0.72rem;
  font-weight: 600;
  padding: 1px 7px;
  border-radius: 999px;
  background: rgba(217, 119, 6, 0.14);
  color: #b45309;
}

.rel-close-btn {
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

.rel-body {
  display: flex;
  flex-direction: column;
  gap: 12px;
  padding: 0 18px 0;
  overflow-y: auto;
}

.rel-meta-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 8px;
  padding: 8px 10px;
  border-radius: 9px;
  background: var(--surface-1);
  border: 1px solid var(--glass-border-subtle);
  font-size: 0.76rem;
}

.repo-name {
  font-family: var(--font-mono);
  font-weight: 600;
}

.prev-tag-wrap {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  color: var(--text-muted);
}

.prev-select {
  height: 25px;
  border: 1px solid var(--glass-border);
  border-radius: 6px;
  background: var(--bg-panel);
  color: var(--text-main);
  padding: 0 6px;
  font-family: var(--font-mono);
  font-size: 0.74rem;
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

.ai-notes-btn {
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

.ai-notes-btn:disabled {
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

.options-col {
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.opt-check {
  display: inline-flex;
  align-items: center;
  gap: 7px;
  font-size: 0.78rem;
  color: var(--text-soft);
  cursor: pointer;
}

.rel-success-box {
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

.rel-error {
  margin: 0;
  padding: 7px 10px;
  border-radius: 8px;
  border: 1px solid rgba(220, 38, 38, 0.25);
  background: rgba(220, 38, 38, 0.08);
  color: #b91c1c;
  font-size: 0.78rem;
}

.rel-actions {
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

.rel-fade-enter-active,
.rel-fade-leave-active {
  transition: opacity 0.16s ease;
}

.rel-fade-enter-from,
.rel-fade-leave-to {
  opacity: 0;
}
</style>
