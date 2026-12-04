<!--
# TerminalInput.vue — 主输入区

消息输入、附件管理、工作模式与审批模式切换、发送/停止按钮。

## Key Exports
- 默认导出组件：会话输入栏

## Constraints
- 停止按钮为中性色（中断非破坏性操作）；模式圆点统一中性灰
-->
<script setup lang="ts">
import { computed, ref, onMounted, nextTick, onUnmounted, onBeforeUnmount, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { useSessionStore } from '../../stores/session';
import { useChatStore } from '../../stores/chat';
import { usePreferences, prefsReady } from '../../composables/usePreferences';
import { useTurnMetrics } from '../../composables/input/useTurnMetrics';
import { useMediaAttachments, type MediaFile } from '../../composables/input/useMediaAttachments';
import { openImageLightbox, type LightboxImageItem } from '../../composables/useImageLightbox';
import { useProfileSwitcher } from '../../composables/input/useProfileSwitcher';
import { useSessionControlModes } from '../../composables/input/useSessionControlModes';
import { useActiveProfileBalance } from '../../composables/useProviderBalance';
import type { UnlistenFn } from '@tauri-apps/api/event';
import { listenTyped } from '../../api';
import ConfirmModal from '../common/ConfirmModal.vue';
import BalanceBadgeTooltip from './BalanceBadgeTooltip.vue';
import CacheHitTooltip from './CacheHitTooltip.vue';
import McpPromptPickerModal from './McpPromptPickerModal.vue';
import ModelSelectorMenu from './ModelSelectorMenu.vue';
import type { SettingsTabId } from '../settings/SettingsPanel.vue';
import type { AgentApprovalMode, AgentUserMode, AgentWorkMode } from '../../types';

const emit = defineEmits<{
  (e: 'open-settings', tab?: SettingsTabId): void;
}>();

const { t } = useI18n();
const session = useSessionStore();
const chat = useChatStore();
const uiPrefs = usePreferences();

const userInput = ref("");
const isDragging = ref(false);
const inputRef = ref<HTMLTextAreaElement | null>(null);
const showMcpPromptPicker = ref(false);

const insertMcpPromptDraft = (text: string) => {
  userInput.value = userInput.value.trim()
    ? `${userInput.value}\n\n${text}`
    : text;
  nextTick(() => {
    adjustHeight();
    inputRef.value?.focus();
  });
};

/** 构造输入框待发送图片卡片的附加元信息（提取压缩前后尺寸与估算 token，跳过首行文件名） */
const buildMediaLightboxMeta = (media: MediaFile): string => {
  const lines = mediaTooltip(media).split('\n').slice(1).filter(Boolean);
  return lines.join(' · ');
};

/** 点击输入框图片附件时打开全局灯箱，带上全部待发送图片以支持左右切换 */
const openMediaPreview = (clickedIndex: number) => {
  const clicked = mediaFiles.value[clickedIndex];
  if (!clicked || clicked.type !== 'image' || !clicked.url) return;
  const gallery: LightboxImageItem[] = [];
  let targetGalleryIdx = 0;
  mediaFiles.value.forEach((item, idx) => {
    if (item.type !== 'image' || !item.url) return;
    if (idx === clickedIndex) {
      targetGalleryIdx = gallery.length;
    }
    const fileName = item.path.split(/[/\\]/).pop() || item.path;
    gallery.push({
      src: item.url,
      alt: fileName,
      title: fileName,
      meta: buildMediaLightboxMeta(item),
    });
  });
  openImageLightbox(gallery, targetGalleryIdx);
};

const isRunning = computed(
  () => session.getSessionView(session.activeSessionId).status === 'RUNNING',
);
const isStopping = computed(() => session.getSessionView(session.activeSessionId).stopping);
const showInterruptedResumeHint = computed(() => {
  const view = session.currentSessionView;
  return !isRunning.value && (view.status === "INTERRUPTED" || Boolean(view.resumableRunId));
});

const adjustHeight = () => {
  const el = inputRef.value;
  if (!el) return;
  el.style.height = 'auto';
  const newHeight = Math.min(el.scrollHeight, 200);
  el.style.height = `${newHeight}px`;
};

const handleInput = () => {
  adjustHeight();
};

// ── 概览栏指标（上下文占用、缓存命中、轮/步、吞吐量） ──
const {
  CONTEXT_RING_CIRCUMFERENCE,
  sessionTokenTotal,
  usageBreakdown,
  contextTokens,
  contextUsageLabel,
  contextRingDash,
  cacheUsage,
  currentOutputTokens,
  barCacheUsage,
  turnProgressLabel,
  throughputLabel,
  showCacheTip,
  showContextTip,
  openContextPanel,
} = useTurnMetrics();

// ── 预设切换、模型能力探测与深度思考联动 ──
const {
  appConfig,
  agentModel,
  showProfileMenu,
  showProfileCacheWarning,
  pendingProfileId,
  retiredSwitchNotice,
  retiredSwitchMessage,
  isThinkingForced,
  canModelThink,
  canModelVision,
  activeProfileBadge,
  hoveredProfile,
  hoveredProfileId,
  hoveredContextWindowOptions,
  hoveredContextWindowLabel,
  hoveredThinkingEffortValues,
  isHoveredActiveProfile,
  hasHoveredSubmenuContent,
  getProfileRowMeta,
  isHoveredContextActive,
  isHoveredEffortActive,
  onProfileItemEnter,
  cancelSubmenuClose,
  scheduleSubmenuClose,
  selectHoveredContextWindow,
  selectHoveredThinkingEffort,
  isThinkingActive,
  thinkingSaving,
  thinkingToggleDisabled,
  thinkingLocked,
  toggleThinking,
  loadConfig,
  switchProfile,
  confirmSwitchProfile,
  openProfileMenuLayout,
} = useProfileSwitcher();

// 将当前模型视觉能力同步给全局 chat store，供消息原地编辑共用而无需重复探测
watch(canModelVision, (vision) => {
  chat.canModelVision = vision;
}, { immediate: true });

// ── 当前激活模型预设的官方平台余额（受全局开关与单预设开关双重控制） ──
const activeProfile = computed(
  () => appConfig.value?.profiles.find((p) => p.id === appConfig.value?.activeProfileId) ?? null,
);
const globalBalanceEnabled = computed(() => uiPrefs.showProviderBalance);
const {
  snapshot: activeBalanceSnapshot,
  loading: activeBalanceLoading,
  shouldShowInBar: shouldShowBalanceInBar,
  balanceLevel: activeBalanceLevel,
  primaryBalanceText: activeBalanceText,
  refreshBalance: refreshActiveBalance,
} = useActiveProfileBalance({
  activeProfile,
  globalEnabled: globalBalanceEnabled,
  isRunning,
});
const showBalanceTip = ref(false);

/** 遥测条是否有任意可见内容（上下文/token 统计或当前激活预设余额）；槽位本身常驻固定高度以防输入框上下跳动 */
const hasTokenBarContent = computed(
  () => contextTokens.value > 0 || sessionTokenTotal.value > 0 || shouldShowBalanceInBar.value,
);

const handleToggleProfileMenu = () => {
  showWorkModeMenu.value = false;
  showOptionsMenu.value = false;
  showProfileMenu.value = !showProfileMenu.value;
  if (showProfileMenu.value) {
    void openProfileMenuLayout();
  }
};

const handleOpenPresetsFromModelMenu = () => {
  showProfileMenu.value = false;
  emit('open-settings', 'presets');
};

// ── 未发送草稿键（文本与媒体附件共用同一套按会话隔离口径） ──
const NEW_SESSION_DRAFT_KEY = '__new__';
const draftKeyOf = (sessionId: string | null) => sessionId || NEW_SESSION_DRAFT_KEY;
const currentDraftKey = computed(() => draftKeyOf(session.activeSessionId));

// ── 图片/媒体附件与压缩管线（按会话分桶 + 独立本地磁盘草稿持久化） ──
const {
  mediaFiles,
  showVisionWarning,
  mediaTooltip,
  processDroppedFiles,
  handlePaste,
  removeMediaFile,
  evictDraftBucket,
  takeSubmittedMedia,
  commitSubmittedMedia,
  restoreSubmittedMedia,
  appendRecalledImages,
  hideVisionWarning,
} = useMediaAttachments({
  draftKey: currentDraftKey,
  canModelVision,
  userInput,
  inputRef,
  adjustHeight,
});

// ── 工作模式、权限档位、只读保护与压缩状态 ──
const {
  isCompacting,
  applyCompactingStatus,
  syncCompactingStatus,
  showWorkModeMenu,
  showApprovalMenu,
  showOptionsMenu,
  currentWorkMode,
  currentApprovalMode,
  agentReadOnly,
  workModeWarning,
  approvalModeOptions,
  toggleReadOnly,
  applyApprovalMode,
  applyWorkMode,
  syncPermissionFromSession,
  hideWorkModeWarning,
} = useSessionControlModes();

// ── 未发送文字草稿：按会话隔离 ──
function restoreDraftForCurrentSession() {
  if (userInput.value) return;
  userInput.value = uiPrefs.getInputDraft(draftKeyOf(session.activeSessionId));
  nextTick(() => {
    adjustHeight();
  });
}

watch(prefsReady, (ready) => {
  if (ready) restoreDraftForCurrentSession();
}, { immediate: true });

watch(() => session.activeSessionId, (next, prev) => {
  uiPrefs.setInputDraft(draftKeyOf(prev), userInput.value);
  userInput.value = uiPrefs.getInputDraft(draftKeyOf(next));
  // 媒体附件已由 useMediaAttachments 按会话分桶并独立持久化，切换会话不再清空
  nextTick(() => {
    adjustHeight();
  });
});

// 欢迎页快捷指令 / Git 审查与自动化联动：一次性草稿，填入后清空并聚焦
watch(() => session.inputDraft, (draft) => {
  if (!draft) return;
  userInput.value = draft;
  session.inputDraft = null;
  nextTick(() => {
    inputRef.value?.focus();
    handleInput();
  });
}, { immediate: true });

watch(() => chat.recalledDraft, (draft) => {
  if (!draft) return;
  const targetKey = currentDraftKey.value;
  if (draft.text) {
    userInput.value = draft.text;
    uiPrefs.setInputDraft(targetKey, userInput.value);
  }
  if (draft.images.length > 0) {
    appendRecalledImages(targetKey, draft.images);
  }
  chat.recalledDraft = null;
  nextTick(() => {
    inputRef.value?.focus();
    adjustHeight();
  });
});

const closeMenuOnOutsideClick = (e: MouseEvent) => {
  const target = e.target as HTMLElement;
  if (!target.closest('.profile-selector')) showProfileMenu.value = false;
  if (!target.closest('.work-mode-selector')) showWorkModeMenu.value = false;
  if (!target.closest('.approval-selector')) showApprovalMenu.value = false;
  if (!target.closest('.options-selector')) showOptionsMenu.value = false;
};

const closeMenuOnEscape = (e: KeyboardEvent) => {
  if (e.key !== 'Escape') return;
  if (showWorkModeMenu.value) showWorkModeMenu.value = false;
  if (showOptionsMenu.value) showOptionsMenu.value = false;
};

let unlistenDragDrop: (() => void) | null = null;
let unlistenConfig: UnlistenFn | null = null;
let unlistenWorkMode: UnlistenFn | null = null;
let unlistenApprovalMode: UnlistenFn | null = null;
let unlistenCompacting: UnlistenFn | null = null;
let unlistenSessionCompacted: UnlistenFn | null = null;
let unlistenActiveSessionChanged: UnlistenFn | null = null;

// 将输入区实际高度写入根级 CSS 变量 `--input-area-height`，供消息列表底部留白与回底按钮对齐
const inputAreaRef = ref<HTMLElement | null>(null);
let inputAreaObserver: ResizeObserver | null = null;

const syncInputAreaHeight = () => {
  const host = inputAreaRef.value?.closest('.floating-terminal-container') as HTMLElement | null;
  if (!host) return;
  const height = Math.round(host.getBoundingClientRect().height);
  if (height > 0) {
    document.documentElement.style.setProperty('--input-area-height', `${height}px`);
  }
};

onMounted(async () => {
  await loadConfig();
  await syncPermissionFromSession();

  unlistenConfig = await listenTyped('config-updated', () => {
    void loadConfig();
  });
  unlistenWorkMode = await listenTyped('agent-work-mode-changed', (event) => {
    currentWorkMode.value = event.payload.to as AgentWorkMode;
  });
  unlistenApprovalMode = await listenTyped('approval-mode-changed', (event) => {
    currentApprovalMode.value = event.payload.mode as AgentApprovalMode;
  });
  unlistenCompacting = await listenTyped('bg-compacting-changed', (event) => {
    if (event.payload?.sessionId) {
      applyCompactingStatus(event.payload.sessionId, event.payload.compacting);
    }
  });
  unlistenSessionCompacted = await listenTyped('session-compacted', (event) => {
    if (event.payload?.sessionId) {
      applyCompactingStatus(event.payload.sessionId, false);
    }
  });
  // 会话被归档或彻底删除时释放其前端媒体预览内存桶（归档仍保留磁盘草稿，恢复会话时无损找回）
  unlistenActiveSessionChanged = await listenTyped('active-session-changed', (event) => {
    const deletedId = event.payload?.deletedSessionId;
    if (deletedId) {
      evictDraftBucket(deletedId);
    }
  });
  if (session.activeSessionId) {
    await syncCompactingStatus(session.activeSessionId);
  }

  document.addEventListener('click', closeMenuOnOutsideClick);
  window.addEventListener('keydown', closeMenuOnEscape);

  const appWindow = getCurrentWindow();
  unlistenDragDrop = await appWindow.onDragDropEvent((event) => {
    if (event.payload.type === 'enter') {
      isDragging.value = true;
      chat.isWindowDragging = true;
      document.body.classList.add('dragging-active');
    } else if (event.payload.type === 'leave' || event.payload.type === 'drop') {
      isDragging.value = false;
      chat.isWindowDragging = false;
      document.body.classList.remove('dragging-active');
    }
    if (event.payload.type === 'drop' && event.payload.paths.length > 0) {
      const droppedPaths = event.payload.paths;
      // 若当前有用户消息正在原地编辑，优先让编辑气泡承接图片拖放，避免误落入底部输入框
      void chat.dispatchInlineEditDrop(droppedPaths).then((handled) => {
        if (!handled) {
          void processDroppedFiles(droppedPaths);
        }
      });
    }
  });
});

onMounted(() => {
  const host = inputAreaRef.value?.closest('.floating-terminal-container') as HTMLElement | null;
  syncInputAreaHeight();
  if (!host || typeof ResizeObserver === 'undefined') return;
  inputAreaObserver = new ResizeObserver(syncInputAreaHeight);
  inputAreaObserver.observe(host);
});

onUnmounted(() => {
  chat.isWindowDragging = false;
  if (unlistenDragDrop) unlistenDragDrop();
  if (unlistenConfig) unlistenConfig();
  if (unlistenWorkMode) unlistenWorkMode();
  if (unlistenApprovalMode) unlistenApprovalMode();
  if (unlistenCompacting) unlistenCompacting();
  if (unlistenSessionCompacted) unlistenSessionCompacted();
  if (unlistenActiveSessionChanged) unlistenActiveSessionChanged();
});

onBeforeUnmount(() => {
  document.removeEventListener('click', closeMenuOnOutsideClick);
  window.removeEventListener('keydown', closeMenuOnEscape);
  inputAreaObserver?.disconnect();
  inputAreaObserver = null;
  document.documentElement.style.removeProperty('--input-area-height');
});

const handleKeydown = (e: KeyboardEvent) => {
  if (e.key === 'Enter' && !e.shiftKey) {
    e.preventDefault();
    if (!isRunning.value && !isCompacting.value) {
      handleSubmit();
    }
  }
};

const handleSubmit = () => {
  const msg = userInput.value.trim();
  if (msg || mediaFiles.value.length > 0) {
    const submittedDraftKey = draftKeyOf(session.activeSessionId);
    const imageBase64List = mediaFiles.value
      .filter((m) => m.type === 'image' && m.base64)
      .map((m) => m.base64);
    const submittedMediaFiles = takeSubmittedMedia(submittedDraftKey);
    const sendPromise = chat.sendToJarvis(msg, null, imageBase64List);
    userInput.value = '';
    uiPrefs.setInputDraft(submittedDraftKey, '');
    showVisionWarning.value = false;
    void sendPromise.then((outcome) => {
      const retryDraft = outcome?.retryDraft;
      if (retryDraft) {
        const retrySessionId = retryDraft.sessionId;
        const retryDraftKey = draftKeyOf(retrySessionId);
        // 无论用户此时是否停留在原会话，均将未发送成功的图片无损回填到目标会话分桶与磁盘缓存
        restoreSubmittedMedia(retryDraftKey, submittedDraftKey, submittedMediaFiles);
        if (retrySessionId === session.activeSessionId) {
          userInput.value = userInput.value
            ? `${retryDraft.text}\n\n${userInput.value}`
            : retryDraft.text;
          uiPrefs.setInputDraft(retryDraftKey, userInput.value);
          nextTick(() => {
            inputRef.value?.focus();
            adjustHeight();
          });
          return;
        }
        uiPrefs.setInputDraft(retryDraftKey, retryDraft.text);
        return;
      }
      // 后端已受理本次发送，安全释放预览内存并清理对应磁盘草稿
      commitSubmittedMedia(submittedDraftKey, submittedMediaFiles);
    });
    nextTick(() => {
      adjustHeight();
    });
  }
};

const handleCancel = async () => {
  if (isStopping.value) return;
  await chat.cancelJarvis(session.activeSessionId ?? undefined);
};

const handleRecallEdit = async () => {
  const recalled = await chat.recallAndEdit();
  if (!recalled) return;
  const targetKey = currentDraftKey.value;
  if (recalled.text) {
    userInput.value = recalled.text;
    uiPrefs.setInputDraft(targetKey, userInput.value);
  }
  if (recalled.images.length > 0) {
    appendRecalledImages(targetKey, recalled.images);
  }
  nextTick(() => {
    inputRef.value?.focus();
    adjustHeight();
  });
};
</script>

<template>
  <div class="chat-input-container" ref="inputAreaRef">
    <div class="chat-input-wrapper">
      
      <div v-if="chat.showRecallEdit" class="recall-edit-bar">
        <svg viewBox="0 0 24 24" width="14" height="14" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round">
          <polyline points="1 4 1 10 7 10"></polyline>
          <path d="M3.51 15a9 9 0 1 0 2.13-9.36L1 10"></path>
        </svg>
        <span>{{ t('input.recallHint') }}</span>
        <button class="recall-edit-btn" @click="handleRecallEdit">{{ t('input.recallEdit') }}</button>
        <button class="recall-dismiss-btn" @click="chat.dismissRecallEdit" :aria-label="t('common.close')">
          <svg viewBox="0 0 24 24" width="12" height="12" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <line x1="18" y1="6" x2="6" y2="18"></line>
            <line x1="6" y1="6" x2="18" y2="18"></line>
          </svg>
        </button>
      </div>

      <div v-if="showInterruptedResumeHint" class="resume-run-bar">
        <svg viewBox="0 0 24 24" width="14" height="14" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round">
          <path d="M3 12a9 9 0 0 1 15.5-6.2"></path>
          <polyline points="18 2 18 6 14 6"></polyline>
          <path d="M21 12a9 9 0 0 1-15.5 6.2"></path>
          <polyline points="6 22 6 18 10 18"></polyline>
        </svg>
        <span>{{ t('input.resumeHint') }}</span>
      </div>

      <div v-if="mediaFiles.length > 0" class="media-preview-container">
        <div
          v-for="(media, index) in mediaFiles"
          :key="index"
          class="media-preview-item"
          :class="{ 'is-previewable': media.type === 'image' && Boolean(media.url) }"
          :title="media.type === 'image' && media.url ? `${mediaTooltip(media)}\n${t('imageLightbox.clickToPreview')}` : mediaTooltip(media)"
          @click="openMediaPreview(index)"
        >
          <template v-if="media.type === 'image' && media.url">
            <img :src="media.url" class="media-thumbnail" :alt="media.path.split(/[/\\]/).pop() || 'preview'" />
          </template>
          <template v-else>
            <div class="media-icon">
              <svg v-if="media.type === 'image'" viewBox="0 0 24 24" width="24" height="24" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round">
                <rect x="3" y="3" width="18" height="18" rx="2" ry="2"></rect>
                <circle cx="8.5" cy="8.5" r="1.5"></circle>
                <polyline points="21 15 16 10 5 21"></polyline>
              </svg>
              <svg v-else viewBox="0 0 24 24" width="24" height="24" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round">
                <polygon points="23 7 16 12 23 17 23 7"></polygon>
                <rect x="1" y="5" width="15" height="14" rx="2" ry="2"></rect>
              </svg>
            </div>
          </template>
          <span class="media-name" :title="mediaTooltip(media)">{{ media.path.split(/[/\\]/).pop() }}</span>
          <button class="remove-media-btn" @click.stop="removeMediaFile(index)" :title="t('input.remove')" :aria-label="t('input.remove')">
            <svg viewBox="0 0 24 24" width="10" height="10" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <line x1="18" y1="6" x2="6" y2="18"></line>
              <line x1="6" y1="6" x2="18" y2="18"></line>
            </svg>
          </button>
        </div>
      </div>

      <div v-if="showVisionWarning" class="vision-warning">
        <svg viewBox="0 0 24 24" width="14" height="14" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round">
          <path d="M10.29 3.86L1.82 18a2 2 0 0 0 1.71 3h16.94a2 2 0 0 0 1.71-3L13.71 3.86a2 2 0 0 0-3.42 0z"></path>
          <line x1="12" y1="9" x2="12" y2="13"></line>
          <line x1="12" y1="17" x2="12.01" y2="17"></line>
        </svg>
        <span>{{ t('input.visionWarning') }}</span>
        <button class="warning-close-btn" @click="hideVisionWarning" :aria-label="t('common.close')">
          <svg viewBox="0 0 24 24" width="12" height="12" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <line x1="18" y1="6" x2="6" y2="18"></line>
            <line x1="6" y1="6" x2="18" y2="18"></line>
          </svg>
        </button>
      </div>

      <div v-if="workModeWarning" class="vision-warning">
        <svg viewBox="0 0 24 24" width="14" height="14" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round">
          <path d="M10.29 3.86L1.82 18a2 2 0 0 0 1.71 3h16.94a2 2 0 0 0 1.71-3L13.71 3.86a2 2 0 0 0-3.42 0z"></path>
          <line x1="12" y1="9" x2="12" y2="13"></line>
          <line x1="12" y1="17" x2="12.01" y2="17"></line>
        </svg>
        <span>{{ workModeWarning }}</span>
        <button class="warning-close-btn" @click="hideWorkModeWarning" :aria-label="t('common.close')">
          <svg viewBox="0 0 24 24" width="12" height="12" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <line x1="18" y1="6" x2="6" y2="18"></line>
            <line x1="6" y1="6" x2="18" y2="18"></line>
          </svg>
        </button>
      </div>

      <!-- 输入区置顶：打开即见打字区，符合现代 AI Composer 视觉重心 -->
      <div class="input-row" @click="inputRef?.focus()">
        <textarea
          ref="inputRef"
          v-model="userInput"
          :placeholder="isCompacting ? '上下文压缩中，请稍候...' : t('input.placeholder')"
          class="editor-input"
          :class="{ 'input-disabled': isCompacting }"
          autofocus
          rows="1"
          :disabled="isCompacting"
          @input="handleInput"
          @keydown="handleKeydown"
          @paste="handlePaste"
        ></textarea>
      </div>

      <!-- 底部极简工具栏：左侧仅留高频（模型 + 工作模式），右侧收纳会话选项上拉面板与发送键 -->
      <div class="input-toolbar">
        <ModelSelectorMenu
          :open="showProfileMenu"
          :profiles="appConfig?.profiles ?? []"
          :active-profile-id="appConfig?.activeProfileId ?? null"
          :active-badge="activeProfileBadge"
          :hovered-profile="hoveredProfile"
          :hovered-profile-id="hoveredProfileId"
          :hovered-context-window-options="hoveredContextWindowOptions"
          :hovered-context-window-label="hoveredContextWindowLabel"
          :hovered-thinking-effort-values="hoveredThinkingEffortValues"
          :is-hovered-active-profile="isHoveredActiveProfile"
          :has-hovered-submenu-content="hasHoveredSubmenuContent"
          :is-thinking-active="isThinkingActive"
          :is-thinking-forced="isThinkingForced"
          :get-profile-row-meta="getProfileRowMeta"
          :is-hovered-context-active="isHoveredContextActive"
          :is-hovered-effort-active="isHoveredEffortActive"
          @toggle="handleToggleProfileMenu"
          @close="showProfileMenu = false"
          @select-profile="switchProfile"
          @hover-profile="onProfileItemEnter"
          @cancel-submenu-close="cancelSubmenuClose"
          @schedule-submenu-close="scheduleSubmenuClose"
          @select-context-window="selectHoveredContextWindow"
          @select-thinking-effort="selectHoveredThinkingEffort"
          @open-presets="handleOpenPresetsFromModelMenu"
        />

        <!-- 工作模式：编辑（直接干）/ 规划（先出方案），高频入口留在明面 -->
        <div class="work-mode-selector">
          <button
            type="button"
            class="work-mode-btn"
            :class="{ open: showWorkModeMenu }"
            :aria-expanded="showWorkModeMenu"
            aria-haspopup="menu"
            @click="showProfileMenu = false; showOptionsMenu = false; showWorkModeMenu = !showWorkModeMenu"
          >
            <span class="work-mode-label">{{ t('settings.general.' + currentWorkMode) }}</span>
            <svg
              class="work-mode-caret"
              :class="{ open: showWorkModeMenu }"
              viewBox="0 0 24 24"
              width="12"
              height="12"
              stroke="currentColor"
              stroke-width="1.9"
              fill="none"
              stroke-linecap="round"
              stroke-linejoin="round"
              aria-hidden="true"
            >
              <polyline points="6 9 12 15 18 9" />
            </svg>
          </button>

          <div v-if="showWorkModeMenu" class="work-mode-menu" role="menu">
            <div class="work-mode-menu-inner">
              <div class="work-mode-menu-header">{{ t('settings.general.workMode') }}</div>
              <button
                v-for="mode in (['edit', 'plan'] as AgentUserMode[])"
                :key="mode"
                type="button"
                role="menuitemradio"
                :aria-checked="currentWorkMode === mode"
                class="work-mode-menu-item"
                :class="{ active: currentWorkMode === mode }"
                @click="applyWorkMode(mode)"
              >
                <span class="work-mode-menu-text">
                  <span class="work-mode-menu-name">{{ t('settings.general.' + mode) }}</span>
                  <span class="work-mode-menu-desc">{{ t('settings.general.' + mode + 'DescShort') }}</span>
                </span>
                <svg
                  v-if="currentWorkMode === mode"
                  class="work-mode-check"
                  viewBox="0 0 24 24"
                  width="13"
                  height="13"
                  stroke="currentColor"
                  stroke-width="1.8"
                  fill="none"
                  stroke-linecap="round"
                  stroke-linejoin="round"
                  aria-hidden="true"
                >
                  <polyline points="20 6 9 17 4 12" />
                </svg>
              </button>
            </div>
          </div>
        </div>

        <div class="toolbar-spacer"></div>

        <div class="toolbar-right">
          <!-- 特殊安全状态微标（仅开启只读保护或完全批准时显现，平时零干扰） -->
          <button
            v-if="agentReadOnly || currentApprovalMode === 'full_approve'"
            type="button"
            class="safety-pill"
            :class="{ 'is-danger': currentApprovalMode === 'full_approve' && !agentReadOnly }"
            @click="showProfileMenu = false; showWorkModeMenu = false; showOptionsMenu = !showOptionsMenu"
          >
            <span class="safety-pill-dot"></span>
            <span>{{ agentReadOnly ? t('settings.general.readOnly') : t('settings.general.full_approve') }}</span>
          </button>

          <!-- 会话选项上拉面板：收纳审批权限、只读保护、深度思考 -->
          <div class="options-selector">
            <button
              type="button"
              class="options-trigger-btn"
              :class="{ open: showOptionsMenu }"
              @click="showProfileMenu = false; showWorkModeMenu = false; showOptionsMenu = !showOptionsMenu"
              :title="`${t('settings.general.' + currentApprovalMode)} · ${t('settings.general.readOnly')} · ${t('input.thinking')}`"
            >
              <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <line x1="4" y1="21" x2="4" y2="14" />
                <line x1="4" y1="10" x2="4" y2="3" />
                <line x1="12" y1="21" x2="12" y2="12" />
                <line x1="12" y1="8" x2="12" y2="3" />
                <line x1="20" y1="21" x2="20" y2="16" />
                <line x1="20" y1="12" x2="20" y2="3" />
                <line x1="1" y1="14" x2="7" y2="14" />
                <line x1="9" y1="8" x2="15" y2="8" />
                <line x1="17" y1="16" x2="23" y2="16" />
              </svg>
            </button>

            <div v-if="showOptionsMenu" class="options-popover">
              <!-- 1. 审批权限分段控制 -->
              <div class="options-section">
                <div class="options-section-title">{{ t('settings.general.approvalMode') }}</div>
                <div class="options-segmented">
                  <button
                    v-for="mode in approvalModeOptions"
                    :key="mode"
                    type="button"
                    class="options-seg-btn"
                    :class="{ active: currentApprovalMode === mode, 'is-danger': mode === 'full_approve' }"
                    @click="applyApprovalMode(mode)"
                  >
                    {{ t('settings.general.' + mode) }}
                  </button>
                </div>
                <div class="options-section-desc">{{ t('settings.general.' + currentApprovalMode + 'DescShort') }}</div>
              </div>

              <div class="options-divider"></div>

              <!-- 2. 只读保护开关行 -->
              <button
                type="button"
                class="options-toggle-row"
                :class="{ active: agentReadOnly }"
                @click="toggleReadOnly"
                :title="agentReadOnly ? t('settings.general.readOnlyOnTitle') : t('settings.general.readOnlyOffTitle')"
              >
                <span class="options-row-left">
                  <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round">
                    <rect x="3" y="11" width="18" height="11" rx="2" />
                    <path d="M7 11V7a5 5 0 0 1 10 0v4" />
                  </svg>
                  <span class="options-row-label">{{ t('settings.general.readOnly') }}</span>
                </span>
                <span class="mini-switch" :class="{ on: agentReadOnly }" aria-hidden="true"></span>
              </button>

              <!-- 3. 深度思考开关行 -->
              <button
                type="button"
                class="options-toggle-row"
                :class="{
                  active: isThinkingActive,
                  disabled: thinkingToggleDisabled,
                  locked: thinkingLocked
                }"
                :disabled="thinkingToggleDisabled || thinkingSaving"
                @click="toggleThinking"
                :title="!canModelThink ? t('input.thinkingUnsupportedTitle') : isThinkingForced ? t('input.thinkingForcedTitle') : (isThinkingActive ? t('input.thinkingOnTitle') : t('input.thinkingOffTitle'))"
              >
                <span class="options-row-left">
                  <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round">
                    <path d="M9.59 4.59A2 2 0 1 1 11 8H2m10.59 11.41A2 2 0 1 0 14 16H2m15.73-8.27a5 5 0 1 1-7.14 7.14" />
                  </svg>
                  <span class="options-row-label">{{ !canModelThink ? t('input.thinkingUnsupported') : isThinkingForced ? t('input.thinkingForced') : t('input.thinking') }}</span>
                  <svg
                    v-if="thinkingLocked"
                    class="thinking-lock-badge"
                    viewBox="0 0 24 24"
                    width="11"
                    height="11"
                    fill="none"
                    stroke="currentColor"
                    stroke-width="2.2"
                    stroke-linecap="round"
                    stroke-linejoin="round"
                    aria-hidden="true"
                  >
                    <rect x="5" y="11" width="14" height="10" rx="2" />
                    <path d="M8 11V7a4 4 0 0 1 8 0v4" />
                  </svg>
                </span>
                <span class="mini-switch" :class="{ on: isThinkingActive }" aria-hidden="true"></span>
              </button>
              <button
                type="button"
                class="toolbar-btn mcp-prompt-btn"
                :title="t('extensions.mcp.promptPicker.buttonTitle')"
                @click="showMcpPromptPicker = true"
              >
                <span>{{ t('extensions.mcp.promptPicker.buttonLabel') }}</span>
              </button>
            </div>
          </div>

          <button v-if="isCompacting" class="send-btn compacting-state" disabled :title="'上下文压缩中'">
            <svg class="spinner-icon" viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
              <circle cx="12" cy="12" r="10" stroke-opacity="0.25"></circle>
              <path d="M12 2a10 10 0 0 1 10 10"></path>
            </svg>
          </button>
          <button v-else-if="!isRunning && !isStopping" class="send-btn" :class="{ active: userInput.trim() || mediaFiles.length > 0 }" @click="handleSubmit" :title="t('input.send')">
            <svg viewBox="0 0 24 24" width="15" height="15" stroke="currentColor" stroke-width="2.2" fill="none" stroke-linecap="round" stroke-linejoin="round">
              <line x1="12" y1="19" x2="12" y2="5"></line>
              <polyline points="5 12 12 5 19 12"></polyline>
            </svg>
          </button>
          <button v-else class="send-btn active stop-state" @click="handleCancel" :title="t('input.stop')" :disabled="isStopping" :aria-busy="isStopping ? 'true' : undefined">
            <svg v-if="!isStopping" viewBox="0 0 24 24" width="14" height="14" fill="currentColor"><rect x="6" y="6" width="12" height="12" rx="2" /></svg>
            <svg v-else class="spinner-icon" viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
              <circle cx="12" cy="12" r="10"></circle>
              <path d="M12 2a10 10 0 0 1 10 10"></path>
            </svg>
          </button>
        </div>
      </div>

    </div>

    <McpPromptPickerModal
      v-model="showMcpPromptPicker"
      @insert="insertMcpPromptDraft"
    />

    <!-- 上下文、缓存与平台余额遥测条：外置到输入框卡片正下方，常驻固定高度槽位确保状态切换时输入框 0px 上下位移 -->
    <div
      class="token-bar"
      :class="{ 'is-empty': !hasTokenBarContent }"
      :aria-hidden="!hasTokenBarContent ? 'true' : undefined"
    >
      <template v-if="hasTokenBarContent">
        <!-- 上下文占用：概览栏只留一个进度环，读数收进悬停浮层（Codex / WorkBuddy 同款）。
             环的填充比例 = 已用 / 窗口；窗口未登记时只画灰轨道，浮层文字里注明「窗口未知」。

             刻意放在 `.token-bar-usage` **外面**：那一组整体 hover 会弹缓存明细浮层，
             环若嵌在里面，悬停时会同时冒出两个浮层、互相遮挡。 -->
        <span
          v-if="contextUsageLabel"
          class="token-bar-item token-bar-ring"
          @mouseenter="showContextTip = true"
          @mouseleave="showContextTip = false"
          @click="openContextPanel"
        >
          <svg class="context-ring" viewBox="0 0 24 24" width="13" height="13" aria-hidden="true">
            <circle class="ring-track" cx="12" cy="12" r="9" />
            <circle
              class="ring-fill"
              cx="12"
              cy="12"
              r="9"
              :stroke-dasharray="`${contextRingDash} ${CONTEXT_RING_CIRCUMFERENCE}`"
              transform="rotate(-90 12 12)"
            />
          </svg>
          <span v-if="showContextTip" class="context-tip" role="tooltip">
            {{ contextUsageLabel }}
          </span>
        </span>

        <!-- 缓存命中：hover 出明细浮层，点一下打开右侧上下文监控窗口 -->
        <span
          class="token-bar-usage"
          @mouseenter="showCacheTip = true"
          @mouseleave="showCacheTip = false"
          @click="openContextPanel"
        >
          <template v-if="barCacheUsage">
            <span v-if="contextTokens > 0" class="token-bar-sep">·</span>
            <span class="token-bar-item token-bar-cache" :class="`cache-${barCacheUsage.state}`">
              {{ barCacheUsage.label }}
            </span>
          </template>
          <CacheHitTooltip
            v-if="showCacheTip"
            :state="cacheUsage?.state ?? null"
            :percent="cacheUsage?.percent ?? null"
            :hit-tokens="cacheUsage?.hitTokens ?? null"
            :total-tokens="cacheUsage?.totalTokens ?? null"
            :output-tokens="currentOutputTokens"
            :session-input-tokens="session.totalInputTokens || 0"
            :session-output-tokens="session.totalOutputTokens || 0"
            :session-cache-hit-tokens="session.totalCacheHitTokens"
            :session-cache-miss-tokens="session.totalCacheMissTokens"
            :breakdown="usageBreakdown"
          />
        </span>
        <!-- 主 Agent 进度（第几轮 · 本轮第几次工具调用）+ 最近一次请求的吞吐。
             与左侧上下文/缓存同一行、同一层级的遥测读数；不可点、无浮层，
             所以只用 .token-bar-item 的基础排版，不套 .token-bar-usage
             （那个类带 cursor:pointer，会让人以为能点）。 -->
        <span v-if="turnProgressLabel || throughputLabel" class="token-bar-item token-bar-progress">
          <span v-if="contextTokens > 0 || barCacheUsage" class="token-bar-sep">·</span>
          <span v-if="turnProgressLabel">{{ turnProgressLabel }}</span>
          <span v-if="turnProgressLabel && throughputLabel" class="token-bar-sep">·</span>
          <span v-if="throughputLabel" class="token-bar-throughput">{{ throughputLabel }}</span>
        </span>
        <span class="token-bar-spacer"></span>
        <!-- 当前激活预设的官方平台余额微标：悬停看明细浮层，单击强制刷新；不支持或关闭时完全不渲染 -->
        <span
          v-if="shouldShowBalanceInBar && activeBalanceSnapshot"
          class="token-bar-balance"
          :class="[`level-${activeBalanceLevel}`, { 'is-loading': activeBalanceLoading }]"
          @mouseenter="showBalanceTip = true"
          @mouseleave="showBalanceTip = false"
          @click="refreshActiveBalance(true)"
        >
          <span
            v-if="activeBalanceLevel !== 'normal'"
            class="token-bar-balance-dot"
            aria-hidden="true"
          ></span>
          <span class="token-bar-balance-value">
            {{ activeBalanceSnapshot.status === 'ok' ? activeBalanceText : t('balance.shortError') }}
          </span>
          <BalanceBadgeTooltip
            v-if="showBalanceTip"
            :snapshot="activeBalanceSnapshot"
            :loading="activeBalanceLoading"
            :level="activeBalanceLevel"
            @refresh="refreshActiveBalance(true)"
          />
        </span>
        <span v-if="shouldShowBalanceInBar && activeBalanceSnapshot" class="token-bar-sep">·</span>
        <span class="token-bar-item token-bar-model">{{ agentModel }}</span>
      </template>
    </div>
  </div>

  <ConfirmModal
    :open="showProfileCacheWarning"
    :title="t('settings.tabs.presets')"
    :message="t('settings.profiles.cacheWarning', { name: appConfig?.profiles.find((p) => p.id === pendingProfileId)?.name || '' })"
    confirm-kind="primary"
    @cancel="showProfileCacheWarning = false; pendingProfileId = null"
    @confirm="confirmSwitchProfile"
  />

  <!-- 切到退役模型的阻断提示：没有"继续"选项，只能去设置里改 -->
  <ConfirmModal
    :open="!!retiredSwitchNotice"
    :title="t('settings.profileEditor.statusRetired')"
    :message="retiredSwitchMessage"
    confirm-kind="primary"
    :confirm-text="t('common.confirm')"
    :cancel-text="t('common.close')"
    @cancel="retiredSwitchNotice = null"
    @confirm="retiredSwitchNotice = null"
  />
