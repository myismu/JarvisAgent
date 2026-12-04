<!--
# ProviderPresetPickerModal.vue — 主流中国模型厂商预设选择弹窗

点击模型预设栏的 `+` 按钮时弹出，展示后端 `provider_presets.json` 提供的中国主流厂商模板
（DeepSeek、Kimi、智谱 GLM、阿里云百炼、火山方舟豆包、小米 MiMo、MiniMax、腾讯混元、百度千帆）
以及「自定义空白预设」入口，支持按名称/模型 ID 实时检索与一键建档。

## Key Exports
- 默认导出组件：厂商预设选择器弹窗（`open` / `presets` / `models`）

## Dependencies
- Internal: `@/types`
- External: `vue`, `vue-i18n`

## Constraints
- 所有推荐模型与端点均来自后端单一真相源，前端不硬编码厂商地址与型号
-->
<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import type { ModelRegistryEntry, ProviderPreset } from "../../types";
import { mapRegistryProviderToBrand } from "../../utils/providerIdentity";
import ProviderAvatar from "../common/ProviderAvatar.vue";

const props = defineProps<{
  /** 是否打开弹窗 */
  open: boolean;
  /** 后端下发的厂商预设模板清单 */
  presets: ProviderPreset[];
  /** 后端全量模型注册表（用于统计每家厂商当前在售模型数量与辅助检索） */
  models: ModelRegistryEntry[];
}>();

const emit = defineEmits<{
  /** 关闭弹窗 */
  (e: "close"): void;
  /** 选中某个厂商预设（可选指定初始协议格式，如直接点击 Anthropic 标签） */
  (e: "select-preset", preset: ProviderPreset, preferredFormat?: string): void;
  /** 选择创建完全空白的自定义预设 */
  (e: "create-blank"): void;
}>();

const { t, locale } = useI18n();

const searchQuery = ref("");
const searchInputRef = ref<HTMLInputElement | null>(null);

const isZh = computed(() => locale.value.toLowerCase().startsWith("zh"));

/** 按厂商 registryProvider 预统计在售模型数，避免模板渲染期反复遍历注册表 */
const activeModelCountByProvider = computed<Record<string, number>>(() => {
  const counts: Record<string, number> = {};
  for (const entry of props.models) {
    if (entry.capabilities.status === "active") {
      counts[entry.provider] = (counts[entry.provider] ?? 0) + 1;
    }
  }
  return counts;
});

/** 结合关键词实时过滤厂商列表（匹配中英文名、ID、描述与推荐模型名） */
const filteredPresets = computed<ProviderPreset[]>(() => {
  const q = searchQuery.value.trim().toLowerCase();
  if (!q) return props.presets;
  return props.presets.filter((preset) => {
    const haystack = [
      preset.id,
      preset.registryProvider,
      preset.name,
      preset.nameEn,
      preset.defaultProfileName,
      preset.defaultProfileNameEn,
      preset.description,
      preset.descriptionEn,
      preset.recommendedMainModel,
      preset.recommendedUtilityModel,
    ]
      .join(" ")
      .toLowerCase();
    return haystack.includes(q);
  });
});

const presetDisplayName = (preset: ProviderPreset) => (isZh.value ? preset.name : preset.nameEn);
const presetDescription = (preset: ProviderPreset) =>
  isZh.value ? preset.description : preset.descriptionEn;

const formatProtocolLabel = (apiFormat: string) =>
  apiFormat === "anthropic" ? "Anthropic" : "OpenAI";

const handleKeydown = (e: KeyboardEvent) => {
  if (e.key === "Escape" && props.open) {
    e.stopPropagation();
    emit("close");
  }
};

watch(
  () => props.open,
  async (opened) => {
    if (!opened) return;
    searchQuery.value = "";
    await nextTick();
    searchInputRef.value?.focus();
  },
);

onMounted(() => window.addEventListener("keydown", handleKeydown));
onBeforeUnmount(() => window.removeEventListener("keydown", handleKeydown));
</script>

