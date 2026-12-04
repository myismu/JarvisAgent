<!--
# UserMessageBubble.vue — 单条用户消息气泡与原地编辑组件

负责展示用户消息图片、长文本折叠/展开、无外框幽灵操作栏（复制 / 修改 / 撤回）
以及原地编辑输入框（支持自动增高、图片增删/粘贴/拖拽、Escape 取消与 Ctrl/Cmd+Enter 提交）。

## Key Exports
- `UserMessageBubble`: 单条用户消息展示与原地编辑组件

## Dependencies
- Internal: `@/stores/chat`, `@/composables/usePreferences`, `@/utils/userMessage`, `@/utils/imageAttachment`
- External: `@tauri-apps/plugin-fs`, `vue`, `vue-i18n`

## Constraints
- 保留 `.chat-message.user-message`、`data-msg-id`、`data-user-message-index` 等 DOM 契约以兼容 `MessageRail`
-->
<script setup lang="ts">
import { computed, nextTick, onUnmounted, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import { readFile } from '@tauri-apps/plugin-fs';
import type { ChatViewMessage } from '../../types';
import { useChatStore } from '../../stores/chat';
import { usePreferences } from '../../composables/usePreferences';
import { openImageLightbox } from '../../composables/useImageLightbox';
import { isLongUserText, plainUserText } from '../../utils/userMessage';
import {
  MAX_MESSAGE_IMAGES,
  SUPPORTED_IMAGE_ACCEPT,
  compressImageBytes,
  compressImageFile,
  extractClipboardImages,
  inferImageMime,
  isSupportedImagePath,
} from '../../utils/imageAttachment';

const props = withDefaults(
  defineProps<{
    message: ChatViewMessage;
    index: number;
    isEditing: boolean;
    menuOpen: boolean;
    disabled: boolean;
    rollbackLoading: boolean;
    copyPlainText: (text: string) => Promise<boolean>;
    /** 当前会话模型是否支持视觉输入（默认 true，由 ChatArea 从 chat store 透传） */
    canModelVision?: boolean;
    /** 窗口当前是否处于原生文件拖拽态（用于高亮编辑态图片投放区） */
    isDraggingFile?: boolean;
  }>(),
  {
    canModelVision: true,
    isDraggingFile: false,
  },
);

const emit = defineEmits<{
  (e: 'start-edit', message: ChatViewMessage): void;
  (e: 'cancel-edit'): void;
  (e: 'confirm-edit', message: ChatViewMessage, nextText: string, nextImages: string[]): void;
  (e: 'open-rollback', message: ChatViewMessage, event: MouseEvent): void;
}>();

const { t } = useI18n();
const chat = useChatStore();
const uiPrefs = usePreferences();

const expanded = ref(false);
const copied = ref(false);
let copiedTimer: number | null = null;

const editingText = ref('');
const editingOriginalText = ref('');
const editingImages = ref<string[]>([]);
const editingOriginalImages = ref<string[]>([]);
const imageActionNotice = ref('');
const pendingImageOps = ref(0);
const isLocalDragOver = ref(false);

const editTextareaRef = ref<HTMLTextAreaElement | null>(null);
const fileInputRef = ref<HTMLInputElement | null>(null);

/** 编辑会话代次：每次进入/退出编辑态自增，避免异步图片读取或压缩晚到污染已取消的编辑态 */
let editSessionToken = 0;

const messageText = computed(() =>
  plainUserText(props.message.text ?? props.message.userContent ?? props.message.content ?? ''),
);
const isLong = computed(() => isLongUserText(messageText.value));

/** 当前用于展示与灯箱预览的图片列表（编辑态展示临时副本，展示态展示消息原图） */
const displayedImages = computed<string[]>(() =>
  props.isEditing
    ? editingImages.value
    : Array.isArray(props.message.images)
      ? props.message.images
      : [],
);

const imageProcessing = computed(() => pendingImageOps.value > 0);
const isImageLimitReached = computed(() => editingImages.value.length >= MAX_MESSAGE_IMAGES);
const showEditVisionWarning = computed(
  () => props.isEditing && !props.canModelVision && editingImages.value.length > 0,
);
const isDragTargetActive = computed(
  () => props.isEditing && (props.isDraggingFile || isLocalDragOver.value),
);

const hasImagesChanged = computed(() => {
  if (editingImages.value.length !== editingOriginalImages.value.length) return true;
  return editingImages.value.some((img, idx) => img !== editingOriginalImages.value[idx]);
});

const canConfirmEdit = computed(() => {
  if (imageProcessing.value) return false;
  const trimmed = editingText.value.trim();
  const hasImages = editingImages.value.length > 0;
  if (!trimmed && !hasImages) return false;
  return editingText.value !== editingOriginalText.value || hasImagesChanged.value;
});

function getImageCompressConfig() {
  return {
    maxWidth: uiPrefs.imageMaxWidth,
    maxHeight: uiPrefs.imageMaxHeight,
    quality: uiPrefs.imageQuality,
  };
}

function resizeEditTextarea(el?: HTMLTextAreaElement | null) {
  const target = el ?? editTextareaRef.value;
  if (!target) return;
  target.style.height = 'auto';
  target.style.height = `${Math.min(target.scrollHeight, 360)}px`;
}

function focusEditTextarea() {
  nextTick(() => {
    editTextareaRef.value?.focus();
  });
}

/** 批量压缩并追加前端 File 图片列表（供点击选图、剪贴板粘贴与 HTML5 拖放共用） */
async function addImageFiles(entries: Array<{ file: File; mimeType: string }>) {
  if (!props.isEditing || props.rollbackLoading || entries.length === 0) return;

  const remaining = MAX_MESSAGE_IMAGES - editingImages.value.length;
  if (remaining <= 0) {
    imageActionNotice.value = t('chat.editImageLimitReached', { max: MAX_MESSAGE_IMAGES });
    return;
  }

  const exceeded = entries.length > remaining;
  const targets = entries.slice(0, remaining);
  const token = editSessionToken;
  const compressConfig = getImageCompressConfig();
  pendingImageOps.value += 1;

  try {
    const added: string[] = [];
    let failedCount = 0;
    for (const entry of targets) {
      try {
        const compressed = await compressImageFile(entry.file, entry.mimeType, compressConfig);
        if (compressed.base64) {
          added.push(compressed.base64);
        } else {
          failedCount += 1;
        }
      } catch (err) {
        console.error('压缩编辑态图片失败:', err);
        failedCount += 1;
      }
    }

    if (token !== editSessionToken || !props.isEditing) return;

    const latestRemaining = Math.max(0, MAX_MESSAGE_IMAGES - editingImages.value.length);
    const accepted = added.slice(0, latestRemaining);
    if (accepted.length > 0) {
      editingImages.value = [...editingImages.value, ...accepted];
    }

    if (exceeded || added.length > latestRemaining) {
      imageActionNotice.value = t('chat.editImageLimitReached', { max: MAX_MESSAGE_IMAGES });
    } else if (failedCount > 0) {
      imageActionNotice.value = t('chat.editImageReadFailed');
    } else {
      imageActionNotice.value = '';
    }
    focusEditTextarea();
  } finally {
    pendingImageOps.value = Math.max(0, pendingImageOps.value - 1);
  }
}

/**
 * 承接 Tauri 窗口原生文件拖放事件：仅消费受支持的图片文件路径，
 * 返回 `true` 通知底部输入框本次拖放已被当前编辑气泡接管，避免误加到底部草稿里。
 */
async function handleDroppedImagePaths(paths: string[]): Promise<boolean> {
  if (!props.isEditing || props.rollbackLoading) return false;

  const imagePaths = paths.filter((p) => isSupportedImagePath(p));
  if (imagePaths.length === 0) return false;

  const remaining = MAX_MESSAGE_IMAGES - editingImages.value.length;
  if (remaining <= 0) {
    imageActionNotice.value = t('chat.editImageLimitReached', { max: MAX_MESSAGE_IMAGES });
    return true;
  }

  const exceeded = imagePaths.length > remaining;
  const targets = imagePaths.slice(0, remaining);
  const token = editSessionToken;
  const compressConfig = getImageCompressConfig();
  pendingImageOps.value += 1;

  try {
    const added: string[] = [];
    let failedCount = 0;
    for (const filePath of targets) {
      try {
        const fileData = await readFile(filePath);
        const mimeType = inferImageMime(filePath) ?? 'image/png';
        const compressed = await compressImageBytes(new Uint8Array(fileData), mimeType, compressConfig);
        if (compressed.base64) {
          added.push(compressed.base64);
        } else {
          failedCount += 1;
        }
      } catch (err) {
        console.error('读取拖入编辑态图片失败:', err);
        failedCount += 1;
      }
    }

    if (token !== editSessionToken || !props.isEditing) return true;

    const latestRemaining = Math.max(0, MAX_MESSAGE_IMAGES - editingImages.value.length);
    const accepted = added.slice(0, latestRemaining);
    if (accepted.length > 0) {
      editingImages.value = [...editingImages.value, ...accepted];
    }

    if (exceeded || added.length > latestRemaining) {
      imageActionNotice.value = t('chat.editImageLimitReached', { max: MAX_MESSAGE_IMAGES });
    } else if (failedCount > 0) {
      imageActionNotice.value = t('chat.editImageReadFailed');
    } else {
      imageActionNotice.value = '';
    }
    focusEditTextarea();
  } finally {
    pendingImageOps.value = Math.max(0, pendingImageOps.value - 1);
  }
  return true;
}

function triggerSelectImages() {
  if (props.rollbackLoading || isImageLimitReached.value) return;
  fileInputRef.value?.click();
}

function handleFileInputChange(event: Event) {
  const input = event.target as HTMLInputElement | null;
  const files = input?.files ? Array.from(input.files) : [];
  // 先重置 input.value，确保用户连续两次选择同一张图片时也能正常触发 change
  if (input) input.value = '';
  if (files.length === 0) return;

  const entries: Array<{ file: File; mimeType: string }> = [];
  for (const file of files) {
    const mimeType = file.type.startsWith('image/') ? file.type : inferImageMime(file.name);
    if (mimeType) {
      entries.push({ file, mimeType });
    }
  }
  if (entries.length > 0) {
    void addImageFiles(entries);
  }
}

function handleEditPaste(event: ClipboardEvent) {
  const pastedImages = extractClipboardImages(event.clipboardData);
  if (pastedImages.length === 0) return;

  // 必须在同步事件阶段拦截，防止默认粘贴行为把文件名或空内容写入文本框
  event.preventDefault();
  void addImageFiles(pastedImages);
}

function handleEditDragOver(event: DragEvent) {
  if (!props.isEditing || props.rollbackLoading) return;
  event.preventDefault();
  isLocalDragOver.value = true;
}

function handleEditDragLeave(event: DragEvent) {
  if (!props.isEditing) return;
  const current = event.currentTarget as HTMLElement | null;
  const related = event.relatedTarget as Node | null;
  if (current && related && current.contains(related)) return;
  isLocalDragOver.value = false;
}

function handleEditDrop(event: DragEvent) {
  if (!props.isEditing || props.rollbackLoading) return;
  event.preventDefault();
  isLocalDragOver.value = false;

  const files = event.dataTransfer?.files ? Array.from(event.dataTransfer.files) : [];
  if (files.length === 0) return;

  const entries: Array<{ file: File; mimeType: string }> = [];
  for (const file of files) {
    const mimeType = file.type.startsWith('image/') ? file.type : inferImageMime(file.name);
    if (mimeType) {
      entries.push({ file, mimeType });
    }
  }
  if (entries.length > 0) {
    void addImageFiles(entries);
  }
}

function removeEditingImage(index: number) {
  if (!props.isEditing || props.rollbackLoading) return;
  if (index < 0 || index >= editingImages.value.length) return;
  editingImages.value = [
    ...editingImages.value.slice(0, index),
    ...editingImages.value.slice(index + 1),
  ];
  imageActionNotice.value = '';
  focusEditTextarea();
}

watch(
  () => props.isEditing,
  (editing) => {
    editSessionToken += 1;
    isLocalDragOver.value = false;
    imageActionNotice.value = '';
    if (editing) {
      const original = messageText.value;
      const originalImages = Array.isArray(props.message.images) ? [...props.message.images] : [];
      editingText.value = original;
      editingOriginalText.value = original;
      editingImages.value = [...originalImages];
      editingOriginalImages.value = originalImages;
      chat.registerInlineEditDropHandler(handleDroppedImagePaths);
      nextTick(() => {
        const el = editTextareaRef.value;
        if (!el) return;
        resizeEditTextarea(el);
        el.focus();
        const len = el.value.length;
        el.setSelectionRange(len, len);
      });
    } else {
      chat.unregisterInlineEditDropHandler(handleDroppedImagePaths);
      editingText.value = '';
      editingOriginalText.value = '';
      editingImages.value = [];
      editingOriginalImages.value = [];
    }
  },
  { immediate: true },
);

function openUserImagePreview(clickedIdx: number) {
  const images = displayedImages.value;
  if (images.length === 0) return;
  openImageLightbox(
    images.map((src, idx) => ({
      src,
      alt: `${t('imageLightbox.defaultTitle')} ${idx + 1}`,
      title: images.length > 1 ? `${t('imageLightbox.defaultTitle')} ${idx + 1}` : t('imageLightbox.defaultTitle'),
    })),
    clickedIdx,
  );
}

async function handleCopy() {
  const text = messageText.value;
  if (!text) return;
  const ok = await props.copyPlainText(text);
  if (!ok) return;
  copied.value = true;
  if (copiedTimer !== null) {
    window.clearTimeout(copiedTimer);
  }
  copiedTimer = window.setTimeout(() => {
    copied.value = false;
    copiedTimer = null;
  }, 1500);
}

function handleConfirm() {
  if (props.disabled || !canConfirmEdit.value) return;
  emit('confirm-edit', props.message, editingText.value, [...editingImages.value]);
}

function handleEditKeydown(e: KeyboardEvent) {
  if (e.key === 'Escape') {
    e.preventDefault();
    emit('cancel-edit');
  } else if (e.key === 'Enter' && (e.ctrlKey || e.metaKey)) {
    e.preventDefault();
    handleConfirm();
  }
}

onUnmounted(() => {
  editSessionToken += 1;
  chat.unregisterInlineEditDropHandler(handleDroppedImagePaths);
  if (copiedTimer !== null) {
    window.clearTimeout(copiedTimer);
    copiedTimer = null;
  }
});
</script>

<template>
  <div
    class="chat-message user-message"
    :class="{
      'is-editing-row': isEditing,
      'menu-open': menuOpen,
    }"
    :data-msg-id="message.id"
  >
    <div
      class="message-content"
      :class="{
        'is-editing': isEditing,
        'is-drag-target': isDragTargetActive,
      }"
      :data-user-message-index="index"
      :data-message-id="message.messageId"
      :data-rollback-checkpoint-id="message.rollbackCheckpointId || ''"
      :data-rollback-mode="message.rollbackMode || 'session'"
      @dragover="handleEditDragOver"
      @dragleave="handleEditDragLeave"
      @drop="handleEditDrop"
    >
      <!-- 图片展示与编辑区 -->
      <div
        v-if="displayedImages.length > 0"
        class="user-images"
        :class="{ 'is-editing-images': isEditing }"
      >
        <template v-if="isEditing">
          <div
            v-for="(img, imgIdx) in editingImages"
            :key="`edit-img-${imgIdx}`"
            class="user-edit-image-card"
          >
            <img
              :src="img"
              class="user-image user-edit-image"
              :alt="t('imageLightbox.defaultTitle')"
              :title="t('imageLightbox.clickToPreview')"
              @click.stop="openUserImagePreview(imgIdx)"
            />
            <button
              type="button"
              class="user-edit-image-remove"
              :disabled="rollbackLoading"
              :title="t('chat.editRemoveImage')"
              :aria-label="t('chat.editRemoveImage')"
              @click.stop="removeEditingImage(imgIdx)"
            >
              <svg
                viewBox="0 0 24 24"
                width="10"
                height="10"
                fill="none"
                stroke="currentColor"
                stroke-width="2.5"
                stroke-linecap="round"
                stroke-linejoin="round"
                aria-hidden="true"
              >
                <line x1="18" y1="6" x2="6" y2="18" />
                <line x1="6" y1="6" x2="18" y2="18" />
              </svg>
            </button>
          </div>
        </template>
        <template v-else>
          <img
            v-for="(img, imgIdx) in displayedImages"
            :key="`img-${imgIdx}`"
            :src="img"
            class="user-image"
            :alt="t('imageLightbox.defaultTitle')"
            :title="t('imageLightbox.clickToPreview')"
            @click.stop="openUserImagePreview(imgIdx)"
          />
        </template>
      </div>
      <!-- 原地编辑态 -->
      <template v-if="isEditing">
        <div v-if="showEditVisionWarning" class="user-edit-notice is-warning">
          <svg
            viewBox="0 0 24 24"
            width="13"
            height="13"
            stroke="currentColor"
            stroke-width="2"
            fill="none"
            stroke-linecap="round"
            stroke-linejoin="round"
            aria-hidden="true"
          >
            <path d="M10.29 3.86L1.82 18a2 2 0 0 0 1.71 3h16.94a2 2 0 0 0 1.71-3L13.71 3.86a2 2 0 0 0-3.42 0z" />
            <line x1="12" y1="9" x2="12" y2="13" />
            <line x1="12" y1="17" x2="12.01" y2="17" />
          </svg>
          <span>{{ t('input.visionWarning') }}</span>
        </div>
        <div v-if="imageActionNotice" class="user-edit-notice">
          <span>{{ imageActionNotice }}</span>
        </div>
        <textarea
          :ref="(el) => { if (el) editTextareaRef = el as HTMLTextAreaElement; }"
          v-model="editingText"
          class="user-edit-textarea"
          rows="1"
          :disabled="rollbackLoading"
          @input="resizeEditTextarea()"
          @keydown="handleEditKeydown"
          @paste="handleEditPaste"
        />
        <input
          ref="fileInputRef"
          type="file"
          class="user-edit-file-input"
          :accept="SUPPORTED_IMAGE_ACCEPT"
          multiple
          tabindex="-1"
          aria-hidden="true"
          @change="handleFileInputChange"
        />
        <div class="user-edit-footer">
          <div class="user-edit-footer-left">
            <button
              type="button"
              class="user-edit-add-image-btn"
              :disabled="rollbackLoading || isImageLimitReached"
              :title="isImageLimitReached ? t('chat.editImageLimitReached', { max: MAX_MESSAGE_IMAGES }) : t('chat.editAddImage')"
              :aria-label="t('chat.editAddImage')"
              @click="triggerSelectImages"
            >
              <svg
                viewBox="0 0 24 24"
                width="15"
                height="15"
                fill="none"
                stroke="currentColor"
                stroke-width="1.8"
                stroke-linecap="round"
                stroke-linejoin="round"
                aria-hidden="true"
              >
                <rect x="3" y="3" width="18" height="18" rx="2" ry="2" />
                <circle cx="8.5" cy="8.5" r="1.5" />
                <polyline points="21 15 16 10 5 21" />
              </svg>
            </button>
            <span class="user-edit-hint">{{ t('chat.editHint') }}</span>
          </div>
          <div class="user-edit-buttons">
            <button
              type="button"
              class="user-edit-btn cancel"
              :disabled="rollbackLoading"
              @click="emit('cancel-edit')"
            >
              {{ t('common.cancel') }}
            </button>
            <button
              type="button"
              class="user-edit-btn confirm"
              :disabled="disabled || !canConfirmEdit"
              @click="handleConfirm"
            >
              {{ rollbackLoading || imageProcessing ? t('common.processing') : t('chat.editConfirm') }}
            </button>
          </div>
        </div>
      </template>
      <!-- 正常展示态 -->
      <template v-else>
        <div class="user-text" :class="{ collapsed: isLong && !expanded }">
          {{ messageText }}
        </div>
        <button
          v-if="isLong"
          class="user-msg-toggle"
          @click="expanded = !expanded"
        >
          {{ expanded ? t('chat.collapse') : t('chat.expandAll') }}
        </button>
      </template>
    </div>
    <!-- 气泡下方右侧：无外框纯幽灵图标操作栏（复制 / 修改 / 撤回） -->
    <div v-if="!isEditing" class="user-msg-actions">
      <button
        type="button"
        class="user-action-btn"
        :class="{ 'is-copied': copied }"
        :title="copied ? t('chat.copied') : t('chat.copyMessage')"
        :aria-label="copied ? t('chat.copied') : t('chat.copyMessage')"
        @click.stop="handleCopy"
      >
        <svg
          v-if="copied"
          viewBox="0 0 24 24"
          width="14"
          height="14"
          fill="none"
          stroke="currentColor"
          stroke-width="2"
          stroke-linecap="round"
          stroke-linejoin="round"
          aria-hidden="true"
        >
          <polyline points="20 6 9 17 4 12" />
        </svg>
        <svg
          v-else
          viewBox="0 0 24 24"
          width="14"
          height="14"
          fill="none"
          stroke="currentColor"
          stroke-width="1.75"
          stroke-linecap="round"
          stroke-linejoin="round"
          aria-hidden="true"
        >
          <rect x="9" y="9" width="13" height="13" rx="2" ry="2" />
          <path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1" />
        </svg>
      </button>
      <button
        v-if="message.rollbackCheckpointId || message.messageId"
        type="button"
        class="user-action-btn"
        :disabled="disabled"
        :title="t('chat.editMessage')"
        :aria-label="t('chat.editMessage')"
        @click.stop="emit('start-edit', message)"
      >
        <svg
          viewBox="0 0 24 24"
          width="14"
          height="14"
          fill="none"
          stroke="currentColor"
          stroke-width="1.75"
          stroke-linecap="round"
          stroke-linejoin="round"
          aria-hidden="true"
        >
          <path d="M12 20h9" />
          <path d="M16.5 3.5a2.121 2.121 0 0 1 3 3L7 19l-4 1 1-4L16.5 3.5z" />
        </svg>
      </button>
      <button
        v-if="message.rollbackCheckpointId || message.messageId"
        type="button"
        class="user-action-btn rollback-trigger"
        :data-cp-id="message.rollbackCheckpointId || ''"
        :disabled="disabled"
        :title="t('rollback.trigger')"
        :aria-label="t('rollback.trigger')"
        @click.stop="emit('open-rollback', message, $event)"
      >
        <svg
          viewBox="0 0 24 24"
          width="14"
          height="14"
          fill="none"
          stroke="currentColor"
          stroke-width="1.75"
          stroke-linecap="round"
          stroke-linejoin="round"
          aria-hidden="true"
        >
          <path d="M9 14 4 9l5-5" />
          <path d="M4 9h10.5a5.5 5.5 0 0 1 5.5 5.5V20" />
        </svg>
      </button>
    </div>
  </div>
