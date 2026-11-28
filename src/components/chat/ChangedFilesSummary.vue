<!--
# ChangedFilesSummary.vue — 单轮对话文件改动汇总折叠卡片

展示在 Agent 最终回答末尾：
- 默认收起，仅呈现「已改动 N 个文件 +总增 -总删」汇总栏；
- 第一层点击展开该轮涉及的全部改动文件列表（文件名、目录、单文件 +N / -M）；
- 第二层点击单个文件行，直接在行下方复用 `InlineDiffView` 展示绿增红删 Diff 详情。

## Key Exports
- `ChangedFilesSummary`: 接收 `toolCalls: AgentToolCallView[]`
-->
<script setup lang="ts">
import { computed, ref } from "vue";
import type { AgentToolCallView } from "../../types";
import { collectTurnChangedFiles } from "../../utils/turnChangedFiles";
import InlineDiffView from "../common/InlineDiffView.vue";

const props = defineProps<{
  toolCalls: AgentToolCallView[];
}>();

const changedFiles = computed(() => collectTurnChangedFiles(props.toolCalls));

const totals = computed(() => {
  let additions = 0;
  let deletions = 0;
  for (const file of changedFiles.value) {
    additions += file.additions;
    deletions += file.deletions;
  }
  return { additions, deletions };
});

/** 外层文件列表默认收起 */
const isListOpen = ref(false);

/** 已展开查看 Diff 详情的文件 key 集合 */
const expandedKeys = ref<Record<string, boolean>>({});

function toggleFile(key: string) {
  expandedKeys.value = {
    ...expandedKeys.value,
    [key]: !expandedKeys.value[key],
  };
}

function kindLabel(kind: string): string {
  if (kind === "create") return "新建";
  if (kind === "delete") return "删除";
  return "修改";
}
</script>

<template>
  <div v-if="changedFiles.length > 0" class="changed-files-card" :class="{ open: isListOpen }">
    <button
      type="button"
      class="changed-files-header"
      :aria-expanded="isListOpen"
      @click="isListOpen = !isListOpen"
    >
      <span class="header-left">
        <svg class="header-icon" viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z" />
          <polyline points="14 2 14 8 20 8" />
          <line x1="9" y1="15" x2="15" y2="15" />
          <line x1="12" y1="12" x2="12" y2="18" />
        </svg>
        <span class="header-title">已改动 {{ changedFiles.length }} 个文件</span>
        <span class="header-stats">
          <span v-if="totals.additions > 0" class="stat-add">+{{ totals.additions }}</span>
          <span v-if="totals.deletions > 0" class="stat-del">-{{ totals.deletions }}</span>
        </span>
      </span>
      <svg class="header-chevron" viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
        <polyline points="6 9 12 15 18 9" />
      </svg>
    </button>

    <div v-if="isListOpen" class="changed-files-list">
      <div
        v-for="file in changedFiles"
        :key="file.key"
        class="changed-file-item"
        :class="{ expanded: Boolean(expandedKeys[file.key]) }"
      >
        <button
          type="button"
          class="changed-file-row"
          :title="file.path"
          :aria-expanded="Boolean(expandedKeys[file.key])"
          @click="toggleFile(file.key)"
        >
          <span class="file-row-left">
            <svg class="row-chevron" viewBox="0 0 24 24" width="12" height="12" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
              <polyline points="9 6 15 12 9 18" />
            </svg>
            <span class="file-kind" :class="`kind-${file.kind}`">{{ kindLabel(file.kind) }}</span>
            <span class="file-name">{{ file.fileName }}</span>
            <span v-if="file.dirPath" class="file-dir">{{ file.dirPath }}</span>
          </span>
          <span class="file-row-stats">
            <span v-if="file.additions > 0" class="stat-add">+{{ file.additions }}</span>
            <span v-if="file.deletions > 0" class="stat-del">-{{ file.deletions }}</span>
          </span>
        </button>

        <div v-if="expandedKeys[file.key]" class="changed-file-diff">
          <InlineDiffView
            :diffs="file.diffs"
            :show-line-numbers="file.isExact"
            hide-header
          />
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.changed-files-card {
  margin-top: 10px;
  /* 收起态紧贴左侧自适应紧凑宽度，展开态拉满整行展示文件列表与 Diff */
  width: fit-content;
  max-width: 100%;
  border: 1px solid color-mix(in srgb, var(--text-muted) 18%, transparent);
  border-radius: var(--radius-md);
  background: var(--bg-panel, var(--msg-block-tint));
  overflow: hidden;
}

