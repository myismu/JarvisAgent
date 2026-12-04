<!--
# BalanceBadgeTooltip.vue — 输入栏遥测条平台余额悬停明细浮层

对齐 CacheHitTooltip.vue 的毛玻璃视觉与排版克制：使用全局无衬线体 + tabular-nums，
顶栏呈现厂商矢量图标、柔和状态指示与无框刷新按钮，中段突出主币种可用余额与发丝线明细，
底部轻量呈现更新时间与无框复制充值链接操作。

## Key Exports
- 默认导出组件：平台余额明细浮层（props: `snapshot`, `loading`, `level`; emits: `refresh`）

## Dependencies
- Internal: `@/composables/useProviderBalance`, `@/components/common/ProviderAvatar.vue`, `@/utils/providerIdentity`, `@/types`
- External: `vue`, `vue-i18n`

## Constraints
- 浮层底部带透明桥接伪元素（`::after`），确保鼠标从余额微标移入浮层点击按钮时不触发误关
-->
<script setup lang="ts">
import { computed, onBeforeUnmount, ref } from "vue";
import { useI18n } from "vue-i18n";
import {
  formatCurrencyAmount,
  isBalanceErrorStatus,
  type BalanceLevel,
} from "../../composables/useProviderBalance";
import { mapRegistryProviderToBrand } from "../../utils/providerIdentity";
import type { BalanceItemKind, ProviderBalanceSnapshot } from "../../types";
import ProviderAvatar from "../common/ProviderAvatar.vue";

const props = defineProps<{
  snapshot: ProviderBalanceSnapshot;
  loading: boolean;
  level: BalanceLevel;
}>();

const emit = defineEmits<{
  (e: "refresh"): void;
}>();

const { t } = useI18n();
const copied = ref(false);
let copyTimer: ReturnType<typeof setTimeout> | null = null;

const isError = computed(() => isBalanceErrorStatus(props.snapshot.status));

const providerBrand = computed(() => mapRegistryProviderToBrand(props.snapshot.providerId));

const statusText = computed(() => {
  if (isError.value) return t("balance.statusError");
  if (props.level === "depleted") return t("balance.statusDepleted");
  if (props.level === "low") return t("balance.statusLow");
  return t("balance.statusNormal");
});

const errorText = computed(() => {
  const s = props.snapshot.status;
  if (s === "auth_error") return t("balance.errorAuth");
  if (s === "rate_limited") return t("balance.errorRateLimited");
  if (s === "parse_error") return t("balance.errorParse");
  return props.snapshot.errorMessage || t("balance.errorNetwork");
});

const extraCurrencies = computed(() => {
  const primaryCode = props.snapshot.primary?.currency;
  return props.snapshot.currencies.filter((c) => c.currency !== primaryCode);
});

const updatedLabel = computed(() => {
  const ts = props.snapshot.fetchedAtMs;
  if (!ts) return "";
  const elapsedSec = Math.max(0, Math.floor((Date.now() - ts) / 1000));
  if (elapsedSec < 30) return t("balance.updatedJustNow");
  if (elapsedSec < 3600) {
    return t("balance.updatedMinutesAgo", { count: Math.max(1, Math.floor(elapsedSec / 60)) });
  }
  return t("balance.updatedHoursAgo", { count: Math.floor(elapsedSec / 3600) });
});

const itemLabel = (kind: BalanceItemKind): string => {
  switch (kind) {
    case "cash":
      return t("balance.itemCash");
    case "granted":
      return t("balance.itemGranted");
    case "voucher":
      return t("balance.itemVoucher");
    case "frozen":
      return t("balance.itemFrozen");
    case "credit_available":
      return t("balance.itemCreditAvailable");
    default:
      return kind;
  }
};

const copyBillingUrl = async () => {
  const url = props.snapshot.billingUrl;
  if (!url) return;
  try {
    await navigator.clipboard.writeText(url);
    copied.value = true;
    if (copyTimer) clearTimeout(copyTimer);
    copyTimer = setTimeout(() => {
      copied.value = false;
    }, 1800);
  } catch {
    // 忽略剪贴板权限异常
  }
};

onBeforeUnmount(() => {
  if (copyTimer) {
    clearTimeout(copyTimer);
    copyTimer = null;
  }
});
</script>

