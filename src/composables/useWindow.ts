/*
# useWindow.ts — Tauri 窗口控制封装

封装当前窗口基础控制，以及独立监控窗口的创建、定位、聚焦和关闭逻辑。

## Key Exports
- `useWindow`: 返回窗口控制方法集合

## Dependencies
- External: `@tauri-apps/api/window`, `@tauri-apps/api/webviewWindow`, `@tauri-apps/api/dpi`
*/
import { PhysicalPosition, PhysicalSize } from "@tauri-apps/api/dpi";
import {
  availableMonitors,
  currentMonitor,
  getCurrentWindow,
  primaryMonitor,
  Window,
  type Monitor,
} from "@tauri-apps/api/window";
import type { UnlistenFn } from "@tauri-apps/api/event";
import { listen, TauriEvent } from "@tauri-apps/api/event";
import { WebviewWindow } from "@tauri-apps/api/webviewWindow";
import {
  clearCustomWindowStates,
  emitTyped,
  getCustomWindowState,
  listenTyped,
  saveCustomWindowState as saveCustomWindowStateApi,
} from "../api";
import type { CustomWindowState } from "../types";
import { usePreferences, type AgentPanelPosition } from "./usePreferences";

const MAIN_WINDOW_LABEL = "main";
const MONITOR_WINDOW_LABEL = "monitor";
/** 监控窗口默认尺寸与间距（均以逻辑像素定义，落地时按显示器 scaleFactor 换算为物理像素） */
const MONITOR_DEFAULT_LOGICAL_WIDTH = 640;
const MONITOR_DEFAULT_LOGICAL_HEIGHT = 760;
const MONITOR_MIN_LOGICAL_WIDTH = 520;
const MONITOR_MIN_LOGICAL_HEIGHT = 520;
const MONITOR_WINDOW_GAP_LOGICAL = 12;
/** 贴当前屏内侧悬浮时与屏幕边缘的留白（逻辑像素） */
const MONITOR_INSET_MARGIN_LOGICAL = 16;
/** 贴当前屏内侧悬浮时的顶部留白（逻辑像素），避开主窗口自定义标题栏与右上角窗口按钮 */
const MONITOR_INSET_TOP_LOGICAL = 44;
const MAIN_WINDOW_WIDTH = 1600;
const MAIN_WINDOW_HEIGHT = 1000;
const MAIN_WINDOW_X = 80;
const MAIN_WINDOW_Y = 60;
const MIN_VALID_WINDOW_WIDTH = 480;
const MIN_VALID_WINDOW_HEIGHT = 360;
const MINIMIZED_WINDOW_POSITION = -30000;

/** 窗口或屏幕工作区矩形（物理像素坐标系） */
export interface WindowRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export type MonitorPlacement = "dock-right" | "dock-left" | "inset-right" | "inset-left";

export interface ComputeMonitorBoundsInput {
  /** 主窗口外部矩形（物理像素） */
  mainRect: WindowRect;
  /** 主窗口是否处于最大化或全屏状态 */
  mainMaximizedOrFullscreen: boolean;
  /** 主窗口所在显示器的可用工作区（物理像素，已扣除任务栏） */
  workArea: WindowRect | null;
  /** 显示器缩放比例（物理像素 / 逻辑像素） */
  scaleFactor: number;
  /** 用户偏好的监控窗口位置（左 / 右） */
  side: AgentPanelPosition;
  /** 上次保存的监控窗口尺寸（物理像素），无效时回退到默认逻辑尺寸 */
  savedSize?: { width: number; height: number } | null;
}

export interface ComputedMonitorBounds {
  /** 物理像素坐标与尺寸（用于 setPosition / setSize） */
  physical: WindowRect;
  /** 逻辑像素坐标与尺寸（用于 new WebviewWindow 构造参数） */
  logical: WindowRect;
  /** 最终采用的摆放模式 */
  placement: MonitorPlacement;
}

const normalizeScaleFactor = (scaleFactor: number): number => {
  return Number.isFinite(scaleFactor) && scaleFactor > 0 ? scaleFactor : 1;
};

const clampNumber = (value: number, min: number, max: number): number => {
  if (max < min) return min;
  return Math.min(Math.max(value, min), max);
};

const intersectionArea = (a: WindowRect, b: WindowRect): number => {
  const overlapW = Math.min(a.x + a.width, b.x + b.width) - Math.max(a.x, b.x);
  const overlapH = Math.min(a.y + a.height, b.y + b.height) - Math.max(a.y, b.y);
  if (overlapW <= 0 || overlapH <= 0) return 0;
  return overlapW * overlapH;
};

