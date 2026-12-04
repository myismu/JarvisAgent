<!--
# ModelComboInput.vue — 支持注册表下拉快选与自由输入的模型组合框（Combobox）

用于设置页「对话主模型」与「工具代理模型」字段：
- 保留自由手输能力（适配任意自定义、私有化或中转模型 ID）；
- 接入后端 `model_registry.json` 在售模型列表，按当前匹配厂商置顶分组、自动过滤 `retired` 退役模型，
  展示能力标签（深度思考 / 多模态 / 上下文窗口 / 输出上限），支持关键词检索与上下方向键选择。

## Key Exports
- 默认导出组件：模型组合框（支持 `v-model`、`models`、`preferredProvider`）

## Dependencies
- Internal: `@/composables/settings/useProfilesEditor`, `@/types`
- External: `vue`, `vue-i18n`

## Constraints
- 控件外框固定与设置页右侧输入栏等宽（320px），保证与上下输入框严丝合缝对齐
- 下拉选项使用 `@mousedown.prevent` 防止点击选项前先触发输入框 `blur` 收起菜单
-->
<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from "vue";
import { useI18n } from "vue-i18n";
import { formatTokenCompact } from "../../composables/settings/useProfilesEditor";
import type { ModelRegistryEntry } from "../../types";

const props = defineProps<{
  /** 当前绑定的模型 ID（对应 Vue v-model） */
  modelValue: string;
  /** 全量模型注册表条目 */
  models: ModelRegistryEntry[];
  /** 当前预设匹配到的厂商标识（如 "DeepSeek" / "Moonshot"），命中时优先排在最上方 */
  preferredProvider?: string | null;
  /** 输入框占位提示 */
  placeholder?: string;
}>();

const emit = defineEmits<{
  /** 更新模型 ID（输入或下拉选中时均触发） */
  (e: "update:modelValue", value: string): void;
  /** 仅在手工键入时触发（用于兼容防抖探测） */
  (e: "input", value: string): void;
  /** 仅在下拉列表显式选中模型时触发（用于立即刷新能力徽章，无防抖延迟） */
  (e: "select", entry: ModelRegistryEntry): void;
}>();

const { t } = useI18n();

const rootRef = ref<HTMLElement | null>(null);
const inputRef = ref<HTMLInputElement | null>(null);
const dropdownOpen = ref(false);
/** 用户是否正在输入框内键入过滤词；仅点击展开箭头或聚焦时先展示全量推荐列表，打字后才收窄过滤 */
const filteringByInput = ref(false);
const activeIndex = ref(-1);

interface ModelGroup {
  key: string;
  label: string;
  items: ModelRegistryEntry[];
}

/** 过滤掉官方已退役（retired）模型，绝不在推荐下拉中误导用户选择已下线型号 */
const selectableModels = computed<ModelRegistryEntry[]>(() =>
  props.models.filter((entry) => entry.capabilities.status !== "retired"),
);

/** 根据当前输入关键词与当前匹配厂商，生成排序后的分组选项 */
const groupedModels = computed<ModelGroup[]>(() => {
  const query = filteringByInput.value ? props.modelValue.trim().toLowerCase() : "";
  const filtered = query
    ? selectableModels.value.filter(
        (m) =>
          m.id.toLowerCase().includes(query) ||
          m.displayName.toLowerCase().includes(query) ||
          m.provider.toLowerCase().includes(query),
      )
    : selectableModels.value;

  if (filtered.length === 0) return [];

  const preferred = props.preferredProvider?.trim();
  const preferredItems: ModelRegistryEntry[] = [];
  const otherItems: ModelRegistryEntry[] = [];

  for (const item of filtered) {
    if (preferred && item.provider === preferred) {
      preferredItems.push(item);
    } else {
      otherItems.push(item);
    }
  }

  const groups: ModelGroup[] = [];
  if (preferred && preferredItems.length > 0) {
    groups.push({
      key: `preferred:${preferred}`,
      label: t("settings.profileEditor.currentProviderModels", { provider: preferred }),
      items: preferredItems,
    });
  }
  if (otherItems.length > 0) {
    groups.push({
      key: "others",
      label:
        preferred && preferredItems.length > 0
          ? t("settings.profileEditor.otherProviderModels")
          : t("settings.profileEditor.allRegistryModels"),
      items: otherItems,
    });
  }
  return groups;
});

/** 扁平化可见列表，供上下方向键与 Enter 快捷键定位 */
const flatItems = computed<ModelRegistryEntry[]>(() =>
  groupedModels.value.flatMap((group) => group.items),
);

