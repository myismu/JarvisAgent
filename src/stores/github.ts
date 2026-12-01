/**
 * # github.ts — GitHub 账号登录、Device Flow 设备流与仓库发布状态管理（Pinia Store）
 *
 * 集中管理 GitHub 登录态、进行中的设备码验证码与倒计时、Tauri `github-auth-changed` 实时推送订阅，
 * 以及「一键同步到 Git 全局配置」和「一键发布本地仓库到 GitHub」动作，供设置页「账号」与 Git 弹窗共享。
 *
 * ## Key Exports
 * - `useGitHubStore`: GitHub 认证与发布 Store
 *
 * ## Dependencies
 * - Internal: `@/api`, `@/types`, `@/composables/useToast`
 * - External: `pinia`
 */
import { defineStore } from "pinia";
import { computed, ref } from "vue";
import type { UnlistenFn } from "@tauri-apps/api/event";
import {
  gitSetIdentity,
  githubCancelDeviceLogin,
  githubGetAuthState,
  githubLogout,
  githubOpenUrl,
  githubPublishRepo,
  githubRefreshProfile,
  githubSetClientId,
  githubStartDeviceLogin,
  listenTyped,
} from "../api";
import { showToast } from "../composables/useToast";
import type {
  GitHubAuthChangedEvent,
  GitHubAuthState,
  GitHubDeviceFlowView,
  GitHubPublishResult,
} from "../types";

