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
  githubCancelDeviceLogin,
  githubCloneRepo,
  githubCreateIssue,
  githubCreatePr,
  githubCreateRelease,
  githubGenerateIssueDraft,
  githubGeneratePrDraft,
  githubGenerateReleaseNotes,
  githubGetAuthState,
  githubGetFailedJobLogs,
  githubGetIssueDetail,
  githubGetPrDetail,
  githubListIssues,
  githubListPrs,
  githubListRepoLabels,
  githubListRepos,
  githubListWorkflowRuns,
  githubLogout,
  githubOpenUrl,
  githubParseRepoFromDir,
  githubPublishRepo,
  githubRefreshProfile,
  githubSetClientId,
  githubStartDeviceLogin,
  githubSubmitPrReview,
  listenTyped,
} from "../api";
import { showToast } from "../composables/useToast";
import type {
  AiPrReviewResult,
  GitHubAuthChangedEvent,
  GitHubAuthState,
  GitHubDeviceFlowView,
  GitHubFailedJobLog,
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
  GitHubWorkflowRun,
  ProjectMeta,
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
  /** 当前登录账号可访问的 GitHub 仓库缓存列表（用于克隆弹窗检索与复用） */
  const repos = ref<GitHubRepoItem[]>([]);
  const loadingRepos = ref(false);
  const reposLoaded = ref(false);
  /** 当前项目工作区关联的 GitHub 仓库信息（用于发起 PR / 审查 / Issues / CI / Release） */
  const activeRepoDir = ref<string | null>(null);
  const currentRepoRef = ref<GitHubRepoRef | null>(null);
  const prs = ref<GitHubPrSummary[]>([]);
  const loadingPrs = ref(false);
  const selectedPrDetail = ref<GitHubPrDetail | null>(null);
  const loadingPrDetail = ref(false);
  const aiReviewResult = ref<AiPrReviewResult | null>(null);
  const reviewingPr = ref(false);
  const draftingPr = ref(false);
  const issues = ref<GitHubIssueSummary[]>([]);
  const loadingIssues = ref(false);
  const selectedIssueDetail = ref<GitHubIssueDetail | null>(null);
  const loadingIssueDetail = ref(false);
  const repoLabels = ref<GitHubIssueLabel[]>([]);
  const loadingRepoLabels = ref(false);
  const draftingIssue = ref(false);
  const workflowRuns = ref<GitHubWorkflowRun[]>([]);
  const loadingWorkflowRuns = ref(false);
  const loadingFailedJobLog = ref(false);
  const draftingRelease = ref(false);

  let unlistenAuth: UnlistenFn | null = null;
  let listenerInitializing: Promise<void> | null = null;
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

  /** 清空所有与当前项目/仓库强绑定的云端视图状态，并作废在途旧请求，防止切项目串台 */
  function resetRepoScopedState() {
    prsSeq += 1;
    prDetailSeq += 1;
    aiReviewSeq += 1;
    issuesSeq += 1;
    issueDetailSeq += 1;
    repoLabelsSeq += 1;
    runsSeq += 1;

    prs.value = [];
    loadingPrs.value = false;
    selectedPrDetail.value = null;
    loadingPrDetail.value = false;
    aiReviewResult.value = null;
    reviewingPr.value = false;
    issues.value = [];
    loadingIssues.value = false;
    selectedIssueDetail.value = null;
    loadingIssueDetail.value = false;
    repoLabels.value = [];
    loadingRepoLabels.value = false;
    workflowRuns.value = [];
    loadingWorkflowRuns.value = false;
  }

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

  /** 将指定远程仓库克隆到本地目录并自动注册打开为项目 */
  async function cloneRepo(
    cloneUrl: string,
    parentDir: string,
    folderName?: string | null,
  ): Promise<ProjectMeta> {
    busyAction.value = "clone";
    try {
      return await githubCloneRepo(cloneUrl, parentDir, folderName ?? null);
    } finally {
      busyAction.value = null;
    }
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

  /** 按视角拉取 PR 列表（repo / created / review_requested） */
  async function loadPrs(
    scope: "created" | "review_requested" | "repo",
    repoFullName?: string | null,
  ): Promise<GitHubPrSummary[]> {
    const seq = ++prsSeq;
    loadingPrs.value = true;
    try {
      const list = await githubListPrs(scope, repoFullName ?? null);
      if (seq === prsSeq) {
        prs.value = list;
      }
      return list;
    } finally {
      if (seq === prsSeq) {
        loadingPrs.value = false;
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

  /** 拉取仓库 Issues 列表（自动排除 PR） */
  async function loadIssues(
    owner: string,
    repo: string,
    state: "open" | "closed" | "all" = "open",
    assignee?: string | null,
  ): Promise<GitHubIssueSummary[]> {
    const seq = ++issuesSeq;
    loadingIssues.value = true;
    try {
      const list = await githubListIssues(owner, repo, state, assignee ?? null);
      if (seq === issuesSeq) {
        issues.value = list;
      }
      return list;
    } finally {
      if (seq === issuesSeq) {
        loadingIssues.value = false;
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
  ): Promise<GitHubWorkflowRun[]> {
    const seq = ++runsSeq;
    loadingWorkflowRuns.value = true;
    try {
      const list = await githubListWorkflowRuns(owner, repo, branch ?? null);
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
    loadingPrs,
    selectedPrDetail,
    loadingPrDetail,
    aiReviewResult,
    reviewingPr,
    draftingPr,
    issues,
    loadingIssues,
    selectedIssueDetail,
    loadingIssueDetail,
    repoLabels,
    loadingRepoLabels,
    draftingIssue,
    workflowRuns,
    loadingWorkflowRuns,
    loadingFailedJobLog,
    draftingRelease,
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
    loadRepos,
    cloneRepo,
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
    fetchFailedJobLogs,
    generateReleaseNotes,
    createRelease,
  };
});
