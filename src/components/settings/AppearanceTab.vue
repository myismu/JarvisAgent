<!--
  # AppearanceTab.vue — 外观与主题自定义设置页签

  参照 Antigravity 的 Appearance 面板结构：
  1. 基础外观：主题模式（跟随系统/浅色/深色）、对比度（默认/高对比）、字体选择（含自定义本机字体）、字号
  2. 浅色 / 深色主题色彩自定义（随当前模式独立保存）：配色预设、背景色、前景色、强调色、一键恢复默认与实时预览
  3. 消息气泡透明度
-->
<template>
  <div class="appearance-tab-content">
    <!-- 一、基础外观 -->
    <div class="setting-card">
      <div class="card-header">
        <svg viewBox="0 0 24 24" width="18" height="18"><path fill="currentColor" d="M12,18V6L5,12L12,18M11,14.14L11,9.86L8.5,12L11,14.14M12,2A10,10 0 0,0 2,12A10,10 0 0,0 12,22A10,10 0 0,0 22,12A10,10 0 0,0 12,2M12,20A8,8 0 0,1 4,12A8,8 0 0,1 12,4A8,8 0 0,1 20,12A8,8 0 0,1 12,20Z"/></svg>
        <h4>{{ t('settings.appearance.sectionBasic') }}</h4>
      </div>

      <!-- 主题模式：跟随系统 / 浅色 / 深色 -->
      <div class="setting-item">
        <label>{{ t('settings.appearance.theme') }}</label>
        <div class="segmented-control">
          <button
            type="button"
            class="seg-btn"
            :class="{ active: themeMode === 'system' }"
            :title="t('settings.appearance.themeSystem')"
            @click="setThemeMode('system')"
          >
            <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
              <rect x="2" y="3" width="20" height="14" rx="2" ry="2"></rect>
              <line x1="8" y1="21" x2="16" y2="21"></line>
              <line x1="12" y1="17" x2="12" y2="21"></line>
            </svg>
            <span>{{ t('settings.appearance.themeSystem') }}</span>
          </button>
          <button
            type="button"
            class="seg-btn"
            :class="{ active: themeMode === 'light' }"
            :title="t('settings.appearance.themeLight')"
            @click="setThemeMode('light')"
          >
            <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
              <circle cx="12" cy="12" r="5"></circle>
              <line x1="12" y1="1" x2="12" y2="3"></line>
              <line x1="12" y1="21" x2="12" y2="23"></line>
              <line x1="4.22" y1="4.22" x2="5.64" y2="5.64"></line>
              <line x1="18.36" y1="18.36" x2="19.78" y2="19.78"></line>
              <line x1="1" y1="12" x2="3" y2="12"></line>
              <line x1="21" y1="12" x2="23" y2="12"></line>
              <line x1="4.22" y1="19.78" x2="5.64" y2="18.36"></line>
              <line x1="18.36" y1="5.64" x2="19.78" y2="4.22"></line>
            </svg>
            <span>{{ t('settings.appearance.themeLight') }}</span>
          </button>
          <button
            type="button"
            class="seg-btn"
            :class="{ active: themeMode === 'dark' }"
            :title="t('settings.appearance.themeDark')"
            @click="setThemeMode('dark')"
          >
            <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
              <path d="M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79z"></path>
            </svg>
            <span>{{ t('settings.appearance.themeDark') }}</span>
          </button>
        </div>
      </div>

      <!-- 对比度：默认 / 高对比 -->
      <div class="setting-item">
        <label>{{ t('settings.appearance.contrast') }}</label>
        <div class="segmented-control">
          <button
            type="button"
            class="seg-btn"
            :class="{ active: uiContrast === 'default' }"
            @click="setUiContrast('default')"
          >{{ t('settings.appearance.contrastDefault') }}</button>
          <button
            type="button"
            class="seg-btn"
            :class="{ active: uiContrast === 'strong' }"
            @click="setUiContrast('strong')"
          >{{ t('settings.appearance.contrastStrong') }}</button>
        </div>
      </div>

      <!-- 字体选择 -->
      <div class="setting-item">
        <label>{{ t('settings.appearance.font') }}</label>
        <div class="custom-select" :class="{ open: fontMenuOpen }">
          <button type="button" class="custom-select-trigger" @click="toggleMenu('font')">
            <span>{{ currentFontLabel }}</span>
            <svg viewBox="0 0 24 24" width="14" height="14" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round">
              <polyline points="6 9 12 15 18 9"></polyline>
            </svg>
          </button>
          <div v-if="fontMenuOpen" class="custom-select-menu">
            <div
              v-for="opt in fontPresets"
              :key="opt.id"
              class="custom-select-option"
              :class="{ active: fontFamily === opt.id }"
              :style="{ fontFamily: opt.previewFont }"
              @click="selectFontPreset(opt.id)"
            >{{ t(opt.labelKey) }}</div>
          </div>
        </div>
        <div v-if="fontFamily === 'custom'" class="custom-font-row">
          <input
            type="text"
            class="custom-font-input"
            :value="customFontFamily"
            :placeholder="t('settings.appearance.customFontPlaceholder')"
            @input="setCustomFontFamily(($event.target as HTMLInputElement).value)"
          />
          <div class="setting-desc">{{ t('settings.appearance.customFontDesc') }}</div>
        </div>
      </div>

      <!-- 字号（12px ~ 18px 下拉选择） -->
      <div class="setting-item">
        <label>{{ t('settings.general.fontSize') }}</label>
        <div class="custom-select custom-select-compact" :class="{ open: fontSizeMenuOpen }">
          <button type="button" class="custom-select-trigger" @click="toggleMenu('fontSize')">
            <span>{{ fontSize }}px</span>
            <svg viewBox="0 0 24 24" width="14" height="14" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round">
              <polyline points="6 9 12 15 18 9"></polyline>
            </svg>
          </button>
          <div v-if="fontSizeMenuOpen" class="custom-select-menu">
            <div
              v-for="size in fontSizeOptions"
              :key="size"
              class="custom-select-option"
              :class="{ active: fontSize === size }"
              @click="selectFontSize(size)"
            >{{ size }}px</div>
          </div>
        </div>
        <div class="setting-desc">{{ t('settings.general.fontSizeDesc') }}</div>
      </div>
    </div>

    <!-- 二、浅色 / 深色主题配色自定义（独立保存） -->
    <div class="setting-card">
      <div class="card-header card-header-between">
        <div class="card-header-left">
          <svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round">
            <circle cx="13.5" cy="6.5" r=".5" fill="currentColor"></circle>
            <circle cx="17.5" cy="10.5" r=".5" fill="currentColor"></circle>
            <circle cx="8.5" cy="7.5" r=".5" fill="currentColor"></circle>
            <circle cx="6.5" cy="12.5" r=".5" fill="currentColor"></circle>
            <path d="M12 2C6.5 2 2 6.5 2 12s4.5 10 10 10c.926 0 1.648-.746 1.648-1.688 0-.437-.18-.835-.437-1.125-.29-.289-.438-.652-.438-1.125a1.64 1.64 0 0 1 1.668-1.668h1.996c3.051 0 5.555-2.503 5.555-5.554C21.965 6.012 17.461 2 12 2z"></path>
          </svg>
          <h4>{{ isDark ? t('settings.appearance.darkThemeTitle') : t('settings.appearance.lightThemeTitle') }}</h4>
        </div>
        <button
          v-if="!isCurrentThemeDefault"
          type="button"
          class="reset-link-btn"
          @click="resetCurrentTheme"
        >{{ t('settings.appearance.resetTheme') }}</button>
      </div>

      <!-- 配色预设 -->
      <div class="setting-item">
        <label>{{ t('settings.appearance.preset') }}</label>
        <div class="custom-select" :class="{ open: presetMenuOpen }">
          <button type="button" class="custom-select-trigger" @click="toggleMenu('preset')">
            <span>{{ currentPresetLabel }}</span>
            <svg viewBox="0 0 24 24" width="14" height="14" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round">
              <polyline points="6 9 12 15 18 9"></polyline>
            </svg>
          </button>
          <div v-if="presetMenuOpen" class="custom-select-menu">
            <div
              v-for="p in activeThemePresets"
              :key="p.id"
              class="custom-select-option preset-option"
              :class="{ active: activeTheme.preset === p.id }"
              @click="applyPreset(p)"
            >
              <span class="preset-dots">
                <span class="preset-dot" :style="{ background: p.background }"></span>
                <span class="preset-dot" :style="{ background: p.foreground }"></span>
                <span class="preset-dot" :style="{ background: p.accent }"></span>
              </span>
              <span>{{ t(p.labelKey) }}</span>
            </div>
          </div>
        </div>
      </div>

      <!-- Background 背景色 -->
      <div class="setting-item">
        <label>{{ t('settings.appearance.background') }}</label>
        <div class="color-pill">
          <label class="color-swatch-wrap" :style="{ background: activeTheme.background }">
            <input
              type="color"
              class="native-color-input"
              :value="activeTheme.background"
              @input="onColorChange('background', ($event.target as HTMLInputElement).value)"
            />
          </label>
          <input
            type="text"
            class="hex-input"
            :value="bgDraft"
            maxlength="7"
            spellcheck="false"
            @input="bgDraft = ($event.target as HTMLInputElement).value"
            @blur="commitHex('background', bgDraft)"
            @keydown.enter="commitHex('background', bgDraft)"
          />
        </div>
      </div>

      <!-- Foreground 前景色 -->
      <div class="setting-item">
        <label>{{ t('settings.appearance.foreground') }}</label>
        <div class="color-pill">
          <label class="color-swatch-wrap" :style="{ background: activeTheme.foreground }">
            <input
              type="color"
              class="native-color-input"
              :value="activeTheme.foreground"
              @input="onColorChange('foreground', ($event.target as HTMLInputElement).value)"
            />
          </label>
          <input
            type="text"
            class="hex-input"
            :value="fgDraft"
            maxlength="7"
            spellcheck="false"
            @input="fgDraft = ($event.target as HTMLInputElement).value"
            @blur="commitHex('foreground', fgDraft)"
            @keydown.enter="commitHex('foreground', fgDraft)"
          />
        </div>
      </div>

      <!-- Accent 强调色 -->
      <div class="setting-item">
        <label>{{ t('settings.appearance.accent') }}</label>
        <div class="color-pill">
          <label class="color-swatch-wrap" :style="{ background: activeTheme.accent }">
            <input
              type="color"
              class="native-color-input"
              :value="activeTheme.accent"
              @input="onColorChange('accent', ($event.target as HTMLInputElement).value)"
            />
          </label>
          <input
            type="text"
            class="hex-input"
            :value="accentDraft"
            maxlength="7"
            spellcheck="false"
            @input="accentDraft = ($event.target as HTMLInputElement).value"
            @blur="commitHex('accent', accentDraft)"
            @keydown.enter="commitHex('accent', accentDraft)"
          />
        </div>
      </div>

      <!-- 代码高亮风格 -->
      <div class="setting-item">
        <label>{{ t('settings.appearance.codeTheme') }}</label>
        <div class="custom-select" :class="{ open: codeThemeMenuOpen }">
          <button type="button" class="custom-select-trigger" @click="toggleMenu('codeTheme')">
            <span>{{ currentCodeThemeLabel }}</span>
            <svg viewBox="0 0 24 24" width="14" height="14" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round">
              <polyline points="6 9 12 15 18 9"></polyline>
            </svg>
          </button>
          <div v-if="codeThemeMenuOpen" class="custom-select-menu">
            <div
              v-for="opt in codeThemePresets"
              :key="opt.id"
              class="custom-select-option"
              :class="{ active: codeTheme === opt.id }"
              @click="selectCodeTheme(opt.id)"
            >{{ t(opt.labelKey) }}</div>
          </div>
        </div>
      </div>

      <!-- 实时预览区 -->
      <div class="preview-block">
        <div class="preview-header">
          <span>{{ t('settings.appearance.previewTitle') }}</span>
          <span class="preview-accent-link">{{ t('settings.appearance.previewLink') }}</span>
        </div>
        <p class="preview-body">
          {{ t('settings.appearance.previewSampleLead') }}
          <strong>{{ t('settings.appearance.previewSampleStrong') }}</strong>
          <code>GetToolCatalog</code>
        </p>
        <pre class="preview-code"><code v-html="previewCodeHtml"></code></pre>
      </div>
    </div>

    <!-- 三、消息气泡观感 -->
    <div class="setting-card">
      <div class="card-header">
        <svg viewBox="0 0 24 24" width="18" height="18"><path fill="currentColor" d="M20,2H4A2,2 0 0,0 2,4V22L6,18H20A2,2 0 0,0 22,16V4A2,2 0 0,0 20,2M20,16H5.17L4,17.17V4H20V16Z"/></svg>
        <h4>{{ t('settings.appearance.sectionBubble') }}</h4>
      </div>
      <div class="setting-item">
        <label>{{ t('settings.general.agentMessageOpacity') }}</label>
        <div class="slider-control">
          <div class="slider-track-wrap">
            <input
              type="range"
              min="0"
              max="100"
              :value="agentMessageOpacity"
              class="range-slider"
              :style="{ '--fill-pct': agentMessageOpacity + '%' }"
              @input="setAgentMessageOpacity(Number(($event.target as HTMLInputElement).value))"
            />
          </div>
          <span class="slider-value">{{ agentMessageOpacity }}%</span>
        </div>
      </div>
      <div class="setting-item">
        <label>{{ t('settings.general.userMessageOpacity') }}</label>
        <div class="slider-control">
          <div class="slider-track-wrap">
            <input
              type="range"
              min="0"
              max="100"
              :value="userMessageOpacity"
              class="range-slider"
              :style="{ '--fill-pct': userMessageOpacity + '%' }"
              @input="setUserMessageOpacity(Number(($event.target as HTMLInputElement).value))"
            />
          </div>
          <span class="slider-value">{{ userMessageOpacity }}%</span>
        </div>
      </div>
    </div>

    <!-- 四、状态指示（侧边栏底部内存微标） -->
    <div class="setting-card">
      <div class="card-header">
        <svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round">
          <rect x="4" y="4" width="16" height="16" rx="2" />
          <rect x="9" y="9" width="6" height="6" />
          <line x1="9" y1="1" x2="9" y2="4" />
          <line x1="15" y1="1" x2="15" y2="4" />
          <line x1="9" y1="20" x2="9" y2="23" />
          <line x1="15" y1="20" x2="15" y2="23" />
          <line x1="20" y1="9" x2="23" y2="9" />
          <line x1="20" y1="14" x2="23" y2="14" />
          <line x1="1" y1="9" x2="4" y2="9" />
          <line x1="1" y1="14" x2="4" y2="14" />
        </svg>
        <h4>{{ t('settings.appearance.sectionStatus') }}</h4>
      </div>

      <div class="setting-item">
        <label>{{ t('settings.appearance.showMemoryIndicator') }}</label>
        <label class="toggle-switch">
          <input
            type="checkbox"
            :checked="showMemoryIndicator"
            @change="setShowMemoryIndicator(($event.target as HTMLInputElement).checked)"
          />
          <span class="toggle-slider"></span>
        </label>
        <div class="setting-desc">{{ t('settings.appearance.showMemoryIndicatorDesc') }}</div>
      </div>

      <div v-if="showMemoryIndicator" class="setting-item">
        <label>{{ t('settings.appearance.memoryIndicatorUnit') }}</label>
        <div class="segmented-control">
          <button
            type="button"
            class="seg-btn"
            :class="{ active: memoryIndicatorUnit === 'mb' }"
            @click="setMemoryIndicatorUnit('mb')"
          >{{ t('settings.appearance.memoryUnitMb') }}</button>
          <button
            type="button"
            class="seg-btn"
            :class="{ active: memoryIndicatorUnit === 'percent' }"
            @click="setMemoryIndicatorUnit('percent')"
          >{{ t('settings.appearance.memoryUnitPercent') }}</button>
        </div>
      </div>
    </div>
  </div>
