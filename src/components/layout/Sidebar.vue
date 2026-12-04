<!--
# Sidebar.vue — 应用侧边栏与会话列表

展示项目/会话分组导航、状态灯、归档计数与行内重命名交互；业务逻辑已下沉至 `useSessionSidebar`。
项目行悬停保留「+ 新建对话」与「··· 更多操作」；会话行收敛为高度恒定的单行卡片，悬停展示
「固定」「归档」「··· 更多操作」（支持右键呼出），并将对话信息、重命名与彻底删除统一收口至
Teleport 定位浮层菜单与独立弹窗。

## Key Exports
- `Sidebar`: 左侧导航与会话管理组件

## Dependencies
- Internal: `@/composables/sidebar/useSessionSidebar`, `@/components/common/ConfirmModal`, `@/components/layout/SessionInfoModal`, `@/components/git/GitHubCloneModal`
-->
<script setup lang="ts">
import { nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue';
import { useI18n } from 'vue-i18n';
import { useSessionSidebar } from '../../composables/sidebar/useSessionSidebar';
import { usePreferences } from '../../composables/usePreferences';
import type { ProjectMeta, SessionMeta } from '../../types';
import ConfirmModal from '../common/ConfirmModal.vue';
import CollapseDrawer from '../common/CollapseDrawer.vue';
import StatusIndicator from '../common/StatusIndicator.vue';
import GitHubCloneModal from '../git/GitHubCloneModal.vue';
import SessionInfoModal from './SessionInfoModal.vue';
import SidebarMemoryMenu from './SidebarMemoryMenu.vue';

const props = defineProps<{
  collapsed: boolean;
}>();

const emit = defineEmits<{
  (e: 'open-settings'): void;
}>();

const { t } = useI18n();
const prefs = usePreferences();
const showCloneModal = ref(false);

const {
  sessionStore,
  appView,
  projects,
  sessions,
  archivedCount,
  collapsedProjects,
  projectsSectionCollapsed,
  standaloneCollapsed,
  editingProjectId,
  editingProjectName,
  editingSessionId,
  editingTitle,
  standaloneSessions,
  projectSessions,
  sessionLightStates,
  pendingCloseProject,
  closingProject,
  pendingPurgeSession,
  purgingSession,
  inspectingSession,
  inspectingProfileName,
  toggleProject,
  isSessionPinned,
  openArchive,
  openExtensions,
  openProjectGit,
  isGitActiveProject,
  isChatActiveProject,
  startRenameSession,
  cancelRenameSession,
  submitRenameSession,
  startRenameProject,
  cancelRenameProject,
  submitRenameProject,
  createNewSession,
  openProject,
  openProjectByMeta,
  createProjectSession,
  requestCloseProject,
  cancelCloseProject,
  confirmCloseProject,
  switchToSession,
  deleteSession,
  togglePinSession,
  requestPurgeSession,
  cancelPurgeSession,
  confirmPurgeSession,
  openSessionInfo,
  closeSessionInfo,
} = useSessionSidebar();

/** 项目行「···」上下文浮动菜单状态（经 Teleport 渲染到 body，避免被侧栏滚动与双层吸顶裁切） */
interface ProjectMenuState {
  project: ProjectMeta;
  top: number;
  left: number;
  /** 点击「···」按钮呼出时记录触发节点，防止 window mousedown 抢先关闭后又被 click 重新打开 */
  triggerEl: HTMLElement | null;
}

/** 会话行「···」上下文浮动菜单状态 */
interface SessionMenuState {
  session: SessionMeta;
  top: number;
  left: number;
  triggerEl: HTMLElement | null;
}

const CONTEXT_MENU_WIDTH = 172;
const CONTEXT_MENU_ESTIMATED_HEIGHT = 122;

const activeProjectMenu = ref<ProjectMenuState | null>(null);
const projectMenuEl = ref<HTMLElement | null>(null);
const activeSessionMenu = ref<SessionMenuState | null>(null);
const sessionMenuEl = ref<HTMLElement | null>(null);
/** v-for 内的项目/会话重命名输入框引用，进入编辑态后自动聚焦并全选方便直接改名或 Esc 取消 */
const projectRenameInputRef = ref<HTMLInputElement | HTMLInputElement[] | null>(null);
const sessionRenameInputRef = ref<HTMLInputElement | HTMLInputElement[] | null>(null);

function isProjectMenuOpen(projectId: string): boolean {
  return activeProjectMenu.value?.project.id === projectId;
}

function isSessionMenuOpen(sessionId: string): boolean {
  return activeSessionMenu.value?.session.id === sessionId;
}

function closeProjectMenu() {
  activeProjectMenu.value = null;
}

function closeSessionMenu() {
  activeSessionMenu.value = null;
}

function closeAllMenus() {
  closeProjectMenu();
  closeSessionMenu();
}

/** 计算浮层菜单在视口内的安全固定坐标，靠近右缘或底缘时自动钳位/向上翻转 */
function computeMenuCoords(
  rawLeft: number,
  belowTop: number,
  aboveAnchorTop: number,
): { top: number; left: number } {
  const viewportW = typeof window !== 'undefined' ? window.innerWidth : 1280;
  const viewportH = typeof window !== 'undefined' ? window.innerHeight : 800;
  const left = Math.max(8, Math.min(rawLeft, viewportW - CONTEXT_MENU_WIDTH - 8));
  const openAbove = belowTop + CONTEXT_MENU_ESTIMATED_HEIGHT > viewportH - 8;
  const top = openAbove
    ? Math.max(8, aboveAnchorTop - CONTEXT_MENU_ESTIMATED_HEIGHT - 4)
    : Math.max(8, belowTop);
  return { top, left };
}

/** 点击项目行右侧「···」按钮切换浮层菜单 */
function toggleProjectMenu(project: ProjectMeta, event: MouseEvent) {
  event.stopPropagation();
  closeSessionMenu();
  if (isProjectMenuOpen(project.id)) {
    closeProjectMenu();
    return;
  }
  const trigger = event.currentTarget as HTMLElement | null;
  if (!trigger) return;
  const rect = trigger.getBoundingClientRect();
  const { top, left } = computeMenuCoords(
    rect.right - CONTEXT_MENU_WIDTH,
    rect.bottom + 4,
    rect.top,
  );
  activeProjectMenu.value = { project, top, left, triggerEl: trigger };
}

/** 右键点击项目行时在鼠标位置直接呼出同一个浮层菜单 */
function openProjectMenuAtCursor(project: ProjectMeta, event: MouseEvent) {
  if (editingProjectId.value === project.id) return;
  closeSessionMenu();
  const { top, left } = computeMenuCoords(event.clientX + 2, event.clientY + 2, event.clientY);
  activeProjectMenu.value = { project, top, left, triggerEl: null };
}

/** 点击会话行右侧「···」按钮切换会话上下文菜单 */
function toggleSessionMenu(session: SessionMeta, event: MouseEvent) {
  event.stopPropagation();
  closeProjectMenu();
  if (isSessionMenuOpen(session.id)) {
    closeSessionMenu();
    return;
  }
  const trigger = event.currentTarget as HTMLElement | null;
  if (!trigger) return;
  const rect = trigger.getBoundingClientRect();
  const { top, left } = computeMenuCoords(
    rect.right - CONTEXT_MENU_WIDTH,
    rect.bottom + 4,
    rect.top,
  );
  activeSessionMenu.value = { session, top, left, triggerEl: trigger };
}

/** 右键点击会话行时在鼠标位置呼出会话上下文菜单 */
function openSessionMenuAtCursor(session: SessionMeta, event: MouseEvent) {
  if (editingSessionId.value === session.id) return;
  closeProjectMenu();
  const { top, left } = computeMenuCoords(event.clientX + 2, event.clientY + 2, event.clientY);
  activeSessionMenu.value = { session, top, left, triggerEl: null };
}

async function focusInputRef(targetRef: typeof projectRenameInputRef) {
  await nextTick();
  const raw = targetRef.value;
  const input = Array.isArray(raw) ? raw[0] : raw;
  if (input) {
    input.focus();
    input.select();
  }
}

function triggerSessionMenuInfo() {
  const target = activeSessionMenu.value?.session;
  closeSessionMenu();
  if (!target) return;
  void openSessionInfo(target);
}

function triggerSessionMenuRename() {
  const target = activeSessionMenu.value?.session;
  closeSessionMenu();
  if (!target) return;
  startRenameSession(target);
  void focusInputRef(sessionRenameInputRef);
}

function triggerSessionMenuPurge() {
  const target = activeSessionMenu.value?.session;
  closeSessionMenu();
  if (!target) return;
  requestPurgeSession(target);
}

function triggerMenuOpenGit() {
  const target = activeProjectMenu.value?.project;
  closeProjectMenu();
  if (!target) return;
  void openProjectGit(target);
}

function triggerMenuRenameProject() {
  const target = activeProjectMenu.value?.project;
  closeProjectMenu();
  if (!target) return;
  startRenameProject(target);
  void focusInputRef(projectRenameInputRef);
}

function triggerMenuCloseProject() {
  const target = activeProjectMenu.value?.project;
  closeProjectMenu();
  if (!target) return;
  requestCloseProject(target);
}

function handleDocumentPointerDown(event: MouseEvent) {
  const target = event.target as Node;
  const projMenu = activeProjectMenu.value;
  if (projMenu) {
    const insideProj =
      projectMenuEl.value?.contains(target) || projMenu.triggerEl?.contains(target);
    if (!insideProj) closeProjectMenu();
  }
  const sessMenu = activeSessionMenu.value;
  if (sessMenu) {
    const insideSess =
      sessionMenuEl.value?.contains(target) || sessMenu.triggerEl?.contains(target);
    if (!insideSess) closeSessionMenu();
  }
}

function handleDocumentKeydown(event: KeyboardEvent) {
  if (event.key === 'Escape' && (activeProjectMenu.value || activeSessionMenu.value)) {
    closeAllMenus();
  }
}

watch(
  () => props.collapsed,
  (isCollapsed) => {
    if (isCollapsed) closeAllMenus();
  },
);

onMounted(() => {
  window.addEventListener('mousedown', handleDocumentPointerDown);
  window.addEventListener('keydown', handleDocumentKeydown);
  window.addEventListener('resize', closeAllMenus);
});

onBeforeUnmount(() => {
  window.removeEventListener('mousedown', handleDocumentPointerDown);
  window.removeEventListener('keydown', handleDocumentKeydown);
  window.removeEventListener('resize', closeAllMenus);
});

defineExpose({
  openProjectByMeta,
});
</script>

<template>
  <div class="sidebar" :class="{ collapsed }">
    <div v-if="!collapsed" class="sidebar-content">
      <!-- 1. 顶部固定功能区：高频入口始终停留在视口顶部，不随对话列表滚动 -->
      <div class="sidebar-top">
        <div class="session-btn-group">
          <button type="button" class="new-session-btn primary-new-btn" @click.stop="createNewSession()">
            <svg viewBox="0 0 24 24" width="16" height="16" stroke="currentColor" stroke-width="2" fill="none">
              <line x1="12" y1="5" x2="12" y2="19"></line>
              <line x1="5" y1="12" x2="19" y2="12"></line>
            </svg>
            <span>{{ t('sidebar.newSession') }}</span>
          </button>
          <button type="button" class="new-session-btn project-btn" @click.stop="openProject()">
            <svg viewBox="0 0 24 24" width="16" height="16" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round">
              <path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z"></path>
            </svg>
            <span>{{ t('sidebar.openProject') }}</span>
          </button>
          <button type="button" class="new-session-btn project-btn" @click.stop="showCloneModal = true">
            <svg viewBox="0 0 24 24" width="16" height="16" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round">
              <path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"></path>
              <polyline points="7 10 12 15 17 10"></polyline>
              <line x1="12" y1="15" x2="12" y2="3"></line>
            </svg>
            <span>{{ t('sidebar.cloneGitHub') }}</span>
          </button>
          <button
            type="button"
            class="new-session-btn skill-btn"
            :class="{ active: appView.isExtensionsView }"
            @click.stop="openExtensions()"
          >
            <svg viewBox="0 0 24 24" width="16" height="16" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round">
              <rect x="3" y="3" width="7" height="7" rx="1.5"></rect>
              <rect x="3" y="14" width="7" height="7" rx="1.5"></rect>
              <rect x="14" y="14" width="7" height="7" rx="1.5"></rect>
              <rect x="14" y="3" width="7" height="7" rx="1.5" transform="rotate(12 17.5 6.5)"></rect>
            </svg>
            <span>{{ t('sidebar.extensions') }}</span>
          </button>
          <!-- 归档入口：垃圾桶图标 + 存量徽标。归档页集中承担列表 / 恢复 / 彻底删除，
               所以侧边栏这里不再有折叠块，也不再有任何彻底删除入口 —— 销毁性操作
               必须离开主界面，避免用户在图方便时误点。 -->
          <button
            type="button"
            class="new-session-btn archive-btn"
            :class="{ active: appView.isArchiveView }"
            :title="t('sidebar.recentlyDeleted')"
            @click.stop="openArchive()"
          >
            <svg viewBox="0 0 24 24" width="16" height="16" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round">
              <rect width="20" height="5" x="2" y="3" rx="1"></rect>
              <path d="M4 8v11a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8"></path>
              <path d="M10 12h4"></path>
            </svg>
            <span>{{ t('sidebar.recentlyDeleted') }}</span>
            <span v-if="archivedCount > 0" class="archive-count">{{ archivedCount }}</span>
          </button>
        </div>
      </div>

      <!-- 2. 中间独立滚动区：支持一级分区眉标与二级展开项目行双层吸顶 -->
      <div class="sidebar-main" @scroll.passive="closeAllMenus">
      <div class="sidebar-section">
        <div v-if="sessions.length === 0 && projects.length === 0" class="session-empty-state">
          {{ t('sidebar.noSessions') }}
        </div>

        <!-- 项目分区：独立 section 容器约束「项目」眉标仅在项目区范围内吸顶 -->
        <section v-if="projects.length > 0" class="sidebar-group-section projects-group-section">
          <!-- 一级分区标题：项目（吸顶在滚动区顶部，滚到独立会话时自然顶出） -->
          <div
            class="sidebar-section-eyebrow sticky-eyebrow"
            @click="projectsSectionCollapsed = !projectsSectionCollapsed"
          >
            <svg
              viewBox="0 0 24 24" width="9" height="9" stroke="currentColor" stroke-width="2.4" fill="none"
              class="project-chevron"
              :class="{ collapsed: projectsSectionCollapsed }"
            >
              <polyline points="9 18 15 12 9 6"></polyline>
            </svg>
            <span class="eyebrow-label">{{ t('sidebar.projectsSection') }}</span>
            <span class="eyebrow-count">{{ projects.length }}</span>
          </div>

          <CollapseDrawer>
            <div v-if="!projectsSectionCollapsed" class="projects-group-body">
            <!-- 每个项目独占 .project-block：展开多条会话向下滚动时，项目标题行吸顶在「项目」眉标正下方 -->
            <div v-for="group in projectSessions" :key="group.project.id" class="project-block">
              <div class="project-sticky-wrap">
                <div
                  class="project-header project-group-header"
                  :class="{
                    'is-git-active': isGitActiveProject(group.project),
                    'is-chat-active': isChatActiveProject(group.project),
                    'is-menu-open': isProjectMenuOpen(group.project.id),
                    'is-editing': editingProjectId === group.project.id,
                  }"
                  @click="toggleProject(group.project.id)"
                  @contextmenu.prevent="openProjectMenuAtCursor(group.project, $event)"
                >
                  <svg
                    viewBox="0 0 24 24" width="8" height="8" stroke="currentColor" stroke-width="2.5" fill="none"
                    class="project-chevron"
                    :class="{ collapsed: collapsedProjects.has(group.project.id) }"
                  >
                    <polyline points="9 18 15 12 9 6"></polyline>
                  </svg>
                  <svg viewBox="0 0 24 24" width="13" height="13" stroke="currentColor" stroke-width="1.9" fill="none" stroke-linecap="round" stroke-linejoin="round" class="project-icon">
                    <path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z"></path>
                  </svg>
                  <input
                    v-if="editingProjectId === group.project.id"
                    ref="projectRenameInputRef"
                    v-model="editingProjectName"
                    class="session-title-input"
                    maxlength="40"
                    @click.stop
                    @keydown.enter.prevent="submitRenameProject(group.project.id)"
                    @keydown.esc.prevent="cancelRenameProject"
                    @blur="submitRenameProject(group.project.id)"
                  />
                  <span v-else class="project-name" :title="group.project.path">{{ group.project.name }}</span>
                  <span class="project-count">{{ group.sessions.length }}</span>
                  <button
                    type="button"
                    class="project-new-btn"
                    :title="t('sidebar.newProjectSession')"
                    :aria-label="t('sidebar.newProjectSession')"
                    @click.stop="createProjectSession(group.project.id)"
                  >
                    <svg viewBox="0 0 24 24" width="12" height="12" stroke="currentColor" stroke-width="2" fill="none" aria-hidden="true">
                      <line x1="12" y1="5" x2="12" y2="19"></line>
                      <line x1="5" y1="12" x2="19" y2="12"></line>
                    </svg>
                  </button>
                  <button
                    type="button"
                    class="project-more-btn"
                    :class="{ open: isProjectMenuOpen(group.project.id) }"
                    :title="t('sidebar.projectMoreActions')"
                    :aria-label="t('sidebar.projectMoreActions')"
                    aria-haspopup="menu"
                    :aria-expanded="isProjectMenuOpen(group.project.id)"
                    @click="toggleProjectMenu(group.project, $event)"
                  >
                    <svg viewBox="0 0 24 24" width="12" height="12" fill="currentColor" aria-hidden="true">
                      <circle cx="5" cy="12" r="1.75"></circle>
                      <circle cx="12" cy="12" r="1.75"></circle>
                      <circle cx="19" cy="12" r="1.75"></circle>
                    </svg>
                  </button>
                </div>
              </div>
              <CollapseDrawer>
                <ul v-if="!collapsedProjects.has(group.project.id)" class="session-list project-session-list">
                  <li
                    v-for="session in group.sessions"
                    :key="session.id"
                    :class="[
                      'session-item',
                      {
                        active: appView.isChatView && session.id === sessionStore.activeSessionId,
                        'is-pinned': isSessionPinned(session),
                        'is-menu-open': isSessionMenuOpen(session.id),
                        'is-editing': editingSessionId === session.id,
                      },
                    ]"
                    @click="editingSessionId !== session.id && switchToSession(session.id)"
                    @contextmenu.prevent="openSessionMenuAtCursor(session, $event)"
                  >
                    <div class="session-main-row">
                      <StatusIndicator
                        v-if="sessionLightStates[session.id]"
                        class="session-state-indicator"
                        :state="sessionLightStates[session.id]"
                        :size="12"
                      />
                      <svg
                        v-if="isSessionPinned(session) && editingSessionId !== session.id"
                        class="session-pin-badge"
                        viewBox="0 0 24 24"
                        width="10"
                        height="10"
                        fill="currentColor"
                        aria-hidden="true"
                      >
                        <path d="M16 3l5 5-2 2-2.2-.6-3.4 3.4.6 3.7-1.5 1.5-3.8-3.8-4.7 4.7-1.4-1.4 4.7-4.7-3.8-3.8 1.5-1.5 3.7.6 3.4-3.4L14 5l2-2z"></path>
                      </svg>
                      <input
                        v-if="editingSessionId === session.id"
                        ref="sessionRenameInputRef"
                        v-model="editingTitle"
                        class="session-title-input"
                        maxlength="30"
                        @click.stop
                        @keydown.enter.prevent="submitRenameSession(session.id)"
                        @keydown.esc.prevent="cancelRenameSession"
                        @blur="submitRenameSession(session.id)"
                      />
                      <span v-else class="session-title" :title="session.title">{{ session.title }}</span>
                      <div v-if="editingSessionId !== session.id" class="session-actions">
                        <button
                          type="button"
                          class="session-action-btn session-pin-btn"
                          :class="{ pinned: isSessionPinned(session) }"
                          :title="isSessionPinned(session) ? t('sidebar.unpin') : t('sidebar.pin')"
                          :aria-label="isSessionPinned(session) ? t('sidebar.unpin') : t('sidebar.pin')"
                          @click="togglePinSession(session, $event)"
                        >
                          <svg viewBox="0 0 24 24" width="12" height="12" :fill="isSessionPinned(session) ? 'currentColor' : 'none'" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                            <line x1="12" y1="17" x2="12" y2="22"></line>
                            <path d="M5 17h14v-1.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V6h1a2 2 0 0 0 0-4H8a2 2 0 0 0 0 4h1v4.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24Z"></path>
                          </svg>
                        </button>
                        <button
                          type="button"
                          class="session-action-btn session-archive-btn"
                          :title="t('sidebar.delete')"
                          :aria-label="t('sidebar.delete')"
                          @click="deleteSession(session, $event)"
                        >
                          <svg viewBox="0 0 24 24" width="12" height="12" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                            <rect width="20" height="5" x="2" y="3" rx="1"></rect>
                            <path d="M4 8v11a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8"></path>
                            <path d="M10 12h4"></path>
                          </svg>
                        </button>
                        <button
                          type="button"
                          class="session-action-btn session-more-btn"
                          :class="{ open: isSessionMenuOpen(session.id) }"
                          :title="t('sidebar.sessionMoreActions')"
                          :aria-label="t('sidebar.sessionMoreActions')"
                          aria-haspopup="menu"
                          :aria-expanded="isSessionMenuOpen(session.id)"
                          @click="toggleSessionMenu(session, $event)"
                        >
                          <svg viewBox="0 0 24 24" width="12" height="12" fill="currentColor" aria-hidden="true">
                            <circle cx="5" cy="12" r="1.75"></circle>
                            <circle cx="12" cy="12" r="1.75"></circle>
                            <circle cx="19" cy="12" r="1.75"></circle>
                          </svg>
                        </button>
                      </div>
                    </div>
                  </li>
                </ul>
              </CollapseDrawer>
            </div>
          </div>
          </CollapseDrawer>
        </section>

        <!-- 独立会话分区：上方带分隔线与项目区隔，滚动至此区时「独立会话」眉标自然接管吸顶 -->
        <section class="sidebar-group-section standalone-group-section" :class="{ 'has-divider': projects.length > 0 }">
          <div
            class="sidebar-section-eyebrow sticky-eyebrow"
            @click="standaloneCollapsed = !standaloneCollapsed"
          >
            <svg viewBox="0 0 24 24" width="9" height="9" stroke="currentColor" stroke-width="2.4" fill="none" class="project-chevron" :class="{ collapsed: standaloneCollapsed }">
              <polyline points="9 18 15 12 9 6"></polyline>
            </svg>
            <span class="eyebrow-label">{{ t('sidebar.standaloneSessions') }}</span>
            <span class="eyebrow-count">{{ standaloneSessions.length }}</span>
          </div>
          <CollapseDrawer>
            <ul v-if="!standaloneCollapsed && standaloneSessions.length > 0" class="session-list standalone-session-list">
            <li
              v-for="session in standaloneSessions"
              :key="session.id"
              :class="[
                'session-item',
                {
                  active: appView.isChatView && session.id === sessionStore.activeSessionId,
                  'is-pinned': isSessionPinned(session),
                  'is-menu-open': isSessionMenuOpen(session.id),
                  'is-editing': editingSessionId === session.id,
                },
              ]"
              @click="editingSessionId !== session.id && switchToSession(session.id)"
              @contextmenu.prevent="openSessionMenuAtCursor(session, $event)"
            >
              <div class="session-main-row">
                <StatusIndicator
                  v-if="sessionLightStates[session.id]"
                  class="session-state-indicator"
                  :state="sessionLightStates[session.id]"
                  :size="12"
                />
                <svg
                  v-if="isSessionPinned(session) && editingSessionId !== session.id"
                  class="session-pin-badge"
                  viewBox="0 0 24 24"
                  width="10"
                  height="10"
                  fill="currentColor"
                  aria-hidden="true"
                >
                  <path d="M16 3l5 5-2 2-2.2-.6-3.4 3.4.6 3.7-1.5 1.5-3.8-3.8-4.7 4.7-1.4-1.4 4.7-4.7-3.8-3.8 1.5-1.5 3.7.6 3.4-3.4L14 5l2-2z"></path>
                </svg>
                <input
                  v-if="editingSessionId === session.id"
                  ref="sessionRenameInputRef"
                  v-model="editingTitle"
                  class="session-title-input"
                  maxlength="30"
                  @click.stop
                  @keydown.enter.prevent="submitRenameSession(session.id)"
                  @keydown.esc.prevent="cancelRenameSession"
                  @blur="submitRenameSession(session.id)"
                />
                <span v-else class="session-title" :title="session.title">{{ session.title }}</span>
                <div v-if="editingSessionId !== session.id" class="session-actions">
                  <button
                    type="button"
                    class="session-action-btn session-pin-btn"
                    :class="{ pinned: isSessionPinned(session) }"
                    :title="isSessionPinned(session) ? t('sidebar.unpin') : t('sidebar.pin')"
                    :aria-label="isSessionPinned(session) ? t('sidebar.unpin') : t('sidebar.pin')"
                    @click="togglePinSession(session, $event)"
                  >
                    <svg viewBox="0 0 24 24" width="12" height="12" :fill="isSessionPinned(session) ? 'currentColor' : 'none'" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                      <line x1="12" y1="17" x2="12" y2="22"></line>
                      <path d="M5 17h14v-1.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V6h1a2 2 0 0 0 0-4H8a2 2 0 0 0 0 4h1v4.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24Z"></path>
                    </svg>
                  </button>
                  <button
                    type="button"
                    class="session-action-btn session-archive-btn"
                    :title="t('sidebar.delete')"
                    :aria-label="t('sidebar.delete')"
                    @click="deleteSession(session, $event)"
                  >
                    <svg viewBox="0 0 24 24" width="12" height="12" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                      <rect width="20" height="5" x="2" y="3" rx="1"></rect>
                      <path d="M4 8v11a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8"></path>
                      <path d="M10 12h4"></path>
                    </svg>
                  </button>
                  <button
                    type="button"
                    class="session-action-btn session-more-btn"
                    :class="{ open: isSessionMenuOpen(session.id) }"
                    :title="t('sidebar.sessionMoreActions')"
                    :aria-label="t('sidebar.sessionMoreActions')"
                    aria-haspopup="menu"
                    :aria-expanded="isSessionMenuOpen(session.id)"
                    @click="toggleSessionMenu(session, $event)"
                  >
                    <svg viewBox="0 0 24 24" width="12" height="12" fill="currentColor" aria-hidden="true">
                      <circle cx="5" cy="12" r="1.75"></circle>
                      <circle cx="12" cy="12" r="1.75"></circle>
                      <circle cx="19" cy="12" r="1.75"></circle>
                    </svg>
                  </button>
                </div>
              </div>
            </li>
          </ul>
          </CollapseDrawer>
        </section>
      </div>
      </div>

      <div class="sidebar-footer">
        <button type="button" class="footer-action" @click="emit('open-settings')" :title="t('sidebar.settingsTitle')">
          <svg viewBox="0 0 24 24" width="15" height="15" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round">
            <circle cx="12" cy="12" r="3"></circle>
            <path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 0 1 0 2.83 2 2 0 0 1-2.83 0l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 0 1-2 2 2 2 0 0 1-2-2v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 0 1-2.83 0 2 2 0 0 1 0-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 0 1-2-2 2 2 0 0 1 2-2h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 0 1 0-2.83 2 2 0 0 1 2.83 0l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 0 1 2-2 2 2 0 0 1 2 2v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 0 1 2.83 0 2 2 0 0 1 0 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 0 1 2 2 2 2 0 0 1-2 2h-.09a1.65 1.65 0 0 0-1.51 1z"></path>
          </svg>
          <span>{{ t('sidebar.settings') }}</span>
        </button>
        <SidebarMemoryMenu
          v-if="prefs.showMemoryIndicator"
          :sidebar-collapsed="props.collapsed"
        />
      </div>
    </div>

    <GitHubCloneModal
      :open="showCloneModal"
      @close="showCloneModal = false"
    />

    <!-- 项目行「···」上下文浮动菜单：经 Teleport 挂载到 body，避免被侧栏滚动容器与双层吸顶裁切 -->
    <Teleport to="body">
      <div
        v-if="activeProjectMenu"
        ref="projectMenuEl"
        class="project-context-menu"
        role="menu"
        :style="{ top: `${activeProjectMenu.top}px`, left: `${activeProjectMenu.left}px` }"
      >
        <button
          type="button"
          class="project-menu-item"
          :class="{ active: isGitActiveProject(activeProjectMenu.project) }"
          role="menuitem"
          :title="t('sidebar.openProjectGit')"
          @click="triggerMenuOpenGit"
        >
          <svg viewBox="0 0 24 24" width="13" height="13" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <line x1="6" y1="3" x2="6" y2="15"></line>
            <circle cx="18" cy="6" r="3"></circle>
            <circle cx="6" cy="18" r="3"></circle>
            <path d="M18 9a9 9 0 0 1-9 9"></path>
          </svg>
          <span>{{ t('sidebar.openProjectGitShort') }}</span>
        </button>
        <button
          type="button"
          class="project-menu-item"
          role="menuitem"
          @click="triggerMenuRenameProject"
        >
          <svg viewBox="0 0 24 24" width="13" height="13" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="M12 20h9"></path>
            <path d="M16.5 3.5a2.12 2.12 0 1 1 3 3L7 19l-4 1 1-4 12.5-12.5z"></path>
          </svg>
          <span>{{ t('sidebar.renameProject') }}</span>
        </button>
        <div class="project-menu-divider" role="separator"></div>
        <button
          type="button"
          class="project-menu-item danger"
          role="menuitem"
          :title="t('sidebar.deleteProjectHint')"
          @click="triggerMenuCloseProject"
        >
          <svg viewBox="0 0 24 24" width="13" height="13" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <rect width="20" height="5" x="2" y="3" rx="1"></rect>
            <path d="M4 8v11a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8"></path>
            <path d="M10 12h4"></path>
          </svg>
          <span>{{ t('sidebar.deleteProject') }}</span>
        </button>
      </div>
    </Teleport>

    <!-- 会话行「···」上下文浮动菜单：收口对话信息、重命名与彻底删除 -->
    <Teleport to="body">
      <div
        v-if="activeSessionMenu"
        ref="sessionMenuEl"
        class="project-context-menu session-context-menu"
        role="menu"
        :style="{ top: `${activeSessionMenu.top}px`, left: `${activeSessionMenu.left}px` }"
      >
        <button
          type="button"
          class="project-menu-item"
          role="menuitem"
          @click="triggerSessionMenuInfo"
        >
          <svg viewBox="0 0 24 24" width="13" height="13" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <circle cx="12" cy="12" r="10"></circle>
            <line x1="12" y1="16" x2="12" y2="12"></line>
            <line x1="12" y1="8" x2="12.01" y2="8"></line>
          </svg>
          <span>{{ t('sidebar.sessionInfo') }}</span>
        </button>
        <button
          type="button"
          class="project-menu-item"
          role="menuitem"
          @click="triggerSessionMenuRename"
        >
          <svg viewBox="0 0 24 24" width="13" height="13" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="M12 20h9"></path>
            <path d="M16.5 3.5a2.12 2.12 0 1 1 3 3L7 19l-4 1 1-4 12.5-12.5z"></path>
          </svg>
          <span>{{ t('sidebar.rename') }}</span>
        </button>
        <div class="project-menu-divider" role="separator"></div>
        <button
          type="button"
          class="project-menu-item danger"
          role="menuitem"
          @click="triggerSessionMenuPurge"
        >
          <svg viewBox="0 0 24 24" width="13" height="13" stroke="currentColor" stroke-width="2" fill="none" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <polyline points="3 6 5 6 21 6"></polyline>
            <path d="M19 6l-1 14a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2L5 6"></path>
            <path d="M10 11v6"></path>
            <path d="M14 11v6"></path>
            <path d="M9 6V4a1 1 0 0 1 1-1h4a1 1 0 0 1 1 1v2"></path>
          </svg>
          <span>{{ t('sidebar.purgeSession') }}</span>
        </button>
      </div>
    </Teleport>

    <!-- 对话信息轻量弹窗：集中展示日期、Token 明细、消息数、模型预设与工作目录 -->
    <SessionInfoModal
      :session="inspectingSession"
      :profile-name="inspectingProfileName"
      @close="closeSessionInfo"
    />

    <!-- 关闭项目二次确认弹窗：避免危险操作在窄侧栏内直接触发误删或撑爆行宽 -->
    <ConfirmModal
      :open="!!pendingCloseProject"
      :title="t('sidebar.deleteProject')"
      :message="t('sidebar.closeProjectConfirm', { name: pendingCloseProject?.name ?? '' })"
      :confirm-text="t('sidebar.deleteProject')"
      confirm-kind="danger"
      :loading="closingProject"
      @confirm="confirmCloseProject"
      @cancel="cancelCloseProject"
    />

    <!-- 彻底删除会话二次确认弹窗：明确警示永久不可恢复 -->
    <ConfirmModal
      :open="!!pendingPurgeSession"
      :title="t('sidebar.purgeSessionTitle')"
      :message="t('sidebar.purgeSessionConfirm', { name: pendingPurgeSession?.title ?? '' })"
      :warning="t('sidebar.purgeSessionWarning')"
      :confirm-text="t('sidebar.purgeSession')"
      confirm-kind="danger"
      :loading="purgingSession"
      @confirm="confirmPurgeSession"
      @cancel="cancelPurgeSession"
    />
  </div>

