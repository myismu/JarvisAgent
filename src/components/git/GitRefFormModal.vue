<!--
# GitRefFormModal.vue — Git 分支与标签表单居中模态窗

统一承接「新建本地分支」「新建标签」「重命名本地分支（含未提交初始分支）」三类表单操作，
采用与快照分支弹窗一致的居中卡片视觉规范，替代原窄侧栏内联输入框，支持自动聚焦、Esc 关闭、
内联错误反馈与附注标签身份前置校验续接。

## Key Exports
- `GitRefFormModal`: Git 分支与标签表单模态窗组件
- `GitRefFormMode`: 弹窗模式联合类型（`create-branch` | `create-tag` | `rename-branch`）
- `GitRefTagTarget`: 指定历史提交打标签的目标信息类型

## Dependencies
- Internal: `@/stores/git`, `@/composables/useToast`, `@/utils/commandError`, `@/types`
-->
<script lang="ts">
/** 表单弹窗支持的三种操作模式 */
export type GitRefFormMode = 'create-branch' | 'create-tag' | 'rename-branch';

/** 从提交详情区触发打标签时携带的目标提交信息 */
export interface GitRefTagTarget {
  hash: string;
  shortHash: string;
}
</script>

<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import { useGitStore } from '../../stores/git';
import { showToast } from '../../composables/useToast';
import { extractCommandErrorCode, extractCommandErrorMessage } from '../../utils/commandError';
import type { GitBranchItem } from '../../types';

const props = defineProps<{
  /** 非空时展示弹窗并决定渲染哪一种表单 */
  mode: GitRefFormMode | null;
  /** 新建分支时的基准分支名称（分离头指针态为空，展示 HEAD） */
  baseBranch?: string | null;
  /** 新建标签时指定的历史提交；为空表示当前 HEAD */
  tagTarget?: GitRefTagTarget | null;
  /** 重命名模式下的目标分支对象（包含 isUnborn 标记） */
  renameTarget?: GitBranchItem | null;
}>();

const emit = defineEmits<{
  (e: 'close'): void;
  (e: 'created-tag'): void;
}>();

const { t } = useI18n();
const git = useGitStore();

const primaryInputRef = ref<HTMLInputElement | null>(null);
const branchName = ref('');
const checkoutAfterCreate = ref(true);
const tagName = ref('');
const tagMessage = ref('');
const effectiveTagTarget = ref<GitRefTagTarget | null>(null);
const renameName = ref('');
const formError = ref('');
const localSubmitting = ref(false);

const isOpen = computed(() => props.mode !== null);

/** 综合本地提交锁与 Store 写操作状态，防止重复提交并在提交中锁定交互 */
const submitting = computed(() => {
  if (localSubmitting.value) return true;
  if (props.mode === 'create-branch') return git.busyAction === 'createBranch';
  if (props.mode === 'create-tag') return git.busyAction === 'createTag';
  if (props.mode === 'rename-branch') {
    return git.busyAction === 'renameBranch' || git.busyAction === 'renameInitialBranch';
  }
  return false;
});

/** 弹窗主标题 */
const modalTitle = computed(() => {
  if (props.mode === 'create-branch') return t('git.createBranchTitle');
  if (props.mode === 'create-tag') return t('git.createTagTitle');
  if (props.mode === 'rename-branch') {
    return props.renameTarget?.isUnborn
      ? t('git.renameInitialBranchTitle')
      : t('git.renameBranchModalTitle');
  }
  return '';
});

/** 新建分支展示的只读基准分支名（分离头指针时兜底显示 HEAD） */
const baseBranchDisplay = computed(() => {
  const name = props.baseBranch?.trim();
  return name ? name : 'HEAD';
});