</template>

<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import { useTheme } from "../../composables/useTheme";
import {
  FONT_SIZE_PRESETS,
  usePreferences,
  type MemoryIndicatorUnit,
} from "../../composables/usePreferences";
import {
  CODE_THEME_PRESETS,
  DARK_THEME_PRESETS,
  DEFAULT_DARK_THEME,
  DEFAULT_LIGHT_THEME,
  FONT_PRESETS,
  LIGHT_THEME_PRESETS,
  normalizeHexColor,
  type CodeThemePreset,
  type FontFamilyPreset,
  type ThemePresetOption,
  type UiContrast,
} from "../../utils/appearance";
import { highlightCodeToHtml } from "../../utils/codeHighlight";

const { t } = useI18n();
const { isDark, themeMode, setThemeMode } = useTheme();
const uiPrefs = usePreferences();

const uiContrast = computed(() => uiPrefs.uiContrast);
const setUiContrast = (val: UiContrast) => uiPrefs.setUiContrast(val);

const fontFamily = computed(() => uiPrefs.fontFamily);
const customFontFamily = computed(() => uiPrefs.customFontFamily);
const setCustomFontFamily = (val: string) => uiPrefs.setCustomFontFamily(val);
const fontPresets = FONT_PRESETS;

const fontSize = computed(() => uiPrefs.fontSize);
const fontSizeOptions = FONT_SIZE_PRESETS;

