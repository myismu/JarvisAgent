/**
 * # checkpoint.ts — 检查点、分支与回滚撤回领域 API
 *
 * 封装后端 `command/checkpoint.rs` 的全部 12 个检查点、分支切换与回滚撤回命令。
 *
 * ## Key Exports
 * - 检查点查询与提交：`listCheckpoints` / `getCheckpointTree` / `commitCheckpoint` / `clearPendingOperations`
 * - 回滚与撤回：`rollbackToCheckpoint` / `previewRollbackToCheckpointWithRecall` / `rollbackToCheckpointWithRecall`
 * - 分支管理：`createBranch` / `switchBranch` / `listBranches` / `deleteBranch` / `getActiveBranch`
 *
 * ## Dependencies
 * - Internal: `./commands`
 */
import { invokeTyped } from "./commands";
import type { CommandMap } from "./commands";

export const listCheckpoints = (sessionId: string, branchName?: string | null) =>
  invokeTyped("list_checkpoints", { sessionId, branchName });

export const getCheckpointTree = (sessionId: string) =>
  invokeTyped("get_checkpoint_tree", { sessionId });

export const rollbackToCheckpoint = (
  args: CommandMap["rollback_to_checkpoint"]["args"],
) => invokeTyped("rollback_to_checkpoint", args);

export const previewRollbackToCheckpointWithRecall = (
  args: CommandMap["preview_rollback_to_checkpoint_with_recall"]["args"],
) => invokeTyped("preview_rollback_to_checkpoint_with_recall", args);

export const rollbackToCheckpointWithRecall = (
  args: CommandMap["rollback_to_checkpoint_with_recall"]["args"],
) => invokeTyped("rollback_to_checkpoint_with_recall", args);

export const createBranch = (args: CommandMap["create_branch"]["args"]) =>
  invokeTyped("create_branch", args);

export const switchBranch = (sessionId: string, branchName: string) =>
  invokeTyped("switch_branch", { sessionId, branchName });

export const listBranches = (sessionId: string) =>
  invokeTyped("list_branches", { sessionId });

export const deleteBranch = (sessionId: string, branchName: string) =>
  invokeTyped("delete_branch", { sessionId, branchName });

export const getActiveBranch = (sessionId: string) =>
  invokeTyped("get_active_branch", { sessionId });

export const commitCheckpoint = (args: CommandMap["commit_checkpoint"]["args"]) =>
  invokeTyped("commit_checkpoint", args);

export const clearPendingOperations = (sessionId: string) =>
  invokeTyped("clear_pending_operations", { sessionId });
