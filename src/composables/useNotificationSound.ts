/**
 * # useNotificationSound.ts — 桌面提示音合成与后台任务栏闪烁提醒服务
 *
 * 在任务进入完成态（completed）、异常/中断态（failed / interrupted）或等待用户介入态
 * （权限授权、AskUser 咨询卡片、方案审批）时，自动检测用户是否已切出 Jarvis 软件窗口：
 * - 若用户已离开 Jarvis（主窗口与监控窗口均未获焦点或已最小化），按偏好播放 Web Audio 合成提示音，
 *   并同步触发 Tauri 原生 `requestUserAttention` 闪烁 Windows 任务栏图标；
 * - 用户切回软件窗口时自动清除任务栏闪烁。
 *
 * ## Key Exports
 * - `NotificationSoundKind`: 提示音语义类型（`complete` / `attention` / `error`）
 * - `initNotificationLifecycle()`: 在主窗口挂载自动播放解锁与切回消闪监听，返回清理函数
 * - `notifyAgentCue()`: 按偏好与窗口焦点状态触发提示音与任务栏闪烁（带同类型防抖冷却）
 * - `previewNotificationSound()`: 设置页试听指定类型的提示音
 *
 * ## Dependencies
 * - Internal: `./usePreferences`
 * - External: `@tauri-apps/api/window`
 */
import { getCurrentWindow, UserAttentionType, Window } from "@tauri-apps/api/window";
import { getNotificationPrefs, type NotificationSoundPreset } from "./usePreferences";

export type NotificationSoundKind = "complete" | "attention" | "error";

interface ToneNote {
  /** 起始频率（Hz） */
  freq: number;
  /** 可选结束频率（Hz），设置后平滑滑音，用于模拟水滴清澈频移 */
  endFreq?: number;
  /** 相对起始延迟（秒） */
  delaySec: number;
  /** 单音持续时长（秒） */
  durationSec: number;
  /** 可选起音淡入时长（秒，默认 0.014；木琴敲击用更利落的 0.005） */
  attackSec?: number;
  /** 波形类型 */
  wave: OscillatorType;
  /** 相对振幅系数 */
  gainRatio: number;
}

/**
 * 三档桌面提示音音色预设（纯 Web Audio 合成，零外部音频依赖）：
 * - chime（清脆风铃，默认）：清亮通透的正弦/三角波上扬和弦
 * - marimba（温润木琴）：中低音区快速木槌起音 + 短促木质衰减，柔和耐听
 * - drop（极简水滴）：短促纯正弦配细微频率滑音，干净利落存在感轻
 */
const SOUND_PRESET_PATTERNS: Record<
  NotificationSoundPreset,
  Record<NotificationSoundKind, ToneNote[]>