</template>

<style scoped>
.chat-input-container {
  padding: 0;
  background-color: transparent;
  display: flex;
  flex-direction: column;
  position: relative;
  width: 100%;
  align-items: center; /* 居中核心 */
}

.chat-input-container::before {
  display: none;
}

.chat-input-wrapper {
  width: 100%;
  max-width: min(85%, 960px); /* 与消息区同一套宽度口径，上下对齐 */
  background: var(--surface-strong);
  border: 1px solid var(--glass-border);
  border-radius: 18px;
  box-shadow: var(--shadow-md);
  display: flex;
  flex-direction: column;
  transition: border-color var(--transition-fast), box-shadow var(--transition-fast);
  position: relative;
  z-index: 1;
}

.chat-input-wrapper:hover {
  border-color: var(--border-strong);
}

.chat-input-wrapper:focus-within {
  border-color: var(--border-strong);
  box-shadow: var(--shadow-lg);
}

.input-toolbar {
  display: flex;
  justify-content: space-between;
  align-items: center;
  padding: 6px 10px 10px;
  flex-wrap: wrap;
  gap: 4px;
}

@keyframes popIn {
  from { opacity: 0; transform: translateY(8px) scale(0.96); }
  to { opacity: 1; transform: translateY(0) scale(1); }
}

