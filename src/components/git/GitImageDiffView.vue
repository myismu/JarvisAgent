<!--
# GitImageDiffView.vue — Git 图片与 SVG 可视化对比视图

为 Git 变更、历史提交与储藏预览提供多模式图片对比能力：
- 修改前 / 修改后同时存在时支持「并排」「卷帘滑块」「洋葱皮叠加」三种对比模式；
- 仅新增或仅删除时自动切换为单图状态展示，附带文件体积、像素分辨率与透明棋盘格底纹；
- 单击任意图片可呼出全屏灯箱（支持 1:1 原始尺寸缩放与新旧图一键切换，按 Esc 关闭）；
- 体积超限（> 10 MB）时展示真实字节大小与安全保护提示。

## Key Exports
- `GitImageDiffView`: 图片差异可视化预览组件

## Dependencies
- Internal: `@/types` (`GitImageDiff`, `GitImageVersion`)
- External: `vue-i18n`

## Constraints
- 严禁使用 emoji，所有图标均采用纯 SVG 描边图形
- SVG 统一通过 `<img>` 渲染 `data:image/svg+xml;base64,...`，利用浏览器图像沙箱隔离脚本执行
-->
<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import type { GitImageDiff, GitImageVersion } from '../../types';

type CompareMode = 'side-by-side' | 'swipe' | 'onion';
type ImageSide = 'old' | 'new';

interface ImageDims {
  width: number;
  height: number;
}

const props = defineProps<{
  imageDiff: GitImageDiff;
  path: string;
}>();

const { t } = useI18n();

const compareMode = ref<CompareMode>('side-by-side');
/** 卷帘分割线百分比（0 = 全新图，100 = 全旧图；左侧显示修改前，右侧显示修改后） */
const swipePercent = ref(50);
/** 洋葱皮模式下新图叠加不透明度（0 ~ 100） */
const onionOpacity = ref(50);
/** 记录新旧图在浏览器解码后的真实像素尺寸 */
const dims = ref<Partial<Record<ImageSide, ImageDims>>>({});
/** 记录加载失败状态（例如损坏文件） */
const loadFailed = ref<Partial<Record<ImageSide, boolean>>>({});

/** 卷帘画布引用与拖拽状态 */
const swipeStageRef = ref<HTMLElement | null>(null);
const draggingSwipe = ref(false);

/** 全屏灯箱状态 */
const lightboxSide = ref<ImageSide | null>(null);
const lightboxActualSize = ref(false);

const oldImg = computed(() => props.imageDiff.oldImage ?? null);
const newImg = computed(() => props.imageDiff.newImage ?? null);

/** 单侧图片是否具备可渲染的 Data URL（非空且未超体积上限） */
function isRenderable(img: GitImageVersion | null): img is GitImageVersion {
  return Boolean(img && !img.tooLarge && img.dataUrl);
}

const hasBothSides = computed(() => Boolean(oldImg.value && newImg.value));
/** 仅当新旧两张图均存在且都未超限时，开放卷帘与洋葱皮对比模式 */
const canOverlayCompare = computed(() => isRenderable(oldImg.value) && isRenderable(newImg.value));

/** 格式化文件字节体积为人类可读文本 */
function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return '0 B';
  if (bytes < 1024) return `${bytes} B`;
  const kb = bytes / 1024;
  if (kb < 1024) return `${kb.toFixed(kb >= 100 ? 0 : 1)} KB`;
  const mb = kb / 1024;
  return `${mb.toFixed(mb >= 100 ? 0 : 2)} MB`;
}

/** 提取简短格式标签（如 PNG / JPEG / SVG） */
const formatBadge = computed(() => {
  const mime = newImg.value?.mimeType || oldImg.value?.mimeType || '';
  if (mime === 'image/svg+xml') return 'SVG';
  if (mime === 'image/x-icon') return 'ICO';
  const sub = mime.split('/')[1];
  return sub ? sub.toUpperCase() : 'IMG';
});

