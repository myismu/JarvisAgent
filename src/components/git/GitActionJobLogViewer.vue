<!--
# GitActionJobLogViewer.vue — GitHub Actions 作业/步骤原位终端日志查看器

支持两种嵌入模式：
1. 步骤就地展开模式（传入 `step` 与 `allSteps`）：紧贴在被点击步骤正下方展开，仅渲染归属该步骤的日志片段；
   若该步骤（如 0s 后置清理步骤）无独立输出，如实展示空态并提供「查看完整作业日志」跳转；
2. 完整作业模式（不传 `step`）：在作业头部「完整日志」开启时渲染整份作业日志，便于跨步骤全局搜索。

## Key Exports
- `GitActionJobLogViewer`: CI 作业/步骤暗色终端日志查看组件
-->
<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import { parseAnsiSegments, type AnsiSegment } from '../../utils/ansi';
import {
  findFirstErrorLogLineIndex,
  formatByteSizeCompact,
  parseWorkflowJobLogLines,
  sliceLogLinesForStep,
  type WorkflowJobLogLine,
} from '../../utils/githubActions';
import type { GitHubJobLog, GitHubWorkflowJobStep } from '../../types';

const props = defineProps<{
  jobId: number;
  log: GitHubJobLog | null;
  loading: boolean;
  error: string;
  /** 仅在步骤正下方就地展开时传入：按整份 job.steps 顺序切分出仅属该步骤的日志 */
  step?: GitHubWorkflowJobStep | null;
  /** 所属作业的全部步骤列表，用于顺序单调切分消除相邻 0s 步骤串台 */
  allSteps?: GitHubWorkflowJobStep[];
  /** 是否以紧凑嵌入式风格贴合在单条步骤下方 */
  inline?: boolean;
}>();

const emit = defineEmits<{
  (e: 'reload'): void;
  (e: 'show-full-log'): void;
}>();

const { t } = useI18n();
const searchQuery = ref('');
const copied = ref(false);
const bodyRef = ref<HTMLElement | null>(null);
const highlightedLineNumber = ref<number | null>(null);
let copyTimer: ReturnType<typeof setTimeout> | null = null;

/** 解析完整作业日志为结构化行列表 */
const allLines = computed<WorkflowJobLogLine[]>(() => {
  if (!props.log?.content) return [];
  return parseWorkflowJobLogLines(props.log.content);
});

/** 当前视图对应的日志行：步骤模式仅取该步骤独占片段，完整模式取整份作业日志 */
const scopedLines = computed<WorkflowJobLogLine[]>(() => {
  if (!props.step) {
    return allLines.value;
  }
  return sliceLogLinesForStep(allLines.value, props.step, props.allSteps);
});

/** 结合关键字搜索过滤后的最终展示行 */
const visibleLines = computed<WorkflowJobLogLine[]>(() => {
  const q = searchQuery.value.trim().toLowerCase();
  const base = scopedLines.value;
  if (!q) return base;
  return base.filter((line) => line.plainText.toLowerCase().includes(q));
});

const firstErrorLineNumber = computed<number | null>(() => {
  const idx = findFirstErrorLogLineIndex(visibleLines.value);
  return idx >= 0 ? visibleLines.value[idx].lineNumber : null;
});

const truncatedHintText = computed(() => {
  if (!props.log?.truncated || props.step) return '';
  return t('github.ciJobLogsTruncatedHint', {
    shown: formatByteSizeCompact(props.log.content.length),
    total: formatByteSizeCompact(props.log.totalBytes),
  });
});

const lineCountSummary = computed(() => {
  const total = scopedLines.value.length;
  const matched = visibleLines.value.length;
  if (searchQuery.value.trim()) {
    return t('github.ciJobLogsMatchedCount', { matched, total });
  }
  return t('github.ciJobLogsLinesCount', { count: total });
});

function ansiSegmentClasses(seg: AnsiSegment): Record<string, boolean> {
  return {
    [`ansi-${seg.color}`]: Boolean(seg.color),
    'ansi-bold': Boolean(seg.bold),
    'ansi-dim': Boolean(seg.dim),
  };
}

function scrollToLine(lineNumber: number) {
  highlightedLineNumber.value = lineNumber;
  void nextTick(() => {
    const container = bodyRef.value;
    if (!container) return;
    const row = container.querySelector<HTMLElement>(`[data-line="${lineNumber}"]`);
    if (row && typeof row.scrollIntoView === 'function') {
      row.scrollIntoView({ block: 'center', behavior: 'smooth' });
    } else if (row) {
      container.scrollTop = Math.max(0, row.offsetTop - 80);
    }
  });
}

function jumpToFirstError() {
  if (firstErrorLineNumber.value !== null) {
    scrollToLine(firstErrorLineNumber.value);
  }
}

async function copyCurrentLogs() {
  const text = visibleLines.value.map((line) => line.plainText).join('\n');
  if (!text) return;
  try {
    await navigator.clipboard.writeText(text);
    copied.value = true;
    if (copyTimer !== null) clearTimeout(copyTimer);
    copyTimer = setTimeout(() => {
      copied.value = false;
      copyTimer = null;
    }, 1500);
  } catch {
    // 剪贴板不可用时静默忽略
  }
}