const agentMessageOpacity = computed(() => uiPrefs.agentMessageOpacity);
const setAgentMessageOpacity = (val: number) => uiPrefs.setAgentMessageOpacity(val);
const userMessageOpacity = computed(() => uiPrefs.userMessageOpacity);
const setUserMessageOpacity = (val: number) => uiPrefs.setUserMessageOpacity(val);

const showMemoryIndicator = computed(() => uiPrefs.showMemoryIndicator);
const setShowMemoryIndicator = (val: boolean) => uiPrefs.setShowMemoryIndicator(val);
const memoryIndicatorUnit = computed(() => uiPrefs.memoryIndicatorUnit);
const setMemoryIndicatorUnit = (val: MemoryIndicatorUnit) => uiPrefs.setMemoryIndicatorUnit(val);

const fontMenuOpen = ref(false);
const fontSizeMenuOpen = ref(false);
const presetMenuOpen = ref(false);
const codeThemeMenuOpen = ref(false);

const codeTheme = computed(() => uiPrefs.codeTheme);
const codeThemePresets = CODE_THEME_PRESETS;
const currentCodeThemeLabel = computed(() => {
  const found = codeThemePresets.find((c) => c.id === codeTheme.value);
  return found ? t(found.labelKey) : t("settings.appearance.codeThemeAuto");
});

