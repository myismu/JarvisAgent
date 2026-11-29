/**
 * # mcp.ts — MCP 扩展服务领域 API
 *
 * 封装后端 `command/mcp.rs` 的全部 16 个服务管理、工具开关、资源读取、Prompt 渲染与日志查询命令。
 *
 * ## Key Exports
 * - 服务生命周期：`mcpListServers` / `mcpSaveServer` / `mcpDeleteServer` / `mcpImportJson` / `mcpSetServerEnabled` / `mcpSetServerTrusted` / `mcpRestartServer` / `mcpStopServer` / `mcpTestConfig` / `mcpGetServerLogs`
 * - 能力查询：`mcpListTools` / `mcpSetToolEnabled` / `mcpListResources` / `mcpReadResource` / `mcpListPrompts` / `mcpGetPrompt`
 *
 * ## Dependencies
 * - Internal: `./commands`, `@/types`
 */
import type { McpServerConfig } from "../types";
import { invokeTyped } from "./commands";

export const mcpListServers = () => invokeTyped("mcp_list_servers");

export const mcpSaveServer = (name: string, config: McpServerConfig) =>
  invokeTyped("mcp_save_server", { name, config });

export const mcpDeleteServer = (name: string) =>
  invokeTyped("mcp_delete_server", { name });

export const mcpImportJson = (rawJson: string) =>
  invokeTyped("mcp_import_json", { rawJson });

export const mcpSetServerEnabled = (name: string, enabled: boolean) =>
  invokeTyped("mcp_set_server_enabled", { name, enabled });

export const mcpSetServerTrusted = (name: string, trusted: boolean) =>
  invokeTyped("mcp_set_server_trusted", { name, trusted });

export const mcpRestartServer = (name: string) =>
  invokeTyped("mcp_restart_server", { name });

export const mcpStopServer = (name: string) =>
  invokeTyped("mcp_stop_server", { name });

export const mcpTestConfig = (config: McpServerConfig) =>
  invokeTyped("mcp_test_config", { config });

export const mcpListTools = (serverName?: string | null) =>
  invokeTyped("mcp_list_tools", { serverName: serverName ?? null });

export const mcpSetToolEnabled = (
  serverName: string,
  toolName: string,
  enabled: boolean,
) => invokeTyped("mcp_set_tool_enabled", { serverName, toolName, enabled });

export const mcpListResources = (serverName?: string | null) =>
  invokeTyped("mcp_list_resources", { serverName: serverName ?? null });

export const mcpReadResource = (serverName: string, uri: string) =>
  invokeTyped("mcp_read_resource", { serverName, uri });

export const mcpListPrompts = (serverName?: string | null) =>
  invokeTyped("mcp_list_prompts", { serverName: serverName ?? null });

export const mcpGetPrompt = (
  serverName: string,
  promptName: string,
  args?: Record<string, string> | null,
) =>
  invokeTyped("mcp_get_prompt", {
    serverName,
    promptName,
    arguments: args ?? null,
  });

export const mcpGetServerLogs = (name: string) =>
  invokeTyped("mcp_get_server_logs", { name });
