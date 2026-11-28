<script setup lang="ts">
import { computed } from "vue";
import type { Patch } from "../../types";
import { highlightCodeToHtml } from "../../utils/codeHighlight";
import { inferLangFromPath } from "../../utils/diffFallback";
import { getFileOpPaths } from "../../utils/timeline";

const props = defineProps<{
  patch: Patch;
}>();

interface DiffLineRow {
  type: "context" | "added" | "removed" | "separator" | "empty";
  content: string;
  html?: string;
  oldLineNum?: number;
  newLineNum?: number;
}

const patchLang = computed(() => {
  if (props.patch.type === "rename_file") {
    return inferLangFromPath(props.patch.new_path);
  }
  return inferLangFromPath(props.patch.path);
});

const diffLines = computed<DiffLineRow[]>(() => {
  const patch = props.patch;
  const lang = patchLang.value;

  if (patch.type === "create_file") {
    const lines = (patch.content || "").split("\n");
    return lines.map((line, i) => ({
      type: "added" as const,
      content: line,
      html: highlightCodeToHtml(line, lang),
      newLineNum: i + 1,
    }));
  }

  if (patch.type === "delete_file") {
    return [
      { type: "removed" as const, content: "(文件已删除)", oldLineNum: 1 },
    ];
  }

  if (patch.type === "update_file") {
    // 优先消费后端由 similar 算法计算出的真实 hunks（避免逐行下标比对导致顶部插入 1 行后整文件错位）
    if (patch.diff && patch.diff.hunks && patch.diff.hunks.length > 0) {
      const result: DiffLineRow[] = [];
      patch.diff.hunks.forEach((hunk, hunkIdx) => {
        if (hunkIdx > 0) {
          result.push({
            type: "separator",
            content: `@@ -${hunk.old_start + 1},${hunk.old_lines} +${hunk.new_start + 1},${hunk.new_lines} @@`,
          });
        }
        let oldNum = hunk.old_start + 1;
        let newNum = hunk.new_start + 1;
        for (const line of hunk.lines) {
          const html = highlightCodeToHtml(line.content, lang);
          if (line.type === "Context") {
            result.push({
              type: "context",
              content: line.content,
              html,
              oldLineNum: oldNum++,
              newLineNum: newNum++,
            });
          } else if (line.type === "Addition") {
            result.push({
              type: "added",
              content: line.content,
              html,
              newLineNum: newNum++,
            });
          } else if (line.type === "Deletion") {
            result.push({
              type: "removed",
              content: line.content,
              html,
              oldLineNum: oldNum++,
            });
          }
        }
      });
      return result;
    }

    // 兜底：若极早期快照未落盘 diff.hunks，保留原逐行比对逻辑
    const oldLines = (patch.old_content || "").split("\n");
    const newLines = (patch.new_content || "").split("\n");
    const result: DiffLineRow[] = [];

    const maxLen = Math.max(oldLines.length, newLines.length);
    let oldIdx = 0;
    let newIdx = 0;

    for (let i = 0; i < maxLen; i++) {
      const oldLine = oldIdx < oldLines.length ? oldLines[oldIdx] : undefined;
      const newLine = newIdx < newLines.length ? newLines[newIdx] : undefined;

      if (oldLine !== undefined && newLine !== undefined && oldLine === newLine) {
        result.push({
          type: "context",
          content: oldLine,
          html: highlightCodeToHtml(oldLine, lang),
          oldLineNum: oldIdx + 1,
          newLineNum: newIdx + 1,
        });
        oldIdx++;
        newIdx++;
      } else {
        if (oldLine !== undefined) {
          result.push({
            type: "removed",
            content: oldLine,
            html: highlightCodeToHtml(oldLine, lang),
            oldLineNum: oldIdx + 1,
          });
          oldIdx++;
        }
        if (newLine !== undefined) {
          result.push({
            type: "added",
            content: newLine,
            html: highlightCodeToHtml(newLine, lang),
            newLineNum: newIdx + 1,
          });
          newIdx++;
        }
      }
    }

    return result;
  }

  if (patch.type === "rename_file") {
    return [
      {
        type: "context" as const,
        content: `${patch.old_path} → ${patch.new_path}`,
      },
    ];
  }

  return [];
});

const stats = computed(() => {
  const added = diffLines.value.filter((l) => l.type === "added").length;
  const removed = diffLines.value.filter((l) => l.type === "removed").length;
  return { added, removed };
});

const patchTitle = computed(() => {
  switch (props.patch.type) {
    case "create_file":
      return `创建: ${props.patch.path}`;
    case "delete_file":
      return `删除: ${props.patch.path}`;
    case "update_file":
      return `修改: ${props.patch.path}`;
    case "rename_file":
      return `重命名: ${props.patch.old_path} → ${props.patch.new_path}`;
    default:
      return "";
  }
});

