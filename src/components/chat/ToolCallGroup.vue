<!--
# ToolCallGroup.vue — 连续工具调用分组

将同一轮中连续的工具调用合并为可折叠分组，降低会话噪音。

## Constraints
- 状态色与全局状态灯同口径：completed=绿、running=蓝、error=红、其他=中性灰
  （不要退回「running/error 都是灰」，否则一线里已跑完与报错看不出区别）
-->
<script setup lang="ts">
import { useI18n } from "vue-i18n";
import type { AgentToolCallView, AgentDisplayMode } from "../../types";
import {
  hasToolDetails,
  isSubAgentToolGroup,
  shouldOpenToolGroup,
  toolActionCountLabel,
  toolActionLabel,
  toolGroupActionLabel,
  toolGroupTitle,
  unwrapDeferredTool,
  type ToolCallGroup,
} from "../../utils/toolDisplay";

const toolDisplayName = (tool: AgentToolCallView) => unwrapDeferredTool(tool).displayName;
import StreamingMarkdown from "../common/StreamingMarkdown.vue";

defineProps<{
  group: ToolCallGroup;
  mode: AgentDisplayMode;
}>();

const { t } = useI18n();

const toolKey = (tool: AgentToolCallView, index: number) => `${tool.id}-${index}`;

/** 超过该字符数的工具输出改用轻量纯文本 `<pre>` 展示，避免重型 Markdown/高亮解析卡死 WebView2 */
const LARGE_TOOL_OUTPUT_CHARS = 8000;
const isLargeOutput = (text?: string) => Boolean(text && text.length > LARGE_TOOL_OUTPUT_CHARS);

const technicalOpen = (group: ToolCallGroup) => group.status === "error";

/**
 * 分组里每个工具都没有可展示正文（参数 / 输出 / 错误 / 日志全空）。
 * 典型场景：后端只落了失败状态，没落任何内容。展开后会是空白，需要一句说明。
 * 判定与 ExecutionTimeline 的口径不同：那边“失败就算可展开”，这里问的是“有没有东西可写”。
 */
const hasAnyToolDetails = (group: ToolCallGroup) => group.tools.some((tool) => hasToolDetails(tool));
</script>

<template>
  <details
    class="agent-tool-call"
    :class="{
      'agent-tool-group': group.count > 1,
      'agent-subagent-tool': isSubAgentToolGroup(group),
    }"
    :open="shouldOpenToolGroup(group, mode)"
  >
    <summary class="agent-tool-row" :class="group.status">
      <span class="agent-tool-icon">
        <svg viewBox="0 0 24 24" width="14" height="14" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round">
          <polyline v-if="group.status === 'completed'" points="20 6 9 17 4 12" />
          <template v-else-if="group.status === 'error'">
            <circle cx="12" cy="12" r="9" />
            <line x1="15" y1="9" x2="9" y2="15" />
            <line x1="9" y1="9" x2="15" y2="15" />
          </template>
          <template v-else>
            <circle cx="12" cy="12" r="9" stroke-opacity="0.3" />
            <path d="M12 3a9 9 0 0 1 0 18" />
          </template>
        </svg>
      </span>
      <span class="agent-tool-title">{{ toolGroupTitle(group) }}</span>
      <span class="agent-tool-summary">{{ toolGroupActionLabel(group) }}</span>
    </summary>

    <div class="agent-tool-action-list">
      <div
        v-for="action in group.actions"
        :key="action.key"
        class="agent-tool-action-row"
        :class="action.status"
      >
        <span class="agent-tool-icon">
          <svg viewBox="0 0 24 24" width="14" height="14" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round">
            <polyline v-if="action.status === 'completed'" points="20 6 9 17 4 12" />
            <template v-else-if="action.status === 'error'">
              <circle cx="12" cy="12" r="9" />
              <line x1="15" y1="9" x2="9" y2="15" />
              <line x1="9" y1="9" x2="15" y2="15" />
            </template>
            <template v-else>
              <circle cx="12" cy="12" r="9" stroke-opacity="0.3" />
              <path d="M12 3a9 9 0 0 1 0 18" />
            </template>
          </svg>
        </span>
        <span>{{ toolActionCountLabel(action) }}</span>
        <span class="agent-tool-action-summary">{{ action.summary }}</span>
      </div>
    </div>

    <details class="agent-tool-technical" :open="technicalOpen(group)">
      <summary>{{ t('execution.details', { count: group.count }) }}</summary>
      <div class="agent-tool-group-items">
        <div v-if="!hasAnyToolDetails(group)" class="agent-tool-group-missing">后端未记录本次调用的详细信息（参数 / 输出 / 错误均为空）。</div>
        <div
          v-for="(tool, index) in group.tools"
          :key="toolKey(tool, index)"
          class="agent-tool-child"
          :class="{ 'has-details': hasToolDetails(tool) }"
        >
          <div class="agent-tool-child-row" :class="tool.status">
            <span class="agent-tool-icon">
              <svg viewBox="0 0 24 24" width="14" height="14" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round">
                <polyline v-if="tool.status === 'completed'" points="20 6 9 17 4 12" />
                <template v-else-if="tool.status === 'error'">
                  <circle cx="12" cy="12" r="9" />
                  <line x1="15" y1="9" x2="9" y2="15" />
                  <line x1="9" y1="9" x2="15" y2="15" />
                </template>
                <template v-else>
                  <circle cx="12" cy="12" r="9" stroke-opacity="0.3" />
                  <path d="M12 3a9 9 0 0 1 0 18" />
                </template>
              </svg>
            </span>
            <span>{{ toolActionLabel(tool.name, tool.status, tool) }}</span>
            <code>{{ toolDisplayName(tool) }}</code>
          </div>
          <div v-if="tool.input" class="agent-tool-field">
            <span>{{ t('execution.parameters') }}</span>
            <StreamingMarkdown :content="tool.input" />
          </div>
          <div v-if="tool.output" class="agent-tool-field">
            <span>{{ t('execution.output') }}</span>
            <pre v-if="isLargeOutput(tool.output)" class="agent-tool-plain-output">{{ tool.output }}</pre>
            <StreamingMarkdown v-else :content="tool.output" />
          </div>
          <div v-if="tool.error" class="agent-tool-field error">
            <span>{{ t('execution.error') }}</span>
            <StreamingMarkdown :content="tool.error" />
          </div>
          <StreamingMarkdown
            v-for="(log, logIndex) in tool.logs"
            :key="`${tool.id}_${logIndex}`"
            class="agent-tool-log"
            :content="log"
          />
        </div>
      </div>
    </details>
  </details>
