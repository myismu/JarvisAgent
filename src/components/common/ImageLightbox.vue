<!--
# ImageLightbox.vue — 全局全屏图片灯箱预览宿主组件

配合 `useImageLightbox.ts` 在 `App.vue` 顶层挂载一次，通过 `<Teleport to="body">` 覆盖全屏。
支持鼠标滚轮/按钮自由缩放（25%~500%）、适应窗口与 1:1 原始尺寸切换、放大后鼠标拖拽平移、
同组多图画廊切换（按钮与方向键）、键盘快捷键（Esc / +- / 0 / ← →）以及透明图棋盘格底纹。

## Key Exports
- `ImageLightbox`: 全局图片灯箱宿主组件（无 props / 无事件）

## Dependencies
- Internal: `@/composables/useImageLightbox`
- External: `vue`, `vue-i18n`
-->
<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import {
  closeImageLightbox,
  lightboxState,
  stepLightboxImage,
} from '../../composables/useImageLightbox';

const { t } = useI18n();

const MIN_SCALE = 0.25;
const MAX_SCALE = 5;
const ZOOM_STEP_FACTOR = 1.25;

const stageRef = ref<HTMLElement | null>(null);
/** 当前图片的原始像素宽高（图片 load 完成后读取，用于计算精确适应窗口比例与元信息） */
const naturalWidth = ref(0);
const naturalHeight = ref(0);
/** 是否处于“适应窗口”模式（为 true 时自动跟随画布尺寸，不溢屏；缩放后切换为自由缩放模式） */
const fitMode = ref(true);
/** 当前缩放比例（1 = 100% 原始像素尺寸） */
const scale = ref(1);
/** 放大后的拖拽平移偏移量（单位 px） */
const panX = ref(0);
const panY = ref(0);
const dragging = ref(false);
const loadFailed = ref(false);

let dragStartX = 0;
let dragStartY = 0;
let dragOriginPanX = 0;
let dragOriginPanY = 0;

const isOpen = computed(() => lightboxState.value.open);
const totalCount = computed(() => lightboxState.value.images.length);
const activeIndex = computed(() => lightboxState.value.activeIndex);
const currentImage = computed(() => lightboxState.value.images[activeIndex.value] ?? null);
const hasMultiple = computed(() => totalCount.value > 1);
const canPrev = computed(() => hasMultiple.value && activeIndex.value > 0);
const canNext = computed(() => hasMultiple.value && activeIndex.value < totalCount.value - 1);

/** 顶栏主标题：优先 title，其次 alt，最后回退默认文案 */
const displayTitle = computed(() => {
  const img = currentImage.value;
  if (!img) return '';
  return img.title?.trim() || img.alt?.trim() || t('imageLightbox.defaultTitle');
});

/** 顶栏右侧辅助元信息（原图分辨率 + 可选外部传入的压缩/token 摘要） */
const displayMeta = computed(() => {
  const parts: string[] = [];
  if (naturalWidth.value > 0 && naturalHeight.value > 0) {
    parts.push(`${naturalWidth.value} × ${naturalHeight.value}`);
  }
  const extra = currentImage.value?.meta?.trim();
  if (extra) {
    parts.push(extra);
  }
  return parts.join(' · ');
});

const zoomPercentLabel = computed(() => `${Math.round(scale.value * 100)}%`);

/** 判断当前图片是否可以拖拽平移（处于非适应模式且缩放比例大于适应比例或已有偏移） */
const canPan = computed(() => !fitMode.value && !loadFailed.value);

/** 计算让当前图片完整落入画布内（留 32px 安全边距）的适应比例；小图不强行拉伸超过 100% */
function computeFitScale(): number {
  const stage = stageRef.value;
  if (!stage || naturalWidth.value <= 0 || naturalHeight.value <= 0) {
    return 1;
  }
  const availW = Math.max(120, stage.clientWidth - 48);
  const availH = Math.max(120, stage.clientHeight - 48);
  const ratio = Math.min(1, availW / naturalWidth.value, availH / naturalHeight.value);
  return Math.max(MIN_SCALE, Math.min(MAX_SCALE, ratio));
}

