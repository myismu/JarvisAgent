<!--
# SettingSectionCard.vue — 可折叠设置分组卡片组件

封装设置页的通用折叠分组容器：支持点击标题栏展开/收起、折叠态在右侧展示当前配置摘要，
以及完整的无障碍展开状态声明（aria-expanded）。

## Key Exports
- `SettingSectionCard`: 可折叠卡片组件，支持 `v-model:expanded` 双向绑定与默认插槽
-->
<template>
  <section
    class="setting-section-card"
    :class="{ 'is-expanded': expanded }"
    :data-section="sectionId"
  >
    <!-- 整行可点击的折叠标题栏，类似手风琴（Accordion）头部按钮 -->
    <button
      type="button"
      class="section-header-btn"
      :aria-expanded="expanded"
      @click="toggle"
    >
      <span class="section-title">{{ title }}</span>
      <span class="section-header-right">
        <!-- 仅在收起态展示当前值摘要，避免展开后与下方表单项信息重复 -->
        <span
          v-if="!expanded && summary"
          class="section-summary"
          :title="summary"
        >{{ summary }}</span>
        <svg
          class="section-chevron"
          :class="{ rotated: expanded }"
          viewBox="0 0 24 24"
          width="15"
          height="15"
          fill="none"
          stroke="currentColor"
          stroke-width="2"
          stroke-linecap="round"
          stroke-linejoin="round"
          aria-hidden="true"
        >
          <polyline points="6 9 12 15 18 9" />
        </svg>
      </span>
    </button>

    <!-- 展开态内容区：通过默认插槽（slot）承接调用方传入的具体设置项 -->
    <div v-if="expanded" class="section-body">
      <slot />
    </div>
  </section>
</template>

<script setup lang="ts">
/**
 * 组件入参（Props，类似 Java 构造器参数）：
 * - title: 分组标题
 * - summary: 折叠态右侧摘要文本（可选）
 * - expanded: 是否展开，由父组件控制
 * - sectionId: 分组标识（可选），写入 DOM 的 data-section 便于定位与测试
 */
const props = defineProps<{
  title: string
  summary?: string
  expanded: boolean
  sectionId?: string
}>()

/**
 * 组件向外抛出的事件（Emits，类似回调函数）：
 * 配合父组件 `v-model:expanded` 语法更新展开状态。
 */
const emit = defineEmits<{
  (e: 'update:expanded', value: boolean): void
}>()

/** 切换当前分组的展开/收起状态 */
const toggle = () => {
  emit('update:expanded', !props.expanded)
}
</script>

<style scoped>
.setting-section-card {
  background: var(--bg-panel);
  border: 1px solid var(--glass-border-subtle);
  border-radius: var(--radius-lg);
  box-shadow: 0 1px 2px rgba(0, 0, 0, 0.02);
  overflow: visible;
  transition: border-color var(--transition-fast);
}

.setting-section-card:hover {
  border-color: var(--glass-border);
}

.section-header-btn {
  width: 100%;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 12px 16px;
  border: none;
  border-radius: var(--radius-lg);
  background: transparent;
  color: var(--text-main);
  font-family: inherit;
  text-align: left;
  cursor: pointer;
  transition: background-color var(--transition-fast), color var(--transition-fast);
}

.setting-section-card.is-expanded .section-header-btn {
  border-radius: var(--radius-lg) var(--radius-lg) 0 0;
  padding-bottom: 10px;
}

.section-header-btn:hover {
  background: color-mix(in srgb, var(--text-main) 3%, transparent);
}

.section-header-btn:focus-visible {
  outline: 2px solid var(--accent-blue);
  outline-offset: -2px;
}

.section-title {
  flex: 0 0 auto;
  font-size: 0.78rem;
  font-weight: 600;
  letter-spacing: 0.04em;
  text-transform: uppercase;
  color: var(--text-soft);
}

.setting-section-card.is-expanded .section-title {
  color: var(--text-faint);
}

.section-header-right {
  flex: 1 1 auto;
  min-width: 0;
  display: flex;
  align-items: center;
  justify-content: flex-end;
  gap: 10px;
}

.section-summary {
  min-width: 0;
  max-width: 100%;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: 0.78rem;
  font-weight: 400;
  color: var(--text-muted);
}

.section-chevron {
  flex: 0 0 auto;
  color: var(--text-muted);
  transition: transform 0.2s ease, color var(--transition-fast);
}

.section-header-btn:hover .section-chevron {
  color: var(--text-main);
}

.section-chevron.rotated {
  transform: rotate(180deg);
}

.section-body {
  padding: 0 16px 4px;
  border-top: 1px solid var(--glass-border-subtle);
}
</style>