</template>

<style scoped>
.agent-tool-action-list {
  display: flex;
  flex-direction: column;
  gap: 6px;
  margin-top: 8px;
  padding-left: 22px;
}

.agent-tool-title {
  color: var(--text-main);
  font-weight: var(--fw-semibold);
}

.agent-tool-summary {
  color: var(--text-muted);
}

.agent-tool-action-row {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  min-height: 22px;
  color: var(--text-muted);
  font-size: 0.82rem;
}

.agent-tool-action-row.completed {
  color: var(--accent-green);
}

.agent-tool-action-row.error {
  color: var(--accent-red);
}

.agent-tool-action-row.running {
  color: var(--accent-blue);
}

.agent-tool-action-summary {
  color: var(--text-muted);
}

.agent-tool-technical {
  margin-top: 8px;
}

.agent-tool-group-items {
  display: flex;
  flex-direction: column;
  gap: 8px;
  margin-top: 8px;
  padding-left: 22px;
}

.agent-tool-child {
  padding-left: 10px;
}

/* 展开体里所有工具都没有正文时的兜底说明，与 ExecutionTimeline 的 .dev-tool-missing 同一句文案 */
.agent-tool-group-missing {
  font-size: 0.75rem;
  color: var(--text-muted);
}

.agent-tool-child-row {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  min-height: 22px;
  color: var(--text-muted);
  font-size: 0.82rem;
}

.agent-tool-child-row.completed {
  color: var(--accent-green);
}

.agent-tool-child-row.error {
  color: var(--accent-red);
}

.agent-tool-child-row.running {
  color: var(--accent-blue);
}

.agent-tool-child-row code {
  color: var(--text-main);
  background: transparent;
  padding: 0;
  border: 0;
}

.agent-tool-child .agent-tool-field,
.agent-tool-child .agent-tool-log {
  padding-left: 22px;
}

.agent-tool-plain-output {
  margin: 4px 0 0;
  padding: 10px 12px;
  max-height: 360px;
  overflow: auto;
  white-space: pre-wrap;
  word-break: break-word;
  font-family: var(--font-mono, monospace);
  font-size: 0.78rem;
  line-height: 1.45;
  color: var(--text-main);
  background: var(--bg-soft, rgba(0, 0, 0, 0.03));
  border-radius: 6px;
}
</style>