<template>
  <div class="balance-tip" :class="`level-${level}`" role="tooltip" @click.stop>
    <!-- 顶部：厂商图标 + 名称 + 轻状态指示 + 无框刷新图标 -->
    <div class="balance-tip-head">
      <div class="balance-tip-brand">
        <ProviderAvatar :brand="providerBrand" :size="14" />
        <span class="balance-tip-provider">
          {{ snapshot.providerName || t("balance.title") }}
        </span>
      </div>
      <div class="balance-tip-head-right">
        <span class="balance-tip-status" :class="`is-${level}`">
          <span class="balance-status-dot" aria-hidden="true"></span>
          <span>{{ statusText }}</span>
        </span>
        <button
          type="button"
          class="balance-icon-btn"
          :disabled="loading"
          :title="loading ? t('balance.refreshing') : t('balance.refresh')"
          :aria-label="loading ? t('balance.refreshing') : t('balance.refresh')"
          @click="emit('refresh')"
        >
          <svg
            class="balance-refresh-svg"
            :class="{ spinning: loading }"
            viewBox="0 0 24 24"
            width="12"
            height="12"
            fill="none"
            stroke="currentColor"
            stroke-width="2"
            stroke-linecap="round"
            stroke-linejoin="round"
            aria-hidden="true"
          >
            <polyline points="23 4 23 10 17 10" />
            <path d="M20.49 15a9 9 0 1 1-2.12-9.36L23 10" />
          </svg>
        </button>
      </div>
    </div>

    <template v-if="snapshot.status === 'ok' && snapshot.primary">
      <!-- 主读数：对齐 CacheHitTooltip hero 视觉比例，无衬线等宽数字 -->
      <div class="balance-tip-hero">
        <span class="balance-tip-hero-label">{{ t("balance.availableTotal") }}</span>
        <span class="balance-tip-hero-value">
          {{ formatCurrencyAmount(snapshot.primary.totalAvailable, snapshot.primary.currency) }}
        </span>
      </div>

      <!-- 明细构成：发丝线分隔，零框线干扰 -->
      <div v-if="snapshot.primary.items.length > 0" class="balance-tip-list">
        <div
          v-for="item in snapshot.primary.items"
          :key="`${item.currency}-${item.kind}`"
          class="balance-tip-row"
        >
          <span class="balance-tip-row-label">{{ itemLabel(item.kind) }}</span>
          <span class="balance-tip-row-value">
            {{ formatCurrencyAmount(item.amount, item.currency) }}
          </span>
        </div>
      </div>

      <div v-if="extraCurrencies.length > 0" class="balance-tip-extra">
        <div
          v-for="cur in extraCurrencies"
          :key="cur.currency"
          class="balance-tip-row"
        >
          <span class="balance-tip-row-label">{{ cur.currency }}</span>
          <span class="balance-tip-row-value">
            {{ formatCurrencyAmount(cur.totalAvailable, cur.currency) }}
          </span>
        </div>
      </div>
    </template>

    <div v-else class="balance-tip-error">
      {{ errorText }}
    </div>

    <!-- 底部极轻元信息栏：更新时间 + 无框文字操作 -->
    <div class="balance-tip-footer">
      <span class="balance-tip-updated">{{ updatedLabel }}</span>
      <button
        v-if="snapshot.billingUrl"
        type="button"
        class="balance-tip-link"
        @click="copyBillingUrl"
      >
        <svg
          v-if="!copied"
          viewBox="0 0 24 24"
          width="11"
          height="11"
          fill="none"
          stroke="currentColor"
          stroke-width="1.9"
          stroke-linecap="round"
          stroke-linejoin="round"
          aria-hidden="true"
        >
          <rect x="9" y="9" width="13" height="13" rx="2" ry="2" />
          <path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1" />
        </svg>
        <svg
          v-else
          viewBox="0 0 24 24"
          width="11"
          height="11"
          fill="none"
          stroke="currentColor"
          stroke-width="2.2"
          stroke-linecap="round"
          stroke-linejoin="round"
          aria-hidden="true"
        >
          <polyline points="20 6 9 17 4 12" />
        </svg>
        <span>{{ copied ? t("common.copied") : t("balance.copyBillingUrl") }}</span>
      </button>
    </div>
  </div>
</template>