.toolbar-right {
  display: flex;
  align-items: center;
  gap: 8px;
}

/* 深度思考开关：中性色方案（N1）
   关闭 = 下沉面 + 细描边 + 中字重 + 弱文字
   开启 = 抬升面 + 常规边 + 粗描边 + 重字重 + 主色文字 + 微阴影
   主信号是"文字对比度跨度"（约 2.4 倍），面与边只作辅助——纯中性色下底色的
   可用对比度只有约 1.23:1，不足以独立承担状态区分。 */
.action-toggle-btn {
  height: 28px;
  display: inline-flex;
  align-items: center;
  gap: 5px;
  background: transparent;
  color: var(--text-muted);
  border: 1px solid transparent;
  border-radius: var(--radius-md);
  padding: 0 9px;
  font-size: 0.78rem;
  font-weight: 500;
  cursor: pointer;
  transition: background var(--transition-fast), border-color var(--transition-fast), color var(--transition-fast);
  box-shadow: none;
  position: relative;
}

.action-toggle-btn svg {
  stroke-width: 1.8;
  transition: stroke-width var(--transition-fast);
}

/* 关闭 · hover：统一 ghost 风格，轻底色反馈 */
.action-toggle-btn:hover {
  background: var(--surface-1);
  border-color: transparent;
  color: var(--text-main);
}

