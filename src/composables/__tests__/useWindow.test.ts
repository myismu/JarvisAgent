/**
 * useWindow.ts 监控窗口定位与可见性纯函数单测
 *
 * 覆盖：
 * 1. 主窗口最大化（含 Windows -8 边框偏移）贴当前屏左右内侧悬浮并避开标题栏
 * 2. 主窗口未最大化时优先并排贴外侧，单侧空间不足时自动翻到另一侧外侧
 * 3. 主窗口过宽导致两侧外侧均放不下时，退化为当前屏内侧悬浮
 * 4. 高 DPI 缩放（150%）下物理像素与逻辑像素正确换算，及恢复自定义宽度时左侧贴边对齐
 * 5. 小屏幕工作区自动裁剪高度防任务栏遮挡、负坐标副屏匹配与可见性检测
 */
import { describe, expect, it } from "vitest";
import type { Monitor } from "@tauri-apps/api/window";
import {
  computeMonitorWindowBounds,
  isRectVisibleOnAnyWorkArea,
  pickMonitorForRect,
  type WindowRect,
} from "../useWindow";

const makeMonitor = (
  name: string,
  pos: { x: number; y: number },
  size: { width: number; height: number },
  workArea: WindowRect,
  scaleFactor = 1,
): Monitor =>
  ({
    name,
    position: pos,
    size,
    workArea: {
      position: { x: workArea.x, y: workArea.y },
      size: { width: workArea.width, height: workArea.height },
    },
    scaleFactor,
  }) as unknown as Monitor;

describe("computeMonitorWindowBounds", () => {
  const fhdWorkArea: WindowRect = { x: 0, y: 0, width: 1920, height: 1040 };

  it("主窗口最大化时，监控窗口贴当前屏偏好侧内侧悬浮且避开顶部标题栏", () => {
    const rightBounds = computeMonitorWindowBounds({
      // 模拟 Windows 最大化窗口带 -8 隐形边框的场景
      mainRect: { x: -8, y: -8, width: 1936, height: 1056 },
      mainMaximizedOrFullscreen: true,
      workArea: fhdWorkArea,
      scaleFactor: 1,
      side: "right",
    });

    expect(rightBounds.placement).toBe("inset-right");
    expect(rightBounds.physical).toEqual({
      x: 1920 - 640 - 16,
      y: 44,
      width: 640,
      height: 760,
    });
    expect(rightBounds.logical).toEqual(rightBounds.physical);

    const leftBounds = computeMonitorWindowBounds({
      mainRect: { x: -8, y: -8, width: 1936, height: 1056 },
      mainMaximizedOrFullscreen: true,
      workArea: fhdWorkArea,
      scaleFactor: 1,
      side: "left",
    });

    expect(leftBounds.placement).toBe("inset-left");
    expect(leftBounds.physical).toEqual({
      x: 16,
      y: 44,
      width: 640,
      height: 760,
    });
  });

  it("主窗口未最大化且偏好侧空间充足时，优先并排贴在主窗口外侧", () => {
    const rightBounds = computeMonitorWindowBounds({
      mainRect: { x: 100, y: 60, width: 1100, height: 900 },
      mainMaximizedOrFullscreen: false,
      workArea: fhdWorkArea,
      scaleFactor: 1,
      side: "right",
    });

    expect(rightBounds.placement).toBe("dock-right");
    expect(rightBounds.physical).toEqual({
      x: 1212,
      y: 60,
      width: 640,
      height: 760,
    });

    const leftBounds = computeMonitorWindowBounds({
      mainRect: { x: 750, y: 80, width: 1100, height: 900 },
      mainMaximizedOrFullscreen: false,
      workArea: fhdWorkArea,
      scaleFactor: 1,
      side: "left",
    });

    expect(leftBounds.placement).toBe("dock-left");
    expect(leftBounds.physical).toEqual({
      x: 750 - 640 - 12,
      y: 80,
      width: 640,
      height: 760,
    });
  });

  it("主窗口未最大化但靠右边缘导致右侧放不下时，自动翻到左侧外侧保持并排", () => {
    const bounds = computeMonitorWindowBounds({
      mainRect: { x: 760, y: 60, width: 1140, height: 900 },
      mainMaximizedOrFullscreen: false,
      workArea: fhdWorkArea,
      scaleFactor: 1,
      side: "right",
    });

    expect(bounds.placement).toBe("dock-left");
    expect(bounds.physical.x).toBe(760 - 640 - 12);
    expect(bounds.physical.x).toBeGreaterThanOrEqual(fhdWorkArea.x);
  });

  it("主窗口未最大化但宽度过大导致两侧外侧都放不下时，退化为当前屏内侧悬浮", () => {
    const bounds = computeMonitorWindowBounds({
      mainRect: { x: 40, y: 40, width: 1840, height: 940 },
      mainMaximizedOrFullscreen: false,
      workArea: fhdWorkArea,
      scaleFactor: 1,
      side: "right",
    });

    expect(bounds.placement).toBe("inset-right");
    expect(bounds.physical.x + bounds.physical.width).toBeLessThanOrEqual(fhdWorkArea.width);
    expect(bounds.physical.y).toBe(44);
  });

  it("150% 高分屏缩放下正确区分物理像素与逻辑像素，并按保存宽度计算左侧坐标", () => {
    const qhdWorkArea: WindowRect = { x: 0, y: 0, width: 2560, height: 1380 };
    const defaultBounds = computeMonitorWindowBounds({
      mainRect: { x: 0, y: 0, width: 2560, height: 1380 },
      mainMaximizedOrFullscreen: true,
      workArea: qhdWorkArea,
      scaleFactor: 1.5,
      side: "right",
    });

    expect(defaultBounds.physical.width).toBe(960);
    expect(defaultBounds.physical.height).toBe(1140);
    expect(defaultBounds.logical.width).toBe(640);
    expect(defaultBounds.logical.height).toBe(760);
    expect(defaultBounds.physical.x + defaultBounds.physical.width).toBeLessThanOrEqual(2560);

    // 左侧并排应使用保存的物理宽度 800，而不是写死的默认宽度
    const customWidthLeft = computeMonitorWindowBounds({
      mainRect: { x: 900, y: 100, width: 1400, height: 1100 },
      mainMaximizedOrFullscreen: false,
      workArea: qhdWorkArea,
      scaleFactor: 1.5,
      side: "left",
      savedSize: { width: 800, height: 900 },
    });

    expect(customWidthLeft.placement).toBe("dock-left");
    expect(customWidthLeft.physical.width).toBe(800);
    expect(customWidthLeft.physical.x).toBe(900 - 800 - 18);
  });

  it("小屏幕工作区自动裁剪窗口高度，保证底部不被任务栏遮挡", () => {
    const smallWorkArea: WindowRect = { x: 0, y: 0, width: 1366, height: 728 };
    const bounds = computeMonitorWindowBounds({
      mainRect: { x: 0, y: 0, width: 1366, height: 728 },
      mainMaximizedOrFullscreen: true,
      workArea: smallWorkArea,
      scaleFactor: 1,
      side: "right",
    });

    expect(bounds.placement).toBe("inset-right");
    expect(bounds.physical.y).toBe(44);
    expect(bounds.physical.height).toBe(728 - 44 - 16);
    expect(bounds.physical.y + bounds.physical.height).toBeLessThanOrEqual(728);
  });

  it("主窗口位于负坐标副屏最大化时，贴在该副屏内侧工作区而非漂移到主屏", () => {
    const leftScreenWorkArea: WindowRect = { x: -1920, y: 0, width: 1920, height: 1040 };
    const bounds = computeMonitorWindowBounds({
      mainRect: { x: -1920, y: 0, width: 1920, height: 1040 },
      mainMaximizedOrFullscreen: true,
      workArea: leftScreenWorkArea,
      scaleFactor: 1,
      side: "right",
    });

    expect(bounds.placement).toBe("inset-right");
    expect(bounds.physical.x).toBe(-640 - 16);
    expect(bounds.physical.x).toBeGreaterThanOrEqual(-1920);
    expect(bounds.physical.x + bounds.physical.width).toBeLessThanOrEqual(0);
  });
});

