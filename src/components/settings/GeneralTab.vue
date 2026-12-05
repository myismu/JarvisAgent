<!--
# GeneralTab.vue — 常规设置页签

从 SettingsPanel.vue 拆出的独立页签组件（与 AppearanceTab / PromptsTab / ToolsPanel 对齐）。
顶部常驻语言切换，其余设置按使用频率收敛为 6 个可折叠分组卡片（默认仅展开「Agent 交互」），
折叠态在标题右侧展示当前配置摘要，各配置项保持即时生效（Shell 配置需点击保存并重启生效）。

## Key Exports
- `GeneralTab`: 常规设置页签组件（props: `visible`, `actionLoading`; emits: `reset-windows`）

## Dependencies
- Internal: `./SettingSectionCard.vue`, `../../composables/usePreferences`, `../../composables/useNotificationSound`, `../../api`
- External: `vue-i18n`
-->
<template>
  <div class="general-tab-content">
    <!-- 顶部基础项：语言切换高频且仅 1 项，保留为紧凑单行卡片，无需折叠 -->
    <div class="setting-card setting-card-compact">
      <div class="setting-item">
        <label>{{ t('settings.general.language') }}</label>
        <div class="custom-select" :class="{ open: langMenuOpen }">
          <button type="button" class="custom-select-trigger" @click="langMenuOpen = !langMenuOpen">
            <span>{{ localeOptions[appLocale] }}</span>
            <svg viewBox="0 0 24 24" width="14" height="14" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round"><polyline points="6 9 12 15 18 9"></polyline></svg>
          </button>
          <div v-if="langMenuOpen" class="custom-select-menu">
            <div
              v-for="(label, value) in localeOptions"
              :key="value"
              class="custom-select-option"
              :class="{ active: appLocale === value }"
              @click="setAppLocale(value); langMenuOpen = false"
            >{{ label }}</div>
          </div>
        </div>
      </div>
    </div>

    <!-- 分组 1：Agent 交互（默认展开） -->
    <SettingSectionCard
      v-model:expanded="expandedSections.agent"
      section-id="agent"
      :title="t('settings.general.agentInteraction')"
      :summary="agentSummary"
    >
      <div class="setting-item">
        <label>{{ t('settings.general.audience') }}</label>
        <div class="display-mode-toggle">
          <button
            type="button"
            class="display-mode-btn"
            :class="{ active: agentAudience === 'user' }"
            @click="setAgentAudience('user')"
          >{{ t('settings.general.normal') }}</button>
          <button
            type="button"
            class="display-mode-btn"
            :class="{ active: agentAudience === 'developer' }"
            @click="setAgentAudience('developer')"
          >{{ t('settings.general.developer') }}</button>
        </div>
        <div class="setting-desc">{{ t('settings.general.audienceDesc') }}</div>
      </div>

      <div class="setting-item">
        <label>{{ t('settings.general.workMode') }}</label>
        <div class="display-mode-toggle">
          <button
            type="button"
            class="display-mode-btn"
            :class="{ active: agentWorkMode === 'edit' }"
            :title="t('settings.general.editDescShort')"
            @click="setAgentWorkMode('edit')"
          >{{ t('settings.general.edit') }}</button>
          <button
            type="button"
            class="display-mode-btn"
            :class="{ active: agentWorkMode === 'plan' }"
            :title="t('settings.general.planDescShort')"
            @click="setAgentWorkMode('plan')"
          >{{ t('settings.general.plan') }}</button>
        </div>
        <div class="setting-desc">{{ t('settings.general.workModeDesc') }}</div>
      </div>

      <div class="setting-item">
        <label>{{ t('settings.general.approvalMode') }}</label>
        <div class="display-mode-toggle">
          <button
            type="button"
            class="display-mode-btn"
            :class="{ active: agentApprovalMode === 'request_approval' }"
            :title="t('settings.general.request_approvalDescShort')"
            @click="setAgentApprovalMode('request_approval')"
          >{{ t('settings.general.request_approval') }}</button>
          <button
            type="button"
            class="display-mode-btn"
            :class="{ active: agentApprovalMode === 'auto_approve' }"
            :title="t('settings.general.auto_approveDescShort')"
            @click="setAgentApprovalMode('auto_approve')"
          >{{ t('settings.general.auto_approve') }}</button>
        </div>
        <div class="setting-desc">{{ t('settings.general.approvalModeDesc') }}</div>
      </div>

      <!--
        深度思考默认档位：与工作模式/权限档位并列的设置默认值（UiPreferences）。
        只决定新建会话首次发消息时固化的初始值，不会回溯影响已有会话。
      -->
      <div class="setting-item">
        <label>{{ t('settings.general.thinkingDefault') }}</label>
        <div class="display-mode-toggle">
          <button
            type="button"
            class="display-mode-btn"
            :class="{ active: thinkingDefault === 'follow_global' }"
            :title="t('settings.general.thinkingFollowGlobalTooltip')"
            @click="setThinkingDefault('follow_global')"
          >{{ t('settings.general.thinkingFollowGlobal') }}</button>
          <button
            type="button"
            class="display-mode-btn"
            :class="{ active: thinkingDefault === 'on' }"
            @click="setThinkingDefault('on')"
          >{{ t('settings.general.thinkingOn') }}</button>
          <button
            type="button"
            class="display-mode-btn"
            :class="{ active: thinkingDefault === 'off' }"
            @click="setThinkingDefault('off')"
          >{{ t('settings.general.thinkingOff') }}</button>
        </div>
        <div class="setting-desc">{{ t('settings.general.thinkingDefaultDesc') }}</div>
      </div>

      <div class="setting-item">
        <label>{{ t('settings.general.reflectionMode') }}</label>
        <div class="custom-select" :class="{ open: reflectionMenuOpen }">
          <button
            type="button"
            class="custom-select-trigger"
            :title="t('settings.general.reflectionModeTooltip')"
            @click="reflectionMenuOpen = !reflectionMenuOpen"
          >
            <span>{{ reflectionModeLabel }}</span>
            <svg viewBox="0 0 24 24" width="14" height="14" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round"><polyline points="6 9 12 15 18 9"></polyline></svg>
          </button>
          <div v-if="reflectionMenuOpen" class="custom-select-menu">
            <div
              class="custom-select-option"
              :class="{ active: reflectionMode === 'smart' }"
              @click="setReflectionMode('smart'); reflectionMenuOpen = false"
            >{{ t('settings.general.reflectionSmart') }}</div>
            <div
              class="custom-select-option"
              :class="{ active: reflectionMode === 'always' }"
              @click="setReflectionMode('always'); reflectionMenuOpen = false"
            >{{ t('settings.general.reflectionAlways') }}</div>
            <div
              class="custom-select-option"
              :class="{ active: reflectionMode === 'off' }"
              @click="setReflectionMode('off'); reflectionMenuOpen = false"
            >{{ t('settings.general.reflectionOff') }}</div>
          </div>
        </div>
        <div class="setting-desc">{{ t(`settings.general.reflection${reflectionMode === 'always' ? 'Always' : reflectionMode === 'off' ? 'Off' : 'Smart'}Desc`) }}</div>
      </div>

      <div class="setting-item">
        <label>{{ t('settings.general.expandExecutionWhileRunning') }}</label>
        <label class="toggle-switch">
          <input
            type="checkbox"
            :checked="expandExecutionWhileRunning"
            @change="setExpandExecutionWhileRunning(($event.target as HTMLInputElement).checked)"
          />
          <span class="toggle-slider"></span>
        </label>
        <div class="setting-desc">{{ t('settings.general.expandExecutionWhileRunningDesc') }}</div>
      </div>
    </SettingSectionCard>

    <!-- 分组 1.5：Agent 执行上限（默认折叠，标题右侧显示当前主/子代理上限摘要） -->
    <SettingSectionCard
      v-model:expanded="expandedSections.loopLimits"
      section-id="loopLimits"
      :title="t('settings.general.agentLoopLimits')"
      :summary="loopLimitsSummary"
    >
      <div class="setting-item">
        <label>{{ t('settings.general.mainLoopConfirmLimit') }}</label>
        <div class="loop-limit-input-row">
          <input
            type="number"
            class="loop-limit-input"
            :min="AGENT_LOOP_LIMIT_BOUNDS.confirmMin"
            :max="AGENT_LOOP_LIMIT_BOUNDS.confirmMax"
            step="5"
            :value="mainLoopConfirmLimit"
            @change="onMainLoopConfirmLimitChange"
          />
          <span class="loop-limit-unit">{{ t('settings.general.loopUnitTurns') }}</span>
        </div>
        <div class="setting-desc">{{ t('settings.general.mainLoopConfirmLimitDesc') }}</div>
      </div>

      <div class="setting-item">
        <label>{{ t('settings.general.mainLoopAbsoluteLimit') }}</label>
        <div class="loop-limit-input-row">
          <input
            type="number"
            class="loop-limit-input"
            :min="Math.max(AGENT_LOOP_LIMIT_BOUNDS.absoluteMin, mainLoopConfirmLimit)"
            :max="AGENT_LOOP_LIMIT_BOUNDS.absoluteMax"
            step="10"
            :value="mainLoopAbsoluteLimit"
            @change="onMainLoopAbsoluteLimitChange"
          />
          <span class="loop-limit-unit">{{ t('settings.general.loopUnitTurns') }}</span>
        </div>
        <div class="setting-desc">{{ t('settings.general.mainLoopAbsoluteLimitDesc') }}</div>
      </div>

      <div class="setting-item">
        <label>{{ t('settings.general.mainLoopConsecutiveFailLimit') }}</label>
        <div class="loop-limit-input-row">
          <input
            type="number"
            class="loop-limit-input"
            min="0"
            :max="AGENT_LOOP_LIMIT_BOUNDS.consecutiveFailMax"
            step="1"
            :value="mainLoopConsecutiveFailLimit"
            @change="onMainLoopConsecutiveFailLimitChange"
          />
          <span class="loop-limit-unit">{{ t('settings.general.loopUnitTurns') }}</span>
        </div>
        <div class="setting-desc">{{ t('settings.general.mainLoopConsecutiveFailLimitDesc') }}</div>
      </div>

      <div class="setting-item">
        <label>{{ t('settings.general.subagentMaxLoops') }}</label>
        <div class="loop-limit-input-row">
          <input
            type="number"
            class="loop-limit-input"
            :min="AGENT_LOOP_LIMIT_BOUNDS.subagentMin"
            :max="AGENT_LOOP_LIMIT_BOUNDS.subagentMax"
            step="5"
            :value="subagentMaxLoops"
            @change="onSubagentMaxLoopsChange"
          />
          <span class="loop-limit-unit">{{ t('settings.general.loopUnitTurns') }}</span>
        </div>
        <div class="setting-desc">{{ t('settings.general.subagentMaxLoopsDesc') }}</div>
      </div>

      <div class="setting-item">
        <button
          type="button"
          class="sound-preview-btn loop-limit-reset-btn"
          @click="resetAgentLoopLimits"
        >{{ t('settings.general.resetLoopLimits') }}</button>
      </div>
    </SettingSectionCard>

    <!-- 分组 2：对话与消息（默认折叠） -->
    <SettingSectionCard
      v-model:expanded="expandedSections.conversation"
      section-id="conversation"
      :title="t('settings.general.conversation')"
      :summary="conversationSummary"
    >
      <div class="setting-item">
        <label>{{ t('settings.general.autoScroll') }}</label>
        <label class="toggle-switch">
          <input
            type="checkbox"
            :checked="autoScroll"
            @change="setAutoScroll(($event.target as HTMLInputElement).checked)"
          />
          <span class="toggle-slider"></span>
        </label>
      </div>

      <!-- 平台余额查询全局总开关：控制所有预设的余额网络请求与输入栏遥测条显示 -->
      <div class="setting-item">
        <label>{{ t('settings.general.showProviderBalance') }}</label>
        <label class="toggle-switch">
          <input
            type="checkbox"
            :checked="showProviderBalance"
            @change="setShowProviderBalance(($event.target as HTMLInputElement).checked)"
          />
          <span class="toggle-slider"></span>
        </label>
        <div class="setting-desc">{{ t('settings.general.showProviderBalanceDesc') }}</div>
      </div>

      <!-- 图片压缩档位：全局偏好（UiPreferences），所有模型预设共用 -->
      <div class="setting-item">
        <label>{{ t('settings.general.imageCompressTier') }}</label>
        <div class="display-mode-toggle">
          <button
            v-for="tier in imageCompressTiers"
            :key="tier.value"
            type="button"
            class="display-mode-btn"
            :class="{ active: imageCompressTier === tier.value }"
            :title="t(tier.tooltip)"
            @click="setImageCompressTier(tier.value)"
          >{{ t(tier.label) }}</button>
        </div>
        <div class="setting-desc">{{ t(`settings.general.imageCompressTier${imageCompressTier === 'eco' ? 'Eco' : imageCompressTier === 'hd' ? 'Hd' : 'Standard'}Desc`) }}</div>
      </div>
    </SettingSectionCard>

    <!-- 分组 3：通知与提示音（默认折叠） -->
    <SettingSectionCard
      v-model:expanded="expandedSections.notification"
      section-id="notification"
      :title="t('settings.general.notificationTitle')"
      :summary="notificationSummary"
    >
      <div class="setting-item">
        <label>{{ t('settings.general.notificationSoundMode') }}</label>
        <div class="display-mode-toggle">
          <button
            type="button"
            class="display-mode-btn"
            :class="{ active: notificationSoundMode === 'when_unfocused' }"
            @click="setNotificationSoundMode('when_unfocused')"
          >{{ t('settings.general.notificationModeUnfocused') }}</button>
          <button
            type="button"
            class="display-mode-btn"
            :class="{ active: notificationSoundMode === 'always' }"
            @click="setNotificationSoundMode('always')"
          >{{ t('settings.general.notificationModeAlways') }}</button>
          <button
            type="button"
            class="display-mode-btn"
            :class="{ active: notificationSoundMode === 'off' }"
            @click="setNotificationSoundMode('off')"
          >{{ t('settings.general.notificationModeOff') }}</button>
        </div>
        <div class="setting-desc">{{ t('settings.general.notificationSoundModeDesc') }}</div>
      </div>

      <div v-if="notificationSoundMode !== 'off'" class="setting-item">
        <label>{{ t('settings.general.notificationSoundPreset') }}</label>
        <div class="display-mode-toggle">
          <button
            type="button"
            class="display-mode-btn"
            :class="{ active: notificationSoundPreset === 'chime' }"
            @click="selectNotificationSoundPreset('chime')"
          >{{ t('settings.general.notificationPresetChime') }}</button>
          <button
            type="button"
            class="display-mode-btn"
            :class="{ active: notificationSoundPreset === 'marimba' }"
            @click="selectNotificationSoundPreset('marimba')"
          >{{ t('settings.general.notificationPresetMarimba') }}</button>
          <button
            type="button"
            class="display-mode-btn"
            :class="{ active: notificationSoundPreset === 'drop' }"
            @click="selectNotificationSoundPreset('drop')"
          >{{ t('settings.general.notificationPresetDrop') }}</button>
        </div>
      </div>

      <div v-if="notificationSoundMode !== 'off'" class="setting-item">
        <label>{{ t('settings.general.notificationSoundVolume') }}</label>
        <div class="sound-volume-row">
          <input
            type="range"
            min="0"
            max="100"
            step="5"
            class="sound-volume-slider"
            :value="notificationSoundVolume"
            :aria-label="t('settings.general.notificationSoundVolume')"
            @input="setNotificationSoundVolume(Number(($event.target as HTMLInputElement).value))"
          />
          <span class="sound-volume-value">{{ notificationSoundVolume }}%</span>
          <button
            type="button"
            class="sound-preview-btn"
            @click="handlePreviewSound('complete')"
          >{{ t('settings.general.notificationTestComplete') }}</button>
          <button
            type="button"
            class="sound-preview-btn"
            @click="handlePreviewSound('attention')"
          >{{ t('settings.general.notificationTestAttention') }}</button>
        </div>
      </div>

      <div class="setting-item">
        <label>{{ t('settings.general.notificationTaskbarFlash') }}</label>
        <label class="toggle-switch">
          <input
            type="checkbox"
            :checked="notificationTaskbarFlash"
            @change="setNotificationTaskbarFlash(($event.target as HTMLInputElement).checked)"
          />
          <span class="toggle-slider"></span>
        </label>
        <div class="setting-desc">{{ t('settings.general.notificationTaskbarFlashDesc') }}</div>
      </div>
    </SettingSectionCard>

    <!-- 分组 4：运行环境与数据（合并 Shell 执行环境与崩溃保护，默认折叠） -->
    <SettingSectionCard
      v-model:expanded="expandedSections.runtime"
      section-id="runtime"
      :title="t('settings.general.runtimeAndData')"
      :summary="runtimeSummary"
    >
      <!-- Shell 探测仅在应用启动时做一次，此处读取启动期缓存 -->
      <template v-if="shell">
        <div v-if="!shell.platformSupported" class="setting-item">
          <label>{{ t('settings.general.shellMode') }}</label>
          <div class="setting-desc">{{ t('settings.general.shellUnsupported') }}</div>
        </div>
        <template v-else>
          <div class="setting-item">
            <label>{{ t('settings.general.shellMode') }}</label>
            <select v-model="shellMode">
              <option value="auto">{{ t('settings.general.shellAuto') }}</option>
              <option value="powershell">{{ t('settings.general.shellPowerShell') }}</option>
            </select>
            <button type="button" class="shell-save-btn" :disabled="shellSaving" @click="saveShell">
              {{ t('settings.general.shellSave') }}
            </button>
            <div class="setting-desc">
              {{ t('settings.general.shellHint') }}
              <span class="shell-restart-note">{{ t('settings.general.shellRestartHint') }}</span>
            </div>
          </div>

          <div v-if="shellMode === 'auto'" class="setting-item">
            <label>{{ t('settings.general.shellPath') }}</label>
            <input v-model="shellPath" type="text" :placeholder="t('settings.general.shellPathPlaceholder')" />
            <div class="setting-desc">
              <template v-if="shell.detectedBashPath">
                {{ t('settings.general.shellDetected', { path: shell.detectedBashPath }) }}
              </template>
              <template v-else>{{ t('settings.general.shellAutoFallback') }}</template>
            </div>
            <p v-if="shell.error" class="shell-error">{{ shell.error }}</p>
          </div>
        </template>
      </template>

      <div class="setting-item">
        <label>{{ t('settings.general.apiRetryPolicy') }}</label>
        <div class="display-mode-toggle">
          <button
            v-for="tier in apiRetryPolicies"
            :key="tier.value"
            type="button"
            class="display-mode-btn"
            :class="{ active: apiRetryPolicy === tier.value }"
            :title="t(tier.tooltip)"
            @click="setApiRetryPolicy(tier.value)"
          >{{ t(tier.label) }}</button>
        </div>
        <div class="setting-desc">{{ apiRetryPolicyDesc }}</div>
      </div>

      <div class="setting-item">
        <label>{{ t('settings.general.crashProtection') }}</label>
        <label class="toggle-switch">
          <input
            type="checkbox"
            :checked="crashProtection"
            @change="setCrashProtection(($event.target as HTMLInputElement).checked)"
          />
          <span class="toggle-slider"></span>
        </label>
        <div class="setting-desc">{{ t('settings.general.crashProtectionDesc') }}</div>
      </div>
    </SettingSectionCard>

    <!-- 分组 5：Git 与大仓库加载（默认折叠） -->
    <SettingSectionCard
      v-model:expanded="expandedSections.git"
      section-id="git"
      :title="t('settings.general.gitPerformance')"
      :summary="gitSummary"
    >
      <div class="setting-item">
        <label>{{ t('settings.general.gitStatusLimit') }}</label>
        <div class="display-mode-toggle">
          <button
            v-for="size in gitStatusLimitPresets"
            :key="size"
            type="button"
            class="display-mode-btn"
            :class="{ active: gitStatusLimit === size }"
            @click="setGitStatusLimit(size)"
          >{{ size }}</button>
        </div>
        <div class="setting-desc">{{ t('settings.general.gitStatusLimitDesc') }}</div>
      </div>

      <div class="setting-item">
        <label>{{ t('settings.general.gitLogPageSize') }}</label>
        <div class="display-mode-toggle">
          <button
            v-for="size in gitLogPageSizePresets"
            :key="size"
            type="button"
            class="display-mode-btn"
            :class="{ active: gitLogPageSize === size }"
            @click="setGitLogPageSize(size)"
          >{{ size }}</button>
        </div>
        <div class="setting-desc">{{ t('settings.general.gitLogPageSizeDesc') }}</div>
      </div>

      <div class="setting-item">
        <label>{{ t('settings.general.githubPageSize') }}</label>
        <div class="display-mode-toggle">
          <button
            v-for="size in githubPageSizePresets"
            :key="size"
            type="button"
            class="display-mode-btn"
            :class="{ active: githubPageSize === size }"
            @click="setGithubPageSize(size)"
          >{{ size }}</button>
        </div>
        <div class="setting-desc">{{ t('settings.general.githubPageSizeDesc') }}</div>
      </div>
    </SettingSectionCard>

    <!-- 分组 6：窗口与布局（默认折叠） -->
    <SettingSectionCard
      v-model:expanded="expandedSections.window"
      section-id="window"
      :title="t('settings.general.windowLayout')"
      :summary="windowSummary"
    >
      <div class="setting-item">
        <label>{{ t('settings.general.agentPanelPosition') }}</label>
        <div class="display-mode-toggle">
          <button
            type="button"
            class="display-mode-btn"
            :class="{ active: agentPanelPosition === 'right' }"
            @click="setAgentPanelPosition('right')"
          >{{ t('settings.general.positionRight') }}</button>
          <button
            type="button"
            class="display-mode-btn"
            :class="{ active: agentPanelPosition === 'left' }"
            @click="setAgentPanelPosition('left')"
          >{{ t('settings.general.positionLeft') }}</button>
        </div>
      </div>

      <div class="setting-item">
        <label>{{ t('settings.general.layoutManagement') }}</label>
        <button type="button" class="window-reset-btn" :disabled="actionLoading" @click="emit('reset-windows')">
          {{ t('settings.general.restoreLayout') }}
        </button>
        <div class="setting-desc">{{ t('settings.general.restoreLayoutDesc') }}</div>
      </div>
    </SettingSectionCard>
  </div>