/* 开启（选中）：柔和底色 + 高对比文字 + 加粗，不堆硬边框 */
.action-toggle-btn.active {
  background: var(--surface-1);
  border-color: var(--glass-border-subtle);
  color: var(--thinking-on-fg);
  font-weight: 600;
  box-shadow: none;
}

.action-toggle-btn.active svg {
  stroke-width: 2.1;
}

.action-toggle-btn.active:hover {
  background: var(--surface-2);
  border-color: var(--glass-border);
}

/* 鼠标按下：项目通用按压反馈 */
.action-toggle-btn:active {
  transform: scale(0.97);
}

/* 不可点（不支持思考 / 模型强制开启、用户改不了）：
   必须是"未选中"外观，否则用户会以为它选着。 */
.action-toggle-btn.disabled {
  cursor: not-allowed;
  opacity: 0.65;
  transform: none;
}

.action-toggle-btn.disabled:not(.active) {
  background: var(--thinking-off-surface);
  border-style: dashed;
  border-color: var(--glass-border);
  color: var(--text-muted);
  font-weight: 500;
}

.action-toggle-btn.disabled:not(.active) svg {
  stroke-width: 1.7;
}

/* 锁定态（模型强制开启）：读作"开启"，只靠锁角标与虚线边说明"你改不了" */
.action-toggle-btn.locked {
  cursor: not-allowed;
}

