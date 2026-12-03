/**
 * # useBackgroundTasks.ts — 监控面板后台任务轮询与控制
 *
 * 管理当前会话的后台任务列表，通过 Tauri `bg-task-done` 事件实现零延迟刷新，
 * 并在面板可见期间保留 3 秒轮询作为异常兜底；组件卸载时自动清理监听与定时器。
 *
 * ## Key Exports
 * - `useBackgroundTasks()`: 返回任务列表、统计派生值与终止/清理方法
 *
 * ## Dependencies
 * - Internal: `@/stores/session`, `@/types`
 * - External: `@tauri-apps/api/core`, `@tauri-apps/api/event`, `vue`
 */
import { computed, onUnmounted, ref, watch, type Ref } from "vue";
import type { UnlistenFn } from "@tauri-apps/api/event";
import {
  clearSessionBackgroundTasks,
  dismissBackgroundTask,
  getBackgroundTasks,
  killBackgroundTask,
  listenTyped,
} from "../../api";
import { useSessionStore } from "../../stores/session";
import type { BackgroundTask } from "../../types";
import { stripAnsi } from "../../utils/ansi";

export function useBackgroundTasks(panelVisible: Ref<boolean>) {
  const session = useSessionStore();
  const backgroundTasks = ref<BackgroundTask[]>([]);
  const dismissingTasks = ref<Set<string>>(new Set());
  /** 监控面板中用户主动展开查看终端输出的任务 ID 集合（默认全部折叠） */
  const expandedTaskIds = ref<Set<string>>(new Set());
  /** 刚刚触发「复制输出」的任务 ID（用于短时反馈「已复制」） */
  const copiedTaskId = ref<string | null>(null);
  /** 用于驱动运行中任务实时耗时走表的当前时间戳 */
  const nowTick = ref(Date.now());
  let backgroundTimer: ReturnType<typeof setInterval> | null = null;
  let elapsedTimer: ReturnType<typeof setInterval> | null = null;
  let copiedResetTimer: ReturnType<typeof setTimeout> | null = null;
  let unlistenDone: UnlistenFn | null = null;
  /** 请求递增版本号：防止切换会话时旧会话的慢响应晚到，覆盖新会话的任务列表 */
  let refreshVersion = 0;

  // 后端已按运行中置顶 + 最新完成倒序排好序，并按 5m/20m 分级 TTL 与单会话 10 条上限管理，前端不再硬切 4 条
  const recentBackgroundTasks = computed(() => backgroundTasks.value);
  const runningBackgroundCount = computed(
    () => backgroundTasks.value.filter((task) => task.status === "running").length,
  );
  const hasDoneBackgroundTasks = computed(
    () => backgroundTasks.value.some((task) => task.status !== "running"),
  );

  const isTaskExpanded = (taskId: string) => expandedTaskIds.value.has(taskId);

  const toggleTaskExpand = (taskId: string) => {
    const next = new Set(expandedTaskIds.value);
    if (next.has(taskId)) next.delete(taskId);
    else next.add(taskId);
    expandedTaskIds.value = next;
  };

  const copyTaskOutput = async (task: BackgroundTask) => {
    const text = stripAnsi(task.result ?? "");
    if (!text) return;
    try {
      await navigator.clipboard.writeText(text);
      copiedTaskId.value = task.id;
      if (copiedResetTimer) clearTimeout(copiedResetTimer);
      copiedResetTimer = setTimeout(() => {
        if (copiedTaskId.value === task.id) copiedTaskId.value = null;
      }, 1500);
    } catch (err) {
      console.error("复制后台任务输出失败:", err);
    }
  };

  const refreshBackgroundTasks = async () => {
    const sid = session.activeSessionId;
    const version = ++refreshVersion;

    // 新建对话（无会话 ID）时直接清空，绝不向后端传 null 拉取全量其他会话的任务
    if (!sid) {
      backgroundTasks.value = [];
      if (expandedTaskIds.value.size > 0) {
        expandedTaskIds.value = new Set();
      }
      return;
    }

    try {
      const list = await getBackgroundTasks(sid);
      // 并发/切会话守卫：若等待期间已切走或发起了更新的拉取，丢弃过期响应
      if (version !== refreshVersion || session.activeSessionId !== sid) {
        return;
      }
      backgroundTasks.value = list;
      nowTick.value = Date.now();
      // 同步清理已不存在的展开态 ID，防止内存堆积
      if (expandedTaskIds.value.size > 0) {
        const validIds = new Set(list.map((t) => t.id));
        let changed = false;
        const next = new Set<string>();
        for (const id of expandedTaskIds.value) {
          if (validIds.has(id)) next.add(id);
          else changed = true;
        }
        if (changed) expandedTaskIds.value = next;
      }
    } catch (err) {
      console.error("加载后台任务失败:", err);
    }
  };

  const dismissTask = async (taskId: string) => {
    dismissingTasks.value.add(taskId);
    try {
      await dismissBackgroundTask(taskId);
      backgroundTasks.value = backgroundTasks.value.filter((t) => t.id !== taskId);
    } catch (err) {
      console.error("清理后台任务失败:", err);
    } finally {
      dismissingTasks.value.delete(taskId);
    }
  };

  const killTask = async (taskId: string) => {
    dismissingTasks.value.add(taskId);
    try {
      await killBackgroundTask(taskId);
      await refreshBackgroundTasks();
    } catch (err) {
      console.error("终止后台任务失败:", err);
    } finally {
      dismissingTasks.value.delete(taskId);
    }
  };

  const clearAllDoneTasks = async () => {
    const sid = session.activeSessionId;
    if (!sid) return;
    try {
      await clearSessionBackgroundTasks(sid);
      await refreshBackgroundTasks();
    } catch (err) {
      console.error("清理后台任务失败:", err);
    }
  };

  void listenTyped("bg-task-done", () => {
    void refreshBackgroundTasks();
  }).then((fn) => {
    unlistenDone = fn;
  });

  // 切换对话或新建对话时立刻清空旧会话列表并同步拉取，消除原先必须等 3 秒轮询的卡顿
  watch(
    () => session.activeSessionId,
    (nextSid, prevSid) => {
      if (nextSid === prevSid) return;
      refreshVersion += 1;
      backgroundTasks.value = [];
      if (expandedTaskIds.value.size > 0) {
        expandedTaskIds.value = new Set();
      }
      if (nextSid && panelVisible.value) {
        void refreshBackgroundTasks();
      }
    },
  );

  watch(
    panelVisible,
    (visible) => {
      if (visible) {
        void refreshBackgroundTasks();
        if (!backgroundTimer) {
          backgroundTimer = setInterval(refreshBackgroundTasks, 3000);
        }
        if (!elapsedTimer) {
          elapsedTimer = setInterval(() => {
            if (runningBackgroundCount.value > 0) {
              nowTick.value = Date.now();
            }
          }, 1000);
        }
      } else {
        if (backgroundTimer) {
          clearInterval(backgroundTimer);
          backgroundTimer = null;
        }
        if (elapsedTimer) {
          clearInterval(elapsedTimer);
          elapsedTimer = null;
        }
      }
    },
    { immediate: true },
  );

  onUnmounted(() => {
    if (backgroundTimer) {
      clearInterval(backgroundTimer);
      backgroundTimer = null;
    }
    if (elapsedTimer) {
      clearInterval(elapsedTimer);
      elapsedTimer = null;
    }
    if (copiedResetTimer) {
      clearTimeout(copiedResetTimer);
      copiedResetTimer = null;
    }
    if (unlistenDone) {
      unlistenDone();
      unlistenDone = null;
    }
  });

  return {
    backgroundTasks,
    dismissingTasks,
    expandedTaskIds,
    copiedTaskId,
    nowTick,
    recentBackgroundTasks,
    runningBackgroundCount,
    hasDoneBackgroundTasks,
    isTaskExpanded,
    toggleTaskExpand,
    copyTaskOutput,
    refreshBackgroundTasks,
    dismissTask,
    killTask,
    clearAllDoneTasks,
  };
}