/** 提交按钮文案（区分提交中状态与各模式语义） */
const submitLabel = computed(() => {
  if (props.mode === 'create-branch') {
    return submitting.value ? t('git.creatingRef') : t('git.createBranchSubmit');
  }
  if (props.mode === 'create-tag') {
    return submitting.value ? t('git.creatingRef') : t('git.createTagSubmit');
  }
  if (props.mode === 'rename-branch') {
    return submitting.value ? t('git.savingRef') : t('git.renameBranchSubmit');
  }
  return '';
});

/** 控制提交按钮是否可用：必填项非空，且重命名时必须与原分支名不同 */
const canSubmit = computed(() => {
  if (submitting.value || !props.mode) return false;
  if (props.mode === 'create-branch') return branchName.value.trim().length > 0;
  if (props.mode === 'create-tag') return tagName.value.trim().length > 0;
  if (props.mode === 'rename-branch') {
    const target = props.renameTarget;
    const next = renameName.value.trim();
    return Boolean(target && next.length > 0 && next !== target.name);
  }
  return false;
});

function clearError() {
  if (formError.value) formError.value = '';
}

function handleClose() {
  if (submitting.value) return;
  emit('close');
}

function resetTagTargetToHead() {
  effectiveTagTarget.value = null;
  clearError();
}

/** 仅在弹窗打开且上层身份配置弹窗未遮挡时响应 Esc 键关闭 */
function onKeydown(e: KeyboardEvent) {
  if (!isOpen.value || submitting.value || git.identityModalOpen || e.repeat) return;
  if (e.key === 'Escape') {
    e.preventDefault();
    handleClose();
  }
}

/** 每次打开或切换模式时重置表单字段并自动聚焦主输入框 */
function hydrateForm(mode: GitRefFormMode) {
  formError.value = '';
  localSubmitting.value = false;
  if (mode === 'create-branch') {
    branchName.value = '';
    checkoutAfterCreate.value = true;
  } else if (mode === 'create-tag') {
    tagName.value = '';
    tagMessage.value = '';
    effectiveTagTarget.value = props.tagTarget ? { ...props.tagTarget } : null;
  } else if (mode === 'rename-branch') {
    renameName.value = props.renameTarget?.name ?? '';
  }
}

watch(
  [() => props.mode, () => props.tagTarget, () => props.renameTarget],
  ([nextMode], [prevMode]) => {
    if (nextMode) {
      hydrateForm(nextMode);
      if (!prevMode) {
        window.addEventListener('keydown', onKeydown);
      }
      nextTick(() => {
        primaryInputRef.value?.focus();
        if (nextMode === 'rename-branch') {
          primaryInputRef.value?.select();
        }
      });
    } else if (prevMode) {
      window.removeEventListener('keydown', onKeydown);
    }
  },
  { immediate: true },
);

// 切换项目目录时自动关闭当前弹窗，避免把旧表单提交到新仓库
watch(
  () => git.workingDir,
  () => {
    if (isOpen.value) {
      emit('close');
    }
  },
);

onBeforeUnmount(() => {
  window.removeEventListener('keydown', onKeydown);
});

async function submitCreateBranch() {
  const name = branchName.value.trim();
  if (!name) return;
  formError.value = '';
  localSubmitting.value = true;
  try {
    const res = await git.createBranch(name, null, checkoutAfterCreate.value);
    showToast(res.message, 'info');
    emit('close');
  } catch (err) {
    formError.value = extractCommandErrorMessage(err);
  } finally {
    localSubmitting.value = false;
  }
}

/** 执行实际的打标签调用；也会作为 GitIdentityModal 保存身份后的续接回调被调用 */
async function executeCreateTag() {
  const name = tagName.value.trim();
  if (!name) return;
  const msg = tagMessage.value.trim() || null;
  formError.value = '';
  localSubmitting.value = true;
  try {
    const res = await git.createTag(name, effectiveTagTarget.value?.hash ?? null, msg);
    showToast(res.message, 'info');
    emit('created-tag');
    emit('close');
  } catch (err) {
    if (msg && extractCommandErrorCode(err) === 'CONFIG_ERROR') {
      const latest = await git.refreshIdentity();
      if (!latest?.configured) {
        git.openIdentityModal('tag', executeCreateTag);
        return;
      }
    }
    formError.value = extractCommandErrorMessage(err);
  } finally {
    localSubmitting.value = false;
  }
}

