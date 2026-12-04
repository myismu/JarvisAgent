<!--
# PromptsTab.vue — 设置页「提示词」tab（中英双语管理）

可视化查看与编辑系统提示词（14 份中英双语内置规则 + 1 份跨语言共用的个人开发规范）：
- 左侧采用「顶部固定语言控制栏 + 置顶个人规范卡片 + 独立滚动的系统内置规则分层目录」布局；
- 支持「跟随界面 / 中文 / English」三段语言切换；编辑保存按语言懒落盘至 `data/prompts/{zh,en}/`
  （个人规范落在 `data/prompts/custom_rules.md` 跨语言共享）；
- 恢复默认 = 删除对应语言的磁盘覆盖回落内置；拼装预览实时展示当前语言下的完整拼装文本。

## Key Exports
- `PromptsTab`: 提示词管理 tab 主组件

## Dependencies
- Internal: `../../api`, `../../types`, `../../composables/usePreferences`, `../../utils/commandError`
- External: `vue`, `vue-i18n`
-->
<script setup lang="ts">
import { ref, computed, onMounted, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import {
  getAssembledSystemPrompt,
  getPromptDetail,
  listPrompts,
  resetPrompt,
  savePrompt,
} from '../../api';
import type { PromptMeta, PromptDetail } from '../../types';
import {
  resolvePromptLang,
  usePreferences,
  type PromptLanguageMode,
} from '../../composables/usePreferences';
import { extractCommandErrorMessage } from '../../utils/commandError';

const { t, te } = useI18n();
const uiPrefs = usePreferences();

const prompts = ref<PromptMeta[]>([]);
const loading = ref(true);
const error = ref<string | null>(null);
const selectedPath = ref<string | null>(null);
const detail = ref<PromptDetail | null>(null);
const detailLoading = ref(false);
const editText = ref('');
const dirty = ref(false);
const saving = ref(false);
// 「对照内置版」展开态：只在提示条出现时可展开（内置版落后 / 基线未知），切换提示词或状态回到正常时收起
const showCompare = ref(false);

// 预览弹层：target 决定看哪条拼装链路（主 Agent system / 子代理 system / 动态上下文），三份互相独立
const showPreview = ref(false);
const previewContent = ref('');
const previewTarget = ref<'main' | 'subagent' | 'dynamic'>('main');
const previewMode = ref<'edit' | 'plan'>('edit');
const previewLoading = ref(false);

// 系统提示词语言模式（auto / zh / en）与实际生效语言（zh / en）
const promptLanguageMode = computed(() => uiPrefs.promptLanguage.value);
const effectivePromptLang = computed(() => uiPrefs.effectivePromptLang.value);
const effectiveLangDisplayName = computed(() =>
  effectivePromptLang.value === 'en'
    ? t('settings.prompts.langNameEn')
    : t('settings.prompts.langNameZh'),
);
const promptLangHint = computed(() =>
  promptLanguageMode.value === 'auto'
    ? t('settings.prompts.promptLangAutoHint', { lang: effectiveLangDisplayName.value })
    : t('settings.prompts.promptLangFixedHint', { lang: effectiveLangDisplayName.value }),
);

/**
 * 将后端注册表路径（如 `os/windows-bash.md`）转换为前端 vue-i18n 安全键（`os_windows_bash`），
 * 避免路径中的 `.` 被 vue-i18n 当成嵌套层级分隔符。
 */
const promptPathToKey = (path: string) =>
  path.replace(/\.md$/i, '').replace(/[/\\-]/g, '_');

const localizedPromptName = (path: string, fallback: string) => {
  const key = `settings.prompts.files.${promptPathToKey(path)}.name`;
  return te(key) ? t(key) : fallback;
};

const localizedPromptDesc = (path: string, fallback: string) => {
  const key = `settings.prompts.files.${promptPathToKey(path)}.desc`;
  return te(key) ? t(key) : fallback;
};

// 内置系统规则分组顺序（个人开发规范单独置顶突出显示，不与底层系统规则混排）
const BUILTIN_CATEGORY_ORDER = ['base', 'audience', 'mode', 'os', 'subagent'] as const;
const CATEGORY_META: Record<string, { titleKey: string; scopeKey: string }> = {
  base: { titleKey: 'settings.prompts.catBase', scopeKey: 'settings.prompts.scopeSystem' },
  audience: { titleKey: 'settings.prompts.catAudience', scopeKey: 'settings.prompts.scopeSystem' },
  mode: { titleKey: 'settings.prompts.catMode', scopeKey: 'settings.prompts.scopeDynamic' },
  os: { titleKey: 'settings.prompts.catOs', scopeKey: 'settings.prompts.scopeSystem' },
  subagent: { titleKey: 'settings.prompts.catSubagent', scopeKey: 'settings.prompts.scopeSystem' },
};

/** 置顶个人开发规范项（用户最常自定义的一级主入口） */
const personalPrompt = computed<PromptMeta | null>(
  () => prompts.value.find(p => p.category === 'personal') ?? null,
);

/** 内置系统规则分组列表 */
const builtinGroups = computed(() => {
  const map = new Map<string, PromptMeta[]>();
  for (const p of prompts.value) {
    if (p.category === 'personal') continue;
    if (!map.has(p.category)) map.set(p.category, []);
    map.get(p.category)!.push(p);
  }
  return BUILTIN_CATEGORY_ORDER.filter(c => map.has(c)).map(c => ({
    key: c,
    titleKey: CATEGORY_META[c].titleKey,
    scopeKey: CATEGORY_META[c].scopeKey,
    items: map.get(c)!,
  }));
});

// 内置版变更提示条：状态取值来自后端（见 contracts.ts PromptDetail.builtinState）。
const builtinNoticeKey = computed(() => {
  const state = detail.value?.builtinState;
  if (state === 'outdated') return 'settings.prompts.builtinOutdatedHint';
  if (state === 'unknownBase') return 'settings.prompts.builtinUnknownBaseHint';
  return null;
});

/** 重新加载当前生效语言下的提示词清单与选中项详情 */
const reloadForCurrentLang = async (preservePath?: string | null) => {
  const lang = effectivePromptLang.value;
  loading.value = prompts.value.length === 0;
  error.value = null;
  try {
    prompts.value = await listPrompts(lang);
    const targetPath =
      preservePath && prompts.value.some(p => p.path === preservePath)
        ? preservePath
        : prompts.value[0]?.path ?? null;
    if (targetPath) {
      await loadPromptDetail(targetPath);
    } else {
      selectedPath.value = null;
      detail.value = null;
      editText.value = '';
      dirty.value = false;
    }
  } catch (err) {
    error.value = extractCommandErrorMessage(err);
    console.error('Failed to load prompts:', err);
  } finally {
    loading.value = false;
  }
};

const loadPromptDetail = async (path: string) => {
  selectedPath.value = path;
  detailLoading.value = true;
  detail.value = null;
  showCompare.value = false;
  try {
    detail.value = await getPromptDetail(path, effectivePromptLang.value);
    editText.value = detail.value.currentContent;
    dirty.value = false;
  } catch (err) {
    console.error('Failed to load prompt detail:', err);
    error.value = extractCommandErrorMessage(err);
  } finally {
    detailLoading.value = false;
  }
};

onMounted(async () => {
  await reloadForCurrentLang();
});

// 监听实际生效语言变化（包含提示词页手动切换，以及 auto 模式下常规设置改界面语言）
watch(effectivePromptLang, async () => {
  await reloadForCurrentLang(selectedPath.value);
  if (showPreview.value) {
    await rePreview();
  }
});

const selectPromptLanguageMode = (mode: PromptLanguageMode) => {
  if (mode === promptLanguageMode.value) return;
  const nextEffective = resolvePromptLang(mode, uiPrefs.locale.value);
  if (dirty.value && nextEffective !== effectivePromptLang.value) {
    if (!confirm(t('settings.prompts.unsavedConfirm'))) return;
  }
  uiPrefs.setPromptLanguage(mode);
};

const selectPrompt = async (path: string) => {
  if (dirty.value && !confirm(t('settings.prompts.unsavedConfirm'))) return;
  await loadPromptDetail(path);
};

const onEdit = () => {
  dirty.value = detail.value ? editText.value !== detail.value.currentContent : false;
};

const save = async () => {
  if (!selectedPath.value) return;
  saving.value = true;
  const lang = effectivePromptLang.value;
  try {
    await savePrompt(selectedPath.value, editText.value, lang);
    // 刷新列表状态（customized 徽标、体积）
    prompts.value = await listPrompts(lang);
    detail.value = await getPromptDetail(selectedPath.value, lang);
    dirty.value = false;
  } catch (err) {
    console.error('Failed to save prompt:', err);
    error.value = extractCommandErrorMessage(err);
  } finally {
    saving.value = false;
  }
};

const reset = async () => {
  if (!selectedPath.value) return;
  const confirmKey = detail.value?.optional
    ? 'settings.prompts.clearConfirm'
    : 'settings.prompts.resetConfirm';
  if (!confirm(t(confirmKey))) return;
  const lang = effectivePromptLang.value;
  try {
    await resetPrompt(selectedPath.value, lang);
    prompts.value = await listPrompts(lang);
    detail.value = await getPromptDetail(selectedPath.value, lang);
    editText.value = detail.value.currentContent;
    dirty.value = false;
    showCompare.value = false;
  } catch (err) {
    console.error('Failed to reset prompt:', err);
    error.value = extractCommandErrorMessage(err);
  }
};

const openPreview = async () => {
  showPreview.value = true;
  await rePreview();
};

const rePreview = async () => {
  previewLoading.value = true;
  try {
    previewContent.value = await getAssembledSystemPrompt({
      target: previewTarget.value,
      audience: uiPrefs.agentAudience.value,
      // 模式只对动态上下文有意义（mode_rules 是它的一部分）；system 两份不受模式影响
      workMode: previewTarget.value === 'dynamic' ? previewMode.value : null,
      workspace: '',
      lang: effectivePromptLang.value,
    });
  } catch (err) {
    previewContent.value = extractCommandErrorMessage(err);
  } finally {
    previewLoading.value = false;
  }
};
</script>

<template>
  <div class="prompts-tab">
    <!-- 左：固定控制头（语言 + 预览）+ 独立滚动分层目录（个人规范置顶 + 系统规则分组） -->
    <div class="prompts-sidebar">
      <div class="prompts-sidebar-header">
        <div class="prompt-lang-head">
          <span class="prompt-lang-label">{{ t('settings.prompts.promptLangLabel') }}</span>
          <button
            type="button"
            class="preview-entry-btn"
            :title="t('settings.prompts.previewAssembled')"
            @click="openPreview"
          >
            <svg viewBox="0 0 24 24" width="13" height="13" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <path d="M1 12s4-8 11-8 11 8 11 8-4 8-11 8-11-8-11-8z"></path>
              <circle cx="12" cy="12" r="3"></circle>
            </svg>
            <span>{{ t('settings.prompts.previewShort') }}</span>
          </button>
        </div>

        <div class="prompt-lang-switch" role="group" :aria-label="t('settings.prompts.promptLangLabel')">
          <button
            type="button"
            class="prompt-lang-btn"
            :class="{ active: promptLanguageMode === 'auto' }"
            @click="selectPromptLanguageMode('auto')"
          >{{ t('settings.prompts.promptLangAuto') }}</button>
          <button
            type="button"
            class="prompt-lang-btn"
            :class="{ active: promptLanguageMode === 'zh' }"
            @click="selectPromptLanguageMode('zh')"
          >{{ t('settings.prompts.promptLangZh') }}</button>
          <button
            type="button"
            class="prompt-lang-btn"
            :class="{ active: promptLanguageMode === 'en' }"
            @click="selectPromptLanguageMode('en')"
          >{{ t('settings.prompts.promptLangEn') }}</button>
        </div>

        <div class="prompt-lang-hint" :title="promptLangHint">{{ promptLangHint }}</div>
      </div>

      <div class="prompts-nav-scroll">
        <div v-if="loading" class="prompts-loading">{{ t('settings.prompts.loading') }}</div>
        <div v-else-if="error && prompts.length === 0" class="prompts-error">{{ error }}</div>
        <template v-else>
          <!-- 主入口：个人开发规范独立卡片置顶，跨项目与跨语言共用 -->
          <div
            v-if="personalPrompt"
            class="prompt-item personal-prompt-card"
            :class="{ active: selectedPath === personalPrompt.path }"
            :title="localizedPromptDesc(personalPrompt.path, personalPrompt.description)"
            @click="selectPrompt(personalPrompt.path)"
          >
            <div class="prompt-item-lead">
              <svg class="personal-icon" viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"></path>
                <polyline points="14 2 14 8 20 8"></polyline>
                <line x1="8" y1="13" x2="16" y2="13"></line>
                <line x1="8" y1="17" x2="13" y2="17"></line>
              </svg>
              <span class="prompt-name">{{ localizedPromptName(personalPrompt.path, personalPrompt.displayName) }}</span>
            </div>
            <div class="prompt-item-badges">
              <span v-if="personalPrompt.customized" class="badge customized">{{ t('settings.prompts.customized') }}</span>
              <span v-else class="badge muted">{{ t('settings.prompts.notConfigured') }}</span>
            </div>
          </div>

          <div v-if="personalPrompt && builtinGroups.length > 0" class="prompts-section-divider"></div>

          <!-- 次级目录：系统内置规则按职责紧凑分组，标题单行不折行 -->
          <div v-for="group in builtinGroups" :key="group.key" class="prompts-group">
            <div class="group-header">
              <span class="group-title">{{ t(group.titleKey) }}</span>
              <span class="group-scope" :class="{ dynamic: group.key === 'mode' }">{{ t(group.scopeKey) }}</span>
            </div>
            <div class="group-items">
              <div
                v-for="p in group.items"
                :key="p.path"
                class="prompt-item"
                :class="{ active: selectedPath === p.path }"
                :title="localizedPromptDesc(p.path, p.description)"
                @click="selectPrompt(p.path)"
              >
                <span class="prompt-name">{{ localizedPromptName(p.path, p.displayName) }}</span>
                <div class="prompt-item-badges">
                  <span v-if="p.builtinState === 'outdated'" class="badge builtin-outdated">{{ t('settings.prompts.builtinOutdated') }}</span>
                  <span v-else-if="p.customized" class="badge customized">{{ t('settings.prompts.customized') }}</span>
                  <span v-if="p.isPlatformActive" class="badge platform">{{ t('settings.prompts.thisMachine') }}</span>
                </div>
              </div>
            </div>
          </div>
        </template>
      </div>
    </div>

    <!-- 右：编辑器 -->
    <div class="prompts-editor">
      <template v-if="detail">
        <div class="editor-header">
          <div class="editor-title">
            <div class="editor-title-row">
              <h4>{{ localizedPromptName(detail.path, detail.displayName) }}</h4>
              <span v-if="!detail.optional" class="badge lang-pill">{{ effectiveLangDisplayName }}</span>
            </div>
            <div class="editor-desc">{{ localizedPromptDesc(detail.path, detail.description) }}</div>
            <div class="editor-sub">
              <span class="mono">{{ detail.optional ? detail.path : `${effectivePromptLang}/${detail.path}` }}</span>
              <span class="sep">·</span>
              <span>{{ detail.goesIntoSystem ? t('settings.prompts.effNewSession') : t('settings.prompts.effNextTurn') }}</span>
              <span class="sep">·</span>
              <span>{{ detail.customized ? t('settings.prompts.customVersion') : (detail.optional ? t('settings.prompts.notConfigured') : t('settings.prompts.embeddedVersion')) }}</span>
            </div>
          </div>
          <div class="editor-actions">
            <button
              v-if="detail.customized"
              class="btn ghost danger"
              @click="reset"
            >{{ detail.optional ? t('settings.prompts.clearRules') : t('settings.prompts.resetDefault') }}</button>
            <button class="btn primary" :disabled="!dirty || saving" @click="save">
              {{ saving ? t('settings.prompts.saving') : t('settings.prompts.save') }}
            </button>
          </div>
        </div>

        <!-- 内置版变更提示条：outdated / unknownBase 才出现；按钮展开下方并排对照区 -->
        <div
          v-if="builtinNoticeKey"
          class="builtin-notice"
          :class="detail.builtinState === 'outdated' ? 'tone-outdated' : 'tone-unknown'"
        >
          <span class="notice-text">{{ t(builtinNoticeKey) }}</span>
          <button
            class="notice-toggle"
            :class="{ active: showCompare }"
            :aria-expanded="showCompare"
            @click="showCompare = !showCompare"
          >{{ t('settings.prompts.compareBuiltin') }}</button>
        </div>

        <!-- 并排对照：左 = 编辑器当前内容（自定义版，可能含未保存修改），右 = 内置出厂版原文。
             刻意不引入 diff 库，纯文本两栏人眼比对即可。 -->
        <div v-if="builtinNoticeKey && showCompare" class="compare-panel">
          <div class="compare-col">
            <div class="compare-col-title">{{ t('settings.prompts.customVersion') }}</div>
            <pre class="compare-body">{{ editText }}</pre>
          </div>
          <div class="compare-col">
            <div class="compare-col-title">{{ t('settings.prompts.embeddedVersion') }}</div>
            <pre class="compare-body">{{ detail.embeddedContent }}</pre>
          </div>
        </div>

        <textarea
          v-model="editText"
          class="editor-textarea"
          spellcheck="false"
          :placeholder="detail.optional && !detail.customized ? t('settings.prompts.personalPlaceholder') : ''"
          @input="onEdit"
        ></textarea>

        <div class="editor-footer">
          <span v-if="dirty">{{ t('settings.prompts.dirtyHint') }}</span>
          <span v-else>{{ detail.customized ? t('settings.prompts.customizedHint') : (detail.optional ? t('settings.prompts.optionalHint') : t('settings.prompts.embeddedHint')) }}</span>
          <span class="eff-hint">{{ detail.goesIntoSystem ? t('settings.prompts.newSessionHint') : t('settings.prompts.nextTurnHint') }}</span>
        </div>
      </template>
      <div v-else-if="detailLoading" class="prompts-loading">{{ t('settings.prompts.loading') }}</div>
    </div>

    <!-- 预览弹层 -->
    <div v-if="showPreview" class="preview-overlay" @click.self="showPreview = false">
      <div class="preview-modal">
        <div class="preview-header">
          <div class="preview-title-wrap">
            <h4>{{ t('settings.prompts.previewTitle') }}</h4>
            <span class="badge lang-pill">{{ effectiveLangDisplayName }}</span>
          </div>
          <button
            type="button"
            class="icon-btn preview-close-btn"
            :aria-label="t('settings.close')"
            @click="showPreview = false"
          >
            <svg viewBox="0 0 24 24" width="16" height="16" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <line x1="18" y1="6" x2="6" y2="18"></line>
              <line x1="6" y1="6" x2="18" y2="18"></line>
            </svg>
          </button>
        </div>

        <div class="preview-toolbar">
          <div class="preview-segment" role="tablist">
            <button
              type="button"
              class="display-btn"
              :class="{ active: previewTarget === 'main' }"
              @click="previewTarget = 'main'; rePreview()"
            >{{ t('settings.prompts.targetMain') }}</button>
            <button
              type="button"
              class="display-btn"
              :class="{ active: previewTarget === 'subagent' }"
              @click="previewTarget = 'subagent'; rePreview()"
            >{{ t('settings.prompts.targetSubagent') }}</button>
            <button
              type="button"
              class="display-btn"
              :class="{ active: previewTarget === 'dynamic' }"
              @click="previewTarget = 'dynamic'; rePreview()"
            >{{ t('settings.prompts.targetDynamic') }}</button>
          </div>

          <div v-if="previewTarget === 'dynamic'" class="preview-segment preview-mode-segment" role="group">
            <button
              type="button"
              class="display-btn"
              :class="{ active: previewMode === 'edit' }"
              @click="previewMode = 'edit'; rePreview()"
            >{{ t('settings.prompts.modeEdit') }}</button>
            <button
              type="button"
              class="display-btn"
              :class="{ active: previewMode === 'plan' }"
              @click="previewMode = 'plan'; rePreview()"
            >{{ t('settings.prompts.modePlan') }}</button>
          </div>
        </div>
        <pre class="preview-body">{{ previewLoading ? t('settings.prompts.loading') : previewContent }}</pre>
        <div class="preview-footer">{{ t('settings.prompts.previewFooter') }}</div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.prompts-tab {
  display: grid;
  grid-template-columns: 256px 1fr;
  gap: 16px;
  height: 100%;
  min-height: 0;
}

.prompts-sidebar {
  display: flex;
  flex-direction: column;
  min-height: 0;
  overflow: hidden;
  border-right: 1px solid var(--glass-border-subtle);
  padding-right: 12px;
}

/* 顶部固定控制头：提示词语言三段切换 + 右侧紧凑预览按钮 */
.prompts-sidebar-header {
  flex-shrink: 0;
  display: flex;
  flex-direction: column;
  gap: 7px;
  padding-bottom: 11px;
  margin-bottom: 10px;
  border-bottom: 1px solid var(--glass-border-subtle);
}

.prompt-lang-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}

