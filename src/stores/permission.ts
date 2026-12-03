import { defineStore } from "pinia";
import { ref, computed } from "vue";
import type {
  PermissionRequest,
  UserQuestionRequestEvent,
} from "../types";
import { useSessionStore } from "./session";

export const usePermissionStore = defineStore("permission", () => {
  /**
   * 待决策权限请求：按会话分组、按到达顺序排队。
   * 旧实现每会话只有一个槽位，多个子代理同时要权限时会互相覆盖，
   * 被覆盖的请求会一直等不到回答（而界面上根本看不到它）。
   */
  const permissionRequests = ref<Record<string, PermissionRequest[]>>({});
  /** 待用户回复的运行期咨询请求队列（按 sessionId 隔离，与权限队列同构） */
  const userQuestions = ref<Record<string, UserQuestionRequestEvent[]>>({});

  const permissionQueue = computed<PermissionRequest[]>(() => {
    const session = useSessionStore();
    if (!session.activeSessionId) return [];
    return permissionRequests.value[session.activeSessionId] ?? [];
  });

  /** 当前会话最早的一个待决策请求（内联卡片展示这个） */
  const permissionRequest = computed<PermissionRequest | null>(
    () => permissionQueue.value[0] ?? null
  );

  function enqueuePermission(request: PermissionRequest) {
    const sid = request.sessionId || useSessionStore().activeSessionId;
    if (!sid) return;
    const existing = permissionRequests.value[sid] ?? [];
    if (existing.some((item) => item.id === request.id)) return;
    permissionRequests.value = {
      ...permissionRequests.value,
      [sid]: [...existing, request],
    };
  }

  function removePermission(sessionId: string | null | undefined, requestId: string) {
    if (!sessionId) return;
    const existing = permissionRequests.value[sessionId] ?? [];
    const next = existing.filter((item) => item.id !== requestId);
    const map = { ...permissionRequests.value };
    if (next.length === 0) {
      delete map[sessionId];
    } else {
      map[sessionId] = next;
    }
    permissionRequests.value = map;
  }

  function clearPermissions(sessionId: string) {
    const map = { ...permissionRequests.value };
    delete map[sessionId];
    permissionRequests.value = map;
  }

  const userQuestionQueue = computed<UserQuestionRequestEvent[]>(() => {
    const session = useSessionStore();
    if (!session.activeSessionId) return [];
    return userQuestions.value[session.activeSessionId] ?? [];
  });

  /** 当前会话最早的一条待回复咨询请求 */
  const userQuestion = computed<UserQuestionRequestEvent | null>(
    () => userQuestionQueue.value[0] ?? null
  );

  function enqueueUserQuestion(request: UserQuestionRequestEvent) {
    const sid = request.sessionId || useSessionStore().activeSessionId;
    if (!sid) return;
    const existing = userQuestions.value[sid] ?? [];
    if (existing.some((item) => item.id === request.id)) return;
    userQuestions.value = {
      ...userQuestions.value,
      [sid]: [...existing, request],
    };
  }

  function removeUserQuestion(sessionId: string | null | undefined, requestId: string) {
    if (!sessionId) return;
    const existing = userQuestions.value[sessionId] ?? [];
    const next = existing.filter((item) => item.id !== requestId);
    const map = { ...userQuestions.value };
    if (next.length === 0) {
      delete map[sessionId];
    } else {
      map[sessionId] = next;
    }
    userQuestions.value = map;
  }

  function clearUserQuestions(sessionId: string) {
    const map = { ...userQuestions.value };
    delete map[sessionId];
    userQuestions.value = map;
  }

  /** 指定会话是否正在等待用户交互（权限审批或运行期咨询） */
  function isSessionWaitingForUser(sessionId: string | null | undefined): boolean {
    if (!sessionId) return false;
    return (
      (permissionRequests.value[sessionId]?.length ?? 0) > 0 ||
      (userQuestions.value[sessionId]?.length ?? 0) > 0
    );
  }

  return {
    permissionRequests,
    userQuestions,
    permissionQueue,
    permissionRequest,
    userQuestionQueue,
    userQuestion,
    enqueuePermission,
    removePermission,
    clearPermissions,
    enqueueUserQuestion,
    removeUserQuestion,
    clearUserQuestions,
    isSessionWaitingForUser,
  };
});