// 日志加载完成或切换目标步骤后：若有报错行自动滚动定位到首个报错处
watch(
  () => [props.log?.content, props.step?.number] as const,
  () => {
    highlightedLineNumber.value = null;
    void nextTick(() => {
      if (firstErrorLineNumber.value !== null) {
        scrollToLine(firstErrorLineNumber.value);
      } else if (bodyRef.value) {
        bodyRef.value.scrollTop = 0;
      }
    });
  },
  { immediate: true },
);
</script>

<template>
  <div
    class="job-log-viewer"
    :class="{ 'is-inline': inline }"
    :data-job-id="jobId"
    :data-step-number="step?.number ?? undefined"
    @click.stop
  >
    <div v-if="scopedLines.length > 0 || !step" class="log-toolbar">
      <div class="log-search-box">
        <svg viewBox="0 0 24 24" width="12" height="12" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true">
          <circle cx="11" cy="11" r="7"></circle>
          <line x1="21" y1="21" x2="16.65" y2="16.65"></line>
        </svg>
        <input
          v-model="searchQuery"
          type="text"
          class="log-search-input"
          :placeholder="t('github.ciJobLogsSearchPlaceholder')"
        />
        <button
          v-if="searchQuery"
          type="button"
          class="log-search-clear"
          aria-label="Clear search"
          @click="searchQuery = ''"
        >
          ×
        </button>
      </div>

      <span v-if="!loading && !error && scopedLines.length > 0" class="log-count-meta">
        {{ lineCountSummary }}
      </span>

      <div class="log-toolbar-actions">
        <button
          v-if="firstErrorLineNumber !== null"
          type="button"
          class="log-tool-btn error-jump"
          @click="jumpToFirstError"
        >
          {{ t('github.ciJobLogsJumpError') }}
        </button>
        <button
          type="button"
          class="log-tool-btn"
          :disabled="visibleLines.length === 0"
          @click="copyCurrentLogs"
        >
          {{ copied ? t('github.ciJobLogsCopied') : t('github.ciJobLogsCopy') }}
        </button>
        <button
          v-if="step"
          type="button"
          class="log-tool-btn"
          @click="emit('show-full-log')"
        >
          {{ t('github.ciJobLogsShowAllSteps') }}
        </button>
        <button
          v-else
          type="button"
          class="log-tool-btn"
          :disabled="loading"
          @click="emit('reload')"
        >
          {{ t('github.ciRefreshJobLogsBtn') }}
        </button>
      </div>
    </div>

    <div v-if="truncatedHintText" class="log-truncated-banner">
      {{ truncatedHintText }}
    </div>

    <div v-if="loading && !log" class="log-state-box">
      {{ t('github.ciLoadingJobLogs') }}
    </div>

    <div v-else-if="error" class="log-state-box is-error" role="alert">
      {{ error }}
    </div>

    <div v-else-if="step && scopedLines.length === 0" class="log-state-box is-step-empty">
      <span>{{ t('github.ciStepLogsEmpty') }}</span>
      <button type="button" class="log-inline-link" @click="emit('show-full-log')">
        {{ t('github.ciJobLogsShowAllSteps') }}
      </button>
    </div>

    <div v-else-if="allLines.length === 0" class="log-state-box">
      {{ t('github.ciJobLogsEmpty') }}
    </div>

    <div v-else-if="visibleLines.length === 0" class="log-state-box">
      {{ t('github.ciJobLogsNoMatch') }}
    </div>

    <div v-else ref="bodyRef" class="log-terminal-body">
      <div
        v-for="line in visibleLines"
        :key="line.lineNumber"
        :data-line="line.lineNumber"
        class="log-line"
        :class="[
          `kind-${line.kind}`,
          { focused: highlightedLineNumber === line.lineNumber },
        ]"
      >
        <span class="log-line-num">{{ line.lineNumber }}</span>
        <span class="log-line-text">
          <span
            v-for="(seg, idx) in parseAnsiSegments(line.rawText)"
            :key="idx"
            :class="ansiSegmentClasses(seg)"
          >{{ seg.text }}</span>
        </span>
      </div>
    </div>
  </div>
</template>

<style scoped>
.job-log-viewer {
  margin: 6px 10px 10px;
  border-radius: 8px;
  overflow: hidden;
  border: 1px solid rgba(148, 163, 184, 0.22);
  background: #0f131a;
  color: #d6dde8;
  font-family: var(--font-mono);
}

/* 嵌入到单条步骤正下方时，与步骤正文对齐且更轻巧紧凑 */
.job-log-viewer.is-inline {
  margin: 4px 0 6px 20px;
  border-radius: 7px;
}

.job-log-viewer.is-inline .log-terminal-body {
  max-height: 300px;
}

.log-toolbar {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
  padding: 6px 10px;
  background: #161b24;
  border-bottom: 1px solid rgba(148, 163, 184, 0.16);
}