</template>

<script setup lang="ts">
import { ref, reactive, computed, watch, nextTick, onMounted, onUnmounted } from 'vue'
import { useI18n } from 'vue-i18n'
import SettingSectionCard from './SettingSectionCard.vue'
import { getShellSettings, saveShellSettings } from '../../api'
import {
  AGENT_LOOP_LIMIT_BOUNDS,
  GIT_LOG_PAGE_SIZE_PRESETS,
  GIT_STATUS_LIMIT_PRESETS,
  GITHUB_PAGE_SIZE_PRESETS,
  usePreferences,
  type AgentPanelPosition,
  type ApiRetryPolicy,
  type ImageCompressTier,
  type NotificationSoundMode,
  type NotificationSoundPreset,
} from '../../composables/usePreferences'
import { previewNotificationSound, type NotificationSoundKind } from '../../composables/useNotificationSound'
import { useWindow } from '../../composables/useWindow'
import { showToast } from '../../composables/useToast'
import { extractCommandErrorMessage } from '../../utils/commandError'
import type { AgentUserMode, ShellMode, ShellResolution } from '../../types'
import type { ThinkingDefault } from '../../utils/thinking'

const props = defineProps<{
  visible: boolean
  actionLoading: boolean
}>()

const emit = defineEmits<{
  (e: 'reset-windows'): void
}>()

