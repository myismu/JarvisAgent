/**
 * # useProfileDragSort.ts — 模型预设列表 60/120fps 平滑拖拽排序引擎
 *
 * 采用全局 `window` Pointer Events（统一指针事件）+ GPU `translate3d` 位移 +
 * 兄弟节点实时让位动画 + 长列表边缘自动滚动，彻底消除传统元素级 `mousemove` 断流、
 * `transition: all` 粘滞拖尾与 `border-top` 布局抖动问题。
 *
 * ## Key Exports
 * - `useProfileDragSort()`: 返回拖拽响应式状态、指针事件处理与列表项位移样式计算函数
 *
 * ## Constraints
 * - 被拖拽项在 `.dragging` 期间必须禁用 CSS `transition`，保证零延迟紧贴指针
 * - 兄弟项仅在容器处于 `.is-sorting` 态时开启 `transform` 缓动，释放瞬间同步卸掉 `.is-sorting` 防止落位反跳
 */
import { computed, onUnmounted, ref, type CSSProperties } from "vue";

export interface ProfileDragSortOptions {
  /** 获取当前列表总数 */
  getCount: () => number;
  /** 当前是否禁止交互（如删除/保存请求进行中） */
  isDisabled: () => boolean;
  /** 未触发拖拽阈值（普通点击）时的选中回调 */
  onSelect: (index: number) => void;
  /** 拖拽松手且目标位置变化时的重排回调 */
  onReorder: (fromIndex: number, toIndex: number) => void;
}

/** 判定进入拖拽态的最小垂直移动距离（像素），避免轻点切换预设误触拖拽 */
const DRAG_THRESHOLD_PX = 4;
/** 触发长列表边缘自动滚动的上下感应区高度（像素） */
const AUTO_SCROLL_EDGE_PX = 28;
/** 默认兜底单行步长（仅在测试环境 DOM 几何为 0 时使用） */
const FALLBACK_ITEM_PITCH_PX = 38;