/**
 * 从系统显示器列表中挑选与目标窗口重叠面积最大的显示器。
 * 无论调用方是主窗口还是监控窗口，都能稳定锁定主窗口主体所在的显示器。
 */
export const pickMonitorForRect = (rect: WindowRect, monitors: Monitor[]): Monitor | null => {
  if (monitors.length === 0) return null;
  let bestMonitor: Monitor | null = null;
  let bestArea = -1;
  for (const monitor of monitors) {
    const areaRect: WindowRect = {
      x: monitor.position.x,
      y: monitor.position.y,
      width: monitor.size.width,
      height: monitor.size.height,
    };
    const area = intersectionArea(rect, areaRect);
    if (area > bestArea) {
      bestArea = area;
      bestMonitor = monitor;
    }
  }
  return bestArea > 0 ? bestMonitor : monitors[0];
};

/**
 * 判断窗口是否仍有足够面积落在任意一块可用显示器的工作区内。
 * 用于聚焦已有监控窗口时检测“窗口掉出屏幕外 / 外接显示器已断开”的异常情况。
 */
export const isRectVisibleOnAnyWorkArea = (rect: WindowRect, workAreas: WindowRect[]): boolean => {
  if (workAreas.length === 0) return true;
  if (rect.width <= 0 || rect.height <= 0) return false;
  const minVisibleW = Math.min(120, rect.width * 0.3);
  const minVisibleH = Math.min(48, rect.height * 0.2);
  return workAreas.some((area) => {
    const overlapW = Math.min(rect.x + rect.width, area.x + area.width) - Math.max(rect.x, area.x);
    const overlapH = Math.min(rect.y + rect.height, area.y + area.height) - Math.max(rect.y, area.y);
    return overlapW >= minVisibleW && overlapH >= minVisibleH;
  });
};

/**
 * 计算独立监控窗口的最终物理与逻辑位置和尺寸（纯函数）。
 *
 * 定位优先级：
 * 1. 主窗口未最大化/全屏时，优先放在偏好侧外部（与主窗口并排，互不遮挡）；
 * 2. 若偏好侧外部超出当前屏工作区，尝试另一侧外部；
 * 3. 主窗口最大化/全屏或两侧外部都放不下时，贴当前屏工作区的偏好侧内侧悬浮，
 *    顶部留出标题栏高度，不遮挡主窗口右上角控制按钮；
 * 4. 所有分支最后均执行工作区硬边界钳制，确保窗口绝不掉出可见区域或被任务栏遮挡。
 */
