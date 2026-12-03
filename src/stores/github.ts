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
  githubAiReviewPr,
  githubCancelClone,
  githubCancelDeviceLogin,
  githubCancelWorkflowRun,
  githubClearFinishedCloneTasks,
  githubCreateIssue,
  githubCreatePr,
  githubCreateRelease,
  githubDismissCloneTask,
  githubGenerateIssueDraft,
  githubGeneratePrDraft,
  githubGenerateReleaseNotes,
  githubGetAuthState,
  githubGetFailedJobLogs,
  githubGetJobLogs,
  githubGetIssueDetail,
  githubGetPrDetail,
  githubListCloneTasks,
  githubListIssues,
  githubListPrs,
  githubListRepoLabels,
  githubListRepos,
  githubListWorkflowJobs,
  githubListWorkflowRuns,
  githubLogout,
  githubOpenUrl,
  githubParseRepoFromDir,
  githubPublishRepo,
  githubRefreshProfile,
  githubSetClientId,
  githubStartClone,
  githubStartDeviceLogin,
  githubSubmitPrReview,
  listenTyped,
} from "../api";
import { i18n } from "../i18n";
import { showToast } from "../composables/useToast";
import { getGitLimitPrefs } from "../composables/usePreferences";
import type {
  AiPrReviewResult,
  GitHubAuthChangedEvent,
  GitHubAuthState,
  GitHubCloneStatus,
  GitHubCloneTask,
  GitHubDeviceFlowView,
  GitHubFailedJobLog,
  GitHubJobLog,
  GitHubInlineReviewComment,
  GitHubIssueDetail,
  GitHubIssueDraft,
  GitHubIssueLabel,
  GitHubIssueSummary,
  GitHubPrDetail,
  GitHubPrDraft,
  GitHubPrSummary,
  GitHubPublishResult,
  GitHubReleaseNotesDraft,
  GitHubReleaseResult,
  GitHubRepoItem,
  GitHubRepoRef,
  GitHubWorkflowJob,
  GitHubWorkflowRun,
} from "../types";

/** 判断克隆任务状态是否已进入不可逆终态（已完成 / 失败 / 已取消） */
function isTerminalCloneStatus(status: GitHubCloneStatus): boolean {
  return status === "completed" || status === "failed" || status === "cancelled";
}

