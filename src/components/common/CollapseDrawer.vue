<!--
# CollapseDrawer.vue — 通用抽屉式折叠过渡组件

基于 Vue `<Transition :css="false">` 显式掌控动画生命周期：
- 真实高度推拉（`0px <-> targetHeight`）+ 抽屉垂直滑移（`translateY(-8px) <-> translateY(0)`）+ 轻度透明度联动，
  确保不仅中间分组能平滑推开下方内容，位于列表最底部、下方无参照物的分组（如「独立会话」）也有清晰的抽屉进出体感；
- 仅在动画进行的 `220ms` 内临时施加 `overflow: hidden`，结束后立即清空内联样式，
  彻底避免长期 `overflow: hidden` 破坏内部 `position: sticky` 吸顶滚动的问题；
- 在元素挂载后（`onEnter`）才读取计算样式，并用 `transitionend` + 安全超时兜底 `done()`，
  同时妥善处理快速连点中断与 `prefers-reduced-motion` 系统减动效设置。

## Key Exports
- `CollapseDrawer`: 包装单个条件渲染内容（v-if / v-show）的抽屉过渡组件
-->
<script setup lang="ts">
const TRANSITION_DURATION_MS = 220;
const TRANSITION_EASING = "cubic-bezier(0.22, 1, 0.36, 1)";
const TRANSITION_VALUE = [
  `height ${TRANSITION_DURATION_MS}ms ${TRANSITION_EASING}`,
  `padding-top ${TRANSITION_DURATION_MS}ms ${TRANSITION_EASING}`,
  `padding-bottom ${TRANSITION_DURATION_MS}ms ${TRANSITION_EASING}`,
  `transform ${TRANSITION_DURATION_MS}ms ${TRANSITION_EASING}`,
  "opacity 190ms ease",
].join(", ");

const activeCleanups = new WeakMap<HTMLElement, () => void>();

const prefersReducedMotion = (): boolean => {
  return (
    typeof window !== "undefined" &&
    typeof window.matchMedia === "function" &&
    window.matchMedia("(prefers-reduced-motion: reduce)").matches
  );
};

const parsePx = (value: string): number => {
  const num = Number.parseFloat(value);
  return Number.isFinite(num) ? num : 0;
};

const cancelPendingFinish = (el: HTMLElement) => {
  const cleanup = activeCleanups.get(el);
  if (cleanup) {
    cleanup();
    activeCleanups.delete(el);
  }
};

const clearInlineStyles = (el: HTMLElement) => {
  el.style.transition = "";
  el.style.height = "";
  el.style.paddingTop = "";
  el.style.paddingBottom = "";
  el.style.transform = "";
  el.style.opacity = "";
  el.style.overflow = "";
};

/** 等待 height 过渡完成，并加兜底定时器避免测试环境或 0 高度变化时悬挂 */
const waitTransitionFinish = (el: HTMLElement, done: () => void) => {
  cancelPendingFinish(el);
  let finished = false;
  let timer: ReturnType<typeof window.setTimeout> | null = null;

  const finish = () => {
    if (finished) return;
    finished = true;
    el.removeEventListener("transitionend", onEnd);
    if (timer !== null) {
      window.clearTimeout(timer);
      timer = null;
    }
    activeCleanups.delete(el);
    done();
  };

  const onEnd = (event: TransitionEvent) => {
    if (event.target !== el) return;
    if (event.propertyName === "height" || event.propertyName === "transform") {
      finish();
    }
  };

  el.addEventListener("transitionend", onEnd);
  timer = window.setTimeout(finish, TRANSITION_DURATION_MS + 60);

  activeCleanups.set(el, () => {
    finished = true;
    el.removeEventListener("transitionend", onEnd);
    if (timer !== null) {
      window.clearTimeout(timer);
      timer = null;
    }
  });
};