.prompt-lang-label {
  font-size: 0.7333rem;
  font-weight: 600;
  color: var(--text-soft);
  letter-spacing: 0.02em;
}

.preview-entry-btn {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  padding: 3px 8px;
  font-size: 0.7333rem;
  font-weight: 500;
  border: 1px solid transparent;
  border-radius: 6px;
  background: transparent;
  color: var(--text-soft);
  cursor: pointer;
  transition: background var(--transition-fast), border-color var(--transition-fast), color var(--transition-fast);
}

.preview-entry-btn:hover {
  background: var(--surface-1);
  border-color: var(--glass-border-subtle);
  color: var(--text-main);
}

.prompt-lang-switch {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: 2px;
  padding: 2px;
  border-radius: 8px;
  background: var(--surface-1);
  border: 1px solid var(--glass-border-subtle);
}

.prompt-lang-btn {
  border: 1px solid transparent;
  border-radius: 6px;
  padding: 4px 4px;
  font-size: 0.7333rem;
  font-weight: 500;
  background: transparent;
  color: var(--text-muted);
  cursor: pointer;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  transition: background var(--transition-fast), color var(--transition-fast), border-color var(--transition-fast), box-shadow var(--transition-fast);
}

.prompt-lang-btn:hover:not(.active) {
  color: var(--text-main);
}