const previewCodeHtml = highlightCodeToHtml(
  '// 语法高亮实时预览\nasync function runAgent(model: string, maxTokens = 4096) {\n  return { model, maxTokens, ok: true };\n}',
  'typescript',
);

const toggleMenu = (target: "font" | "fontSize" | "preset" | "codeTheme") => {
  fontMenuOpen.value = target === "font" ? !fontMenuOpen.value : false;
  fontSizeMenuOpen.value = target === "fontSize" ? !fontSizeMenuOpen.value : false;
  presetMenuOpen.value = target === "preset" ? !presetMenuOpen.value : false;
  codeThemeMenuOpen.value = target === "codeTheme" ? !codeThemeMenuOpen.value : false;
};

const selectFontSize = (size: number) => {
  uiPrefs.setFontSize(size);
  fontSizeMenuOpen.value = false;
};

const selectCodeTheme = (id: CodeThemePreset) => {
  uiPrefs.setCodeTheme(id);
  codeThemeMenuOpen.value = false;
};

const currentFontLabel = computed(() => {
  const found = fontPresets.find((f) => f.id === fontFamily.value);
  return found ? t(found.labelKey) : t("settings.appearance.fontDefault");
});

const selectFontPreset = (id: FontFamilyPreset) => {
  uiPrefs.setFontFamily(id);
  fontMenuOpen.value = false;
};

