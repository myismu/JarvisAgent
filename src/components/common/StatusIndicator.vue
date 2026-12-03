<!--
# StatusIndicator.vue — 统一线性 SVG 状态指示图标

替代原先带呼吸光晕的圆点（.state-light），用克制的 IDE 风格线性 SVG 表达 Agent 三态：
- `running`：轨道 + 开口弧线匀速旋转 loading 图标（--accent-blue）
- `waiting`：静止线性暂停圆环图标（--text-warning），表达「等待用户授权/确认」
- `error`：静止线性感叹号圆环图标（--accent-red），表达「执行异常」

## Key Exports
- `StatusIndicator`: 轻量状态图标组件（props: `state`, `size`）
-->
<script setup lang="ts">
export type IndicatorState = "running" | "waiting" | "error";

withDefaults(
  defineProps<{
    /** 状态类型：运行中 / 等待授权 / 执行异常 */
    state: IndicatorState;
    /** 图标像素尺寸（宽高相等） */
    size?: number;
  }>(),
  {
    size: 13,
  },
);
</script>

<template>
  <span
    class="status-indicator"
    :class="`is-${state}`"
    :style="{ width: `${size}px`, height: `${size}px` }"
    aria-hidden="true"
  >
    <!-- 运行态：线性双层轨道 + 开口圆弧旋转 -->
    <svg
      v-if="state === 'running'"
      class="status-svg status-spinner"
      viewBox="0 0 16 16"
      :width="size"
      :height="size"
      fill="none"
    >
      <circle
        cx="8"
        cy="8"
        r="5.6"
        stroke="currentColor"
        stroke-width="1.75"
        stroke-opacity="0.22"
      />
      <path
        d="M8 2.4A5.6 5.6 0 0 1 13.6 8"
        stroke="currentColor"
        stroke-width="1.75"
        stroke-linecap="round"
      />
    </svg>

    <!-- 等待态：静止线性圆环暂停符号（区别于运行中的旋转） -->
    <svg
      v-else-if="state === 'waiting'"
      class="status-svg"
      viewBox="0 0 16 16"
      :width="size"
      :height="size"
      fill="none"
    >
      <circle
        cx="8"
        cy="8"
        r="5.8"
        stroke="currentColor"
        stroke-width="1.5"
      />
      <line
        x1="6.4"
        y1="5.6"
        x2="6.4"
        y2="10.4"
        stroke="currentColor"
        stroke-width="1.5"
        stroke-linecap="round"
      />
      <line
        x1="9.6"
        y1="5.6"
        x2="9.6"
        y2="10.4"
        stroke="currentColor"
        stroke-width="1.5"
        stroke-linecap="round"
      />
    </svg>

    <!-- 异常态：静止线性圆环感叹号 -->
    <svg
      v-else
      class="status-svg"
      viewBox="0 0 16 16"
      :width="size"
      :height="size"
      fill="none"
    >
      <circle
        cx="8"
        cy="8"
        r="5.8"
        stroke="currentColor"
        stroke-width="1.5"
      />
      <line
        x1="8"
        y1="5"
        x2="8"
        y2="8.7"
        stroke="currentColor"
        stroke-width="1.5"
        stroke-linecap="round"
      />
      <circle cx="8" cy="11.1" r="0.85" fill="currentColor" />
    </svg>
  </span>
</template>

<style scoped>
.status-indicator {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  flex-shrink: 0;
  line-height: 0;
}

.status-indicator.is-running {
  color: var(--accent-blue);
}

.status-indicator.is-waiting {
  color: var(--text-warning);
}

.status-indicator.is-error {
  color: var(--accent-red);
}

.status-svg {
  display: block;
}

.status-spinner {
  animation: statusIndicatorSpin 0.85s linear infinite;
}

@keyframes statusIndicatorSpin {
  to {
    transform: rotate(360deg);
  }
}

@media (prefers-reduced-motion: reduce) {
  .status-spinner {
    animation: none;
  }
}
</style>
