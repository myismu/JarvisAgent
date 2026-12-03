<!--
# App.vue — 应用根组件

组合 TitleBar / Sidebar / ChatArea 的整体布局，管理全局运行状态、主对话与会话级子 Agent 视图切换。

## Key Exports
- `App`: 应用根界面与会话工作区

## Constraints
- 子 Agent 列表按当前会话的持久化轨迹索引恢复，详细事件按选中项懒加载
-->
<script setup lang="ts">
import { onMounted, onBeforeUnmount, ref, computed, watch } from "vue";
import { useI18n } from "vue-i18n";
import type { UnlistenFn } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { listenTyped } from "./api";
import { useAgentEvents } from "./composables/useAgentEvents";
import { usePreferences } from "./composables/usePreferences";
import { useWindow } from "./composables/useWindow";
import { useTheme } from "./composables/useTheme";
import { useSessionStore } from "./stores/session";
import { useChatStore } from "./stores/chat";
import { useAgentStore } from "./stores/agent";
import { useAppViewStore } from "./stores/appView";
import { useGitStore } from "./stores/git";
import { useGitHubStore } from "./stores/github";

import TitleBar from "./components/layout/TitleBar.vue";
import Sidebar from "./components/layout/Sidebar.vue";
import ChatArea from "./components/chat/ChatArea.vue";
import TerminalInput from "./components/chat/TerminalInput.vue";
import PermissionCard from "./components/chat/PermissionCard.vue";
import UserQuestionCard from "./components/chat/UserQuestionCard.vue";
import PlanPreviewPanel from "./components/common/PlanPreviewPanel.vue";
import ToastHost from "./components/common/ToastHost.vue";
import ImageLightbox from "./components/common/ImageLightbox.vue";
import ConfirmModal from "./components/common/ConfirmModal.vue";
import UpdatePrompt from "./components/common/UpdatePrompt.vue";
import SettingsPanel, { type SettingsTabId } from "./components/settings/SettingsPanel.vue";
import { useUpdater } from "./composables/useUpdater";
import { initNotificationLifecycle } from "./composables/useNotificationSound";
import { normalizeDirPath } from "./composables/useProjectChatDispatch";
import { showToast } from "./composables/useToast";
import { extractCommandErrorMessage } from "./utils/commandError";
// 视图级页面组件：整页接管主内容区（与聊天工作区互斥）
import ExtensionHub from "./components/extension/ExtensionHub.vue";
import ArchiveManager from "./components/archive/ArchiveManager.vue";
import GitView from "./components/git/GitView.vue";
import SubAgentChatPane from "./components/chat/SubAgentChatPane.vue";
import ChangeHistoryPane from "./components/snapshot/ChangeHistoryPane.vue";
import { useSessionSnapshotTree } from "./composables/snapshot/useSessionSnapshotTree";
import type { ProjectMeta, SubAgentConversationItem } from "./types";

const sidebarRef = ref<InstanceType<typeof Sidebar> | null>(null);
const handleOpenClonedProject = (project: ProjectMeta) => {
  void sidebarRef.value?.openProjectByMeta(project);
};

const showSettings = ref(false);
const settingsInitialTab = ref<SettingsTabId | null>(null);
const openSettings = (tab?: SettingsTabId) => {
  settingsInitialTab.value = tab ?? null;
  showSettings.value = true;
};
const showInitGitConfirm = ref(false);
const updater = useUpdater();
let updateCheckTimer: ReturnType<typeof setTimeout> | null = null;
const { t } = useI18n();
const prefs = usePreferences();
/**
 * 侧栏折叠：直接桥接持久化偏好，不用 ref 拷一份。
 *
 * 原先这里是 `ref(prefs.sidebarCollapsed)` —— 一次性快照。偏好是异步加载的，
 * 库里真实值（可能是 true）回来时，这个 ref 早已固定在启动时的默认值 false，
 * 于是界面与磁盘长期不一致：关掉再开，侧栏总是展开的。
 */
const sidebarCollapsed = computed({
  get: () => prefs.sidebarCollapsed,
  set: (val: boolean) => { prefs.setSidebarCollapsed(val); },
});
useTheme(); // 初始化主题

const session = useSessionStore();
const chat = useChatStore();
const agent = useAgentStore();
const appView = useAppViewStore();
const git = useGitStore();
const github = useGitHubStore();

