/**
 * # git.ts — Git 可视化模块状态管理（Pinia Store）
 *
 * 维护当前活跃项目目录对应的 Git 摘要（驱动标题栏徽标）、变更列表、分支/标签树、
 * 分页提交历史及写操作状态。内置请求序号防止切换项目时的异步竞态串台。
 *
 * ## Key Exports
 * - `useGitStore`: Git 状态与操作 Store
 * - `GitIdentityModalReason`: 身份配置弹窗唤起原因类型
 *
 * ## Dependencies
 * - Internal: `@/api`, `@/types`
 * - External: `pinia`
 */
import { defineStore } from "pinia";
import { ref } from "vue";
import {
  gitAbortMerge,
  gitCheckoutBranch,
  gitCommit,
  gitCommitDetail,
  gitCommitFileDiff,
  gitCreateBranch,
  gitCreateTag,
  gitDeleteBranch,
  gitDeleteTag,
  gitDiscardFile,
  gitExecuteRelease,
  gitFetch,
  gitGenerateCommitMessage,
  gitGetIdentity,
  gitInitRepo,
  gitInspectReleasePrep,
  gitLog,
  gitMergeBranch,
  gitPull,
  gitPush,
  gitPushTag,
  gitRefs,
  gitRenameBranch,
  gitRenameInitialBranch,
  gitRepoSummary,
  gitSetIdentity,
  gitStageAll,
  gitStageFiles,
  gitStashApply,
  gitStashDetail,
  gitStashDrop,
  gitStashFileDiff,
  gitStashList,
  gitStashPush,
  gitStatus,
  gitUnstageAll,
  gitUnstageFiles,
  gitWorkingDiff,
} from "../api";
import { extractCommandErrorMessage } from "../utils/commandError";
import { getGitLimitPrefs } from "../composables/usePreferences";
import type {
  GitCommitDetail,
  GitCommitMessageDraft,
  GitDiffResponse,
  GitExecuteReleaseRequest,
  GitExecuteReleaseResult,
  GitFileChange,
  GitIdentity,
  GitIdentityScope,
  GitLogCommit,
  GitMergeResult,
  GitOpResult,
  GitReleasePrepSnapshot,
  GitRefsResponse,
  GitRepoSummary,
  GitStashDetail,
  GitStashItem,
} from "../types";

export type GitIdentityModalReason = "manage" | "commit" | "tag" | "merge";

