<!--
# SnapshotGraphList.vue — Git 轨道风格快照分支树组件

将多分支快照树渲染为彩色泳道轨道图：
- 顶部展示全部分支图例（点击可切换当前分支）；
- 每行左侧使用 SVG 绘制轨道竖线、分叉贝塞尔曲线、节点圆点与当前版本双环；
- 每行右侧展示分支胶囊标签、当前版本/检查点标记、提交消息、相对时间与增删行数统计；
- 悬停或选中行提供「建分支」与「回滚」快捷按钮。
-->
<script setup lang="ts">
import { computed } from "vue";
import type { SnapshotSummary, SnapshotTreeView } from "../../types";
import { buildSnapshotGraphLayout, type GraphRow } from "../../utils/snapshotGraphLayout";
import { formatRelativeTime } from "../../utils/timeline";

const props = defineProps<{
  tree: SnapshotTreeView | null;
  summaries: ReadonlyMap<string, SnapshotSummary>;
  selectedSnapshotId: string | null;
  mutating?: boolean;
}>();

const emit = defineEmits<{
  (e: "select", snapshotId: string): void;
  (e: "switch-branch", branchName: string): void;
  (e: "create-branch", fromSnapshotId: string): void;
  (e: "rollback", payload: { id: string; label: string }): void;
}>();

/** 每条轨道的水平间距与基础偏移（px） */
const LANE_GAP = 18;
const LANE_PADDING = 14;
const ROW_HEIGHT = 56;
const CENTER_Y = ROW_HEIGHT / 2;

const layout = computed(() => buildSnapshotGraphLayout(props.tree));

/** SVG 轨道列总宽度，随分支数量动态伸展 */
const graphColumnWidth = computed(() => {
  const lanes = Math.max(1, layout.value.laneCount);
  return LANE_PADDING * 2 + (lanes - 1) * LANE_GAP;
});

const laneX = (lane: number) => LANE_PADDING + lane * LANE_GAP;

/** 生成跨轨道汇入贝塞尔曲线（从上方子轨道顶部 y=0 平滑拐入本行父节点圆心 CENTER_Y） */
const incomingForkPath = (fromLane: number, toLane: number): string => {
  const x1 = laneX(fromLane);
  const x2 = laneX(toLane);
  const midY = CENTER_Y * 0.55;
  return `M ${x1} 0 C ${x1} ${midY}, ${x2} ${midY}, ${x2} ${CENTER_Y}`;
};

const shortId = (id: string) => (id.length > 8 ? id.slice(0, 8) : id);

/** 汇总单个快照节点的改动文件数与增删行数 */
const getRowStats = (snapshotId: string) => {
  const summary = props.summaries.get(snapshotId);
  if (!summary) return { files: 0, added: 0, removed: 0 };
  let added = 0;
  let removed = 0;
  for (const patch of summary.patchSummary ?? []) {
    added += patch.linesAdded ?? 0;
    removed += patch.linesRemoved ?? 0;
  }
  return {
    files: summary.patchSummary?.length ?? summary.patchCount ?? 0,
    added,
    removed,
  };
};

const getRowLabel = (row: GraphRow) => {
  const summary = props.summaries.get(row.node.id);
  return summary?.message || row.node.message || `快照 ${shortId(row.node.id)}`;
};

/** 汇总当前节点需要展示的分支标签：包含节点所属分支，以及当前活跃分支指针落在此节点时的分支名 */
const getRowBranchBadges = (row: GraphRow): Array<{ name: string; color: string }> => {
  const badges: Array<{ name: string; color: string }> = [
    { name: row.branchName, color: row.branchColor },
  ];
  const currentBranch = props.tree?.currentBranch;
  if (row.isCurrent && currentBranch && currentBranch !== row.branchName) {
    const legendColor = layout.value.legends.find((item) => item.name === currentBranch)?.color;
    badges.push({
      name: currentBranch,
      color: legendColor ?? row.branchColor,
    });
  }
  return badges;
};
</script>

