/**
 * # useInfiniteScroll.ts — 通用无限滚动（自动续载）组合式函数
 *
 * 监听滚动容器底部的哨兵元素（Sentinel）：当用户滚动到接近底部（默认提前 140px）且仍有更多数据时，
 * 自动触发下一批数据加载。内置防重入锁、挂载/重排自检以及非 IntersectionObserver 环境降级处理。
 *
 * ## Key Exports
 * - `useInfiniteScroll`: 无限滚动绑定函数
 *
 * ## Dependencies
 * - External: `vue`
 */
import { onBeforeUnmount, watch, type Ref } from "vue";

export interface UseInfiniteScrollOptions {
  /** 返回 true 表示当前允许加载下一批（通常为 hasMore && !loading && !loadingMore） */
  canLoadMore: () => boolean;
  /** 触发加载下一批数据的异步或同步回调 */
  onLoadMore: () => void | Promise<void>;
  /** 提前触发预加载的底部边距（默认 140px） */
  rootMargin?: string;
}

export function useInfiniteScroll(
  containerRef: Ref<HTMLElement | null>,
  sentinelRef: Ref<HTMLElement | null>,
  options: UseInfiniteScrollOptions,
) {
  let observer: IntersectionObserver | null = null;
  let boundContainer: HTMLElement | null = null;
  let inFlight = false;

  async function triggerLoad() {
    if (inFlight || !options.canLoadMore()) return;
    inFlight = true;
    try {
      await options.onLoadMore();
    } finally {
      inFlight = false;
    }
  }

  function handleScrollFallback() {
    const container = containerRef.value;
    if (!container || inFlight || !options.canLoadMore()) return;
    const remaining = container.scrollHeight - container.scrollTop - container.clientHeight;
    if (remaining <= 160) {
      void triggerLoad();
    }
  }

  function cleanup() {
    if (observer) {
      observer.disconnect();
      observer = null;
    }
    if (boundContainer) {
      boundContainer.removeEventListener("scroll", handleScrollFallback);
      boundContainer = null;
    }
  }

  function setup() {
    cleanup();
    const container = containerRef.value;
    const sentinel = sentinelRef.value;
    if (!container || !sentinel) return;

    boundContainer = container;
    container.addEventListener("scroll", handleScrollFallback, { passive: true });

    if (typeof IntersectionObserver !== "undefined") {
      observer = new IntersectionObserver(
        (entries) => {
          if (entries.some((entry) => entry.isIntersecting)) {
            void triggerLoad();
          }
        },
        {
          root: container,
          rootMargin: `0px 0px ${options.rootMargin ?? "140px"} 0px`,
          threshold: 0,
        },
      );
      observer.observe(sentinel);
    }
  }

  watch([containerRef, sentinelRef], () => {
    setup();
  }, { immediate: true, flush: "post" });

  onBeforeUnmount(() => {
    cleanup();
  });

  return {
    /** 手动触发一次边界检查（例如首批数据不足一屏时主动续载） */
    checkNow: handleScrollFallback,
  };
}
