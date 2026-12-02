/**
 * # snapshotService.ts — 快照时间线、沙箱与分支合并前端服务
 *
 * 为快照时间线 UI 提供带本地缓存的树形查询、摘要懒加载、快照/分支操作，
 * 以及多 Agent 沙箱与分支合并能力；全部跨端调用统一走 `@/api` 强类型契约层。
 *
 * ## Key Exports
 * - `SnapshotTimelineService`: 会话级快照与沙箱操作服务类
 * - `collectAllIdsFromTree()`: 从快照树递归收集全部快照 ID
 *
 * ## Dependencies
 * - Internal: `@/api`, `@/types`
 */
import {
  mergeExecute,
  mergeGetConflicts,
  mergePreview,
  sandboxAbandon,
  sandboxCompare,
  sandboxComplete,
  sandboxCreate,
  sandboxGet,
  sandboxList,
  sandboxPublish,
  snapshotCreate,
  snapshotCreateBranch,
  snapshotDeleteBranch,
  snapshotGetCurrent,
  snapshotGetDetail,
  snapshotGetSummaries,
  snapshotGetTreeView,
  snapshotRollback,
  snapshotCheckout,
  snapshotSwitchBranch,
} from "../api";
import type {
  AgentSandbox,
  Conflict,
  ConflictResolution,
  MergeResult,
  Patch,
  SandboxComparison,
  Snapshot,
  SnapshotNode,
  SnapshotSummary,
  SnapshotTreeView,
} from "../types";

export class SnapshotTimelineService {
  private sessionId: string;
  private treeCache: SnapshotTreeView | null = null;
  private summaryCache = new Map<string, SnapshotSummary>();
  private detailCache = new Map<string, Snapshot>();

  constructor(sessionId: string) {
    this.sessionId = sessionId;
  }

  async loadTree(): Promise<SnapshotTreeView> {
    if (!this.treeCache) {
      this.treeCache = await snapshotGetTreeView(this.sessionId);
    }
    return this.treeCache;
  }

  async loadSummaries(ids: string[]): Promise<SnapshotSummary[]> {
    const uncached = ids.filter((id) => !this.summaryCache.has(id));
    if (uncached.length > 0) {
      const summaries = await snapshotGetSummaries(this.sessionId, uncached);
      summaries.forEach((s) => this.summaryCache.set(s.id, s));
    }
    return ids.map((id) => this.summaryCache.get(id)!).filter(Boolean);
  }

  async loadDetail(id: string): Promise<Snapshot | null> {
    if (!this.detailCache.has(id)) {
      const detail = await snapshotGetDetail(this.sessionId, id);
      if (detail) {
        this.detailCache.set(id, detail);
      }
      return detail;
    }
    return this.detailCache.get(id) || null;
  }

  async createSnapshot(
    patches: Patch[],
    message?: string,
    agentId?: string,
    workspaceId?: string,
  ): Promise<Snapshot> {
    const snapshot = await snapshotCreate({
      sessionId: this.sessionId,
      patches,
      message,
      agentId,
      workspaceId,
    });
    this.treeCache = null;
    this.detailCache.set(snapshot.id, snapshot);
    return snapshot;
  }

  async createBranch(
    branchName: string,
    fromSnapshotId?: string,
    agentId?: string,
    description?: string,
  ): Promise<void> {
    await snapshotCreateBranch({
      sessionId: this.sessionId,
      branchName,
      fromSnapshotId,
      agentId,
      description,
    });
    this.treeCache = null;
  }

  async switchBranch(branchName: string): Promise<void> {
    await snapshotSwitchBranch(this.sessionId, branchName);
    this.treeCache = null;
  }

  async deleteBranch(branchName: string, targetDir?: string | null): Promise<void> {
    await snapshotDeleteBranch(this.sessionId, branchName, targetDir);
    this.treeCache = null;
  }

  async rollback(snapshotId: string, targetDir: string): Promise<void> {
    await snapshotRollback(this.sessionId, snapshotId, targetDir);
    this.treeCache = null;
  }

  /** 切换到任意快照节点（支持前进、后退与跨分支切换工作区文件） */
  async checkout(snapshotId: string, targetDir: string): Promise<void> {
    await snapshotCheckout(this.sessionId, snapshotId, targetDir);
    this.treeCache = null;
  }

  async getCurrent(): Promise<{ branch: string; snapshotId: string }> {
    const [branch, snapshotId] = await snapshotGetCurrent(this.sessionId);
    return { branch, snapshotId };
  }

  clearCache(): void {
    this.treeCache = null;
    this.summaryCache.clear();
    this.detailCache.clear();
  }

  // === P6: 多Agent沙箱方法 ===

  async createSandbox(
    agentId: string,
    baseSnapshotId: string,
    description?: string,
  ): Promise<AgentSandbox> {
    const sandbox = await sandboxCreate({
      sessionId: this.sessionId,
      agentId,
      baseSnapshotId,
      description,
    });
    this.treeCache = null;
    return sandbox;
  }

  async getSandbox(sandboxId: string): Promise<AgentSandbox | null> {
    return sandboxGet(this.sessionId, sandboxId);
  }

  async listSandboxes(): Promise<AgentSandbox[]> {
    return sandboxList(this.sessionId);
  }

  async completeSandbox(sandboxId: string): Promise<void> {
    await sandboxComplete(this.sessionId, sandboxId);
  }

  async abandonSandbox(sandboxId: string): Promise<void> {
    await sandboxAbandon(this.sessionId, sandboxId);
    this.treeCache = null;
  }

  async publishSandbox(sandboxId: string): Promise<string> {
    const result = await sandboxPublish(this.sessionId, sandboxId);
    this.treeCache = null;
    return result;
  }

  async compareSandboxes(): Promise<SandboxComparison[]> {
    return sandboxCompare(this.sessionId);
  }

  // === P7: 分支合并方法 ===

  async previewMerge(
    sourceBranch: string,
    targetBranch: string,
  ): Promise<MergeResult> {
    return mergePreview(this.sessionId, sourceBranch, targetBranch);
  }

  async getMergeConflicts(
    sourceBranch: string,
    targetBranch: string,
  ): Promise<Conflict[]> {
    return mergeGetConflicts(this.sessionId, sourceBranch, targetBranch);
  }

  async executeMerge(
    sourceBranch: string,
    targetBranch: string,
    resolutions: Record<string, ConflictResolution>,
    message?: string,
  ): Promise<Snapshot> {
    const snapshot = await mergeExecute({
      sessionId: this.sessionId,
      sourceBranch,
      targetBranch,
      resolutions,
      message,
    });
    this.treeCache = null;
    return snapshot;
  }
}

function collectAllSnapshotIds(node: SnapshotNode): string[] {
  const ids = [node.id];
  if (node.children) {
    for (const child of node.children) {
      ids.push(...collectAllSnapshotIds(child));
    }
  }
  return ids.filter((id) => id && id.length > 0);
}

export function collectAllIdsFromTree(tree: SnapshotTreeView): string[] {
  const ids: string[] = [];
  for (const branch of tree.branches) {
    ids.push(...collectAllSnapshotIds(branch.root));
  }
  return ids;
}
