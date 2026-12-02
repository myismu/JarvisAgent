/**
 * # snapshotGraphLayout.ts — Git 轨道分支树布局计算引擎
 *
 * 将后端返回的 `SnapshotTreeView`（多分支嵌套树）转换为可直接由 SVG 渲染的
 * Git Graph 彩色轨道行数据：主干居左（lane 0），派生分支按顺序展开到右侧轨道，
 * 并在分叉处自动生成平滑曲线连接信息。
 *
 * ## Key Exports
 * - `buildSnapshotGraphLayout()`: 构建完整的轨道图布局（分支图例 + 轨道行列表 + 轨道总列数）
 * - `GraphRow` / `BranchLegendItem` / `SnapshotGraphLayout`: 布局输出类型
 *
 * ## Dependencies
 * - Internal: `@/types`
 */
import type { BranchView, SnapshotNode, SnapshotTreeView } from "../types";

/** 分支轨道调色板（兼顾浅色与深色主题的清晰辨识度） */
export const BRANCH_PALETTE = [
  "#2563eb", // 蓝（主干默认色）
  "#7c3aed", // 紫
  "#16a34a", // 绿
  "#d97706", // 琥珀
  "#db2777", // 玫红
  "#0891b2", // 青
];

/** 分支图例项 */
export interface BranchLegendItem {
  name: string;
  color: string;
  lane: number;
  isActive: boolean;
  agentId?: string | null;
}

/** 贯穿当前行的竖线轨道描述 */
export interface PassThroughLane {
  lane: number;
  color: string;
}

/** 跨轨道分叉连线描述（从子分支轨道连回父节点轨道） */
export interface CrossLaneEdge {
  fromLane: number;
  toLane: number;
  color: string;
}

/** 单行渲染数据（供 SVG 轨道与右侧卡片共用） */
export interface GraphRow {
  node: SnapshotNode;
  parentId: string | null;
  branchName: string;
  branchColor: string;
  lane: number;
  isCurrent: boolean;
  /** 本行节点上方是否有同轨连线 */
  hasUpperLine: boolean;
  /** 本行节点下方是否有同轨连线 */
  hasLowerLine: boolean;
  /** 需要在本行整行贯穿绘制竖线的其他活跃轨道 */
  passThroughLanes: PassThroughLane[];
  /** 从上方其他轨道分叉汇入本行父节点圆心的贝塞尔曲线列表 */
  incomingForkEdges: CrossLaneEdge[];
}

/** 完整布局结果 */
export interface SnapshotGraphLayout {
  rows: GraphRow[];
  legends: BranchLegendItem[];
  laneCount: number;
}

interface InternalNodeRecord {
  node: SnapshotNode;
  parentId: string | null;
  branchName: string;
  lane: number;
  color: string;
  /** 子节点 ID 列表（用于拓扑排序） */
  childIds: Set<string>;
}

/**
 * 确定分支的轨道顺序：
 * 1. `main` 优先占 lane 0；
 * 2. 若无 `main`，则当前活跃分支优先占 lane 0；
 * 3. 其余分支按原顺序依次分配 lane 1, 2, ...
 */
function sortBranchesForLanes(branches: BranchView[], currentBranch: string): BranchView[] {
  return [...branches].sort((a, b) => {
    if (a.name === "main" && b.name !== "main") return -1;
    if (b.name === "main" && a.name !== "main") return 1;
    if (a.name === currentBranch && b.name !== currentBranch) return -1;
    if (b.name === currentBranch && a.name !== currentBranch) return 1;
    return 0;
  });
}

/**
 * 将 SnapshotTreeView 构建为 Git Graph 风格的彩色轨道分支树布局。
 * 排序规则：最新/叶子节点在顶部，历史根节点在底部（符合常见 Git Graph 阅读习惯）。
 */