> = {
  chime: {
    complete: [
      { freq: 523.25, delaySec: 0, durationSec: 0.22, wave: "sine", gainRatio: 0.9 },
      { freq: 659.25, delaySec: 0.095, durationSec: 0.24, wave: "sine", gainRatio: 0.95 },
      { freq: 783.99, delaySec: 0.185, durationSec: 0.32, wave: "triangle", gainRatio: 0.62 },
    ],
    attention: [
      { freq: 440.0, delaySec: 0, durationSec: 0.2, wave: "sine", gainRatio: 0.9 },
      { freq: 587.33, delaySec: 0.135, durationSec: 0.28, wave: "sine", gainRatio: 1.0 },
    ],
    error: [
      { freq: 329.63, delaySec: 0, durationSec: 0.2, wave: "triangle", gainRatio: 0.85 },
      { freq: 261.63, delaySec: 0.13, durationSec: 0.28, wave: "triangle", gainRatio: 0.9 },
    ],
  },
  marimba: {
    complete: [
      { freq: 293.66, delaySec: 0, durationSec: 0.16, attackSec: 0.005, wave: "triangle", gainRatio: 0.95 },
      { freq: 369.99, delaySec: 0.085, durationSec: 0.17, attackSec: 0.005, wave: "triangle", gainRatio: 0.95 },
      { freq: 440.0, delaySec: 0.17, durationSec: 0.24, attackSec: 0.005, wave: "sine", gainRatio: 1.0 },
      { freq: 880.0, delaySec: 0.17, durationSec: 0.12, attackSec: 0.004, wave: "sine", gainRatio: 0.22 },
    ],
    attention: [
      { freq: 392.0, delaySec: 0, durationSec: 0.15, attackSec: 0.005, wave: "triangle", gainRatio: 0.95 },
      { freq: 493.88, delaySec: 0.115, durationSec: 0.2, attackSec: 0.005, wave: "triangle", gainRatio: 1.0 },
    ],
    error: [
      { freq: 293.66, delaySec: 0, durationSec: 0.16, attackSec: 0.005, wave: "triangle", gainRatio: 0.9 },
      { freq: 220.0, delaySec: 0.12, durationSec: 0.22, attackSec: 0.005, wave: "triangle", gainRatio: 0.95 },
    ],
  },
  drop: {
    complete: [
      { freq: 520.0, endFreq: 880.0, delaySec: 0, durationSec: 0.13, attackSec: 0.008, wave: "sine", gainRatio: 0.88 },
      { freq: 760.0, endFreq: 1046.5, delaySec: 0.09, durationSec: 0.14, attackSec: 0.008, wave: "sine", gainRatio: 0.65 },
    ],
    attention: [
      { freq: 587.33, endFreq: 783.99, delaySec: 0, durationSec: 0.11, attackSec: 0.008, wave: "sine", gainRatio: 0.85 },
      { freq: 659.25, endFreq: 932.33, delaySec: 0.115, durationSec: 0.13, attackSec: 0.008, wave: "sine", gainRatio: 0.9 },
    ],
    error: [
      { freq: 460.0, endFreq: 270.0, delaySec: 0, durationSec: 0.18, attackSec: 0.008, wave: "sine", gainRatio: 0.9 },
    ],
  },
};

/** 同一类提示音的最小触发间隔（毫秒），防止并行子代理连发多条权限请求时连续轰炸 */
const COOLDOWN_MS = 2500;
const MAIN_WINDOW_LABEL = "main";
const MONITOR_WINDOW_LABEL = "monitor";

let sharedAudioCtx: AudioContext | null = null;
const lastPlayedAt: Partial<Record<NotificationSoundKind, number>> = {};
let taskbarAttentionRequested = false;

function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

function getAudioContextConstructor(): (new () => AudioContext) | null {
  if (typeof window === "undefined") return null;
  const w = window as unknown as {
    AudioContext?: new () => AudioContext;
    webkitAudioContext?: new () => AudioContext;
  };
  return w.AudioContext ?? w.webkitAudioContext ?? null;
}

function ensureAudioContext(): AudioContext | null {
  if (sharedAudioCtx && sharedAudioCtx.state !== "closed") {
    return sharedAudioCtx;
  }
  const Ctor = getAudioContextConstructor();
  if (!Ctor) return null;
  try {
    sharedAudioCtx = new Ctor();
    return sharedAudioCtx;
  } catch {
    return null;
  }
}

/** 用户交互时静默解锁并预热 AudioContext，规避 WebView2 后台自动播放策略限制 */
function unlockAudioContext(): void {
  const ctx = ensureAudioContext();
  if (!ctx) return;
  if (ctx.state === "suspended") {
    void ctx.resume().catch(() => {
      // 忽略解锁失败
    });
  }
}

/** 将 0~100 的音量百分比换算为舒适柔和的线性增益（100% 时封顶 0.28 防破音刺耳） */
export function computeMasterGain(volumePercent: number): number {
  const clamped = Math.max(0, Math.min(100, volumePercent));
  if (clamped <= 0) return 0;
  return Number((0.28 * Math.pow(clamped / 100, 1.35)).toFixed(4));
}

