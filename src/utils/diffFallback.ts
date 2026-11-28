/**
 * # diffFallback.ts — 历史会话文件变更 Diff 降级解析与语言推断工具
 *
 * 实时会话中，后端会通过 `agent-step`（`tool_result.diffs`）推送由 Rust `similar`
 * 引擎基于文件真实内容计算出的精确行号 `FileDiffView[]`。
 * 对于早期历史会话（持久化消息里未保存 `diffs` 字段），本模块从 `tool.input`
 * （工具入参 JSON）兜底解析出可视化 Diff 结构，确保新旧会话都能展示红绿增删视图。
 *
 * ## Key Exports
 * - `inferLangFromPath`: 根据文件路径推断 highlight.js 语言标识
 * - `buildFallbackDiffsFromTool`: 当 `tool.diffs` 缺失时，从文件编辑类工具入参兜底构造 `FileDiffView[]`
 */
import type { AgentToolCallView, DiffHunk, DiffLine, FileDiffView } from "../types";
import { unwrapDeferredTool } from "./toolDisplay";

/** 单次降级展示的最大行数，避免历史大文件写入撑爆 DOM */
const FALLBACK_MAX_LINES = 120;

/**
 * 根据文件路径（扩展名或特殊文件名）推断语法高亮语言标识。
 */
export function inferLangFromPath(filePath: string): string {
  const normalized = (filePath || "").replace(/\\/g, "/");
  const base = normalized.split("/").pop()?.toLowerCase() ?? "";
  if (!base) return "";
  if (base === "dockerfile" || base.startsWith("dockerfile.")) return "dockerfile";
  if (base === "makefile") return "bash";
  const dotIdx = base.lastIndexOf(".");
  if (dotIdx <= 0 || dotIdx === base.length - 1) return "";
  return base.slice(dotIdx + 1);
}

/**
 * 轻量 LCS（最长公共子序列）行级 Diff，用于历史 `EditFile` 入参中 `old_text` 与 `new_text` 的比对。
 * 当行数过大时自动退化为先删后增，保证 O(1) 渲染不卡顿。
 */
function buildSimpleHunk(oldText: string, newText: string): {
  hunk: DiffHunk;
  additions: number;
  deletions: number;
  truncated: boolean;
} {
  const oldLines = oldText ? oldText.split(/\r?\n/) : [];
  const newLines = newText ? newText.split(/\r?\n/) : [];
  const diffLines: DiffLine[] = [];
  let additions = 0;
  let deletions = 0;

  // 控制动态规划矩阵规模，超过 120x120 时退化为整块删+增
  if (oldLines.length * newLines.length <= 14400) {
    const m = oldLines.length;
    const n = newLines.length;
    const dp: Uint16Array[] = Array.from({ length: m + 1 }, () => new Uint16Array(n + 1));
    for (let i = m - 1; i >= 0; i--) {
      for (let j = n - 1; j >= 0; j--) {
        if (oldLines[i] === newLines[j]) {
          dp[i][j] = dp[i + 1][j + 1] + 1;
        } else {
          dp[i][j] = dp[i + 1][j] >= dp[i][j + 1] ? dp[i + 1][j] : dp[i][j + 1];
        }
      }
    }
    let i = 0;
    let j = 0;
    while (i < m && j < n) {
      if (oldLines[i] === newLines[j]) {
        diffLines.push({ type: "Context", content: oldLines[i] });
        i++;
        j++;
      } else if (dp[i + 1][j] >= dp[i][j + 1]) {
        diffLines.push({ type: "Deletion", content: oldLines[i] });
        deletions++;
        i++;
      } else {
        diffLines.push({ type: "Addition", content: newLines[j] });
        additions++;
        j++;
      }
    }
    while (i < m) {
      diffLines.push({ type: "Deletion", content: oldLines[i++] });
      deletions++;
    }
    while (j < n) {
      diffLines.push({ type: "Addition", content: newLines[j++] });
      additions++;
    }
  } else {
    for (const line of oldLines) {
      diffLines.push({ type: "Deletion", content: line });
      deletions++;
    }
    for (const line of newLines) {
      diffLines.push({ type: "Addition", content: line });
      additions++;
    }
  }

  const truncated = diffLines.length > FALLBACK_MAX_LINES;
  const visibleLines = truncated ? diffLines.slice(0, FALLBACK_MAX_LINES) : diffLines;

  return {
    hunk: {
      old_start: 0,
      old_lines: oldLines.length,
      new_start: 0,
      new_lines: newLines.length,
      lines: visibleLines,
    },
    additions,
    deletions,
    truncated,
  };
}