const flatIndexOf = (modelId: string): number =>
  flatItems.value.findIndex((item) => item.id === modelId);

const openDropdown = (enableFilter: boolean) => {
  if (selectableModels.value.length === 0) return;
  filteringByInput.value = enableFilter;
  dropdownOpen.value = true;
  activeIndex.value = flatItems.value.findIndex((item) => item.id === props.modelValue.trim());
};

const closeDropdown = () => {
  dropdownOpen.value = false;
  filteringByInput.value = false;
  activeIndex.value = -1;
};

const toggleDropdown = () => {
  if (dropdownOpen.value) {
    closeDropdown();
  } else {
    inputRef.value?.focus();
    openDropdown(false);
  }
};

const onNativeInput = (event: Event) => {
  const val = (event.target as HTMLInputElement).value;
  emit("update:modelValue", val);
  emit("input", val);
  openDropdown(true);
};

const onNativeFocus = () => {
  openDropdown(false);
};

const selectEntry = (entry: ModelRegistryEntry) => {
  emit("update:modelValue", entry.id);
  emit("select", entry);
  closeDropdown();
};

const onKeydown = (e: KeyboardEvent) => {
  if (e.key === "Escape" && dropdownOpen.value) {
    e.stopPropagation();
    closeDropdown();
    return;
  }
  if (e.key === "ArrowDown") {
    if (!dropdownOpen.value) {
      openDropdown(false);
      return;
    }
    if (flatItems.value.length > 0) {
      e.preventDefault();
      activeIndex.value = (activeIndex.value + 1) % flatItems.value.length;
    }
    return;
  }
  if (e.key === "ArrowUp" && dropdownOpen.value && flatItems.value.length > 0) {
    e.preventDefault();
    activeIndex.value =
      activeIndex.value <= 0 ? flatItems.value.length - 1 : activeIndex.value - 1;
    return;
  }
  if (e.key === "Enter" && dropdownOpen.value && activeIndex.value >= 0) {
    const picked = flatItems.value[activeIndex.value];
    if (picked) {
      e.preventDefault();
      selectEntry(picked);
    }
  }
};

const onDocumentMousedown = (e: MouseEvent) => {
  if (!dropdownOpen.value) return;
  if (rootRef.value && !rootRef.value.contains(e.target as Node)) {
    closeDropdown();
  }
};

onMounted(() => document.addEventListener("mousedown", onDocumentMousedown));
onBeforeUnmount(() => document.removeEventListener("mousedown", onDocumentMousedown));
</script>

<template>
  <div ref="rootRef" class="model-combo">
    <div class="model-combo-input-wrap">
      <input
        ref="inputRef"
        type="text"
        class="model-combo-input"
        :value="modelValue"
        :placeholder="placeholder"
        autocomplete="off"
        spellcheck="false"
        role="combobox"
        :aria-expanded="dropdownOpen"
        aria-autocomplete="list"
        @input="onNativeInput"
        @focus="onNativeFocus"
        @keydown="onKeydown"
      />
      <button
        v-if="selectableModels.length > 0"
        type="button"
        class="model-combo-toggle"
        :class="{ open: dropdownOpen }"
        :title="t('settings.profileEditor.browseModels')"
        :aria-label="t('settings.profileEditor.browseModels')"
        tabindex="-1"
        @mousedown.prevent="toggleDropdown"
      >
        <svg
          viewBox="0 0 24 24"
          width="14"
          height="14"
          fill="none"
          stroke="currentColor"
          stroke-width="2"
          stroke-linecap="round"
          stroke-linejoin="round"
          aria-hidden="true"
        >
          <polyline points="6 9 12 15 18 9" />
        </svg>
      </button>
    </div>

    <div v-if="dropdownOpen && groupedModels.length > 0" class="model-combo-menu" role="listbox">
      <div v-for="group in groupedModels" :key="group.key" class="model-combo-group">
        <div class="model-combo-group-header">{{ group.label }}</div>
        <button
          v-for="item in group.items"
          :key="item.id"
          type="button"
          role="option"
          :aria-selected="item.id === modelValue.trim()"
          class="model-combo-option"
          :class="{
            selected: item.id === modelValue.trim(),
            highlighted: flatIndexOf(item.id) === activeIndex,
          }"
          @mouseenter="activeIndex = flatIndexOf(item.id)"
          @mousedown.prevent="selectEntry(item)"
        >
          <div class="option-main">
            <span class="option-id">{{ item.id }}</span>
            <span class="option-display-name">{{ item.displayName }}</span>
          </div>
          <div class="option-meta">
            <span v-if="item.capabilities.status === 'deprecated'" class="meta-tag tag-warn">
              {{ t("settings.profileEditor.statusDeprecated") }}
            </span>
            <span v-else-if="item.capabilities.status === 'alias'" class="meta-tag tag-neutral">
              {{ t("settings.profileEditor.statusAlias") }}
            </span>
            <span v-if="item.capabilities.thinking" class="meta-tag tag-neutral">
              {{ t("settings.profileEditor.thinking") }}
            </span>
            <span v-if="item.capabilities.vision" class="meta-tag tag-ok">
              {{ t("settings.profileEditor.vision") }}
            </span>
            <span v-if="item.capabilities.maxContextTokens" class="meta-tag tag-mono">
              {{ formatTokenCompact(item.capabilities.maxContextTokens) }}
            </span>
          </div>
        </button>
      </div>
    </div>
  </div>