</template>

<style scoped>
.user-images.is-editing-images {
  gap: 8px;
  margin-bottom: 10px;
}

.user-edit-image-card {
  position: relative;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  border-radius: 8px;
  overflow: visible;
}

.user-edit-image {
  max-width: 140px;
  max-height: 140px;
  display: block;
}

.user-edit-image-remove {
  position: absolute;
  top: -6px;
  right: -6px;
  width: 20px;
  height: 20px;
  padding: 0;
  border-radius: 999px;
  border: 1px solid rgba(255, 255, 255, 0.25);
  background: rgba(24, 24, 27, 0.78);
  color: #ffffff;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  box-shadow: 0 1px 4px rgba(0, 0, 0, 0.22);
  transition: background 0.14s ease, transform 0.14s ease, opacity 0.14s ease;
}

.user-edit-image-remove:hover:not(:disabled) {
  background: var(--accent-red, #dc2626);
  transform: scale(1.06);
}

.user-edit-image-remove:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}

.user-edit-notice {
  display: flex;
  align-items: center;
  gap: 6px;
  margin-bottom: 8px;
  padding: 5px 9px;
  border-radius: 6px;
  font-size: 0.76rem;
  line-height: 1.4;
  color: var(--text-muted);
  background: color-mix(in srgb, var(--text-main) 5%, transparent);
}

