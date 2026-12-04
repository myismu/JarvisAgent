<!--
# ModelSelectorMenu.vue — 输入栏高质感模型与思考深度级联选择器

提供输入栏左下角的极简双色模型触发器、单行高密度模型主浮层卡片、以及右侧孪生竖向勾选
级联子菜单（思考强度与上下文窗口），严格按模型注册表声明的厂商原文渲染档位。

## Key Exports
- 默认导出组件：模型选择器浮层与级联菜单

## Dependencies
- Internal: `@/composables/input/useProfileSwitcher`, `@/types`
- External: `vue`, `vue-i18n`

## Constraints
- 思考强度档位文案必须直接展示注册表厂商原文，禁止转译或改写大小写
- 左右浮层之间通过伪元素透明桥接区防斜向移动误关，并做视口底边夹紧定位
-->
<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import type { ProfileMenuRowMeta } from "../../composables/input/useProfileSwitcher";
import type { ModelProfile } from "../../types";
import { resolveProfileBrand } from "../../utils/providerIdentity";
import ProviderAvatar from "../common/ProviderAvatar.vue";

interface ContextWindowOption {
  value: number | null;
  label: string;
}

const props = defineProps<{
  open: boolean;
  profiles: ModelProfile[];
  activeProfileId?: string | null;
  activeBadge: string;
  hoveredProfile: ModelProfile | null;
  hoveredProfileId: string | null;
  hoveredContextWindowOptions: ContextWindowOption[];
  hoveredContextWindowLabel: string;
  hoveredThinkingEffortValues: string[];
  isHoveredActiveProfile: boolean;
  hasHoveredSubmenuContent: boolean;
  isThinkingActive: boolean;
  isThinkingForced: boolean;
  getProfileRowMeta: (profile: ModelProfile) => ProfileMenuRowMeta;
  isHoveredContextActive: (value: number | null) => boolean;
  isHoveredEffortActive: (level: string | null) => boolean;
}>();

const emit = defineEmits<{
  (e: "toggle"): void;
  (e: "close"): void;
  (e: "select-profile", id: string): void;
  (e: "hover-profile", id: string, event: MouseEvent): void;
  (e: "cancel-submenu-close"): void;
  (e: "schedule-submenu-close"): void;
  (e: "select-context-window", tokens: number | null): void;
  (e: "select-thinking-effort", level: string | null): void;
  (e: "open-presets"): void;
}>();

const { t } = useI18n();

const shellRef = ref<HTMLElement | null>(null);
const menuListRef = ref<HTMLElement | null>(null);
const submenuRef = ref<HTMLElement | null>(null);
const submenuTopPx = ref(0);
const lastHoveredItemEl = ref<HTMLElement | null>(null);
/** 当前悬停展开说明浮层的图标标识（使用自定义浮层取代 WebView2 下延迟或不显示的原生 title） */
const activeInfoTip = ref<"effort" | "context" | null>(null);

const activeProfile = computed(
  () => props.profiles.find((p) => p.id === props.activeProfileId) ?? null,
);

const activeProfileName = computed(
  () => activeProfile.value?.name || t("input.selectModel"),
);

const isEffortControlDisabled = computed(
  () => props.isHoveredActiveProfile && !props.isThinkingActive && !props.isThinkingForced,
);

/** 根据当前悬停行与子菜单实际高度，计算贴齐且不超出视口底部的纵向偏移 */
const alignSubmenuPosition = async () => {
  await nextTick();
  const shellEl = shellRef.value;
  const itemEl = lastHoveredItemEl.value;
  if (!shellEl || !itemEl) return;

  const shellRect = shellEl.getBoundingClientRect();
  const itemRect = itemEl.getBoundingClientRect();
  const submenuHeight = submenuRef.value?.offsetHeight ?? 0;

  // 默认顶部略高于悬停行 6px，与主卡片内边距对齐
  const desiredTop = itemRect.top - shellRect.top - 6;

  if (submenuHeight <= 0) {
    submenuTopPx.value = Math.max(0, Math.round(desiredTop));
    return;
  }

  // 同时约束不低于主卡片底边（允许微超出 6px）且不超出窗口可视底边
  const maxTopByShell = shellRect.height - submenuHeight + 6;
  const maxTopByViewport = window.innerHeight - 16 - shellRect.top - submenuHeight;
  const maxTop = Math.min(maxTopByShell, maxTopByViewport);

  submenuTopPx.value = Math.max(0, Math.round(Math.min(desiredTop, maxTop)));
};