<template>
  <div class="snapshot-graph-list">
    <!-- Git 轨道行列表 -->
    <div class="graph-rows" role="tree" aria-label="快照分支轨道树">
      <div
        v-for="row in layout.rows"
        :key="row.node.id"
        class="graph-row"
        :class="{
          selected: row.node.id === selectedSnapshotId,
          current: row.isCurrent,
        }"
        role="treeitem"
        :aria-selected="row.node.id === selectedSnapshotId"
        @click="emit('select', row.node.id)"
      >
        <!-- 左侧 SVG 轨道列 -->
        <svg
          class="graph-svg"
          :width="graphColumnWidth"
          :height="ROW_HEIGHT"
          :viewBox="`0 0 ${graphColumnWidth} ${ROW_HEIGHT}`"
          aria-hidden="true"
        >
          <!-- 贯穿本行的其他活跃分支竖线 -->
          <line
            v-for="pass in row.passThroughLanes"
            :key="`pass-${pass.lane}`"
            :x1="laneX(pass.lane)"
            y1="0"
            :x2="laneX(pass.lane)"
            :y2="ROW_HEIGHT"
            :stroke="pass.color"
            stroke-width="2"
            stroke-opacity="0.45"
          />

          <!-- 本节点上方同轨连线 -->
          <line
            v-if="row.hasUpperLine"
            :x1="laneX(row.lane)"
            y1="0"
            :x2="laneX(row.lane)"
            :y2="CENTER_Y"
            :stroke="row.branchColor"
            stroke-width="2"
          />

          <!-- 本节点下方同轨连线 -->
          <line
            v-if="row.hasLowerLine"
            :x1="laneX(row.lane)"
            :y1="CENTER_Y"
            :x2="laneX(row.lane)"
            :y2="ROW_HEIGHT"
            :stroke="row.branchColor"
            stroke-width="2"
          />

          <!-- 上方其他轨道分叉汇入本行父节点圆心的平滑贝塞尔曲线 -->
          <path
            v-for="(edge, edgeIdx) in row.incomingForkEdges"
            :key="`fork-${edge.fromLane}-${edgeIdx}`"
            :d="incomingForkPath(edge.fromLane, edge.toLane)"
            fill="none"
            :stroke="edge.color"
            stroke-width="2"
          />

          <!-- 节点圆点：当前版本用双环高亮，普通版本用实心点 -->
          <template v-if="row.isCurrent">
            <circle
              :cx="laneX(row.lane)"
              :cy="CENTER_Y"
              r="6.5"
              fill="var(--bg-sidebar)"
              :stroke="row.branchColor"
              stroke-width="2.5"
            />
            <circle
              :cx="laneX(row.lane)"
              :cy="CENTER_Y"
              r="2.8"
              :fill="row.branchColor"
            />
          </template>
          <circle
            v-else
            :cx="laneX(row.lane)"
            :cy="CENTER_Y"
            r="4.5"
            :fill="row.branchColor"
            stroke="var(--bg-sidebar)"
            stroke-width="1.5"
          />
        </svg>

        <!-- 右侧节点信息区 -->
        <div class="graph-content">
          <div class="graph-title-line">
            <span v-if="row.isCurrent" class="badge badge-current">当前</span>
            <span
              v-for="badge in getRowBranchBadges(row)"
              :key="badge.name"
              class="badge badge-branch"
              :style="{
                color: badge.color,
                borderColor: `color-mix(in srgb, ${badge.color} 35%, transparent)`,
                backgroundColor: `color-mix(in srgb, ${badge.color} 10%, transparent)`,
              }"
            >
              {{ badge.name }}
            </span>
            <span v-if="row.node.isCheckpoint" class="badge badge-checkpoint">检查点</span>
            <span class="node-msg" :title="getRowLabel(row)">{{ getRowLabel(row) }}</span>
          </div>

          <div class="graph-meta-line">
            <span class="meta-time">{{ formatRelativeTime(row.node.timestamp) }}</span>
            <template v-if="getRowStats(row.node.id).files > 0">
              <span class="meta-files">{{ getRowStats(row.node.id).files }} 文件</span>
              <span v-if="getRowStats(row.node.id).added > 0" class="stat-add">
                +{{ getRowStats(row.node.id).added }}
              </span>
              <span v-if="getRowStats(row.node.id).removed > 0" class="stat-del">
                -{{ getRowStats(row.node.id).removed }}
              </span>
            </template>
          </div>
        </div>

        <!-- 悬停快捷操作 -->
        <div class="row-actions" @click.stop>
          <button
            type="button"
            class="row-action-btn"
            :disabled="mutating"
            title="从此快照新建分支"
            @click="emit('create-branch', row.node.id)"
          >
            分叉
          </button>
          <button
            v-if="!row.isCurrent"
            type="button"
            class="row-action-btn danger"
            :disabled="mutating"
            title="回滚到此快照"
            @click="emit('rollback', { id: row.node.id, label: getRowLabel(row) })"
          >
            回滚
          </button>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.snapshot-graph-list {
  display: flex;
  flex-direction: column;
  flex: 1;
  min-height: 0;
  min-width: 0;
  overflow: hidden;
}