/** 计算修改前后体积增减百分比摘要 */
const sizeDeltaInfo = computed<{ text: string; kind: 'inc' | 'dec' | 'same' } | null>(() => {
  if (!oldImg.value || !newImg.value) return null;
  const oldSize = oldImg.value.byteSize;
  const newSize = newImg.value.byteSize;
  const diff = newSize - oldSize;
  if (diff === 0) {
    return { text: `${formatBytes(oldSize)} (${t('git.imageSizeUnchanged')})`, kind: 'same' };
  }
  const pct = oldSize > 0 ? ((diff / oldSize) * 100).toFixed(1) : null;
  const sign = diff > 0 ? '+' : '';
  const suffix = pct !== null ? ` (${sign}${pct}%)` : '';
  return {
    text: `${formatBytes(oldSize)} -> ${formatBytes(newSize)}${suffix}`,
    kind: diff > 0 ? 'inc' : 'dec',
  };
});

/** 若新旧图分辨率发生变化，在卷帘/叠加模式下方提示像素尺寸变化 */
const dimsDeltaText = computed(() => {
  const o = dims.value.old;
  const n = dims.value.new;
  if (!o || !n) return '';
  if (o.width === n.width && o.height === n.height) {
    return `${n.width} x ${n.height} px`;
  }
  return `${o.width} x ${o.height} px -> ${n.width} x ${n.height} px`;
});

function formatMeta(side: ImageSide, img: GitImageVersion | null): string {
  if (!img) return '';
  const parts: string[] = [];
  const d = dims.value[side];
  if (d) {
    parts.push(`${d.width} x ${d.height} px`);
  }
  parts.push(formatBytes(img.byteSize));
  return parts.join(' · ');
}

function handleImageLoad(side: ImageSide, event: Event) {
  const el = event.target as HTMLImageElement | null;
  if (!el) return;
  loadFailed.value = { ...loadFailed.value, [side]: false };
  if (el.naturalWidth > 0 && el.naturalHeight > 0) {
    dims.value = {
      ...dims.value,
      [side]: { width: el.naturalWidth, height: el.naturalHeight },
    };
  }
}

function handleImageError(side: ImageSide) {
  loadFailed.value = { ...loadFailed.value, [side]: true };
}

/** 根据鼠标/触控点相对卷帘容器的水平位置更新分割线百分比 */
function updateSwipeFromClientX(clientX: number) {
  const el = swipeStageRef.value;
  if (!el) return;
  const rect = el.getBoundingClientRect();
  if (rect.width <= 0) return;
  const ratio = ((clientX - rect.left) / rect.width) * 100;
  swipePercent.value = Math.round(Math.min(100, Math.max(0, ratio)));
}

function onSwipePointerDown(event: PointerEvent) {
  const el = swipeStageRef.value;
  if (!el) return;
  draggingSwipe.value = true;
  el.setPointerCapture?.(event.pointerId);
  updateSwipeFromClientX(event.clientX);
}

function onSwipePointerMove(event: PointerEvent) {
  if (!draggingSwipe.value) return;
  updateSwipeFromClientX(event.clientX);
}

function onSwipePointerUp(event: PointerEvent) {
  if (!draggingSwipe.value) return;
  draggingSwipe.value = false;
  swipeStageRef.value?.releasePointerCapture?.(event.pointerId);
}

// === 全屏灯箱控制 ===

const activeLightboxImage = computed<GitImageVersion | null>(() => {
  if (lightboxSide.value === 'old') return oldImg.value;
  if (lightboxSide.value === 'new') return newImg.value;
  return null;
});

function openLightbox(side: ImageSide) {
  const target = side === 'old' ? oldImg.value : newImg.value;
  if (!isRenderable(target)) return;
  lightboxSide.value = side;
  lightboxActualSize.value = false;
}