// 当前编辑的是浅色主题还是深色主题（与当前视觉模式联动）
const activeTheme = computed(() => (isDark.value ? uiPrefs.darkTheme : uiPrefs.lightTheme));
const activeThemePresets = computed(() => (isDark.value ? DARK_THEME_PRESETS : LIGHT_THEME_PRESETS));
const activeDefaultTheme = computed(() => (isDark.value ? DEFAULT_DARK_THEME : DEFAULT_LIGHT_THEME));

const isCurrentThemeDefault = computed(() => {
  const cur = activeTheme.value;
  const def = activeDefaultTheme.value;
  return (
    cur.background.toUpperCase() === def.background &&
    cur.foreground.toUpperCase() === def.foreground &&
    cur.accent.toUpperCase() === def.accent
  );
});

const currentPresetLabel = computed(() => {
  const matched = activeThemePresets.value.find((p) => p.id === activeTheme.value.preset);
  return matched ? t(matched.labelKey) : t("settings.appearance.presetCustom");
});

const updateActiveTheme = (patch: Partial<{ preset: string; background: string; foreground: string; accent: string }>) => {
  const next = { ...activeTheme.value, ...patch };
  if (isDark.value) {
    uiPrefs.setDarkTheme(next);
  } else {
    uiPrefs.setLightTheme(next);
  }
};