const { t, locale } = useI18n()
const uiPrefs = usePreferences()
const { notifyMonitorLocaleChanged, repositionMonitorWindowIfOpen } = useWindow()

/**
 * 各折叠分组的展开状态映射表（reactive 相当于带变更通知的状态对象）：
 * 默认仅展开高频的「Agent 交互」，其余低频分组收起，首屏即可浏览全貌。
 */
const expandedSections = reactive({
  agent: true,
  loopLimits: false,
  conversation: false,
  notification: false,
  runtime: false,
  git: false,
  window: false,
})

const agentAudience = uiPrefs.agentAudience
const setAgentAudience = (val: 'user' | 'developer') => uiPrefs.setAgentAudience(val)
const agentWorkMode = uiPrefs.agentWorkMode
const agentApprovalMode = uiPrefs.agentApprovalMode

// 深度思考的设置默认档位（三值）。只影响新建会话，
// 「跟随全局」的解析在后端按模型能力完成，前端不做推导。
const thinkingDefault = uiPrefs.thinkingDefault
const setThinkingDefault = (val: ThinkingDefault) => uiPrefs.setThinkingDefault(val)

/**
 * Shell 执行环境设置：
 * 探测只在应用启动时做一次，后端返回的是启动期缓存；打开设置页时只读一次配置。
 */
