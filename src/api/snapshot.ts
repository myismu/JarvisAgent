/**
 * # snapshot.ts — 快照引擎、多 Agent 沙箱与分支合并领域 API
 *
 * 封装后端 `command/snapshot.rs`、`command/sandbox.rs` 与 `command/merge.rs` 的全部 20 个命令，
 * 为 `SnapshotTimelineService` 及相关视图提供强类型 IPC 调用入口。
 *
 * ## Key Exports
 * - 快照：`snapshotCreate` / `snapshotGetTreeView` / `snapshotGetSummaries` / `snapshotGetDetail` / `snapshotCreateBranch` / `snapshotSwitchBranch` / `snapshotRollback` / `snapshotList` / `snapshotListBranches` / `snapshotGetCurrent`
 * - 沙箱：`sandboxCreate` / `sandboxGet` / `sandboxList` / `sandboxComplete` / `sandboxAbandon` / `sandboxPublish` / `sandboxCompare`
 * - 合并：`mergePreview` / `mergeExecute` / `mergeGetConflicts`
 *
 * ## Dependencies
 * - Internal: `./commands`
 */
import { invokeTyped } from "./commands";
import type { CommandMap } from "./commands";

// === 快照引擎 ===
export const snapshotCreate = (args: CommandMap["snapshot_create"]["args"]) =>
  invokeTyped("snapshot_create", args);

export const snapshotGetTreeView = (sessionId: string) =>
  invokeTyped("snapshot_get_tree_view", { sessionId });

export const snapshotGetSummaries = (sessionId: string, snapshotIds: string[]) =>
  invokeTyped("snapshot_get_summaries", { sessionId, snapshotIds });

export const snapshotGetDetail = (sessionId: string, snapshotId: string) =>
  invokeTyped("snapshot_get_detail", { sessionId, snapshotId });

export const snapshotCreateBranch = (
  args: CommandMap["snapshot_create_branch"]["args"],
) => invokeTyped("snapshot_create_branch", args);

export const snapshotSwitchBranch = (sessionId: string, branchName: string) =>
  invokeTyped("snapshot_switch_branch", { sessionId, branchName });

export const snapshotDeleteBranch = (
  sessionId: string,
  branchName: string,
  targetDir?: string | null,
) => invokeTyped("snapshot_delete_branch", { sessionId, branchName, targetDir });

export const snapshotRollback = (
  sessionId: string,
  snapshotId: string,
  targetDir: string,
) => invokeTyped("snapshot_rollback", { sessionId, snapshotId, targetDir });

export const snapshotCheckout = (
  sessionId: string,
  snapshotId: string,
  targetDir: string,
) => invokeTyped("snapshot_checkout", { sessionId, snapshotId, targetDir });

export const snapshotList = (sessionId: string, branchName?: string | null) =>
  invokeTyped("snapshot_list", { sessionId, branchName });

export const snapshotListBranches = (sessionId: string) =>
  invokeTyped("snapshot_list_branches", { sessionId });

export const snapshotGetCurrent = (sessionId: string) =>
  invokeTyped("snapshot_get_current", { sessionId });

// === 多 Agent 沙箱 ===
export const sandboxCreate = (args: CommandMap["sandbox_create"]["args"]) =>
  invokeTyped("sandbox_create", args);

export const sandboxGet = (sessionId: string, sandboxId: string) =>
  invokeTyped("sandbox_get", { sessionId, sandboxId });

export const sandboxList = (sessionId: string) =>
  invokeTyped("sandbox_list", { sessionId });

export const sandboxComplete = (sessionId: string, sandboxId: string) =>
  invokeTyped("sandbox_complete", { sessionId, sandboxId });

export const sandboxAbandon = (sessionId: string, sandboxId: string) =>
  invokeTyped("sandbox_abandon", { sessionId, sandboxId });

export const sandboxPublish = (sessionId: string, sandboxId: string) =>
  invokeTyped("sandbox_publish", { sessionId, sandboxId });

export const sandboxCompare = (sessionId: string) =>
  invokeTyped("sandbox_compare", { sessionId });

// === 分支合并 ===
export const mergePreview = (
  sessionId: string,
  sourceBranch: string,
  targetBranch: string,
) => invokeTyped("merge_preview", { sessionId, sourceBranch, targetBranch });

export const mergeExecute = (args: CommandMap["merge_execute"]["args"]) =>
  invokeTyped("merge_execute", args);

export const mergeGetConflicts = (
  sessionId: string,
  sourceBranch: string,
  targetBranch: string,
) => invokeTyped("merge_get_conflicts", { sessionId, sourceBranch, targetBranch });
