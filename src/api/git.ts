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
 * - `gitDiscardFile()` / `gitCommit()` / `gitCheckoutBranch()` / `gitCreateBranch()` / `gitRenameInitialBranch()`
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

export const gitStatus = (workingDir: string) =>
  invokeTyped("git_status", { workingDir });

export const gitWorkingDiff = (
  workingDir: string,
  path: string,
  staged: boolean,
  untracked: boolean,
) => invokeTyped("git_working_diff", { workingDir, path, staged, untracked });

export const gitRefs = (workingDir: string) =>
  invokeTyped("git_refs", { workingDir });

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

export const gitCommitDetail = (workingDir: string, hash: string) =>
  invokeTyped("git_commit_detail", { workingDir, hash });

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