const shell = ref<ShellResolution | null>(null)
const shellMode = ref<ShellMode>('auto')
const shellPath = ref('')
const shellSaving = ref(false)

const loadShell = async () => {
  try {
    const res = await getShellSettings()
    shell.value = res
    shellMode.value = res.mode
    shellPath.value = res.gitBashPath ?? ''
  } catch (err) {
    console.error('加载 Shell 设置失败:', err)
  }
}

const saveShell = async () => {
  shellSaving.value = true
  try {
    const res = await saveShellSettings({
      mode: shellMode.value,
      gitBashPath: shellPath.value.trim() || null,
    })
    shell.value = res
    showToast(t('settings.general.shellSaved'))
  } catch (err) {
    console.error('保存 Shell 设置失败:', err)
    showToast(t('settings.general.shellSaveError', { error: extractCommandErrorMessage(err) }), 'error')
  } finally {
    shellSaving.value = false
  }
}

/**
 * 设置页只写默认值，不直接修改已有会话。
 * 会话实际值的落库时机统一在新建会话发消息时处理。
 */
const setAgentWorkMode = (val: AgentUserMode) => {
  uiPrefs.setAgentWorkMode(val)
}

/**
 * 权限档位默认值：请求审批（改动一律问）/ 帮我批准（只问风险操作）。
 * 更松的「完全批准」只能在绑定项目的会话输入栏中临时开启，不作为全局默认。
 */
