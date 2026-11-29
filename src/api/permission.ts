/**
 * # permission.ts — 权限控制、会话授权与用户咨询领域 API
 *
 * 封装权限待办状态读取、权限/方案审批决议、权限档位与只读模式设置、
 * 会话级“已允许”清单撤销与清空，以及向用户提问卡片的回答提交与挂起查询。
 *
 * ## Key Exports
 * - 权限审批：`getPermissionState` / `getSessionPermissionSettings` / `resolvePermission`
 * - 权限档位与清单：`setSessionApprovalMode` / `setAgentReadOnly` / `clearSessionAllowances` / `revokeSessionAllowance`
 * - 用户咨询：`resolveUserQuestion` / `getPendingUserQuestions`
 *
 * ## Dependencies
 * - Internal: `./commands`
 */
import { invokeTyped } from "./commands";
import type { CommandMap } from "./commands";

export const getPermissionState = (sessionId: string) =>
  invokeTyped("get_permission_state", { sessionId });

export const getSessionPermissionSettings = (sessionId: string) =>
  invokeTyped("get_session_permission_settings", { sessionId });

export const resolvePermission = (args: CommandMap["resolve_permission"]["args"]) =>
  invokeTyped("resolve_permission", args);

export const setSessionApprovalMode = (sessionId: string, mode: string) =>
  invokeTyped("set_session_approval_mode", { sessionId, mode });

export const setAgentReadOnly = (sessionId: string, enabled: boolean) =>
  invokeTyped("set_agent_read_only", { sessionId, enabled });

export const clearSessionAllowances = (sessionId: string) =>
  invokeTyped("clear_session_allowances", { sessionId });

export const revokeSessionAllowance = (sessionId: string, kind: string, scope: string) =>
  invokeTyped("revoke_session_allowance", { sessionId, kind, scope });

export const resolveUserQuestion = (args: CommandMap["resolve_user_question"]["args"]) =>
  invokeTyped("resolve_user_question", args);

export const getPendingUserQuestions = (sessionId: string) =>
  invokeTyped("get_pending_user_questions", { sessionId });