/** 使用 Web Audio API 按指定音色与音量合成并播放柔和提示音 */
export async function playSynthesizedTone(
  kind: NotificationSoundKind,
  volumePercent: number,
  preset: NotificationSoundPreset = "chime",
): Promise<boolean> {
  const masterGain = computeMasterGain(volumePercent);
  if (masterGain <= 0) return false;
  const ctx = ensureAudioContext();
  if (!ctx) return false;
  if (ctx.state === "suspended") {
    try {
      await ctx.resume();
    } catch {
      return false;
    }
  }

  const presetMap = SOUND_PRESET_PATTERNS[preset] ?? SOUND_PRESET_PATTERNS.chime;
  const notes = presetMap[kind];
  const baseTime = ctx.currentTime + 0.01;

  for (const note of notes) {
    const osc = ctx.createOscillator();
    const gain = ctx.createGain();
    osc.type = note.wave;

    const start = baseTime + note.delaySec;
    const attackEnd = start + (note.attackSec ?? 0.014);
    const end = start + note.durationSec;
    const peak = Math.max(0.0001, masterGain * note.gainRatio);

    osc.frequency.setValueAtTime(note.freq, start);
    if (note.endFreq && note.endFreq > 0 && note.endFreq !== note.freq) {
      osc.frequency.exponentialRampToValueAtTime(
        note.endFreq,
        start + note.durationSec * 0.72,
      );
    }

    // 平滑起音与指数自然衰减包络，消除方波切换爆音
    gain.gain.setValueAtTime(0.0001, start);
    gain.gain.linearRampToValueAtTime(peak, attackEnd);
    gain.gain.exponentialRampToValueAtTime(0.0001, end);

    osc.connect(gain);
    gain.connect(ctx.destination);
    osc.start(start);
    osc.stop(end + 0.02);
  }
  return true;
}

/** 检测用户当前是否仍停留在 Jarvis 的任意可见聚焦窗口内（主窗口或独立监控窗口） */
export async function isUserInAppWindow(): Promise<boolean> {
  if (isTauriRuntime()) {
    try {
      const mainWin = (await Window.getByLabel(MAIN_WINDOW_LABEL)) ?? getCurrentWindow();
      const [mainFocused, mainMinimized] = await Promise.all([
        mainWin.isFocused(),
        mainWin.isMinimized(),
      ]);
      if (mainFocused && !mainMinimized) {
        return true;
      }

      const monitorWin = await Window.getByLabel(MONITOR_WINDOW_LABEL).catch(() => null);
      if (monitorWin) {
        const [monFocused, monMinimized] = await Promise.all([
          monitorWin.isFocused(),
          monitorWin.isMinimized(),
        ]);
        if (monFocused && !monMinimized) {
          return true;
        }
      }
      return false;
    } catch {
      // Tauri 窗口查询异常时退回浏览器标准焦点检测
    }
  }

  if (typeof document === "undefined") return true;
  const visible = document.visibilityState === "visible";
  const focused = typeof document.hasFocus === "function" ? document.hasFocus() : true;
  return visible && focused;
}

/** 触发 Windows 任务栏 / macOS Dock 图标提醒（Informational 温和闪烁） */
async function triggerTaskbarAttention(): Promise<boolean> {
  if (!isTauriRuntime()) return false;
  try {
    const mainWin = (await Window.getByLabel(MAIN_WINDOW_LABEL)) ?? getCurrentWindow();
    await mainWin.requestUserAttention(UserAttentionType.Informational);
    taskbarAttentionRequested = true;
    return true;
  } catch {
    return false;
  }
}

/** 用户切回 Jarvis 窗口时清除任务栏闪烁高亮 */
export async function clearTaskbarAttention(): Promise<void> {
  if (!taskbarAttentionRequested || !isTauriRuntime()) return;
  taskbarAttentionRequested = false;
  try {
    const mainWin = (await Window.getByLabel(MAIN_WINDOW_LABEL)) ?? getCurrentWindow();
    await mainWin.requestUserAttention(null);
  } catch {
    // 忽略清理异常
  }
}