const handleRowEnter = (profile: ModelProfile, event: MouseEvent) => {
  const meta = props.getProfileRowMeta(profile);
  lastHoveredItemEl.value = event.currentTarget as HTMLElement | null;
  if (!meta.hasSubmenu) {
    // 无可配置子菜单的项直接收起旧子面板，避免残留上一个模型的档位
    emit("schedule-submenu-close");
    return;
  }
  emit("hover-profile", profile.id, event);
  void alignSubmenuPosition();
};

const handleRowClick = (profileId: string) => {
  emit("select-profile", profileId);
};

const handleKeydown = (e: KeyboardEvent) => {
  if (e.key === "Escape" && props.open) {
    e.stopPropagation();
    emit("close");
  }
};

watch(
  () => [
    props.hoveredProfileId,
    props.hoveredThinkingEffortValues.length,
    props.hoveredContextWindowOptions.length,
  ],
  () => {
    if (props.hoveredProfileId && props.hasHoveredSubmenuContent) {
      void alignSubmenuPosition();
    }
  },
);

watch(
  () => props.open,
  async (isOpen) => {
    if (!isOpen) {
      lastHoveredItemEl.value = null;
      activeInfoTip.value = null;
      return;
    }
    await nextTick();
    const listEl = menuListRef.value;
    const shellEl = shellRef.value;
    if (!listEl) return;

    // 动态适配小窗口剩余可视高度，避免菜单顶部超出窗口上边界
    const btnEl = shellEl?.parentElement?.querySelector<HTMLElement>(".profile-btn");
    if (btnEl) {
      const spaceAbove = btnEl.getBoundingClientRect().top - 22;
      const chromeHeight = 78; // 顶部标题 + 底部单行预设管理入口
      const maxListHeight = Math.max(120, Math.min(340, Math.floor(spaceAbove - chromeHeight)));
      listEl.style.maxHeight = `${maxListHeight}px`;
    }

    const activeEl = listEl.querySelector<HTMLElement>(".model-menu-row.active");
    activeEl?.scrollIntoView({ block: "nearest" });
  },
);

onMounted(() => {
  window.addEventListener("keydown", handleKeydown);
});

onBeforeUnmount(() => {
  window.removeEventListener("keydown", handleKeydown);
});

defineExpose({
  menuListRef,
});
</script>