function closeLightbox() {
  lightboxSide.value = null;
  lightboxActualSize.value = false;
}

function handleLightboxKeydown(event: KeyboardEvent) {
  if (!lightboxSide.value) return;
  if (event.key === 'Escape') {
    event.preventDefault();
    closeLightbox();
  } else if (event.key === 'ArrowLeft' && isRenderable(oldImg.value)) {
    lightboxSide.value = 'old';
  } else if (event.key === 'ArrowRight' && isRenderable(newImg.value)) {
    lightboxSide.value = 'new';
  }
}

watch(lightboxSide, (side, prevSide) => {
  if (side && !prevSide) {
    window.addEventListener('keydown', handleLightboxKeydown);
  } else if (!side && prevSide) {
    window.removeEventListener('keydown', handleLightboxKeydown);
  }
});

/** 切换文件或刷新 Diff 数据时重置局部交互状态，避免残留上一张图的分辨率或灯箱 */
watch(
  () => [props.path, props.imageDiff],
  () => {
    dims.value = {};
    loadFailed.value = {};
    swipePercent.value = 50;
    onionOpacity.value = 50;
    if (!canOverlayCompare.value) {
      compareMode.value = 'side-by-side';
    }
    closeLightbox();
  },
);

onBeforeUnmount(() => {
  window.removeEventListener('keydown', handleLightboxKeydown);
});
</script>

