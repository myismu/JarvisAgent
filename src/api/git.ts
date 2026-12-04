/**
 * # git.ts — Git 可视化模块强类型 IPC API
 *
 * 封装与 Rust `command/git.rs` 对应的全部 Git Tauri 命令，供 `useGitStore` 与 Git 视图组件调用。
 *
 * ## Key Exports
 * - `gitInitRepo()` / `gitRepoSummary()` / `gitStatus()` / `gitWorkingDiff()`
 * - `gitGetIdentity()` / `gitSetIdentity()`
 * - `gitRefs()` / `gitLog()` / `gitCommitDetail()` / `gitCommitFileDiff()`
 * - `gitStageFiles()` / `gitUnstageFiles()` / `gitStageAll()` / `gitUnstageAll()`
 * - `gitDiscardFile()` / `gitCommit()` / `gitGenerateCommitMessage()`
 * - `gitCheckoutBranch()` / `gitCreateBranch()` / `gitRenameInitialBranch()` / `gitRenameBranch()`
 * - `gitDeleteBranch()` / `gitMergeBranch()` / `gitAbortMerge()`
 * - `gitStashList()` / `gitStashDetail()` / `gitStashFileDiff()` / `gitStashPush()` / `gitStashApply()` / `gitStashDrop()`
 * - `gitCreateTag()` / `gitPushTag()` / `gitDeleteTag()`
 * - `gitPush()` / `gitPull()` / `gitFetch()`
 */
import type { GitIdentityScope } from "../types";
import { invokeTyped } from "./commands";

export const gitInitRepo = (workingDir: string) =>
  invokeTyped("git_init_repo", { workingDir });

export const gitRepoSummary = (workingDir: string) =>
  invokeTyped("git_repo_summary", { workingDir });

export const gitGetIdentity = (workingDir: string) =>
  invokeTyped("git_get_identity", { workingDir });

export const gitSetIdentity = (
  workingDir: string,
  name: string,
  email: string,
  scope: GitIdentityScope,
) => invokeTyped("git_set_identity", { workingDir, name, email, scope });

export const gitStatus = (
  workingDir: string,
  options?: {
    limit?: number;
    offset?: number;
    search?: string | null;
  },
) =>
  invokeTyped("git_status", {
    workingDir,
    limit: options?.limit ?? null,
    offset: options?.offset ?? null,
    search: options?.search ?? null,
  });

export const gitWorkingDiff = (
  workingDir: string,
  path: string,
  staged: boolean,
  untracked: boolean,
) => invokeTyped("git_working_diff", { workingDir, path, staged, untracked });

export const gitRefs = (
  workingDir: string,
  options?: {
    remoteLimit?: number;
    tagLimit?: number;
  },
) =>
  invokeTyped("git_refs", {
    workingDir,
    remoteLimit: options?.remoteLimit ?? null,
    tagLimit: options?.tagLimit ?? null,
  });

export const gitLog = (
  workingDir: string,
  options?: {
    branch?: string | null;
    search?: string | null;
    limit?: number;
    skip?: number;
  },
) =>
  invokeTyped("git_log", {
    workingDir,
    branch: options?.branch ?? null,
    search: options?.search ?? null,
    limit: options?.limit ?? 100,
    skip: options?.skip ?? 0,
  });

export const gitCommitDetail = (workingDir: string, hash: string, fileLimit?: number) =>
  invokeTyped("git_commit_detail", { workingDir, hash, fileLimit: fileLimit ?? null });

export const gitCommitFileDiff = (workingDir: string, hash: string, path: string) =>
  invokeTyped("git_commit_file_diff", { workingDir, hash, path });

export const gitStageFiles = (workingDir: string, paths: string[]) =>
  invokeTyped("git_stage_files", { workingDir, paths });

export const gitUnstageFiles = (workingDir: string, paths: string[]) =>
  invokeTyped("git_unstage_files", { workingDir, paths });