<template>
  <div class="profile-selector">
    <!-- 左下角触发器：极简双色排版（预设主名 + 次级生效档位 + 细下箭头） -->
    <button
      type="button"
      class="profile-btn"
      :class="{ open }"
      :aria-expanded="open"
      aria-haspopup="menu"
      @click="emit('toggle')"
    >
      <ProviderAvatar
        v-if="activeProfile"
        class="trigger-avatar"
        :brand="resolveProfileBrand(activeProfile)"
        :size="14"
      />
      <span class="trigger-name">{{ activeProfileName }}</span>
      <span v-if="activeBadge" class="trigger-sub">{{ activeBadge }}</span>
      <svg
        class="trigger-caret"
        :class="{ open }"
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

    <!-- 主浮层与右侧级联子菜单容器 -->
    <div
      v-if="open"
      ref="shellRef"
      class="model-menu-shell"
      @mouseleave="emit('schedule-submenu-close')"
    >
      <div class="model-menu-card" role="menu">
        <div class="model-menu-header">{{ t("input.modelMenuTitle") }}</div>

        <div ref="menuListRef" class="model-menu-list">
          <button
            v-for="profile in profiles"
            :key="profile.id"
            type="button"
            role="menuitemradio"
            :aria-checked="activeProfileId === profile.id"
            class="model-menu-row"
            :class="{
              active: activeProfileId === profile.id,
              hovered: hoveredProfileId === profile.id && hasHoveredSubmenuContent,
            }"
            :title="getProfileRowMeta(profile).tooltip || profile.config.mainModel"
            @mouseenter="handleRowEnter(profile, $event)"
            @click="handleRowClick(profile.id)"
          >
            <span class="model-row-main">
              <ProviderAvatar
                class="model-row-avatar"
                :brand="resolveProfileBrand(profile)"
                :size="15"
              />
              <span class="model-row-name">{{ profile.name }}</span>
              <span
                v-if="getProfileRowMeta(profile).secondaryText"
                class="model-row-secondary"
              >
                {{ getProfileRowMeta(profile).secondaryText }}
              </span>
              <span
                v-if="getProfileRowMeta(profile).pillText"
                class="model-row-pill"
                :class="`pill-${getProfileRowMeta(profile).pillKind}`"
              >
                {{ getProfileRowMeta(profile).pillText }}
              </span>
            </span>

            <span class="model-row-trailing">
              <svg
                v-if="activeProfileId === profile.id"
                class="row-check-icon"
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
              <svg
                v-if="
                  getProfileRowMeta(profile).hasSubmenu &&
                  (activeProfileId !== profile.id || hoveredProfileId === profile.id)
                "
                class="row-chevron-icon"
                viewBox="0 0 24 24"
                width="11"
                height="11"
                stroke="currentColor"
                stroke-width="1.7"
                fill="none"
                stroke-linecap="round"
                stroke-linejoin="round"
                aria-hidden="true"
              >
                <polyline points="9 6 15 12 9 18" />
              </svg>
            </span>
          </button>
        </div>

        <!-- 底部实用入口：快速跳转模型预设管理 -->
        <div class="model-menu-footer">
          <button
            type="button"
            class="model-footer-row"
            @mouseenter="emit('schedule-submenu-close')"
            @click="emit('open-presets')"
          >
            <span class="model-footer-left">
              <svg
                viewBox="0 0 24 24"
                width="14"
                height="14"
                stroke="currentColor"
                stroke-width="1.8"
                fill="none"
                stroke-linecap="round"
                stroke-linejoin="round"
                aria-hidden="true"
              >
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
              <span>{{ t("input.manageProfilesEntry") }}</span>
            </span>
            <svg
              class="row-chevron-icon"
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
              <polyline points="9 6 15 12 9 18" />
            </svg>
          </button>
        </div>
      </div>

      <!-- 右侧孪生级联子菜单：竖向单选列表（思考强度 + 多档上下文窗口） -->
      <div
        v-if="hoveredProfile && hasHoveredSubmenuContent"
        ref="submenuRef"
        class="model-submenu-card"
        :style="{ top: `${submenuTopPx}px` }"
        role="menu"
        @mouseenter="emit('cancel-submenu-close')"
        @mouseleave="emit('schedule-submenu-close')"
        @click.stop
      >
        <!-- 1. 思考强度：严格按注册表厂商原文纵向展示，避免横向折行 -->
        <div
          v-if="hoveredThinkingEffortValues.length > 0"
          class="submenu-section"
          :class="{ 'is-disabled': isEffortControlDisabled }"
        >
          <div class="submenu-section-header">
            <span class="submenu-section-title">{{ t("input.thinkingEffortLabel") }}</span>
            <span
              class="submenu-info-anchor"
              @mouseenter="activeInfoTip = 'effort'"
              @mouseleave="activeInfoTip = null"
            >
              <button
                type="button"
                class="submenu-info-icon"
                :aria-label="t('input.thinkingEffortLabel')"
                @focus="activeInfoTip = 'effort'"
                @blur="activeInfoTip = null"
              >
                <svg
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
                  <circle cx="12" cy="12" r="9.5" />
                  <line x1="12" y1="16" x2="12" y2="12" />
                  <line x1="12" y1="8.5" x2="12.01" y2="8.5" />
                </svg>
              </button>
              <span v-if="activeInfoTip === 'effort'" class="submenu-info-tooltip" role="tooltip">
                {{
                  isEffortControlDisabled
                    ? t("input.thinkingEffortDisabledHint")
                    : t("input.thinkingEffortHint")
                }}
              </span>
            </span>
          </div>

          <div class="submenu-option-list">
            <button
              type="button"
              role="menuitemradio"
              :aria-checked="isHoveredEffortActive(null)"
              class="submenu-option-row"
              :class="{ active: isHoveredEffortActive(null) }"
              :disabled="isEffortControlDisabled"
              @click="emit('select-thinking-effort', null)"
            >
              <span class="submenu-option-label">{{ t("input.effortDefault") }}</span>
              <svg
                v-if="isHoveredEffortActive(null)"
                class="row-check-icon"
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

            <button
              v-for="level in hoveredThinkingEffortValues"
              :key="level"
              type="button"
              role="menuitemradio"
              :aria-checked="isHoveredEffortActive(level)"
              class="submenu-option-row"
              :class="{ active: isHoveredEffortActive(level) }"
              :disabled="isEffortControlDisabled"
              @click="emit('select-thinking-effort', level)"
            >
              <span class="submenu-option-label">{{ level }}</span>
              <svg
                v-if="isHoveredEffortActive(level)"
                class="row-check-icon"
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

        <div
          v-if="hoveredThinkingEffortValues.length > 0 && hoveredContextWindowOptions.length > 0"
          class="submenu-divider"
        ></div>

        <!-- 2. 上下文窗口：存在多档位时渲染竖向单选列表 -->
        <div v-if="hoveredContextWindowOptions.length > 0" class="submenu-section">
          <div class="submenu-section-header">
            <span class="submenu-section-title">{{ t("input.contextWindowLabel") }}</span>
            <span
              class="submenu-info-anchor"
              @mouseenter="activeInfoTip = 'context'"
              @mouseleave="activeInfoTip = null"
            >
              <button
                type="button"
                class="submenu-info-icon"
                :aria-label="t('input.contextWindowLabel')"
                @focus="activeInfoTip = 'context'"
                @blur="activeInfoTip = null"
              >
                <svg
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
                  <circle cx="12" cy="12" r="9.5" />
                  <line x1="12" y1="16" x2="12" y2="12" />
                  <line x1="12" y1="8.5" x2="12.01" y2="8.5" />
                </svg>
              </button>
              <span v-if="activeInfoTip === 'context'" class="submenu-info-tooltip" role="tooltip">
                {{ t("input.contextWindowHint") }}
              </span>
            </span>
          </div>

          <div class="submenu-option-list">
            <button
              v-for="opt in hoveredContextWindowOptions"
              :key="String(opt.value)"
              type="button"
              role="menuitemradio"
              :aria-checked="isHoveredContextActive(opt.value)"
              class="submenu-option-row"
              :class="{ active: isHoveredContextActive(opt.value) }"
              @click="emit('select-context-window', opt.value)"
            >
              <span class="submenu-option-label is-mono">{{ opt.label }}</span>
              <svg
                v-if="isHoveredContextActive(opt.value)"
                class="row-check-icon"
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

        <!-- 无多档上下文但已知窗口上限时，底部极轻一行只读元信息 -->
        <template v-else-if="hoveredContextWindowLabel">
          <div class="submenu-divider"></div>
          <div class="submenu-meta-row">
            <span class="submenu-meta-label">{{ t("input.contextWindowLabel") }}</span>
            <span class="submenu-meta-value">{{ hoveredContextWindowLabel }}</span>
          </div>
        </template>
      </div>
    </div>
  </div>