.action-toggle-btn.locked:active {
  transform: none;
}

.action-toggle-btn.locked .thinking-lock-badge {
  flex-shrink: 0;
  color: var(--text-muted);
  opacity: 0.85;
  margin-left: 1px;
}

/* 迷你滑块开关：只承担"状态"信号，位置即状态（左=关 / 右=开）。
   刻意全中性色（与整个工具条的极简口径一致）：
   开 = 轨道填充 --text-main，滑块反白；
   关 = 下沉轨道 + 弱色滑块。不引入任何彩色。 */
.action-toggle-btn .mini-switch {
  flex: none;
  width: 22px;
  height: 12px;
  border-radius: 999px;
  border: 1px solid var(--glass-border);
  background: var(--thinking-off-surface);
  position: relative;
  transition: background var(--transition-fast), border-color var(--transition-fast);
}

.action-toggle-btn .mini-switch::after {
  content: "";
  position: absolute;
  top: 1px;
  left: 1px;
  width: 8px;
  height: 8px;
  border-radius: 50%;
  background: var(--text-muted);
  transition: transform var(--transition-fast), background var(--transition-fast);
}

.action-toggle-btn .mini-switch.on {
  background: var(--accent-blue);
  border-color: var(--accent-blue);
}

.action-toggle-btn .mini-switch.on::after {
  transform: translateX(10px);
  background: #ffffff;
}