export const useGitStore = defineStore("git", () => {
  /** 当前绑定的工作目录路径 */
  const workingDir = ref<string | null>(null);
  /** 当前工作目录对应的项目显示名（优先使用已注册/重命名的项目名，未设置时由界面回退到目录末段） */
  const workingDirLabel = ref<string | null>(null);
  /** 标题栏与顶栏共享的轻量仓库摘要 */
  const summary = ref<GitRepoSummary | null>(null);
  /** 工作区未提交文件清单（按配置上限分批加载，无限滚动自动追加） */
  const files = ref<GitFileChange[]>([]);
  /** 变更页服务端路径搜索关键词 */
  const statusSearch = ref("");
  /** 命中当前筛选条件（或全部未提交变更）的文件总数 */
  const statusTotalMatched = ref(0);
  /** 变更列表是否还有后续未加载条目 */
  const hasMoreFiles = ref(false);
  /** 工作区储藏栈（Git Stash）清单 */
  const stashes = ref<GitStashItem[]>([]);
  /** 本地分支、远程分支与 Tags（附带远程分支与标签真实总数） */
  const refs = ref<GitRefsResponse>({
    localBranches: [],
    remoteBranches: [],
    tags: [],
    remoteBranchesTotal: 0,
    tagsTotal: 0,
  });
  /** 提交历史列表 */
  const commits = ref<GitLogCommit[]>([]);
  const hasMoreCommits = ref(false);
  /** 历史页当前筛选的分支（null 表示全部分支 --all） */
  const filterBranch = ref<string | null>(null);
  /** 历史页搜索关键词 */
  const searchQuery = ref("");
  /** 当前选中的历史提交详情 */
  const selectedCommitDetail = ref<GitCommitDetail | null>(null);
  /** 当前仓库生效的 Git 提交者身份（user.name / user.email 及作用域） */
  const identity = ref<GitIdentity | null>(null);

  /** 身份配置弹窗状态（由 GitView 统一挂载，各分页按需唤起并支持保存后无缝续接） */
  const identityModalOpen = ref(false);
  const identityModalReason = ref<GitIdentityModalReason>("manage");
  let pendingIdentityContinuation: (() => Promise<void> | void) | null = null;

  const loadingSummary = ref(false);
  const loadingStatus = ref(false);
  const loadingMoreFiles = ref(false);
  const loadingLog = ref(false);
  const loadingDetail = ref(false);
  const loadingIdentity = ref(false);
  const loadingStashes = ref(false);
  const generatingCommit = ref(false);
  const busyAction = ref<string | null>(null);

  // 竞态序号：快速切换项目会话时，丢弃旧目录的晚到响应
  let summarySeq = 0;
  let statusSeq = 0;
  let logSeq = 0;
  let detailSeq = 0;
  let identitySeq = 0;
  let stashSeq = 0;

  function resetAll() {
    workingDirLabel.value = null;
    summary.value = null;
    files.value = [];
    statusSearch.value = "";
    statusTotalMatched.value = 0;
    hasMoreFiles.value = false;
    loadingMoreFiles.value = false;
    stashes.value = [];
    refs.value = {
      localBranches: [],
      remoteBranches: [],
      tags: [],
      remoteBranchesTotal: 0,
      tagsTotal: 0,
    };
    commits.value = [];
    hasMoreCommits.value = false;
    filterBranch.value = null;
    searchQuery.value = "";
    selectedCommitDetail.value = null;
    identity.value = null;
    identityModalOpen.value = false;
    identityModalReason.value = "manage";
    generatingCommit.value = false;
    pendingIdentityContinuation = null;
  }

  /** 绑定当前项目目录并轻量探测是否为 Git 仓库（用于标题栏微标与 Git 工作台切换项目） */
  async function syncWorkingDir(dir: string | null, label?: string | null) {
    const normalized = dir?.trim() || null;
    const cleanLabel = label?.trim() || null;
    if (normalized !== workingDir.value) {
      workingDir.value = normalized;
      resetAll();
    }
    if (cleanLabel) {
      workingDirLabel.value = cleanLabel;
    } else if (!normalized) {
      workingDirLabel.value = null;
    }
    if (!normalized) return;
    await refreshSummary();
  }

  function setWorkingDirLabel(label: string | null) {
    workingDirLabel.value = label?.trim() || null;
  }

  async function refreshSummary() {
    const dir = workingDir.value;
    if (!dir) {
      summary.value = null;
      return;
    }
    const seq = ++summarySeq;
    loadingSummary.value = true;
    try {
      const next = await gitRepoSummary(dir);
      if (seq === summarySeq && workingDir.value === dir) {
        summary.value = next.isRepo ? next : null;
      }
    } catch {
      if (seq === summarySeq && workingDir.value === dir) {
        summary.value = null;
      }
    } finally {
      if (seq === summarySeq) {
        loadingSummary.value = false;
      }
    }
  }

  async function refreshStatus(append = false) {
    const dir = workingDir.value;
    if (!dir) return;
    if (append && (!hasMoreFiles.value || loadingStatus.value || loadingMoreFiles.value)) {
      return;
    }
    const seq = ++statusSeq;
    const limit = getGitLimitPrefs().gitStatusLimit;
    const offset = append ? files.value.length : 0;
    const search = statusSearch.value.trim() || null;
    if (append) {
      loadingMoreFiles.value = true;
    } else {
      loadingStatus.value = true;
    }
    try {
      const res = await gitStatus(dir, { limit, offset, search });
      if (seq === statusSeq && workingDir.value === dir) {
        summary.value = res.summary.isRepo ? res.summary : null;
        if (append) {
          const seen = new Set(files.value.map((f) => f.path));
          const extra = res.files.filter((f) => !seen.has(f.path));
          files.value = [...files.value, ...extra];
        } else {
          files.value = res.files;
        }
        statusTotalMatched.value = res.totalMatched ?? files.value.length;
        hasMoreFiles.value = Boolean(res.hasMore);
      }
    } finally {
      if (seq === statusSeq) {
        loadingStatus.value = false;
        loadingMoreFiles.value = false;
      }
    }
  }

  async function refreshRefs() {
    const dir = workingDir.value;
    if (!dir) return;
    const res = await gitRefs(dir);
    if (workingDir.value === dir) {
      refs.value = {
        localBranches: res.localBranches,
        remoteBranches: res.remoteBranches,
        tags: res.tags,
        remoteBranchesTotal: res.remoteBranchesTotal ?? res.remoteBranches.length,
        tagsTotal: res.tagsTotal ?? res.tags.length,
      };
    }
  }

  async function refreshLog(append = false) {
    const dir = workingDir.value;
    if (!dir) return;
    if (append && (!hasMoreCommits.value || loadingLog.value)) {
      return;
    }
    const seq = ++logSeq;
    const limit = getGitLimitPrefs().gitLogPageSize;
    loadingLog.value = true;
    try {
      const skip = append ? commits.value.length : 0;
      const res = await gitLog(dir, {
        branch: filterBranch.value,
        search: searchQuery.value,
        limit,
        skip,
      });
      if (seq === logSeq && workingDir.value === dir) {
        commits.value = append ? [...commits.value, ...res.commits] : res.commits;
        hasMoreCommits.value = res.hasMore;
      }
    } finally {
      if (seq === logSeq) {
        loadingLog.value = false;
      }
    }
  }

  async function refreshIdentity(): Promise<GitIdentity | null> {
    const dir = workingDir.value;
    if (!dir) {
      identity.value = null;
      return null;
    }
    const seq = ++identitySeq;
    loadingIdentity.value = true;
    try {
      const res = await gitGetIdentity(dir);
      if (seq === identitySeq && workingDir.value === dir) {
        identity.value = res;
        return res;
      }
      return null;
    } catch {
      if (seq === identitySeq && workingDir.value === dir) {
        identity.value = null;
      }
      return null;
    } finally {
      if (seq === identitySeq) {
        loadingIdentity.value = false;
      }
    }
  }

  async function refreshStashes() {
    const dir = workingDir.value;
    if (!dir) {
      stashes.value = [];
      return;
    }
    const seq = ++stashSeq;
    loadingStashes.value = true;
    try {
      const list = await gitStashList(dir);
      if (seq === stashSeq && workingDir.value === dir) {
        stashes.value = list;
      }
    } catch {
      if (seq === stashSeq && workingDir.value === dir) {
        stashes.value = [];
      }
    } finally {
      if (seq === stashSeq) {
        loadingStashes.value = false;
      }
    }
  }

  async function refreshAll() {
    if (!workingDir.value) return;
    await Promise.all([
      refreshStatus(),
      refreshRefs(),
      refreshLog(false),
      refreshIdentity(),
      refreshStashes(),
    ]);
  }

  /** 打开 Git 提交者身份配置弹窗（可附带保存后自动续接的回调） */
  function openIdentityModal(
    reason: GitIdentityModalReason = "manage",
    onConfigured?: () => Promise<void> | void,
  ) {
    identityModalReason.value = reason;
    pendingIdentityContinuation = onConfigured ?? null;
    identityModalOpen.value = true;
    void refreshIdentity();
  }

  function closeIdentityModal() {
    identityModalOpen.value = false;
    identityModalReason.value = "manage";
    pendingIdentityContinuation = null;
  }

  /**
   * 执行需要作者签名的写操作前（commit / 附注 tag）确保身份已配置：
   * - 已配置直接返回 true；
   * - 未配置则实时复检一次（兼容用户在外部命令行刚配置的情况），仍未配置时唤起弹窗并登记续接动作返回 false。
   */
  async function ensureIdentityForAction(
    reason: Exclude<GitIdentityModalReason, "manage">,
    onConfigured: () => Promise<void> | void,
  ): Promise<boolean> {
    if (identity.value?.configured) {
      return true;
    }
    const latest = await refreshIdentity();
    if (latest?.configured) {
      return true;
    }
    openIdentityModal(reason, onConfigured);
    return false;
  }

  /** 保存身份配置；若由提交/打标签拦截唤起，保存后自动续接原操作 */
  async function saveIdentity(
    name: string,
    email: string,
    scope: GitIdentityScope,
  ): Promise<GitIdentity> {
    const dir = workingDir.value;
    if (!dir) {
      throw new Error("未绑定项目目录");
    }
    busyAction.value = "setIdentity";
    let continuation: (() => Promise<void> | void) | null = null;
    try {
      const saved = await gitSetIdentity(dir, name, email, scope);
      if (workingDir.value === dir) {
        identity.value = saved;
        continuation = pendingIdentityContinuation;
        identityModalOpen.value = false;
        identityModalReason.value = "manage";
        pendingIdentityContinuation = null;
      }
      return saved;
    } finally {
      busyAction.value = null;
      if (continuation) {
        await continuation();
      }
    }
  }

  async function loadCommitDetail(hash: string) {
    const dir = workingDir.value;
    if (!dir) return;
    const seq = ++detailSeq;
    const fileLimit = getGitLimitPrefs().gitStatusLimit;
    loadingDetail.value = true;
    try {
      const detail = await gitCommitDetail(dir, hash, fileLimit);
      if (seq === detailSeq && workingDir.value === dir) {
        selectedCommitDetail.value = detail;
      }
    } finally {
      if (seq === detailSeq) {
        loadingDetail.value = false;
      }
    }
  }

  async function fetchWorkingDiff(
    path: string,
    staged: boolean,
    untracked: boolean,
  ): Promise<GitDiffResponse | null> {
    if (!workingDir.value) return null;
    return gitWorkingDiff(workingDir.value, path, staged, untracked);
  }

  async function fetchCommitFileDiff(hash: string, path: string): Promise<GitDiffResponse | null> {
    if (!workingDir.value) return null;
    return gitCommitFileDiff(workingDir.value, hash, path);
  }

  /** 读取单条工作区储藏内的全部改动文件清单（含 `-u` 未跟踪新建文件） */
  async function fetchStashDetail(index: number): Promise<GitStashDetail | null> {
    if (!workingDir.value) return null;
    return gitStashDetail(workingDir.value, index);
  }

  /** 读取单条工作区储藏内指定文件的 unified diff */
  async function fetchStashFileDiff(index: number, path: string): Promise<GitDiffResponse | null> {
    if (!workingDir.value) return null;
    return gitStashFileDiff(workingDir.value, index, path);
  }

  /** 统一执行写操作：加锁防重入 -> 回填摘要 -> 刷新状态与分支/历史 */
  async function runWriteOp(
    actionName: string,
    fn: (dir: string) => Promise<GitOpResult>,
    reloadLogAndRefs = false,
  ): Promise<GitOpResult> {
    const dir = workingDir.value;
    if (!dir) {
      throw new Error("未绑定项目目录");
    }
    busyAction.value = actionName;
    try {
      const res = await fn(dir);
      if (workingDir.value === dir) {
        summary.value = res.summary.isRepo ? res.summary : null;
        if (reloadLogAndRefs) {
          await refreshAll();
        } else {
          await refreshStatus();
        }
      }
      return res;
    } finally {
      busyAction.value = null;
    }
  }

  /** 调用当前激活预设的辅助模型，根据已暂存/工作区 Diff 生成提交说明草稿（不自动执行提交） */
  async function generateCommitMessage(): Promise<GitCommitMessageDraft> {
    const dir = workingDir.value;
    if (!dir) {
      throw new Error("未绑定项目目录");
    }
    generatingCommit.value = true;
    try {
      return await gitGenerateCommitMessage(dir);
    } finally {
      generatingCommit.value = false;
    }
  }

  /** 将指定分支合并入当前分支，返回结构化结果（合并成功 / 已最新 / 存在冲突文件清单） */
  async function mergeBranch(sourceBranch: string, noFf = false): Promise<GitMergeResult> {
    const dir = workingDir.value;
    if (!dir) {
      throw new Error("未绑定项目目录");
    }
    busyAction.value = "mergeBranch";
    try {
      const res = await gitMergeBranch(dir, sourceBranch, noFf);
      if (workingDir.value === dir) {
        summary.value = res.summary.isRepo ? res.summary : null;
        await refreshAll();
      }
      return res;
    } finally {
      busyAction.value = null;
    }
  }

  const initRepo = () => runWriteOp("init", (dir) => gitInitRepo(dir), true);
  const stageFiles = (paths: string[]) => runWriteOp("stage", (dir) => gitStageFiles(dir, paths));
  const unstageFiles = (paths: string[]) =>
    runWriteOp("unstage", (dir) => gitUnstageFiles(dir, paths));
  const stageAll = () => runWriteOp("stageAll", (dir) => gitStageAll(dir));
  const unstageAll = () => runWriteOp("unstageAll", (dir) => gitUnstageAll(dir));
  const discardFile = (path: string, untracked: boolean) =>
    runWriteOp("discard", (dir) => gitDiscardFile(dir, path, untracked));

  /**
   * 批量放弃多个工作区文件改动（单次加锁、逐条执行并汇总失败项，结束后统一刷新状态）
   * 避免循环单次调用导致反复闪烁 busyAction 或多次冗余刷新 git status。
   */
  async function discardFiles(
    targets: Array<{ path: string; untracked: boolean }>,
  ): Promise<{ succeededCount: number; failed: Array<{ path: string; reason: string }> }> {
    const dir = workingDir.value;
    if (!dir) {
      throw new Error("未绑定项目目录");
    }
    if (targets.length === 0) {
      return { succeededCount: 0, failed: [] };
    }
    busyAction.value = "discard";
    let succeededCount = 0;
    const failed: Array<{ path: string; reason: string }> = [];
    try {
      for (const item of targets) {
        try {
          const res = await gitDiscardFile(dir, item.path, item.untracked);
          if (workingDir.value === dir) {
            summary.value = res.summary.isRepo ? res.summary : null;
          }
          succeededCount += 1;
        } catch (err) {
          failed.push({ path: item.path, reason: extractCommandErrorMessage(err) });
        }
      }
      if (workingDir.value === dir) {
        await refreshStatus();
      }
      return { succeededCount, failed };
    } finally {
      busyAction.value = null;
    }
  }
  const commit = (message: string) =>
    runWriteOp("commit", (dir) => gitCommit(dir, message), true);
  const checkoutBranch = (branch: string, isRemote: boolean) =>
    runWriteOp("checkout", (dir) => gitCheckoutBranch(dir, branch, isRemote), true);
  const createBranch = (name: string, startPoint: string | null, checkout: boolean) =>
    runWriteOp("createBranch", (dir) => gitCreateBranch(dir, name, startPoint, checkout), true);
  const renameInitialBranch = (name: string) =>
    runWriteOp("renameInitialBranch", (dir) => gitRenameInitialBranch(dir, name), true);
  const renameBranch = (oldName: string, newName: string) =>
    runWriteOp("renameBranch", (dir) => gitRenameBranch(dir, oldName, newName), true);
  const deleteBranch = (name: string, force: boolean, deleteRemote: boolean) =>
    runWriteOp("deleteBranch", (dir) => gitDeleteBranch(dir, name, force, deleteRemote), true);
  const abortMerge = () => runWriteOp("abortMerge", (dir) => gitAbortMerge(dir), true);
  const stashPush = (message: string | null, includeUntracked: boolean) =>
    runWriteOp("stashPush", (dir) => gitStashPush(dir, message, includeUntracked), true);
  const stashApply = (index: number, dropAfter: boolean) =>
    runWriteOp("stashApply", (dir) => gitStashApply(dir, index, dropAfter), true);
  const stashDrop = (index: number) =>
    runWriteOp("stashDrop", (dir) => gitStashDrop(dir, index), true);
  const createTag = (name: string, target: string | null, message: string | null) =>
    runWriteOp("createTag", (dir) => gitCreateTag(dir, name, target, message), true);
  const pushTag = (name: string) => runWriteOp("pushTag", (dir) => gitPushTag(dir, name), true);
  const deleteTag = (name: string) =>
    runWriteOp("deleteTag", (dir) => gitDeleteTag(dir, name), true);
  const push = () => runWriteOp("push", (dir) => gitPush(dir), true);
  const pull = () => runWriteOp("pull", (dir) => gitPull(dir), true);
  const fetch = () => runWriteOp("fetch", (dir) => gitFetch(dir), true);

  /** 扫描当前仓库的版本清单文件、公告配置与推荐发版版本号 */
  async function inspectReleasePrep(): Promise<GitReleasePrepSnapshot> {
    const dir = workingDir.value;
    if (!dir) {
      throw new Error("未绑定项目目录");
    }
    return gitInspectReleasePrep(dir);
  }

  /** 执行一键发版闭环并刷新仓库状态、标签与提交历史 */
  async function executeRelease(request: GitExecuteReleaseRequest): Promise<GitExecuteReleaseResult> {
    const dir = workingDir.value;
    if (!dir) {
      throw new Error("未绑定项目目录");
    }
    busyAction.value = "executeRelease";
    try {
      const res = await gitExecuteRelease(dir, request);
      if (workingDir.value === dir) {
        summary.value = res.summary.isRepo ? res.summary : null;
        await refreshAll();
      }
      return res;
    } finally {
      busyAction.value = null;
    }
  }

  return {
    workingDir,
    workingDirLabel,
    summary,
    files,
    statusSearch,
    statusTotalMatched,
    hasMoreFiles,
    stashes,
    refs,
    commits,
    hasMoreCommits,
    filterBranch,
    searchQuery,
    selectedCommitDetail,
    identity,
    identityModalOpen,
    identityModalReason,
    loadingSummary,
    loadingStatus,
    loadingMoreFiles,
    loadingLog,
    loadingDetail,
    loadingIdentity,
    loadingStashes,
    generatingCommit,
    busyAction,
    syncWorkingDir,
    setWorkingDirLabel,
    refreshSummary,
    refreshStatus,
    refreshRefs,
    refreshLog,
    refreshIdentity,
    refreshStashes,
    refreshAll,
    openIdentityModal,
    closeIdentityModal,
    ensureIdentityForAction,
    saveIdentity,
    loadCommitDetail,
    fetchWorkingDiff,
    fetchCommitFileDiff,
    fetchStashDetail,
    fetchStashFileDiff,
    generateCommitMessage,
    mergeBranch,
    initRepo,
    stageFiles,
    unstageFiles,
    stageAll,
    unstageAll,
    discardFile,
    discardFiles,
    commit,
    checkoutBranch,
    createBranch,
    renameInitialBranch,
    renameBranch,
    deleteBranch,
    abortMerge,
    stashPush,
    stashApply,
    stashDrop,
    createTag,
    pushTag,
    deleteTag,
    push,
    pull,
    fetch,
    inspectReleasePrep,
    executeRelease,
  };
});