<style scoped>
.balance-tip {
  position: absolute;
  bottom: calc(100% + 8px);
  right: 0;
  z-index: 120;
  width: 236px;
  padding: 12px 13px 10px;
  background: var(--surface-strong);
  border: 1px solid color-mix(in srgb, var(--text-muted) 20%, transparent);
  border-radius: var(--radius-lg);
  box-shadow: var(--shadow-lg);
  color: var(--text-main);
  font-family: var(--font-sans, inherit);
  font-size: 0.7rem;
  font-style: normal;
  line-height: 1.45;
  user-select: none;
  display: flex;
  flex-direction: column;
  gap: 9px;
  animation: balanceTipIn var(--transition-fast);
}

@keyframes balanceTipIn {
  from { opacity: 0; }
  to { opacity: 1; }
}

/* 透明桥接块，覆盖浮层与遥测条之间的 8px 间隙，防止移向浮层内按钮时触发 mouseleave */
.balance-tip::after {
  content: "";
  position: absolute;
  left: 0;
  right: 0;
  top: 100%;
  height: 8px;
}

.balance-tip-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
}

.balance-tip-brand {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
}

.balance-tip-provider {
  font-size: 0.72rem;
  font-weight: 600;
  color: var(--text-main);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.balance-tip-head-right {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  flex-shrink: 0;
}

.balance-tip-status {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  font-size: 0.65rem;
  font-weight: 500;
  white-space: nowrap;
}

.balance-status-dot {
  width: 5px;
  height: 5px;
  border-radius: 50%;
  background: currentColor;
  flex-shrink: 0;
}

.balance-tip-status.is-normal {
  color: var(--accent-green);
}

.balance-tip-status.is-low {
  color: var(--text-warning);
}

.balance-tip-status.is-depleted,
.balance-tip-status.is-error {
  color: var(--accent-red);
}

.balance-icon-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 22px;
  height: 22px;
  padding: 0;
  border: none;
  border-radius: 6px;
  background: transparent;
  color: var(--text-muted);
  cursor: pointer;
  transition: background var(--transition-fast), color var(--transition-fast);
}

.balance-icon-btn:hover:not(:disabled) {
  background: var(--surface-1);
  color: var(--text-main);
}

.balance-icon-btn:disabled {
  opacity: 0.5;
  cursor: not-allowed;
}

.balance-refresh-svg.spinning {
  animation: balanceTipSpin 0.85s linear infinite;
}

@keyframes balanceTipSpin {
  from { transform: rotate(0deg); }
  to { transform: rotate(360deg); }
}

.balance-tip-hero {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: 10px;
  padding: 2px 0;
}

.balance-tip-hero-label {
  font-size: 0.68rem;
  color: var(--text-muted);
}

.balance-tip-hero-value {
  font-variant-numeric: tabular-nums;
  font-size: 1.24rem;
  line-height: 1.15;
  font-weight: 600;
  letter-spacing: -0.02em;
  color: var(--text-main);
}

.balance-tip.level-normal .balance-tip-hero-value {
  color: var(--accent-green);
}

.balance-tip.level-low .balance-tip-hero-value {
  color: var(--text-warning);
}

.balance-tip.level-depleted .balance-tip-hero-value {
  color: var(--accent-red);
}

.balance-tip-list,
.balance-tip-extra {
  display: flex;
  flex-direction: column;
  gap: 4px;
  padding-top: 8px;
  border-top: 1px solid color-mix(in srgb, var(--text-muted) 14%, transparent);
}

.balance-tip-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  font-size: 0.68rem;
}

.balance-tip-row-label {
  color: var(--text-muted);
}

.balance-tip-row-value {
  font-variant-numeric: tabular-nums;
  font-weight: 500;
  color: var(--text-soft);
}

.balance-tip-error {
  font-size: 0.7rem;
  color: var(--accent-red);
  line-height: 1.45;
  white-space: normal;
}

.balance-tip-footer {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  padding-top: 7px;
  border-top: 1px solid color-mix(in srgb, var(--text-muted) 14%, transparent);
}

.balance-tip-updated {
  font-size: 0.64rem;
  color: var(--text-faint);
  white-space: nowrap;
}

.balance-tip-link {
  display: inline-flex;
  align-items: center;
  gap: 4px;
  border: none;
  background: transparent;
  padding: 2px 4px;
  border-radius: 5px;
  color: var(--text-muted);
  font-family: inherit;
  font-size: 0.65rem;
  font-weight: 500;
  cursor: pointer;
  white-space: nowrap;
  transition: background var(--transition-fast), color var(--transition-fast);
}

.balance-tip-link:hover {
  background: var(--surface-1);
  color: var(--text-main);
}
</style>