const applyPreset = (p: ThemePresetOption) => {
  updateActiveTheme({
    preset: p.id,
    background: p.background,
    foreground: p.foreground,
    accent: p.accent,
  });
  presetMenuOpen.value = false;
};

const resetCurrentTheme = () => {
  updateActiveTheme({ ...activeDefaultTheme.value });
};

// Hex 输入草稿，避免打字中途被立即重置
const bgDraft = ref(activeTheme.value.background);
const fgDraft = ref(activeTheme.value.foreground);
const accentDraft = ref(activeTheme.value.accent);

watch(
  activeTheme,
  (val) => {
    bgDraft.value = val.background;
    fgDraft.value = val.foreground;
    accentDraft.value = val.accent;
  },
  { immediate: true },
);

const onColorChange = (field: "background" | "foreground" | "accent", hex: string) => {
  const normalized = normalizeHexColor(hex, activeTheme.value[field]);
  updateActiveTheme({ [field]: normalized });
};

const commitHex = (field: "background" | "foreground" | "accent", raw: string) => {
  const normalized = normalizeHexColor(raw, activeTheme.value[field]);
  updateActiveTheme({ [field]: normalized });
  if (field === "background") bgDraft.value = normalized;
  if (field === "foreground") fgDraft.value = normalized;
  if (field === "accent") accentDraft.value = normalized;
};

// 点击空白处收起下拉菜单
const handleOutsideClick = (e: MouseEvent) => {
  const target = e.target as HTMLElement | null;
  if (!target?.closest(".custom-select")) {
    fontMenuOpen.value = false;
    fontSizeMenuOpen.value = false;
    presetMenuOpen.value = false;
    codeThemeMenuOpen.value = false;
  }
};

onMounted(() => document.addEventListener("click", handleOutsideClick));
onUnmounted(() => document.removeEventListener("click", handleOutsideClick));
</script>

<style scoped>
.appearance-tab-content {
  display: flex;
  flex-direction: column;
  gap: 16px;
}

.setting-card {
  background: var(--glass-bg-heavy);
  border: 1px solid var(--glass-border-subtle);
  border-radius: var(--radius-lg);
  padding: 16px 20px;
}