.prompt-lang-btn.active {
  background: var(--bg-panel);
  border-color: var(--glass-border-subtle);
  color: var(--text-main);
  font-weight: 600;
  box-shadow: 0 1px 2px rgba(0, 0, 0, 0.08);
}

.prompt-lang-hint {
  font-size: 0.7rem;
  line-height: 1.35;
  color: var(--text-muted);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

/* 左侧独立滚动目录区 */
.prompts-nav-scroll {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  padding-right: 2px;
}

/* 一级主入口：个人开发规范独立卡片 */
.personal-prompt-card {
  padding: 8px 10px 8px 11px;
  background: color-mix(in srgb, var(--surface-1) 55%, transparent);
  border-color: var(--glass-border-subtle);
  color: var(--text-main);
  font-weight: 500;
}

.prompt-item-lead {
  display: flex;
  align-items: center;
  gap: 7px;
  min-width: 0;
}

.personal-icon {
  flex-shrink: 0;
  color: var(--text-muted);
  transition: color var(--transition-fast);
}

.personal-prompt-card.active .personal-icon {
  color: var(--accent-blue);
}

.prompts-section-divider {
  height: 1px;
  background: var(--glass-border-subtle);
  margin: 10px 2px 12px;
}

/* 次级内置规则分组 */
.prompts-group + .prompts-group {
  margin-top: 14px;
}

.group-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 0 8px 5px;
}