<template>
  <div class="image-diff-view">
    <!-- 顶部对比工具条：格式标签、体积变化与对比模式切换 -->
    <div class="image-diff-toolbar">
      <div class="toolbar-meta">
        <span class="format-badge">{{ formatBadge }}</span>
        <span
          v-if="!oldImg && newImg"
          class="change-pill kind-added"
        >{{ t('git.imageAddedBadge') }}</span>
        <span
          v-else-if="oldImg && !newImg"
          class="change-pill kind-deleted"
        >{{ t('git.imageDeletedBadge') }}</span>
        <span
          v-if="sizeDeltaInfo"
          class="size-delta"
          :class="`delta-${sizeDeltaInfo.kind}`"
        >{{ sizeDeltaInfo.text }}</span>
        <span v-else-if="newImg" class="size-delta">{{ formatBytes(newImg.byteSize) }}</span>
        <span v-else-if="oldImg" class="size-delta">{{ formatBytes(oldImg.byteSize) }}</span>
      </div>

      <div class="toolbar-actions">
        <!-- 仅当新旧图均存在且可渲染时，展示三模式切换胶囊 -->
        <div v-if="canOverlayCompare" class="mode-switcher" role="tablist">
          <button
            type="button"
            class="mode-btn"
            :class="{ active: compareMode === 'side-by-side' }"
            role="tab"
            :aria-selected="compareMode === 'side-by-side'"
            @click="compareMode = 'side-by-side'"
          >{{ t('git.imageModeSideBySide') }}</button>
          <button
            type="button"
            class="mode-btn"
            :class="{ active: compareMode === 'swipe' }"
            role="tab"
            :aria-selected="compareMode === 'swipe'"
            @click="compareMode = 'swipe'"
          >{{ t('git.imageModeSwipe') }}</button>
          <button
            type="button"
            class="mode-btn"
            :class="{ active: compareMode === 'onion' }"
            role="tab"
            :aria-selected="compareMode === 'onion'"
            @click="compareMode = 'onion'"
          >{{ t('git.imageModeOnion') }}</button>
        </div>

        <button
          v-if="isRenderable(newImg) || isRenderable(oldImg)"
          type="button"
          class="zoom-trigger-btn"
          :title="t('git.imageZoomOpen')"
          @click="openLightbox(isRenderable(newImg) ? 'new' : 'old')"
        >
          <svg viewBox="0 0 24 24" width="13" height="13" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <polyline points="15 3 21 3 21 9"></polyline>
            <polyline points="9 21 3 21 3 15"></polyline>
            <line x1="21" y1="3" x2="14" y2="10"></line>
            <line x1="3" y1="21" x2="10" y2="14"></line>
          </svg>
          <span>{{ t('git.imageZoomShort') }}</span>
        </button>
      </div>
    </div>

    <!-- 主内容区 -->
    <div class="image-diff-body">
      <!-- 模式 1：单图（新增/删除）或并排对比 -->
      <div
        v-if="!canOverlayCompare || compareMode === 'side-by-side'"
        class="side-by-side-grid"
        :class="{ single: !hasBothSides }"
      >
        <!-- 修改前卡片 -->
        <section v-if="oldImg" class="image-card card-old">
          <header class="card-head">
            <span class="card-label label-old">{{ t('git.imageBefore') }}</span>
            <span class="card-meta">{{ formatMeta('old', oldImg) }}</span>
          </header>
          <div class="card-canvas checkerboard">
            <div v-if="oldImg.tooLarge" class="image-notice">
              {{ t('git.imageTooLargeHint', { size: formatBytes(oldImg.byteSize) }) }}
            </div>
            <div v-else-if="loadFailed.old" class="image-notice">
              {{ t('git.imageLoadFailed') }}
            </div>
            <img
              v-else
              :src="oldImg.dataUrl"
              :alt="`${path} (${t('git.imageBefore')})`"
              class="preview-img clickable"
              @load="handleImageLoad('old', $event)"
              @error="handleImageError('old')"
              @click="openLightbox('old')"
            />
          </div>
        </section>

        <!-- 修改后卡片 -->
        <section v-if="newImg" class="image-card card-new">
          <header class="card-head">
            <span class="card-label label-new">{{ t('git.imageAfter') }}</span>
            <span class="card-meta">{{ formatMeta('new', newImg) }}</span>
          </header>
          <div class="card-canvas checkerboard">
            <div v-if="newImg.tooLarge" class="image-notice">
              {{ t('git.imageTooLargeHint', { size: formatBytes(newImg.byteSize) }) }}
            </div>
            <div v-else-if="loadFailed.new" class="image-notice">
              {{ t('git.imageLoadFailed') }}
            </div>
            <img
              v-else
              :src="newImg.dataUrl"
              :alt="`${path} (${t('git.imageAfter')})`"
              class="preview-img clickable"
              @load="handleImageLoad('new', $event)"
              @error="handleImageError('new')"
              @click="openLightbox('new')"
            />
          </div>
        </section>
      </div>

      <!-- 模式 2：卷帘对比（左右拖拽分隔线） -->
      <div v-else-if="compareMode === 'swipe' && oldImg && newImg" class="overlay-compare-wrap">
        <div
          ref="swipeStageRef"
          class="swipe-stage checkerboard"
          :class="{ dragging: draggingSwipe }"
          @pointerdown="onSwipePointerDown"
          @pointermove="onSwipePointerMove"
          @pointerup="onSwipePointerUp"
          @pointercancel="onSwipePointerUp"
        >
          <!-- 底层：修改后（右侧露出） -->
          <img
            :src="newImg.dataUrl"
            :alt="`${path} (${t('git.imageAfter')})`"
            class="stage-base-img"
            draggable="false"
            @load="handleImageLoad('new', $event)"
          />
          <!-- 上层：修改前（按 swipePercent 裁剪露出左侧） -->
          <img
            :src="oldImg.dataUrl"
            :alt="`${path} (${t('git.imageBefore')})`"
            class="stage-overlay-img"
            :style="{ clipPath: `inset(0 ${100 - swipePercent}% 0 0)` }"
            draggable="false"
            @load="handleImageLoad('old', $event)"
          />
          <!-- 垂直分隔线与拖拽手柄 -->
          <div class="swipe-divider" :style="{ left: `${swipePercent}%` }">
            <div class="swipe-handle" aria-hidden="true">
              <svg viewBox="0 0 24 24" width="14" height="14" stroke="currentColor" stroke-width="2.2" fill="none" stroke-linecap="round" stroke-linejoin="round">
                <polyline points="8 7 3 12 8 17"></polyline>
                <polyline points="16 7 21 12 16 17"></polyline>
              </svg>
            </div>
          </div>
          <span class="corner-badge badge-left label-old">{{ t('git.imageBefore') }}</span>
          <span class="corner-badge badge-right label-new">{{ t('git.imageAfter') }}</span>
        </div>

        <div class="slider-control-bar">
          <span class="slider-end label-old">{{ t('git.imageBefore') }}</span>
          <input
            v-model.number="swipePercent"
            type="range"
            min="0"
            max="100"
            class="compare-range"
            :aria-label="t('git.imageModeSwipe')"
          />
          <span class="slider-end label-new">{{ t('git.imageAfter') }}</span>
          <span v-if="dimsDeltaText" class="dims-delta">{{ dimsDeltaText }}</span>
        </div>
      </div>

      <!-- 模式 3：洋葱皮叠加对比（透明度渐变） -->
      <div v-else-if="compareMode === 'onion' && oldImg && newImg" class="overlay-compare-wrap">
        <div class="onion-stage checkerboard">
          <img
            :src="oldImg.dataUrl"
            :alt="`${path} (${t('git.imageBefore')})`"
            class="stage-base-img"
            draggable="false"
            @load="handleImageLoad('old', $event)"
          />
          <img
            :src="newImg.dataUrl"
            :alt="`${path} (${t('git.imageAfter')})`"
            class="stage-overlay-img"
            :style="{ opacity: onionOpacity / 100 }"
            draggable="false"
            @load="handleImageLoad('new', $event)"
          />
          <span class="corner-badge badge-left label-old">{{ t('git.imageBefore') }}</span>
          <span class="corner-badge badge-right label-new">
            {{ t('git.imageAfter') }} {{ onionOpacity }}%
          </span>
        </div>

        <div class="slider-control-bar">
          <button type="button" class="preset-pct-btn" @click="onionOpacity = 0">0%</button>
          <input
            v-model.number="onionOpacity"
            type="range"
            min="0"
            max="100"
            class="compare-range"
            :aria-label="t('git.imageModeOnion')"
          />
          <button type="button" class="preset-pct-btn" @click="onionOpacity = 50">50%</button>
          <button type="button" class="preset-pct-btn" @click="onionOpacity = 100">100%</button>
          <span v-if="dimsDeltaText" class="dims-delta">{{ dimsDeltaText }}</span>
        </div>
      </div>
    </div>

    <!-- 全屏灯箱弹窗 -->
    <Teleport to="body">
      <div
        v-if="lightboxSide && activeLightboxImage"
        class="image-lightbox-overlay"
        role="dialog"
        aria-modal="true"
        :aria-label="path"
        @click.self="closeLightbox"
      >
        <div class="lightbox-shell">
          <header class="lightbox-header">
            <div class="lightbox-title-group">
              <span
                class="card-label"
                :class="lightboxSide === 'old' ? 'label-old' : 'label-new'"
              >{{ lightboxSide === 'old' ? t('git.imageBefore') : t('git.imageAfter') }}</span>
              <span class="lightbox-path" :title="path">{{ path }}</span>
              <span class="lightbox-meta">{{ formatMeta(lightboxSide, activeLightboxImage) }}</span>
            </div>
            <div class="lightbox-controls">
              <div v-if="canOverlayCompare" class="mode-switcher">
                <button
                  type="button"
                  class="mode-btn"
                  :class="{ active: lightboxSide === 'old' }"
                  @click="lightboxSide = 'old'"
                >{{ t('git.imageBefore') }}</button>
                <button
                  type="button"
                  class="mode-btn"
                  :class="{ active: lightboxSide === 'new' }"
                  @click="lightboxSide = 'new'"
                >{{ t('git.imageAfter') }}</button>
              </div>
              <button
                type="button"
                class="lightbox-btn"
                @click="lightboxActualSize = !lightboxActualSize"
              >{{ lightboxActualSize ? t('git.imageFitScreen') : t('git.imageActualSize') }}</button>
              <button
                type="button"
                class="lightbox-close-btn"
                :title="t('settings.close')"
                @click="closeLightbox"
              >
                <svg viewBox="0 0 24 24" width="16" height="16" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                  <line x1="18" y1="6" x2="6" y2="18"></line>
                  <line x1="6" y1="6" x2="18" y2="18"></line>
                </svg>
              </button>
            </div>
          </header>

          <div
            class="lightbox-canvas checkerboard"
            :class="{ 'actual-size': lightboxActualSize }"
            @click.self="closeLightbox"
          >
            <img
              :src="activeLightboxImage.dataUrl"
              :alt="path"
              class="lightbox-img"
              :class="{ 'actual-size': lightboxActualSize }"
            />
          </div>
        </div>
      </div>
    </Teleport>
  </div>