// 随当前会话绑定的项目目录自动探测 Git 与 GitHub 仓库信息；切到独立会话（无目录）时自动退出 Git 视图
watch(
  () => session.workingDirectory,
  async (dir) => {
    // 切换项目目录时并行重置本地 Git 与云端 GitHub 状态，杜绝跨项目视图残留
    const gitSync = git.syncWorkingDir(dir);
    const githubSync = github.detectRepoFromDir(dir);
    await gitSync;
    void githubSync;
    if (appView.isGitView && !dir) {
      appView.showChat();
    }
  },
  { immediate: true },
);

// 离开 Git 视图（例如在 Git 内临时查看了其他项目后点击「返回对话」）时，自动把标题栏 Git 状态同步回当前对话项目
watch(
  () => appView.isGitView,
  (isGit, prevIsGit) => {
    if (prevIsGit && !isGit) {
      const sessionDir = session.workingDirectory;
      if (normalizeDirPath(git.workingDir) !== normalizeDirPath(sessionDir)) {
        void git.syncWorkingDir(sessionDir);
        void github.detectRepoFromDir(sessionDir);
      }
    }
  },
);

// 每轮 Agent 执行完成后刷新一次 Git 摘要，让标题栏徽标及时体现新增改动数
watch(
  () => session.currentSessionView.status === 'RUNNING',
  (running, prevRunning) => {
    if (prevRunning && !running && session.workingDirectory) {
      void git.refreshSummary();
    }
  },
);

async function confirmInitGitRepo() {
  try {
    const res = await git.initRepo();
    showToast(res.message, 'info');
    showInitGitConfirm.value = false;
    appView.showGit();
  } catch (err) {
    showToast(extractCommandErrorMessage(err), 'error');
  }
}
const { initListeners, loadSubAgentRunsFromBackend, loadSubAgentTraceFromBackend } = useAgentEvents();
const {
  openMonitorWindow,
  toggleMonitorWindow,
  onMonitorWindowClosed,
  restoreCurrentWindowState,
  watchCurrentWindowState,
} = useWindow();
const projectName = computed(() => {
  const dir = session.workingDirectory;
  if (!dir) return null;
  const parts = dir.replace(/\\/g, '/').split('/').filter(Boolean);
  return parts[parts.length - 1] || dir;
});

/** 标题栏 Git 徽标显示的项目名称（优先采用已注册项目名，回退到当前 Git 目录末段） */
const gitProjectName = computed(() => {
  if (git.workingDirLabel) return git.workingDirLabel;
  const dir = git.workingDir;
  if (!dir) return null;
  const parts = dir.replace(/\\/g, '/').split('/').filter(Boolean);
  return parts[parts.length - 1] || dir;
});

let unlistenMonitorWindowClosed: (() => void) | null = null;
let unwatchWindowState: (() => void) | null = null;
let unlistenSessionCompacted: UnlistenFn | null = null;
let unlistenSessionBranchChanged: UnlistenFn | null = null;
let unlistenSubAgentChatRequested: UnlistenFn | null = null;
const activeConversationTab = ref<'main' | 'subagents' | 'changes'>('main');
const activeSubAgentRunId = ref<string | null>(null);
const selectedSubAgentBySession = ref<Record<string, string>>({});

// 接入当前会话快照树状态，用于驱动顶部「改动记录」页签显隐、节点计数角标与当前分支状态提示
const {
  currentBranch: snapshotCurrentBranch,
  totalSnapshots: snapshotTotalCount,
  hasSnapshots: hasSessionSnapshots,
  refresh: refreshSessionSnapshots,
} = useSessionSnapshotTree({
  sessionId: () => session.activeSessionId,
  workspacePath: () => session.workingDirectory,
});

/** 当前是否处于非 main 分支（用于在主对话区顶部展示分支状态提示） */
const isNonMainBranch = computed(() => {
  const branch = snapshotCurrentBranch.value?.trim();
  return Boolean(branch && branch !== 'main');
});