/**
 * 触发一次 Agent 状态提醒（提示音 + 可选后台任务栏闪烁）。
 *
 * 判定顺序：
 * 1. 先检查同类冷却窗，避免并行子代理连续刷屏式响铃；
 * 2. 判定用户是否在 Jarvis 窗口内（主窗口与监控窗口均无焦点才算已离开软件）；
 * 3. 若离开软件且开启任务栏闪烁，触发系统任务栏高亮；
 * 4. 若提示音策略满足（`always` 或 `when_unfocused` 且已离开软件），播放对应提示音。
 */
export async function notifyAgentCue(
  kind: NotificationSoundKind,
  nowMs = Date.now(),
): Promise<{ playedSound: boolean; flashedTaskbar: boolean }> {
  const { mode, preset, volume, taskbarFlash } = getNotificationPrefs();
  if (mode === "off" && !taskbarFlash) {
    return { playedSound: false, flashedTaskbar: false };
  }

  const prev = lastPlayedAt[kind];
  if (prev !== undefined && nowMs - prev < COOLDOWN_MS) {
    return { playedSound: false, flashedTaskbar: false };
  }

  const inApp = await isUserInAppWindow();
  const shouldFlash = taskbarFlash && !inApp;
  const shouldPlay =
    volume > 0 && (mode === "always" || (mode === "when_unfocused" && !inApp));

  if (!shouldFlash && !shouldPlay) {
    return { playedSound: false, flashedTaskbar: false };
  }

  // 记录本次冷却起点，确保并发异步事件不会穿透冷却窗
  lastPlayedAt[kind] = nowMs;

  let flashedTaskbar = false;
  let playedSound = false;
  if (shouldFlash) {
    flashedTaskbar = await triggerTaskbarAttention();
  }
  if (shouldPlay) {
    playedSound = await playSynthesizedTone(kind, volume, preset);
  }
  return { playedSound, flashedTaskbar };
}

/** 设置页点击试听或切换音色：忽略焦点与冷却，直接按当前音量播放对应音色（不闪烁任务栏） */
export async function previewNotificationSound(
  kind: NotificationSoundKind,
  presetOverride?: NotificationSoundPreset,
): Promise<boolean> {
  const { preset, volume } = getNotificationPrefs();
  const effectiveVolume = volume > 0 ? volume : 60;
  return playSynthesizedTone(kind, effectiveVolume, presetOverride ?? preset);
}

/** 在主窗口初始化音频解锁与切回消闪监听，返回卸载清理函数 */
export function initNotificationLifecycle(): () => void {
  if (typeof window === "undefined") return () => {};

  const handleInteract = () => {
    unlockAudioContext();
  };
  const handleWindowFocus = () => {
    void clearTaskbarAttention();
  };
  const handleVisibility = () => {
    if (document.visibilityState === "visible") {
      void clearTaskbarAttention();
    }
  };

  window.addEventListener("pointerdown", handleInteract, { capture: true, passive: true });
  window.addEventListener("keydown", handleInteract, { capture: true, passive: true });
  window.addEventListener("focus", handleWindowFocus);
  document.addEventListener("visibilitychange", handleVisibility);

  return () => {
    window.removeEventListener("pointerdown", handleInteract, true);
    window.removeEventListener("keydown", handleInteract, true);
    window.removeEventListener("focus", handleWindowFocus);
    document.removeEventListener("visibilitychange", handleVisibility);
  };
}

/** 仅供单元测试复位模块级冷却与音频单例状态 */
export function __resetNotificationSoundForTest(): void {
  delete lastPlayedAt.complete;
  delete lastPlayedAt.attention;
  delete lastPlayedAt.error;
  taskbarAttentionRequested = false;
  sharedAudioCtx = null;
}
