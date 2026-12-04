<!--
# SessionInfoModal.vue — 会话详细信息轻量弹窗

承接侧边栏会话行「··· 更多 -> 对话信息」入口，集中展示从侧栏主列表收敛后的次级元数据：
创建时间、最近更新时间、固定时间、Token 消耗明细（总计 / 输入 / 输出 / 缓存命中与命中率）、
消息数、所属项目与工作目录、绑定模型预设以及可一键复制的会话 ID。

## Key Exports
- `SessionInfoModal`: 会话详细信息只读模态窗组件

## Dependencies
- Internal: `@/types`, `@/utils/tokenDisplay`
- External: `vue`, `vue-i18n`
-->
<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import type { SessionMeta } from "../../types";
import { formatTokenCount } from "../../utils/tokenDisplay";

const props = defineProps<{
  session: SessionMeta | null;
  profileName?: string;
}>();

const emit = defineEmits<{
  (e: "close"): void;
}>();

const { t } = useI18n();
const copied = ref(false);
let copiedTimer: ReturnType<typeof setTimeout> | null = null;

const isOpen = computed(() => props.session !== null);

/** 格式化毫秒时间戳为完整日期时间（YYYY-MM-DD HH:mm:ss） */
const formatFullDateTime = (ts?: number | null): string => {
  if (!ts || !Number.isFinite(ts) || ts <= 0) return "--";
  const d = new Date(ts);
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}:${pad(d.getSeconds())}`;
};

const totalTokens = computed(() => {
  if (!props.session) return 0;
  return (props.session.totalInputTokens || 0) + (props.session.totalOutputTokens || 0);
});

/** 缓存命中率：仅当存在缓存统计上报（命中 + 未命中 > 0）时计算百分比，避免把未报告误算成 0% */
const cacheHitRate = computed(() => {
  if (!props.session) return "--";
  const hit = props.session.totalCacheHitTokens || 0;
  const miss = props.session.totalCacheMissTokens || 0;
  const denom = hit + miss;
  if (denom <= 0) return "--";
  return `${Math.round((hit / denom) * 100)}%`;
});

const formatTokenValue = (count: number): string => {
  if (!count || count <= 0) return "0";
  return `${formatTokenCount(count)} (${count.toLocaleString()})`;
};

const copySessionId = async () => {
  const id = props.session?.id;
  if (!id || typeof navigator === "undefined" || !navigator.clipboard) return;
  try {
    await navigator.clipboard.writeText(id);
    copied.value = true;
    if (copiedTimer) clearTimeout(copiedTimer);
    copiedTimer = setTimeout(() => {
      copied.value = false;
    }, 1500);
  } catch {
    // 剪贴板不可用时静默忽略
  }
};

const onKeydown = (e: KeyboardEvent) => {
  if (e.key === "Escape") {
    e.preventDefault();
    emit("close");
  }
};

watch(
  isOpen,
  (open) => {
    copied.value = false;
    if (open) {
      window.addEventListener("keydown", onKeydown);
    } else {
      window.removeEventListener("keydown", onKeydown);
    }
  },
  { immediate: true },
);

onBeforeUnmount(() => {
  window.removeEventListener("keydown", onKeydown);
  if (copiedTimer) clearTimeout(copiedTimer);
});
</script>

<template>
  <Teleport to="body">
    <Transition name="session-info-fade">
      <div v-if="session" class="session-info-overlay" @click="emit('close')">
        <div
          class="session-info-modal"
          role="dialog"
          aria-modal="true"
          :aria-label="t('sidebar.sessionInfoTitle')"
          @click.stop
        >
          <header class="info-header">
            <div class="info-header-left">
              <span class="info-icon-badge" aria-hidden="true">
                <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                  <circle cx="12" cy="12" r="10"></circle>
                  <line x1="12" y1="16" x2="12" y2="12"></line>
                  <line x1="12" y1="8" x2="12.01" y2="8"></line>
                </svg>
              </span>
              <h3>{{ t("sidebar.sessionInfoTitle") }}</h3>
            </div>
            <button
              type="button"
              class="info-close-btn"
              :aria-label="t('common.close')"
              @click="emit('close')"
            >
              <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true">
                <line x1="18" y1="6" x2="6" y2="18"></line>
                <line x1="6" y1="6" x2="18" y2="18"></line>
              </svg>
            </button>
          </header>

          <div class="info-body">
            <!-- 顶栏核心数字卡片：总 Token / 消息条数 / 缓存命中率 -->
            <div class="info-kpi-grid">
              <div class="info-kpi-card">
                <span class="kpi-label">{{ t("sidebar.sessionInfoTotalTokens") }}</span>
                <span class="kpi-value mono">{{ totalTokens > 0 ? formatTokenCount(totalTokens) : "0" }}</span>
              </div>
              <div class="info-kpi-card">
                <span class="kpi-label">{{ t("sidebar.sessionInfoMessages") }}</span>
                <span class="kpi-value mono">{{ session.messageCount }}</span>
              </div>
              <div class="info-kpi-card">
                <span class="kpi-label">{{ t("sidebar.sessionInfoCacheRate") }}</span>
                <span class="kpi-value mono">{{ cacheHitRate }}</span>
              </div>
            </div>

            <!-- 详细元数据属性表 -->
            <dl class="info-detail-list">
              <div class="info-detail-row">
                <dt>{{ t("sidebar.sessionInfoName") }}</dt>
                <dd :title="session.title">{{ session.title }}</dd>
              </div>
              <div class="info-detail-row">
                <dt>{{ t("sidebar.sessionInfoScope") }}</dt>
                <dd :title="session.workingDirectory || ''">
                  <template v-if="session.projectName || session.workingDirectory">
                    {{ session.projectName || session.workingDirectory }}
                  </template>
                  <template v-else>{{ t("sidebar.standaloneSessions") }}</template>
                </dd>
              </div>
              <div v-if="session.workingDirectory" class="info-detail-row">
                <dt>{{ t("sidebar.sessionInfoWorkspace") }}</dt>
                <dd class="mono path-value" :title="session.workingDirectory">{{ session.workingDirectory }}</dd>
              </div>
              <div class="info-detail-row">
                <dt>{{ t("sidebar.sessionInfoModelPreset") }}</dt>
                <dd>{{ profileName || t("sidebar.sessionInfoUnrecorded") }}</dd>
              </div>
              <div class="info-detail-row">
                <dt>{{ t("sidebar.sessionInfoCreatedAt") }}</dt>
                <dd class="mono">{{ formatFullDateTime(session.createdAt) }}</dd>
              </div>
              <div class="info-detail-row">
                <dt>{{ t("sidebar.sessionInfoUpdatedAt") }}</dt>
                <dd class="mono">{{ formatFullDateTime(session.updatedAt) }}</dd>
              </div>
              <div v-if="session.pinnedAt" class="info-detail-row">
                <dt>{{ t("sidebar.sessionInfoPinnedAt") }}</dt>
                <dd class="mono">{{ formatFullDateTime(session.pinnedAt) }}</dd>
              </div>
              <div class="info-detail-row">
                <dt>{{ t("sidebar.sessionInfoInputTokens") }}</dt>
                <dd class="mono">{{ formatTokenValue(session.totalInputTokens) }}</dd>
              </div>
              <div class="info-detail-row">
                <dt>{{ t("sidebar.sessionInfoOutputTokens") }}</dt>
                <dd class="mono">{{ formatTokenValue(session.totalOutputTokens) }}</dd>
              </div>
              <div class="info-detail-row">
                <dt>{{ t("sidebar.sessionInfoCacheHitTokens") }}</dt>
                <dd class="mono">{{ formatTokenValue(session.totalCacheHitTokens) }}</dd>
              </div>
              <div class="info-detail-row">
                <dt>{{ t("sidebar.sessionInfoId") }}</dt>
                <dd class="id-cell">
                  <span class="mono">{{ session.id }}</span>
                  <button
                    type="button"
                    class="copy-id-btn"
                    @click="copySessionId"
                  >
                    {{ copied ? t("common.copied") : t("common.copy") }}
                  </button>
                </dd>
              </div>
            </dl>
          </div>

          <footer class="info-footer">
            <button type="button" class="info-done-btn" @click="emit('close')">
              {{ t("common.close") }}
            </button>
          </footer>
        </div>
      </div>
    </Transition>
  </Teleport>
</template>

<style scoped>
.session-info-overlay {
  position: fixed;
  inset: 0;
  background: rgba(0, 0, 0, 0.36);
  backdrop-filter: blur(4px);
  -webkit-backdrop-filter: blur(4px);
  display: flex;
  align-items: center;
  justify-content: center;
  padding: 16px;
  z-index: 10000;
}

.session-info-modal {
  background: var(--surface-strong, #fff);
  border: 1px solid var(--glass-border, rgba(0, 0, 0, 0.09));
  border-radius: 16px;
  width: min(92vw, 464px);
  box-shadow: 0 18px 48px rgba(0, 0, 0, 0.16), 0 2px 8px rgba(0, 0, 0, 0.06);
  overflow: hidden;
  color: var(--text-main);
}

.info-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 16px 18px 12px;
  border-bottom: 1px solid var(--glass-border-subtle);
}

.info-header-left {
  display: flex;
  align-items: center;
  gap: 8px;
}

.info-header-left h3 {
  margin: 0;
  font-size: 0.94rem;
  font-weight: 600;
  color: var(--text-main);
}

.info-icon-badge {
  width: 24px;
  height: 24px;
  border-radius: 7px;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  color: var(--accent-blue);
  background: color-mix(in srgb, var(--accent-blue) 12%, transparent);
}

.info-close-btn {
  width: 26px;
  height: 26px;
  border: none;
  border-radius: 7px;
  background: transparent;
  color: var(--text-muted);
  display: inline-flex;
  align-items: center;
  justify-content: center;
  cursor: pointer;
  transition: background var(--transition-fast), color var(--transition-fast);
}

.info-close-btn:hover {
  background: var(--surface-1);
  color: var(--text-main);
}

.info-body {
  padding: 14px 18px;
  display: flex;
  flex-direction: column;
  gap: 14px;
  max-height: 70vh;
  overflow-y: auto;
}

.info-kpi-grid {
  display: grid;
  grid-template-columns: repeat(3, minmax(0, 1fr));
  gap: 8px;
}

.info-kpi-card {
  padding: 10px 12px;
  border-radius: 10px;
  background: var(--surface-1);
  border: 1px solid var(--glass-border-subtle);
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.kpi-label {
  font-size: 0.7rem;
  color: var(--text-muted);
}

.kpi-value {
  font-size: 0.95rem;
  font-weight: 600;
  color: var(--text-main);
}

.info-detail-list {
  margin: 0;
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.info-detail-row {
  display: grid;
  grid-template-columns: 92px minmax(0, 1fr);
  align-items: baseline;
  gap: 10px;
  font-size: 0.79rem;
}

.info-detail-row dt {
  color: var(--text-muted);
  font-weight: 500;
}

.info-detail-row dd {
  margin: 0;
  color: var(--text-main);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.info-detail-row dd.path-value {
  font-size: 0.74rem;
  color: var(--text-soft);
}

.mono {
  font-family: var(--font-mono);
  font-variant-numeric: tabular-nums;
}

.id-cell {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}

.copy-id-btn {
  padding: 2px 8px;
  border-radius: 6px;
  border: 1px solid var(--glass-border-subtle);
  background: var(--surface-1);
  color: var(--text-soft);
  font-size: 0.72rem;
  cursor: pointer;
  flex-shrink: 0;
  transition: all var(--transition-fast);
}

.copy-id-btn:hover {
  color: var(--text-main);
  border-color: var(--glass-border);
}

.info-footer {
  padding: 12px 18px 16px;
  border-top: 1px solid var(--glass-border-subtle);
  display: flex;
  justify-content: flex-end;
}

.info-done-btn {
  padding: 6px 16px;
  border-radius: 8px;
  border: 1px solid var(--glass-border-subtle);
  background: var(--surface-1);
  color: var(--text-main);
  font-size: 0.8rem;
  font-weight: 500;
  cursor: pointer;
  transition: background var(--transition-fast), border-color var(--transition-fast);
}

.info-done-btn:hover {
  background: var(--glass-bg-light);
  border-color: var(--glass-border);
}

.session-info-fade-enter-active,
.session-info-fade-leave-active {
  transition: opacity 0.16s ease;
}

.session-info-fade-enter-from,
.session-info-fade-leave-to {
  opacity: 0;
}
</style>