export const computeMonitorWindowBounds = (input: ComputeMonitorBoundsInput): ComputedMonitorBounds => {
  const scale = normalizeScaleFactor(input.scaleFactor);
  const defaultPhysW = Math.round(MONITOR_DEFAULT_LOGICAL_WIDTH * scale);
  const defaultPhysH = Math.round(MONITOR_DEFAULT_LOGICAL_HEIGHT * scale);
  const minPhysW = Math.round(MONITOR_MIN_LOGICAL_WIDTH * scale);
  const minPhysH = Math.round(MONITOR_MIN_LOGICAL_HEIGHT * scale);
  const gap = Math.round(MONITOR_WINDOW_GAP_LOGICAL * scale);
  const insetX = Math.round(MONITOR_INSET_MARGIN_LOGICAL * scale);
  const insetTop = Math.round(MONITOR_INSET_TOP_LOGICAL * scale);
  const insetBottom = Math.round(MONITOR_INSET_MARGIN_LOGICAL * scale);

  const hasValidSavedSize = Boolean(
    input.savedSize &&
      input.savedSize.width >= MIN_VALID_WINDOW_WIDTH &&
      input.savedSize.height >= MIN_VALID_WINDOW_HEIGHT,
  );
  let width = hasValidSavedSize ? Math.round(input.savedSize!.width) : defaultPhysW;
  let height = hasValidSavedSize ? Math.round(input.savedSize!.height) : defaultPhysH;

  const work = input.workArea;
  // 极端情况下拿不到显示器工作区，回退为基于实际宽度的贴外侧坐标
  if (!work || work.width <= 0 || work.height <= 0) {
    const x =
      input.side === "left"
        ? Math.round(input.mainRect.x - width - gap)
        : Math.round(input.mainRect.x + input.mainRect.width + gap);
    const y = Math.round(input.mainRect.y);
    const placement: MonitorPlacement = input.side === "left" ? "dock-left" : "dock-right";
    return {
      physical: { x, y, width, height },
      logical: {
        x: Math.round(x / scale),
        y: Math.round(y / scale),
        width: Math.round(width / scale),
        height: Math.round(height / scale),
      },
      placement,
    };
  }

  const workLeft = work.x;
  const workTop = work.y;
  const workRight = work.x + work.width;
  const workBottom = work.y + work.height;

  // 先确保尺寸不超过当前显示器工作区，避免高分屏记录的尺寸换到小屏后越界
  const maxAllowedW = work.width > insetX * 2 + minPhysW ? work.width - insetX * 2 : work.width;
  const maxAllowedH = work.height;
  width = Math.min(width, maxAllowedW);
  height = Math.min(height, maxAllowedH);

  let x: number;
  let y: number;
  let placement: MonitorPlacement;

  const rightDockX = Math.round(input.mainRect.x + input.mainRect.width + gap);
  const leftDockX = Math.round(input.mainRect.x - width - gap);
  const fitsRightDock = rightDockX >= workLeft && rightDockX + width <= workRight;
  const fitsLeftDock = leftDockX >= workLeft && leftDockX + width <= workRight;

  if (!input.mainMaximizedOrFullscreen) {
    if (input.side === "right" && fitsRightDock) {
      x = rightDockX;
      y = Math.round(input.mainRect.y);
      placement = "dock-right";
    } else if (input.side === "left" && fitsLeftDock) {
      x = leftDockX;
      y = Math.round(input.mainRect.y);
      placement = "dock-left";
    } else if (input.side === "right" && fitsLeftDock) {
      // 偏好右侧但主窗口靠右边缘，改放左侧外部仍可保持并排不遮挡
      x = leftDockX;
      y = Math.round(input.mainRect.y);
      placement = "dock-left";
    } else if (input.side === "left" && fitsRightDock) {
      x = rightDockX;
      y = Math.round(input.mainRect.y);
      placement = "dock-right";
    } else {
      // 两侧外部均放不下：贴当前屏偏好侧内侧悬浮
      const insetAvailH = work.height - insetTop - insetBottom;
      if (insetAvailH >= minPhysH && height > insetAvailH) {
        height = insetAvailH;
      }
      x = input.side === "left" ? workLeft + insetX : workRight - width - insetX;
      y = workTop + insetTop;
      placement = input.side === "left" ? "inset-left" : "inset-right";
    }
  } else {
    // 主窗口最大化 / 全屏：贴当前屏偏好侧内侧悬浮，并避开顶部标题栏控制区
    const insetAvailH = work.height - insetTop - insetBottom;
    if (insetAvailH >= minPhysH && height > insetAvailH) {
      height = insetAvailH;
    }
    x = input.side === "left" ? workLeft + insetX : workRight - width - insetX;
    y = workTop + insetTop;
    placement = input.side === "left" ? "inset-left" : "inset-right";
  }

  // 最终硬边界钳制：保证窗口完整落在当前显示器工作区内，不被屏幕边缘或任务栏截断
  x = Math.round(clampNumber(x, workLeft, workRight - width));
  y = Math.round(clampNumber(y, workTop, workBottom - height));

  return {
    physical: { x, y, width, height },
    logical: {
      x: Math.round(x / scale),
      y: Math.round(y / scale),
      width: Math.round(width / scale),
      height: Math.round(height / scale),
    },
    placement,
  };
};

const readCustomWindowState = async (label: string): Promise<CustomWindowState | null> => {
  return getCustomWindowState(label);
};

const isValidWindowState = (state: CustomWindowState | null): state is CustomWindowState => {
  if (!state) return false;
  if (state.x <= MINIMIZED_WINDOW_POSITION || state.y <= MINIMIZED_WINDOW_POSITION) return false;
  if (state.width < MIN_VALID_WINDOW_WIDTH || state.height < MIN_VALID_WINDOW_HEIGHT) return false;
  return true;
};

const readValidCustomWindowState = async (label: string): Promise<CustomWindowState | null> => {
  const state = await readCustomWindowState(label);
  return isValidWindowState(state) ? state : null;
};

const applyCustomWindowState = async (window: Window | WebviewWindow, state: CustomWindowState | null, skipPosition = false) => {
  if (!isValidWindowState(state)) return false;

  await window.setSize(new PhysicalSize(state.width, state.height));
  if (!skipPosition) {
    await window.setPosition(new PhysicalPosition(state.x, state.y));
  }
  return true;
};

