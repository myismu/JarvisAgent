<!--
# UpdatePrompt.vue — 更新详情弹窗与安装确认

两个按需出现的弹层（均不再自动弹出，也不阻塞下载）：
1. 详情弹窗：展示新版本号、更新说明与当前阶段进度，可随时关闭，进度继续显示在顶部横幅；
2. 安装确认：点「安装并重启」后，如果当前会话正在执行，先提示重启会中断任务，由用户确认。

状态来自 useUpdater 单例，与顶部横幅、设置-关于页共享。

## Constraints
- 安装入口统一走 updater.requestInstall（横幅、本弹窗、关于页共用），避免绕过运行中任务的确认
- 安装完成会重启应用，由用户明确点击触发，不自动安装
-->
<script setup lang="ts">
import { computed } from 'vue';
import { useI18n } from 'vue-i18n';
import { useUpdater } from '../../composables/useUpdater';
import ConfirmModal from './ConfirmModal.vue';

const { t } = useI18n();
const updater = useUpdater();

const progressText = computed(() =>
  updater.progress.value >= 0
    ? t('settings.about.downloading', { percent: updater.progress.value })
    : t('settings.about.downloadingUnknown'),
);

const pending = computed(() => updater.update.value);
const availableText = computed(() =>
  t('settings.about.available', {
    version: pending.value?.version ?? '',
    current: updater.currentVersion.value || '?',
  }),
);
const notesText = computed(() => pending.value?.body || t('settings.about.noNotes'));
const phase = computed(() => updater.phase.value);
const showProgress = computed(() => phase.value === 'downloading' || phase.value === 'ready');

</script>

<template>
  <Teleport to="body">
    <div v-if="updater.modalVisible.value && pending" class="update-overlay" @click.self="updater.closeModal">
      <div class="update-modal">
        <h3>{{ t('settings.about.updateFoundTitle') }}</h3>
        <p class="update-subtitle">{{ availableText }}</p>

        <div class="update-notes">
          <div class="notes-title">{{ t('settings.about.notes') }}</div>
          <pre class="notes-body">{{ notesText }}</pre>
        </div>

        <div v-if="showProgress" class="update-progress">
          <div class="progress-track">
            <div
              class="progress-fill"
              :style="{ width: `${updater.progress.value < 0 ? 12 : updater.progress.value}%` }"
            />
          </div>
          <span class="progress-label">
            {{ phase === 'ready' ? t('update.readyHint') : progressText }}
          </span>
        </div>

        <div v-if="updater.error.value && updater.error.value !== 'dev'" class="update-error">
          {{ t('settings.about.updateError', { error: updater.error.value }) }}
        </div>

        <div class="update-actions">
          <!-- 关闭详情不影响后台下载，所以任何阶段都允许关闭 -->
          <button class="btn-ghost" @click="updater.closeModal">{{ t('update.close') }}</button>
          <button
            v-if="phase === 'available'"
            class="btn-ghost"
            @click="updater.skipVersion"
          >
            {{ t('update.banner.skip') }}
          </button>
          <button v-if="phase === 'available'" class="btn-primary" @click="updater.download">
            {{ t('update.banner.download') }}
          </button>
          <button v-else-if="phase === 'downloading'" class="btn-primary" disabled>
            {{ progressText }}
          </button>
          <button
            v-else-if="phase === 'ready'"
            class="btn-primary"
            @click="updater.requestInstall"
          >
            {{ t('update.banner.install') }}
          </button>
          <button v-else-if="phase === 'installing'" class="btn-primary" disabled>
            {{ t('update.banner.installing') }}
          </button>
        </div>
      </div>
    </div>
  </Teleport>

  <ConfirmModal
    :open="updater.installConfirmOpen.value"
    :title="t('update.confirm.title')"
    :message="t('update.confirm.message')"
    :confirm-text="t('update.banner.install')"
    :cancel-text="t('settings.actions.cancel')"
    @cancel="updater.cancelInstallConfirm"
    @confirm="updater.confirmInstall"
  />
</template>

<style scoped>
.update-overlay {
  position: fixed;
  inset: 0;
  z-index: 1200;
  display: flex;
  align-items: center;
  justify-content: center;
  background: rgba(0, 0, 0, 0.45);
}

.update-modal {
  width: min(520px, calc(100vw - 48px));
  padding: 22px 24px 18px;
  border-radius: var(--radius-lg);
  border: 1px solid var(--glass-border);
  background: var(--bg-panel, var(--glass-bg));
  color: var(--text-main);
  box-shadow: 0 18px 60px rgba(0, 0, 0, 0.35);
}

.update-modal h3 {
  margin: 0 0 6px;
  font-size: 16px;
  font-weight: var(--fw-semibold);
}

.update-subtitle {
  margin: 0 0 14px;
  font-size: 13px;
  color: var(--text-soft);
}

.update-notes {
  border: 1px solid var(--glass-border-subtle);
  border-radius: var(--radius-md);
  background: var(--glass-bg-light);
  padding: 10px 12px;
  margin-bottom: 14px;
}

.notes-title {
  font-size: 12px;
  color: var(--text-muted);
  margin-bottom: 6px;
}

.notes-body {
  margin: 0;
  max-height: 220px;
  overflow: auto;
  white-space: pre-wrap;
  word-break: break-word;
  font-family: var(--font-mono);
  font-size: 12px;
  line-height: 1.55;
  color: var(--text-soft);
}

.update-progress {
  margin-bottom: 12px;
}

.progress-track {
  height: 6px;
  border-radius: 999px;
  background: var(--toggle-track-inactive, rgba(127, 127, 127, 0.25));
  overflow: hidden;
}

.progress-fill {
  height: 100%;
  border-radius: 999px;
  background: var(--accent-blue);
  transition: width var(--transition-fast);
}

.progress-label {
  display: inline-block;
  margin-top: 6px;
  font-size: 12px;
  color: var(--text-muted);
}

.update-error {
  margin-bottom: 12px;
  font-size: 12px;
  color: var(--text-warning);
  word-break: break-word;
}

.update-actions {
  display: flex;
  justify-content: flex-end;
  gap: 10px;
}

.btn-primary,
.btn-ghost {
  padding: 7px 16px;
  border-radius: var(--radius-md);
  border: 1px solid var(--glass-border);
  font-size: 13px;
  cursor: pointer;
  transition: border-color var(--transition-fast), opacity var(--transition-fast);
}

.btn-primary {
  background: var(--accent-blue);
  border-color: var(--accent-blue);
  color: #fff;
}

.btn-ghost {
  background: transparent;
  color: var(--text-soft);
}

.btn-primary:disabled,
.btn-ghost:disabled {
  opacity: 0.55;
  cursor: default;
}
</style>