</template>

<style scoped>
.profile-selector {
  position: relative;
}

/* ── 左下角触发器：双色无框轻质感 ── */
.profile-btn {
  height: 28px;
  max-width: 300px;
  background: transparent;
  border: 1px solid transparent;
  border-radius: var(--radius-md);
  color: var(--text-main);
  padding: 0 8px;
  font-size: 0.8rem;
  display: inline-flex;
  align-items: center;
  gap: 5px;
  cursor: pointer;
  transition: background var(--transition-fast), color var(--transition-fast);
}

.profile-btn:hover,
.profile-btn.open {
  background: var(--surface-1);
}

.trigger-name {
  font-weight: 500;
  color: var(--text-main);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.trigger-sub {
  font-weight: 400;
  color: var(--text-muted);
  white-space: nowrap;
  flex-shrink: 0;
}

.trigger-caret {
  color: var(--text-muted);
  flex-shrink: 0;
  transition: transform var(--transition-fast), color var(--transition-fast);
}

.profile-btn:hover .trigger-caret,
.profile-btn.open .trigger-caret {
  color: var(--text-main);
}

.trigger-caret.open {
  transform: rotate(180deg);
}

/* ── 主浮层容器 ── */
.model-menu-shell {
  position: absolute;
  bottom: calc(100% + 10px);
  left: 0;
  z-index: 120;
  animation: modelPopIn 140ms cubic-bezier(0.2, 0, 0, 1);
}

@keyframes modelPopIn {
  from {
    opacity: 0;
    transform: translateY(6px) scale(0.985);
  }
  to {
    opacity: 1;
    transform: translateY(0) scale(1);
  }
}

/* ── 左侧主菜单卡片 & 右侧孪生子菜单共用卡片质感 ── */
.model-menu-card,
.model-submenu-card {
  background: var(--surface-overlay);
  border: 1px solid color-mix(in srgb, var(--border-color) 80%, transparent);
  border-radius: 11px;
  box-shadow:
    0 8px 24px rgba(0, 0, 0, 0.08),
    0 1px 4px rgba(0, 0, 0, 0.04);
}

:global(body.dark-mode) .model-menu-card,
:global(body.dark-mode) .model-submenu-card {
  box-shadow:
    0 14px 34px rgba(0, 0, 0, 0.44),
    0 2px 8px rgba(0, 0, 0, 0.24);
}

.model-menu-card {
  width: max-content;
  min-width: 248px;
  max-width: min(352px, calc(100vw - 80px));
  overflow: hidden;
  display: flex;
  flex-direction: column;
}

.model-menu-header {
  padding: 7px 12px 3px;
  font-size: 0.74rem;
  font-weight: 500;
  color: var(--text-muted);
  user-select: none;
}

.model-menu-list {
  display: flex;
  flex-direction: column;
  gap: 0;
  padding: 2px 4px 4px;
  max-height: min(320px, 50vh);
  overflow-y: auto;
  overflow-x: hidden;
  overscroll-behavior: contain;
}

/* 单行紧凑高质感模型选项（零行间空隙与横线，对齐参考图紧凑排版节奏） */
.model-menu-row {
  width: 100%;
  min-height: 28px;
  padding: 4px 8px;
  border: none;
  border-radius: 6px;
  background: transparent;
  color: var(--text-main);
  font-family: inherit;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  cursor: pointer;
  text-align: left;
  transition: background var(--transition-fast);
}

.model-menu-row:hover,
.model-menu-row.hovered {
  background: var(--surface-1);
}

.model-row-main {
  flex: 1;
  min-width: 0;
  display: flex;
  align-items: center;
  gap: 5px;
}

.model-row-name {
  font-size: 0.8125rem;
  font-weight: 400;
  letter-spacing: -0.01em;
  color: var(--text-main);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  max-width: 62%;
  flex-shrink: 0;
}

.model-menu-row.active .model-row-name {
  font-weight: 500;
}

.model-row-secondary {
  font-size: 0.78rem;
  font-weight: 400;
  color: var(--text-muted);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  min-width: 0;
}

/* 极轻中性圆角微标（对齐参考图淡灰胶囊比例） */
.model-row-pill {
  display: inline-flex;
  align-items: center;
  height: 18px;
  padding: 0 6px;
  border-radius: 999px;
  font-size: 0.68rem;
  font-weight: 500;
  line-height: 18px;
  white-space: nowrap;
  flex-shrink: 0;
  transition: background var(--transition-fast);
}

.model-row-pill.pill-neutral {
  background: var(--surface-1);
  color: var(--text-muted);
}

.model-menu-row:hover .model-row-pill.pill-neutral,
.model-menu-row.hovered .model-row-pill.pill-neutral {
  background: var(--surface-2);
  color: var(--text-soft);
}

.model-row-pill.pill-warning {
  background: var(--surface-warning);
  color: var(--text-warning);
}

.model-row-pill.pill-danger {
  background: color-mix(in srgb, var(--surface-danger) 12%, transparent);
  color: var(--accent-red);
}

.model-row-trailing {
  display: inline-flex;
  align-items: center;
  justify-content: flex-end;
  gap: 3px;
  flex-shrink: 0;
  min-width: 14px;
}

.row-check-icon {
  color: var(--text-main);
  flex-shrink: 0;
}

.row-chevron-icon {
  color: var(--text-faint);
  flex-shrink: 0;
  transition: color var(--transition-fast), transform var(--transition-fast);
}

.model-menu-row:hover .row-chevron-icon,
.model-menu-row.hovered .row-chevron-icon,
.model-footer-row:hover .row-chevron-icon {
  color: var(--text-soft);
  transform: translateX(1px);
}

/* ── 底部实用区 ── */
.model-menu-footer {
  border-top: 1px solid var(--glass-border-subtle);
  padding: 4px;
  display: flex;
  flex-direction: column;
  gap: 0;
}

.model-footer-row {
  width: 100%;
  height: 28px;
  padding: 0 8px;
  border: none;
  border-radius: 6px;
  background: transparent;
  color: var(--text-soft);
  font-family: inherit;
  font-size: 0.8rem;
  font-weight: 400;
  display: flex;
  align-items: center;
  justify-content: space-between;
  cursor: pointer;
  transition: background var(--transition-fast), color var(--transition-fast);
}

.model-footer-row:hover {
  background: var(--surface-1);
  color: var(--text-main);
}

.model-footer-left {
  display: inline-flex;
  align-items: center;
  gap: 7px;
}

.model-footer-left svg {
  color: var(--text-muted);
  flex-shrink: 0;
}

.model-footer-row:hover .model-footer-left svg {
  color: var(--text-main);
}

/* ── 右侧级联子菜单 ── */
.model-submenu-card {
  position: absolute;
  left: calc(100% + 6px);
  top: 0;
  min-width: 148px;
  max-width: 210px;
  padding: 4px;
  display: flex;
  flex-direction: column;
  z-index: 121;
  animation: submenuFadeIn 120ms cubic-bezier(0.2, 0, 0, 1);
}

/* 透明悬停桥接区：覆盖左右卡片间 6px 缝隙，鼠标斜移进入子菜单不闪烁 */
.model-submenu-card::before {
  content: "";
  position: absolute;
  left: -10px;
  top: -6px;
  bottom: -6px;
  width: 12px;
}

@keyframes submenuFadeIn {
  from {
    opacity: 0;
    transform: translateX(-4px);
  }
  to {
    opacity: 1;
    transform: translateX(0);
  }
}

.submenu-section {
  display: flex;
  flex-direction: column;
}

.submenu-section.is-disabled .submenu-option-list {
  opacity: 0.48;
}

.submenu-section-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 4px 8px 3px;
  user-select: none;
}

