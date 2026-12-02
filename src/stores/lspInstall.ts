/**
 * # lspInstall.ts — 全局 LSP 语言服务安装任务状态仓库
 *
 * 将语言服务（rust-analyzer / typescript-language-server / pyright / jdtls 等）的
 * 下载安装状态与实时进度日志从设置弹窗中抽离到应用级 Pinia Store：
 * - 用户在设置页点击「一键安装」后可随时关闭设置弹窗，右上角 `TitlebarLspMenu` 持续展示进度；
 * - 统一监听后端 `lsp-install-progress` 事件，不因弹窗销毁而丢失日志；
 * - 支持多语言并发/连续安装，以及完成后在右上角浮层清理记录。
 */
import { computed, ref } from 'vue';
import { defineStore } from 'pinia';
import type { UnlistenFn } from '@tauri-apps/api/event';
import { installLspServer, listenTyped } from '../api';
import { extractCommandErrorMessage } from '../utils/commandError';
import type { LspStatusResponse } from '../types';

export type LspInstallTaskStatus = 'installing' | 'completed' | 'failed';

export interface LspInstallTask {
  language: string;
  displayName: string;
  status: LspInstallTaskStatus;
  logs: string[];
  latestMessage: string;
  error?: string;
  startedAt: number;
  finishedAt?: number;
}

/** 语言 ID 到友好展示名的默认映射 */
const LANGUAGE_DISPLAY_NAMES: Record<string, string> = {
  rust: 'Rust (rust-analyzer)',
  typescript: 'TypeScript / Vue',
  python: 'Python (pyright)',
  java: 'Java (jdtls)',
  go: 'Go (gopls)',
  cpp: 'C / C++ (clangd)',
};

export const useLspInstallStore = defineStore('lspInstall', () => {
  const tasks = ref<LspInstallTask[]>([]);
  const latestStatusPayload = ref<LspStatusResponse | null>(null);
  let unlistenProgress: UnlistenFn | null = null;
  let listenerReady = false;

  const activeTasks = computed(() =>
    tasks.value.filter((item) => item.status === 'installing'),
  );
  const finishedTasks = computed(() =>
    tasks.value.filter((item) => item.status !== 'installing'),
  );
  const hasAnyTask = computed(() => tasks.value.length > 0);

  /** 确保全局只注册一次后端 `lsp-install-progress` 监听 */
  async function ensureProgressListener(): Promise<void> {
    if (listenerReady) return;
    listenerReady = true;
    try {
      unlistenProgress = await listenTyped('lsp-install-progress', (ev) => {
        const { language, message } = ev.payload;
        appendProgressLog(language, message);
      });
    } catch {
      listenerReady = false;
    }
  }

  function appendProgressLog(language: string, message: string) {
    const trimmed = message?.trim();
    if (!trimmed) return;
    const idx = tasks.value.findIndex((item) => item.language === language);
    if (idx < 0) return;
    const target = tasks.value[idx];
    const nextLogs = [...target.logs.slice(-39), trimmed];
    tasks.value[idx] = {
      ...target,
      logs: nextLogs,
      latestMessage: trimmed,
    };
  }

  function getTask(language: string): LspInstallTask | undefined {
    return tasks.value.find((item) => item.language === language);
  }

  function isInstalling(language: string): boolean {
    return tasks.value.some(
      (item) => item.language === language && item.status === 'installing',
    );
  }

  /** 启动指定语言服务的后台安装任务（若已在安装中则直接忽略） */
  async function startInstall(
    language: string,
    displayName?: string,
  ): Promise<{ ok: boolean; status?: LspStatusResponse; error?: string }> {
    if (isInstalling(language)) {
      return { ok: false };
    }
    await ensureProgressListener();

    const label = displayName?.trim() || LANGUAGE_DISPLAY_NAMES[language] || language;
    const nextTask: LspInstallTask = {
      language,
      displayName: label,
      status: 'installing',
      logs: ['正在准备下载与安装环境...'],
      latestMessage: '正在准备下载与安装环境...',
      startedAt: Date.now(),
    };

    // 若同语言已有历史记录，置顶替换；否则插入队首
    const remaining = tasks.value.filter((item) => item.language !== language);
    tasks.value = [nextTask, ...remaining];

    try {
      const status = await installLspServer(language);
      latestStatusPayload.value = status;
      const idx = tasks.value.findIndex((item) => item.language === language);
      if (idx >= 0) {
        tasks.value[idx] = {
          ...tasks.value[idx],
          status: 'completed',
          latestMessage: '安装完成，语言服务已就绪',
          finishedAt: Date.now(),
        };
      }
      return { ok: true, status };
    } catch (err) {
      const errMsg = extractCommandErrorMessage(err);
      const idx = tasks.value.findIndex((item) => item.language === language);
      if (idx >= 0) {
        tasks.value[idx] = {
          ...tasks.value[idx],
          status: 'failed',
          error: errMsg,
          latestMessage: errMsg,
          finishedAt: Date.now(),
        };
      }
      return { ok: false, error: errMsg };
    }
  }

  function dismissTask(language: string) {
    tasks.value = tasks.value.filter(
      (item) => !(item.language === language && item.status !== 'installing'),
    );
  }

  function clearFinishedTasks() {
    tasks.value = tasks.value.filter((item) => item.status === 'installing');
  }

  function disposeListener() {
    unlistenProgress?.();
    unlistenProgress = null;
    listenerReady = false;
  }

  return {
    tasks,
    latestStatusPayload,
    activeTasks,
    finishedTasks,
    hasAnyTask,
    ensureProgressListener,
    getTask,
    isInstalling,
    startInstall,
    dismissTask,
    clearFinishedTasks,
    disposeListener,
  };
});
