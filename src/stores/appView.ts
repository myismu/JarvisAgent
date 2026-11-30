//! # appView.ts — 应用视图状态管理
//!
//! 管理主内容区的视图切换（聊天视图 / 扩展中心视图 / 归档管理视图）。
//! 使用独立 store 而非扩展 session store，因为视图切换与会话管理是正交关注点。
//!
//! ## 关键导出
//! - `useAppViewStore`: Pinia store 实例
//! - `activeView`: 当前活跃视图
//! - `showChat()` / `showExtensions()` / `toggleExtensions()` / `showArchive()` / `toggleArchive()`: 视图切换方法
//!
//! ## 依赖
//! - Internal: `../types`
//! - External: `pinia`

import { defineStore } from "pinia";
import { ref, computed } from "vue";
import type { AppView } from "../types";

export const useAppViewStore = defineStore("appView", () => {
  const activeView = ref<AppView>("chat");

  const isChatView = computed(() => activeView.value === "chat");
  const isExtensionsView = computed(() => activeView.value === "extensions");
  // 归档管理视图（列出已归档会话，支持恢复与彻底删除）
  const isArchiveView = computed(() => activeView.value === "archive");
  // Git 可视化管理视图（工作区变更、提交历史拓扑图、分支管理）
  const isGitView = computed(() => activeView.value === "git");

  function setView(view: AppView) {
    activeView.value = view;
  }

  function showChat() {
    activeView.value = "chat";
  }

  function showExtensions() {
    activeView.value = "extensions";
  }

  function toggleExtensions() {
    activeView.value = activeView.value === "extensions" ? "chat" : "extensions";
  }

  function showArchive() {
    activeView.value = "archive";
  }

  /** 再次点击归档入口时回到对话视图，与扩展中心的开关语义保持一致 */
  function toggleArchive() {
    activeView.value = activeView.value === "archive" ? "chat" : "archive";
  }

  function showGit() {
    activeView.value = "git";
  }

  /** 再次点击标题栏 Git 徽标时回到对话视图 */
  function toggleGit() {
    activeView.value = activeView.value === "git" ? "chat" : "git";
  }

  return {
    activeView,
    isChatView,
    isExtensionsView,
    isArchiveView,
    isGitView,
    setView,
    showChat,
    showExtensions,
    toggleExtensions,
    showArchive,
    toggleArchive,
    showGit,
    toggleGit,
  };
});