const setAgentApprovalMode = (val: 'request_approval' | 'auto_approve') => {
  uiPrefs.setAgentApprovalMode(val)
}

// 运行中展开执行过程：只管轮次运行期间的表现，本轮结束后一律收起
const expandExecutionWhileRunning = computed(() => uiPrefs.expandExecutionWhileRunning)
const setExpandExecutionWhileRunning = (val: boolean) => uiPrefs.setExpandExecutionWhileRunning(val)
const autoScroll = computed(() => uiPrefs.autoScroll)
const setAutoScroll = (val: boolean) => uiPrefs.setAutoScroll(val)
const showProviderBalance = computed(() => uiPrefs.showProviderBalance)
const setShowProviderBalance = (val: boolean) => uiPrefs.setShowProviderBalance(val)

// 通知与提示音（默认仅离开 Jarvis 软件界面时发声并同步闪烁任务栏）
const notificationSoundMode = computed(() => uiPrefs.notificationSoundMode)
const setNotificationSoundMode = (val: NotificationSoundMode) => uiPrefs.setNotificationSoundMode(val)
const notificationSoundPreset = computed(() => uiPrefs.notificationSoundPreset)
const selectNotificationSoundPreset = (val: NotificationSoundPreset) => {
  uiPrefs.setNotificationSoundPreset(val)
  void previewNotificationSound('complete', val)
}
const notificationSoundVolume = computed(() => uiPrefs.notificationSoundVolume)
const setNotificationSoundVolume = (val: number) => uiPrefs.setNotificationSoundVolume(val)
const notificationTaskbarFlash = computed(() => uiPrefs.notificationTaskbarFlash)
const setNotificationTaskbarFlash = (val: boolean) => uiPrefs.setNotificationTaskbarFlash(val)
const handlePreviewSound = (kind: NotificationSoundKind) => {
  void previewNotificationSound(kind)
}

// API 网络重试策略（即时写入偏好，后端每次发起请求前实时读取，无需重启）
const apiRetryPolicies: {
  value: ApiRetryPolicy
  label: string
  tooltip: string
}[] = [
  { value: 'fast', label: 'settings.general.apiRetryFast', tooltip: 'settings.general.apiRetryFastDesc' },
  { value: 'persistent', label: 'settings.general.apiRetryPersistent', tooltip: 'settings.general.apiRetryPersistentDesc' },
  { value: 'extended', label: 'settings.general.apiRetryExtended', tooltip: 'settings.general.apiRetryExtendedDesc' },
]
const apiRetryPolicy = computed(() => uiPrefs.apiRetryPolicy)
const mainLoopConfirmLimit = computed(() => uiPrefs.mainLoopConfirmLimit)
const mainLoopAbsoluteLimit = computed(() => uiPrefs.mainLoopAbsoluteLimit)
const mainLoopConsecutiveFailLimit = computed(() => uiPrefs.mainLoopConsecutiveFailLimit)
const subagentMaxLoops = computed(() => uiPrefs.subagentMaxLoops)

// 数字输入框变更后写入并回刷归一化结果，确保用户填入越界值时界面立即回显合法值
const onMainLoopConfirmLimitChange = (e: Event) => {
  const input = e.target as HTMLInputElement
  uiPrefs.setMainLoopConfirmLimit(Number(input.value))
  input.value = String(uiPrefs.mainLoopConfirmLimit)
}
const onMainLoopAbsoluteLimitChange = (e: Event) => {
  const input = e.target as HTMLInputElement
  uiPrefs.setMainLoopAbsoluteLimit(Number(input.value))
  input.value = String(uiPrefs.mainLoopAbsoluteLimit)
}
const onMainLoopConsecutiveFailLimitChange = (e: Event) => {
  const input = e.target as HTMLInputElement
  uiPrefs.setMainLoopConsecutiveFailLimit(Number(input.value))
  input.value = String(uiPrefs.mainLoopConsecutiveFailLimit)
}
const onSubagentMaxLoopsChange = (e: Event) => {
  const input = e.target as HTMLInputElement
  uiPrefs.setSubagentMaxLoops(Number(input.value))
  input.value = String(uiPrefs.subagentMaxLoops)
}
const resetAgentLoopLimits = () => {
  uiPrefs.resetAgentLoopLimits()
}
const setApiRetryPolicy = (val: ApiRetryPolicy) => uiPrefs.setApiRetryPolicy(val)
const apiRetryPolicyLabel = computed(() =>
  t(
    apiRetryPolicy.value === 'fast'
      ? 'settings.general.apiRetryFast'
      : apiRetryPolicy.value === 'extended'
        ? 'settings.general.apiRetryExtended'
        : 'settings.general.apiRetryPersistent',
  ),
)
const apiRetryPolicyDesc = computed(() =>
  t(
    apiRetryPolicy.value === 'fast'
      ? 'settings.general.apiRetryFastDesc'
      : apiRetryPolicy.value === 'extended'
        ? 'settings.general.apiRetryExtendedDesc'
        : 'settings.general.apiRetryPersistentDesc',
  ),
)