function resetViewToFit() {
  fitMode.value = true;
  scale.value = computeFitScale();
  panX.value = 0;
  panY.value = 0;
  stopDragging();
}

function setScaleValue(next: number) {
  const clamped = Math.max(MIN_SCALE, Math.min(MAX_SCALE, Number(next.toFixed(4))));
  fitMode.value = false;
  scale.value = clamped;
}

function zoomIn() {
  setScaleValue(scale.value * ZOOM_STEP_FACTOR);
}

function zoomOut() {
  setScaleValue(scale.value / ZOOM_STEP_FACTOR);
}

/** 在「适应窗口」与「1:1 原始像素尺寸」之间一键切换（按钮与双击共用） */
function toggleActualSize() {
  if (loadFailed.value) return;
  const isAtActual = !fitMode.value && Math.abs(scale.value - 1) < 0.01;
  if (isAtActual) {
    resetViewToFit();
  } else {
    fitMode.value = false;
    scale.value = 1;
    panX.value = 0;
    panY.value = 0;
  }
}

function handleImageLoad(event: Event) {
  const img = event.target as HTMLImageElement | null;
  loadFailed.value = false;
  if (img && img.naturalWidth > 0 && img.naturalHeight > 0) {
    naturalWidth.value = img.naturalWidth;
    naturalHeight.value = img.naturalHeight;
  } else {
    naturalWidth.value = 0;
    naturalHeight.value = 0;
  }
  resetViewToFit();
}

function handleImageError() {
  loadFailed.value = true;
  naturalWidth.value = 0;
  naturalHeight.value = 0;
}

/** 鼠标滚轮平滑缩放（向上放大、向下缩小） */
function handleWheel(event: WheelEvent) {
  if (loadFailed.value) return;
  event.preventDefault();
  const factor = event.deltaY < 0 ? 1.15 : 1 / 1.15;
  setScaleValue(scale.value * factor);
}

function handleDragMove(event: MouseEvent) {
  if (!dragging.value) return;
  panX.value = dragOriginPanX + (event.clientX - dragStartX);
  panY.value = dragOriginPanY + (event.clientY - dragStartY);
}

function stopDragging() {
  if (!dragging.value) return;
  dragging.value = false;
  window.removeEventListener('mousemove', handleDragMove);
  window.removeEventListener('mouseup', stopDragging);
}

function handleImagePointerDown(event: MouseEvent) {
  if (event.button !== 0 || !canPan.value) return;
  event.preventDefault();
  dragging.value = true;
  dragStartX = event.clientX;
  dragStartY = event.clientY;
  dragOriginPanX = panX.value;
  dragOriginPanY = panY.value;
  window.addEventListener('mousemove', handleDragMove);
  window.addEventListener('mouseup', stopDragging);
}

/** 图片内联样式：适应模式下由 max-width/max-height 约束；自由缩放模式按精确缩放比例与平移变换渲染 */
const imageStyle = computed<Record<string, string>>(() => {
  const style: Record<string, string> = {};
  if (fitMode.value) {
    return style;
  }
  if (naturalWidth.value > 0 && naturalHeight.value > 0) {
    style.width = `${Math.round(naturalWidth.value * scale.value)}px`;
    style.height = `${Math.round(naturalHeight.value * scale.value)}px`;
    style.transform = `translate3d(${panX.value}px, ${panY.value}px, 0)`;
    return style;
  }
  style.transform = `translate3d(${panX.value}px, ${panY.value}px, 0) scale(${scale.value})`;
  return style;
});

function handleKeydown(event: KeyboardEvent) {
  if (!isOpen.value) return;
  if (event.key === 'Escape') {
    event.preventDefault();
    event.stopPropagation();
    closeImageLightbox();
  } else if (event.key === 'ArrowLeft' && canPrev.value) {
    event.preventDefault();
    stepLightboxImage(-1);
  } else if (event.key === 'ArrowRight' && canNext.value) {
    event.preventDefault();
    stepLightboxImage(1);
  } else if (event.key === '+' || event.key === '=') {
    event.preventDefault();
    zoomIn();
  } else if (event.key === '-' || event.key === '_') {
    event.preventDefault();
    zoomOut();
  } else if (event.key === '0') {
    event.preventDefault();
    resetViewToFit();
  }
}