.toolbar-spacer {
  flex: 1;
}

.work-mode-selector {
  position: relative;
}

.work-mode-btn {
  height: 28px;
  background: transparent;
  border: 1px solid transparent;
  border-radius: var(--radius-md);
  color: var(--text-soft);
  padding: 0 8px;
  font-size: 0.8rem;
  font-weight: 500;
  display: inline-flex;
  align-items: center;
  gap: 5px;
  cursor: pointer;
  transition: background var(--transition-fast), color var(--transition-fast);
}

.work-mode-btn:hover,
.work-mode-btn.open {
  background: var(--surface-1);
  color: var(--text-main);
}

.work-mode-label {
  white-space: nowrap;
}

.work-mode-caret {
  color: var(--text-muted);
  flex-shrink: 0;
  transition: transform var(--transition-fast), color var(--transition-fast);
}

.work-mode-btn:hover .work-mode-caret,
.work-mode-btn.open .work-mode-caret {
  color: var(--text-main);
}

.work-mode-caret.open {
  transform: rotate(180deg);
}

/* 与 ModelSelectorMenu 保持同一套紧凑卡片视觉口径 */
.work-mode-menu {
  position: absolute;
  bottom: calc(100% + 10px);
  left: 0;
  z-index: 120;
  min-width: 196px;
}

.work-mode-menu-inner {
  background: var(--surface-overlay);
  border: 1px solid color-mix(in srgb, var(--border-color) 80%, transparent);
  border-radius: 11px;
  box-shadow:
    0 8px 24px rgba(0, 0, 0, 0.08),
    0 1px 4px rgba(0, 0, 0, 0.04);
  overflow: hidden;
  animation: popIn 140ms cubic-bezier(0.2, 0, 0, 1);
  padding: 4px;
  display: flex;
  flex-direction: column;
}

:global(body.dark-mode) .work-mode-menu-inner {
  box-shadow:
    0 14px 34px rgba(0, 0, 0, 0.44),
    0 2px 8px rgba(0, 0, 0, 0.24);
}

.work-mode-menu-header {
  padding: 5px 8px 3px;
  font-size: 0.74rem;
  font-weight: 500;
  color: var(--text-muted);
  user-select: none;
}

.work-mode-menu-item {
  width: 100%;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 5px 8px;
  border: none;
  border-radius: 6px;
  background: transparent;
  color: var(--text-main);
  font-family: inherit;
  text-align: left;
  cursor: pointer;
  transition: background var(--transition-fast);
}

.work-mode-menu-item:hover {
  background: var(--surface-1);
}

.work-mode-menu-text {
  display: flex;
  flex-direction: column;
  min-width: 0;
}

.work-mode-menu-name {
  font-size: 0.8125rem;
  font-weight: 400;
  letter-spacing: -0.01em;
  line-height: 1.3;
  color: var(--text-main);
}

.work-mode-menu-item.active .work-mode-menu-name {
  font-weight: 500;
}

.work-mode-menu-desc {
  font-size: 0.71rem;
  font-weight: 400;
  line-height: 1.35;
  color: var(--text-muted);
  margin-top: 1px;
}

.work-mode-check {
  color: var(--text-main);
  flex-shrink: 0;
}

