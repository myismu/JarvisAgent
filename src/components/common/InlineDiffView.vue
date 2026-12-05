<!--
# InlineDiffView.vue — 对话执行时间线内嵌文件变更 Diff 视图

用于展示 `WriteFile` / `EditFile` / `ApplyPatch` / `notebook_edit` 的精确行号代码差异：
- 双栏真实 1-based 行号（变更前 / 变更后）
- 绿色新增标识（`+`）与红色删除标识（`-`）
- 复用 `highlightCodeToHtml` 与全局 `code-themes.css` 实现语法高亮，自动适配深浅色与自定义代码主题
- 多 hunk 之间显示折叠分隔行，超大变更截断时给出友好提示

## Key Exports
- `InlineDiffView`: 接收 `diffs: FileDiffView[]`（以及可选 `showLineNumbers`）
-->
<script setup lang="ts">
import { computed } from "vue";
import type { DiffHunk, FileDiffView } from "../../types";
import { highlightCodeToHtml } from "../../utils/codeHighlight";
import { inferLangFromPath } from "../../utils/diffFallback";

const props = withDefaults(
  defineProps<{
    diffs: FileDiffView[];
    /** 是否展示真实行号（历史降级解析且无精确行号时可传入 false 隐藏行号列） */
    showLineNumbers?: boolean;
    /** 是否隐藏顶部文件名与增删统计栏（嵌入单文件展开行时开启，避免标题重复） */
    hideHeader?: boolean;
  }>(),
  {
    showLineNumbers: true,
    hideHeader: false,
  },
);

interface RenderDiffRow {
  kind: "context" | "addition" | "deletion" | "separator";
  oldLine?: number;
  newLine?: number;
  html?: string;
  label?: string;
}

interface RenderFileCard {
  path: string;
  fileName: string;
  dirPath: string;
  kind: string;
  kindLabel: string;
  additions: number;
  deletions: number;
  truncated: boolean;
  /** 当前文件展示行号的最大位数（最少为 2），用于通过 ch 单位动态撑开行号列 */
  lineNumDigits: number;
  rows: RenderDiffRow[];
}

function splitDisplayPath(fullPath: string): { fileName: string; dirPath: string } {
  const normalized = (fullPath || "").replace(/\\/g, "/");
  const idx = normalized.lastIndexOf("/");
  if (idx < 0) return { fileName: normalized || "(未命名文件)", dirPath: "" };
  return {
    fileName: normalized.slice(idx + 1),
    dirPath: normalized.slice(0, idx),
  };
}

function resolveKindLabel(kind: string): string {
  if (kind === "create") return "新建";
  if (kind === "delete") return "删除";
  return "修改";
}

/**
 * 将后端下发的 `DiffHunk[]` 展开为带精确 1-based 行号与高亮 HTML 的渲染行列表。
 */
function buildRowsFromHunks(hunks: DiffHunk[], lang: string): RenderDiffRow[] {
  const rows: RenderDiffRow[] = [];

  hunks.forEach((hunk, hunkIndex) => {
    // 多个差异块之间插入分隔提示行，标明下一段的起始行号
    if (hunkIndex > 0) {
      rows.push({
        kind: "separator",
        label: `@@ -${hunk.old_start + 1},${hunk.old_lines} +${hunk.new_start + 1},${hunk.new_lines} @@`,
      });
    }

    let oldNum = hunk.old_start + 1;
    let newNum = hunk.new_start + 1;

    for (const line of hunk.lines) {
      const highlighted = highlightCodeToHtml(line.content, lang);
      if (line.type === "Context") {
        rows.push({
          kind: "context",
          oldLine: oldNum++,
          newLine: newNum++,
          html: highlighted,
        });
      } else if (line.type === "Addition") {
        rows.push({
          kind: "addition",
          newLine: newNum++,
          html: highlighted,
        });
      } else if (line.type === "Deletion") {
        rows.push({
          kind: "deletion",
          oldLine: oldNum++,
          html: highlighted,
        });
      }
    }
  });

  return rows;
}