.group-title {
  font-size: 0.71rem;
  font-weight: 600;
  letter-spacing: 0.03em;
  color: var(--text-muted);
  white-space: nowrap;
}

.group-scope {
  font-family: var(--font-mono);
  font-size: 0.65rem;
  color: var(--text-muted);
  opacity: 0.72;
  white-space: nowrap;
}

.group-scope.dynamic {
  color: var(--accent-blue);
  opacity: 0.85;
}

.group-items {
  display: flex;
  flex-direction: column;
  gap: 2px;
}

.prompt-item {
  position: relative;
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 8px;
  padding: 6px 9px 6px 11px;
  border: 1px solid transparent;
  border-radius: 7px;
  cursor: pointer;
  transition: background var(--transition-fast), border-color var(--transition-fast), color var(--transition-fast), box-shadow var(--transition-fast);
  font-size: 0.82rem;
  color: var(--text-soft);
}

.prompt-item:hover {
  background: var(--surface-1);
  color: var(--text-main);
}

.prompt-item.active {
  background: var(--bg-panel);
  border-color: var(--glass-border-subtle);
  color: var(--text-main);
  font-weight: 600;
  box-shadow: 0 1px 2px rgba(0, 0, 0, 0.05);
}

.prompt-item.active::before {
  content: '';
  position: absolute;
  left: 3px;
  top: 50%;
  transform: translateY(-50%);
  width: 2.5px;
  height: 14px;
  border-radius: 2px;
  background: var(--accent-blue);
}