export const gitStageAll = (workingDir: string) =>
  invokeTyped("git_stage_all", { workingDir });

export const gitUnstageAll = (workingDir: string) =>
  invokeTyped("git_unstage_all", { workingDir });

export const gitDiscardFile = (workingDir: string, path: string, untracked: boolean) =>
  invokeTyped("git_discard_file", { workingDir, path, untracked });

export const gitCommit = (workingDir: string, message: string) =>
  invokeTyped("git_commit", { workingDir, message });

export const gitGenerateCommitMessage = (workingDir: string) =>
  invokeTyped("git_generate_commit_message", { workingDir });

export const gitCheckoutBranch = (workingDir: string, branch: string, isRemote: boolean) =>
  invokeTyped("git_checkout_branch", { workingDir, branch, isRemote });

export const gitCreateBranch = (
  workingDir: string,
  name: string,
  startPoint: string | null,
  checkout: boolean,
) => invokeTyped("git_create_branch", { workingDir, name, startPoint, checkout });

export const gitRenameInitialBranch = (workingDir: string, name: string) =>
  invokeTyped("git_rename_initial_branch", { workingDir, name });

export const gitRenameBranch = (workingDir: string, oldName: string, newName: string) =>
  invokeTyped("git_rename_branch", { workingDir, oldName, newName });

export const gitDeleteBranch = (
  workingDir: string,
  name: string,
  force: boolean,
  deleteRemote: boolean,
) => invokeTyped("git_delete_branch", { workingDir, name, force, deleteRemote });

export const gitMergeBranch = (workingDir: string, sourceBranch: string, noFf: boolean) =>
  invokeTyped("git_merge_branch", { workingDir, sourceBranch, noFf });

export const gitAbortMerge = (workingDir: string) =>
  invokeTyped("git_abort_merge", { workingDir });

export const gitStashList = (workingDir: string) =>
  invokeTyped("git_stash_list", { workingDir });

export const gitStashDetail = (workingDir: string, index: number) =>
  invokeTyped("git_stash_detail", { workingDir, index });

export const gitStashFileDiff = (workingDir: string, index: number, path: string) =>
  invokeTyped("git_stash_file_diff", { workingDir, index, path });

export const gitStashPush = (
  workingDir: string,
  message: string | null,
  includeUntracked: boolean,
) => invokeTyped("git_stash_push", { workingDir, message, includeUntracked });

export const gitStashApply = (workingDir: string, index: number, dropAfter: boolean) =>
  invokeTyped("git_stash_apply", { workingDir, index, dropAfter });

export const gitStashDrop = (workingDir: string, index: number) =>
  invokeTyped("git_stash_drop", { workingDir, index });

export const gitCreateTag = (
  workingDir: string,
  name: string,
  target: string | null,
  message: string | null,
) => invokeTyped("git_create_tag", { workingDir, name, target, message });

export const gitPushTag = (workingDir: string, name: string) =>
  invokeTyped("git_push_tag", { workingDir, name });

export const gitDeleteTag = (workingDir: string, name: string) =>
  invokeTyped("git_delete_tag", { workingDir, name });

export const gitPush = (workingDir: string) =>
  invokeTyped("git_push", { workingDir });

export const gitPull = (workingDir: string) =>
  invokeTyped("git_pull", { workingDir });

export const gitFetch = (workingDir: string) =>
  invokeTyped("git_fetch", { workingDir });

/** 扫描当前仓库的版本声明文件、公告配置、最新标签与推荐 SemVer 版本号 */
export const gitInspectReleasePrep = (workingDir: string) =>
  invokeTyped("git_inspect_release_prep", { workingDir });

/** 执行一键发版闭环：无损改版号、同步锁文件、写入公告、提交、打附注标签并可选推送 */
export const gitExecuteRelease = (
  workingDir: string,
  request: import("../types").GitExecuteReleaseRequest,
) => invokeTyped("git_execute_release", { workingDir, request });