.card-header {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-bottom: 10px;
  padding-bottom: 10px;
  border-bottom: 1px solid var(--glass-border-subtle);
  color: var(--text-soft);
}

.card-header-between {
  justify-content: space-between;
}

.card-header-left {
  display: flex;
  align-items: center;
  gap: 8px;
}

.card-header h4 {
  margin: 0;
  font-size: 0.75rem;
  font-weight: 600;
  letter-spacing: 0.04em;
  text-transform: uppercase;
  color: var(--text-faint);
}

.reset-link-btn {
  border: none;
  background: transparent;
  color: var(--accent-blue);
  font-size: 0.78rem;
  font-weight: 500;
  cursor: pointer;
  padding: 2px 6px;
  border-radius: 6px;
}

.reset-link-btn:hover {
  background: color-mix(in srgb, var(--accent-blue) 10%, transparent);
}

.setting-item {
  display: flex;
  flex-direction: row;
  flex-wrap: wrap;
  align-items: center;
  column-gap: 20px;
  row-gap: 6px;
  padding: 13px 2px;
  border-bottom: 1px solid var(--glass-border-subtle);
}

.setting-item:last-child {
  border-bottom: none;
}

.setting-item > label {
  flex: 1 1 auto;
  min-width: 0;
  font-size: 0.8667rem;
  font-weight: 500;
  color: var(--text-main);
}

.setting-item > .toggle-switch {
  flex: 0 0 auto;
  position: relative;
  display: inline-block;
  width: 44px;
  height: 24px;
  cursor: pointer;
}

.toggle-switch input {
  opacity: 0;
  width: 0;
  height: 0;
}

.toggle-slider {
  position: absolute;
  top: 0;
  left: 0;
  right: 0;
  bottom: 0;
  background: var(--glass-bg-light);
  border: 1px solid var(--glass-border);
  border-radius: 12px;
  transition: all 0.2s;
}

.toggle-slider::before {
  content: "";
  position: absolute;
  height: 18px;
  width: 18px;
  left: 2px;
  bottom: 2px;
  background: var(--text-muted);
  border-radius: 50%;
  transition: all 0.2s;
}

.toggle-switch input:checked + .toggle-slider {
  background: var(--accent-blue);
  border-color: var(--accent-blue);
}

.toggle-switch input:checked + .toggle-slider::before {
  transform: translateX(20px);
  background: #ffffff;
}

.setting-desc {
  flex-basis: 100%;
  font-size: 0.8rem;
  color: var(--text-muted);
  line-height: 1.5;
}

/* 分段选择器（对齐反重力圆角药丸风格） */
.segmented-control {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  padding: 3px;
  border-radius: 10px;
  background: var(--surface-1);
  border: 1px solid var(--glass-border-subtle);
}

.seg-btn {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 5px 12px;
  border: none;
  border-radius: 7px;
  background: transparent;
  color: var(--text-muted);
  font-family: inherit;
  font-size: 0.8rem;
  font-weight: 500;
  cursor: pointer;
  transition: background var(--transition-fast), color var(--transition-fast), box-shadow var(--transition-fast);
}

.seg-btn:hover {
  color: var(--text-main);
}

.seg-btn.active {
  background: var(--bg-panel);
  color: var(--text-main);
  font-weight: 600;
  box-shadow: var(--shadow-sm);
}

/* 下拉选择器 */
.custom-select {
  position: relative;
  min-width: 200px;
}

.custom-select-compact {
  min-width: 112px;
}

.custom-select-trigger {
  width: 100%;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 7px 12px;
  border-radius: 9px;
  border: 1px solid var(--border-color);
  background: var(--surface-1);
  color: var(--text-main);
  font-family: inherit;
  font-size: 0.82rem;
  font-weight: 500;
  cursor: pointer;
  transition: border-color var(--transition-fast), background var(--transition-fast);
}

.custom-select-trigger:hover {
  border-color: var(--border-strong);
}