const captureCustomWindowState = async (window: Window | WebviewWindow): Promise<CustomWindowState> => {
  const [size, position, maximized, fullscreen, decorated] = await Promise.all([
    window.outerSize(),
    window.outerPosition(),
    window.isMaximized(),
    window.isFullscreen(),
    window.isDecorated(),
  ]);

  return {
    width: size.width,
    height: size.height,
    x: position.x,
    y: position.y,
    maximized,
    fullscreen,
    decorated,
    updatedAt: Date.now(),
  };
};

const saveCustomWindowState = async (label: string, window: Window | WebviewWindow) => {
  if (await window.isMinimized()) return;

  const state = await captureCustomWindowState(window);
  if (!isValidWindowState(state)) return;

  await saveCustomWindowStateApi(label, state);
};

const resolveMainMonitor = async (mainRect: WindowRect): Promise<Monitor | null> => {
  try {
    const monitors = await availableMonitors();
    const matched = pickMonitorForRect(mainRect, monitors);
    if (matched) return matched;
  } catch {
    // 忽略多屏枚举失败，回退当前/主显示器
  }
  try {
    return (await currentMonitor()) ?? (await primaryMonitor());
  } catch {
    return null;
  }
};

const resolveMonitorWindowBounds = async (
  side: AgentPanelPosition,
  savedState?: CustomWindowState | null,
): Promise<ComputedMonitorBounds> => {
  const mainWindow = await getMainWindow();
  const [mainPosition, mainSize, isMaximized, isFullscreen, mainScaleFactor] = await Promise.all([
    mainWindow.outerPosition(),
    mainWindow.outerSize(),
    mainWindow.isMaximized().catch(() => false),
    mainWindow.isFullscreen().catch(() => false),
    mainWindow.scaleFactor().catch(() => 1),
  ]);

  const mainRect: WindowRect = {
    x: mainPosition.x,
    y: mainPosition.y,
    width: mainSize.width,
    height: mainSize.height,
  };
  const monitor = await resolveMainMonitor(mainRect);
  const workArea: WindowRect | null = monitor
    ? {
        x: monitor.workArea.position.x,
        y: monitor.workArea.position.y,
        width: monitor.workArea.size.width,
        height: monitor.workArea.size.height,
      }
    : null;
  const scaleFactor = monitor?.scaleFactor ?? mainScaleFactor;

  return computeMonitorWindowBounds({
    mainRect,
    mainMaximizedOrFullscreen: isMaximized || isFullscreen,
    workArea,
    scaleFactor,
    side,
    savedSize: savedState ? { width: savedState.width, height: savedState.height } : null,
  });
};

const monitorUrl = (): string => {
  const isDev = window.location.origin.startsWith("http");
  return isDev ? `${window.location.origin}/monitor.html` : "monitor.html";
};

const getMainWindow = async (): Promise<Window> => {
  return (await Window.getByLabel(MAIN_WINDOW_LABEL)) ?? getCurrentWindow();
};

const getMonitorWindow = async (): Promise<WebviewWindow | null> => {
  return WebviewWindow.getByLabel(MONITOR_WINDOW_LABEL);
};

