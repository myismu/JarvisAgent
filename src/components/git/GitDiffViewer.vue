<!--
# GitDiffViewer.vue — Git Unified Diff 行号与红绿对比渲染器

将后端返回的 unified diff 文本解析为带旧/新双行号、Hunk 折叠分隔头及红删绿增高亮的视图，
遇到图片文件时自动交由 `GitImageDiffView` 渲染新旧对比预览（SVG 矢量图支持在「代码 / 预览」间一键切换），
供变更页、历史提交页、储藏预览与 PR 审查页共同复用。

## Key Exports
- `GitDiffViewer`: 通用 Diff 预览组件

## Dependencies
- Internal: `./GitImageDiffView.vue`, `@/types`
-->
<script setup lang="ts">
import { computed, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import type { GitDiffResponse } from '../../types';
import GitImageDiffView from './GitImageDiffView.vue';

interface ParsedDiffLine {
  kind: 'meta' | 'hunk' | 'add' | 'del' | 'ctx';
  oldLine: number | null;
  newLine: number | null;
  prefix: string;
  content: string;
}

const props = defineProps<{
  diff: GitDiffResponse | null;
  loading: boolean;
  emptyHint?: string;
}>();

const { t } = useI18n();

/** SVG 双视图切换状态：默认展示代码 Diff，可随时切至可视化图片对比 */
const svgViewMode = ref<'code' | 'preview'>('code');

watch(
  () => props.diff?.path,
  () => {
    svgViewMode.value = 'code';
  },
);

const imageDiff = computed(() => {
  const img = props.diff?.imageDiff;
  if (!img || (!img.oldImage && !img.newImage)) return null;
  return img;
});

/** 是否为同时具备文本 Diff 与图像预览能力的 SVG 文件 */
const isSvgDualMode = computed(() => Boolean(imageDiff.value?.isSvg && !props.diff?.isBinary));

/** 当前主体是否应渲染图片可视化对比组件 */
const showImagePreview = computed(
  () => Boolean(imageDiff.value) && (!isSvgDualMode.value || svgViewMode.value === 'preview'),
);

/** 解析 unified diff 文本，为每一行计算精确的旧/新行号 */
const parsedLines = computed<ParsedDiffLine[]>(() => {
  const raw = props.diff?.diff;
  if (!raw) return [];

  const result: ParsedDiffLine[] = [];
  let oldNum = 0;
  let newNum = 0;
  const hunkRegex = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/;

  for (const line of raw.split('\n')) {
    if (
      line.startsWith('diff --git ') ||
      line.startsWith('index ') ||
      line.startsWith('--- ') ||
      line.startsWith('+++ ') ||
      line.startsWith('new file mode ') ||
      line.startsWith('deleted file mode ') ||
      line.startsWith('rename from ') ||
      line.startsWith('rename to ') ||
      line.startsWith('similarity index ')
    ) {
      continue;
    }

    const hunkMatch = hunkRegex.exec(line);
    if (hunkMatch) {
      oldNum = Number(hunkMatch[1]);
      newNum = Number(hunkMatch[2]);
      result.push({
        kind: 'hunk',
        oldLine: null,
        newLine: null,
        prefix: '',
        content: line,
      });
      continue;
    }

    if (line.startsWith('+')) {
      result.push({
        kind: 'add',
        oldLine: null,
        newLine: newNum++,
        prefix: '+',
        content: line.slice(1),
      });
    } else if (line.startsWith('-')) {
      result.push({
        kind: 'del',
        oldLine: oldNum++,
        newLine: null,
        prefix: '-',
        content: line.slice(1),
      });
    } else if (line.startsWith('\\')) {
      result.push({
        kind: 'meta',
        oldLine: null,
        newLine: null,
        prefix: '',
        content: line,
      });
    } else if (line.length > 0 || result.length > 0) {
      const content = line.startsWith(' ') ? line.slice(1) : line;
      result.push({
        kind: 'ctx',
        oldLine: oldNum > 0 ? oldNum++ : null,
        newLine: newNum > 0 ? newNum++ : null,
        prefix: ' ',
        content,
      });
    }
  }

  return result;
});
</script>

<template>
  <div class="git-diff-viewer">
    <div v-if="loading" class="diff-placeholder">{{ t('git.loadingDiff') }}</div>

    <div v-else-if="!diff" class="diff-placeholder">
      {{ emptyHint || t('git.selectFileToDiff') }}
    </div>

    <template v-else>
      <div class="diff-header">
        <span class="diff-path" :title="diff.path">{{ diff.path }}</span>
        <div class="diff-header-right">
          <div v-if="isSvgDualMode" class="svg-mode-toggle" role="tablist">
            <button
              type="button"
              class="svg-mode-btn"
              :class="{ active: svgViewMode === 'code' }"
              role="tab"
              :aria-selected="svgViewMode === 'code'"
              @click="svgViewMode = 'code'"
            >{{ t('git.svgModeCode') }}</button>
            <button
              type="button"
              class="svg-mode-btn"
              :class="{ active: svgViewMode === 'preview' }"
              role="tab"
              :aria-selected="svgViewMode === 'preview'"
              @click="svgViewMode = 'preview'"
            >{{ t('git.svgModePreview') }}</button>
          </div>
          <div class="diff-stats">
            <span v-if="diff.additions > 0" class="stat-add">+{{ diff.additions }}</span>
            <span v-if="diff.deletions > 0" class="stat-del">-{{ diff.deletions }}</span>
            <span v-if="diff.truncated" class="stat-truncated">{{ t('git.diffTruncated') }}</span>
          </div>
        </div>
      </div>

      <GitImageDiffView
        v-if="showImagePreview && imageDiff"
        :image-diff="imageDiff"
        :path="diff.path"
      />

      <div v-else-if="diff.isBinary" class="diff-placeholder">
        {{ t('git.binaryFileHint') }}
      </div>

      <div v-else-if="parsedLines.length === 0" class="diff-placeholder">
        {{ t('git.emptyDiffHint') }}
      </div>

      <div v-else class="diff-body">
        <div
          v-for="(line, idx) in parsedLines"
          :key="idx"
          class="diff-row"
          :class="`kind-${line.kind}`"
        >
          <template v-if="line.kind === 'hunk'">
            <span class="diff-hunk-text">{{ line.content }}</span>
          </template>
          <template v-else>
            <span class="diff-ln">{{ line.oldLine ?? '' }}</span>
            <span class="diff-ln">{{ line.newLine ?? '' }}</span>
            <span class="diff-sign">{{ line.prefix }}</span>
            <span class="diff-code">{{ line.content }}</span>
          </template>
        </div>
      </div>
    </template>
  </div>
</template>

<style scoped>
.git-diff-viewer {
  display: flex;
  flex-direction: column;
  height: 100%;
  min-height: 0;
  background: var(--bg-panel);
  border-radius: var(--radius-md);
  border: 1px solid var(--glass-border-subtle);
  overflow: hidden;
}

.diff-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 8px 12px;
  border-bottom: 1px solid var(--glass-border-subtle);
  background: var(--surface-1);
  flex-shrink: 0;
}