export function useProfileDragSort(options: ProfileDragSortOptions) {
  const dragIndex = ref<number | null>(null);
  const dragOverIndex = ref<number | null>(null);
  const dragOffsetY = ref(0);
  const dragMoved = ref(false);
  const itemPitch = ref(FALLBACK_ITEM_PITCH_PX);

  /** 当前是否正处于有效拖拽重排中（用于给列表容器挂 `.is-sorting` 屏蔽其他行 hover 闪烁） */
  const isSorting = computed(() => dragIndex.value !== null && dragMoved.value);

  let startClientY = 0;
  let lastClientY = 0;
  let startIndex = 0;
  let initialScrollTop = 0;
  let listEl: HTMLElement | null = null;
  let autoScrollRafId: number | null = null;
  let windowListenersBound = false;

  /** 实测列表中相邻两项的精确垂直步长（自动包含 margin-bottom 与 border，零累计误差） */
  const measureItemPitch = (itemEl: HTMLElement, container: HTMLElement | null): number => {
    if (container) {
      const items = container.querySelectorAll<HTMLElement>(".profile-item");
      if (items.length >= 2) {
        const diff =
          items[1].getBoundingClientRect().top - items[0].getBoundingClientRect().top;
        if (diff > 0) return diff;
      }
    }
    const rectHeight = itemEl.getBoundingClientRect().height;
    const baseHeight = rectHeight > 0 ? rectHeight : itemEl.offsetHeight;
    if (baseHeight > 0) {
      const style = window.getComputedStyle(itemEl);
      const mb = parseFloat(style.marginBottom) || 0;
      return baseHeight + mb;
    }
    return FALLBACK_ITEM_PITCH_PX;
  };

  /** 根据最新指针纵坐标与列表滚动补偿，刷新被拖项位移与目标让位索引 */
  const updateDragPosition = (clientY: number) => {
    if (dragIndex.value === null) return;
    lastClientY = clientY;
    const count = options.getCount();
    if (count <= 1) return;

    const scrollDelta = listEl ? listEl.scrollTop - initialScrollTop : 0;
    const rawDeltaY = clientY - startClientY + scrollDelta;

    if (!dragMoved.value) {
      if (Math.abs(rawDeltaY) < DRAG_THRESHOLD_PX) return;
      dragMoved.value = true;
      document.body.style.userSelect = "none";
      document.body.style.cursor = "grabbing";
      startAutoScrollLoop();
    }

    const pitch = itemPitch.value > 0 ? itemPitch.value : FALLBACK_ITEM_PITCH_PX;
    const minOffset = -startIndex * pitch - 6;
    const maxOffset = (count - 1 - startIndex) * pitch + 6;
    dragOffsetY.value = Math.max(minOffset, Math.min(maxOffset, rawDeltaY));

    const relativeIdx = Math.round(rawDeltaY / pitch);
    dragOverIndex.value = Math.max(0, Math.min(count - 1, startIndex + relativeIdx));
  };

  /** 长列表边缘平滑自动滚动（逐帧运行，仅在可滚动列表处于拖拽态时激活） */
  const stopAutoScrollLoop = () => {
    if (autoScrollRafId !== null) {
      cancelAnimationFrame(autoScrollRafId);
      autoScrollRafId = null;
    }
  };

  const startAutoScrollLoop = () => {
    stopAutoScrollLoop();
    const tick = () => {
      if (!dragMoved.value || dragIndex.value === null) {
        autoScrollRafId = null;
        return;
      }
      if (listEl && listEl.scrollHeight > listEl.clientHeight) {
        const rect = listEl.getBoundingClientRect();
        let scrollStep = 0;
        if (lastClientY < rect.top + AUTO_SCROLL_EDGE_PX && listEl.scrollTop > 0) {
          const ratio = Math.min(1, (rect.top + AUTO_SCROLL_EDGE_PX - lastClientY) / AUTO_SCROLL_EDGE_PX);
          scrollStep = -Math.ceil(2 + ratio * 7);
        } else if (
          lastClientY > rect.bottom - AUTO_SCROLL_EDGE_PX &&
          listEl.scrollTop + listEl.clientHeight < listEl.scrollHeight
        ) {
          const ratio = Math.min(
            1,
            (lastClientY - (rect.bottom - AUTO_SCROLL_EDGE_PX)) / AUTO_SCROLL_EDGE_PX,
          );
          scrollStep = Math.ceil(2 + ratio * 7);
        }

        if (scrollStep !== 0) {
          const prev = listEl.scrollTop;
          listEl.scrollTop += scrollStep;
          if (listEl.scrollTop !== prev) {
            updateDragPosition(lastClientY);
          }
        }
      }
      autoScrollRafId = requestAnimationFrame(tick);
    };
    autoScrollRafId = requestAnimationFrame(tick);
  };

  const unbindWindowListeners = () => {
    if (!windowListenersBound) return;
    window.removeEventListener("pointermove", handleWindowPointerMove);
    window.removeEventListener("pointerup", handleWindowPointerUp);
    window.removeEventListener("pointercancel", handleCancel);
    window.removeEventListener("keydown", handleWindowKeydown);
    windowListenersBound = false;
  };

  /** 彻底重置拖拽会话与全局样式（保证零残留） */
  const resetDragState = () => {
    stopAutoScrollLoop();
    unbindWindowListeners();
    document.body.style.userSelect = "";
    document.body.style.cursor = "";
    dragIndex.value = null;
    dragOverIndex.value = null;
    dragOffsetY.value = 0;
    dragMoved.value = false;
    listEl = null;
  };

  const handleWindowPointerMove = (e: PointerEvent) => {
    updateDragPosition(e.clientY);
  };

  const handleWindowPointerUp = () => {
    if (dragIndex.value === null) return;
    const from = startIndex;
    const to = dragOverIndex.value;
    const moved = dragMoved.value;

    // 先同步清理拖拽态，确保 Vue 在同一渲染帧卸载 `.is-sorting` 并完成数组重排，避免落位反跳动画
    resetDragState();

    if (!moved) {
      options.onSelect(from);
    } else if (to !== null && to !== from) {
      options.onReorder(from, to);
    }
  };

  const handleCancel = () => {
    if (dragIndex.value !== null) {
      resetDragState();
    }
  };

  const handleWindowKeydown = (e: KeyboardEvent) => {
    if (e.key === "Escape" && dragIndex.value !== null) {
      e.stopPropagation();
      resetDragState();
    }
  };

  /** 列表项指针按下入口：仅响应主按键并自动忽略内部复制/删除按钮 */
  const onProfilePointerDown = (e: PointerEvent, index: number) => {
    if (options.isDisabled()) return;
    // 只响应鼠标左键（触摸/手写笔 pointerType 同样 button === 0）
    if (e.button !== 0) return;
    const target = e.target as HTMLElement | null;
    if (target?.closest(".profile-actions, button")) return;

    // 只有 1 条预设时直接切换选中，不进入拖拽流程
    if (options.getCount() <= 1) {
      options.onSelect(index);
      return;
    }

    const itemEl = e.currentTarget as HTMLElement;
    listEl = itemEl.closest(".profile-list") as HTMLElement | null;
    startClientY = e.clientY;
    lastClientY = e.clientY;
    startIndex = index;
    initialScrollTop = listEl?.scrollTop ?? 0;
    itemPitch.value = measureItemPitch(itemEl, listEl);
    dragIndex.value = index;
    dragOverIndex.value = index;
    dragOffsetY.value = 0;
    dragMoved.value = false;

    if (!windowListenersBound) {
      window.addEventListener("pointermove", handleWindowPointerMove);
      window.addEventListener("pointerup", handleWindowPointerUp);
      window.addEventListener("pointercancel", handleCancel);
      window.addEventListener("keydown", handleWindowKeydown);
      windowListenersBound = true;
    }
  };

  /**
   * 计算单条预设项的实时 GPU 位移样式：
   * - 被拖拽项：紧贴鼠标纵坐标偏移 `dragOffsetY`，层级置顶；
   * - 兄弟项：按当前目标落点 `dragOverIndex` 实时上移或下移一个精准步长，平滑让出空位。
   */
  const getProfileItemStyle = (index: number): CSSProperties => {
    const from = dragIndex.value;
    if (from === null || !dragMoved.value) return {};

    if (index === from) {
      return {
        transform: `translate3d(0, ${dragOffsetY.value}px, 0)`,
        zIndex: 20,
      };
    }

    const to = dragOverIndex.value ?? from;
    const pitch = itemPitch.value;
    if (from < to && index > from && index <= to) {
      return { transform: `translate3d(0, ${-pitch}px, 0)` };
    }
    if (from > to && index >= to && index < from) {
      return { transform: `translate3d(0, ${pitch}px, 0)` };
    }
    return { transform: "translate3d(0, 0, 0)" };
  };

  onUnmounted(() => {
    resetDragState();
  });

  return {
    dragIndex,
    dragOverIndex,
    dragOffsetY,
    dragMoved,
    isSorting,
    onProfilePointerDown,
    getProfileItemStyle,
  };
}
