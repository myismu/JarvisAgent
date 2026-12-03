/**
 * # index.ts — 前端强类型 IPC 与事件 API 统一出口
 *
 * 汇总导出通用调用原语（`invokeTyped` / `listenTyped` / `emitTyped`）以及全部领域 API
 * （会话、配置、权限、检查点、快照沙箱、MCP、LSP、提示词/技能/工具）。
 *
 * ## Key Exports
 * - `invokeTyped` / `CommandMap` / `CommandName`
 * - `listenTyped` / `emitTyped` / `EventMap` / `AgentEventName`
 * - 全部领域强类型 API 函数
 */
export * from "./commands";
export * from "./events";
export * from "./session";
export * from "./config";
export * from "./permission";
export * from "./checkpoint";
export * from "./snapshot";
export * from "./mcp";
export * from "./lsp";
export * from "./extensions";
export * from "./git";
export * from "./github";
export * from "./system";