</template>

<style scoped>
.image-diff-view {
  flex: 1;
  min-height: 0;
  display: flex;
  flex-direction: column;
  overflow: hidden;
}

.image-diff-toolbar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 8px 12px;
  padding: 7px 12px;
  border-bottom: 1px solid var(--glass-border-subtle);
  background: var(--bg-panel);
  flex-shrink: 0;
}

.toolbar-meta {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}

.format-badge {
  font-family: var(--font-mono);
  font-size: 0.68rem;
  font-weight: 700;
  padding: 1px 6px;
  border-radius: 4px;
  background: var(--surface-1);
  border: 1px solid var(--glass-border-subtle);
  color: var(--text-soft);
}

.change-pill {
  font-size: 0.7rem;
  font-weight: 600;
  padding: 1px 7px;
  border-radius: 999px;
}

.change-pill.kind-added {
  background: rgba(22, 163, 74, 0.14);
  color: #16a34a;
}

.change-pill.kind-deleted {
  background: rgba(220, 38, 38, 0.14);
  color: #dc2626;
}

.size-delta {
  font-family: var(--font-mono);
  font-size: 0.72rem;
  color: var(--text-muted);
}

.size-delta.delta-inc {
  color: #d97706;
}

.size-delta.delta-dec {
  color: #16a34a;
}