.custom-select-menu {
  position: absolute;
  top: calc(100% + 6px);
  right: 0;
  min-width: 100%;
  z-index: 40;
  padding: 4px;
  border-radius: 10px;
  border: 1px solid var(--border-color);
  background: var(--surface-overlay);
  box-shadow: var(--shadow-md);
}

.custom-select-option {
  padding: 8px 10px;
  border-radius: 7px;
  font-size: 0.82rem;
  color: var(--text-main);
  cursor: pointer;
  white-space: nowrap;
}

.custom-select-option:hover {
  background: var(--surface-1);
}

.custom-select-option.active {
  background: var(--surface-2);
  font-weight: 600;
}

.preset-option {
  display: flex;
  align-items: center;
  gap: 8px;
}

.preset-dots {
  display: inline-flex;
  align-items: center;
  gap: 3px;
}

.preset-dot {
  width: 10px;
  height: 10px;
  border-radius: 50%;
  border: 1px solid var(--border-color);
}

/* 自定义字体输入框 */
.custom-font-row {
  flex-basis: 100%;
  display: flex;
  flex-direction: column;
  gap: 6px;
  margin-top: 4px;
}

.custom-font-input {
  width: 100%;
  padding: 8px 12px;
  border-radius: 8px;
  border: 1px solid var(--border-color);
  background: var(--bg-panel);
  color: var(--text-main);
  font-family: inherit;
  font-size: 0.84rem;
}

.custom-font-input:focus {
  outline: none;
  border-color: var(--accent-blue);
}

/* 颜色选择胶囊（对齐反重力色块 + Hex） */
.color-pill {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  padding: 4px 10px 4px 6px;
  border-radius: 9px;
  border: 1px solid var(--border-color);
  background: var(--surface-1);
}

.color-swatch-wrap {
  position: relative;
  width: 20px;
  height: 20px;
  border-radius: 5px;
  border: 1px solid var(--border-strong);
  cursor: pointer;
  overflow: hidden;
  flex-shrink: 0;
}

.native-color-input {
  position: absolute;
  inset: -4px;
  width: 30px;
  height: 30px;
  opacity: 0;
  cursor: pointer;
}

.hex-input {
  width: 74px;
  border: none;
  background: transparent;
  color: var(--text-main);
  font-family: var(--font-mono);
  font-size: 0.8rem;
  font-weight: 500;
  text-transform: uppercase;
}

.hex-input:focus {
  outline: none;
}

/* 实时预览区 */
.preview-block {
  margin-top: 12px;
  padding: 12px 14px;
  border-radius: var(--radius-md);
  border: 1px solid var(--border-color);
  background: var(--bg-panel);
}

.preview-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  margin-bottom: 6px;
  font-size: 0.74rem;
  color: var(--text-muted);
}

.preview-accent-link {
  color: var(--accent-blue);
  font-weight: 600;
}

.preview-body {
  margin: 0;
  font-size: 0.88rem;
  line-height: 1.65;
  color: var(--text-main);
}

.preview-body strong {
  font-weight: var(--fw-semibold);
}

.preview-body code {
  margin-left: 4px;
  padding: 0.1em 0.35em;
  border-radius: 4px;
  background: var(--code-inline-bg);
  font-family: var(--font-mono);
  font-size: 0.88em;
}

.preview-code {
  margin: 10px 0 0;
  padding: 10px 12px;
  border-radius: 7px;
  border: 1px solid var(--glass-border-subtle);
  background: var(--surface-1);
  font-family: var(--font-mono);
  font-size: 0.78rem;
  line-height: 1.55;
  overflow-x: auto;
  color: var(--text-main);
}

/* 透明度滑块 */
.slider-control {
  display: flex;
  align-items: center;
  gap: 12px;
  min-width: 190px;
}

.slider-track-wrap {
  flex: 1;
  display: flex;
  align-items: center;
}

.range-slider {
  width: 100%;
  accent-color: var(--accent-blue);
  cursor: pointer;
}

.slider-value {
  min-width: 38px;
  text-align: right;
  font-family: var(--font-mono);
  font-size: 0.8rem;
  color: var(--text-muted);
}
</style>