.prompt-name {
  min-width: 0;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.prompt-item-badges {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  flex-shrink: 0;
}

.editor-title-row {
  display: flex;
  align-items: center;
  gap: 8px;
}

.editor-desc {
  margin-top: 2px;
  font-size: 0.7667rem;
  color: var(--text-muted);
  line-height: 1.4;
}

.badge.lang-pill {
  background: color-mix(in srgb, var(--text-main) 8%, transparent);
  color: var(--text-soft);
  font-weight: 600;
}

.preview-title-wrap {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}

.badge {
  font-size: 0.65rem;
  line-height: 1.3;
  padding: 1px 6px;
  border-radius: 999px;
  white-space: nowrap;
  font-weight: 500;
}

.badge.muted {
  background: transparent;
  color: var(--text-muted);
  opacity: 0.72;
  padding: 0 2px;
}

.badge.customized {
  background: var(--surface-warning);
  color: var(--accent-amber, #c98119);
}

.badge.platform {
  background: rgba(59, 130, 246, 0.12);
  color: var(--accent-blue);
}

/* 内置已更新：橙色系描边徽标，与「已自定义」的琥珀实底、「本机」的蓝色填充区分开 */
.badge.builtin-outdated {
  background: color-mix(in srgb, var(--text-warning) 12%, transparent);
  border: 1px solid var(--border-warning);
  color: var(--text-warning);
  font-weight: 500;
}

/* 内置版变更提示条：公共骨架，语义色由 tone-* 决定（outdated=橙，unknownBase=中性） */
.builtin-notice {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 7px 12px;
  border-radius: var(--radius-md);
  font-size: 0.8rem;
  line-height: 1.5;
}

/* 内置版在用户保存之后被改过：橙色警示，比 danger 低一档饱和度 */
.builtin-notice.tone-outdated {
  border: 1px solid var(--border-warning);
  background: color-mix(in srgb, var(--text-warning) 9%, transparent);
  color: var(--text-warning);
}

/* 基线来源未知：不是确定性问题，用中性色，避免与真正的「落后」混淆 */
.builtin-notice.tone-unknown {
  border: 1px solid var(--glass-border);
  background: var(--glass-bg-light);
  color: var(--text-muted);
}

.notice-text {
  flex: 1;
  min-width: 0;
}

.notice-toggle {
  flex-shrink: 0;
  font-size: 0.8rem;
  padding: 3px 10px;
  border-radius: var(--radius-md);
  /* 继承提示条语义色，橙/中性两套不用各写一份 */
  border: 1px solid currentColor;
  background: transparent;
  color: inherit;
  cursor: pointer;
  transition: background var(--transition-fast);
}

.notice-toggle:hover,
.notice-toggle.active {
  background: color-mix(in srgb, currentColor 14%, transparent);
}

/* 并排对照区：两栏等宽，各自独立滚动，与编辑器分享剩余高度 */
.compare-panel {
  display: grid;
  grid-template-columns: 1fr 1fr;
  gap: 10px;
  flex: 1;
  min-height: 0;
}

.compare-col {
  display: flex;
  flex-direction: column;
  min-width: 0;
  min-height: 0;
  border: 1px solid var(--glass-border);
  border-radius: var(--radius-md);
  background: var(--glass-bg-light);
  overflow: hidden;
}

.compare-col-title {
  padding: 6px 10px;
  font-size: 0.7333rem;
  color: var(--text-muted);
  border-bottom: 1px solid var(--glass-border);
  white-space: nowrap;
}

.compare-body {
  flex: 1;
  min-height: 0;
  margin: 0;
  padding: 10px 12px;
  overflow: auto;
  font-family: var(--font-mono);
  font-size: var(--code-font-size);
  line-height: 1.7;
  white-space: pre-wrap;
  word-break: break-word;
  color: var(--text-main);
}

.prompts-editor {
  display: flex;
  flex-direction: column;
  gap: 10px;
  min-height: 0;
}

.editor-header {
  display: flex;
  justify-content: space-between;
  align-items: flex-start;
  gap: 12px;
}

.editor-title h4 {
  margin: 0;
  font-size: 0.9333rem;
  font-weight: 500;
  color: var(--text-main);
}

.editor-sub {
  display: flex;
  gap: 6px;
  align-items: center;
  font-size: 0.8rem;
  color: var(--text-muted);
  margin-top: 3px;
}

.mono {
  font-family: var(--font-mono);
}

.sep {
  opacity: 0.85;
}

.editor-actions {
  display: flex;
  gap: 8px;
  flex-shrink: 0;
}

.btn {
  font-size: 0.8rem;
  padding: 6px 14px;
  border-radius: var(--radius-md);
  border: 1px solid var(--glass-border);
  background: transparent;
  color: var(--text-main);
  cursor: pointer;
  transition: all var(--transition-fast);
}

.btn:hover:not(:disabled) {
  border-color: var(--accent-blue);
}

.btn:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}

.btn.primary {
  background: var(--btn-primary-bg);
  border-color: var(--btn-primary-bg);
  color: var(--btn-primary-fg);
}

.btn.ghost.danger:hover {
  border-color: #e5484d;
  color: #e5484d;
}

.editor-textarea {
  flex: 1;
  min-height: 0;
  resize: none;
  border: 1px solid var(--glass-border);
  border-radius: var(--radius-lg);
  background: var(--bg-panel);
  color: var(--text-main);
  font-family: var(--font-mono);
  /* prompt 正文（含 {{变量}} 占位符）按代码口径排版 */
  font-size: var(--code-font-size);
  line-height: 1.7;
  padding: 14px 16px;
  box-shadow: 0 1px 2px rgba(0, 0, 0, 0.02);
  outline: none;
  transition: border-color var(--transition-fast), box-shadow var(--transition-fast);
}

.editor-textarea:focus {
  border-color: var(--text-main);
  box-shadow: 0 0 0 3px color-mix(in srgb, var(--text-main) 8%, transparent);
}

.editor-footer {
  display: flex;
  justify-content: space-between;
  font-size: 0.8rem;
  color: var(--text-muted);
}

.eff-hint {
  color: var(--accent-blue);
}

.prompts-loading {
  display: flex;
  align-items: center;
  justify-content: center;
  height: 200px;
  color: var(--text-muted);
  font-size: 0.8667rem;
}

.prompts-error {
  padding: 20px;
  color: #e5484d;
  font-size: 0.8rem;
  word-break: break-all;
}

/* 预览弹层 */
.preview-overlay {
  position: absolute;
  inset: 0;
  background: rgba(0, 0, 0, 0.5);
  display: flex;
  align-items: center;
  justify-content: center;
  z-index: 50;
  border-radius: inherit;
}

.preview-modal {
  width: min(880px, 94%);
  height: 86%;
  background: var(--glass-bg-heavy);
  border: 1px solid var(--glass-border);
  border-radius: var(--radius-lg);
  box-shadow: 0 18px 48px rgba(0, 0, 0, 0.18);
  display: flex;
  flex-direction: column;
  padding: 16px 18px;
  gap: 10px;
}

.preview-header {
  display: flex;
  justify-content: space-between;
  align-items: center;
  gap: 12px;
}

.preview-header h4 {
  margin: 0;
  font-size: 0.96rem;
  font-weight: 600;
  color: var(--text-main);
  white-space: nowrap;
}

/* 第二行独立分段工具栏：左为主通道三段，右为动态上下文专用模式二段，按钮单行不折字 */
.preview-toolbar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 8px;
}