// 崩溃保护（实时保存）：纯后端口径开关，前端只负责落到偏好里
const crashProtection = computed(() => uiPrefs.crashProtection)
const setCrashProtection = (val: boolean) => uiPrefs.setCrashProtection(val)
const agentPanelPosition = computed(() => uiPrefs.agentPanelPosition)
const setAgentPanelPosition = (val: AgentPanelPosition) => {
  uiPrefs.setAgentPanelPosition(val)
  // 若独立监控窗口当前已打开，切换左/右偏好后立即重新定位到对应一侧
  void repositionMonitorWindowIfOpen(val)
}
const reflectionMode = computed(() => uiPrefs.reflectionMode)
const setReflectionMode = (val: 'always' | 'smart' | 'off') => uiPrefs.setReflectionMode(val)

const reflectionModeLabel = computed(() =>
  t(
    reflectionMode.value === 'always'
      ? 'settings.general.reflectionAlways'
      : reflectionMode.value === 'off'
        ? 'settings.general.reflectionOff'
        : 'settings.general.reflectionSmart',
  ),
)

/**
 * 图片压缩三档：title 为悬停提示（说明适用场景），下方 setting-desc 展示分辨率与 token 估算。
 */
const imageCompressTiers: {
  value: ImageCompressTier
  label: string
  tooltip: string
}[] = [
  { value: 'eco', label: 'settings.general.imageCompressTierEco', tooltip: 'settings.general.imageCompressTierEcoTooltip' },
  { value: 'standard', label: 'settings.general.imageCompressTierStandard', tooltip: 'settings.general.imageCompressTierStandardTooltip' },
  { value: 'hd', label: 'settings.general.imageCompressTierHd', tooltip: 'settings.general.imageCompressTierHdTooltip' },
]
const imageCompressTier = computed(() => uiPrefs.imageCompressTier)
const setImageCompressTier = (val: ImageCompressTier) => uiPrefs.setImageCompressTier(val)

// Git 与大仓库单批拉取上限（即时落盘，滚动到底自动续载下一批）
const gitStatusLimitPresets = GIT_STATUS_LIMIT_PRESETS
const gitLogPageSizePresets = GIT_LOG_PAGE_SIZE_PRESETS
const githubPageSizePresets = GITHUB_PAGE_SIZE_PRESETS
const gitStatusLimit = computed(() => uiPrefs.gitStatusLimit)
const setGitStatusLimit = (val: number) => uiPrefs.setGitStatusLimit(val)
const gitLogPageSize = computed(() => uiPrefs.gitLogPageSize)
const setGitLogPageSize = (val: number) => uiPrefs.setGitLogPageSize(val)
const githubPageSize = computed(() => uiPrefs.githubPageSize)
const setGithubPageSize = (val: number) => uiPrefs.setGithubPageSize(val)

// 各折叠分组的当前值摘要（computed 会随偏好与语言切换自动重算）
const boolStateLabel = (enabled: boolean) =>
  t(enabled ? 'settings.general.summaryOn' : 'settings.general.summaryOff')

const agentSummary = computed(() => {
  const audienceLabel = t(
    agentAudience.value === 'developer' ? 'settings.general.developer' : 'settings.general.normal',
  )
  const workModeLabel = t(
    agentWorkMode.value === 'plan' ? 'settings.general.plan' : 'settings.general.edit',
  )
  const approvalLabel = t(
    agentApprovalMode.value === 'auto_approve'
      ? 'settings.general.auto_approve'
      : 'settings.general.request_approval',
  )
  return `${audienceLabel} · ${workModeLabel} · ${approvalLabel}`
})

const loopLimitsSummary = computed(() =>
  t('settings.general.summaryLoopLimits', {
    confirm: mainLoopConfirmLimit.value,
    absolute: mainLoopAbsoluteLimit.value,
    subagent: subagentMaxLoops.value,
  }),
)

const conversationSummary = computed(() => {
  const scrollText = t('settings.general.summaryAutoScroll', {
    state: boolStateLabel(autoScroll.value),
  })
  const balanceText = t('settings.general.summaryProviderBalance', {
    state: boolStateLabel(showProviderBalance.value),
  })
  const tierKey =
    imageCompressTier.value === 'eco'
      ? 'settings.general.imageCompressTierEco'
      : imageCompressTier.value === 'hd'
        ? 'settings.general.imageCompressTierHd'
        : 'settings.general.imageCompressTierStandard'
  const tierText = t('settings.general.summaryImageTier', { tier: t(tierKey) })
  return `${scrollText} · ${balanceText} · ${tierText}`
})

const notificationSummary = computed(() => {
  const modeKey =
    notificationSoundMode.value === 'always'
      ? 'settings.general.notificationModeAlways'
      : notificationSoundMode.value === 'off'
        ? 'settings.general.notificationModeOff'
        : 'settings.general.notificationModeUnfocused'
  const modeLabel = t(modeKey)
  if (notificationSoundMode.value === 'off') {
    return modeLabel
  }
  const presetKey =
    notificationSoundPreset.value === 'marimba'
      ? 'settings.general.notificationPresetMarimba'
      : notificationSoundPreset.value === 'drop'
        ? 'settings.general.notificationPresetDrop'
        : 'settings.general.notificationPresetChime'
  return `${modeLabel} · ${t(presetKey)}`
})

const runtimeSummary = computed(() => {
  const parts: string[] = []
  if (shell.value?.platformSupported) {
    const modeLabel = t(
      shellMode.value === 'powershell'
        ? 'settings.general.shellPowerShell'
        : 'settings.general.shellAuto',
    )
    parts.push(t('settings.general.summaryShell', { mode: modeLabel }))
  }
  parts.push(
    t('settings.general.summaryApiRetry', {
      policy: apiRetryPolicyLabel.value,
    }),
  )
  parts.push(
    t('settings.general.summaryCrashProtection', {
      state: boolStateLabel(crashProtection.value),
    }),
  )
  return parts.join(' · ')
})

const gitSummary = computed(() =>
  [
    t('settings.general.summaryGitStatus', { count: gitStatusLimit.value }),
    t('settings.general.summaryGitLog', { count: gitLogPageSize.value }),
    t('settings.general.summaryGithub', { count: githubPageSize.value }),
  ].join(' · '),
)

