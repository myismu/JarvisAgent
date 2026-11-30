/**
 * # git.ts — Git 可视化模块状态管理（Pinia Store）
 *
 * 维护当前活跃项目目录对应的 Git 摘要（驱动标题栏徽标）、变更列表、分支/标签树、
 * 分页提交历史及写操作状态。内置请求序号防止切换项目时的异步竞态串台。
 *
 * ## Key Exports
 * - `useGitStore`: Git 状态与操作 Store
 *
 * ## Dependencies
 * - Internal: `@/api`, `@/types`
 * - External: `pinia`
 */
import { defineStore } from "pinia";
import { ref } from "vue";
import {
  gitCheckoutBranch,
  gitCommit,
  gitCommitDetail,
  gitCommitFileDiff,
  gitCreateBranch,
  gitCreateTag,
  gitDeleteTag,
  gitDiscardFile,
  gitFetch,
  gitInitRepo,
  gitLog,
  gitPull,
  gitPush,
  gitPushTag,
  gitRefs,
  gitRepoSummary,
  gitStageAll,
  gitStageFiles,
  gitStatus,
  gitUnstageAll,
  gitUnstageFiles,
  gitWorkingDiff,
} from "../api";
import type {
  GitCommitDetail,
  GitDiffResponse,
  GitFileChange,
  GitLogCommit,
  GitOpResult,
  GitRefsResponse,
  GitRepoSummary,
} from "../types";

const LOG_PAGE_SIZE = 100;

export const useGitStore = defineStore("git", () => {
  /** 当前绑定的工作目录路径 */
  const workingDir = ref<string | null>(null);
  /** 标题栏与顶栏共享的轻量仓库摘要 */
  const summary = ref<GitRepoSummary | null>(null);
  /** 工作区未提交文件清单 */
  const files = ref<GitFileChange[]>([]);
  /** 本地分支、远程分支与 Tags */
  const refs = ref<GitRefsResponse>({
    localBranches: [],
    remoteBranches: [],
    tags: [],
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

  const loadingSummary = ref(false);
  const loadingStatus = ref(false);
  const loadingLog = ref(false);
  const loadingDetail = ref(false);
  const busyAction = ref<string | null>(null);

  // 竞态序号：快速切换项目会话时，丢弃旧目录的晚到响应
  let summarySeq = 0;
  let statusSeq = 0;
  let logSeq = 0;
  let detailSeq = 0;

  function resetAll() {
    summary.value = null;
    files.value = [];
    refs.value = { localBranches: [], remoteBranches: [], tags: [] };
    commits.value = [];
    hasMoreCommits.value = false;
    filterBranch.value = null;
    searchQuery.value = "";
    selectedCommitDetail.value = null;
  }

  /** 绑定当前项目目录并轻量探测是否为 Git 仓库（用于标题栏微标） */
  async function syncWorkingDir(dir: string | null) {
    const normalized = dir?.trim() || null;
    if (normalized !== workingDir.value) {
      workingDir.value = normalized;
      resetAll();
    }
    if (!normalized) return;
    await refreshSummary();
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

  async function refreshStatus() {
    const dir = workingDir.value;
    if (!dir) return;
    const seq = ++statusSeq;
    loadingStatus.value = true;
    try {
      const res = await gitStatus(dir);
      if (seq === statusSeq && workingDir.value === dir) {
        summary.value = res.summary.isRepo ? res.summary : null;
        files.value = res.files;
      }
    } finally {
      if (seq === statusSeq) {
        loadingStatus.value = false;
      }
    }
  }

  async function refreshRefs() {
    const dir = workingDir.value;
    if (!dir) return;
    const res = await gitRefs(dir);
    if (workingDir.value === dir) {
      refs.value = res;
    }
  }

  async function refreshLog(append = false) {
    const dir = workingDir.value;
    if (!dir) return;
    const seq = ++logSeq;
    loadingLog.value = true;
    try {
      const skip = append ? commits.value.length : 0;
      const res = await gitLog(dir, {
        branch: filterBranch.value,
        search: searchQuery.value,
        limit: LOG_PAGE_SIZE,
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

  async function refreshAll() {
    if (!workingDir.value) return;
    await Promise.all([refreshStatus(), refreshRefs(), refreshLog(false)]);
  }

  async function loadCommitDetail(hash: string) {
    const dir = workingDir.value;
    if (!dir) return;
    const seq = ++detailSeq;
    loadingDetail.value = true;
    try {
      const detail = await gitCommitDetail(dir, hash);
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

  const initRepo = () => runWriteOp("init", (dir) => gitInitRepo(dir), true);
  const stageFiles = (paths: string[]) => runWriteOp("stage", (dir) => gitStageFiles(dir, paths));
  const unstageFiles = (paths: string[]) =>
    runWriteOp("unstage", (dir) => gitUnstageFiles(dir, paths));
  const stageAll = () => runWriteOp("stageAll", (dir) => gitStageAll(dir));
  const unstageAll = () => runWriteOp("unstageAll", (dir) => gitUnstageAll(dir));
  const discardFile = (path: string, untracked: boolean) =>
    runWriteOp("discard", (dir) => gitDiscardFile(dir, path, untracked));
  const commit = (message: string) =>
    runWriteOp("commit", (dir) => gitCommit(dir, message), true);
  const checkoutBranch = (branch: string, isRemote: boolean) =>
    runWriteOp("checkout", (dir) => gitCheckoutBranch(dir, branch, isRemote), true);
  const createBranch = (name: string, startPoint: string | null, checkout: boolean) =>
    runWriteOp("createBranch", (dir) => gitCreateBranch(dir, name, startPoint, checkout), true);
  const createTag = (name: string, target: string | null, message: string | null) =>
    runWriteOp("createTag", (dir) => gitCreateTag(dir, name, target, message), true);
  const pushTag = (name: string) => runWriteOp("pushTag", (dir) => gitPushTag(dir, name), true);
  const deleteTag = (name: string) =>
    runWriteOp("deleteTag", (dir) => gitDeleteTag(dir, name), true);
  const push = () => runWriteOp("push", (dir) => gitPush(dir), true);
  const pull = () => runWriteOp("pull", (dir) => gitPull(dir), true);
  const fetch = () => runWriteOp("fetch", (dir) => gitFetch(dir), true);

  return {
    workingDir,
    summary,
    files,
    refs,
    commits,
    hasMoreCommits,
    filterBranch,
    searchQuery,
    selectedCommitDetail,
    loadingSummary,
    loadingStatus,
    loadingLog,
    loadingDetail,
    busyAction,
    syncWorkingDir,
    refreshSummary,
    refreshStatus,
    refreshRefs,
    refreshLog,
    refreshAll,
    loadCommitDetail,
    fetchWorkingDiff,
    fetchCommitFileDiff,
    initRepo,
    stageFiles,
    unstageFiles,
    stageAll,
    unstageAll,
    discardFile,
    commit,
    checkoutBranch,
    createBranch,
    createTag,
    pushTag,
    deleteTag,
    push,
    pull,
    fetch,
  };
});