<template>
  <div v-if="open" class="picker-overlay" @click.self="emit('close')">
    <div class="picker-modal" role="dialog" aria-modal="true" :aria-label="t('settings.providerPicker.title')">
      <div class="picker-header">
        <div class="picker-title-group">
          <h4>{{ t("settings.providerPicker.title") }}</h4>
          <p class="picker-subtitle">{{ t("settings.providerPicker.subtitle") }}</p>
        </div>
        <button
          type="button"
          class="picker-close-btn"
          :title="t('settings.close')"
          :aria-label="t('settings.close')"
          @click="emit('close')"
        >
          <svg viewBox="0 0 24 24" width="18" height="18">
            <path
              fill="currentColor"
              d="M19 6.41L17.59 5 12 10.59 6.41 5 5 6.41 10.59 12 5 17.59 6.41 19 12 13.41 17.59 19 19 17.59 13.41 12z"
            />
          </svg>
        </button>
      </div>

      <!-- 顶部工具行：搜索过滤 + 自定义空白预设快速入口 -->
      <div class="picker-toolbar">
        <div class="picker-search-wrap">
          <svg
            class="picker-search-icon"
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
            <circle cx="11" cy="11" r="8" />
            <line x1="21" y1="21" x2="16.65" y2="16.65" />
          </svg>
          <input
            ref="searchInputRef"
            v-model="searchQuery"
            type="text"
            class="picker-search-input"
            :placeholder="t('settings.providerPicker.searchPlaceholder')"
            autocomplete="off"
            spellcheck="false"
          />
        </div>
        <button
          type="button"
          class="picker-blank-btn"
          @click="emit('create-blank')"
        >
          <svg
            viewBox="0 0 24 24"
            width="14"
            height="14"
            fill="none"
            stroke="currentColor"
            stroke-width="2"
            stroke-linecap="round"
            aria-hidden="true"
          >
            <line x1="12" y1="5" x2="12" y2="19" />
            <line x1="5" y1="12" x2="19" y2="12" />
          </svg>
          <span>{{ t("settings.providerPicker.createBlank") }}</span>
        </button>
      </div>

      <!-- 中国主流厂商网格 -->
      <div class="picker-body">
        <div class="picker-section-label">
          <span>{{ t("settings.providerPicker.cnProvidersSection") }}</span>
          <span class="picker-section-count">
            {{ t("settings.providerPicker.providerCount", { count: filteredPresets.length }) }}
          </span>
        </div>

        <div v-if="filteredPresets.length === 0" class="picker-empty">
          <p>{{ t("settings.providerPicker.noMatch") }}</p>
        </div>

        <div v-else class="picker-grid">
          <div
            v-for="preset in filteredPresets"
            :key="preset.id"
            class="provider-card"
            role="button"
            tabindex="0"
            @click="emit('select-preset', preset)"
            @keydown.enter.prevent="emit('select-preset', preset)"
            @keydown.space.prevent="emit('select-preset', preset)"
          >
            <div class="provider-card-top">
              <div class="provider-card-brand">
                <ProviderAvatar
                  :brand="mapRegistryProviderToBrand(preset.registryProvider)"
                  :size="20"
                  framed
                />
                <span class="provider-card-name">{{ presetDisplayName(preset) }}</span>
              </div>
              <div class="provider-protocols">
                <!-- 点击具体协议徽章可直接以该协议建档（如一键建 DeepSeek Anthropic 预设） -->
                <button
                  v-for="ep in preset.endpoints"
                  :key="ep.apiFormat"
                  type="button"
                  class="protocol-pill"
                  :class="{ 'is-default': ep.apiFormat === preset.defaultApiFormat }"
                  :title="t('settings.providerPicker.createWithProtocol', { protocol: formatProtocolLabel(ep.apiFormat) })"
                  @click.stop="emit('select-preset', preset, ep.apiFormat)"
                >
                  {{ formatProtocolLabel(ep.apiFormat) }}
                </button>
              </div>
            </div>

            <p class="provider-card-desc">{{ presetDescription(preset) }}</p>

            <div class="provider-card-footer">
              <span class="provider-model-chip" :title="preset.recommendedMainModel">
                {{ preset.recommendedMainModel }}
              </span>
              <span
                v-if="activeModelCountByProvider[preset.registryProvider]"
                class="provider-model-count"
              >
                {{
                  t("settings.providerPicker.activeModelsCount", {
                    count: activeModelCountByProvider[preset.registryProvider],
                  })
                }}
              </span>
            </div>
          </div>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.picker-overlay {
  position: fixed;
  inset: 0;
  background: rgba(0, 0, 0, 0.45);
  display: flex;
  align-items: center;
  justify-content: center;
  z-index: 1060;
  animation: pickerFadeIn var(--transition-fast);
}

@keyframes pickerFadeIn {
  from {
    opacity: 0;
  }
  to {
    opacity: 1;
  }
}

.picker-modal {
  width: min(760px, calc(100vw - 48px));
  max-height: min(640px, calc(100vh - 64px));
  background: var(--surface-strong);
  border: 1px solid var(--glass-border);
  border-radius: var(--radius-lg);
  box-shadow: var(--shadow-lg);
  display: flex;
  flex-direction: column;
  overflow: hidden;
}

.picker-header {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 12px;
  padding: 16px 20px 12px;
  border-bottom: 1px solid var(--glass-border-subtle);
}

.picker-title-group h4 {
  margin: 0;
  font-size: 0.96rem;
  font-weight: 600;
  color: var(--text-main);
}

.picker-subtitle {
  margin: 4px 0 0;
  font-size: 0.8rem;
  color: var(--text-muted);
  line-height: 1.45;
}