</template>

<style scoped>
.model-combo {
  position: relative;
  flex: 0 0 320px;
  width: 320px;
  max-width: 100%;
}

.model-combo-input-wrap {
  position: relative;
  display: flex;
  align-items: center;
  width: 100%;
}

.model-combo-input {
  width: 100%;
  height: 32px;
  padding: 0 32px 0 11px;
  background-color: var(--bg-panel);
  border: 1px solid var(--glass-border);
  border-radius: var(--radius-md);
  color: var(--text-main);
  font-size: 0.84rem;
  box-shadow: 0 1px 2px rgba(0, 0, 0, 0.03);
  transition: border-color var(--transition-fast), box-shadow var(--transition-fast), background-color var(--transition-fast);
}

.model-combo-input:focus {
  outline: none;
  border-color: var(--text-main);
  box-shadow: 0 0 0 3px color-mix(in srgb, var(--text-main) 10%, transparent);
}

.model-combo-toggle {
  position: absolute;
  right: 4px;
  width: 26px;
  height: 26px;
  border: none;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--text-muted);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  transition: color var(--transition-fast), background-color var(--transition-fast);
}

.model-combo-toggle:hover {
  color: var(--text-main);
  background: var(--surface-1);
}

.model-combo-toggle svg {
  transition: transform var(--transition-fast);
}

.model-combo-toggle.open svg {
  transform: rotate(180deg);
}

.model-combo-menu {
  position: absolute;
  top: calc(100% + 4px);
  right: 0;
  width: min(400px, 100vw - 48px);
  max-height: 276px;
  overflow-y: auto;
  z-index: 140;
  background: var(--surface-overlay);
  border: 1px solid var(--glass-border);
  border-radius: var(--radius-md);
  box-shadow: var(--shadow-md);
  padding: 4px;
}

.model-combo-group + .model-combo-group {
  margin-top: 4px;
  padding-top: 4px;
  border-top: 1px solid var(--glass-border-subtle);
}

.model-combo-group-header {
  padding: 4px 8px 3px;
  font-size: 0.7rem;
  font-weight: 600;
  color: var(--text-faint);
  letter-spacing: 0.03em;
}

.model-combo-option {
  width: 100%;
  border: none;
  background: transparent;
  border-radius: 6px;
  padding: 6px 8px;
  display: flex;
  flex-direction: column;
  gap: 3px;
  text-align: left;
  cursor: pointer;
  transition: background-color var(--transition-fast);
}

.model-combo-option.highlighted,
.model-combo-option:hover {
  background: var(--surface-1);
}

.model-combo-option.selected {
  background: color-mix(in srgb, var(--text-main) 10%, transparent);
}

.option-main {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: 8px;
  min-width: 0;
}

.option-id {
  font-family: var(--font-mono);
  font-size: 0.78rem;
  font-weight: 600;
  color: var(--text-main);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.option-display-name {
  font-size: 0.74rem;
  color: var(--text-muted);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  flex-shrink: 1;
}

.option-meta {
  display: flex;
  flex-wrap: wrap;
  gap: 4px;
}

.meta-tag {
  padding: 0 5px;
  border-radius: 4px;
  font-size: 0.68rem;
  font-weight: 500;
  line-height: 1.5;
}

.tag-neutral {
  background: var(--surface-1);
  color: var(--text-muted);
}

.tag-ok {
  background: color-mix(in srgb, var(--accent-green) 10%, transparent);
  color: var(--accent-green);
}

.tag-mono {
  font-family: var(--font-mono);
  background: color-mix(in srgb, var(--text-main) 8%, transparent);
  color: var(--text-soft);
}

.tag-warn {
  background: var(--surface-warning);
  color: var(--text-warning);
}
</style>
