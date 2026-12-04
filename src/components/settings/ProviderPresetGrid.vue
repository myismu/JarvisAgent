<!--
# ProviderPresetGrid.vue — 编辑页顶部 5×2 厂商头像宫格平铺直选组件

替代原有的原生 `<select>` 下拉框，采用 Codex 实心高质感卡片风格平铺展示 9 家中国主流模型厂商
官方矢量头像与「自定义」选项（共 10 格，5 列 × 2 行），单击任意厂商头像即可一键套用官方端点与推荐模型，
并在底部以极简一行展示当前厂商协议能力与「复制密钥控制台」快捷按钮。

## Key Exports
- 默认导出组件：`ProviderPresetGrid`（接收 `presets` 与当前匹配的 `matchedPreset`）

## Dependencies
- Internal: `@/components/common/ProviderAvatar.vue`, `@/utils/providerIdentity`, `@/types`
- External: `vue`, `vue-i18n`
-->
<script setup lang="ts">
import { computed, onBeforeUnmount, ref } from "vue";
import { useI18n } from "vue-i18n";
import type { ProviderPreset } from "../../types";
import {
  getProviderShortName,
  mapRegistryProviderToBrand,
} from "../../utils/providerIdentity";
import ProviderAvatar from "../common/ProviderAvatar.vue";

const props = defineProps<{
  /** 后端下发的主流厂商预设清单 */
  presets: ProviderPreset[];
  /** 当前编辑预设匹配到的厂商预设（null 表示自定义模式） */
  matchedPreset: ProviderPreset | null;
}>();

const emit = defineEmits<{
  /** 单击选中某个厂商模板 */
  (e: "select-preset", presetId: string): void;
  /** 单击切换到自定义模式 */
  (e: "select-custom"): void;
}>();

const { t, locale } = useI18n();
const isZh = computed(() => locale.value.toLowerCase().startsWith("zh"));

const copiedUrl = ref("");
let copyTimer: ReturnType<typeof setTimeout> | null = null;

const fullNameOf = (preset: ProviderPreset) => (isZh.value ? preset.name : preset.nameEn);
const shortNameOf = (preset: ProviderPreset) => getProviderShortName(preset, isZh.value);
const descOf = (preset: ProviderPreset) =>
  isZh.value ? preset.description : preset.descriptionEn;

const formatProtocolLabel = (apiFormat: string) =>
  apiFormat === "anthropic" ? "Anthropic" : "OpenAI";

const isCustomActive = computed(() => props.matchedPreset === null);

const copyDocsUrl = async (url: string) => {
  try {
    await navigator.clipboard.writeText(url);
    copiedUrl.value = url;
    if (copyTimer) clearTimeout(copyTimer);
    copyTimer = setTimeout(() => {
      copiedUrl.value = "";
    }, 1800);
  } catch {
    // 忽略剪贴板权限异常
  }
};

onBeforeUnmount(() => {
  if (copyTimer) {
    clearTimeout(copyTimer);
    copyTimer = null;
  }
});
</script>

<template>
  <div class="provider-grid-card">
    <div class="provider-grid-header">
      <h4>{{ t("settings.profileEditor.providerPreset") }}</h4>
      <span class="provider-grid-tip">{{ t("settings.profileEditor.providerGridHint") }}</span>
    </div>

    <!-- 5×2 厂商头像宫格：9 家中国主流厂商 + 1 个自定义 -->
    <div class="provider-tile-grid" role="radiogroup" :aria-label="t('settings.profileEditor.providerPreset')">
      <button
        v-for="preset in presets"
        :key="preset.id"
        type="button"
        role="radio"
        :aria-checked="matchedPreset?.id === preset.id"
        class="provider-tile"
        :class="{ active: matchedPreset?.id === preset.id }"
        :title="`${fullNameOf(preset)} — ${descOf(preset)}`"
        @click="emit('select-preset', preset.id)"
      >
        <span v-if="matchedPreset?.id === preset.id" class="tile-check" aria-hidden="true">
          <svg viewBox="0 0 24 24" width="10" height="10" fill="none" stroke="currentColor" stroke-width="3" stroke-linecap="round" stroke-linejoin="round">
            <polyline points="20 6 9 17 4 12" />
          </svg>
        </span>
        <ProviderAvatar
          :brand="mapRegistryProviderToBrand(preset.registryProvider)"
          :size="22"
          framed
        />
        <span class="tile-label">{{ shortNameOf(preset) }}</span>
      </button>

      <!-- 第 10 格：自定义端点 -->
      <button
        type="button"
        role="radio"
        :aria-checked="isCustomActive"
        class="provider-tile is-custom"
        :class="{ active: isCustomActive }"
        :title="t('settings.profileEditor.providerCustomHint')"
        @click="emit('select-custom')"
      >
        <span v-if="isCustomActive" class="tile-check" aria-hidden="true">
          <svg viewBox="0 0 24 24" width="10" height="10" fill="none" stroke="currentColor" stroke-width="3" stroke-linecap="round" stroke-linejoin="round">
            <polyline points="20 6 9 17 4 12" />
          </svg>
        </span>
        <ProviderAvatar brand="custom" :size="20" framed />
        <span class="tile-label">{{ t("settings.profileEditor.providerCustomShort") }}</span>
      </button>
    </div>

    <!-- 底部极简信息条：当前厂商定位、协议能力徽章与一键复制控制台入口 -->
    <div v-if="matchedPreset" class="provider-meta-bar">
      <div class="provider-meta-left">
        <span class="provider-meta-name">{{ fullNameOf(matchedPreset) }}</span>
        <div class="provider-meta-protocols">
          <span
            v-for="ep in matchedPreset.endpoints"
            :key="ep.apiFormat"
            class="meta-proto-badge"
          >
            {{ formatProtocolLabel(ep.apiFormat) }}
          </span>
        </div>
        <span v-if="matchedPreset.endpoints.length > 1" class="provider-meta-sync">
          {{ t("settings.profileEditor.protocolAutoSyncShort") }}
        </span>
      </div>
      <button
        v-if="matchedPreset.docsUrl"
        type="button"
        class="console-copy-btn"
        :title="matchedPreset.docsUrl"
        @click="copyDocsUrl(matchedPreset.docsUrl)"
      >
        <svg
          v-if="copiedUrl === matchedPreset.docsUrl"
          viewBox="0 0 24 24"
          width="13"
          height="13"
          fill="none"
          stroke="currentColor"
          stroke-width="2.2"
          stroke-linecap="round"
          stroke-linejoin="round"
          aria-hidden="true"
        >
          <polyline points="20 6 9 17 4 12" />
        </svg>
        <svg
          v-else
          viewBox="0 0 24 24"
          width="13"
          height="13"
          fill="none"
          stroke="currentColor"
          stroke-width="1.9"
          stroke-linecap="round"
          stroke-linejoin="round"
          aria-hidden="true"
        >
          <rect x="9" y="9" width="13" height="13" rx="2" ry="2" />
          <path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1" />
        </svg>
        <span>
          {{
            copiedUrl === matchedPreset.docsUrl
              ? t("settings.profileEditor.copied")
              : t("settings.profileEditor.apiKeyConsole")
          }}
        </span>
      </button>
    </div>

    <div v-else class="provider-meta-bar is-custom-bar">
      <span class="provider-meta-sync">{{ t("settings.profileEditor.providerCustomHint") }}</span>
    </div>
  </div>
