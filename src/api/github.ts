/**
 * # github.ts — GitHub 账号认证与仓库发布强类型 IPC API
 *
 * 封装与 Rust `command/github.rs` 对应的全部 7 个 Tauri 命令，供 `useGitHubStore` 与相关 UI 组件调用。
 *
 * ## Key Exports
 * - `githubGetAuthState()` / `githubSetClientId()`
 * - `githubStartDeviceLogin()` / `githubCancelDeviceLogin()`
 * - `githubRefreshProfile()` / `githubLogout()`
 * - `githubPublishRepo()` / `githubOpenUrl()`
 */
import { invokeTyped } from "./commands";

export const githubGetAuthState = () => invokeTyped("github_get_auth_state");

export const githubSetClientId = (clientId: string | null) =>
  invokeTyped("github_set_client_id", { clientId });

export const githubStartDeviceLogin = () => invokeTyped("github_start_device_login");

export const githubCancelDeviceLogin = () => invokeTyped("github_cancel_device_login");

export const githubRefreshProfile = () => invokeTyped("github_refresh_profile");

export const githubLogout = () => invokeTyped("github_logout");

export const githubPublishRepo = (
  workingDir: string,
  name: string,
  description: string | null,
  isPrivate: boolean,
) => invokeTyped("github_publish_repo", { workingDir, name, description, isPrivate });

export const githubOpenUrl = (url: string) => invokeTyped("github_open_url", { url });