const windowSummary = computed(() =>
  t('settings.general.summaryMonitorPosition', {
    position: t(
      agentPanelPosition.value === 'left'
        ? 'settings.general.positionLeft'
        : 'settings.general.positionRight',
    ),
  }),
)

const langMenuOpen = ref(false)
const reflectionMenuOpen = ref(false)
const localeOptions: Record<string, string> = { 'zh-CN': '简体中文', 'en-US': 'English' }
const appLocale = uiPrefs.locale
watch(appLocale, (val) => {
  locale.value = val
}, { immediate: true })
const setAppLocale = async (value: string) => {
  uiPrefs.setLocale(value as typeof appLocale.value)
  await notifyMonitorLocaleChanged(appLocale.value)
  await nextTick()
}

// 收起 Agent 交互分组时顺手关闭内部下拉，避免再次展开时菜单仍停留在打开态
watch(
  () => expandedSections.agent,
  (isOpen) => {
    if (!isOpen) reflectionMenuOpen.value = false
  },
)

// 点击自定义下拉外部时自动收起菜单
const onWindowMouseUp = (e: MouseEvent) => {
  if (e.target instanceof HTMLElement && !e.target.closest('.custom-select')) {
    if (langMenuOpen.value) langMenuOpen.value = false
    if (reflectionMenuOpen.value) reflectionMenuOpen.value = false
  }
}

onMounted(() => window.addEventListener('mouseup', onWindowMouseUp))
onUnmounted(() => window.removeEventListener('mouseup', onWindowMouseUp))

// 打开设置页时读取一次 Shell 配置。后端只返回启动期缓存，不会触发探测。
watch(
  () => props.visible,
  (open) => {
    if (open) void loadShell()
  },
  { immediate: true },
)
</script>

