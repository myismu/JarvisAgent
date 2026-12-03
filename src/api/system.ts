/**
 * # system.ts — 应用内存占用监控与空闲资源释放强类型 IPC API
 *
 * 封装与 Rust 后端 `command::system` 对应的两个 Tauri 命令调用：
 * - `getAppMemoryMetrics()`: 采集应用及全部托管子进程的实时内存快照
 * - `reclaimIdleMemory()`: 按目标一键释放当前空闲的 LSP / MCP / 冷会话与快照缓存
 *
 * ## Key Exports
 * - `getAppMemoryMetrics()` / `reclaimIdleMemory()`
 *
 * ## Dependencies
 * - Internal: `./commands`, `@/types`
 */
import type {
  AppMemorySnapshot,
  MemoryReclaimResult,
  MemoryReclaimTarget,
} from "../types";
import { invokeTyped } from "./commands";

/** 采集当前应用及全部托管子进程的实时内存快照 */
export function getAppMemoryMetrics(): Promise<AppMemorySnapshot> {
  return invokeTyped("get_app_memory_metrics");
}

/** 手动释放指定类别的空闲资源（跳过正在索引的 LSP、在途调用的 MCP 与活跃会话） */
export function reclaimIdleMemory(
  target: MemoryReclaimTarget,
): Promise<MemoryReclaimResult> {
  return invokeTyped("reclaim_idle_memory", { target });
}