const onEnter = (rawEl: Element, done: () => void) => {
  const el = rawEl as HTMLElement;
  cancelPendingFinish(el);
  if (prefersReducedMotion()) {
    clearInlineStyles(el);
    done();
    return;
  }

  // 此时元素已挂载进 DOM，先清掉可能残留的内联样式再测量真实目标高度与上下 padding
  clearInlineStyles(el);
  const cs = window.getComputedStyle(el);
  const targetPaddingTop = cs.paddingTop;
  const targetPaddingBottom = cs.paddingBottom;
  const padY = parsePx(targetPaddingTop) + parsePx(targetPaddingBottom);
  const measuredHeight = el.getBoundingClientRect().height || el.scrollHeight;
  const targetHeight =
    cs.boxSizing === "border-box"
      ? measuredHeight
      : Math.max(0, measuredHeight - padY);

  // 锁定抽屉收起起点（0 高度 + 轻微上移 + 透明）并强制回流提交首帧
  el.style.transition = "none";
  el.style.overflow = "hidden";
  el.style.height = "0px";
  el.style.paddingTop = "0px";
  el.style.paddingBottom = "0px";
  el.style.transform = "translateY(-8px)";
  el.style.opacity = "0";
  void el.offsetHeight;

  // 延后到下一动画帧启动展开过渡，确保 WebView2 对刚挂载节点已提交首帧样式，不会跳过动画
  let cancelled = false;
  const rafId = window.requestAnimationFrame(() => {
    if (cancelled) return;
    el.style.transition = TRANSITION_VALUE;
    el.style.height = `${targetHeight}px`;
    el.style.paddingTop = targetPaddingTop;
    el.style.paddingBottom = targetPaddingBottom;
    el.style.transform = "translateY(0)";
    el.style.opacity = "1";
    waitTransitionFinish(el, done);
  });

  activeCleanups.set(el, () => {
    cancelled = true;
    window.cancelAnimationFrame(rafId);
  });
};

const onAfterEnter = (rawEl: Element) => {
  const el = rawEl as HTMLElement;
  cancelPendingFinish(el);
  clearInlineStyles(el);
};

const onEnterCancelled = (rawEl: Element) => {
  const el = rawEl as HTMLElement;
  cancelPendingFinish(el);
  el.style.transition = "";
};

const onLeave = (rawEl: Element, done: () => void) => {
  const el = rawEl as HTMLElement;
  cancelPendingFinish(el);
  if (prefersReducedMotion()) {
    clearInlineStyles(el);
    done();
    return;
  }

  // 从当前视觉高度起手（兼容展开完整态或半途中止态），确保无缝合拢
  const cs = window.getComputedStyle(el);
  const rectHeight = el.getBoundingClientRect().height || el.scrollHeight;
  const padY = parsePx(cs.paddingTop) + parsePx(cs.paddingBottom);
  const startHeight =
    cs.boxSizing === "border-box"
      ? rectHeight
      : Math.max(0, rectHeight - padY);

  el.style.transition = "none";
  el.style.overflow = "hidden";
  el.style.height = `${startHeight}px`;
  el.style.paddingTop = cs.paddingTop;
  el.style.paddingBottom = cs.paddingBottom;
  el.style.transform = cs.transform === "none" ? "translateY(0)" : cs.transform;
  el.style.opacity = cs.opacity || "1";
  void el.offsetHeight;

  el.style.transition = TRANSITION_VALUE;
  el.style.height = "0px";
  el.style.paddingTop = "0px";
  el.style.paddingBottom = "0px";
  el.style.transform = "translateY(-8px)";
  el.style.opacity = "0";

  waitTransitionFinish(el, done);
};

const onAfterLeave = (rawEl: Element) => {
  const el = rawEl as HTMLElement;
  cancelPendingFinish(el);
  clearInlineStyles(el);
};

const onLeaveCancelled = (rawEl: Element) => {
  const el = rawEl as HTMLElement;
  cancelPendingFinish(el);
  clearInlineStyles(el);
};
</script>

<template>
  <Transition
    :css="false"
    @enter="onEnter"
    @after-enter="onAfterEnter"
    @enter-cancelled="onEnterCancelled"
    @leave="onLeave"
    @after-leave="onAfterLeave"
    @leave-cancelled="onLeaveCancelled"
  >
    <slot />
  </Transition>
</template>