const subAgentConversationItems = computed<SubAgentConversationItem[]>(() =>
  agent.currentSubAgentTraceRuns.map((summary) => {
    const liveRun = agent.subAgentRuns[summary.runId];
    return {
      ...summary,
      label: liveRun?.label || summary.label || summary.runId,
      status: liveRun?.status ?? 'saved',
      phase: liveRun?.phase ?? 'finalizing',
      loopCount: liveRun?.loopCount ?? summary.loopCount,
      maxLoops: liveRun?.maxLoops ?? 0,
      currentTool: liveRun?.currentTool ?? null,
      inputTokens: liveRun?.inputTokens ?? 0,
      outputTokens: liveRun?.outputTokens ?? 0,
      error: liveRun?.error ?? null,
      summary: liveRun?.summary ?? null,
      promptPreview: liveRun?.promptPreview,
    };
  }),
);

const selectedSubAgent = computed(() =>
  subAgentConversationItems.value.find((item) => item.runId === activeSubAgentRunId.value) ?? null,
);
const activeSubAgentTrace = computed(() =>
  selectedSubAgent.value ? agent.getSubAgentTrace(selectedSubAgent.value.runId) : [],
);

const selectSubAgent = (runId: string) => {
  const item = subAgentConversationItems.value.find((entry) => entry.runId === runId);
  if (!item) return;
  activeConversationTab.value = 'subagents';
  activeSubAgentRunId.value = runId;
  selectedSubAgentBySession.value = {
    ...selectedSubAgentBySession.value,
    [item.sessionId]: runId,
  };
};

const selectSubAgentView = async () => {
  activeConversationTab.value = 'subagents';
  const sessionId = session.activeSessionId;
  const rememberedRunId = sessionId ? selectedSubAgentBySession.value[sessionId] : null;
  const selected = subAgentConversationItems.value.find((item) => item.runId === rememberedRunId)
    ?? subAgentConversationItems.value[0];
  if (selected) selectSubAgent(selected.runId);
};

const openSubAgentChat = async (runId: string, sessionId: string) => {
  await loadSubAgentRunsFromBackend(sessionId);
  if (session.activeSessionId !== sessionId) return;
  await selectSubAgent(runId);
};

const selectMainConversation = () => { activeConversationTab.value = 'main'; };
const selectChangesView = () => { activeConversationTab.value = 'changes'; };

/** 顶部会话页签栏显示条件：当前会话存在子 Agent 轨迹或存在快照改动记录时显示 */
const showConversationTabs = computed(
  () => subAgentConversationItems.value.length > 0 || hasSessionSnapshots.value,
);

/** 工作区回滚完成后同步刷新快照计数与标题栏 Git 摘要 */
const handleSnapshotRolledBack = () => {
  void refreshSessionSnapshots();
  if (session.workingDirectory) {
    void git.refreshSummary();
  }
};

let subAgentSessionLoadGeneration = 0;
watch(() => session.activeSessionId, async (sessionId) => {
  const generation = ++subAgentSessionLoadGeneration;
  activeSubAgentRunId.value = null;
  // 切换会话时若处于「改动记录」页签，回退到主对话，避免跨会话状态残留或无快照时页签栏消失导致视图卡住
  if (activeConversationTab.value === 'changes') {
    activeConversationTab.value = 'main';
  }
  if (!sessionId) {
    if (activeConversationTab.value !== 'main') activeConversationTab.value = 'main';
    return;
  }

  await loadSubAgentRunsFromBackend(sessionId);
  if (generation !== subAgentSessionLoadGeneration || session.activeSessionId !== sessionId) return;

  const entries = subAgentConversationItems.value;
  const rememberedRunId = selectedSubAgentBySession.value[sessionId];
  const selected = entries.find((item) => item.runId === rememberedRunId) ?? entries[0];
  if (!selected) {
    if (activeConversationTab.value === 'subagents') activeConversationTab.value = 'main';
    return;
  }
  activeSubAgentRunId.value = selected.runId;
  selectedSubAgentBySession.value = {
    ...selectedSubAgentBySession.value,
    [sessionId]: selected.runId,
  };
}, { immediate: true, flush: 'post' });

watch([activeConversationTab, activeSubAgentRunId], ([tab, runId], [previousTab, previousRunId]) => {
  agent.pinSubAgentTrace(tab === 'subagents' ? runId : null);
  if (previousRunId && (previousRunId !== runId || (previousTab === 'subagents' && tab !== 'subagents'))) {
    agent.clearSubAgentTrace(previousRunId);
  }
  if (tab === 'subagents' && runId && !Object.prototype.hasOwnProperty.call(agent.subAgentTraceByRun, runId)) {
    void loadSubAgentTraceFromBackend(runId);
  }
}, { flush: 'post' });