/**
 * 解析标准 Unified Diff 文本（`ApplyPatch` 工具入参）。
 */
function parseUnifiedPatch(patchText: string): FileDiffView[] {
  const lines = patchText.split(/\r?\n/);
  const files: FileDiffView[] = [];
  let current: FileDiffView | null = null;
  let currentHunk: DiffHunk | null = null;

  const flushHunk = () => {
    if (current && currentHunk && currentHunk.lines.length > 0) {
      current.hunks.push(currentHunk);
    }
    currentHunk = null;
  };
  const flushFile = () => {
    flushHunk();
    if (current && (current.hunks.length > 0 || current.additions > 0 || current.deletions > 0)) {
      files.push(current);
    }
    current = null;
  };

  for (const rawLine of lines) {
    if (rawLine.startsWith("--- ")) {
      flushFile();
      const oldPath = rawLine.slice(4).trim().replace(/^a\//, "");
      current = {
        path: oldPath === "/dev/null" ? "" : oldPath,
        kind: oldPath === "/dev/null" ? "create" : "update",
        additions: 0,
        deletions: 0,
        truncated: false,
        hunks: [],
      };
      continue;
    }
    if (rawLine.startsWith("+++ ")) {
      const newPath = rawLine.slice(4).trim().replace(/^b\//, "");
      if (!current) {
        current = {
          path: newPath,
          kind: "update",
          additions: 0,
          deletions: 0,
          truncated: false,
          hunks: [],
        };
      } else if (newPath === "/dev/null") {
        current.kind = "delete";
      } else {
        current.path = newPath;
      }
      continue;
    }
    const hunkMatch = rawLine.match(/^@@\s+-(\d+)(?:,(\d+))?\s+\+(\d+)(?:,(\d+))?\s+@@/);
    if (hunkMatch) {
      if (!current) {
        current = {
          path: "patch",
          kind: "update",
          additions: 0,
          deletions: 0,
          truncated: false,
          hunks: [],
        };
      }
      flushHunk();
      const oldStart = Math.max(0, Number(hunkMatch[1]) - 1);
      const oldLines = hunkMatch[2] ? Number(hunkMatch[2]) : 1;
      const newStart = Math.max(0, Number(hunkMatch[3]) - 1);
      const newLines = hunkMatch[4] ? Number(hunkMatch[4]) : 1;
      currentHunk = {
        old_start: oldStart,
        old_lines: oldLines,
        new_start: newStart,
        new_lines: newLines,
        lines: [],
      };
      continue;
    }
    if (!current || !currentHunk) continue;

    if (rawLine.startsWith("+")) {
      current.additions++;
      if (currentHunk.lines.length < FALLBACK_MAX_LINES) {
        currentHunk.lines.push({ type: "Addition", content: rawLine.slice(1) });
      } else {
        current.truncated = true;
      }
    } else if (rawLine.startsWith("-")) {
      current.deletions++;
      if (currentHunk.lines.length < FALLBACK_MAX_LINES) {
        currentHunk.lines.push({ type: "Deletion", content: rawLine.slice(1) });
      } else {
        current.truncated = true;
      }
    } else if (rawLine.startsWith(" ")) {
      if (currentHunk.lines.length < FALLBACK_MAX_LINES) {
        currentHunk.lines.push({ type: "Context", content: rawLine.slice(1) });
      }
    }
  }

  flushFile();
  return files;
}

/**
 * 历史会话兜底解析：当 `tool.diffs` 不存在时，尝试从 `tool.input` 解析出 Diff 视图。
 */
export function buildFallbackDiffsFromTool(tool: AgentToolCallView): FileDiffView[] {
  if (!tool.input || tool.status === "error") return [];

  const unwrapped = unwrapDeferredTool(tool);
  const toolName = (unwrapped.innerName ?? tool.name).toLowerCase();

  let args: Record<string, unknown> | null = null;
  try {
    const parsed = JSON.parse(tool.input);
    if (parsed && typeof parsed === "object") {
      // ExecuteTool 代理调用时，真实参数在 args 字段内
      if (unwrapped.innerName && parsed.args && typeof parsed.args === "object") {
        args = parsed.args as Record<string, unknown>;
      } else {
        args = parsed as Record<string, unknown>;
      }
    }
  } catch {
    return [];
  }
  if (!args) return [];

  if (toolName === "editfile") {
    const path = String(args.path ?? "");
    if (!path) return [];
    const hunks: DiffHunk[] = [];
    let additions = 0;
    let deletions = 0;
    let truncated = false;

    if (Array.isArray(args.edits)) {
      for (const item of args.edits) {
        if (!item || typeof item !== "object") continue;
        const rec = item as Record<string, unknown>;
        const res = buildSimpleHunk(String(rec.old_text ?? ""), String(rec.new_text ?? ""));
        hunks.push(res.hunk);
        additions += res.additions;
        deletions += res.deletions;
        truncated = truncated || res.truncated;
      }
    } else if (typeof args.old_text === "string" || typeof args.new_text === "string") {
      const res = buildSimpleHunk(String(args.old_text ?? ""), String(args.new_text ?? ""));
      hunks.push(res.hunk);
      additions += res.additions;
      deletions += res.deletions;
      truncated = res.truncated;
    }

    if (hunks.length === 0) return [];
    return [{ path, kind: "update", additions, deletions, truncated, hunks }];
  }

  if (toolName === "writefile") {
    const path = String(args.path ?? "");
    const content = typeof args.content === "string" ? args.content : "";
    if (!path || !content) return [];
    const allLines = content.split(/\r?\n/);
    const truncated = allLines.length > FALLBACK_MAX_LINES;
    const visible = truncated ? allLines.slice(0, FALLBACK_MAX_LINES) : allLines;
    return [
      {
        path,
        kind: "create",
        additions: allLines.length,
        deletions: 0,
        truncated,
        hunks: [
          {
            old_start: 0,
            old_lines: 0,
            new_start: 0,
            new_lines: visible.length,
            lines: visible.map((line) => ({ type: "Addition" as const, content: line })),
          },
        ],
      },
    ];
  }

  if (toolName === "applypatch") {
    const patchText = typeof args.patch === "string" ? args.patch : "";
    if (!patchText) return [];
    return parseUnifiedPatch(patchText);
  }

  if (toolName === "notebook_edit" || toolName === "editnotebook") {
    const path = String(args.notebook_path ?? args.path ?? "");
    const editMode = String(args.edit_mode ?? "replace").toLowerCase();
    const newSource = typeof args.new_source === "string" ? args.new_source : "";
    if (!path) return [];
    if (editMode === "delete") {
      return [
        {
          path,
          kind: "update",
          additions: 0,
          deletions: 1,
          truncated: false,
          hunks: [
            {
              old_start: 0,
              old_lines: 1,
              new_start: 0,
              new_lines: 0,
              lines: [{ type: "Deletion", content: "(删除 Notebook 单元格)" }],
            },
          ],
        },
      ];
    }
    if (!newSource) return [];
    const lines = newSource.split(/\r?\n/);
    const truncated = lines.length > FALLBACK_MAX_LINES;
    const visible = truncated ? lines.slice(0, FALLBACK_MAX_LINES) : lines;
    return [
      {
        path,
        kind: "update",
        additions: lines.length,
        deletions: 0,
        truncated,
        hunks: [
          {
            old_start: 0,
            old_lines: 0,
            new_start: 0,
            new_lines: visible.length,
            lines: visible.map((line) => ({ type: "Addition" as const, content: line })),
          },
        ],
      },
    ];
  }

  return [];
}
