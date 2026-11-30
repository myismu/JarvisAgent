<!--
# UpdateBanner.vue — 标题栏下方的更新提示细横幅

按更新阶段显示不同内容，下载在后台进行，不遮挡也不阻塞任何操作：
- available：发现新版本 → 「下载」「查看详情」「忽略本次」「跳过此版本」
- downloading：细进度条 + 百分比 → 「查看详情」
- ready：已下载可安装 → 「安装并重启」「稍后」
- installing：安装中提示
下载/安装失败时在同一条横幅显示错误摘要，按钮即为重试。
没有更新、或被用户忽略时整条不渲染，不占布局空间。

## Constraints
- 状态全部来自 useUpdater 单例；「安装并重启」走 updater.requestInstall，
  会话运行中的确认弹窗由 UpdatePrompt 渲染，这里不直接安装
-->
<script setup lang="ts">
import { computed } from 'vue';
import { useI18n } from 'vue-i18n';
import { useUpdater } from '../../composables/useUpdater';

const { t } = useI18n();
const updater = useUpdater();

const version = computed(() => updater.update.value?.version ?? '');
const phase = computed(() => updater.phase.value);
const hasError = computed(() => !!updater.error.value && updater.error.value !== 'dev');

const progressText = computed(() =>
  updater.progress.value >= 0
    ? t('settings.about.downloading', { percent: updater.progress.value })
    : t('settings.about.downloadingUnknown'),
);

const barWidth = computed(() => (updater.progress.value < 0 ? 12 : updater.progress.value));
</script>

<template>
  <div v-if="updater.bannerVisible.value" class="update-banner" role="status">
    <span class="banner-dot" aria-hidden="true" />

    <!-- 文案区 -->
    <span v-if="hasError" class="banner-text banner-error">
      {{ t('settings.about.updateError', { error: updater.error.value }) }}
    </span>
    <span v-else-if="phase === 'available'" class="banner-text">
      {{ t('update.banner.available', { version }) }}
    </span>
    <template v-else-if="phase === 'downloading'">
      <span class="banner-text">{{ t('update.banner.downloading', { version }) }}</span>
      <span class="banner-track"><span class="banner-fill" :style="{ width: `${barWidth}%` }" /></span>
      <span class="banner-percent">{{ progressText }}</span>
    </template>
    <span v-else-if="phase === 'ready'" class="banner-text">
      {{ t('update.banner.ready', { version }) }}
    </span>
    <span v-else-if="phase === 'installing'" class="banner-text">
      {{ t('update.banner.installing') }}
    </span>

    <span class="banner-spacer" />

    <!-- 操作区 -->
    <template v-if="phase === 'available'">
      <button class="banner-btn primary" @click="updater.download">
        {{ hasError ? t('update.banner.retry') : t('update.banner.download') }}
      </button>
      <button class="banner-btn" @click="updater.showModal">{{ t('update.banner.details') }}</button>
      <button class="banner-btn ghost" @click="updater.dismiss">{{ t('update.banner.dismiss') }}</button>
      <button class="banner-btn ghost" @click="updater.skipVersion">{{ t('update.banner.skip') }}</button>
    </template>
    <template v-else-if="phase === 'downloading'">
      <button class="banner-btn" @click="updater.showModal">{{ t('update.banner.details') }}</button>
    </template>
    <template v-else-if="phase === 'ready'">
      <button class="banner-btn primary" @click="updater.requestInstall">
        {{ hasError ? t('update.banner.retry') : t('update.banner.install') }}
      </button>
      <button class="banner-btn" @click="updater.showModal">{{ t('update.banner.details') }}</button>
      <button class="banner-btn ghost" @click="updater.dismiss">{{ t('update.banner.later') }}</button>
    </template>
  </div>
</template>

<style scoped>
.update-banner {
  flex-shrink: 0;
  display: flex;
  align-items: center;
  gap: 10px;
  min-height: 32px;
  padding: 4px 14px;
  border-bottom: 1px solid var(--glass-border-subtle);
  background: var(--glass-bg-light);
  color: var(--text-soft);
  font-size: 12px;
}

.banner-dot {
  flex-shrink: 0;
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: var(--accent-blue);
}

.banner-text {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--text-main);
}

.banner-error {
  color: var(--text-warning);
}

.banner-track {
  flex: 0 1 180px;
  min-width: 80px;
  height: 4px;
  border-radius: 999px;
  background: var(--toggle-track-inactive, rgba(127, 127, 127, 0.25));
  overflow: hidden;
}

.banner-fill {
  display: block;
  height: 100%;
  border-radius: 999px;
  background: var(--accent-blue);
  transition: width var(--transition-fast);
}

.banner-percent {
  flex-shrink: 0;
  color: var(--text-muted);
}

.banner-spacer {
  flex: 1;
}

.banner-btn {
  flex-shrink: 0;
  height: 22px;
  padding: 0 10px;
  border-radius: var(--radius-md);
  border: 1px solid var(--glass-border);
  background: transparent;
  color: var(--text-main);
  font-size: 12px;
  cursor: pointer;
  transition: border-color var(--transition-fast), background var(--transition-fast);
}

.banner-btn:hover {
  border-color: var(--border-strong);
  background: var(--surface-1);
}

.banner-btn.primary {
  background: var(--accent-blue);
  border-color: var(--accent-blue);
  color: #fff;
}

.banner-btn.ghost {
  border-color: transparent;
  color: var(--text-muted);
}
</style>