.submenu-section-title {
  font-size: 0.74rem;
  font-weight: 500;
  color: var(--text-muted);
}

.submenu-info-anchor {
  position: relative;
  display: inline-flex;
  align-items: center;
}

.submenu-info-icon {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  padding: 2px;
  margin: -2px;
  border: none;
  border-radius: 999px;
  background: transparent;
  color: var(--text-faint);
  cursor: help;
  transition: color var(--transition-fast), background var(--transition-fast);
}

.submenu-info-icon:hover,
.submenu-info-icon:focus-visible {
  color: var(--text-main);
  background: var(--surface-1);
  outline: none;
}

/* 自定义即时说明浮层：零延迟显示，彻底规避 WebView2 原生 title 提示不弹或延迟过久的问题 */
.submenu-info-tooltip {
  position: absolute;
  bottom: calc(100% + 6px);
  right: -4px;
  z-index: 140;
  width: 216px;
  padding: 7px 9px;
  border-radius: 9px;
  background: var(--surface-overlay);
  border: 1px solid color-mix(in srgb, var(--border-color) 88%, transparent);
  box-shadow:
    0 8px 22px rgba(0, 0, 0, 0.11),
    0 1px 4px rgba(0, 0, 0, 0.05);
  color: var(--text-soft);
  font-size: 0.72rem;
  font-weight: 400;
  line-height: 1.45;
  white-space: normal;
  pointer-events: none;
  animation: infoTipIn 110ms ease-out;
}