.toolbar-actions {
  display: inline-flex;
  align-items: center;
  gap: 8px;
}

.mode-switcher {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  padding: 2px;
  border-radius: var(--radius-sm, 6px);
  background: var(--surface-1);
  border: 1px solid var(--glass-border-subtle);
}

.mode-btn {
  border: 0;
  background: transparent;
  color: var(--text-muted);
  font: inherit;
  font-size: 0.72rem;
  font-weight: 500;
  padding: 3px 9px;
  border-radius: 4px;
  cursor: pointer;
  transition: background-color var(--transition-fast), color var(--transition-fast);
}

.mode-btn:hover {
  color: var(--text-main);
}

.mode-btn.active {
  background: var(--bg-panel);
  color: var(--text-main);
  font-weight: 600;
  box-shadow: 0 1px 2px rgba(0, 0, 0, 0.08);
}

.zoom-trigger-btn {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  border: 1px solid var(--glass-border-subtle);
  background: var(--surface-1);
  color: var(--text-soft);
  font: inherit;
  font-size: 0.72rem;
  padding: 3px 9px;
  border-radius: var(--radius-sm, 6px);
  cursor: pointer;
  transition: border-color var(--transition-fast), color var(--transition-fast), background-color var(--transition-fast);
}

.zoom-trigger-btn:hover {
  color: var(--text-main);
  border-color: color-mix(in srgb, var(--accent-blue) 45%, transparent);
  background: var(--bg-hover);
}