async function submitCreateTag() {
  const name = tagName.value.trim();
  if (!name) return;
  formError.value = '';
  // 填写了说明会创建附注标签，需要 tagger 身份；未配置时先弹出身份配置窗并在保存后自动续接
  if (tagMessage.value.trim().length > 0) {
    localSubmitting.value = true;
    try {
      const ready = await git.ensureIdentityForAction('tag', executeCreateTag);
      if (!ready) return;
    } finally {
      localSubmitting.value = false;
    }
  }
  await executeCreateTag();
}

async function submitRenameBranch() {
  const target = props.renameTarget;
  const nextName = renameName.value.trim();
  if (!target || !nextName) return;
  if (nextName === target.name) {
    handleClose();
    return;
  }
  formError.value = '';
  localSubmitting.value = true;
  // 若当前日志正按旧分支名筛选，先切换到新名（空仓库则复位）再执行写操作，
  // 避免 runWriteOp 内部 refreshAll() 仍按已不存在的旧分支名查询 git_log；失败时回滚。
  const previousFilter = git.filterBranch;
  const shouldSyncFilter = git.filterBranch === target.name;
  if (shouldSyncFilter) {
    git.filterBranch = target.isUnborn ? null : nextName;
  }
  try {
    const res = target.isUnborn
      ? await git.renameInitialBranch(nextName)
      : await git.renameBranch(target.name, nextName);
    showToast(res.message, 'info');
    emit('close');
  } catch (err) {
    if (shouldSyncFilter) {
      git.filterBranch = previousFilter;
    }
    formError.value = extractCommandErrorMessage(err);
  } finally {
    localSubmitting.value = false;
  }
}

async function handleSubmit() {
  if (!canSubmit.value) return;
  if (props.mode === 'create-branch') {
    await submitCreateBranch();
  } else if (props.mode === 'create-tag') {
    await submitCreateTag();
  } else if (props.mode === 'rename-branch') {
    await submitRenameBranch();
  }
}
</script>

