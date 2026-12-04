/**
 * # extensions.ts — 提示词、技能与内置工具开关领域 API
 *
 * 封装后端 `command/prompt.rs`、`command/skill.rs`、`command/tool.rs` 及
 * `command/app_config.rs` 中的技能激活开关命令。
 *
 * ## Key Exports
 * - 提示词：`listPrompts` / `getPromptDetail` / `savePrompt` / `resetPrompt` / `getAssembledSystemPrompt`
 * - 技能：`listSkills` / `getSkillDetail` / `getSkillActivations` / `setSkillActive`
 * - 工具：`listTools` / `setToolActive`
 *
 * ## Dependencies
 * - Internal: `./commands`
 */
import { invokeTyped } from "./commands";
import type { CommandMap } from "./commands";

// === 提示词管理 ===
export const listPrompts = (lang?: string | null) =>
  invokeTyped("list_prompts", { lang: lang ?? null });

export const getPromptDetail = (path: string, lang?: string | null) =>
  invokeTyped("get_prompt_detail", { path, lang: lang ?? null });

export const savePrompt = (path: string, content: string, lang?: string | null) =>
  invokeTyped("save_prompt", { path, content, lang: lang ?? null });

export const resetPrompt = (path: string, lang?: string | null) =>
  invokeTyped("reset_prompt", { path, lang: lang ?? null });

export const getAssembledSystemPrompt = (
  args: CommandMap["get_assembled_system_prompt"]["args"],
) => invokeTyped("get_assembled_system_prompt", args);

// === 技能管理 ===
export const listSkills = () => invokeTyped("list_skills");

export const getSkillDetail = (name: string) =>
  invokeTyped("get_skill_detail", { name });

export const getSkillActivations = () => invokeTyped("get_skill_activations");

export const setSkillActive = (skillName: string, active: boolean) =>
  invokeTyped("set_skill_active", { skillName, active });

// === 内置工具开关 ===
export const listTools = () => invokeTyped("list_tools");

export const setToolActive = (toolName: string, enabled: boolean) =>
  invokeTyped("set_tool_active", { toolName, enabled });