.user-edit-notice.is-warning {
  color: var(--accent-amber, #d97706);
  background: color-mix(in srgb, var(--accent-amber, #d97706) 10%, transparent);
}

.user-edit-file-input {
  display: none;
}

.user-edit-textarea {
  width: 100%;
  min-height: 44px;
  max-height: 360px;
  padding: 0;
  margin: 0;
  border: none;
  outline: none;
  resize: none;
  background: transparent;
  color: var(--text-main);
  font-family: inherit;
  font-size: 0.95rem;
  line-height: 1.6;
  letter-spacing: 0.01em;
  overflow-y: auto;
}

.user-edit-footer {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  margin-top: 10px;
  padding-top: 8px;
  border-top: 1px solid color-mix(in srgb, var(--text-main) 8%, transparent);
}

.user-edit-footer-left {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}

.user-edit-add-image-btn {
  width: 28px;
  height: 28px;
  padding: 0;
  border-radius: 6px;
  border: 1px solid transparent;
  background: transparent;
  color: var(--text-muted);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  flex-shrink: 0;
  transition: background 0.14s ease, color 0.14s ease, border-color 0.14s ease, opacity 0.14s ease;
}

.user-edit-add-image-btn:hover:not(:disabled) {
  background: color-mix(in srgb, var(--text-main) 7%, transparent);
  color: var(--text-main);
}

.user-edit-add-image-btn:disabled {
  opacity: 0.4;
  cursor: not-allowed;
}

.user-edit-hint {
  font-size: 0.75rem;
  color: var(--text-muted);
  user-select: none;
}

.user-edit-buttons {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  flex-shrink: 0;
}

.user-edit-btn {
  padding: 5px 12px;
  border-radius: 6px;
  font-size: 0.82rem;
  font-weight: 600;
  cursor: pointer;
  border: 1px solid transparent;
  transition: background 0.15s ease, color 0.15s ease, opacity 0.15s ease;
}

.user-edit-btn.cancel {
  background: transparent;
  color: var(--text-muted);
  border-color: var(--glass-border-subtle);
}

.user-edit-btn.cancel:hover:not(:disabled) {
  background: color-mix(in srgb, var(--text-main) 7%, transparent);
  color: var(--text-main);
}

.user-edit-btn.confirm {
  background: var(--btn-primary-bg);
  color: var(--btn-primary-fg);
}

.user-edit-btn.confirm:hover:not(:disabled) {
  background: var(--btn-primary-bg-hover);
}

.user-edit-btn:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}
</style>