export function buildSnapshotGraphLayout(tree: SnapshotTreeView | null): SnapshotGraphLayout {
  if (!tree || tree.branches.length === 0) {
    return { rows: [], legends: [], laneCount: 0 };
  }

  const orderedBranches = sortBranchesForLanes(tree.branches, tree.currentBranch);

  // 1. 构建分支图例与轨道映射（分支名 -> 轨道号 & 颜色）
  const legends: BranchLegendItem[] = orderedBranches.map((branch, idx) => ({
    name: branch.name,
    color: BRANCH_PALETTE[idx % BRANCH_PALETTE.length],
    lane: idx,
    isActive: branch.isActive || branch.name === tree.currentBranch,
    agentId: branch.agentId,
  }));
  const branchLaneMap = new Map<string, { lane: number; color: string }>();
  for (const legend of legends) {
    branchLaneMap.set(legend.name, { lane: legend.lane, color: legend.color });
  }

  // 2. 遍历所有分支树，收集并去重节点
  //    优先使用节点自身携带的真实 branchName 决定所属轨道，避免子分支节点被 main 轨道吞并
  const recordMap = new Map<string, InternalNodeRecord>();

  const visit = (
    node: SnapshotNode,
    parentId: string | null,
    fallbackBranchName: string,
    fallbackLane: number,
    fallbackColor: string,
  ) => {
    if (!node.id) {
      // 某些树根可能是虚拟空节点，直接跳过并递归其子节点
      for (const child of node.children ?? []) {
        visit(child, parentId, fallbackBranchName, fallbackLane, fallbackColor);
      }
      return;
    }

    const actualBranchName = node.branchName || fallbackBranchName;
    const mapped = branchLaneMap.get(actualBranchName);
    const actualLane = mapped ? mapped.lane : fallbackLane;
    const actualColor = mapped ? mapped.color : fallbackColor;

    let record = recordMap.get(node.id);
    if (!record) {
      record = {
        node,
        parentId,
        branchName: actualBranchName,
        lane: actualLane,
        color: actualColor,
        childIds: new Set<string>(),
      };
      recordMap.set(node.id, record);
    } else if (!record.parentId && parentId) {
      record.parentId = parentId;
    }

    if (parentId) {
      const parentRec = recordMap.get(parentId);
      if (parentRec) {
        parentRec.childIds.add(node.id);
      }
    }

    for (const child of node.children ?? []) {
      visit(child, node.id, fallbackBranchName, fallbackLane, fallbackColor);
    }
  };

  orderedBranches.forEach((branch, idx) => {
    const color = BRANCH_PALETTE[idx % BRANCH_PALETTE.length];
    visit(branch.root, null, branch.name, idx, color);
  });

  if (recordMap.size === 0) {
    return { rows: [], legends, laneCount: legends.length };
  }

  // 3. 拓扑排序（叶子/最新节点优先在上，父节点保证在其所有子节点之后）
  //    使用 Kahn 算法：inDegree 表示“尚未排版的子节点数量”
  const remainingChildren = new Map<string, number>();
  for (const [id, rec] of recordMap) {
    remainingChildren.set(id, rec.childIds.size);
  }

  const ready: InternalNodeRecord[] = [];
  for (const rec of recordMap.values()) {
    if ((remainingChildren.get(rec.node.id) ?? 0) === 0) {
      ready.push(rec);
    }
  }

  const orderedRecords: InternalNodeRecord[] = [];
  while (ready.length > 0) {
    // 优先排时间戳更新的节点；时间相同时主干优先
    ready.sort((a, b) => {
      if (b.node.timestamp !== a.node.timestamp) {
        return b.node.timestamp - a.node.timestamp;
      }
      return a.lane - b.lane;
    });

    const current = ready.shift()!;
    orderedRecords.push(current);

    if (current.parentId && recordMap.has(current.parentId)) {
      const nextCount = (remainingChildren.get(current.parentId) ?? 1) - 1;
      remainingChildren.set(current.parentId, nextCount);
      if (nextCount === 0) {
        ready.push(recordMap.get(current.parentId)!);
      }
    }
  }

  // 兜底：若存在异常环路导致未排完的节点，按时间戳降序追加
  if (orderedRecords.length < recordMap.size) {
    const placed = new Set(orderedRecords.map((r) => r.node.id));
    const rest = Array.from(recordMap.values())
      .filter((r) => !placed.has(r.node.id))
      .sort((a, b) => b.node.timestamp - a.node.timestamp);
    orderedRecords.push(...rest);
  }

  // 4. 建立行号索引，计算每条轨道的纵向跨度（用于绘制贯穿竖线）
  const rowIndexById = new Map<string, number>();
  orderedRecords.forEach((rec, index) => {
    rowIndexById.set(rec.node.id, index);
  });

  // 记录每条边（子行号 -> 父行号）所占用的轨道区间
  interface VerticalSpan {
    lane: number;
    color: string;
    topRow: number;
    bottomRow: number;
  }
  const verticalSpans: VerticalSpan[] = [];

  // 记录每个父节点行号收到的跨轨道分叉连线（在父节点行上半段从子轨道顶部平滑拐入父节点圆心）
  const incomingForksByParentRow = new Map<number, CrossLaneEdge[]>();

  for (let i = 0; i < orderedRecords.length; i++) {
    const rec = orderedRecords[i];
    if (!rec.parentId) continue;
    const parentRow = rowIndexById.get(rec.parentId);
    const parentRec = recordMap.get(rec.parentId);
    if (parentRow === undefined || !parentRec || parentRow <= i) continue;

    // 无论同轨还是跨轨，子轨道都从子节点圆心(i)垂直向下延伸到父节点行顶部(parentRow)
    verticalSpans.push({
      lane: rec.lane,
      color: rec.color,
      topRow: i,
      bottomRow: parentRow,
    });

    // 若跨轨道，在父节点行记录一条“从子轨道顶部(y=0)拐入父轨道圆心(CENTER_Y)”的曲线
    if (parentRec.lane !== rec.lane) {
      const list = incomingForksByParentRow.get(parentRow) ?? [];
      list.push({
        fromLane: rec.lane,
        toLane: parentRec.lane,
        color: rec.color,
      });
      incomingForksByParentRow.set(parentRow, list);
    }
  }

  // 5. 生成每行的最终 SVG 渲染描述
  const rows: GraphRow[] = orderedRecords.map((rec, rowIdx) => {
    // 本行节点上方是否有同轨连线（有任意 span 在本轨道上满足 topRow < rowIdx <= bottomRow）
    const hasUpperLine = verticalSpans.some(
      (s) => s.lane === rec.lane && s.topRow < rowIdx && s.bottomRow >= rowIdx,
    );

    // 本行节点下方是否有同轨连线（有任意 span 在本轨道上满足 topRow <= rowIdx < bottomRow）
    const hasLowerLine = verticalSpans.some(
      (s) => s.lane === rec.lane && s.topRow <= rowIdx && s.bottomRow > rowIdx,
    );

    // 贯穿本行的其他轨道竖线（topRow < rowIdx < bottomRow 且非本节点所在轨道）
    const passMap = new Map<number, string>();
    for (const span of verticalSpans) {
      if (span.lane !== rec.lane && span.topRow < rowIdx && span.bottomRow > rowIdx) {
        if (!passMap.has(span.lane)) {
          passMap.set(span.lane, span.color);
        }
      }
    }
    const passThroughLanes: PassThroughLane[] = Array.from(passMap.entries()).map(
      ([lane, color]) => ({ lane, color }),
    );

    return {
      node: rec.node,
      parentId: rec.parentId,
      branchName: rec.branchName,
      branchColor: rec.color,
      lane: rec.lane,
      isCurrent: rec.node.id === tree.currentSnapshotId,
      hasUpperLine,
      hasLowerLine,
      passThroughLanes,
      incomingForkEdges: incomingForksByParentRow.get(rowIdx) ?? [],
    };
  });

  // 实际使用的最大轨道数
  const maxLane = orderedRecords.reduce((max, r) => Math.max(max, r.lane), 0);

  return {
    rows,
    legends,
    laneCount: Math.max(1, maxLane + 1),
  };
}