const fileCards = computed<RenderFileCard[]>(() =>
  props.diffs.map((file) => {
    const { fileName, dirPath } = splitDisplayPath(file.path);
    const lang = inferLangFromPath(file.path);
    const rows = buildRowsFromHunks(file.hunks, lang);
    // 统计本文件展示行中的最大行号位数，避免 3 位及以上行号被窄列挤折
    let maxLineNum = 0;
    for (const row of rows) {
      if (row.oldLine && row.oldLine > maxLineNum) maxLineNum = row.oldLine;
      if (row.newLine && row.newLine > maxLineNum) maxLineNum = row.newLine;
    }
    const lineNumDigits = Math.max(2, String(maxLineNum).length);
    return {
      path: file.path,
      fileName,
      dirPath,
      kind: file.kind,
      kindLabel: resolveKindLabel(file.kind),
      additions: file.additions,
      deletions: file.deletions,
      truncated: file.truncated,
      lineNumDigits,
      rows,
    };
  }),
);
</script>

<template>
  <div class="inline-diff-list" :class="{ 'is-headless': hideHeader }">
    <div
      v-for="(file, fileIdx) in fileCards"
      :key="`${file.path}-${fileIdx}`"
      class="inline-diff-card"
    >
      <div v-if="!hideHeader" class="inline-diff-header" :title="file.path">
        <span class="inline-diff-file">
          <span class="inline-diff-kind" :class="`kind-${file.kind}`">{{ file.kindLabel }}</span>
          <span class="inline-diff-name">{{ file.fileName }}</span>
          <span v-if="file.dirPath" class="inline-diff-dir">{{ file.dirPath }}</span>
        </span>
        <span class="inline-diff-stats">
          <span v-if="file.additions > 0" class="stat-pill stat-add">+{{ file.additions }}</span>
          <span v-if="file.deletions > 0" class="stat-pill stat-del">-{{ file.deletions }}</span>
        </span>
      </div>

      <div v-if="file.rows.length > 0" class="inline-diff-scroll">
        <!-- 使用 div flex 行而非 table/td，彻底隔离父级 .response-text :deep(td) 的 Markdown 表格边框与内边距 -->
        <!-- 通过 CSS 变量传入当前文件的最大行号位数，让行号列按字符数自适应宽度 -->
        <div
          class="inline-diff-lines"
          :style="{ '--diff-num-digits': file.lineNumDigits }"
        >
          <template v-for="(row, rowIdx) in file.rows" :key="rowIdx">
            <div v-if="row.kind === 'separator'" class="diff-row separator">
              <span class="diff-separator-label">{{ row.label }}</span>
            </div>
            <div v-else class="diff-row" :class="row.kind">
              <span v-if="showLineNumbers" class="diff-num old-num">{{ row.oldLine ?? "" }}</span>
              <span v-if="showLineNumbers" class="diff-num new-num">{{ row.newLine ?? "" }}</span>
              <span class="diff-sign">{{ row.kind === "addition" ? "+" : row.kind === "deletion" ? "-" : " " }}</span>
              <!-- 使用 span 而非 code，避免命中父级行内代码样式；highlightCodeToHtml 已对源码做 HTML 转义 -->
              <span class="diff-code hljs" v-html="row.html || ' '" />
            </div>
          </template>
        </div>
      </div>

      <div v-if="file.truncated" class="inline-diff-truncated">
        内容较长，此处仅展示部分变更行（完整变更已写入文件）。
      </div>
    </div>
  </div>
</template>

<style scoped>
.inline-diff-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.inline-diff-list.is-headless {
  gap: 4px;
}

.inline-diff-list.is-headless .inline-diff-card {
  border: 0;
  border-radius: 0;
  background: transparent;
}

.inline-diff-list.is-headless .inline-diff-card + .inline-diff-card {
  border-top: 1px dashed color-mix(in srgb, var(--text-muted) 16%, transparent);
}

.inline-diff-card {
  border: 1px solid color-mix(in srgb, var(--text-muted) 15%, transparent);
  border-radius: var(--radius-sm, 6px);
  overflow: hidden;
  background: var(--bg-panel, transparent);
}

.inline-diff-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding: 4px 10px;
  background: color-mix(in srgb, var(--text-muted) 5%, transparent);
  border-bottom: 1px solid color-mix(in srgb, var(--text-muted) 12%, transparent);
  font-size: 0.74rem;
}

.inline-diff-file {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
  overflow: hidden;
}

.inline-diff-kind {
  flex-shrink: 0;
  font-size: 0.66rem;
  font-weight: 600;
  padding: 1px 5px;
  border-radius: 4px;
  line-height: 1.4;
}

.inline-diff-kind.kind-create {
  color: var(--accent-green);
  background: color-mix(in srgb, var(--accent-green) 14%, transparent);
}