<style scoped>
.general-tab-content {
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.setting-card {
  background: var(--bg-panel);
  border: 1px solid var(--glass-border-subtle);
  border-radius: var(--radius-lg);
  padding: 6px 16px;
  box-shadow: 0 1px 2px rgba(0, 0, 0, 0.02);
}

.setting-card-compact {
  padding: 2px 16px;
}

.setting-item {
  display: flex;
  flex-direction: row;
  flex-wrap: wrap;
  align-items: center;
  column-gap: 20px;
  row-gap: 4px;
  margin-bottom: 0;
  padding: 11px 2px;
  border-bottom: 1px solid var(--glass-border-subtle);
}

.setting-item:last-child {
  margin-bottom: 0;
  border-bottom: none;
}

.setting-item label {
  flex: 1 1 auto;
  min-width: 0;
  font-size: 0.8667rem;
  font-weight: 500;
  color: var(--text-main);
}

.setting-item .setting-desc {
  flex-basis: 100%;
  order: 99;
}

.setting-desc {
  font-size: 0.78rem;
  color: var(--text-muted);
  line-height: 1.45;
}

/* Shell 执行环境：保存按钮与缓存提示 */
.shell-save-btn {
  flex: 0 0 auto;
  height: 32px;
  padding: 0 14px;
  border-radius: 8px;
  border: 1px solid var(--glass-border);
  background: var(--glass-bg-light);
  color: var(--text-main);
  font-size: 0.8rem;
  cursor: pointer;
  transition: border-color var(--transition-fast);
}
.shell-save-btn:hover:not(:disabled) {
  border-color: var(--accent-blue);
}
.shell-save-btn:disabled {
  opacity: 0.6;
  cursor: default;
}
.shell-restart-note {
  margin-left: 4px;
  color: var(--text-faint);
}
.shell-error {
  flex-basis: 100%;
  order: 99;
  margin: 0;
  color: var(--text-warning);
  font-size: 0.78rem;
}

/* 排除 range 和 checkbox：避免滑杆被通用文本输入框样式撑成灰盒子 */
.setting-item input:not([type="range"]):not([type="checkbox"]),
.setting-item select {
  flex: 0 1 300px;
  width: auto;
  min-width: 200px;
  height: 32px;
  padding: 0 11px;
  background-color: var(--bg-panel);
  border: 1px solid var(--glass-border);
  border-radius: var(--radius-md);
  color: var(--text-main);
  font-size: 0.84rem;
  box-shadow: 0 1px 2px rgba(0, 0, 0, 0.03);
  transition: border-color var(--transition-fast), box-shadow var(--transition-fast), background-color var(--transition-fast);
}

.setting-item > .custom-select,
.setting-item > .display-mode-toggle,
.setting-item > .toggle-switch {
  flex: 0 0 auto;
}

.setting-item > .custom-select {
  min-width: 200px;
}

.setting-item select {
  appearance: none;
  -webkit-appearance: none;
  background-image: url("data:image/svg+xml;charset=US-ASCII,%3Csvg%20xmlns%3D%22http%3A%2F%2Fwww.w3.org%2F2000%2Fsvg%22%20width%3D%2214%22%20height%3D%2214%22%20viewBox%3D%220%200%2024%2024%22%20fill%3D%22none%22%20stroke%3D%22%2364748b%22%20stroke-width%3D%222%22%20stroke-linecap%3D%22round%22%20stroke-linejoin%3D%22round%22%3E%3Cpolyline%20points%3D%226%209%2012%2015%2018%209%22%3E%3C%2Fpolyline%3E%3C%2Fsvg%3E");
  background-repeat: no-repeat;
  background-position: right 12px center;
  background-size: 14px;
  padding-right: 32px;
  cursor: pointer;
}

.setting-item select:hover {
  border-color: var(--text-soft);
  background-color: var(--glass-bg);
}

:global(body.dark-mode) .setting-item select {
  background-image: url("data:image/svg+xml;charset=US-ASCII,%3Csvg%20xmlns%3D%22http%3A%2F%2Fwww.w3.org%2F2000%2Fsvg%22%20width%3D%2214%22%20height%3D%2214%22%20viewBox%3D%220%200%2024%2024%22%20fill%3D%22none%22%20stroke%3D%22%23a1a1aa%22%20stroke-width%3D%222%22%20stroke-linecap%3D%22round%22%20stroke-linejoin%3D%22round%22%3E%3Cpolyline%20points%3D%226%209%2012%2015%2018%209%22%3E%3C%2Fpolyline%3E%3C%2Fsvg%3E");
}

.setting-item select option {
  background: var(--surface-strong);
  color: var(--text-main);
}

.setting-item input:not([type="range"]):not([type="checkbox"]):focus,
.setting-item select:focus {
  outline: none;
  border-color: var(--text-main);
  box-shadow: 0 0 0 3px color-mix(in srgb, var(--text-main) 10%, transparent);
}

/* 自定义下拉 */
.custom-select {
  position: relative;
  width: fit-content;
}

.custom-select-trigger {
  width: 100%;
  height: 32px;
  padding: 0 10px;
  padding-right: 28px;
  background-color: var(--bg-panel);
  border: 1px solid var(--glass-border);
  border-radius: var(--radius-md);
  color: var(--text-main);
  font-size: 0.84rem;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 6px;
  cursor: pointer;
  box-shadow: 0 1px 2px rgba(0, 0, 0, 0.03);
  transition: border-color var(--transition-fast), box-shadow var(--transition-fast), background-color var(--transition-fast);
  white-space: nowrap;
}

.custom-select-trigger:hover {
  border-color: var(--text-soft);
  background-color: var(--glass-bg);
}

.custom-select.open .custom-select-trigger {
  border-color: var(--text-main);
  box-shadow: 0 0 0 3px color-mix(in srgb, var(--text-main) 10%, transparent);
}

.custom-select-trigger svg {
  flex-shrink: 0;
  color: var(--text-muted);
  transition: transform 0.2s;
}

.custom-select.open .custom-select-trigger svg {
  transform: rotate(180deg);
}

.custom-select-menu {
  position: absolute;
  top: calc(100% + 4px);
  left: 0;
  min-width: 100%;
  z-index: 110;
  background: var(--surface-strong);
  border: 1px solid color-mix(in srgb, var(--text-muted) 20%, transparent);
  border-radius: 8px;
  box-shadow: 0 8px 24px rgba(10, 10, 10, 0.12);
  overflow: hidden;
  padding: 4px;
  white-space: nowrap;
  animation: popIn var(--transition-fast);
}

.custom-select-option {
  padding: 8px 12px;
  border-radius: 6px;
  cursor: pointer;
  font-size: 0.8667rem;
  color: var(--text-main);
  transition: background-color 0.15s;
}

.custom-select-option:hover {
  background: color-mix(in srgb, var(--text-main) 8%, transparent);
}

.custom-select-option.active {
  background: color-mix(in srgb, var(--text-main) 14%, transparent);
  color: var(--text-main);
  font-weight: 600;
}

/* 开关切换 */
.toggle-switch {
  position: relative;
  display: inline-block;
  width: 44px;
  height: 24px;
  cursor: pointer;
}

.toggle-switch input {
  opacity: 0;
  width: 0;
  height: 0;
}

.toggle-slider {
  position: absolute;
  top: 0;
  left: 0;
  right: 0;
  bottom: 0;
  background: var(--glass-bg-light);
  border: 1px solid var(--glass-border);
  border-radius: 12px;
  transition: all 0.2s;
}

.toggle-slider::before {
  content: "";
  position: absolute;
  height: 18px;
  width: 18px;
  left: 2px;
  bottom: 2px;
  background: var(--text-muted);
  border-radius: 50%;
  transition: all 0.2s;
}

.toggle-switch input:checked + .toggle-slider {
  background: var(--accent-blue);
  border-color: var(--accent-blue);
}

.toggle-switch input:checked + .toggle-slider::before {
  transform: translateX(20px);
  background: #ffffff;
}

/* 分段选择器样式：与「外观」页签统一，采用灰底槽 + 选中项浮起亮面卡片 */
.display-mode-toggle {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  padding: 3px;
  border-radius: 10px;
  background: var(--surface-1);
  border: 1px solid var(--glass-border-subtle);
  width: fit-content;
}

.display-mode-btn {
  padding: 5px 14px;
  border: none;
  background: transparent;
  border-radius: 7px;
  font-family: inherit;
  font-size: 0.82rem;
  font-weight: 500;
  color: var(--text-muted);
  cursor: pointer;
  transition: background var(--transition-fast), color var(--transition-fast), box-shadow var(--transition-fast);
}

.display-mode-btn:hover {
  color: var(--text-main);
}

.display-mode-btn.active {
  background: var(--bg-panel);
  color: var(--text-main);
  font-weight: 600;
  box-shadow: var(--shadow-sm);
}

.window-reset-btn {
  width: fit-content;
  padding: 8px 16px;
  background: transparent;
  border: 1px solid var(--glass-border);
  border-radius: 8px;
  color: var(--accent-red);
  font-size: 0.8667rem;
  font-weight: 600;
  cursor: pointer;
}

.sound-volume-row {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 10px;
}

.sound-volume-slider {
  width: 160px;
  accent-color: var(--accent-blue);
  cursor: pointer;
}

.sound-volume-value {
  min-width: 38px;
  font-family: var(--font-mono);
  font-size: 0.8rem;
  font-variant-numeric: tabular-nums;
  color: var(--text-soft);
}

.sound-preview-btn {
  padding: 4px 10px;
  border-radius: 6px;
  border: 1px solid var(--glass-border);
  background: var(--bg-panel);
  color: var(--text-main);
  font-family: inherit;
  font-size: 0.78rem;
  font-weight: 500;
  cursor: pointer;
  transition: border-color var(--transition-fast), background var(--transition-fast), color var(--transition-fast);
}

.sound-preview-btn:hover {
  border-color: var(--accent-blue);
  color: var(--accent-blue);
  background: color-mix(in srgb, var(--accent-blue) 6%, var(--bg-panel));
}

.loop-limit-input-row {
  display: inline-flex;
  align-items: center;
  gap: 8px;
}

.loop-limit-input {
  width: 96px;
  padding: 5px 10px;
  border-radius: 7px;
  border: 1px solid var(--glass-border);
  background: var(--bg-panel);
  color: var(--text-main);
  font-family: var(--font-mono);
  font-size: 0.84rem;
  font-variant-numeric: tabular-nums;
}

.loop-limit-input:focus {
  outline: none;
  border-color: var(--accent-blue);
}

.loop-limit-unit {
  font-size: 0.8rem;
  color: var(--text-muted);
}

.loop-limit-reset-btn {
  width: fit-content;
}
</style>