.input-row {
  display: flex;
  align-items: flex-end;
  padding: 12px 14px 4px;
  cursor: text;
}

.editor-input {
  flex: 1;
  background: transparent;
  border: none;
  border-radius: var(--radius-md);
  color: var(--text-main);
  font-family: var(--font-sans);
  font-size: 0.9333rem;
  outline: none;
  resize: none;
  overflow-y: auto;
  scrollbar-width: none;
  line-height: 1.6;
  padding: 4px 6px 6px;
  margin: 0;
  max-height: 200px;
  transition: all var(--transition-fast);
}

.editor-input::-webkit-scrollbar {
  width: 0;
  height: 0;
}

.editor-input:focus {
  background: transparent;
  border: none;
  box-shadow: none;
}

.editor-input::placeholder {
  color: var(--text-faint);
  opacity: 0.9;
}

.editor-input.input-disabled {
  opacity: 0.45;
  cursor: not-allowed;
}

.send-btn {
  background: var(--surface-1);
  color: var(--text-faint);
  border: 1px solid transparent;
  border-radius: 9px;
  width: 30px;
  height: 30px;
  display: flex;
  align-items: center;
  justify-content: center;
  margin-left: 4px;
  cursor: pointer;
  transition: background var(--transition-fast), color var(--transition-fast), transform var(--transition-fast);
  flex-shrink: 0;
}

.send-btn:hover:not(:disabled) {
  background: var(--surface-2);
  color: var(--text-soft);
}

.send-btn.active {
  background: var(--btn-primary-bg);
  color: var(--btn-primary-fg);
  border-color: transparent;
}

.send-btn.active:hover {
  background: var(--btn-primary-bg-hover);
}

.send-btn.active:active {
  background: var(--btn-primary-bg-hover);
}

.send-btn.stop-state {
  background: var(--glass-bg-light);
  color: var(--text-soft);
  border-color: var(--border-color);
  box-shadow: none;
}

.send-btn.stop-state:hover {
  background: var(--border-color);
  color: var(--text-main);
}

.media-preview-container {
  display: flex;
  flex-wrap: wrap;
  gap: 8px;
  padding: 12px 16px 0;
}

.media-preview-item {
  position: relative;
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 6px 10px;
  border-radius: var(--radius-md);
  background: var(--glass-bg-light);
  border: 1px solid var(--glass-border-subtle);
  max-width: 200px;
  transition: border-color var(--transition-fast), background var(--transition-fast);
}

.media-preview-item.is-previewable {
  cursor: zoom-in;
}

.media-preview-item.is-previewable:hover {
  border-color: var(--accent-blue);
  background: color-mix(in srgb, var(--accent-blue) 5%, var(--glass-bg-light));
}

.media-thumbnail {
  width: 40px;
  height: 40px;
  object-fit: cover;
  border-radius: var(--radius-sm);
  flex-shrink: 0;
}