// 恢复持久化的 Agent 面板可见性
agent.showAgentPanel = prefs.agentPanelVisible;

const toggleAgentMonitor = async () => {
  try {
    agent.showAgentPanel = await toggleMonitorWindow(agent.showAgentPanel);
  } catch (err) {
    console.error('切换监控窗口失败:', err);
    agent.showAgentPanel = false;
  }
};

// 侧栏折叠的持久化已由上面的 computed setter 负责，不再需要单独的 watch

// 持久化 Agent 面板可见性
watch(() => agent.showAgentPanel, (val) => {
  prefs.setAgentPanelVisible(val);
});

let cleanupNotificationLifecycle: (() => void) | null = null;

onMounted(async () => {
  cleanupNotificationLifecycle = initNotificationLifecycle();
  await restoreCurrentWindowState();
  unwatchWindowState = await watchCurrentWindowState();
  unlistenMonitorWindowClosed = await onMonitorWindowClosed(() => {
    agent.showAgentPanel = false;
  });
  // 监听监控窗口的上下文压缩完成事件，刷新主窗口聊天历史
  unlistenSessionCompacted = await listenTyped('session-compacted', async (event) => {
    const sid = event.payload.sessionId;
    if (!sid || sid !== session.activeSessionId) return;
    try {
      // 压缩会重排历史（生成摘要并截断），属于「数据确实被后端改写」的场景：
      // 走入口三强制重载，分页游标一并重置。
      await chat.reloadSessionView(sid, 'compaction');
    } catch { /* ignore */ }
  });
  // 监听会话分支切换事件，同步刷新当前会话快照树以更新主对话区顶部的分支提示条
  unlistenSessionBranchChanged = await listenTyped('session-branch-changed', (event) => {
    const sid = event.payload?.sessionId;
    if (!sid || sid !== session.activeSessionId) return;
    void refreshSessionSnapshots();
  });
  await initListeners();
  unlistenSubAgentChatRequested = await listenTyped("open-subagent-chat", (event) => {
    const { runId, sessionId } = event.payload ?? {};
    if (runId && sessionId) {
      void openSubAgentChat(runId, sessionId).then(() => getCurrentWindow().setFocus()).catch((err) => {
        console.error('打开子 Agent 对话失败:', err);
      });
    }
  });
  if (agent.showAgentPanel) {
    try {
      await openMonitorWindow();
    } catch (err) {
      console.error('恢复监控窗口失败:', err);
      agent.showAgentPanel = false;
    }
  }
  // 启动后初始化后台克隆任务监听，确保重载页面时仍可同步进行中的克隆进度
  void github.initCloneTracking();
  // 启动后延迟检查更新：不阻塞启动；开发模式由 checkForUpdate 内部跳过
  void updater.init();
  updateCheckTimer = setTimeout(() => {
    void updater.checkForUpdate(false);
  }, 5000);
});

onBeforeUnmount(() => {
  if (updateCheckTimer) {
    clearTimeout(updateCheckTimer);
    updateCheckTimer = null;
  }
  unlistenMonitorWindowClosed?.();
  unwatchWindowState?.();
  unlistenSessionCompacted?.();
  unlistenSessionBranchChanged?.();
  unlistenSubAgentChatRequested?.();
  cleanupNotificationLifecycle?.();
  cleanupNotificationLifecycle = null;
});
</script>

