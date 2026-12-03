/**
 * # useImageLightbox.ts — 全局图片灯箱预览服务
 *
 * 与 `useToast.ts` 同构的模块级单例服务：主对话区输入框、用户消息气泡、Agent Markdown 正文
 * 以及其他页面只需调用 `openImageLightbox()` 即可唤起同一个全屏图片预览灯箱，
 * 避免在各业务组件中重复维护弹窗状态与 DOM。
 *
 * ## Key Exports
 * - `LightboxImageItem`: 单张待预览图片的数据结构（地址 / 说明 / 标题 / 附加元信息）
 * - `lightboxState`: 只读响应式状态，供 `ImageLightbox.vue` 宿主组件消费
 * - `openImageLightbox()`: 打开灯箱并定位到指定图片索引
 * - `closeImageLightbox()`: 关闭灯箱并清空当前图片列表
 * - `selectLightboxIndex()` / `stepLightboxImage()`: 切换同组图片
 *
 * ## Constraints
 * - 模块级单例，任何组件 import 后共享同一状态；消费方只读 `lightboxState`，变更统一走导出函数
 */
import { readonly, ref } from "vue";

export interface LightboxImageItem {
  /** 图片可渲染地址（支持 blob: / data: / asset: / jarvis-attachment / https:） */
  src: string;
  /** 图片替代文本（同时作为无标题时的回退展示名） */
  alt?: string;
  /** 顶栏展示标题（如文件名或 Markdown 图片标题） */
  title?: string;
  /** 附加元信息（如压缩前后尺寸、估算 token 等） */
  meta?: string;
}

export interface ImageLightboxState {
  open: boolean;
  images: LightboxImageItem[];
  activeIndex: number;
}

const state = ref<ImageLightboxState>({
  open: false,
  images: [],
  activeIndex: 0,
});

/** 只读状态快照：供全局宿主 `ImageLightbox.vue` 渲染 */
export const lightboxState = readonly(state);

/**
 * 打开全局图片灯箱预览。
 * 自动过滤空 `src` 条目，并将初始索引安全钳位在合法范围内。
 */
export function openImageLightbox(images: LightboxImageItem[], initialIndex = 0): boolean {
  const valid = images.filter((item) => Boolean(item.src && item.src.trim()));
  if (valid.length === 0) return false;
  const clampedIndex = Math.max(0, Math.min(initialIndex, valid.length - 1));
  state.value = {
    open: true,
    images: valid,
    activeIndex: clampedIndex,
  };
  return true;
}

/** 快捷打开单张图片灯箱 */
export function openSingleImageLightbox(item: LightboxImageItem): boolean {
  return openImageLightbox([item], 0);
}

/** 关闭灯箱并释放当前列表引用 */
export function closeImageLightbox(): void {
  if (!state.value.open && state.value.images.length === 0) return;
  state.value = {
    open: false,
    images: [],
    activeIndex: 0,
  };
}

/** 跳转到当前图片组中的指定索引 */
export function selectLightboxIndex(index: number): void {
  if (!state.value.open || state.value.images.length === 0) return;
  const clamped = Math.max(0, Math.min(index, state.value.images.length - 1));
  if (clamped === state.value.activeIndex) return;
  state.value = {
    ...state.value,
    activeIndex: clamped,
  };
}

/** 相对当前索引切换上一张（-1）或下一张（+1） */
export function stepLightboxImage(delta: -1 | 1): void {
  selectLightboxIndex(state.value.activeIndex + delta);
}