</template>

<style scoped>
.sidebar {
  width: 250px;
  background: var(--bg-sidebar);
  border-right: 1px solid var(--glass-border-subtle);
  display: flex;
  flex-direction: column;
  overflow: hidden;
  padding: 10px 8px;
  transition: width 0.25s ease, padding 0.25s ease;
  flex-shrink: 0;
  /* 创建独立层叠上下文，将内部双层吸顶条的 z-index(3/4) 约束在侧边栏内，避免泄露到主内容区上方 */
  isolation: isolate;
}

.sidebar.collapsed {
  width: 0;
  padding: 0;
  border-right: none;
  overflow: hidden;
}

.sidebar-content {
  min-width: 234px;
  height: 100%;
  min-height: 0;
  display: flex;
  flex-direction: column;
}

/* 顶部固定功能区：与中间滚动列表分离，底部用 1px 细线收口 */
.sidebar-top {
  flex-shrink: 0;
  padding: 0 2px 8px;
  border-bottom: 1px solid var(--glass-border-subtle);
}

.sidebar-main {
  flex: 1;
  min-height: 0;
  overflow-y: auto;
  overflow-x: hidden;
  padding: 0 2px 12px 0;
}

.sidebar-main::-webkit-scrollbar {
  width: 6px;
}

.sidebar-main::-webkit-scrollbar-thumb {
  background: var(--glass-border);
  border-radius: 999px;
}