/** Diff 标题前的操作图标；路径与 FileOpIcon 共用 utils/timeline 的同一份数据 */
const patchIconPaths = computed(() => getFileOpPaths(props.patch.type));
</script>

<template>
  <div class="diff-viewer">
    <div class="diff-header">
      <span class="diff-heading">
        <svg
          v-if="patchIconPaths.length"
          class="diff-title-icon"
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
          <path v-for="d in patchIconPaths" :key="d" :d="d" />
        </svg>
        <span class="diff-title">{{ patchTitle }}</span>
      </span>
      <span class="diff-stats">
        <span v-if="stats.added" class="stat-added">+{{ stats.added }}</span>
        <span v-if="stats.removed" class="stat-removed">-{{ stats.removed }}</span>
      </span>
    </div>
    <div class="diff-body">
      <table class="diff-table">
        <tbody>
          <template v-for="(line, idx) in diffLines" :key="idx">
            <tr v-if="line.type === 'separator'" class="diff-line separator">
              <td colspan="4" class="diff-separator-cell">{{ line.content }}</td>
            </tr>
            <tr v-else :class="['diff-line', line.type]">
              <td class="line-num old-num">
                {{ line.type !== "added" ? line.oldLineNum ?? "" : "" }}
              </td>
              <td class="line-num new-num">
                {{ line.type !== "removed" ? line.newLineNum ?? "" : "" }}
              </td>
              <td class="line-prefix">
                {{ line.type === "added" ? "+" : line.type === "removed" ? "-" : " " }}
              </td>
              <td class="line-content">
                <code v-if="line.html !== undefined" class="hljs" v-html="line.html || ' '" />
                <template v-else>{{ line.content }}</template>
              </td>
            </tr>
          </template>
        </tbody>
      </table>
    </div>
  </div>
</template>

<style scoped>
.diff-viewer {
  border: 1px solid var(--glass-border);
  border-radius: var(--radius-md);
  overflow: hidden;
  margin-bottom: 8px;
}

.diff-header {
  display: flex;
  justify-content: space-between;
  align-items: center;
  padding: 6px 12px;
  background: var(--glass-bg);
  border-bottom: 1px solid var(--glass-border-subtle);
}

.diff-heading {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
}

.diff-title-icon {
  flex: 0 0 auto;
  color: var(--text-soft);
}

.diff-title {
  font-size: 0.8rem;
  color: var(--text-main);
  font-weight: 500;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.diff-stats {
  display: flex;
  gap: 8px;
  font-size: 0.75rem;
  font-weight: 600;
}

.stat-added {
  color: var(--accent-green);
}

.stat-removed {
  color: var(--accent-red);
}

.diff-body {
  max-height: 300px;
  overflow-y: auto;
  font-family: var(--font-mono, "Consolas", "Monaco", monospace);
  /* diff 正文是代码内容，跟代码口径 */
  font-size: var(--code-font-size);
  line-height: 1.5;
}

.diff-table {
  width: 100%;
  border-collapse: collapse;
}

.diff-line td {
  padding: 0 8px;
  white-space: pre;
  vertical-align: top;
}

.line-num {
  width: 40px;
  min-width: 40px;
  text-align: right;
  color: var(--text-muted);
  opacity: 0.85;
  user-select: none;
  padding: 0 4px;
  font-size: 0.7rem;
}

.line-prefix {
  width: 16px;
  min-width: 16px;
  text-align: center;
  user-select: none;
  font-weight: 600;
}

.line-content {
  color: var(--text-main);
}

.line-content code.hljs {
  background: transparent;
  padding: 0;
  font-family: inherit;
  font-size: inherit;
  color: inherit;
  white-space: pre;
}

.diff-line.context {
  background: transparent;
}

.diff-line.context .line-prefix {
  color: var(--text-muted);
  opacity: 0.3;
}

.diff-line.added {
  background: color-mix(in srgb, var(--accent-green) 10%, transparent);
}

.diff-line.added .line-prefix,
.diff-line.added .line-num {
  color: var(--accent-green);
}

.diff-line.removed {
  background: color-mix(in srgb, var(--accent-red) 10%, transparent);
}

.diff-line.removed .line-prefix,
.diff-line.removed .line-num {
  color: var(--accent-red);
}

.diff-line.separator .diff-separator-cell {
  padding: 2px 10px;
  font-size: 0.7rem;
  color: var(--text-muted);
  background: color-mix(in srgb, var(--text-muted) 8%, transparent);
  border-top: 1px solid color-mix(in srgb, var(--text-muted) 12%, transparent);
  border-bottom: 1px solid color-mix(in srgb, var(--text-muted) 12%, transparent);
  user-select: none;
}

.diff-line.empty td {
  background: var(--glass-bg);
  height: 20px;
}
</style>