.preview-segment {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  padding: 2px;
  border-radius: 8px;
  background: var(--surface-1);
  border: 1px solid var(--glass-border-subtle);
}

.display-btn {
  font-size: 0.78rem;
  font-weight: 500;
  padding: 4px 11px;
  border-radius: 6px;
  border: 1px solid transparent;
  background: transparent;
  color: var(--text-muted);
  cursor: pointer;
  white-space: nowrap;
  transition: background var(--transition-fast), color var(--transition-fast), border-color var(--transition-fast), box-shadow var(--transition-fast);
}

.display-btn:hover:not(.active) {
  color: var(--text-main);
}

.display-btn.active {
  color: var(--text-main);
  background: var(--bg-panel);
  border-color: var(--glass-border-subtle);
  font-weight: 600;
  box-shadow: 0 1px 2px rgba(0, 0, 0, 0.08);
}

.icon-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 28px;
  height: 28px;
  border: 1px solid transparent;
  border-radius: 7px;
  background: transparent;
  color: var(--text-muted);
  cursor: pointer;
  flex-shrink: 0;
  transition: background var(--transition-fast), color var(--transition-fast), border-color var(--transition-fast);
}

.icon-btn:hover {
  background: var(--surface-1);
  border-color: var(--glass-border-subtle);
  color: var(--text-main);
}

.preview-body {
  flex: 1;
  overflow: auto;
  margin: 0;
  padding: 14px;
  background: var(--glass-bg-light);
  border: 1px solid var(--glass-border);
  border-radius: var(--radius-md);
  font-family: var(--font-mono);
  font-size: 0.8rem;
  line-height: 1.7;
  white-space: pre-wrap;
  word-break: break-word;
  color: var(--text-main);
}

.preview-footer {
  font-size: 0.8rem;
  color: var(--text-muted);
}
</style>