function handleResize() {
  if (isOpen.value && fitMode.value) {
    scale.value = computeFitScale();
  }
}

// 切换当前展示图片或重新打开时重置本地尺寸/加载/缩放状态
watch(
  () => [isOpen.value, activeIndex.value, currentImage.value?.src ?? ''] as const,
  async ([open]) => {
    stopDragging();
    loadFailed.value = false;
    naturalWidth.value = 0;
    naturalHeight.value = 0;
    fitMode.value = true;
    scale.value = 1;
    panX.value = 0;
    panY.value = 0;
    if (open) {
      await nextTick();
      // 若用户在等待渲染的微任务期间已主动缩放，保留用户缩放值不再覆写
      if (isOpen.value && fitMode.value) {
        scale.value = computeFitScale();
      }
    }
  },
);

watch(
  isOpen,
  (open) => {
    if (open) {
      window.addEventListener('keydown', handleKeydown, true);
      window.addEventListener('resize', handleResize);
    } else {
      stopDragging();
      window.removeEventListener('keydown', handleKeydown, true);
      window.removeEventListener('resize', handleResize);
    }
  },
  { immediate: true },
);

onBeforeUnmount(() => {
  stopDragging();
  window.removeEventListener('keydown', handleKeydown, true);
  window.removeEventListener('resize', handleResize);
});
</script>

<template>
  <Teleport to="body">
    <Transition name="lightbox-fade">
      <div
        v-if="isOpen && currentImage"
        class="chat-lightbox-overlay"
        role="dialog"
        aria-modal="true"
        :aria-label="displayTitle"
        @click.self="closeImageLightbox"
      >
        <div class="chat-lightbox-shell">
          <!-- 顶栏：标题/页码/元信息 + 缩放工具栏与关闭 -->
          <header class="chat-lightbox-header">
            <div class="chat-lightbox-title-group">
              <span v-if="hasMultiple" class="chat-lightbox-counter">
                {{ activeIndex + 1 }} / {{ totalCount }}
              </span>
              <span class="chat-lightbox-title" :title="displayTitle">{{ displayTitle }}</span>
              <span v-if="displayMeta" class="chat-lightbox-meta" :title="displayMeta">
                {{ displayMeta }}
              </span>
            </div>

            <div class="chat-lightbox-controls">
              <div class="chat-lightbox-zoom-group">
                <button
                  type="button"
                  class="chat-lightbox-icon-btn"
                  :disabled="loadFailed || scale <= MIN_SCALE"
                  :title="t('imageLightbox.zoomOut')"
                  :aria-label="t('imageLightbox.zoomOut')"
                  @click="zoomOut"
                >
                  <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true">
                    <line x1="5" y1="12" x2="19" y2="12"></line>
                  </svg>
                </button>
                <span class="chat-lightbox-zoom-pct">{{ zoomPercentLabel }}</span>
                <button
                  type="button"
                  class="chat-lightbox-icon-btn"
                  :disabled="loadFailed || scale >= MAX_SCALE"
                  :title="t('imageLightbox.zoomIn')"
                  :aria-label="t('imageLightbox.zoomIn')"
                  @click="zoomIn"
                >
                  <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true">
                    <line x1="12" y1="5" x2="12" y2="19"></line>
                    <line x1="5" y1="12" x2="19" y2="12"></line>
                  </svg>
                </button>
              </div>

              <button
                type="button"
                class="chat-lightbox-text-btn"
                :disabled="loadFailed"
                @click="toggleActualSize"
              >
                {{
                  !fitMode && Math.abs(scale - 1) < 0.01
                    ? t('imageLightbox.fitScreen')
                    : t('imageLightbox.actualSize')
                }}
              </button>

              <button
                type="button"
                class="chat-lightbox-close-btn"
                :title="t('common.close')"
                :aria-label="t('common.close')"
                @click="closeImageLightbox"
              >
                <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                  <line x1="18" y1="6" x2="6" y2="18"></line>
                  <line x1="6" y1="6" x2="18" y2="18"></line>
                </svg>
              </button>
            </div>
          </header>

          <!-- 中央画布：棋盘格透明底纹 + 缩放/平移画布 + 左右画廊切换 -->
          <div
            ref="stageRef"
            class="chat-lightbox-stage checkerboard"
            :class="{ 'is-pannable': canPan, 'is-dragging': dragging }"
            @wheel="handleWheel"
            @click.self="closeImageLightbox"
          >
            <button
              v-if="hasMultiple"
              type="button"
              class="chat-lightbox-nav prev"
              :disabled="!canPrev"
              :title="t('imageLightbox.prev')"
              :aria-label="t('imageLightbox.prev')"
              @click.stop="stepLightboxImage(-1)"
            >
              <svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <polyline points="15 18 9 12 15 6"></polyline>
              </svg>
            </button>

            <div v-if="loadFailed" class="chat-lightbox-error">
              <p>{{ t('imageLightbox.loadFailed') }}</p>
            </div>
            <img
              v-else
              :key="currentImage.src"
              :src="currentImage.src"
              :alt="currentImage.alt || displayTitle"
              class="chat-lightbox-img"
              :class="{ 'fit-mode': fitMode, 'is-dragging': dragging }"
              :style="imageStyle"
              draggable="false"
              @load="handleImageLoad"
              @error="handleImageError"
              @dblclick.stop="toggleActualSize"
              @mousedown="handleImagePointerDown"
            />

            <button
              v-if="hasMultiple"
              type="button"
              class="chat-lightbox-nav next"
              :disabled="!canNext"
              :title="t('imageLightbox.next')"
              :aria-label="t('imageLightbox.next')"
              @click.stop="stepLightboxImage(1)"
            >
              <svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <polyline points="9 18 15 12 9 6"></polyline>
              </svg>
            </button>
          </div>
        </div>
      </div>
    </Transition>
  </Teleport>
