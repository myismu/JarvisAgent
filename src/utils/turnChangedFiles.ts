/**
 * # turnChangedFiles.ts — 单轮对话改动文件聚合工具
 *
 * 从 `AgentCurrentTurn.toolCalls` 汇总本轮所有已完成的文件写入/编辑操作，
 * 按文件路径去重合并多次编辑的增删行数与 Diff 块，供对话末尾的「文件改动信息」汇总卡片使用。
 *
 * ## Key Exports
 * - `TurnChangedFile`: 单个改动文件的聚合视图模型
 * - `collectTurnChangedFiles`: 从工具调用列表聚合本轮改动文件列表
 */
import type { AgentToolCallView, FileDiffView } from "../types";
import { buildFallbackDiffsFromTool } from "./diffFallback";
import { unwrapDeferredTool } from "./toolDisplay";

export interface TurnChangedFile {
  /** 归一化后的去重键（统一正斜杠，Windows 盘符路径忽略大小写） */
  key: string;
  /** 展示用原始文件路径 */
  path: string;
  /** 文件名（不含目录） */
  fileName: string;
  /** 目录路径（不含文件名） */
  dirPath: string;
  /** 变更类型：create / update / delete */
  kind: string;
  /** 本轮该文件累计新增行数 */
  additions: number;
  /** 本轮该文件累计删除行数 */
  deletions: number;
  /** 是否具备真实文件行号（实时后端推送、WriteFile、ApplyPatch 为 true；历史 EditFile 降级为 false） */
  isExact: boolean;
  /** 本轮对该文件产生的所有 Diff 视图列表（按执行顺序排列） */
  diffs: FileDiffView[];
}

function normalizePathKey(rawPath: string): string {
  const slash = (rawPath || "").replace(/\\/g, "/").trim();
  // Windows 盘符路径（如 C:/...）大小写不敏感，统一转小写去重
  if (/^[a-zA-Z]:\//.test(slash)) {
    return slash.toLowerCase();
  }
  return slash;
}

function splitPathParts(rawPath: string): { fileName: string; dirPath: string } {
  const normalized = (rawPath || "").replace(/\\/g, "/");
  const idx = normalized.lastIndexOf("/");
  if (idx < 0) return { fileName: normalized || "(未命名文件)", dirPath: "" };
  return {
    fileName: normalized.slice(idx + 1),
    dirPath: normalized.slice(0, idx),
  };
}

/**
 * 从单轮工具调用列表中聚合所有改动文件。
 *
 * - 跳过失败（`error`）或尚未产生 Diff 的工具调用；
 * - 同一文件在同一轮被多次修改时合并为一条记录并累加 `+N / -M`；
 * - 保持文件首次被修改的展示顺序。
 */
export function collectTurnChangedFiles(toolCalls: AgentToolCallView[]): TurnChangedFile[] {
  const byPath = new Map<string, TurnChangedFile>();
  const ordered: TurnChangedFile[] = [];

  for (const tool of toolCalls) {
    if (tool.status === "error") continue;

    let diffs: FileDiffView[] = [];
    let isExact = true;

    if (tool.diffs && tool.diffs.length > 0) {
      diffs = tool.diffs;
      isExact = true;
    } else {
      const fallback = buildFallbackDiffsFromTool(tool);
      if (fallback.length === 0) continue;
      diffs = fallback;
      const unwrapped = unwrapDeferredTool(tool);
      const name = (unwrapped.innerName ?? tool.name).toLowerCase();
      isExact = name === "writefile" || name === "applypatch";
    }

    for (const diff of diffs) {
      const key = normalizePathKey(diff.path);
      if (!key) continue;

      const existing = byPath.get(key);
      if (existing) {
        existing.additions += diff.additions;
        existing.deletions += diff.deletions;
        existing.isExact = existing.isExact && isExact;
        existing.diffs.push(diff);
        // 若先删后建或先建后改，保持更具代表性的最终状态
        if (diff.kind === "delete") {
          existing.kind = "delete";
        } else if (existing.kind !== "create") {
          existing.kind = diff.kind;
        }
      } else {
        const { fileName, dirPath } = splitPathParts(diff.path);
        const entry: TurnChangedFile = {
          key,
          path: diff.path,
          fileName,
          dirPath,
          kind: diff.kind,
          additions: diff.additions,
          deletions: diff.deletions,
          isExact,
          diffs: [diff],
        };
        byPath.set(key, entry);
        ordered.push(entry);
      }
    }
  }

  return ordered;
}