:global(body.dark-mode) .submenu-info-tooltip {
  box-shadow:
    0 12px 28px rgba(0, 0, 0, 0.5),
    0 2px 8px rgba(0, 0, 0, 0.28);
}

@keyframes infoTipIn {
  from {
    opacity: 0;
  }
  to {
    opacity: 1;
  }
}

.submenu-option-list {
  display: flex;
  flex-direction: column;
  gap: 0;
}

.submenu-option-row {
  width: 100%;
  height: 28px;
  padding: 0 8px;
  border: none;
  border-radius: 6px;
  background: transparent;
  color: var(--text-main);
  font-family: inherit;
  font-size: 0.8125rem;
  font-weight: 400;
  letter-spacing: -0.01em;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  cursor: pointer;
  text-align: left;
  transition: background var(--transition-fast);
}

.submenu-option-row:hover:not(:disabled) {
  background: var(--surface-1);
}

.submenu-option-row.active {
  font-weight: 500;
}

.submenu-option-row:disabled {
  cursor: not-allowed;
}

.submenu-option-label {
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.submenu-option-label.is-mono {
  font-family: var(--font-mono);
  font-size: 0.78rem;
}

.submenu-divider {
  height: 1px;
  margin: 4px -4px;
  background: var(--glass-border-subtle);
}

.submenu-meta-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 4px 8px 3px;
}

.submenu-meta-label {
  font-size: 0.73rem;
  color: var(--text-muted);
}

.submenu-meta-value {
  font-size: 0.74rem;
  font-weight: 500;
  font-family: var(--font-mono);
  color: var(--text-soft);
}
</style>