.sidebar-footer {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-shrink: 0;
  padding: 10px 4px 0;
  border-top: 1px solid var(--glass-border-subtle);
}

.footer-action {
  min-width: 0;
  height: 32px;
  flex: 1;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  gap: 8px;
  border-radius: var(--radius-md);
  border: 1px solid transparent;
  background: transparent;
  color: var(--text-muted);
  cursor: pointer;
  font-size: 0.78rem;
  font-weight: 500;
  transition: all var(--transition-fast);
  -webkit-app-region: no-drag;
}

.footer-action.icon-only {
  flex: 0 0 34px;
}

.footer-action:hover {
  color: var(--text-main);
  background: var(--glass-bg-light);
  border-color: var(--glass-border-subtle);
}

.sidebar-section {
  display: flex;
  flex-direction: column;
  margin-bottom: 8px;
}

.sidebar-section + .sidebar-section {
  border-top: 1px solid var(--glass-border-subtle);
  padding-top: 16px;
}

.sidebar-title {
  font-size: 0.75rem;
  font-weight: 600;
  color: var(--text-soft);
  padding: 4px 12px 8px;
  letter-spacing: 0.05em;
  display: flex;
  justify-content: space-between;
  align-items: center;
  flex-shrink: 0;
  text-transform: uppercase;
}

