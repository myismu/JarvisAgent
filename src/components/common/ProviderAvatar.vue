<!--
# ProviderAvatar.vue — 统一模型厂商官方矢量头像组件

按需静态引入 `@lobehub/icons-static-svg` 中 9 家中国主流厂商与 3 家海外厂商的官方 SVG 矢量图标：
- Vite 构建期仅打包实际引用的 12 个 SVG 文件（离线零外网依赖）；
- 采用内联 SVG 渲染，使 `kimi-color.svg`、`xiaomimimo.svg`、`openai.svg` 中的 `currentColor`
  在浅色与暗色模式下原生自适应主题文字色，同时完整保留彩色部分；
- 通过组件级唯一前缀重写 SVG 内部的 `<linearGradient id="...">` 引用，彻底消除同页多实例渐变 ID 冲突。

## Key Exports
- 默认导出组件：`ProviderAvatar`（支持 `brand` / `size` / `framed` 属性）

## Dependencies
- Internal: `@/utils/providerIdentity`
- External: `@lobehub/icons-static-svg`, `vue`
-->
<script setup lang="ts">
import { computed, useId } from "vue";
import type { ProviderBrandId } from "../../utils/providerIdentity";

import deepseekSvg from "@lobehub/icons-static-svg/icons/deepseek-color.svg?raw";
import kimiSvg from "@lobehub/icons-static-svg/icons/kimi-color.svg?raw";
import zhipuSvg from "@lobehub/icons-static-svg/icons/zhipu-color.svg?raw";
import qwenSvg from "@lobehub/icons-static-svg/icons/qwen-color.svg?raw";
import doubaoSvg from "@lobehub/icons-static-svg/icons/doubao-color.svg?raw";
import xiaomimimoSvg from "@lobehub/icons-static-svg/icons/xiaomimimo.svg?raw";
import minimaxSvg from "@lobehub/icons-static-svg/icons/minimax-color.svg?raw";
import hunyuanSvg from "@lobehub/icons-static-svg/icons/hunyuan-color.svg?raw";
import wenxinSvg from "@lobehub/icons-static-svg/icons/wenxin-color.svg?raw";
import claudeSvg from "@lobehub/icons-static-svg/icons/claude-color.svg?raw";
import openaiSvg from "@lobehub/icons-static-svg/icons/openai.svg?raw";
import geminiSvg from "@lobehub/icons-static-svg/icons/gemini-color.svg?raw";

const props = withDefaults(
  defineProps<{
    /** 标准化厂商品牌标识 */
    brand: ProviderBrandId;
    /** 图标自身像素尺寸（单位 px） */
    size?: number;
    /** 是否套用 Codex 风格的圆角实心底座容器（适用于宫格卡片与弹窗头部） */
    framed?: boolean;
  }>(),
  {
    size: 20,
    framed: false,
  },
);

const BRAND_SVG_MAP: Record<Exclude<ProviderBrandId, "custom">, string> = {
  deepseek: deepseekSvg,
  moonshot: kimiSvg,
  zhipu: zhipuSvg,
  alibaba: qwenSvg,
  bytedance: doubaoSvg,
  xiaomi: xiaomimimoSvg,
  minimax: minimaxSvg,
  tencent: hunyuanSvg,
  baidu: wenxinSvg,
  anthropic: claudeSvg,
  openai: openaiSvg,
  google: geminiSvg,
};

/** 组件实例级唯一后缀（Vue 3.5 原生 useId），隔离同页多个 MiniMax / 文心 / Gemini 渐变 ID */
const instanceUid = useId().replace(/[^a-zA-Z0-9_-]/g, "");

/**
 * 预处理编译期静态 SVG 字符串：
 * 1. 移除内置 `<title>`，避免与外层按钮/卡片的自定义提示冲突；
 * 2. 为内部 `id="..."` 与 `url(#...)` 加上组件级唯一后缀，杜绝多实例渲染期 SVG 渐变丢失；
 * 3. 将宽高等比统一交由外层容器尺寸控制。
 */
const renderedSvg = computed<string | null>(() => {
  if (props.brand === "custom") return null;
  const raw = BRAND_SVG_MAP[props.brand];
  if (!raw) return null;

  const prefix = `${instanceUid}_`;
  return raw
    .replace(/<title>[\s\S]*?<\/title>/gi, "")
    .replace(/\bid="([^"]+)"/g, (_, id: string) => `id="${prefix}${id}"`)
    .replace(/url\(#([^)]+)\)/g, (_, id: string) => `url(#${prefix}${id})`);
});

/** 外层底座尺寸：framed 模式下按图标尺寸留出均衡视觉呼吸区 */
const frameBoxStyle = computed(() => {
  if (!props.framed) {
    return {
      width: `${props.size}px`,
      height: `${props.size}px`,
    };
  }
  const box = Math.round(props.size * 1.55);
  return {
    width: `${box}px`,
    height: `${box}px`,
  };
});

const glyphStyle = computed(() => ({
  width: `${props.size}px`,
  height: `${props.size}px`,
  fontSize: `${props.size}px`,
}));
</script>

<template>
  <span
    class="provider-avatar"
    :class="[`brand-${brand}`, { 'is-framed': framed }]"
    :style="frameBoxStyle"
    aria-hidden="true"
  >
    <!-- 官方编译期静态 SVG 图标（不含任何外部动态输入） -->
    <span v-if="renderedSvg" class="avatar-glyph" :style="glyphStyle" v-html="renderedSvg" />
    <!-- 自定义网关/未识别厂商兜底矢量图标 -->
    <svg
      v-else
      class="avatar-custom-svg"
      :width="size"
      :height="size"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      stroke-width="1.8"
      stroke-linecap="round"
      stroke-linejoin="round"
    >
      <circle cx="12" cy="12" r="3" />
      <path d="M12 2v4" />
      <path d="M12 18v4" />
      <path d="M4.93 4.93l2.83 2.83" />
      <path d="M16.24 16.24l2.83 2.83" />
      <path d="M2 12h4" />
      <path d="M18 12h4" />
      <path d="M4.93 19.07l2.83-2.83" />
      <path d="M16.24 7.76l2.83-2.83" />
    </svg>
  </span>
</template>

<style scoped>
.provider-avatar {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  flex-shrink: 0;
  color: var(--text-main);
  line-height: 1;
  user-select: none;
}

.provider-avatar.is-framed {
  background: var(--bg-panel);
  border: 1px solid var(--glass-border-subtle);
  border-radius: 9px;
  box-shadow: 0 1px 2px rgba(0, 0, 0, 0.04);
}

:global(body.dark-mode) .provider-avatar.is-framed {
  background: var(--surface-2);
  border-color: var(--glass-border);
  box-shadow: none;
}

.avatar-glyph {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  line-height: 1;
}

.avatar-glyph :deep(svg) {
  width: 100%;
  height: 100%;
  display: block;
}

.avatar-custom-svg {
  color: var(--text-muted);
  display: block;
}
</style>
