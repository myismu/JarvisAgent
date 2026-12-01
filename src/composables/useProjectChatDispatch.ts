/**
 * # useProjectChatDispatch.ts — 项目研发任务向 Jarvis 新对话派发编排
 *
 * 供 Git/GitHub 工作台各联动入口（PR AI 审查修复、Issue 派发、Actions CI 失败日志排错）复用：
 * 派发前自动切入当前项目下的空白新会话，避免把新任务塞进带有大量历史上下文的旧对话里，
 * 同时保持项目工作目录绑定不变（不经 null 抖动，避免误触发 Git/GitHub 视图重置）。
 *
 * ## Key Exports
 * - `normalizeDirPath()`: 路径归一化工具（兼容 Windows 大小写、反斜杠与尾随斜杠）
 * - `useProjectChatDispatch()`: 返回 `dispatchPromptToNewProjectChat` 派发方法
 *
 * ## Dependencies
 * - Internal: `@/api`, `@/stores/session`, `@/stores/chat`, `@/stores/appView`, `@/composables/useWindow`
 */
import {
  clearActiveSessionId,
  getConfig,
  getSessionMeta,
  listProjects,
  openProject,
  saveConfig,
} from "../api";
import { useAppViewStore } from "../stores/appView";
import { useChatStore } from "../stores/chat";
import { useSessionStore } from "../stores/session";
import { useWindow } from "./useWindow";

/** 归一化本地目录路径用于跨分隔符/大小写比对 */
export function normalizeDirPath(dir: string | null | undefined): string {
  const trimmed = (dir ?? "").trim();
  if (!trimmed) return "";
  return trimmed.replace(/\\/g, "/").replace(/\/+$/, "").toLowerCase();
}

export function useProjectChatDispatch() {
  const session = useSessionStore();
  const chat = useChatStore();
  const appView = useAppViewStore();
  const { notifyMonitorSessionChanged } = useWindow();

  /** 根据目标工作目录定位所属项目 ID；若尚未注册则兜底尝试读取当前会话或注册项目 */
  async function resolveProjectBinding(
    targetDir: string | null,
  ): Promise<{ projectId: string | null; workingDir: string | null }> {
    if (!targetDir) {
      return { projectId: session.pendingProjectId, workingDir: null };
    }
    const normalizedTarget = normalizeDirPath(targetDir);

    try {
      const projects = await listProjects();
      const matched = projects.find((p) => normalizeDirPath(p.path) === normalizedTarget);
      if (matched) {
        return { projectId: matched.id, workingDir: matched.path };
      }
    } catch {
      // 列表读取失败时继续走下方兜底路径
    }

    if (session.activeSessionId) {
      try {
        const meta = await getSessionMeta(session.activeSessionId);
        if (meta.projectId && normalizeDirPath(meta.workingDirectory) === normalizedTarget) {
          return {
            projectId: meta.projectId,
            workingDir: meta.workingDirectory || targetDir,
          };
        }
      } catch {
        // 忽略并尝试按目录注册项目
      }
    }

    try {
      const opened = await openProject(targetDir);
      return { projectId: opened.id, workingDir: opened.path };
    } catch {
      return { projectId: session.pendingProjectId, workingDir: targetDir };
    }
  }

  /**
   * 将结构化任务提示词派发到当前项目下的新对话输入框中：
   * - 若当前已位于该项目的空白待发送新会话，则直接填入草稿并切回对话页；
   * - 若当前停留在已有历史消息的旧会话（或运行中会话），先切出同项目下的干净新会话再填入草稿。
   */
  async function dispatchPromptToNewProjectChat(
    prompt: string,
    workingDir?: string | null,
  ): Promise<void> {
    const targetDir = (workingDir ?? session.workingDirectory ?? "").trim() || null;
    const isBlankPendingSession =
      session.activeSessionId === null &&
      session.currentSessionView.messages.length === 0 &&
      session.currentSessionView.status !== "RUNNING";
    const sameTargetDir = normalizeDirPath(session.workingDirectory) === normalizeDirPath(targetDir);
    const alreadyReadyForTarget =
      isBlankPendingSession && sameTargetDir && (!targetDir || session.pendingProjectId !== null);

    if (!alreadyReadyForTarget) {
      const binding = await resolveProjectBinding(targetDir);

      session.activeSessionId = null;
      try {
        await clearActiveSessionId();
      } catch {
        // 清理后端活跃会话指针失败时不阻断前端切换到新会话
      }

      try {
        const config = await getConfig();
        if (config.globalProfileId && config.activeProfileId !== config.globalProfileId) {
          config.activeProfileId = config.globalProfileId;
          await saveConfig(config);
        }
      } catch {
        // 对齐全局默认模型预设失败时保持现状
      }

      session.pendingProjectId = binding.projectId;
      // 直接保留目标工作目录而不经过 null，避免误触发 Git / GitHub 状态重置
      session.workingDirectory = binding.workingDir;
      session.resetSessionView(null);
      session.setSessionUsageTotals(null, {});
      chat.resetRenderState();
      chat.triggerRender();

      try {
        await notifyMonitorSessionChanged(null);
      } catch {
        // 监控窗口未打开或单测环境下忽略
      }
    }

    // 在新会话就绪后再写入一次性草稿并切回对话页，确保输入框准确填入草稿
    session.inputDraft = prompt;
    appView.showChat();
    if (typeof requestAnimationFrame === "function") {
      requestAnimationFrame(() => chat.forceScrollToBottom());
    }
  }

  return {
    dispatchPromptToNewProjectChat,
  };
}