.media-name {
  font-size: 0.75rem;
  color: var(--text-main);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.remove-media-btn {
  width: 16px;
  height: 16px;
  background: rgba(0, 0, 0, 0.15);
  color: var(--text-muted);
  border: none;
  border-radius: 50%;
  padding: 0;
  display: flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  transition: all var(--transition-fast);
  flex-shrink: 0;
}

.remove-media-btn:hover {
  background: color-mix(in srgb, var(--accent-red) 90%, transparent);
  color: white;
}

.vision-warning {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 8px 16px;
  background: var(--glass-bg-light);
  border-top: 1px solid var(--border-color);
  color: var(--text-muted);
  font-size: 0.8rem;
}

.recall-edit-bar {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 8px 16px;
  background: color-mix(in srgb, var(--accent-blue) 8%, transparent);
  border-bottom: 1px solid color-mix(in srgb, var(--accent-blue) 15%, transparent);
  color: var(--accent-blue);
  font-size: 0.8rem;
  animation: slideDown 0.2s ease-out;
}

@keyframes slideDown {
  from { opacity: 0; transform: translateY(-4px); }
  to { opacity: 1; transform: translateY(0); }
}

.recall-edit-btn {
  background: color-mix(in srgb, var(--accent-blue) 15%, transparent);
  color: var(--accent-blue);
  border: 1px solid color-mix(in srgb, var(--accent-blue) 30%, transparent);
  border-radius: var(--radius-md);
  padding: 4px 12px;
  font-size: 0.75rem;
  font-weight: 600;
  cursor: pointer;
  transition: all var(--transition-fast);
  white-space: nowrap;
}

.recall-edit-btn:hover {
  background: var(--btn-primary-bg);
  color: var(--btn-primary-fg);
  border-color: transparent;
  transform: translateY(-1px);
}

.recall-dismiss-btn {
  background: none;
  border: none;
  color: var(--accent-blue);
  opacity: 0.85;
  cursor: pointer;
  padding: 2px 6px;
  border-radius: var(--radius-sm);
  transition: all var(--transition-fast);
  display: flex;
  align-items: center;
  justify-content: center;
}

.recall-dismiss-btn:hover {
  opacity: 1;
  background: color-mix(in srgb, var(--accent-blue) 15%, transparent);
}

/* 提示条右侧关闭按钮：与 remove-media-btn 同构，跟随提示文字颜色 */
.warning-close-btn {
  background: none;
  border: none;
  padding: 2px;
  margin-left: auto;
  color: inherit;
  opacity: 0.85;
  cursor: pointer;
  border-radius: var(--radius-sm);
  transition: all var(--transition-fast);
  display: flex;
  align-items: center;
  justify-content: center;
  flex-shrink: 0;
}

.warning-close-btn:hover {
  opacity: 1;
  background: color-mix(in srgb, var(--text-muted) 18%, transparent);
}

.resume-run-bar {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 8px 16px;
  background: var(--glass-bg-light);
  border-bottom: 1px solid var(--border-color);
  color: var(--text-muted);
  font-size: 0.8rem;
  animation: slideDown 0.2s ease-out;
}

@keyframes spin {
  100% { transform: rotate(360deg); }
}

.spinner-icon {
  animation: spin 1s linear infinite;
  opacity: 0.7;
}

/* ── 会话选项上拉面板（收纳权限、只读保护、深度思考）── */
.options-selector {
  position: relative;
}

.options-trigger-btn {
  width: 28px;
  height: 28px;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  background: transparent;
  border: 1px solid transparent;
  border-radius: var(--radius-md);
  color: var(--text-muted);
  cursor: pointer;
  transition: background var(--transition-fast), color var(--transition-fast), border-color var(--transition-fast);
}

.options-trigger-btn:hover,
.options-trigger-btn.open {
  background: var(--surface-1);
  color: var(--text-main);
}

.safety-pill {
  height: 24px;
  display: inline-flex;
  align-items: center;
  gap: 5px;
  padding: 0 8px;
  border-radius: 999px;
  border: 1px solid var(--glass-border-subtle);
  background: var(--surface-1);
  color: var(--text-soft);
  font-size: 0.72rem;
  font-weight: 500;
  cursor: pointer;
  transition: background var(--transition-fast), border-color var(--transition-fast);
}

.safety-pill:hover {
  border-color: var(--glass-border);
}

.safety-pill-dot {
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: var(--text-muted);
}

.safety-pill.is-danger {
  border-color: var(--border-danger);
  color: var(--accent-red);
}

.safety-pill.is-danger .safety-pill-dot {
  background: var(--accent-red);
}

.options-popover {
  position: absolute;
  bottom: calc(100% + 10px);
  right: 0;
  width: 296px;
  padding: 10px;
  background: var(--surface-strong);
  border: 1px solid color-mix(in srgb, var(--text-muted) 22%, transparent);
  border-radius: var(--radius-lg);
  box-shadow: var(--shadow-lg);
  z-index: 120;
  display: flex;
  flex-direction: column;
  gap: 4px;
  animation: popIn var(--transition-fast);
}

.options-section {
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding: 2px 2px 4px;
}

.options-section-title {
  font-size: 0.72rem;
  font-weight: 600;
  color: var(--text-faint);
  letter-spacing: 0.02em;
}

.options-segmented {
  display: flex;
  gap: 3px;
  padding: 3px;
  background: var(--surface-1);
  border-radius: var(--radius-md);
}

.options-seg-btn {
  flex: 1;
  height: 26px;
  border: none;
  border-radius: 6px;
  background: transparent;
  color: var(--text-muted);
  font-size: 0.75rem;
  font-weight: 500;
  cursor: pointer;
  transition: background var(--transition-fast), color var(--transition-fast), box-shadow var(--transition-fast);
  white-space: nowrap;
}

.options-seg-btn:hover {
  color: var(--text-main);
}

.options-seg-btn.active {
  background: var(--bg-panel);
  color: var(--text-main);
  font-weight: 600;
  box-shadow: var(--shadow-sm);
}

.options-seg-btn.active.is-danger {
  color: var(--accent-red);
}

.options-section-desc {
  font-size: 0.72rem;
  color: var(--text-muted);
  line-height: 1.4;
}

.options-divider {
  height: 1px;
  background: var(--glass-border-subtle);
  margin: 4px 0;
}

.options-toggle-row {
  width: 100%;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 8px 8px;
  border: none;
  border-radius: var(--radius-md);
  background: transparent;
  color: var(--text-soft);
  font-size: 0.8rem;
  font-weight: 500;
  cursor: pointer;
  transition: background var(--transition-fast), color var(--transition-fast);
}

.options-toggle-row:hover:not(:disabled) {
  background: var(--surface-1);
  color: var(--text-main);
}

.options-toggle-row.active {
  color: var(--text-main);
  font-weight: 600;
}

.options-toggle-row.disabled,
.options-toggle-row.locked {
  cursor: not-allowed;
  opacity: 0.75;
}

.options-row-left {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}

.options-row-label {
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.options-toggle-row .mini-switch {
  flex: none;
  width: 24px;
  height: 13px;
  border-radius: 999px;
  border: 1px solid var(--glass-border);
  background: var(--thinking-off-surface);
  position: relative;
  transition: background var(--transition-fast), border-color var(--transition-fast);
}

.options-toggle-row .mini-switch::after {
  content: "";
  position: absolute;
  top: 1px;
  left: 1px;
  width: 9px;
  height: 9px;
  border-radius: 50%;
  background: var(--text-muted);
  transition: transform var(--transition-fast), background var(--transition-fast);
}

.options-toggle-row .mini-switch.on {
  background: var(--accent-blue);
  border-color: var(--accent-blue);
}

.options-toggle-row .mini-switch.on::after {
  transform: translateX(11px);
  background: #ffffff;
}

/* ── Token 统计栏（外置到卡片正下方，常驻固定高度槽位，防止缓存命中/余额异步出现时顶跳输入框）── */
.token-bar {
  display: flex;
  align-items: center;
  gap: 6px;
  width: 100%;
  max-width: min(85%, 960px);
  height: 20px;
  margin-top: 6px;
  padding: 0 14px;
  box-sizing: border-box;
  font-size: 0.68rem;
  line-height: 1;
  color: var(--text-faint);
  user-select: none;
  flex-shrink: 0;
}

.token-bar.is-empty {
  pointer-events: none;
}

.token-bar-item {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  height: 18px;
  line-height: 1;
  white-space: nowrap;
}

.token-bar-item svg {
  opacity: 0.85;
}

.token-bar-sep {
  opacity: 0.35;
}

.token-bar-total {
  font-weight: var(--fw-semibold);
}

/* ── 上下文进度环（取代原来铺在概览栏上的一长串读数）── */

/* 环是浮层的定位上下文；`.token-bar-item svg { opacity: .5 }` 那条通用规则要盖掉，
   否则环会跟旁边的文字一样半透明，进度就看不出来了 */
.token-bar-ring {
  position: relative;
  cursor: pointer;
  padding: 0 3px;
  border-radius: 4px;
  transition: background-color 0.15s;
}

/* 与缓存读数同一套 hover 反馈：只给背景、不改字色 */
.token-bar-ring:hover {
  background: var(--glass-bg);
}

.token-bar-ring svg.context-ring {
  display: block;
  opacity: 1;
}

.ring-track {
  fill: none;
  stroke: var(--text-muted);
  stroke-opacity: 0.22;
  stroke-width: 2.5;
}

.ring-fill {
  fill: none;
  stroke: var(--text-muted);
  stroke-width: 2.5;
  stroke-linecap: round;
  transition: stroke-dasharray var(--transition-fast);
}

/* 单行读数浮层：宽度交给内容（读数本来就是一行），贴环正上方 */
.context-tip {
  position: absolute;
  bottom: calc(100% + 8px);
  left: 0;
  z-index: 120;
  padding: 5px 9px;
  white-space: nowrap;
  background: var(--surface-strong);
  border: 1px solid color-mix(in srgb, var(--text-muted) 22%, transparent);
  border-radius: var(--radius-md);
  box-shadow: var(--shadow-lg);
  color: var(--text-muted);
  font-size: 0.65rem;
  user-select: none;
  /* 只淡入：位移动画会和定位打架（与 CacheHitTooltip 同一处理） */
  animation: contextTipIn var(--transition-fast);
}

/* 本组件 scoped，keyframes 必须自己定义：CacheHitTooltip 里的同名动画
   会被 scoped 重命名，跨组件引用拿不到。 */
@keyframes contextTipIn {
  from { opacity: 0; }
  to { opacity: 1; }
}

/* 透明桥接块，盖住浮层与环之间的 8px 间隙，指针往上挪不会中途触发 mouseleave */
.context-tip::after {
  content: "";
  position: absolute;
  left: 0;
  right: 0;
  top: 100%;
  height: 8px;
}

.token-bar-spacer {
  flex: 1;
}

/* 会话累计 + 缓存命中读数：整组可点击 → 打开上下文监控窗口；hover 出明细浮层 */
.token-bar-usage {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  height: 18px;
  line-height: 1;
  position: relative; /* 明细浮层（CacheHitTooltip）的定位上下文 */
  cursor: pointer;
  border-radius: 4px;
  padding: 0 4px;
  transition: color 0.15s, background-color 0.15s;
}

/* hover 只给背景，不改字色。
   这里原本是 `color: var(--accent-blue)`——但蓝色在右侧上下文面板的语义里代表
   「预热」，拿它当命中态的 hover 色会让同一颜色在两处含义相反。 */
.token-bar-usage:hover {
  background: var(--glass-bg);
}

/* 状态色与右侧面板同口径：命中=绿、预热=蓝、未知=灰 */
.token-bar-cache.cache-hit {
  color: var(--accent-green);
}

.token-bar-cache.cache-warmup {
  color: var(--accent-blue);
  opacity: 0.8;
}

.token-bar-cache.cache-unknown {
  opacity: 0.85;
}

/* 主 Agent 进度 + 本次请求吞吐：整组不可点、无浮层 */
.token-bar-progress {
  gap: 6px;
  margin-left: 2px;
}

/* 吞吐数字用等宽数字：读数每轮跳一次，比例数字会让整条栏左右抖 */
.token-bar-throughput {
  font-variant-numeric: tabular-nums;
}

/* 当前激活预设官方平台余额微标：继承遥测条无衬线字体与字号，等宽数字防抖动 */
.token-bar-balance {
  position: relative;
  display: inline-flex;
  align-items: center;
  gap: 4px;
  height: 18px;
  line-height: 1;
  cursor: pointer;
  padding: 0 4px;
  border-radius: 4px;
  font-variant-numeric: tabular-nums;
  font-weight: 500;
  color: var(--text-muted);
  transition: background-color 0.15s, color 0.15s, opacity 0.15s;
}

.token-bar-balance:hover {
  background: var(--glass-bg);
}

.token-bar-balance-dot {
  width: 5px;
  height: 5px;
  border-radius: 50%;
  background: currentColor;
  flex-shrink: 0;
}

.token-bar-balance.level-normal {
  color: var(--accent-green);
}

.token-bar-balance.level-low {
  color: var(--text-warning);
}

.token-bar-balance.level-depleted,
.token-bar-balance.level-error {
  color: var(--accent-red);
}

.token-bar-balance.is-loading {
  opacity: 0.6;
}

.token-bar-balance-value {
  white-space: nowrap;
}

.token-bar-model {
  font-style: italic;
  font-size: 0.6rem;
  opacity: 0.85;
}
</style>
