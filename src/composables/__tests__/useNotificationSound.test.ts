// @vitest-environment happy-dom
/**
 * # useNotificationSound.test.ts — 提示音合成、窗口焦点检测与任务栏闪烁单元测试
 *
 * 覆盖核心行为：
 * 1. `computeMasterGain` 音量曲线钳位在 [0, 0.28] 安全舒适区间
 * 2. 默认 `when_unfocused` 策略下：主窗口或监控窗口处于焦点时不打扰；切出软件后播放合成提示音并触发任务栏闪烁
 * 3. 同类型 2.5 秒冷却防抖（防并行子代理刷屏）与不同类型独立触发
 * 4. 切回软件窗口触发 `focus` 事件后自动清除任务栏闪烁（`requestUserAttention(null)`）
 * 5. `always` / `off` 策略以及设置页 `previewNotificationSound` 试听行为
 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { UserAttentionType } from "@tauri-apps/api/window";
import {
  __resetNotificationSoundForTest,
  computeMasterGain,
  initNotificationLifecycle,
  notifyAgentCue,
  previewNotificationSound,
} from "../useNotificationSound";
import { getNotificationPrefs } from "../usePreferences";

const mainWinMock = {
  isFocused: vi.fn(async () => false),
  isMinimized: vi.fn(async () => false),
  requestUserAttention: vi.fn(async () => {}),
};

const monitorWinMock = {
  isFocused: vi.fn(async () => false),
  isMinimized: vi.fn(async () => false),
  requestUserAttention: vi.fn(async () => {}),
};

let hasMonitorWindow = false;

vi.mock("@tauri-apps/api/window", () => ({
  UserAttentionType: {
    Critical: 1,
    Informational: 2,
  },
  getCurrentWindow: () => mainWinMock,
  Window: {
    getByLabel: vi.fn(async (label: string) => {
      if (label === "main") return mainWinMock;
      if (label === "monitor") return hasMonitorWindow ? monitorWinMock : null;
      return null;
    }),
  },
}));

vi.mock("../usePreferences", () => ({
  getNotificationPrefs: vi.fn(() => ({
    mode: "when_unfocused" as const,
    preset: "chime" as const,
    volume: 60,
    taskbarFlash: true,
  })),
}));

const mockedGetPrefs = vi.mocked(getNotificationPrefs);

interface FakeOsc {
  type: OscillatorType;
  frequency: {
    setValueAtTime: ReturnType<typeof vi.fn>;
    exponentialRampToValueAtTime: ReturnType<typeof vi.fn>;
  };
  connect: ReturnType<typeof vi.fn>;
  start: ReturnType<typeof vi.fn>;
  stop: ReturnType<typeof vi.fn>;
}

function installFakeAudioContext() {
  const oscillators: FakeOsc[] = [];
  const resumeSpy = vi.fn(async () => {});

  class FakeAudioContext {
    state: AudioContextState = "running";
    currentTime = 1.0;
    destination = {};
    resume = resumeSpy;

    createOscillator() {
      const osc: FakeOsc = {
        type: "sine",
        frequency: {
          setValueAtTime: vi.fn(),
          exponentialRampToValueAtTime: vi.fn(),
        },
        connect: vi.fn(),
        start: vi.fn(),
        stop: vi.fn(),
      };
      oscillators.push(osc);
      return osc as unknown as OscillatorNode;
    }

    createGain() {
      return {
        gain: {
          setValueAtTime: vi.fn(),
          linearRampToValueAtTime: vi.fn(),
          exponentialRampToValueAtTime: vi.fn(),
        },
        connect: vi.fn(),
      } as unknown as GainNode;
    }
  }

  Object.defineProperty(window, "AudioContext", {
    configurable: true,
    writable: true,
    value: FakeAudioContext,
  });

  return { oscillators, resumeSpy };
}

describe("useNotificationSound 提示音与任务栏闪烁", () => {
  beforeEach(() => {
    __resetNotificationSoundForTest();
    hasMonitorWindow = false;
    mainWinMock.isFocused.mockReset().mockResolvedValue(false);
    mainWinMock.isMinimized.mockReset().mockResolvedValue(false);
    mainWinMock.requestUserAttention.mockReset().mockResolvedValue(undefined);
    monitorWinMock.isFocused.mockReset().mockResolvedValue(false);
    monitorWinMock.isMinimized.mockReset().mockResolvedValue(false);
    mockedGetPrefs.mockReturnValue({
      mode: "when_unfocused",
      preset: "chime",
      volume: 60,
      taskbarFlash: true,
    });
    // 模拟处于 Tauri 桌面运行期
    (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {};
  });

  afterEach(() => {
    delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__;
  });

  it("computeMasterGain 将音量百分比平滑映射到 [0, 0.28] 安全区间", () => {
    expect(computeMasterGain(0)).toBe(0);
    expect(computeMasterGain(-10)).toBe(0);
    expect(computeMasterGain(60)).toBeGreaterThan(0.1);
    expect(computeMasterGain(60)).toBeLessThan(0.2);
    expect(computeMasterGain(100)).toBe(0.28);
    expect(computeMasterGain(200)).toBe(0.28);
  });

  it("用户在主窗口或独立监控窗口内时不发声、不闪烁；离开软件后同时播放提示音与闪烁任务栏", async () => {
    const { oscillators } = installFakeAudioContext();

    // 1. 主窗口在焦点且未最小化：静默不打扰
    mainWinMock.isFocused.mockResolvedValue(true);
    const inMain = await notifyAgentCue("complete", 10_000);
    expect(inMain).toEqual({ playedSound: false, flashedTaskbar: false });
    expect(oscillators).toHaveLength(0);

    // 2. 主窗口失焦但独立监控窗口在焦点：仍视为在 Jarvis 软件内
    mainWinMock.isFocused.mockResolvedValue(false);
    hasMonitorWindow = true;
    monitorWinMock.isFocused.mockResolvedValue(true);
    const inMonitor = await notifyAgentCue("attention", 10_500);
    expect(inMonitor).toEqual({ playedSound: false, flashedTaskbar: false });

    // 3. 两个窗口均失焦（用户切去其他软件）：发声 + 闪烁任务栏
    monitorWinMock.isFocused.mockResolvedValue(false);
    const unfocused = await notifyAgentCue("complete", 11_000);
    expect(unfocused).toEqual({ playedSound: true, flashedTaskbar: true });
    expect(oscillators).toHaveLength(3); // complete 三和弦
    expect(mainWinMock.requestUserAttention).toHaveBeenCalledWith(UserAttentionType.Informational);
  });

  it("同类提示音在 2.5 秒冷却窗内去重防轰炸，切回窗口后自动清除任务栏闪烁", async () => {
    const { oscillators } = installFakeAudioContext();
    const cleanup = initNotificationLifecycle();

    // 首次触发等待提示音
    const first = await notifyAgentCue("attention", 20_000);
    expect(first).toEqual({ playedSound: true, flashedTaskbar: true });
    expect(oscillators).toHaveLength(2); // attention 双音

    // 1 秒后再次收到并发权限请求：命中冷却静默跳过
    const second = await notifyAgentCue("attention", 21_000);
    expect(second).toEqual({ playedSound: false, flashedTaskbar: false });
    expect(oscillators).toHaveLength(2);

    // 超过 2.5 秒冷却窗后允许再次触发
    const third = await notifyAgentCue("attention", 23_000);
    expect(third).toEqual({ playedSound: true, flashedTaskbar: true });
    expect(oscillators).toHaveLength(4);

    // 用户切回窗口触发 focus 事件：自动清除任务栏高亮
    window.dispatchEvent(new Event("focus"));
    await Promise.resolve();
    expect(mainWinMock.requestUserAttention).toHaveBeenLastCalledWith(null);

    cleanup();
  });

  it("支持 always / off 策略以及设置页一键试听（不触发任务栏闪烁）", async () => {
    const { oscillators } = installFakeAudioContext();
    mainWinMock.isFocused.mockResolvedValue(true);

    // always 模式：前台也响铃，但任务栏不闪烁
    mockedGetPrefs.mockReturnValue({ mode: "always", preset: "chime", volume: 80, taskbarFlash: true });
    const resAlways = await notifyAgentCue("error", 30_000);
    expect(resAlways).toEqual({ playedSound: true, flashedTaskbar: false });
    expect(oscillators).toHaveLength(2);
    expect(mainWinMock.requestUserAttention).not.toHaveBeenCalled();

    // off 且关闭闪烁：完全静默
    mockedGetPrefs.mockReturnValue({ mode: "off", preset: "chime", volume: 80, taskbarFlash: false });
    const resOff = await notifyAgentCue("complete", 40_000);
    expect(resOff).toEqual({ playedSound: false, flashedTaskbar: false });

    // 设置页试听：忽略模式与焦点直接播放，且支持按指定音色预设（温润木琴 / 极简水滴）试听
    const previewOk = await previewNotificationSound("complete");
    expect(previewOk).toBe(true);
    expect(oscillators).toHaveLength(5);
    expect(mainWinMock.requestUserAttention).not.toHaveBeenCalled();

    const marimbaOk = await previewNotificationSound("complete", "marimba");
    expect(marimbaOk).toBe(true);
    expect(oscillators).toHaveLength(9); // marimba complete 共 4 声部

    const dropOk = await previewNotificationSound("complete", "drop");
    expect(dropOk).toBe(true);
    expect(oscillators).toHaveLength(11); // drop complete 共 2 个带滑音正弦声部
    expect(oscillators[9].frequency.exponentialRampToValueAtTime).toHaveBeenCalledTimes(1);
    expect(oscillators[10].frequency.exponentialRampToValueAtTime).toHaveBeenCalledTimes(1);
  });
});