.changed-files-card.open {
  width: 100%;
}

.changed-files-header {
  width: 100%;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 14px;
  padding: 6px 12px;
  border: 0;
  background: color-mix(in srgb, var(--text-muted) 4%, transparent);
  color: var(--text-main);
  font: inherit;
  font-size: 0.78rem;
  cursor: pointer;
  user-select: none;
  transition: background-color 0.14s ease;
}

.changed-files-header:hover {
  background: color-mix(in srgb, var(--text-muted) 8%, transparent);
}

.header-left {
  display: inline-flex;
  align-items: center;
  gap: 7px;
  min-width: 0;
}

.header-icon {
  color: var(--text-muted);
  flex-shrink: 0;
}

.header-title {
  font-weight: 500;
  color: var(--text-main);
}

.header-stats {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  font-family: var(--font-mono);
  font-size: 0.74rem;
  font-weight: 600;
}

.header-chevron {
  color: var(--text-muted);
  flex-shrink: 0;
  transition: transform 0.18s ease;
}

.changed-files-card.open .header-chevron {
  transform: rotate(180deg);
}

.changed-files-list {
  border-top: 1px solid color-mix(in srgb, var(--text-muted) 14%, transparent);
  display: flex;
  flex-direction: column;
}

.changed-file-item + .changed-file-item {
  border-top: 1px solid color-mix(in srgb, var(--text-muted) 10%, transparent);
}

.changed-file-row {
  width: 100%;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 6px 12px;
  border: 0;
  background: transparent;
  color: var(--text-main);
  font: inherit;
  font-size: 0.76rem;
  text-align: left;
  cursor: pointer;
  user-select: none;
  transition: background-color 0.12s ease;
}

.changed-file-row:hover {
  background: color-mix(in srgb, var(--text-muted) 6%, transparent);
}

.file-row-left {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
  overflow: hidden;
}

.row-chevron {
  color: var(--text-muted);
  flex-shrink: 0;
  transition: transform 0.16s ease;
}

.changed-file-item.expanded .row-chevron {
  transform: rotate(90deg);
}

.file-kind {
  flex-shrink: 0;
  font-size: 0.65rem;
  font-weight: 600;
  padding: 1px 5px;
  border-radius: 4px;
  line-height: 1.35;
}

.file-kind.kind-create {
  color: var(--accent-green);
  background: color-mix(in srgb, var(--accent-green) 14%, transparent);
}

.file-kind.kind-update {
  color: var(--accent-blue);
  background: color-mix(in srgb, var(--accent-blue) 14%, transparent);
}

.file-kind.kind-delete {
  color: var(--accent-red);
  background: color-mix(in srgb, var(--accent-red) 14%, transparent);
}

.file-name {
  font-family: var(--font-mono);
  font-weight: 600;
  color: var(--text-main);
  flex-shrink: 0;
}

.file-dir {
  font-family: var(--font-mono);
  font-size: 0.7rem;
  color: var(--text-muted);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.file-row-stats {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  flex-shrink: 0;
  font-family: var(--font-mono);
  font-size: 0.73rem;
  font-weight: 600;
}

.stat-add {
  color: var(--accent-green);
}

.stat-del {
  color: var(--accent-red);
}

.changed-file-diff {
  border-top: 1px solid color-mix(in srgb, var(--text-muted) 12%, transparent);
  background: var(--bg-panel, transparent);
}
</style>