<template>
  <main class="editor-container">
    <div class="editor-window">
      <TitleBar
        :sidebar-collapsed="sidebarCollapsed"
        :git-summary="git.summary"
        :git-project-name="gitProjectName"
        :git-active="appView.isGitView"
        :can-init-git="!!git.workingDir && !git.summary?.isRepo && !git.loadingSummary"
        @toggle-sidebar="sidebarCollapsed = !sidebarCollapsed"
        @toggle-git="appView.toggleGit()"
        @init-git="showInitGitConfirm = true"
        @open-project="handleOpenClonedProject"
      />

      <div class="editor-body">
        <Sidebar ref="sidebarRef" :collapsed="sidebarCollapsed" @open-settings="openSettings()" />

        <div class="main-content">
          <!-- 会话工具栏只属于聊天视图：沙箱徽标/状态灯/监控入口都是会话级内容；
               技能管理页有自己的页头，不再复用这一行 -->
          <div v-if="appView.isChatView" class="tab-bar">
            <div v-if="projectName" class="tab-bar-project sandboxed" :title="t('app.sandboxBoundaryTitle', { dir: session.workingDirectory })">
              <svg viewBox="0 0 24 24" width="12" height="12" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round">
                <path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z"></path>
              </svg>
              <span>{{ projectName }}</span>
            </div>
            <!-- 非沙箱会话（未挂项目）：显式标出无边界，避免用户误以为存在目录限制 -->
            <div v-else class="tab-bar-project no-sandbox" :title="t('app.noSandboxTitle')">
              <svg viewBox="0 0 24 24" width="12" height="12" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round">
                <rect x="3" y="11" width="18" height="11" rx="2" />
                <path d="M7 11V7a5 5 0 0 1 9.9-1" />
              </svg>
              <span>{{ t('app.noSandbox') }}</span>
            </div>
            <button
              class="agent-panel-toggle"
              :class="{ active: agent.showAgentPanel }"
              @click="toggleAgentMonitor"
              :title="agent.showAgentPanel ? t('app.hideAgentPanel') : t('app.showAgentPanel')"
            >
              <svg viewBox="0 0 24 24" width="16" height="16" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round">
                <polyline points="22 12 18 12"></polyline>
                <polyline points="6 12 2 12"></polyline>
                <polyline points="16 6 18 12 16 18"></polyline>
                <polyline points="8 6 6 12 8 18"></polyline>
              </svg>
            </button>
          </div>

          <template v-if="appView.isExtensionsView">
            <ExtensionHub />
          </template>
          <!-- 归档管理视图：已归档会话列表（恢复 / 彻底删除）。
               与技能管理同级，独占主内容区；聊天区的输入框、权限卡等会话级元素都不渲染 -->
          <template v-else-if="appView.isArchiveView">
            <ArchiveManager />
          </template>
          <template v-else-if="appView.isGitView">
            <GitView />
          </template>
          <template v-else>
            <div class="conversation-workspace">
              <!-- 当当前会话存在子 Agent 轨迹或快照改动记录时显示切换页签栏，避免纯主对话时顶部出现多余空行 -->
              <div v-if="showConversationTabs" class="conversation-tabs" role="tablist" :aria-label="t('monitor.subAgentChat.title')">
                <button
                  class="conversation-tab parent-conversation-tab"
                  :class="{ active: activeConversationTab === 'main' }"
                  role="tab"
                  :aria-selected="activeConversationTab === 'main'"
                  @click="selectMainConversation"
                >
                  <span>{{ t('monitor.subAgentChat.parentConversation') }}</span>
                </button>
                <button
                  v-if="subAgentConversationItems.length"
                  class="conversation-tab parent-conversation-tab"
                  :class="{ active: activeConversationTab === 'subagents' }"
                  role="tab"
                  :aria-selected="activeConversationTab === 'subagents'"
                  @click="selectSubAgentView"
                >
                  <span>{{ t('monitor.subAgentChat.subAgents') }}</span>
                  <span class="conversation-tab-count">{{ t('monitor.subAgentChat.subAgentCount', { count: subAgentConversationItems.length }) }}</span>
                </button>
                <button
                  v-if="hasSessionSnapshots"
                  class="conversation-tab parent-conversation-tab"
                  :class="{ active: activeConversationTab === 'changes' }"
                  role="tab"
                  :aria-selected="activeConversationTab === 'changes'"
                  @click="selectChangesView"
                >
                  <span>{{ t('changes.tab') }}</span>
                  <span class="conversation-tab-count">{{ t('changes.tabCount', { count: snapshotTotalCount }) }}</span>
                </button>
              </div>
              <div class="conversation-view">
                <section class="primary-chat-pane" v-show="activeConversationTab === 'main'">
                  <!-- 非 main 分支状态提示条：提醒用户当前对话与代码改动将落在分支上，并支持快速跳转管理分支 -->
                  <div v-if="isNonMainBranch" class="branch-status-banner" role="status">
                    <svg
                      class="branch-status-icon"
                      viewBox="0 0 24 24"
                      width="14"
                      height="14"
                      stroke="currentColor"
                      stroke-width="2"
                      fill="none"
                      stroke-linecap="round"
                      stroke-linejoin="round"
                    >
                      <line x1="6" y1="3" x2="6" y2="15"></line>
                      <circle cx="18" cy="6" r="3"></circle>
                      <circle cx="6" cy="18" r="3"></circle>
                      <path d="M18 9a9 9 0 0 1-9 9"></path>
                    </svg>
                    <span class="branch-status-text">
                      {{ t('changes.nonMainBranchBanner', { name: snapshotCurrentBranch }) }}
                    </span>
                    <button
                      v-if="hasSessionSnapshots"
                      type="button"
                      class="branch-status-action"
                      @click="selectChangesView"
                    >
                      {{ t('changes.manageBranches') }}
                    </button>
                  </div>
                  <ChatArea />
                  <PlanPreviewPanel />
                  <div class="floating-terminal-container">
                    <!-- 权限卡：贴输入框顶部 0px（Codex 风格）。放进本容器后，
                         卡片高度变化由 TerminalInput 对容器的 ResizeObserver 自动测入
                         --input-area-height，聊天流底部留白无需另行补偿 -->
                    <PermissionCard />
                    <UserQuestionCard />
                    <TerminalInput @open-settings="openSettings" />
                  </div>
                </section>
                <SubAgentChatPane
                  v-if="activeConversationTab === 'subagents'"
                  :runs="subAgentConversationItems"
                  :active-run-id="activeSubAgentRunId"
                  :run="selectedSubAgent"
                  :events="activeSubAgentTrace"
                  @select-run="selectSubAgent"
                />
                <ChangeHistoryPane
                  v-if="activeConversationTab === 'changes'"
                  :session-id="session.activeSessionId"
                  :workspace-path="session.workingDirectory"
                  @rolled-back="handleSnapshotRolledBack"
                />
              </div>
            </div>
          </template>
        </div>
      </div>
    </div>

    <SettingsPanel v-model="showSettings" :initial-tab="settingsInitialTab" />

    <ConfirmModal
      :open="showInitGitConfirm"
      :title="t('git.initConfirmTitle')"
      :message="t('git.initConfirmMsg', { dir: git.workingDir ?? session.workingDirectory ?? '' })"
      :confirm-text="t('git.initConfirmBtn')"
      :cancel-text="t('settings.actions.cancel')"
      :loading="git.busyAction === 'init'"
      @cancel="showInitGitConfirm = false"
      @confirm="confirmInitGitRepo"
    />

    <!-- 更新详情弹窗与安装确认（按需打开，状态来自 useUpdater 单例） -->
    <UpdatePrompt />

    <!-- 全局轻提示：挂一次即可（Teleport 到 body，不参与本组件布局） -->
    <ToastHost />

    <!-- 全局图片灯箱：主对话输入框、用户气泡与 Agent 正文共用同一套全屏缩放预览 -->
    <ImageLightbox />
  </main>
