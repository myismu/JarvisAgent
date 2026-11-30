/**
 * # lsp.ts — LSP 语言服务设置与生命周期管理领域 API
 *
 * 封装后端 `command/lsp.rs` 的全部 7 个状态探测、配置保存、受管安装/卸载与实例启停命令。
 *
 * ## Key Exports
 * - `getLspStatus` / `saveLspSettings`
 * - `installLspServer` / `uninstallLspServer`
 * - `restartLspServers` / `startLspServer` / `stopLspServer`
 *
 * ## Dependencies
 * - Internal: `./commands`, `@/types`
 */
import type { LspSettings } from "../types";
import { invokeTyped } from "./commands";

export const getLspStatus = () => invokeTyped("get_lsp_status");

export const saveLspSettings = (settings: LspSettings) =>
  invokeTyped("save_lsp_settings", { settings });

export const installLspServer = (language: string) =>
  invokeTyped("install_lsp_server", { language });

export const uninstallLspServer = (language: string) =>
  invokeTyped("uninstall_lsp_server", { language });

export const restartLspServers = () => invokeTyped("restart_lsp_servers");

export const startLspServer = (language: string, workspaceRoot: string) =>
  invokeTyped("start_lsp_server", { language, workspaceRoot });

export const stopLspServer = (language: string, workspaceRoot?: string | null) =>
  invokeTyped("stop_lsp_server", { language, workspaceRoot });

export const validateLspPath = (
  language: string,
  field: "customPath" | "javaHome",
  path: string,
) => invokeTyped("validate_lsp_path", { language, field, path });