.image-diff-body {
  flex: 1;
  min-height: 0;
  overflow: auto;
  padding: 14px;
  display: flex;
  flex-direction: column;
}

/* 通用透明棋盘格底纹：兼容浅/深色主题，方便辨认透明 PNG 与 SVG 边缘 */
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

/* === 模式 1：并排 / 单图 === */
.side-by-side-grid {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 14px;
  flex: 1;
  min-height: 0;
  align-content: start;
}

.side-by-side-grid.single {
  grid-template-columns: minmax(0, 1fr);
}

@media (max-width: 860px) {
  .side-by-side-grid {
    grid-template-columns: minmax(0, 1fr);
  }
}

.image-card {
  display: flex;
  flex-direction: column;
  border-radius: var(--radius-md);
  border: 1px solid var(--glass-border-subtle);
  background: var(--bg-panel);
  overflow: hidden;
  min-width: 0;
}

.image-card.card-old {
  border-color: rgba(220, 38, 38, 0.28);
}

.image-card.card-new {
  border-color: rgba(22, 163, 74, 0.3);
}

.card-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 6px 10px;
  background: var(--surface-1);
  border-bottom: 1px solid var(--glass-border-subtle);
}

.card-label {
  font-size: 0.72rem;
  font-weight: 600;
  padding: 1px 7px;
  border-radius: 999px;
}

.label-old {
  background: rgba(220, 38, 38, 0.14);
  color: #dc2626;
}

.label-new {
  background: rgba(22, 163, 74, 0.14);
  color: #16a34a;
}

.card-meta {
  font-family: var(--font-mono);
  font-size: 0.7rem;
  color: var(--text-muted);
  white-space: nowrap;
}

.card-canvas {
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 14px;
  min-height: 220px;
}

.preview-img {
  display: block;
  max-width: 100%;
  max-height: 60vh;
  width: auto;
  height: auto;
  object-fit: contain;
  border-radius: 4px;
  box-shadow: 0 2px 10px rgba(0, 0, 0, 0.12);
}

.preview-img.clickable {
  cursor: zoom-in;
}

.image-notice {
  padding: 24px 16px;
  text-align: center;
  font-size: 0.8rem;
  color: var(--text-muted);
}

/* === 模式 2 & 3：卷帘 / 洋葱皮叠加 === */
.overlay-compare-wrap {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 12px;
  flex: 1;
  min-height: 0;
}

.swipe-stage,
.onion-stage {
  position: relative;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  max-width: 100%;
  border-radius: var(--radius-md);
  border: 1px solid var(--glass-border-subtle);
  overflow: hidden;
  user-select: none;
  box-shadow: 0 2px 12px rgba(0, 0, 0, 0.1);
}

.swipe-stage {
  cursor: ew-resize;
  touch-action: none;
}

.stage-base-img {
  display: block;
  max-width: 100%;
  max-height: 62vh;
  width: auto;
  height: auto;
  pointer-events: none;
}

.stage-overlay-img {
  position: absolute;
  inset: 0;
  width: 100%;
  height: 100%;
  object-fit: contain;
  pointer-events: none;
}

.swipe-divider {
  position: absolute;
  top: 0;
  bottom: 0;
  width: 2px;
  margin-left: -1px;
  background: var(--accent-blue);
  box-shadow: 0 0 0 1px rgba(0, 0, 0, 0.2);
  pointer-events: none;
}

.swipe-handle {
  position: absolute;
  top: 50%;
  left: 50%;
  transform: translate(-50%, -50%);
  width: 28px;
  height: 28px;
  border-radius: 999px;
  background: var(--bg-panel);
  border: 1.5px solid var(--accent-blue);
  color: var(--accent-blue);
  display: flex;
  align-items: center;
  justify-content: center;
  box-shadow: 0 2px 8px rgba(0, 0, 0, 0.24);
}