/** 从完整目标路径解析父目录（兼容 Windows 盘符根路径如 `C:\repo` -> `C:\`） */
function extractParentDir(targetDir: string): string {
  const trimmed = targetDir.trim().replace(/[\\/]+$/, "");
  const sepIdx = Math.max(trimmed.lastIndexOf("/"), trimmed.lastIndexOf("\\"));
  if (sepIdx < 0) return "";
  if (sepIdx === 0) return "/";
  if (sepIdx === 2 && trimmed[1] === ":") return trimmed.slice(0, 3);
  return trimmed.slice(0, sepIdx);
}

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
  /** 当前登录账号可访问的 GitHub 仓库缓存列表（用于克隆弹窗检索与复用） */
  const repos = ref<GitHubRepoItem[]>([]);
  const loadingRepos = ref(false);
  const reposLoaded = ref(false);
  /** 当前项目工作区关联的 GitHub 仓库信息（用于发起 PR / 审查 / Issues / CI / Release） */
  const activeRepoDir = ref<string | null>(null);
  const currentRepoRef = ref<GitHubRepoRef | null>(null);
  const prs = ref<GitHubPrSummary[]>([]);
  const prsPage = ref(0);
  const hasMorePrs = ref(false);
  const loadingPrs = ref(false);
  const loadingMorePrs = ref(false);
  const selectedPrDetail = ref<GitHubPrDetail | null>(null);
  const loadingPrDetail = ref(false);
  const aiReviewResult = ref<AiPrReviewResult | null>(null);
  const reviewingPr = ref(false);
  const draftingPr = ref(false);
  const issues = ref<GitHubIssueSummary[]>([]);
  const issuesPage = ref(0);
  const hasMoreIssues = ref(false);
  const loadingIssues = ref(false);
  const loadingMoreIssues = ref(false);
  const selectedIssueDetail = ref<GitHubIssueDetail | null>(null);
  const loadingIssueDetail = ref(false);
  const repoLabels = ref<GitHubIssueLabel[]>([]);
  const loadingRepoLabels = ref(false);
  const draftingIssue = ref(false);
  const workflowRuns = ref<GitHubWorkflowRun[]>([]);
  const loadingWorkflowRuns = ref(false);
  /** 按运行 ID 缓存已展开查询的作业（Jobs）与步骤明细（切换仓库时自动清空防串台） */
  const workflowJobsByRun = ref<Record<number, GitHubWorkflowJob[]>>({});
  const loadingWorkflowJobsByRun = ref<Record<number, boolean>>({});
  /** 按作业 ID 缓存已拉取的 Actions 原始日志（供原位终端查看，切换仓库时自动清空） */
  const jobLogsById = ref<Record<number, GitHubJobLog>>({});
  const loadingJobLogsById = ref<Record<number, boolean>>({});
  /** 正在向 GitHub 提交取消请求的运行 ID 集合（防止同一运行重复点击触发并发 POST） */
  const cancellingRunIds = ref<Record<number, boolean>>({});
  const loadingFailedJobLog = ref(false);
  const draftingRelease = ref(false);
  /** 后台异步克隆任务列表（按启动时间倒序，供标题栏紧凑胶囊与浮层面板实时消费） */
  const cloneTasks = ref<GitHubCloneTask[]>([]);
  const startingClone = ref(false);

  let unlistenAuth: UnlistenFn | null = null;
  let listenerInitializing: Promise<void> | null = null;
  let unlistenClone: UnlistenFn | null = null;
  let cloneListenerInitializing: Promise<void> | null = null;
  let cloneTasksHydrated = false;
  /** 记录已弹出终态气泡提醒的任务 ID，杜绝重复通知 */
  const notifiedTerminalCloneIds = new Set<string>();
  let countdownTimer: ReturnType<typeof setInterval> | null = null;
  let reposSeq = 0;
  let repoRefSeq = 0;
  let prsSeq = 0;
  let prDetailSeq = 0;
  let aiReviewSeq = 0;
  let issuesSeq = 0;
  let issueDetailSeq = 0;
  let repoLabelsSeq = 0;
  let runsSeq = 0;
  let jobsEpoch = 0;
  const jobsSeqByRun = new Map<number, number>();
  const jobLogsSeqByJob = new Map<number, number>();

  /** 清空所有与当前项目/仓库强绑定的云端视图状态，并作废在途旧请求，防止切项目串台 */
  function resetRepoScopedState() {
    prsSeq += 1;
    prDetailSeq += 1;
    aiReviewSeq += 1;
    issuesSeq += 1;
    issueDetailSeq += 1;
    repoLabelsSeq += 1;
    runsSeq += 1;
    jobsEpoch += 1;
    jobsSeqByRun.clear();
    jobLogsSeqByJob.clear();

    prs.value = [];
    prsPage.value = 0;
    hasMorePrs.value = false;
    loadingPrs.value = false;
    loadingMorePrs.value = false;
    selectedPrDetail.value = null;
    loadingPrDetail.value = false;
    aiReviewResult.value = null;
    reviewingPr.value = false;
    issues.value = [];
    issuesPage.value = 0;
    hasMoreIssues.value = false;
    loadingIssues.value = false;
    loadingMoreIssues.value = false;
    selectedIssueDetail.value = null;
    loadingIssueDetail.value = false;
    repoLabels.value = [];
    loadingRepoLabels.value = false;
    workflowRuns.value = [];
    loadingWorkflowRuns.value = false;
    workflowJobsByRun.value = {};
    loadingWorkflowJobsByRun.value = {};
    jobLogsById.value = {};
    loadingJobLogsById.value = {};
    cancellingRunIds.value = {};
  }

  const loggedIn = computed(() => authState.value.loggedIn);
  const profile = computed(() => authState.value.profile ?? null);
  const pendingFlow = computed(() => authState.value.pendingFlow ?? null);
  const hasRepoScope = computed(() => authState.value.hasRepoScope);
  /** 正在运行或正在取消中的后台克隆任务 */
  const activeCloneTasks = computed(() =>
    cloneTasks.value.filter((t) => t.status === "running" || t.status === "cancelling"),
  );
  /** 已结束（已完成 / 失败 / 已取消）的克隆任务 */
  const finishedCloneTasks = computed(() =>
    cloneTasks.value.filter((t) => isTerminalCloneStatus(t.status)),
  );
  /** 标题栏克隆微标是否应当显现 */
  const hasVisibleCloneTasks = computed(() => cloneTasks.value.length > 0);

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
      reposSeq += 1;
      repos.value = [];
      loadingRepos.value = false;
      reposLoaded.value = false;
      resetRepoScopedState();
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
      reposSeq += 1;
      repos.value = [];
      loadingRepos.value = false;
      reposLoaded.value = false;
      resetRepoScopedState();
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

  /** 拉取当前登录 GitHub 账号可访问的仓库列表（按最近更新时间倒序，支持关键词过滤） */
  async function loadRepos(
    query?: string | null,
    page = 1,
    perPage = 60,
  ): Promise<GitHubRepoItem[]> {
    const seq = ++reposSeq;
    loadingRepos.value = true;
    try {
      const list = await githubListRepos(query ?? null, page, perPage);
      if (seq === reposSeq) {
        repos.value = list;
        reposLoaded.value = true;
      }
      return list;
    } finally {
      if (seq === reposSeq) {
        loadingRepos.value = false;
      }
    }
  }

  /** 按时间戳与终态保护合并单条克隆任务快照，防止乱序事件回退进度或覆盖终态 */
  function upsertCloneTask(incoming: GitHubCloneTask, notifyOnTerminal: boolean) {
    const idx = cloneTasks.value.findIndex((item) => item.taskId === incoming.taskId);
    const existing = idx >= 0 ? cloneTasks.value[idx] : null;

    if (existing) {
      // 终态不可回退为运行中；同为非终态时丢弃更旧的时间戳包
      if (isTerminalCloneStatus(existing.status) && !isTerminalCloneStatus(incoming.status)) {
        return;
      }
      if (!isTerminalCloneStatus(incoming.status) && existing.updatedAt > incoming.updatedAt) {
        return;
      }
    }

    const next = [...cloneTasks.value];
    if (idx >= 0) {
      next[idx] = incoming;
    } else {
      next.push(incoming);
    }
    next.sort((a, b) => b.startedAt - a.startedAt);
    cloneTasks.value = next;

    // 仅在实时推送首次进入终态时弹出轻提示，绝不打断用户当前页面
    if (
      notifyOnTerminal &&
      isTerminalCloneStatus(incoming.status) &&
      !notifiedTerminalCloneIds.has(incoming.taskId)
    ) {
      notifiedTerminalCloneIds.add(incoming.taskId);
      if (incoming.status === "completed") {
        const displayName = incoming.project?.name ?? incoming.repoName;
        showToast(i18n.global.t("github.cloneCompletedToast", { name: displayName }), "info");
      } else if (incoming.status === "failed") {
        showToast(
          i18n.global.t("github.cloneFailedToast", {
            name: incoming.repoName,
            error: incoming.error ?? "",
          }),
          "error",
        );
      } else if (incoming.status === "cancelled") {
        showToast(i18n.global.t("github.cloneCancelledToast", { name: incoming.repoName }), "info");
      }
    }
  }

  /** 幂等订阅后端 `github-clone-progress` 实时推送事件 */
  async function ensureCloneListening() {
    if (unlistenClone) return;
    if (cloneListenerInitializing) {
      await cloneListenerInitializing;
      return;
    }
    cloneListenerInitializing = listenTyped("github-clone-progress", (event) => {
      upsertCloneTask(event.payload, true);
    })
      .then((unlisten) => {
        unlistenClone = unlisten;
      })
      .catch(() => {
        // 单测或非 Tauri 环境下忽略事件监听失败
      })
      .finally(() => {
        cloneListenerInitializing = null;
      });
    await cloneListenerInitializing;
  }

  /** 应用启动或标题栏挂载时初始化后台克隆追踪：先挂监听再拉取后端快照，避免漏接中途事件 */
  async function initCloneTracking() {
    await ensureCloneListening();
    if (cloneTasksHydrated) return;
    cloneTasksHydrated = true;
    try {
      const list = await githubListCloneTasks();
      for (const task of list) {
        if (isTerminalCloneStatus(task.status)) {
          // 历史终态任务仅恢复展示，不重复弹 toast
          notifiedTerminalCloneIds.add(task.taskId);
        }
        upsertCloneTask(task, false);
      }
    } catch {
      cloneTasksHydrated = false;
    }
  }

  /** 启动后台异步克隆任务（预检通过后立即返回初始快照，不阻塞当前界面） */
  async function startClone(
    cloneUrl: string,
    parentDir: string,
    folderName?: string | null,
    shallow = false,
  ): Promise<GitHubCloneTask> {
    await ensureCloneListening();
    startingClone.value = true;
    try {
      const task = await githubStartClone(cloneUrl, parentDir, folderName ?? null, shallow);
      upsertCloneTask(task, false);
      return task;
    } finally {
      startingClone.value = false;
    }
  }

  /** 取消指定的后台克隆任务 */
  async function cancelClone(taskId: string): Promise<GitHubCloneTask> {
    const updated = await githubCancelClone(taskId);
    upsertCloneTask(updated, false);
    return updated;
  }

  /** 移除单条已结束的克隆任务记录 */
  async function dismissCloneTask(taskId: string): Promise<void> {
    await githubDismissCloneTask(taskId);
    cloneTasks.value = cloneTasks.value.filter((t) => t.taskId !== taskId);
    notifiedTerminalCloneIds.delete(taskId);
  }

  /** 一键清空所有已结束的克隆任务记录 */
  async function clearFinishedCloneTasks(): Promise<void> {
    await githubClearFinishedCloneTasks();
    cloneTasks.value = cloneTasks.value.filter((t) => !isTerminalCloneStatus(t.status));
  }

  /** 重试失败或已取消的克隆任务（复用原仓库地址、目标目录与浅克隆选项） */
  async function retryCloneTask(task: GitHubCloneTask): Promise<GitHubCloneTask> {
    const parentDir = extractParentDir(task.targetDir);
    if (!parentDir) {
      throw new Error("无法解析克隆目标父目录");
    }
    if (isTerminalCloneStatus(task.status)) {
      try {
        await dismissCloneTask(task.taskId);
      } catch {
        // 忽略旧记录移除失败，继续尝试重新克隆
      }
    }
    return await startClone(task.cloneUrl, parentDir, task.repoName, task.shallow);
  }

  /** 探测当前工作区是否关联了 GitHub 远程仓库（切换项目目录时立即清空旧仓库视图状态防串台） */
  async function detectRepoFromDir(workingDir: string | null): Promise<GitHubRepoRef | null> {
    const seq = ++repoRefSeq;
    const normalized = workingDir?.trim() || null;
    const prevFullName = currentRepoRef.value?.fullName ?? null;
    const dirChanged = normalized !== activeRepoDir.value;

    if (dirChanged) {
      activeRepoDir.value = normalized;
      currentRepoRef.value = null;
      resetRepoScopedState();
    }

    if (!normalized) {
      currentRepoRef.value = null;
      if (!dirChanged && prevFullName !== null) {
        resetRepoScopedState();
      }
      return null;
    }

    try {
      const refInfo = await githubParseRepoFromDir(normalized);
      if (seq === repoRefSeq) {
        const nextFullName = refInfo?.fullName ?? null;
        // 同目录内修改了 origin 远程地址（如首次发布到 GitHub）时同步清空旧仓库视图态
        if (!dirChanged && nextFullName !== prevFullName) {
          resetRepoScopedState();
        }
        currentRepoRef.value = refInfo;
      }
      return refInfo;
    } catch {
      if (seq === repoRefSeq) {
        if (!dirChanged && prevFullName !== null) {
          resetRepoScopedState();
        }
        currentRepoRef.value = null;
      }
      return null;
    }
  }

  /** 调用辅助模型生成 PR 标题与描述草稿 */
  async function generatePrDraft(workingDir: string, baseBranch: string): Promise<GitHubPrDraft> {
    draftingPr.value = true;
    try {
      return await githubGeneratePrDraft(workingDir, baseBranch);
    } finally {
      draftingPr.value = false;
    }
  }

  /** 创建 GitHub Pull Request（自动补推源分支） */
  async function createPr(
    workingDir: string,
    title: string,
    body: string,
    headBranch: string,
    baseBranch: string,
    draft: boolean,
  ): Promise<GitHubPrSummary> {
    busyAction.value = "createPr";
    try {
      return await githubCreatePr(workingDir, title, body, headBranch, baseBranch, draft);
    } finally {
      busyAction.value = null;
    }
  }

  /** 在指定仓库内按视角分页拉取 PR 列表（repo 全部 / created 我创建的 / review_requested 待我审查），支持无限滚动追加 */
  async function loadPrs(
    scope: "created" | "review_requested" | "repo",
    repoFullName: string,
    append = false,
  ): Promise<GitHubPrSummary[]> {
    if (append && (!hasMorePrs.value || loadingPrs.value || loadingMorePrs.value)) {
      return prs.value;
    }
    const seq = ++prsSeq;
    const page = append ? prsPage.value + 1 : 1;
    const perPage = getGitLimitPrefs().githubPageSize;
    if (append) {
      loadingMorePrs.value = true;
    } else {
      loadingPrs.value = true;
    }
    try {
      const res = await githubListPrs(scope, repoFullName, page, perPage);
      if (seq === prsSeq) {
        prsPage.value = res.page;
        hasMorePrs.value = res.hasMore;
        if (append) {
          const seen = new Set(prs.value.map((p) => `${p.repoFullName}#${p.number}`));
          const extra = res.items.filter((p) => !seen.has(`${p.repoFullName}#${p.number}`));
          prs.value = [...prs.value, ...extra];
        } else {
          prs.value = res.items;
        }
      }
      return res.items;
    } finally {
      if (seq === prsSeq) {
        loadingPrs.value = false;
        loadingMorePrs.value = false;
      }
    }
  }

  /** 加载单个 PR 的完整详情、改动文件补丁与评论 */
  async function loadPrDetail(
    owner: string,
    repo: string,
    number: number,
  ): Promise<GitHubPrDetail> {
    const seq = ++prDetailSeq;
    // 切换目标 PR 时同步作废可能仍在运行中的上一条 AI 审查请求
    aiReviewSeq += 1;
    reviewingPr.value = false;
    loadingPrDetail.value = true;
    aiReviewResult.value = null;
    try {
      const detail = await githubGetPrDetail(owner, repo, number);
      if (seq === prDetailSeq) {
        selectedPrDetail.value = detail;
      }
      return detail;
    } finally {
      if (seq === prDetailSeq) {
        loadingPrDetail.value = false;
      }
    }
  }

  /** 使用主模型执行结构化 AI 代码审查（带竞态序号，防止切 PR 或切项目后结果串台） */
  async function runAiReviewPr(
    owner: string,
    repo: string,
    number: number,
    focusPrompt?: string | null,
  ): Promise<AiPrReviewResult> {
    const seq = ++aiReviewSeq;
    reviewingPr.value = true;
    try {
      const result = await githubAiReviewPr(owner, repo, number, focusPrompt ?? null);
      if (seq === aiReviewSeq) {
        aiReviewResult.value = result;
      }
      return result;
    } finally {
      if (seq === aiReviewSeq) {
        reviewingPr.value = false;
      }
    }
  }

  /** 将审核后的 AI 发现或人工评论回写提交至 GitHub PR */
  async function submitPrReview(
    owner: string,
    repo: string,
    number: number,
    event: "COMMENT" | "APPROVE" | "REQUEST_CHANGES",
    body: string,
    inlineComments: GitHubInlineReviewComment[],
  ): Promise<void> {
    busyAction.value = "submitPrReview";
    try {
      await githubSubmitPrReview(owner, repo, number, event, body, inlineComments);
    } finally {
      busyAction.value = null;
    }
  }

  /** 分页拉取仓库 Issues 列表（自动排除 PR），支持无限滚动追加 */
  async function loadIssues(
    owner: string,
    repo: string,
    state: "open" | "closed" | "all" = "open",
    assignee?: string | null,
    append = false,
  ): Promise<GitHubIssueSummary[]> {
    if (append && (!hasMoreIssues.value || loadingIssues.value || loadingMoreIssues.value)) {
      return issues.value;
    }
    const seq = ++issuesSeq;
    const page = append ? issuesPage.value + 1 : 1;
    const perPage = getGitLimitPrefs().githubPageSize;
    if (append) {
      loadingMoreIssues.value = true;
    } else {
      loadingIssues.value = true;
    }
    try {
      const res = await githubListIssues(owner, repo, state, assignee ?? null, page, perPage);
      if (seq === issuesSeq) {
        issuesPage.value = res.page;
        hasMoreIssues.value = res.hasMore;
        if (append) {
          const seen = new Set(issues.value.map((item) => item.number));
          const extra = res.items.filter((item) => !seen.has(item.number));
          issues.value = [...issues.value, ...extra];
        } else {
          issues.value = res.items;
        }
      }
      return res.items;
    } finally {
      if (seq === issuesSeq) {
        loadingIssues.value = false;
        loadingMoreIssues.value = false;
      }
    }
  }

  /** 读取单条 Issue 完整正文与讨论评论 */
  async function loadIssueDetail(
    owner: string,
    repo: string,
    number: number,
  ): Promise<GitHubIssueDetail> {
    const seq = ++issueDetailSeq;
    loadingIssueDetail.value = true;
    try {
      const detail = await githubGetIssueDetail(owner, repo, number);
      if (seq === issueDetailSeq) {
        selectedIssueDetail.value = detail;
      }
      return detail;
    } finally {
      if (seq === issueDetailSeq) {
        loadingIssueDetail.value = false;
      }
    }
  }

  /** 拉取当前仓库在 GitHub 上真实配置的全部标签（含颜色码与说明，带竞态防串台） */
  async function loadRepoLabels(owner: string, repo: string): Promise<GitHubIssueLabel[]> {
    const seq = ++repoLabelsSeq;
    loadingRepoLabels.value = true;
    try {
      const list = await githubListRepoLabels(owner, repo);
      if (seq === repoLabelsSeq) {
        repoLabels.value = list;
      }
      return list;
    } finally {
      if (seq === repoLabelsSeq) {
        loadingRepoLabels.value = false;
      }
    }
  }

  /** 调用辅助模型将用户的简短想法扩写为结构化 GitHub Issue 草稿（优先从仓库真实标签匹配） */
  async function generateIssueDraft(
    workingDir: string | null,
    rawIdea: string,
    kind: "bug" | "feature" | "improvement",
    availableLabels?: string[] | null,
  ): Promise<GitHubIssueDraft> {
    draftingIssue.value = true;
    try {
      return await githubGenerateIssueDraft(workingDir, rawIdea, kind, availableLabels ?? null);
    } finally {
      draftingIssue.value = false;
    }
  }

  /** 在指定 GitHub 仓库中创建新 Issue（需要 repo 仓库读写权限） */
  async function createIssue(
    owner: string,
    repo: string,
    title: string,
    body: string,
    labels: string[],
    assignToSelf: boolean,
  ): Promise<GitHubIssueSummary> {
    busyAction.value = "createIssue";
    try {
      return await githubCreateIssue(owner, repo, title, body, labels, assignToSelf);
    } finally {
      busyAction.value = null;
    }
  }

  /** 查询当前仓库（可选按分支过滤）的 GitHub Actions 流水线运行记录 */
  async function loadWorkflowRuns(
    owner: string,
    repo: string,
    branch?: string | null,
    perPage = 30,
  ): Promise<GitHubWorkflowRun[]> {
    const seq = ++runsSeq;
    loadingWorkflowRuns.value = true;
    try {
      const list = await githubListWorkflowRuns(owner, repo, branch ?? null, perPage);
      if (seq === runsSeq) {
        workflowRuns.value = list;
      }
      return list;
    } finally {
      if (seq === runsSeq) {
        loadingWorkflowRuns.value = false;
      }
    }
  }

  /** 按需加载某次 Actions 流水线运行下的全部作业（Jobs）与步骤（Steps）明细 */
  async function loadWorkflowJobs(
    owner: string,
    repo: string,
    runId: number,
  ): Promise<GitHubWorkflowJob[]> {
    const epoch = jobsEpoch;
    const seq = (jobsSeqByRun.get(runId) ?? 0) + 1;
    jobsSeqByRun.set(runId, seq);
    loadingWorkflowJobsByRun.value = {
      ...loadingWorkflowJobsByRun.value,
      [runId]: true,
    };
    try {
      const jobs = await githubListWorkflowJobs(owner, repo, runId);
      if (epoch === jobsEpoch && jobsSeqByRun.get(runId) === seq) {
        workflowJobsByRun.value = {
          ...workflowJobsByRun.value,
          [runId]: jobs,
        };
      }
      return jobs;
    } finally {
      if (epoch === jobsEpoch && jobsSeqByRun.get(runId) === seq) {
        const nextLoading = { ...loadingWorkflowJobsByRun.value };
        delete nextLoading[runId];
        loadingWorkflowJobsByRun.value = nextLoading;
      }
    }
  }

  /** 请求停止（或强制停止）指定的 GitHub Actions 流水线运行 */
  async function cancelWorkflowRun(
    owner: string,
    repo: string,
    runId: number,
    force = false,
  ): Promise<void> {
    const epoch = jobsEpoch;
    cancellingRunIds.value = {
      ...cancellingRunIds.value,
      [runId]: true,
    };
    try {
      await githubCancelWorkflowRun(owner, repo, runId, force);
    } finally {
      if (epoch === jobsEpoch) {
        const nextCancelling = { ...cancellingRunIds.value };
        delete nextCancelling[runId];
        cancellingRunIds.value = nextCancelling;
      }
    }
  }

  /** 获取失败 Actions 作业的尾部关键报错日志（供一键交给 Jarvis 排错） */
  async function fetchFailedJobLogs(
    owner: string,
    repo: string,
    runId: number,
  ): Promise<GitHubFailedJobLog> {
    loadingFailedJobLog.value = true;
    try {
      return await githubGetFailedJobLogs(owner, repo, runId);
    } finally {
      loadingFailedJobLog.value = false;
    }
  }

  /** 按作业 ID 拉取并缓存 GitHub Actions 原始文本日志（供 Git 界面原位终端查看） */
  async function loadJobLogs(
    owner: string,
    repo: string,
    jobId: number,
    force = false,
  ): Promise<GitHubJobLog> {
    if (!force && jobLogsById.value[jobId]) {
      return jobLogsById.value[jobId];
    }
    const epoch = jobsEpoch;
    const seq = (jobLogsSeqByJob.get(jobId) ?? 0) + 1;
    jobLogsSeqByJob.set(jobId, seq);
    loadingJobLogsById.value = {
      ...loadingJobLogsById.value,
      [jobId]: true,
    };
    try {
      const log = await githubGetJobLogs(owner, repo, jobId);
      if (epoch === jobsEpoch && jobLogsSeqByJob.get(jobId) === seq) {
        jobLogsById.value = {
          ...jobLogsById.value,
          [jobId]: log,
        };
      }
      return log;
    } finally {
      if (epoch === jobsEpoch && jobLogsSeqByJob.get(jobId) === seq) {
        const nextLoading = { ...loadingJobLogsById.value };
        delete nextLoading[jobId];
        loadingJobLogsById.value = nextLoading;
      }
    }
  }

  /** 调用辅助模型基于两个标签区间生成中文发版日志草稿 */
  async function generateReleaseNotes(
    workingDir: string,
    targetTag: string,
    previousTag?: string | null,
  ): Promise<GitHubReleaseNotesDraft> {
    draftingRelease.value = true;
    try {
      return await githubGenerateReleaseNotes(workingDir, targetTag, previousTag ?? null);
    } finally {
      draftingRelease.value = false;
    }
  }

  /** 发布 GitHub Release（正式版 / 草稿 / 预发布） */
  async function createRelease(
    owner: string,
    repo: string,
    tagName: string,
    title: string,
    body: string,
    draft: boolean,
    prerelease: boolean,
  ): Promise<GitHubReleaseResult> {
    busyAction.value = "createRelease";
    try {
      return await githubCreateRelease(owner, repo, tagName, title, body, draft, prerelease);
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
    repos,
    loadingRepos,
    reposLoaded,
    activeRepoDir,
    currentRepoRef,
    prs,
    prsPage,
    hasMorePrs,
    loadingPrs,
    loadingMorePrs,
    selectedPrDetail,
    loadingPrDetail,
    aiReviewResult,
    reviewingPr,
    draftingPr,
    issues,
    issuesPage,
    hasMoreIssues,
    loadingIssues,
    loadingMoreIssues,
    selectedIssueDetail,
    loadingIssueDetail,
    repoLabels,
    loadingRepoLabels,
    draftingIssue,
    workflowRuns,
    loadingWorkflowRuns,
    workflowJobsByRun,
    loadingWorkflowJobsByRun,
    jobLogsById,
    loadingJobLogsById,
    cancellingRunIds,
    loadingFailedJobLog,
    draftingRelease,
    cloneTasks,
    activeCloneTasks,
    finishedCloneTasks,
    hasVisibleCloneTasks,
    startingClone,
    ensureListening,
    initCloneTracking,
    loadAuthState,
    startDeviceLogin,
    cancelDeviceLogin,
    refreshProfile,
    logout,
    saveCustomClientId,
    openExternalUrl,
    syncToGlobalGitIdentity,
    publishRepo,
    loadRepos,
    startClone,
    cancelClone,
    dismissCloneTask,
    clearFinishedCloneTasks,
    retryCloneTask,
    detectRepoFromDir,
    resetRepoScopedState,
    generatePrDraft,
    createPr,
    loadPrs,
    loadPrDetail,
    runAiReviewPr,
    submitPrReview,
    loadIssues,
    loadIssueDetail,
    loadRepoLabels,
    generateIssueDraft,
    createIssue,
    loadWorkflowRuns,
    loadWorkflowJobs,
    cancelWorkflowRun,
    fetchFailedJobLogs,
    loadJobLogs,
    generateReleaseNotes,
    createRelease,
  };
});
