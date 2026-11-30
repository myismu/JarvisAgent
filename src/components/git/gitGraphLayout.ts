/**
 * # gitGraphLayout.ts — Git 提交历史 SVG 分支拓扑泳道布局算法
 *
 * 将 `git log --topo-order` 返回的父子哈希有向无环图（DAG）映射为逐行可渲染的泳道坐标与连线，
 * 供 `GitLogTab.vue` 按固定行高无缝拼接为连续的分支拓扑图。
 *
 * ## Key Exports
 * - `GitGraphRow`: 单条提交对应的泳道节点、穿行竖线与上下连线描述
 * - `computeGitGraphLayout()`: 纯函数拓扑计算入口
 * - `GRAPH_COLORS`: 泳道配色盘
 */
import type { GitLogCommit } from "../../types";

export interface GraphEdge {
  fromLane: number;
  toLane: number;
  color: string;
}

export interface GitGraphRow {
  commit: GitLogCommit;
  lane: number;
  color: string;
  /** 本行上半段（从上一行底部连到本行中线）的所有连线 */
  topEdges: GraphEdge[];
  /** 本行下半段（从本行中线连到下一行顶部）的所有连线 */
  bottomEdges: GraphEdge[];
}

export interface GitGraphLayout {
  rows: GitGraphRow[];
  maxLanes: number;
}

/** 兼顾浅色与深色主题的分支拓扑色盘（首色沿用沉稳暖棕，贴合 IDEA 视觉记忆） */
export const GRAPH_COLORS = [
  "#8b5a2b",
  "#2563eb",
  "#16a34a",
  "#9333ea",
  "#0891b2",
  "#d97706",
  "#e11d48",
];

interface ActiveLane {
  expectedHash: string;
  color: string;
}

/**
 * 纯函数：为时间倒序的提交列表分配 SVG 拓扑泳道。
 * 类比地铁线路图分配：每条活跃分支占一列，分叉开新列，合并归并回目标列。
 */
export function computeGitGraphLayout(commits: GitLogCommit[]): GitGraphLayout {
  const lanes: Array<ActiveLane | null> = [];
  let colorCursor = 0;
  let maxLanes = 1;
  const rows: GitGraphRow[] = [];

  const nextColor = () => GRAPH_COLORS[colorCursor++ % GRAPH_COLORS.length];

  const allocateLane = (expectedHash: string, color: string): number => {
    const freeIdx = lanes.findIndex((item) => item === null);
    if (freeIdx >= 0) {
      lanes[freeIdx] = { expectedHash, color };
      return freeIdx;
    }
    lanes.push({ expectedHash, color });
    return lanes.length - 1;
  };

  for (const commit of commits) {
    const topEdges: GraphEdge[] = [];
    const bottomEdges: GraphEdge[] = [];

    // 1. 找出所有正在等待当前提交的泳道
    const matching: number[] = [];
    for (let i = 0; i < lanes.length; i++) {
      if (lanes[i]?.expectedHash === commit.hash) {
        matching.push(i);
      }
    }

    let lane: number;
    let color: string;
    if (matching.length > 0) {
      lane = matching[0];
      color = lanes[lane]!.color;
      // 其余同样等待本提交的泳道在本行顶部合流进主泳道并释放
      for (const idx of matching) {
        topEdges.push({
          fromLane: idx,
          toLane: lane,
          color: lanes[idx]!.color,
        });
        if (idx !== lane) {
          lanes[idx] = null;
        }
      }
    } else {
      // 新分支尖端：新开一条泳道（无上半段入边）
      color = nextColor();
      lane = allocateLane(commit.hash, color);
    }

    // 2. 其他活跃泳道在本行垂直穿过
    for (let i = 0; i < lanes.length; i++) {
      const slot = lanes[i];
      if (!slot || i === lane) continue;
      topEdges.push({ fromLane: i, toLane: i, color: slot.color });
      bottomEdges.push({ fromLane: i, toLane: i, color: slot.color });
    }

    // 3. 根据父提交更新当前泳道并生成下半段连线
    if (commit.parents.length === 0) {
      // 仓库根提交，没有父节点，释放当前泳道
      lanes[lane] = null;
    } else {
      const [firstParent, ...extraParents] = commit.parents;
      // 仅当左侧已有更靠主干的泳道在等待 firstParent 时才向左合流；
      // 若右侧侧枝泳道在等待同一祖先，则保持当前更靠左的主干泳道笔直向下，由侧枝在祖先节点处归并回来。
      const existingLeftIdx = lanes.findIndex(
        (slot, idx) => idx < lane && slot?.expectedHash === firstParent,
      );
      if (existingLeftIdx >= 0) {
        bottomEdges.push({ fromLane: lane, toLane: existingLeftIdx, color });
        lanes[lane] = null;
      } else {
        lanes[lane] = { expectedHash: firstParent, color };
        bottomEdges.push({ fromLane: lane, toLane: lane, color });
      }

      // 合并提交的第 2..N 个父提交：若已有泳道则合流，否则新开一条分支泳道
      for (const parentHash of extraParents) {
        const existingIdx = lanes.findIndex((slot) => slot?.expectedHash === parentHash);
        if (existingIdx >= 0) {
          bottomEdges.push({
            fromLane: lane,
            toLane: existingIdx,
            color: lanes[existingIdx]!.color,
          });
        } else {
          const branchColor = nextColor();
          const newLane = allocateLane(parentHash, branchColor);
          bottomEdges.push({ fromLane: lane, toLane: newLane, color: branchColor });
        }
      }
    }

    // 记录本行用到的最大泳道宽度
    let usedWidth = lane + 1;
    for (const e of topEdges) usedWidth = Math.max(usedWidth, e.fromLane + 1, e.toLane + 1);
    for (const e of bottomEdges) usedWidth = Math.max(usedWidth, e.fromLane + 1, e.toLane + 1);
    maxLanes = Math.max(maxLanes, usedWidth);

    // 回收尾部连续空闲泳道，保持图形紧凑
    while (lanes.length > 0 && lanes[lanes.length - 1] === null) {
      lanes.pop();
    }

    rows.push({
      commit,
      lane,
      color,
      topEdges,
      bottomEdges,
    });
  }

  return { rows, maxLanes };
}