.picker-close-btn {
  background: transparent;
  border: none;
  color: var(--text-muted);
  padding: 4px;
  border-radius: var(--radius-sm);
  cursor: pointer;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  transition: background-color var(--transition-fast), color var(--transition-fast);
}

.picker-close-btn:hover {
  background: var(--surface-1);
  color: var(--text-main);
}

.picker-toolbar {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 12px 20px;
  border-bottom: 1px solid var(--glass-border-subtle);
  background: var(--bg-sidebar);
}

.picker-search-wrap {
  position: relative;
  flex: 1;
  min-width: 0;
  display: flex;
  align-items: center;
}

.picker-search-icon {
  position: absolute;
  left: 10px;
  color: var(--text-faint);
  pointer-events: none;
}

.picker-search-input {
  width: 100%;
  height: 32px;
  padding: 0 10px 0 32px;
  background: var(--bg-panel);
  border: 1px solid var(--glass-border);
  border-radius: var(--radius-md);
  color: var(--text-main);
  font-size: 0.84rem;
  transition: border-color var(--transition-fast), box-shadow var(--transition-fast);
}

.picker-search-input:focus {
  outline: none;
  border-color: var(--text-main);
  box-shadow: 0 0 0 3px color-mix(in srgb, var(--text-main) 10%, transparent);
}

.picker-blank-btn {
  flex-shrink: 0;
  height: 32px;
  padding: 0 12px;
  display: inline-flex;
  align-items: center;
  gap: 6px;
  background: var(--bg-panel);
  border: 1px solid var(--glass-border);
  border-radius: var(--radius-md);
  color: var(--text-main);
  font-size: 0.82rem;
  font-weight: 500;
  cursor: pointer;
  transition: background-color var(--transition-fast), border-color var(--transition-fast);
}

.picker-blank-btn:hover {
  background: var(--surface-1);
  border-color: var(--border-strong);
}

.picker-body {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  padding: 14px 20px 20px;
  background: color-mix(in srgb, var(--bg-sidebar) 55%, var(--bg-panel));
}

.picker-section-label {
  display: flex;
  align-items: center;
  justify-content: space-between;
  margin-bottom: 10px;
  font-size: 0.74rem;
  font-weight: 600;
  color: var(--text-faint);
  letter-spacing: 0.04em;
  text-transform: uppercase;
}

.picker-section-count {
  font-weight: 500;
  text-transform: none;
  letter-spacing: 0;
}

.picker-empty {
  padding: 36px 16px;
  text-align: center;
  color: var(--text-muted);
  font-size: 0.85rem;
}

.picker-grid {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 10px;
}

@media (max-width: 640px) {
  .picker-grid {
    grid-template-columns: 1fr;
  }
}

.provider-card {
  background: var(--bg-panel);
  border: 1px solid var(--glass-border-subtle);
  border-radius: var(--radius-md);
  padding: 12px 14px;
  display: flex;
  flex-direction: column;
  gap: 8px;
  cursor: pointer;
  transition: border-color var(--transition-fast), background-color var(--transition-fast), box-shadow var(--transition-fast);
}

.provider-card:hover,
.provider-card:focus-visible {
  outline: none;
  border-color: var(--border-strong);
  box-shadow: var(--shadow-sm);
}

.provider-card-top {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}

.provider-card-brand {
  display: flex;
  align-items: center;
  gap: 10px;
  min-width: 0;
  flex: 1;
}

.provider-card-name {
  font-size: 0.88rem;
  font-weight: 600;
  color: var(--text-main);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.provider-protocols {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  flex-shrink: 0;
}

.protocol-pill {
  padding: 1px 7px;
  border-radius: var(--radius-sm);
  border: 1px solid var(--glass-border);
  background: var(--surface-1);
  color: var(--text-muted);
  font-size: 0.7rem;
  font-weight: 500;
  line-height: 1.5;
  cursor: pointer;
  transition: border-color var(--transition-fast), color var(--transition-fast), background-color var(--transition-fast);
}

.protocol-pill:hover {
  border-color: var(--text-main);
  color: var(--text-main);
  background: var(--surface-2);
}

.protocol-pill.is-default {
  color: var(--text-soft);
}

.provider-card-desc {
  margin: 0;
  font-size: 0.78rem;
  color: var(--text-muted);
  line-height: 1.45;
  display: -webkit-box;
  -webkit-line-clamp: 2;
  -webkit-box-orient: vertical;
  overflow: hidden;
}

.provider-card-footer {
  margin-top: auto;
  padding-top: 4px;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}

.provider-model-chip {
  font-family: var(--font-mono);
  font-size: 0.72rem;
  color: var(--text-soft);
  background: var(--surface-1);
  padding: 2px 7px;
  border-radius: var(--radius-sm);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  max-width: 72%;
}

.provider-model-count {
  font-size: 0.72rem;
  color: var(--text-faint);
  white-space: nowrap;
  flex-shrink: 0;
}
</style>