</template>

<style scoped>
.editor-container {
  height: 100%;
  width: 100%;
  display: flex;
  background-color: var(--bg-dark);
  color: var(--text-main);
  font-family: var(--font-sans);
  overflow: hidden;
  transition: background-color var(--transition-normal), color var(--transition-normal);
  position: relative;
  z-index: 1;
}

.editor-window {
  width: 100%;
  height: 100%;
  display: flex;
  flex-direction: column;
  overflow: hidden;
}

.editor-body {
  display: flex;
  flex: 1;
  overflow: hidden;
  position: relative;
}

.main-content {
  flex: 1;
  display: flex;
  flex-direction: column;
  background: var(--glass-bg-heavy);
  min-width: 0;
  min-height: 0;
  position: relative;
  z-index: 1;
}

.conversation-workspace {
  flex: 1;
  min-width: 0;
  min-height: 0;
  display: flex;
  flex-direction: column;
  overflow: hidden;
}

.conversation-tabs {
  height: 42px;
  min-height: 42px;
  display: flex;
  align-items: stretch;
  gap: 4px;
  padding: 5px 8px 0;
  overflow-x: auto;
  flex-shrink: 0;
  border-bottom: 1px solid var(--glass-border);
  background: var(--glass-bg);
}

.parent-conversation-tab.active { border-color: var(--glass-border); background: var(--bg-sidebar); color: var(--text-main); }

.conversation-tab {
  height: 36px;
  min-width: 0;
  display: inline-flex;
  align-items: center;
  gap: 8px;
  padding: 0 10px;
  border: 1px solid transparent;
  border-bottom: 0;
  border-radius: 8px 8px 0 0;
  background: transparent;
  color: var(--text-muted);
  cursor: pointer;
  font: inherit;
  font-size: 0.8rem;
  white-space: nowrap;
}