<template>
  <Teleport to="body">
    <div
      v-if="isOpen"
      class="ref-modal-overlay"
      @click.self="handleClose"
    >
      <div
        class="ref-form-modal"
        role="dialog"
        aria-modal="true"
        :aria-label="modalTitle"
        @click.stop
      >
        <header class="modal-header">
          <h3>{{ modalTitle }}</h3>
          <button
            type="button"
            class="modal-close-btn"
            :disabled="submitting"
            :aria-label="t('git.refModalCloseAria')"
            @click="handleClose"
          >
            <svg
              width="14"
              height="14"
              viewBox="0 0 24 24"
              fill="none"
              stroke="currentColor"
              stroke-width="2"
              stroke-linecap="round"
              aria-hidden="true"
            >
              <line x1="18" y1="6" x2="6" y2="18" />
              <line x1="6" y1="6" x2="18" y2="18" />
            </svg>
          </button>
        </header>

        <form class="modal-form" @submit.prevent="handleSubmit">
          <!-- 模式 1：新建本地分支 -->
          <template v-if="mode === 'create-branch'">
            <div class="form-field">
              <label for="git-ref-branch-name" class="form-label">
                {{ t('git.branchNameLabel') }}
              </label>
              <input
                id="git-ref-branch-name"
                ref="primaryInputRef"
                v-model="branchName"
                type="text"
                class="form-input"
                :placeholder="t('git.newBranchPlaceholder')"
                :disabled="submitting"
                autocomplete="off"
                @input="clearError"
              />
            </div>

            <div class="form-field">
              <label class="form-label">{{ t('git.baseBranchLabel') }}</label>
              <div class="form-readonly-value">{{ baseBranchDisplay }}</div>
            </div>

            <label class="form-checkbox">
              <input
                v-model="checkoutAfterCreate"
                type="checkbox"
                :disabled="submitting"
              />
              <span>{{ t('git.checkoutAfterCreate') }}</span>
            </label>
          </template>

          <!-- 模式 2：新建标签（支持当前 HEAD 或指定某条历史提交） -->
          <template v-else-if="mode === 'create-tag'">
            <div class="form-field">
              <label for="git-ref-tag-name" class="form-label">
                {{ t('git.tagNameLabel') }}
              </label>
              <input
                id="git-ref-tag-name"
                ref="primaryInputRef"
                v-model="tagName"
                type="text"
                class="form-input"
                :placeholder="t('git.newTagPlaceholder')"
                :disabled="submitting"
                autocomplete="off"
                @input="clearError"
              />
            </div>

            <div class="form-field">
              <label class="form-label">{{ t('git.tagTargetLabel') }}</label>
              <div class="form-readonly-value readonly-with-action">
                <span class="readonly-text">
                  {{ effectiveTagTarget ? effectiveTagTarget.shortHash : t('git.tagTargetHeadValue') }}
                </span>
                <button
                  v-if="effectiveTagTarget"
                  type="button"
                  class="inline-reset-btn"
                  :disabled="submitting"
                  @click="resetTagTargetToHead"
                >
                  {{ t('git.resetTagTargetHead') }}
                </button>
              </div>
            </div>

            <div class="form-field">
              <label for="git-ref-tag-message" class="form-label">
                {{ t('git.tagMessageLabel') }}
              </label>
              <input
                id="git-ref-tag-message"
                v-model="tagMessage"
                type="text"
                class="form-input"
                :placeholder="t('git.newTagMessagePlaceholder')"
                :disabled="submitting"
                autocomplete="off"
                @input="clearError"
              />
            </div>
          </template>

          <!-- 模式 3：重命名本地分支（兼容未提交初始分支） -->
          <template v-else-if="mode === 'rename-branch' && renameTarget">
            <div class="form-field">
              <label class="form-label">{{ t('git.currentBranchLabel') }}</label>
              <div class="form-readonly-value">{{ renameTarget.name }}</div>
            </div>

            <p v-if="renameTarget.isUnborn" class="form-hint">
              {{ t('git.renameInitialBranchHint') }}
            </p>

            <div class="form-field">
              <label for="git-ref-rename-name" class="form-label">
                {{ t('git.newBranchNameLabel') }}
              </label>
              <input
                id="git-ref-rename-name"
                ref="primaryInputRef"
                v-model="renameName"
                type="text"
                class="form-input"
                :placeholder="
                  renameTarget.isUnborn
                    ? t('git.renameInitialBranchPlaceholder')
                    : t('git.renameBranchPlaceholder')
                "
                :disabled="submitting"
                autocomplete="off"
                @input="clearError"
              />
            </div>
          </template>

          <p v-if="formError" class="form-error" role="alert">
            {{ formError }}
          </p>

          <footer class="modal-footer">
            <button
              type="button"
              class="secondary-btn"
              :disabled="submitting"
              @click="handleClose"
            >
              {{ t('settings.actions.cancel') }}
            </button>
            <button
              type="submit"
              class="primary-btn"
              :disabled="!canSubmit"
            >
              {{ submitLabel }}
            </button>
          </footer>
        </form>
      </div>
    </div>
  </Teleport>
</template>

<style scoped>
/* 遮罩层级设在上下文菜单（1200）之上、GitIdentityModal（10000）之下，便于附注标签缺身份时平滑叠层 */
.ref-modal-overlay {
  position: fixed;
  inset: 0;
  z-index: 9990;
  background: rgba(0, 0, 0, 0.45);
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 16px;
}