</template>

<style scoped>
.chat-lightbox-overlay {
  position: fixed;
  inset: 0;
  z-index: 2100;
  background: rgba(10, 12, 16, 0.74);
  backdrop-filter: blur(4px);
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 24px;
}

.chat-lightbox-shell {
  width: min(1400px, 95vw);
  height: min(920px, 92vh);
  display: flex;
  flex-direction: column;
  background: var(--bg-panel);
  border: 1px solid var(--glass-border);
  border-radius: var(--radius-lg);
  overflow: hidden;
  box-shadow: 0 20px 56px rgba(0, 0, 0, 0.45);
}

.chat-lightbox-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 10px 14px;
  background: var(--surface-1);
  border-bottom: 1px solid var(--glass-border-subtle);
  flex-shrink: 0;
}

.chat-lightbox-title-group {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}

.chat-lightbox-counter {
  flex-shrink: 0;
  padding: 1px 7px;
  border-radius: 999px;
  background: color-mix(in srgb, var(--accent-blue) 12%, transparent);
  color: var(--accent-blue);
  font-family: var(--font-mono);
  font-size: 0.72rem;
  font-weight: 600;
  font-variant-numeric: tabular-nums;
}

.chat-lightbox-title {
  font-size: 0.82rem;
  font-weight: 600;
  color: var(--text-main);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.chat-lightbox-meta {
  font-family: var(--font-mono);
  font-size: 0.72rem;
  color: var(--text-muted);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.chat-lightbox-controls {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  flex-shrink: 0;
}

.chat-lightbox-zoom-group {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  padding: 2px;
  border-radius: var(--radius-sm, 6px);
  border: 1px solid var(--glass-border-subtle);
  background: var(--bg-panel);
}

.chat-lightbox-icon-btn {
  width: 24px;
  height: 24px;
  padding: 0;
  border: none;
  border-radius: 4px;
  background: transparent;
  color: var(--text-soft);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  transition: background var(--transition-fast), color var(--transition-fast);
}

.chat-lightbox-icon-btn:hover:not(:disabled) {
  background: var(--bg-hover);
  color: var(--text-main);
}

.chat-lightbox-icon-btn:disabled {
  opacity: 0.35;
  cursor: not-allowed;
}

.chat-lightbox-zoom-pct {
  min-width: 44px;
  text-align: center;
  font-family: var(--font-mono);
  font-size: 0.73rem;
  font-variant-numeric: tabular-nums;
  color: var(--text-main);
  user-select: none;
}

.chat-lightbox-text-btn {
  height: 28px;
  padding: 0 10px;
  border-radius: var(--radius-sm, 6px);
  border: 1px solid var(--glass-border-subtle);
  background: var(--bg-panel);
  color: var(--text-soft);
  font: inherit;
  font-size: 0.74rem;
  font-weight: 500;
  cursor: pointer;
  white-space: nowrap;
  transition: border-color var(--transition-fast), color var(--transition-fast);
}

.chat-lightbox-text-btn:hover:not(:disabled) {
  color: var(--text-main);
  border-color: var(--accent-blue);
}

.chat-lightbox-text-btn:disabled {
  opacity: 0.4;
  cursor: not-allowed;
}

.chat-lightbox-close-btn {
  width: 28px;
  height: 28px;
  border-radius: var(--radius-sm, 6px);
  border: 1px solid transparent;
  background: transparent;
  color: var(--text-muted);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  transition: background var(--transition-fast), color var(--transition-fast);
}

.chat-lightbox-close-btn:hover {
  color: var(--text-main);
  background: var(--bg-hover);
}

.chat-lightbox-stage {
  position: relative;
  flex: 1;
  min-height: 0;
  overflow: hidden;
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 24px;
  user-select: none;
}

.chat-lightbox-stage.is-pannable {
  cursor: grab;
}

.chat-lightbox-stage.is-dragging {
  cursor: grabbing;
}

.checkerboard {
  background-color: var(--surface-1);
  background-image:
    linear-gradient(45deg, color-mix(in srgb, var(--text-main) 6%, transparent) 25%, transparent 25%),
    linear-gradient(-45deg, color-mix(in srgb, var(--text-main) 6%, transparent) 25%, transparent 25%),
    linear-gradient(45deg, transparent 75%, color-mix(in srgb, var(--text-main) 6%, transparent) 75%),
    linear-gradient(-45deg, transparent 75%, color-mix(in srgb, var(--text-main) 6%, transparent) 75%);
  background-size: 16px 16px;
  background-position: 0 0, 0 8px, 8px -8px, -8px 0;
}

.chat-lightbox-img {
  display: block;
  flex-shrink: 0;
  border-radius: 4px;
  box-shadow: 0 6px 24px rgba(0, 0, 0, 0.28);
  transition: transform 0.08s ease-out;
}

.chat-lightbox-img.fit-mode {
  max-width: 100%;
  max-height: 100%;
  width: auto;
  height: auto;
  object-fit: contain;
  cursor: zoom-in;
}

.chat-lightbox-img.is-dragging {
  transition: none;
}

.chat-lightbox-nav {
  position: absolute;
  top: 50%;
  transform: translateY(-50%);
  z-index: 2;
  width: 36px;
  height: 36px;
  border-radius: 50%;
  border: 1px solid var(--glass-border);
  background: color-mix(in srgb, var(--bg-panel) 88%, transparent);
  backdrop-filter: blur(6px);
  color: var(--text-main);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  box-shadow: var(--shadow-sm);
  transition: background var(--transition-fast), border-color var(--transition-fast), opacity var(--transition-fast);
}

.chat-lightbox-nav.prev {
  left: 16px;
}

.chat-lightbox-nav.next {
  right: 16px;
}

.chat-lightbox-nav:hover:not(:disabled) {
  background: var(--bg-panel);
  border-color: var(--accent-blue);
  color: var(--accent-blue);
}

.chat-lightbox-nav:disabled {
  opacity: 0.28;
  cursor: not-allowed;
}

.chat-lightbox-error {
  padding: 16px 22px;
  border-radius: var(--radius-md);
  background: var(--bg-panel);
  border: 1px solid var(--glass-border);
  color: var(--text-muted);
  font-size: 0.84rem;
}

.chat-lightbox-error p {
  margin: 0;
}

.lightbox-fade-enter-active,
.lightbox-fade-leave-active {
  transition: opacity 0.16s ease;
}

.lightbox-fade-enter-from,
.lightbox-fade-leave-to {
  opacity: 0;
}
</style>