.graph-legend-bar {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 6px;
  padding: 8px 12px;
  border-bottom: 1px solid var(--border-color);
  background: var(--bg-sidebar);
  flex-shrink: 0;
}

.legend-pill {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  padding: 2px 8px;
  border-radius: 999px;
  border: 1px solid var(--border-color);
  background: var(--bg-panel);
  color: var(--text-soft);
  font-size: 0.74rem;
  font-family: var(--font-mono);
  cursor: pointer;
  transition: border-color 0.15s ease, background 0.15s ease, color 0.15s ease;
}

.legend-pill:hover:not(:disabled) {
  border-color: var(--border-strong);
  color: var(--text-main);
}

.legend-pill.active {
  border-color: var(--accent-blue);
  background: color-mix(in srgb, var(--accent-blue) 10%, var(--bg-panel));
  color: var(--text-main);
  font-weight: var(--fw-semibold);
}

.legend-dot {
  width: 7px;
  height: 7px;
  border-radius: 50%;
  flex-shrink: 0;
}

.legend-name {
  max-width: 110px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.graph-rows {
  flex: 1;
  overflow-y: auto;
  overflow-x: hidden;
  padding: 4px 0;
}

.graph-row {
  position: relative;
  display: flex;
  align-items: center;
  height: 56px;
  padding-right: 10px;
  border-left: 2px solid transparent;
  cursor: pointer;
  transition: background 0.12s ease, border-color 0.12s ease;
}

.graph-row:hover {
  background: var(--surface-1);
}

.graph-row.selected {
  background: color-mix(in srgb, var(--accent-blue) 10%, transparent);
  border-left-color: var(--accent-blue);
}

.graph-svg {
  flex-shrink: 0;
  display: block;
}

.graph-content {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 4px;
  padding: 0 6px 0 4px;
}

.graph-title-line {
  display: flex;
  align-items: center;
  gap: 5px;
  min-width: 0;
}

.node-msg {
  font-size: 0.82rem;
  font-weight: 500;
  color: var(--text-main);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.badge {
  font-size: 0.68rem;
  line-height: 1.4;
  padding: 0 5px;
  border-radius: 4px;
  flex-shrink: 0;
  font-weight: 500;
}

.badge-current {
  background: var(--text-main);
  color: var(--bg-panel);
}

.badge-branch {
  font-family: var(--font-mono);
  border: 1px solid transparent;
  max-width: 84px;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.badge-checkpoint {
  color: var(--accent-amber, #d97706);
  background: color-mix(in srgb, var(--accent-amber, #d97706) 12%, transparent);
  border: 1px solid color-mix(in srgb, var(--accent-amber, #d97706) 30%, transparent);
}

.graph-meta-line {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: 0.72rem;
  color: var(--text-muted);
}

.stat-add {
  color: var(--accent-green, #16a34a);
  font-family: var(--font-mono);
}

.stat-del {
  color: var(--accent-red, #dc2626);
  font-family: var(--font-mono);
}

.row-actions {
  display: none;
  align-items: center;
  gap: 4px;
  flex-shrink: 0;
}

.graph-row:hover .row-actions,
.graph-row.selected .row-actions {
  display: inline-flex;
}

.row-action-btn {
  height: 22px;
  padding: 0 7px;
  border-radius: 4px;
  border: 1px solid var(--border-color);
  background: var(--bg-panel);
  color: var(--text-soft);
  font-size: 0.7rem;
  cursor: pointer;
  transition: background 0.12s ease, border-color 0.12s ease, color 0.12s ease;
}

.row-action-btn:hover:not(:disabled) {
  background: var(--surface-2);
  border-color: var(--border-strong);
  color: var(--text-main);
}

.row-action-btn.danger {
  color: var(--accent-red);
  border-color: color-mix(in srgb, var(--accent-red) 35%, var(--border-color));
}

.row-action-btn.danger:hover:not(:disabled) {
  background: color-mix(in srgb, var(--accent-red) 12%, var(--bg-panel));
}

.row-action-btn:disabled {
  opacity: 0.5;
  cursor: not-allowed;
}
</style>