.ref-form-modal {
  width: 100%;
  max-width: 440px;
  background: var(--surface-overlay);
  border: 1px solid var(--border-color);
  border-radius: 10px;
  color: var(--text-main);
  box-shadow: 0 12px 32px rgba(0, 0, 0, 0.18);
  overflow: hidden;
}

.modal-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding: 14px 16px;
  border-bottom: 1px solid var(--border-color);
}

.modal-header h3 {
  margin: 0;
  font-size: 0.95rem;
  font-weight: var(--fw-semibold);
}

.modal-close-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 26px;
  height: 26px;
  border: none;
  background: transparent;
  color: var(--text-muted);
  border-radius: 6px;
  cursor: pointer;
}

.modal-close-btn:hover:not(:disabled) {
  background: var(--surface-1);
  color: var(--text-main);
}

.modal-close-btn:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}

.modal-form {
  padding: 16px;
  display: flex;
  flex-direction: column;
  gap: 14px;
}

.form-field {
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.form-label {
  font-size: 0.82rem;
  font-weight: var(--fw-semibold);
  color: var(--text-soft);
}

.form-input {
  height: 34px;
  padding: 0 10px;
  border-radius: 6px;
  border: 1px solid var(--border-color);
  background: var(--bg-panel);
  color: var(--text-main);
  font-size: 0.84rem;
  outline: none;
  transition: border-color 0.15s ease;
}

.form-input:focus {
  border-color: var(--accent-blue);
}

.form-input:disabled {
  opacity: 0.6;
  cursor: not-allowed;
}

.form-readonly-value {
  height: 34px;
  padding: 0 10px;
  display: flex;
  align-items: center;
  border-radius: 6px;
  border: 1px solid var(--border-color);
  background: var(--surface-1);
  color: var(--text-muted);
  font-family: var(--font-mono);
  font-size: 0.82rem;
}

.form-readonly-value.readonly-with-action {
  justify-content: space-between;
  gap: 8px;
}

.readonly-text {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.inline-reset-btn {
  border: none;
  background: transparent;
  color: var(--accent-blue);
  font-family: inherit;
  font-size: 0.78rem;
  font-weight: 500;
  padding: 0;
  cursor: pointer;
  flex-shrink: 0;
}

.inline-reset-btn:hover:not(:disabled) {
  text-decoration: underline;
}

.inline-reset-btn:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}

.form-checkbox {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  font-size: 0.82rem;
  color: var(--text-soft);
  cursor: pointer;
  user-select: none;
}

.form-hint {
  margin: 0;
  font-size: 0.78rem;
  line-height: 1.5;
  color: var(--text-muted);
}

.form-error {
  margin: 0;
  font-size: 0.8rem;
  line-height: 1.45;
  color: var(--accent-red);
}

.modal-footer {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  gap: 8px;
  padding-top: 4px;
}

.secondary-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  height: 32px;
  padding: 0 12px;
  border-radius: 6px;
  border: 1px solid var(--border-color);
  background: var(--bg-panel);
  color: var(--text-soft);
  font-size: 0.82rem;
  font-weight: 500;
  cursor: pointer;
  transition: background 0.15s ease, border-color 0.15s ease, color 0.15s ease;
}

.secondary-btn:hover:not(:disabled) {
  background: var(--surface-1);
  border-color: var(--border-strong);
  color: var(--text-main);
}

.secondary-btn:disabled {
  opacity: 0.5;
  cursor: not-allowed;
}

.primary-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  height: 32px;
  padding: 0 14px;
  border-radius: 6px;
  border: 1px solid var(--btn-primary-bg);
  background: var(--btn-primary-bg);
  color: var(--btn-primary-fg);
  font-size: 0.82rem;
  font-weight: var(--fw-semibold);
  cursor: pointer;
  transition: background 0.15s ease;
}

.primary-btn:hover:not(:disabled) {
  background: var(--btn-primary-bg-hover);
}

.primary-btn:disabled {
  opacity: 0.5;
  cursor: not-allowed;
}
</style>