.inline-diff-kind.kind-update {
  color: var(--accent-blue);
  background: color-mix(in srgb, var(--accent-blue) 14%, transparent);
}

.inline-diff-kind.kind-delete {
  color: var(--accent-red);
  background: color-mix(in srgb, var(--accent-red) 14%, transparent);
}

.inline-diff-name {
  font-family: var(--font-mono);
  font-weight: 600;
  color: var(--text-main);
  flex-shrink: 0;
}

.inline-diff-dir {
  font-family: var(--font-mono);
  font-size: 0.7rem;
  color: var(--text-muted);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.inline-diff-stats {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  flex-shrink: 0;
  font-family: var(--font-mono);
  font-size: 0.7rem;
  font-weight: 600;
}

.stat-pill {
  padding: 0 5px;
  border-radius: 4px;
  line-height: 1.5;
}

.stat-add {
  color: var(--accent-green);
  background: color-mix(in srgb, var(--accent-green) 12%, transparent);
}

.stat-del {
  color: var(--accent-red);
  background: color-mix(in srgb, var(--accent-red) 12%, transparent);
}

.inline-diff-scroll {
  max-height: 360px;
  overflow: auto;
  padding: 4px 0;
  font-family: var(--font-mono);
  font-size: var(--code-font-size);
  /* 使用整数像素行高，避免高 DPI 缩放下相邻行因小数像素重叠出现横向缝隙线 */
  line-height: 21px;
}

.inline-diff-lines {
  display: flex;
  flex-direction: column;
  min-width: max-content;
}

.diff-row {
  display: flex;
  align-items: center;
  height: 21px;
  padding: 0 10px 0 0;
  border: 0;
}

.diff-num {
  /* 按当前文件最大行号位数（ch 为等宽字体下一个数字 0 的宽度）动态计算列宽，+14px 为左右内边距 10px 加 4px 余量 */
  flex: 0 0 calc(var(--diff-num-digits, 2) * 1ch + 14px);
  width: calc(var(--diff-num-digits, 2) * 1ch + 14px);
  text-align: right;
  font-size: 0.7rem;
  font-variant-numeric: tabular-nums;
  color: var(--text-muted);
  opacity: 0.62;
  user-select: none;
  /* 显式禁止折行并阻断父级 word-break: break-word 继承，避免行号溢出与上下行重叠 */
  white-space: nowrap;
  word-break: normal;
  padding: 0 4px 0 6px;
}

.diff-sign {
  flex: 0 0 18px;
  width: 18px;
  text-align: center;
  user-select: none;
  font-weight: 600;
}

.diff-code {
  flex: 1 1 auto;
  color: var(--text-main);
  padding: 0 6px 0 4px;
  white-space: pre;
  background: transparent;
  font-family: inherit;
  font-size: inherit;
}

.diff-row.context {
  background: transparent;
}

.diff-row.context .diff-sign {
  color: var(--text-muted);
  opacity: 0.25;
}

.diff-row.addition {
  /* 与卡片底色混合成不透明色值，避免透明叠加在缩放倍率下产生 1px 横向重影线 */
  background: color-mix(in srgb, var(--accent-green) 11%, var(--bg-panel, #ffffff));
}

.diff-row.addition .diff-num {
  color: color-mix(in srgb, var(--accent-green) 80%, var(--text-muted));
  opacity: 0.85;
}

.diff-row.addition .diff-sign {
  color: var(--accent-green);
}

.diff-row.deletion {
  background: color-mix(in srgb, var(--accent-red) 10%, var(--bg-panel, #ffffff));
}

.diff-row.deletion .diff-num {
  color: color-mix(in srgb, var(--accent-red) 80%, var(--text-muted));
  opacity: 0.85;
}

.diff-row.deletion .diff-sign {
  color: var(--accent-red);
}

.diff-row.separator {
  margin: 3px 0;
  padding: 2px 10px;
  background: color-mix(in srgb, var(--text-muted) 7%, transparent);
  user-select: none;
}

.diff-separator-label {
  font-size: 0.68rem;
  color: var(--text-muted);
}

.inline-diff-truncated {
  padding: 4px 10px;
  font-size: 0.72rem;
  color: var(--text-muted);
  background: color-mix(in srgb, var(--text-muted) 6%, transparent);
  border-top: 1px solid color-mix(in srgb, var(--text-muted) 12%, transparent);
}
</style>