.log-search-box {
  flex: 1 1 180px;
  min-width: 140px;
  display: inline-flex;
  align-items: center;
  gap: 6px;
  height: 24px;
  padding: 0 8px;
  border-radius: 6px;
  background: #0b0e14;
  border: 1px solid rgba(148, 163, 184, 0.2);
  color: #8b96a8;
}

.log-search-input {
  flex: 1;
  min-width: 0;
  border: none;
  outline: none;
  background: transparent;
  color: #e2e8f0;
  font-family: var(--font-sans);
  font-size: 0.71rem;
}

.log-search-input::placeholder {
  color: #647084;
}

.log-search-clear {
  border: none;
  background: transparent;
  color: #8b96a8;
  cursor: pointer;
  padding: 0 2px;
  font-size: 0.85rem;
  line-height: 1;
}

.log-search-clear:hover {
  color: #e2e8f0;
}

.log-count-meta {
  font-size: 0.67rem;
  color: #8b96a8;
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}

.log-toolbar-actions {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  margin-left: auto;
}

.log-tool-btn {
  height: 22px;
  padding: 0 8px;
  border-radius: 5px;
  border: 1px solid rgba(148, 163, 184, 0.24);
  background: rgba(255, 255, 255, 0.04);
  color: #cbd5e1;
  font-family: var(--font-sans);
  font-size: 0.68rem;
  font-weight: 500;
  cursor: pointer;
  white-space: nowrap;
  transition: background 0.14s ease, border-color 0.14s ease;
}

.log-tool-btn:hover:not(:disabled) {
  background: rgba(255, 255, 255, 0.11);
  border-color: rgba(148, 163, 184, 0.42);
}

.log-tool-btn:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}

.log-tool-btn.error-jump {
  border-color: rgba(248, 113, 113, 0.45);
  background: rgba(239, 68, 68, 0.14);
  color: #fca5a5;
}

.log-tool-btn.error-jump:hover:not(:disabled) {
  background: rgba(239, 68, 68, 0.24);
}

.log-truncated-banner {
  padding: 4px 10px;
  background: rgba(245, 158, 11, 0.11);
  border-bottom: 1px solid rgba(245, 158, 11, 0.22);
  font-family: var(--font-sans);
  font-size: 0.68rem;
  color: #fcd34d;
}

.log-state-box {
  padding: 14px 12px;
  text-align: center;
  font-family: var(--font-sans);
  font-size: 0.74rem;
  color: #94a3b8;
}

.log-state-box.is-error {
  color: #fca5a5;
}

.log-state-box.is-step-empty {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 9px 12px;
  text-align: left;
}

.log-inline-link {
  flex-shrink: 0;
  border: none;
  background: transparent;
  color: #93c5fd;
  font-family: var(--font-sans);
  font-size: 0.71rem;
  font-weight: 500;
  cursor: pointer;
  padding: 0;
  text-decoration: underline;
}

.log-inline-link:hover {
  color: #dbeafe;
}

.log-terminal-body {
  max-height: 380px;
  overflow: auto;
  padding: 6px 0;
  font-size: 0.71rem;
  line-height: 1.5;
}

.log-line {
  display: flex;
  align-items: flex-start;
  padding: 0 10px 0 0;
  border-left: 2px solid transparent;
}

.log-line:hover {
  background: rgba(255, 255, 255, 0.04);
}

.log-line.kind-error {
  border-left-color: #f87171;
  background: rgba(239, 68, 68, 0.11);
  color: #fecaca;
}

.log-line.kind-warning {
  border-left-color: #fbbf24;
  background: rgba(245, 158, 11, 0.09);
  color: #fde68a;
}

.log-line.kind-group {
  color: #7dd3fc;
  font-weight: 600;
}

.log-line.focused {
  background: rgba(248, 113, 113, 0.24);
}

.log-line-num {
  flex-shrink: 0;
  width: 44px;
  padding-right: 10px;
  text-align: right;
  color: #526074;
  user-select: none;
  font-variant-numeric: tabular-nums;
}

.log-line-text {
  flex: 1;
  min-width: 0;
  white-space: pre;
}

/* ANSI 终端色盘（与 AgentPanel 暗色终端口径一致） */
.ansi-black { color: #6b7280; }
.ansi-red { color: #f87171; }
.ansi-green { color: #4ade80; }
.ansi-yellow { color: #facc15; }
.ansi-blue { color: #60a5fa; }
.ansi-magenta { color: #c084fc; }
.ansi-cyan { color: #22d3ee; }
.ansi-white { color: #e2e8f0; }
.ansi-gray { color: #94a3b8; }
.ansi-bright-red { color: #fca5a5; }
.ansi-bright-green { color: #86efac; }
.ansi-bright-yellow { color: #fde047; }
.ansi-bright-blue { color: #93c5fd; }
.ansi-bright-magenta { color: #d8b4fe; }
.ansi-bright-cyan { color: #67e8f9; }
.ansi-bright-white { color: #f8fafc; }
.ansi-bold { font-weight: 700; }
.ansi-dim { opacity: 0.65; }
</style>
