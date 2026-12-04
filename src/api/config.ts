/**
 * # config.ts — 应用配置、模型能力、Shell 与窗口偏好领域 API
 *
 * 封装模型配置预设、模型能力查询、Shell 执行方言、UI 偏好与自定义窗口状态的强类型 IPC。
 *
 * ## Key Exports
 * - 模型配置：`getConfig` / `saveConfig` / `getImageCompressConfig` / `getProfileBalance` / `queryDraftBalance` / `getModelCapabilities` / `listModelRegistry` / `listProviderPresets`
 * - Shell 方言：`getShellSettings` / `saveShellSettings`
 * - UI 偏好与窗口状态：`getUiPreferences` / `saveUiPreferences` / `getCustomWindowState` / `saveCustomWindowState` / `clearCustomWindowStates`
 *
 * ## Dependencies
 * - Internal: `./commands`, `@/types`
 */
import type { AppConfig, CustomWindowState, ShellSettings } from "../types";
import { invokeTyped, type UiPreferencesPayload } from "./commands";

export const getConfig = () => invokeTyped("get_config");
export const saveConfig = (newConfig: AppConfig) =>
  invokeTyped("save_config_cmd", { newConfig });
export const getImageCompressConfig = () => invokeTyped("get_image_compress_config");
export const getProfileBalance = (profileId: string, forceRefresh = false) =>
  invokeTyped("get_profile_balance", { profileId, forceRefresh });
export const queryDraftBalance = (baseUrl: string, apiKey: string, forceRefresh = false) =>
  invokeTyped("query_draft_balance", { baseUrl, apiKey, forceRefresh });

export const getModelCapabilities = (modelId: string) =>
  invokeTyped("get_model_capabilities", { modelId });
export const listModelRegistry = () => invokeTyped("list_model_registry");
export const listProviderPresets = () => invokeTyped("list_provider_presets");

export const getShellSettings = () => invokeTyped("get_shell_settings");
export const saveShellSettings = (settings: ShellSettings) =>
  invokeTyped("save_shell_settings", { settings });

export const getUiPreferences = () => invokeTyped("get_ui_preferences");
export const saveUiPreferences = (preferences: UiPreferencesPayload) =>
  invokeTyped("save_ui_preferences", { preferences });

export const getCustomWindowState = (label: string) =>
  invokeTyped("get_custom_window_state", { label });
export const listCustomWindowStates = () => invokeTyped("list_custom_window_states");
export const saveCustomWindowState = (label: string, state: CustomWindowState) =>
  invokeTyped("save_custom_window_state", { label, state });
export const clearCustomWindowStates = () => invokeTyped("clear_custom_window_states");
