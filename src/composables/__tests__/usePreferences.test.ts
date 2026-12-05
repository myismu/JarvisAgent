// @vitest-environment happy-dom
/**
 * # usePreferences.test.ts — UI 偏好归一化与防静默覆盖单测
 *
 * 覆盖：
 * 1. `normalizePrefs` 对 null / undefined / 原始值 / 数组等畸形入参的防御与深拷贝隔离；
 * 2. 启动期 IPC 返回 null 或抛错时：`prefsReady` 正常就绪、不抛异常、且禁止把默认值写回覆盖磁盘；
 * 3. 启动期正常加载后，偏好变更能按预期防抖落盘。
 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { nextTick } from "vue";

const invokeMock = vi.fn();
const listenMock = vi.fn().mockResolvedValue(() => {});

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: (...args: unknown[]) => listenMock(...args),
}));

async function flushMicrotasks() {
  await Promise.resolve();
  await Promise.resolve();
  await nextTick();
  await Promise.resolve();
}

describe("usePreferences 防御与写盘保护", () => {
  beforeEach(() => {
    vi.resetModules();
    vi.useFakeTimers();
    invokeMock.mockReset();
    listenMock.mockReset();
    listenMock.mockResolvedValue(() => {});
  });

  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it("normalizePrefs 遇到 null / undefined / 非对象入参时返回合法默认值且不抛错", async () => {
    const { normalizePrefs } = await import("../usePreferences");

    const fromNull = normalizePrefs(null);
    const fromUndefined = normalizePrefs(undefined);
    const fromPrimitive = normalizePrefs("corrupted");
    const fromArray = normalizePrefs([1, 2, 3]);

    expect(fromNull.fontSize).toBe(15);
    expect(fromNull.agentApprovalMode).toBe("request_approval");
    expect(fromNull.apiRetryPolicy).toBe("persistent");
    expect(fromUndefined).toEqual(fromNull);
    expect(fromPrimitive).toEqual(fromNull);
    expect(fromArray).toEqual(fromNull);

    // 验证 API 网络重试策略三档归一化与非法值回落
    expect(normalizePrefs({ apiRetryPolicy: "fast" }).apiRetryPolicy).toBe("fast");
    expect(normalizePrefs({ apiRetryPolicy: "extended" }).apiRetryPolicy).toBe("extended");
    expect(normalizePrefs({ apiRetryPolicy: "invalid_tier" }).apiRetryPolicy).toBe("persistent");

    // 验证 Agent 执行上限默认值、范围钳位、0 关闭语义与 absolute >= confirm 强不变式
    expect(fromNull.mainLoopConfirmLimit).toBe(50);
    expect(fromNull.mainLoopAbsoluteLimit).toBe(200);
    expect(fromNull.mainLoopConsecutiveFailLimit).toBe(5);
    expect(fromNull.subagentMaxLoops).toBe(50);
    const normalizedLimits = normalizePrefs({
      mainLoopConfirmLimit: 320,
      mainLoopAbsoluteLimit: 100,
      mainLoopConsecutiveFailLimit: 0,
      subagentMaxLoops: 999,
    });
    expect(normalizedLimits.mainLoopConfirmLimit).toBe(320);
    expect(normalizedLimits.mainLoopAbsoluteLimit).toBe(320);
    expect(normalizedLimits.mainLoopConsecutiveFailLimit).toBe(0);
    expect(normalizedLimits.subagentMaxLoops).toBe(200);

    // 验证返回的引用字段相互隔离，修改不会污染后续默认值
    fromNull.sidebarCollapsedProjectIds.push("p-mutated");
    fromNull.inputDrafts["s-1"] = "draft";
    const fresh = normalizePrefs(null);
    expect(fresh.sidebarCollapsedProjectIds).toEqual([]);
    expect(fresh.inputDrafts).toEqual({});
  });

  it("后端返回 null 时回退默认值、置 prefsReady=true 且禁止后续静默写回磁盘", async () => {
    const warnSpy = vi.spyOn(console, "warn").mockImplementation(() => {});
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "get_ui_preferences") return null;
      return undefined;
    });

    const { usePreferences, prefsReady } = await import("../usePreferences");
    const prefs = usePreferences();
    await flushMicrotasks();

    expect(prefsReady.value).toBe(true);
    expect(prefs.fontSize).toBe(15);
    expect(warnSpy).toHaveBeenCalled();

    // 用户后续修改 UI 状态不应把回退的默认值写回磁盘覆盖原配置
    prefs.setSidebarCollapsed(true);
    await nextTick();
    await vi.advanceTimersByTimeAsync(500);

    const saveCalls = invokeMock.mock.calls.filter(([cmd]) => cmd === "save_ui_preferences");
    expect(saveCalls).toHaveLength(0);
  });

  it("后端 IPC 抛错时回退默认值、置 prefsReady=true 且禁止后续静默写回磁盘", async () => {
    const errorSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "get_ui_preferences") throw new Error("ipc unavailable");
      return undefined;
    });

    const { usePreferences, prefsReady } = await import("../usePreferences");
    const prefs = usePreferences();
    await flushMicrotasks();

    expect(prefsReady.value).toBe(true);
    expect(errorSpy).toHaveBeenCalled();

    prefs.setFontSize(16);
    await nextTick();
    await vi.advanceTimersByTimeAsync(500);

    const saveCalls = invokeMock.mock.calls.filter(([cmd]) => cmd === "save_ui_preferences");
    expect(saveCalls).toHaveLength(0);
  });

  it("后端正常返回合法偏好对象后，修改偏好可正常防抖写盘", async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "get_ui_preferences") return { fontSize: 14 };
      return undefined;
    });

    const { usePreferences, prefsReady } = await import("../usePreferences");
    const prefs = usePreferences();
    await flushMicrotasks();

    expect(prefsReady.value).toBe(true);
    expect(prefs.fontSize).toBe(14);

    prefs.setFontSize(16);
    await nextTick();
    await vi.advanceTimersByTimeAsync(300);

    const saveCalls = invokeMock.mock.calls.filter(([cmd]) => cmd === "save_ui_preferences");
    expect(saveCalls).toHaveLength(1);
  });
});