.corner-badge {
  position: absolute;
  top: 10px;
  font-size: 0.7rem;
  font-weight: 600;
  padding: 2px 8px;
  border-radius: 999px;
  backdrop-filter: blur(6px);
  pointer-events: none;
}

.badge-left {
  left: 10px;
}

.badge-right {
  right: 10px;
}

.slider-control-bar {
  display: flex;
  align-items: center;
  gap: 10px;
  width: min(560px, 100%);
  padding: 6px 12px;
  border-radius: var(--radius-md);
  background: var(--surface-1);
  border: 1px solid var(--glass-border-subtle);
}

.slider-end {
  font-size: 0.7rem;
  font-weight: 600;
  padding: 1px 6px;
  border-radius: 999px;
  flex-shrink: 0;
}

.compare-range {
  flex: 1;
  min-width: 100px;
  accent-color: var(--accent-blue);
  cursor: pointer;
}

.preset-pct-btn {
  border: 1px solid var(--glass-border-subtle);
  background: var(--bg-panel);
  color: var(--text-soft);
  font-family: var(--font-mono);
  font-size: 0.7rem;
  padding: 2px 7px;
  border-radius: 4px;
  cursor: pointer;
}

.preset-pct-btn:hover {
  color: var(--text-main);
  border-color: var(--accent-blue);
}

.dims-delta {
  font-family: var(--font-mono);
  font-size: 0.7rem;
  color: var(--text-muted);
  white-space: nowrap;
  flex-shrink: 0;
}

/* === 全屏灯箱 === */
.image-lightbox-overlay {
  position: fixed;
  inset: 0;
  z-index: 2000;
  background: rgba(0, 0, 0, 0.72);
  backdrop-filter: blur(4px);
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 24px;
}

.lightbox-shell {
  width: min(1400px, 96vw);
  height: min(920px, 92vh);
  display: flex;
  flex-direction: column;
  background: var(--bg-panel);
  border: 1px solid var(--glass-border);
  border-radius: var(--radius-lg);
  overflow: hidden;
  box-shadow: 0 20px 50px rgba(0, 0, 0, 0.45);
}

.lightbox-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 10px 14px;
  background: var(--surface-1);
  border-bottom: 1px solid var(--glass-border-subtle);
  flex-shrink: 0;
}

.lightbox-title-group {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}

.lightbox-path {
  font-family: var(--font-mono);
  font-size: 0.8rem;
  font-weight: 600;
  color: var(--text-main);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.lightbox-meta {
  font-family: var(--font-mono);
  font-size: 0.72rem;
  color: var(--text-muted);
  white-space: nowrap;
}

.lightbox-controls {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  flex-shrink: 0;
}

.lightbox-btn {
  border: 1px solid var(--glass-border-subtle);
  background: var(--bg-panel);
  color: var(--text-soft);
  font: inherit;
  font-size: 0.74rem;
  padding: 4px 10px;
  border-radius: var(--radius-sm, 6px);
  cursor: pointer;
}

.lightbox-btn:hover {
  color: var(--text-main);
  border-color: var(--accent-blue);
}

.lightbox-close-btn {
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
}

.lightbox-close-btn:hover {
  color: var(--text-main);
  background: var(--bg-hover);
}

.lightbox-canvas {
  flex: 1;
  min-height: 0;
  overflow: auto;
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 20px;
}

.lightbox-canvas.actual-size {
  align-items: flex-start;
  justify-content: flex-start;
}

.lightbox-img {
  display: block;
  max-width: 100%;
  max-height: 100%;
  width: auto;
  height: auto;
  object-fit: contain;
  border-radius: 4px;
  box-shadow: 0 4px 18px rgba(0, 0, 0, 0.25);
}

.lightbox-img.actual-size {
  max-width: none;
  max-height: none;
}
</style>