describe("pickMonitorForRect & isRectVisibleOnAnyWorkArea", () => {
  it("按重叠面积最大匹配主窗口所在显示器", () => {
    const leftMonitor = makeMonitor(
      "LEFT",
      { x: -1920, y: 0 },
      { width: 1920, height: 1080 },
      { x: -1920, y: 0, width: 1920, height: 1040 },
    );
    const primary = makeMonitor(
      "MAIN",
      { x: 0, y: 0 },
      { width: 2560, height: 1440 },
      { x: 0, y: 0, width: 2560, height: 1400 },
    );

    // 主窗口跨屏拖放但 80% 面积落在左侧副屏
    const picked = pickMonitorForRect(
      { x: -1000, y: 100, width: 1200, height: 800 },
      [primary, leftMonitor],
    );
    expect(picked?.name).toBe("LEFT");
  });

  it("能准确判断监控窗口是否已掉出所有可用显示器工作区", () => {
    const workAreas: WindowRect[] = [{ x: 0, y: 0, width: 1920, height: 1040 }];

    // 正常停在屏内
    expect(
      isRectVisibleOnAnyWorkArea({ x: 1200, y: 44, width: 640, height: 760 }, workAreas),
    ).toBe(true);

    // 被挤到屏幕右侧外面（旧逻辑的经典 bug 坐标）
    expect(
      isRectVisibleOnAnyWorkArea({ x: 1932, y: 0, width: 640, height: 760 }, workAreas),
    ).toBe(false);

    // 被挤到屏幕左侧负坐标外面
    expect(
      isRectVisibleOnAnyWorkArea({ x: -652, y: 0, width: 640, height: 760 }, workAreas),
    ).toBe(false);
  });
});