.conversation-tab:hover { color: var(--text-main); background: var(--glass-bg-light); }
.conversation-tab.active { color: var(--text-main); }
.parent-conversation-tab { flex: 0 0 auto; }
.conversation-tab-count {
  margin-left: 2px;
  padding: 1px 7px;
  border: 1px solid var(--glass-border-subtle);
  border-radius: 999px;
  background: var(--glass-bg-light);
  color: var(--text-muted);
  font-size: 0.68rem;
  line-height: 1.45;
}

.conversation-view {
  flex: 1;
  min-width: 0;
  min-height: 0;
  display: flex;
  overflow: hidden;
}

.primary-chat-pane {
  position: relative;
  flex: 1 1 100%;
  min-width: 0;
  min-height: 0;
  display: flex;
  flex-direction: column;
  overflow: hidden;
}

.branch-status-banner {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 7px 14px;
  flex-shrink: 0;
  font-size: 0.78rem;
  color: var(--accent-blue);
  background: color-mix(in srgb, var(--accent-blue) 8%, transparent);
  border-bottom: 1px solid color-mix(in srgb, var(--accent-blue) 22%, transparent);
}

.branch-status-icon {
  flex-shrink: 0;
}

.branch-status-text {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.branch-status-action {
  flex-shrink: 0;
  padding: 2px 10px;
  border-radius: var(--radius-sm, 6px);
  border: 1px solid color-mix(in srgb, var(--accent-blue) 32%, transparent);
  background: transparent;
  color: var(--accent-blue);
  font: inherit;
  font-size: 0.74rem;
  cursor: pointer;
  transition: background-color var(--transition-fast), border-color var(--transition-fast);
}

.branch-status-action:hover {
  background: color-mix(in srgb, var(--accent-blue) 14%, transparent);
  border-color: color-mix(in srgb, var(--accent-blue) 48%, transparent);
}

.tab-bar {
  height: 38px;
  background: var(--glass-bg);
  display: flex;
  align-items: center;
  border-bottom: 1px solid var(--glass-border);
  flex-shrink: 0;
  padding: 0 8px;
  position: relative;
}

.tab-bar-project {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  padding: 2px 9px;
  border-radius: 8px;
  font-size: 0.72rem;
  font-weight: 500;
  color: var(--text-muted);
  background: transparent;
  border: 1px solid color-mix(in srgb, var(--text-muted) 20%, transparent);
  user-select: none;
  margin-left: 4px;
}

.tab-bar-project svg {
  flex-shrink: 0;
  opacity: 0.85;
}

/* 会话范围语义色：项目会话 = 绿（有目录边界）；独立对话 = 琥珀（无目录边界）。
   去掉厚重灰底胶囊，改为通透底 + 细腻描边。 */
.tab-bar-project.sandboxed {
  color: var(--accent-green);
  border-color: color-mix(in srgb, var(--accent-green) 28%, transparent);
}

.tab-bar-project.no-sandbox {
  color: var(--text-warning);
  border-style: dashed;
  border-color: color-mix(in srgb, var(--text-warning) 36%, transparent);
}

.agent-panel-toggle {
  background: transparent;
  border: 1px solid transparent;
  color: var(--text-muted);
  cursor: pointer;
  padding: 4px 8px;
  margin-left: auto;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  border-radius: var(--radius-md);
  transition: all var(--transition-fast);
  -webkit-app-region: no-drag;
}
.agent-panel-toggle:hover {
  color: var(--accent-blue);
  background: var(--glass-bg-light);
  border-color: var(--glass-border-subtle);
}
.agent-panel-toggle.active {
  color: var(--accent-blue);
  background: color-mix(in srgb, var(--accent-blue) 8%, transparent);
  border-color: color-mix(in srgb, var(--accent-blue) 20%, transparent);
}

.floating-terminal-container {
  position: absolute;
  bottom: 0;
  left: 0;
  right: 0;
  z-index: 100;
  padding: 0 40px 32px;
  pointer-events: none;
  display: flex;
  /* column：权限卡堆叠在输入框正上方（0px 间隔，Codex 风格），整体随输入框浮动 */
  flex-direction: column;
  align-items: center;
}

.floating-terminal-container > * {
  pointer-events: auto;
  width: 100%;
}
</style>