</template>

<style scoped>
.provider-grid-card {
  background: var(--bg-panel);
  border: 1px solid var(--glass-border-subtle);
  border-radius: var(--radius-lg);
  padding: 12px 16px 14px;
  box-shadow: 0 1px 2px rgba(0, 0, 0, 0.02);
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.provider-grid-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 2px 2px 0;
}

.provider-grid-header h4 {
  margin: 0;
  font-size: 0.75rem;
  font-weight: 600;
  letter-spacing: 0.04em;
  text-transform: uppercase;
  color: var(--text-faint);
}

.provider-grid-tip {
  font-size: 0.74rem;
  color: var(--text-faint);
}

.provider-tile-grid {
  display: grid;
  grid-template-columns: repeat(5, minmax(0, 1fr));
  gap: 8px;
}

@media (max-width: 720px) {
  .provider-tile-grid {
    grid-template-columns: repeat(3, minmax(0, 1fr));
  }
}

.provider-tile {
  position: relative;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 7px;
  padding: 10px 6px 9px;
  border-radius: 10px;
  border: 1px solid var(--glass-border-subtle);
  background: var(--bg-sidebar);
  color: var(--text-soft);
  font-family: inherit;
  cursor: pointer;
  transition:
    background-color var(--transition-fast),
    border-color var(--transition-fast),
    color var(--transition-fast),
    box-shadow var(--transition-fast),
    transform var(--transition-fast);
}

.provider-tile:hover {
  background: var(--surface-1);
  border-color: var(--border-strong);
  color: var(--text-main);
}

.provider-tile.active {
  background: var(--bg-panel);
  border-color: var(--text-main);
  color: var(--text-main);
  box-shadow:
    0 0 0 1px color-mix(in srgb, var(--text-main) 18%, transparent),
    0 2px 6px rgba(0, 0, 0, 0.05);
}

:global(body.dark-mode) .provider-tile.active {
  background: var(--surface-1);
  box-shadow:
    0 0 0 1px color-mix(in srgb, var(--text-main) 25%, transparent),
    0 2px 8px rgba(0, 0, 0, 0.35);
}

.tile-check {
  position: absolute;
  top: 6px;
  right: 6px;
  width: 15px;
  height: 15px;
  border-radius: 999px;
  background: var(--btn-primary-bg);
  color: var(--btn-primary-fg);
  display: inline-flex;
  align-items: center;
  justify-content: center;
}

.tile-label {
  font-size: 0.76rem;
  font-weight: 500;
  line-height: 1.25;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  max-width: 100%;
}

.provider-tile.active .tile-label {
  font-weight: 600;
}

.provider-meta-bar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 8px 12px;
  padding: 9px 11px;
  border-radius: var(--radius-md);
  background: var(--bg-sidebar);
  border: 1px solid var(--glass-border-subtle);
}

.provider-meta-left {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 7px;
  min-width: 0;
}

.provider-meta-name {
  font-size: 0.8rem;
  font-weight: 600;
  color: var(--text-main);
}

.provider-meta-protocols {
  display: inline-flex;
  align-items: center;
  gap: 4px;
}

.meta-proto-badge {
  padding: 1px 6px;
  border-radius: var(--radius-sm);
  border: 1px solid var(--glass-border);
  background: var(--bg-panel);
  color: var(--text-muted);
  font-size: 0.69rem;
  font-weight: 500;
  line-height: 1.45;
}

.provider-meta-sync {
  font-size: 0.75rem;
  color: var(--text-muted);
}

.console-copy-btn {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  height: 26px;
  padding: 0 9px;
  border-radius: 6px;
  border: 1px solid var(--glass-border);
  background: var(--bg-panel);
  color: var(--text-soft);
  font-family: inherit;
  font-size: 0.74rem;
  font-weight: 500;
  cursor: pointer;
  flex-shrink: 0;
  transition:
    border-color var(--transition-fast),
    color var(--transition-fast),
    background-color var(--transition-fast);
}

.console-copy-btn:hover {
  border-color: var(--text-main);
  color: var(--text-main);
  background: var(--surface-1);
}
</style>