.session-btn-group {
  display: flex;
  flex-direction: column;
  gap: 1px;
  margin: 0 2px;
}

.new-session-btn {
  background: transparent;
  border: 1px solid transparent;
  color: var(--text-soft);
  cursor: pointer;
  padding: 6px 9px;
  display: flex;
  align-items: center;
  gap: 9px;
  width: 100%;
  border-radius: var(--radius-md);
  font-size: 0.82rem;
  font-weight: 500;
  transition: background var(--transition-fast), border-color var(--transition-fast), color var(--transition-fast), box-shadow var(--transition-fast);
  -webkit-app-region: no-drag;
  text-align: left;
}

/* 主入口「新建对话」：在浅灰侧栏上以微抬升白卡突出层级，其余导航项保持无边框轻盈感 */
.primary-new-btn {
  background: var(--bg-panel);
  border-color: var(--glass-border-subtle);
  color: var(--text-main);
  font-weight: 600;
  margin-bottom: 5px;
  box-shadow: 0 1px 2px rgba(0, 0, 0, 0.03);
}

.primary-new-btn:hover {
  background: var(--bg-panel);
  border-color: var(--glass-border);
  box-shadow: var(--shadow-sm);
}

.new-session-btn span {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.new-session-btn:not(.primary-new-btn):hover,
.project-btn:hover {
  background: var(--surface-1);
  border-color: transparent;
  color: var(--text-main);
}

/* 视图入口按钮（技能管理 / 归档）的选中态 = “当前处于该视图”，样式与聊天视图下会话项的选中态同源，
   两者互斥由内容区视图决定：进入技能视图 / 归档页时聊天视图的会话高亮前提不再成立 */
.skill-btn.active,
.archive-btn.active {
  background: var(--bg-panel);
  border-color: var(--glass-border-subtle);
  color: var(--text-main);
  font-weight: 600;
  box-shadow: 0 1px 2px rgba(0, 0, 0, 0.04);
  box-shadow: var(--shadow-sm);
}

/* 归档入口的数量徽标：弱化处理——虚线边 + 弱字色，读作“不活跃存量”，
   不与按钮文字抢视线；数量为 0 时模板直接不渲染 */
.archive-count {
  margin-left: auto;
  flex-shrink: 0;
  padding: 1px 6px;
  font-size: 0.65rem;
  font-family: var(--font-mono);
  border-radius: 10px;
  border: 1px dashed var(--glass-border-subtle);
  color: var(--text-faint);
}

.project-header {
  display: flex;
  align-items: center;
  gap: 4px;
  padding: 8px 12px 8px 0;
  margin: 6px 0 2px;
  border-radius: var(--radius-md);
  cursor: pointer;
  color: var(--text-muted);
  font-size: 0.85rem;
  font-weight: 600;
  transition: all var(--transition-fast);
  border: 1px solid transparent;
}

body.dark-mode .project-header {
  color: rgba(255, 255, 255, 0.7);
}

.standalone-header {
  cursor: pointer;
}

.project-header:not(.standalone-header):hover,
.project-header:not(.standalone-header).is-menu-open {
  background: var(--glass-bg-light);
  border-color: var(--glass-border-subtle);
  color: var(--text-main);
}

.project-chevron {
  flex-shrink: 0;
  transition: transform 220ms cubic-bezier(0.22, 1, 0.36, 1);
}

.project-chevron.collapsed {
  transform: rotate(0deg);
}

.project-chevron:not(.collapsed) {
  transform: rotate(90deg);
}

.project-icon {
  flex-shrink: 0;
  opacity: 0.85;
}

.project-name {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.project-count {
  flex-shrink: 0;
  font-size: 0.65rem;
  font-family: var(--font-mono);
  font-variant-numeric: tabular-nums;
  background: var(--glass-bg-light);
  color: var(--text-muted);
  padding: 1px 6px;
  border-radius: 10px;
  border: 1px solid var(--glass-border-subtle);
}

/* 悬停、菜单展开或重命名编辑态下隐藏数量徽标，将横向空间让给操作按钮或输入框 */
.project-header:not(.standalone-header):hover .project-count,
.project-header:not(.standalone-header).is-menu-open .project-count,
.project-header:not(.standalone-header).is-editing .project-count {
  display: none;
}

.project-new-btn,
.project-more-btn {
  display: none;
  flex-shrink: 0;
  width: 20px;
  height: 20px;
  padding: 0;
  background: var(--glass-bg-light);
  border: 1px solid var(--glass-border-subtle);
  color: var(--text-muted);
  cursor: pointer;
  border-radius: var(--radius-md);
  align-items: center;
  justify-content: center;
  -webkit-app-region: no-drag;
  transition: all var(--transition-fast);
}

.project-header:not(.standalone-header):not(.is-editing):hover .project-new-btn,
.project-header:not(.standalone-header):not(.is-editing):hover .project-more-btn,
.project-header:not(.standalone-header):not(.is-editing).is-menu-open .project-new-btn,
.project-header:not(.standalone-header):not(.is-editing).is-menu-open .project-more-btn {
  display: inline-flex;
}

.project-new-btn:hover,
.project-more-btn:hover,
.project-more-btn.open {
  color: var(--text-main);
  background: color-mix(in srgb, var(--text-muted) 14%, transparent);
  border-color: color-mix(in srgb, var(--text-muted) 24%, transparent);
}

/* 项目行「···」定位浮层菜单：视觉与 GitLogTab 分支上下文菜单保持一致 */
.project-context-menu {
  position: fixed;
  z-index: 1200;
  width: 172px;
  padding: 5px;
  border-radius: 9px;
  background: var(--surface-overlay);
  border: 1px solid var(--border-color);
  box-shadow: var(--shadow-lg);
  display: flex;
  flex-direction: column;
  gap: 2px;
}

.project-menu-item {
  width: 100%;
  padding: 6px 9px;
  border: none;
  border-radius: 6px;
  background: transparent;
  color: var(--text-main);
  font-size: 0.77rem;
  font-weight: 500;
  text-align: left;
  cursor: pointer;
  display: flex;
  align-items: center;
  gap: 8px;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  transition: background var(--transition-fast), color var(--transition-fast);
}

.project-menu-item svg {
  flex-shrink: 0;
  opacity: 0.82;
}

.project-menu-item span {
  overflow: hidden;
  text-overflow: ellipsis;
}

.project-menu-item:hover {
  background: var(--surface-1);
}

.project-menu-item.active {
  color: var(--accent-blue);
}

.project-menu-item.danger {
  color: var(--accent-red);
}

.project-menu-item.danger:hover {
  background: color-mix(in srgb, var(--accent-red) 10%, transparent);
}

.project-menu-divider {
  height: 1px;
  margin: 3px 4px;
  background: var(--glass-border-subtle);
}

.project-session-list {
  margin-left: 20px;
  border-left: 1px solid var(--glass-border-subtle);
  padding-left: 12px;
}

.project-new-session-item {
  padding: 4px 12px;
}

.project-new-session-btn {
  display: flex;
  align-items: center;
  gap: 8px;
  width: 100%;
  padding: 6px 0;
  border: 1px dashed transparent;
  border-radius: var(--radius-md);
  background: transparent;
  color: var(--text-muted);
  cursor: pointer;
  font-size: 0.78rem;
  transition: all var(--transition-fast);
}

.project-new-session-btn:hover {
  color: var(--text-main);
  border-color: var(--glass-border-subtle);
}

.standalone-header {
  cursor: pointer;
}

/* ── 会话列表三级视觉层级与双层吸顶 ────────────────────────────
   一级（分区眉标：项目 / 独立会话）：height 固定 28px，sticky top: 0、z-index: 4、实心侧栏底遮挡下方滚动条目；
   二级（具体项目实体：cc-switch / JarvisAgent）：外包 .project-sticky-wrap 吸顶在 top: 28px、z-index: 3，
     在展开长会话列表向下滚动时始终清晰指明所属项目，滚至下一项目时自然顶出替换；
   三级（会话条目）：项目会话带左侧竖向导引树线，独立会话平铺展示。 */
.sidebar-group-section {
  display: flex;
  flex-direction: column;
}

.projects-group-section {
  padding-top: 4px;
}

.standalone-group-section.has-divider {
  margin-top: 10px;
  padding-top: 6px;
  border-top: 1px solid var(--glass-border-subtle);
}

.projects-group-body {
  display: flex;
  flex-direction: column;
}

.project-block {
  display: flex;
  flex-direction: column;
}

.project-block + .project-block {
  padding-top: 2px;
}

/* 二级吸顶遮罩壳：全宽实心 --bg-sidebar 彻底遮挡滚过其下的白底会话卡片，避免圆角缝隙透底 */
.project-sticky-wrap {
  position: sticky;
  top: 28px;
  z-index: 3;
  background: var(--bg-sidebar);
  padding: 1px 0;
}

.sidebar-section-eyebrow {
  display: flex;
  align-items: center;
  gap: 5px;
  margin: 0;
  padding: 0 8px;
  height: 28px;
  box-sizing: border-box;
  color: var(--text-faint);
  font-size: 0.69rem;
  font-weight: 600;
  letter-spacing: 0.06em;
  text-transform: uppercase;
  cursor: pointer;
  user-select: none;
  transition: color var(--transition-fast);
}

.sidebar-section-eyebrow.sticky-eyebrow {
  position: sticky;
  top: 0;
  z-index: 4;
  background: var(--bg-sidebar);
}

.sidebar-section-eyebrow:hover {
  color: var(--text-muted);
}

.eyebrow-label {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.eyebrow-count {
  font-family: var(--font-mono);
  font-size: 0.66rem;
  font-weight: 500;
  font-variant-numeric: tabular-nums;
  opacity: 0.85;
}

.project-header.project-group-header {
  padding: 6px 8px;
  margin: 0 2px;
  font-size: 0.82rem;
  font-weight: 500;
  color: var(--text-soft);
}

.project-header.project-group-header .project-icon {
  color: var(--text-muted);
}

/* 当前聊天会话所属项目：文件夹图标与标题呈温和绿色语义，呼应主区沙箱项目徽标 */
.project-header.project-group-header.is-chat-active {
  color: var(--text-main);
  font-weight: 600;
}

.project-header.project-group-header.is-chat-active .project-icon {
  color: var(--accent-green);
  opacity: 1;
}

/* 当前 Git 工作台正在查看的项目：实心白卡 + 轻蓝描边，左右联动一目了然 */
.project-header.project-group-header.is-git-active {
  background: var(--bg-panel);
  border-color: color-mix(in srgb, var(--accent-blue) 38%, var(--glass-border-subtle));
  color: var(--text-main);
  font-weight: 600;
  box-shadow: var(--shadow-sm);
}

.project-header.project-group-header.is-git-active .project-icon {
  color: var(--accent-blue);
  opacity: 1;
}

.standalone-session-list {
  padding: 2px 2px 0;
}

.standalone-session-list .session-item {
  padding-left: 12px;
}

.session-empty-state {
  margin: 4px 12px 8px;
  padding: 10px;
  color: var(--text-muted);
  border: 1px dashed var(--glass-border-subtle);
  border-radius: var(--radius-md);
  font-size: 0.74rem;
  text-align: center;
}

.session-list {
  list-style: none;
  padding: 0 0 0 10px;
  margin: 0;
  display: flex;
  flex-direction: column;
  gap: 2px;
}

.session-item {
  padding: 5px 8px 5px 10px;
  font-size: 0.79rem;
  font-weight: 400;
  border-radius: var(--radius-md);
  display: flex;
  align-items: center;
  cursor: pointer;
  color: var(--text-muted);
  transition: background var(--transition-fast), border-color var(--transition-fast), color var(--transition-fast);
  position: relative;
  background: transparent;
  border: 1px solid transparent;
}

.session-main-row {
  display: flex;
  align-items: center;
  width: 100%;
  min-width: 0;
  min-height: 24px;
  gap: 4px;
}

.session-item:hover,
.session-item.is-menu-open {
  background: var(--glass-bg-light);
  border-color: var(--glass-border-subtle);
  color: var(--text-main);
}
.session-item.active {
  background: var(--glass-bg);
  border-color: var(--glass-border);
  color: var(--text-main);
  font-weight: 600;
  box-shadow: var(--shadow-sm);
}

body.dark-mode .session-item.active {
  color: rgba(255, 255, 255, 0.95);
}

/* 会话行的状态图标：使用统一线性 SVG（StatusIndicator），紧排在标题文字前 */
.session-state-indicator {
  flex-shrink: 0;
}

/* 已固定会话的轻量常驻标识：温和蓝色图钉，不干扰标题主阅读 */
.session-pin-badge {
  flex-shrink: 0;
  color: var(--accent-blue);
  opacity: 0.78;
}

.session-title {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.session-title-input {
  flex: 1;
  min-width: 0;
  background: var(--glass-bg-light);
  border: 1px solid var(--glass-border);
  color: var(--text-main);
  border-radius: var(--radius-sm);
  padding: 3px 8px;
  font-size: 0.8rem;
}

.session-title-input:focus {
  outline: none;
  border-color: var(--accent-blue);
}

/* 会话行悬停操作区：固定 / 归档 / 更多（···），采用紧凑无框 20x20 图标，与项目行对齐 */
.session-actions {
  display: none;
  align-items: center;
  gap: 2px;
  flex-shrink: 0;
  margin-left: 2px;
}

.session-item:not(.is-editing):hover .session-actions,
.session-item:not(.is-editing).is-menu-open .session-actions {
  display: inline-flex;
  animation: fadeIn var(--transition-fast);
}

.session-action-btn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: 20px;
  height: 20px;
  padding: 0;
  background: transparent;
  border: 1px solid transparent;
  border-radius: 5px;
  color: var(--text-muted);
  cursor: pointer;
  flex-shrink: 0;
  -webkit-app-region: no-drag;
  transition: background var(--transition-fast), border-color var(--transition-fast), color var(--transition-fast);
}

.session-action-btn:hover,
.session-more-btn.open {
  color: var(--text-main);
  background: color-mix(in srgb, var(--text-muted) 14%, transparent);
  border-color: color-mix(in srgb, var(--text-muted) 24%, transparent);
}

.session-pin-btn.pinned {
  color: var(--accent-blue);
}

.session-pin-btn:hover {
  color: var(--accent-blue);
  background: color-mix(in srgb, var(--accent-blue) 12%, transparent);
  border-color: color-mix(in srgb, var(--accent-blue) 26%, transparent);
}

.session-archive-btn:hover {
  color: var(--accent-red);
  background: color-mix(in srgb, var(--accent-red) 12%, transparent);
  border-color: color-mix(in srgb, var(--accent-red) 26%, transparent);
}

@keyframes fadeIn {
  from { opacity: 0; transform: scale(0.92); }
  to { opacity: 1; transform: scale(1); }
}

@keyframes spin {
  100% { transform: rotate(360deg); }
}
.spin {
  animation: spin 2s linear infinite;
}
</style>