export function useWindow() {
  const closeWindow = async () => {
    const appWindow = getCurrentWindow();
    if (appWindow.label === MAIN_WINDOW_LABEL) {
      await closeMonitorWindow();
    }
    await appWindow.close();
  };

  const minimizeWindow = async () => {
    const appWindow = getCurrentWindow();
    await appWindow.minimize();
  };

  const maximizeWindow = async () => {
    const appWindow = getCurrentWindow();
    await appWindow.toggleMaximize();
  };

  const positionMonitorNextToMain = async (
    monitorWindow: WebviewWindow,
    options?: { side?: AgentPanelPosition; ignoreSavedSize?: boolean },
  ) => {
    const prefs = usePreferences();
    const side = options?.side ?? prefs.agentPanelPosition;
    const savedState = options?.ignoreSavedSize
      ? null
      : await readCustomWindowState(MONITOR_WINDOW_LABEL);
    const bounds = await resolveMonitorWindowBounds(side, savedState);
    await monitorWindow.setSize(new PhysicalSize(bounds.physical.width, bounds.physical.height));
    await monitorWindow.setPosition(new PhysicalPosition(bounds.physical.x, bounds.physical.y));
  };

  const ensureMonitorWindowVisible = async (monitorWindow: WebviewWindow) => {
    try {
      const [pos, size, monitors] = await Promise.all([
        monitorWindow.outerPosition(),
        monitorWindow.outerSize(),
        availableMonitors(),
      ]);
      const workAreas: WindowRect[] = monitors.map((m) => ({
        x: m.workArea.position.x,
        y: m.workArea.position.y,
        width: m.workArea.size.width,
        height: m.workArea.size.height,
      }));
      const currentRect: WindowRect = {
        x: pos.x,
        y: pos.y,
        width: size.width,
        height: size.height,
      };
      if (!isRectVisibleOnAnyWorkArea(currentRect, workAreas)) {
        await positionMonitorNextToMain(monitorWindow);
      }
    } catch {
      // 忽略查询异常，不阻断窗口聚焦
    }
  };

  const focusMonitorWindow = async (): Promise<WebviewWindow | null> => {
    const monitorWindow = await getMonitorWindow();
    if (!monitorWindow) return null;

    // 必须先还原最小化再做可见区检查（Windows 最小化窗口坐标为 -32000）
    if (await monitorWindow.isMinimized()) {
      await monitorWindow.unminimize();
    }
    await ensureMonitorWindowVisible(monitorWindow);
    await monitorWindow.show();
    await monitorWindow.setFocus();
    return monitorWindow;
  };

  const repositionMonitorWindowIfOpen = async (side?: AgentPanelPosition): Promise<void> => {
    try {
      const monitorWindow = await getMonitorWindow();
      if (!monitorWindow) return;
      if (await monitorWindow.isMinimized()) {
        await monitorWindow.unminimize();
      }
      await positionMonitorNextToMain(monitorWindow, { side });
      await monitorWindow.show();
    } catch {
      // 非 Tauri 运行时（如单测环境）或窗口已销毁时静默跳过
    }
  };

  const openMonitorWindow = async (): Promise<WebviewWindow> => {
    const existingWindow = await focusMonitorWindow();
    if (existingWindow) return existingWindow;

    const prefs = usePreferences();
    const savedState = await readCustomWindowState(MONITOR_WINDOW_LABEL);
    const bounds = await resolveMonitorWindowBounds(prefs.agentPanelPosition, savedState);
    // WebviewWindow 构造函数接收逻辑像素，物理像素校准在 tauri://created 后执行
    const monitorWindow = new WebviewWindow(MONITOR_WINDOW_LABEL, {
      url: monitorUrl(),
      title: "执行监控",
      width: bounds.logical.width,
      height: bounds.logical.height,
      x: bounds.logical.x,
      y: bounds.logical.y,
      minWidth: MONITOR_MIN_LOGICAL_WIDTH,
      minHeight: MONITOR_MIN_LOGICAL_HEIGHT,
      decorations: savedState?.decorated ?? false,
      transparent: true,
      resizable: true,
      visible: false,
    });

    await new Promise<void>((resolve, reject) => {
      monitorWindow.once("tauri://created", () => resolve());
      monitorWindow.once("tauri://error", (event) => reject(event.payload));
    });

    await positionMonitorNextToMain(monitorWindow);
    await monitorWindow.show();
    await monitorWindow.setFocus();
    return monitorWindow;
  };

  const closeMonitorWindow = async () => {
    const monitorWindow = await getMonitorWindow();
    if (monitorWindow) {
      await saveCustomWindowState(MONITOR_WINDOW_LABEL, monitorWindow);
    }
    await emitTyped("monitor-window-closed");
    await monitorWindow?.close();
  };

  const onMonitorWindowClosed = async (handler: () => void) => {
    return listenTyped("monitor-window-closed", handler);
  };

  const notifyMonitorSessionChanged = async (sessionId: string | null) => {
    await emitTyped("monitor-session-changed", { sessionId });
  };

  const onMonitorSessionChanged = async (handler: (sessionId: string | null) => void) => {
    return listenTyped("monitor-session-changed", (event) => {
      handler(event.payload.sessionId);
    });
  };

  const notifyMonitorThemeChanged = async (isDark: boolean) => {
    await emitTyped("monitor-theme-changed", { isDark });
  };

  const onMonitorThemeChanged = async (handler: (isDark: boolean) => void) => {
    return listenTyped("monitor-theme-changed", (event) => {
      handler(event.payload.isDark);
    });
  };

  const notifyMonitorLocaleChanged = async (locale: string) => {
    await emitTyped("monitor-locale-changed", { locale });
  };

  const onMonitorLocaleChanged = async (handler: (locale: string) => void) => {
    return listenTyped("monitor-locale-changed", (event) => {
      handler(event.payload.locale);
    });
  };

  const toggleMonitorWindow = async (visible: boolean): Promise<boolean> => {
    if (visible) {
      await closeMonitorWindow();
      return false;
    }

    await openMonitorWindow();
    return true;
  };

  const resetWindowStates = async () => {
    await clearCustomWindowStates();

    const mainWindow = await getMainWindow();
    await mainWindow.setSize(new PhysicalSize(MAIN_WINDOW_WIDTH, MAIN_WINDOW_HEIGHT));
    await mainWindow.setPosition(new PhysicalPosition(MAIN_WINDOW_X, MAIN_WINDOW_Y));

    const monitorWindow = await getMonitorWindow();
    if (monitorWindow) {
      await positionMonitorNextToMain(monitorWindow, { ignoreSavedSize: true });
    }
  };

  const restoreCurrentWindowState = async () => {
    const currentWindow = getCurrentWindow();
    // 监控窗口的尺寸与坐标统一由主窗口在打开/重定位时计算并做工作区边界钳制，
    // 避免挂载时再次 setSize 与 positionMonitorNextToMain 发生竞态导致重新越界
    if (currentWindow.label === MONITOR_WINDOW_LABEL) return;

    const savedState = await readValidCustomWindowState(currentWindow.label);
    if (await applyCustomWindowState(currentWindow, savedState, false)) return;

    if (currentWindow.label === MAIN_WINDOW_LABEL) {
      await currentWindow.setSize(new PhysicalSize(MAIN_WINDOW_WIDTH, MAIN_WINDOW_HEIGHT));
      await currentWindow.setPosition(new PhysicalPosition(MAIN_WINDOW_X, MAIN_WINDOW_Y));
    }
  };

  const persistCurrentWindowState = async () => {
    const currentWindow = getCurrentWindow();
    await saveCustomWindowState(currentWindow.label, currentWindow);
  };

  const watchCurrentWindowState = async () => {
    const currentWindow = getCurrentWindow();
    let saveTimer: ReturnType<typeof window.setTimeout> | null = null;
    let lastSave: Promise<void> = Promise.resolve();
    let closingMainWindow = false;
    const scheduleSave = () => {
      if (saveTimer !== null) {
        window.clearTimeout(saveTimer);
      }
      saveTimer = window.setTimeout(() => {
        lastSave = persistCurrentWindowState();
      }, 300);
    };

    const unlisteners: UnlistenFn[] = [];
    unlisteners.push(await currentWindow.onMoved(scheduleSave));
    unlisteners.push(await currentWindow.onResized(scheduleSave));

    if (currentWindow.label === MAIN_WINDOW_LABEL) {
      unlisteners.push(await currentWindow.onCloseRequested(async (event) => {
        if (closingMainWindow) return;

        event.preventDefault();
        closingMainWindow = true;
        await lastSave;
        // 关闭监控窗口加超时，防止 addEventListener 挂起导致主窗口关不掉
        // 2 秒后无论监控窗口是否关闭成功，都继续关闭主窗口
        await Promise.race([
          closeMonitorWindow(),
          new Promise((resolve) => window.setTimeout(resolve, 2000)),
        ]);
        await currentWindow.close();
      }));
      unlisteners.push(await listen(TauriEvent.WINDOW_DESTROYED, async () => {
        await Promise.race([
          closeMonitorWindow(),
          new Promise((resolve) => window.setTimeout(resolve, 2000)),
        ]);
      }, { target: { kind: "Window", label: MAIN_WINDOW_LABEL } }));
    }

    return () => {
      if (saveTimer !== null) {
        window.clearTimeout(saveTimer);
      }
      unlisteners.forEach((unlisten) => unlisten());
    };
  };

  return {
    closeWindow,
    minimizeWindow,
    maximizeWindow,
    openMonitorWindow,
    closeMonitorWindow,
    focusMonitorWindow,
    positionMonitorNextToMain,
    repositionMonitorWindowIfOpen,
    onMonitorWindowClosed,
    notifyMonitorSessionChanged,
    onMonitorSessionChanged,
    notifyMonitorThemeChanged,
    onMonitorThemeChanged,
    notifyMonitorLocaleChanged,
    onMonitorLocaleChanged,
    toggleMonitorWindow,
    resetWindowStates,
    restoreCurrentWindowState,
    persistCurrentWindowState,
    watchCurrentWindowState,
  };
}