export const useGitHubStore = defineStore("github", () => {
  const authState = ref<GitHubAuthState>({
    loggedIn: false,
    profile: null,
    pendingFlow: null,
    clientId: "",
    customClientId: false,
    hasRepoScope: false,
  });

  const loading = ref(false);
  const busyAction = ref<string | null>(null);
  const lastAuthNotice = ref<string | null>(null);
  const remainingSecs = ref(0);

  let unlistenAuth: UnlistenFn | null = null;
  let listenerInitializing: Promise<void> | null = null;
  let countdownTimer: ReturnType<typeof setInterval> | null = null;

  const loggedIn = computed(() => authState.value.loggedIn);
  const profile = computed(() => authState.value.profile ?? null);
  const pendingFlow = computed(() => authState.value.pendingFlow ?? null);
  const hasRepoScope = computed(() => authState.value.hasRepoScope);

  function stopCountdown() {
    if (countdownTimer !== null) {
      clearInterval(countdownTimer);
      countdownTimer = null;
    }
    remainingSecs.value = 0;
  }

  function syncCountdown(flow: GitHubDeviceFlowView | null | undefined) {
    stopCountdown();
    if (!flow) return;
    const update = () => {
      const now = Math.floor(Date.now() / 1000);
      const diff = Math.max(0, flow.expiresAt - now);
      remainingSecs.value = diff;
      if (diff <= 0) {
        stopCountdown();
      }
    };
    update();
    countdownTimer = setInterval(update, 1000);
  }

  function applyAuthState(next: GitHubAuthState) {
    authState.value = next;
    syncCountdown(next.pendingFlow);
  }

  function handleAuthChangedEvent(payload: GitHubAuthChangedEvent) {
    applyAuthState(payload.state);
    if (payload.status === "authorized") {
      lastAuthNotice.value = null;
      if (payload.message) {
        showToast(payload.message, "info");
      }
    } else if (
      payload.status === "expired" ||
      payload.status === "denied" ||
      payload.status === "error"
    ) {
      lastAuthNotice.value = payload.message ?? null;
      if (payload.message) {
        showToast(payload.message, "error");
      }
    } else if (payload.status === "logged_out") {
      lastAuthNotice.value = null;
      if (payload.message) {
        showToast(payload.message, "info");
      }
    } else if (payload.status === "cancelled") {
      lastAuthNotice.value = null;
    }
  }

  /** 幂等订阅后端 `github-auth-changed` 推送事件（支持 HMR 与多组件共享） */
  async function ensureListening() {
    if (unlistenAuth) return;
    if (listenerInitializing) {
      await listenerInitializing;
      return;
    }
    listenerInitializing = listenTyped("github-auth-changed", (event) => {
      handleAuthChangedEvent(event.payload);
    })
      .then((unlisten) => {
        unlistenAuth = unlisten;
      })
      .catch(() => {
        // 单测或非 Tauri 环境下忽略事件监听失败
      })
      .finally(() => {
        listenerInitializing = null;
      });
    await listenerInitializing;
  }

  async function loadAuthState(): Promise<GitHubAuthState> {
    await ensureListening();
    loading.value = true;
    try {
      const next = await githubGetAuthState();
      applyAuthState(next);
      return next;
    } finally {
      loading.value = false;
    }
  }

  /** 发起 GitHub Device Flow 登录：拿到 8 位验证码并尝试自动拉起浏览器验证页 */
  async function startDeviceLogin(autoOpenBrowser = true): Promise<GitHubDeviceFlowView> {
    await ensureListening();
    busyAction.value = "startLogin";
    lastAuthNotice.value = null;
    try {
      const flow = await githubStartDeviceLogin();
      authState.value = {
        ...authState.value,
        pendingFlow: flow,
      };
      syncCountdown(flow);
      if (autoOpenBrowser) {
        void githubOpenUrl(flow.verificationUri).catch(() => {
          // 浏览器拉起失败时用户仍可点击按钮手动打开
        });
      }
      return flow;
    } finally {
      busyAction.value = null;
    }
  }

  async function cancelDeviceLogin(): Promise<GitHubAuthState> {
    busyAction.value = "cancelLogin";
    try {
      const next = await githubCancelDeviceLogin();
      applyAuthState(next);
      return next;
    } finally {
      busyAction.value = null;
    }
  }

  async function refreshProfile(): Promise<GitHubAuthState> {
    busyAction.value = "refreshProfile";
    try {
      const next = await githubRefreshProfile();
      applyAuthState(next);
      return next;
    } finally {
      busyAction.value = null;
    }
  }

  async function logout(): Promise<GitHubAuthState> {
    busyAction.value = "logout";
    try {
      const next = await githubLogout();
      applyAuthState(next);
      return next;
    } finally {
      busyAction.value = null;
    }
  }

  async function saveCustomClientId(clientId: string | null): Promise<GitHubAuthState> {
    busyAction.value = "saveClientId";
    try {
      const next = await githubSetClientId(clientId);
      applyAuthState(next);
      return next;
    } finally {
      busyAction.value = null;
    }
  }

  async function openExternalUrl(url: string) {
    await githubOpenUrl(url);
  }

  /** 将选中的 GitHub 用户名与邮箱一键写入本机 Git 全局配置（即使当前未打开任何 Git 仓库也可执行） */
  async function syncToGlobalGitIdentity(
    name: string,
    email: string,
    workingDir = "",
  ) {
    busyAction.value = "syncGitIdentity";
    try {
      return await gitSetIdentity(workingDir, name, email, "global");
    } finally {
      busyAction.value = null;
    }
  }

  /** 一键发布本地 Git 仓库到 GitHub（建库 + 绑定 origin + 首次推送） */
  async function publishRepo(
    workingDir: string,
    name: string,
    description: string | null,
    isPrivate: boolean,
  ): Promise<GitHubPublishResult> {
    busyAction.value = "publish";
    try {
      return await githubPublishRepo(workingDir, name, description, isPrivate);
    } finally {
      busyAction.value = null;
    }
  }

  return {
    authState,
    loggedIn,
    profile,
    pendingFlow,
    hasRepoScope,
    loading,
    busyAction,
    lastAuthNotice,
    remainingSecs,
    ensureListening,
    loadAuthState,
    startDeviceLogin,
    cancelDeviceLogin,
    refreshProfile,
    logout,
    saveCustomClientId,
    openExternalUrl,
    syncToGlobalGitIdentity,
    publishRepo,
  };
});