.diff-path {
  font-family: var(--font-mono);
  font-size: 0.78rem;
  font-weight: 600;
  color: var(--text-main);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.diff-header-right {
  display: inline-flex;
  align-items: center;
  gap: 10px;
  flex-shrink: 0;
}

.svg-mode-toggle {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  padding: 2px;
  border-radius: var(--radius-sm, 6px);
  background: var(--bg-panel);
  border: 1px solid var(--glass-border-subtle);
}

.svg-mode-btn {
  border: 0;
  background: transparent;
  color: var(--text-muted);
  font: inherit;
  font-size: 0.7rem;
  font-weight: 500;
  padding: 2px 8px;
  border-radius: 4px;
  cursor: pointer;
  transition: background-color var(--transition-fast), color var(--transition-fast);
}

.svg-mode-btn:hover {
  color: var(--text-main);
}

.svg-mode-btn.active {
  background: var(--surface-1);
  color: var(--text-main);
  font-weight: 600;
}

.diff-stats {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  font-family: var(--font-mono);
  font-size: 0.74rem;
  font-weight: 600;
  flex-shrink: 0;
}

.stat-add {
  color: #16a34a;
}

.stat-del {
  color: #dc2626;
}

.stat-truncated {
  font-family: inherit;
  font-weight: 500;
  color: var(--text-muted);
  background: var(--bg-hover);
  padding: 1px 6px;
  border-radius: 999px;
}

.diff-placeholder {
  flex: 1;
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 24px;
  color: var(--text-muted);
  font-size: 0.84rem;
  text-align: center;
}

.diff-body {
  flex: 1;
  overflow: auto;
  font-family: var(--font-mono);
  font-size: 0.77rem;
  line-height: 1.55;
}

.diff-row {
  display: flex;
  min-width: max-content;
  padding-right: 12px;
}

.diff-row.kind-hunk {
  background: color-mix(in srgb, var(--accent-blue) 8%, transparent);
  color: var(--accent-blue);
  padding: 3px 12px;
  font-size: 0.74rem;
  border-top: 1px solid var(--glass-border-subtle);
  border-bottom: 1px solid var(--glass-border-subtle);
}

.diff-row.kind-add {
  background: rgba(22, 163, 74, 0.11);
}

.diff-row.kind-del {
  background: rgba(220, 38, 38, 0.11);
}

.diff-row.kind-meta {
  color: var(--text-muted);
  font-style: italic;
}

.diff-ln {
  width: 44px;
  padding: 0 6px;
  text-align: right;
  color: var(--text-muted);
  opacity: 0.65;
  user-select: none;
  flex-shrink: 0;
  border-right: 1px solid var(--glass-border-subtle);
}

.diff-sign {
  width: 18px;
  text-align: center;
  user-select: none;
  flex-shrink: 0;
  font-weight: 600;
}

.diff-row.kind-add .diff-sign {
  color: #16a34a;
}

.diff-row.kind-del .diff-sign {
  color: #dc2626;
}

.diff-code {
  white-space: pre;
  color: var(--text-main);
}
</style>
