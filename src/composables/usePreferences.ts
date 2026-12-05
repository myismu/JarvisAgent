import { computed, ref, watch } from "vue";
import { getUiPreferences, listenTyped, saveUiPreferences } from "../api";
import type {
  AgentApprovalDefaultMode,
  AgentAudience,
  AgentUserMode,
  AgentWorkMode,
  UiPreferences as BackendUiPreferences,
} from "../types";
import { DEFAULT_LOCALE, normalizeLocale, type AppLocale } from "../i18n";
import { parseThinkingDefault, type ThinkingDefault } from "../utils/thinking";
import {
  applyCodeThemeToDom,
  applyFontFamilyToDom,
  applyThemeAppearanceToDom,
  DARK_THEME_PRESETS,
  DEFAULT_DARK_THEME,
  DEFAULT_LIGHT_THEME,
  LIGHT_THEME_PRESETS,
  normalizeCodeThemePreset,
  normalizeFontFamilyPreset,
  normalizeThemeColorConfig,
  normalizeThemeMode,
  normalizeUiContrast,
  type CodeThemePreset,
  type FontFamilyPreset,
  type ThemeColorConfig,
  type ThemeMode,
  type UiContrast,
} from "../utils/appearance";

export type AgentPanelPosition = "left" | "right";
/** 提示音触发时机：仅离开软件界面时（默认）/ 始终提示 / 关闭 */
export type NotificationSoundMode = "when_unfocused" | "always" | "off";
/** 提示音音色预设：清脆风铃（默认）/ 温润木琴 / 极简水滴 */
export type NotificationSoundPreset = "chime" | "marimba" | "drop";
/** 侧边栏内存微标显示单位：内存大小（默认）/ 宿主机总内存占比 */
export type MemoryIndicatorUnit = "mb" | "percent";
/** 系统提示词语言设置模式：跟随界面语言（默认）/ 强制中文 / 强制英文 */
export type PromptLanguageMode = "auto" | "zh" | "en";
/** 系统提示词实际生效语言（二值，发往后端提示词拼装与管理接口） */
export type PromptLang = "zh" | "en";
/** API 网络重试策略档位：快速（3 次）/ 持久（10 次，默认）/ 超长（14 次） */
export type ApiRetryPolicy = "fast" | "persistent" | "extended";

/** 归一化 API 网络重试策略（非法值回落 persistent） */
export function normalizeApiRetryPolicy(value: unknown): ApiRetryPolicy {
  return value === "fast" || value === "extended" ? value : "persistent";
}

/** 归一化系统提示词语言模式（非法值回落 auto） */
export function normalizePromptLanguageMode(value: unknown): PromptLanguageMode {
  return value === "zh" || value === "en" ? value : "auto";
}

/**
 * 结合设置态 `promptLanguage` 与常规设置的 `locale` 推导实际生效的系统提示词语言。
 * 口径与 Rust 端 `PromptLang::resolve` 严格一致：中文界面用 `zh`，其余语种一律用 `en`。
 */
export function resolvePromptLang(mode: PromptLanguageMode, appLocale: AppLocale): PromptLang {
  if (mode === "zh" || mode === "en") return mode;
  return appLocale.toLowerCase().startsWith("zh") ? "zh" : "en";
}

/**
 * 上传图片的压缩档位（三档）。
 *
 * 档位是**用户的选择意图**，`IMAGE_COMPRESS_TIERS` 里的宽高数值是它的**实现细节**，
 * 两者都落库（后端 `UiPreferences` 里是两个独立字段），因此任何一处改动都要同步另一处。
 * 之所以不直接暴露数值输入框：普通用户无法判断 1568 和 1920 的差别。
 */
export type ImageCompressTier = "eco" | "standard" | "hd";

/** 档位 → 压缩参数。数值与后端 `app_config.rs` 的默认值同源，改这里要同步改后端。 */
export const IMAGE_COMPRESS_TIERS: Record<ImageCompressTier, { maxWidth: number; maxHeight: number; quality: number }> = {
  // 约 1229 token/张（Anthropic 官方文档给出的安全档）
  eco: { maxWidth: 1280, maxHeight: 720, quality: 0.8 },
  // 约 1874 token/张；1568 是 Anthropic 服务端长边硬上限，超过也会被压到 1568
  standard: { maxWidth: 1568, maxHeight: 896, quality: 0.8 },
  // 约 2765 token/张；仅在小字/密集截图需要保真时用
  hd: { maxWidth: 1920, maxHeight: 1080, quality: 0.8 },
};

/**
 * 把档位对应的数值写进偏好对象。
 *
 * 存在的意义是收口"档位→数值"这一次映射，避免各处重复写 `Object.assign`：
 * 档位表的键（`maxWidth/maxHeight/quality`）与偏好字段名（`imageMaxWidth/...`）
 * **不同名**，直接 assign 只会多出废键、真正的字段一个都不改。这里显式逐字段赋值。
 */
function applyImageTier(prefs: UiPreferences, tier: ImageCompressTier) {
  const t = IMAGE_COMPRESS_TIERS[tier] ?? IMAGE_COMPRESS_TIERS.standard;
  prefs.imageMaxWidth = t.maxWidth;
  prefs.imageMaxHeight = t.maxHeight;
  prefs.imageQuality = t.quality;
}

interface UiPreferences {
  fontSize: number;
  autoScroll: boolean;
  /**
   * 轮次运行中是否展开「执行过程」。
   *
   * 开启（默认）：本轮进行中展开执行过程，但**只显示摘要行**（「执行中 · 用时 X · X 步」
   * 下方的思考、工具调用、日志摘要），每行内容仍需用户自己点开；
   * 关闭：运行中也只剩摘要头那一行。
   *
   * ⚠️ 与「本轮是否结束」无关：轮次结束后执行过程一律收起，历史消息也一律收起。
   * 它只管**运行中**这一段时间窗口的表现，因此改动它不会影响已完成的历史渲染。
   */
  expandExecutionWhileRunning: boolean;
  agentPanelPosition: AgentPanelPosition;
  sidebarCollapsed: boolean;
  /** 会话列表「项目」总区块折叠（一次收起所有项目分组） */
  sidebarProjectsCollapsed: boolean;
  /** 会话列表「独立会话」区块折叠 */
  sidebarStandaloneCollapsed: boolean;
  /** 被折叠的项目分组 id（只存折叠的，默认展开） */
  sidebarCollapsedProjectIds: string[];
  agentPanelVisible: boolean;
  agentAudience: AgentAudience;
  agentWorkMode: AgentWorkMode;
  /**
   * 权限档位**默认值**：请求审批（默认）/ 帮我批准。
   *
   * 刻意不含 full_approve：完全批准只能在绑定项目的会话里按会话开启，不能当全局默认
   * （理由见 `types/index.ts` 的 `AgentApprovalDefaultMode`）。
   */
  agentApprovalMode: AgentApprovalDefaultMode;
  /**
   * 深度思考的**设置默认档位**（三值）：跟随后端 `UiPreferences.thinking_default`。
   *
   * - `follow_global`（默认）：按**模型能力**推导——强制思考的模型（如 DeepSeek）为开，
   *   其余为关；
   * - `on` / `off`：无论模型如何都开 / 关。
   *
   * ⚠️ 它只决定**新建会话首次发消息时**固化的值（后端 `start_run` 解析并落库），
   * 此后改动设置**不会**回溯影响任何已有会话。与输入框里的会话级开关是两个层次。
   */
  thinkingDefault: ThinkingDefault;
  locale: AppLocale;
  /** 系统提示词语言模式（默认跟随常规设置的界面语言，也可在提示词页显式锁定中/英文） */
  promptLanguage: PromptLanguageMode;
  agentMessageOpacity: number;
  userMessageOpacity: number;
  /** 主题模式：跟随系统 / 浅色 / 深色 */
  themeMode: ThemeMode;
  /** 界面对比度：默认 / 高对比 */
  uiContrast: UiContrast;
  /** 界面字体方案 */
  fontFamily: FontFamilyPreset;
  /** 自定义本机字体名（fontFamily === "custom" 时生效） */
  customFontFamily: string;
  /** 浅色模式自定义主题色 */
  lightTheme: ThemeColorConfig;
  /** 深色模式自定义主题色 */
  darkTheme: ThemeColorConfig;
  /** 代码块语法高亮风格 */
  codeTheme: CodeThemePreset;
  reflectionMode: "always" | "smart" | "off";
  /**
   * 崩溃保护（实时保存）。
   *
   * 开启后，流式进行中的文本/思考会**攒批落库**（约 200ms 或 1KB 触发一次，
   * 工具启动/参数这类结构事件则立即落盘），进程被强杀/断电后重启能恢复到
   * 崩溃前的半截内容。
   *
   * 关闭（默认）时只在**每轮（loop）收尾**写一次，落库次数少、开销低；代价是
   * 进程崩溃会丢掉**正在进行**的那一轮（已完成的历史轮不受影响）。
   *
   * ⚠️ 纯全局设置：后端在每轮开始时读一次快照，**中途改动不影响进行中的轮次**。
   */
  crashProtection: boolean;
  /**
   * 图片压缩档位。
   *
   * ⚠️ 这三个字段必须在前端声明齐全：`save_ui_preferences` 是全量替换结构体，
   * 少一个字段，后端就会把它当成"未提供"回落到默认值。早期没有 UI 绑定时没暴露问题，
   * 现在有了档位选择器，漏掉就会被下一次偏好保存悄悄冲掉。
   */
  imageCompressTier: ImageCompressTier;
  imageMaxWidth: number;
  imageMaxHeight: number;
  imageQuality: number;
  /**
   * 未发送的输入草稿：`sessionId → 原文`。
   *
   * 存在意义：输入框是常驻组件（`App.vue` 里的 `<TerminalInput />` 无 key），
   * 切会话时实例不重建，`userInput` 是组件内 ref——不按会话隔离就会出现
   * 「A 里打了一半，切到 B 还留着，一回车发错会话」。
   *
   * 键 `__new__` 表示尚未落库的新会话。
   */
  inputDrafts: Record<string, string>;
  /** Git 变更页单批拉取文件数上限（滚动到底自动续载下一批） */
  gitStatusLimit: number;
  /** Git 历史页提交记录每批拉取条数（滚动到底自动续载） */
  gitLogPageSize: number;
  /** GitHub 审查（PR）与 Issues 列表每批拉取条数（滚动到底自动续载） */
  githubPageSize: number;
  /** 提示音触发时机（仅离开软件界面时 / 始终提示 / 关闭） */
  notificationSoundMode: NotificationSoundMode;
  /** 提示音音色预设（清脆风铃 / 温润木琴 / 极简水滴） */
  notificationSoundPreset: NotificationSoundPreset;
  /** 提示音音量百分比（0~100） */
  notificationSoundVolume: number;
  /** 离开软件界面收到提醒时是否同步闪烁 Windows 任务栏图标 */
  notificationTaskbarFlash: boolean;
  /** 侧边栏底部是否显示应用内存占用微标（默认开启） */
  showMemoryIndicator: boolean;
  /** 内存微标显示单位：MB（默认）或百分比 */
  memoryIndicatorUnit: MemoryIndicatorUnit;
  /** 是否全局启用模型平台余额查询与输入栏遥测条展示（默认开启） */
  showProviderBalance: boolean;
  /** API 网络重试策略：fast（快速 3 次）/ persistent（持久 10 次，默认）/ extended（超长 14 次） */
  apiRetryPolicy: ApiRetryPolicy;
  /** 主 Agent 分段循环确认轮数（10..=500，默认 50） */
  mainLoopConfirmLimit: number;
  /** 主 Agent 单次任务绝对循环硬上限（20..=1000 且 >= 分段确认轮数，默认 200） */
  mainLoopAbsoluteLimit: number;
  /** 主 Agent 连续全败提前确认阈值（0 表示关闭，否则 2..=20，默认 5） */
  mainLoopConsecutiveFailLimit: number;
  /** 子代理最大循环轮数（10..=200，默认 50） */
  subagentMaxLoops: number;
}

/** Agent 执行循环上限默认值与合法边界（与后端 app_config.rs 严格对齐） */
export const AGENT_LOOP_LIMIT_DEFAULTS = {
  mainLoopConfirmLimit: 50,
  mainLoopAbsoluteLimit: 200,
  mainLoopConsecutiveFailLimit: 5,
  subagentMaxLoops: 50,
} as const;

export const AGENT_LOOP_LIMIT_BOUNDS = {
  confirmMin: 10,
  confirmMax: 500,
  absoluteMin: 20,
  absoluteMax: 1000,
  consecutiveFailMin: 2,
  consecutiveFailMax: 20,
  subagentMin: 10,
  subagentMax: 200,
} as const;

/** 归一化整数并钳位到 [min, max]；非有限数或 <= 0 时回落 fallback */
function clampPositiveInt(value: unknown, fallback: number, min: number, max: number): number {
  const num = typeof value === "number" ? value : Number(value);
  if (!Number.isFinite(num) || num <= 0) return fallback;
  return Math.max(min, Math.min(max, Math.round(num)));
}

/** 归一化连续全败阈值：0 表示关闭，非 0 时钳位到 [2, 20]，非数字回落默认 5 */
function normalizeConsecutiveFailLimit(value: unknown): number {
  const num = typeof value === "number" ? value : Number(value);
  if (!Number.isFinite(num) || num < 0) {
    return AGENT_LOOP_LIMIT_DEFAULTS.mainLoopConsecutiveFailLimit;
  }
  const rounded = Math.round(num);
  if (rounded === 0) return 0;
  return Math.max(
    AGENT_LOOP_LIMIT_BOUNDS.consecutiveFailMin,
    Math.min(AGENT_LOOP_LIMIT_BOUNDS.consecutiveFailMax, rounded),
  );
}

/**
 * 界面字号挡位（px，12~18 逐像素可选）。**这里是唯一出处** —— 设置面板下拉选项与 normalizePrefs 吸附共用它。
 * 默认基准为 15px。
 */
export const FONT_SIZE_PRESETS = [12, 13, 14, 15, 16, 17, 18] as const;
/** Git 变更文件单批上限挡位（与设置面板、后端 clamp 范围对齐） */
export const GIT_STATUS_LIMIT_PRESETS = [100, 300, 500, 1000] as const;
/** Git 提交历史单批拉取条数挡位 */
export const GIT_LOG_PAGE_SIZE_PRESETS = [50, 100, 200] as const;
/** GitHub PR / Issues 单批拉取条数挡位（受 GitHub API 单页最多 100 条约束） */
export const GITHUB_PAGE_SIZE_PRESETS = [20, 30, 50, 100] as const;

// 曾经还有一档「代码字体大小」（CODE_FONT_SIZE_PRESETS = [11, 13, 15, 17]），已移除：
// 它存绝对 px、与界面字号脱钩，而且只覆盖 9 条 CSS 规则 —— diff 视图、权限弹窗的命令
// 预览、设置里的 JSON 查看器都不跟随，「代码字号」这个名字承诺的一致性它并不兑现。
// 现在代码字号是正文的固定倍率，见 global.css 的 --code-font-size。
//
// 后端 `UiPreferences.code_font_size: i32` 字段**保留不动**：老配置照常能读，前端不再
// 发送它，`#[serde(default = "default_code_font_size")]` 会兜住默认值。
/** 把任意数值吸附到最近的挡位。挡位是唯一写入口，但库里可能存着旧版本写的任意值。 */
function snapToNearestPreset(value: number, presets: readonly number[]): number {
  return presets.reduce(
    (best, p) => (Math.abs(p - value) < Math.abs(best - value) ? p : best),
    presets[0],
  );
}

const defaults: UiPreferences = {
  fontSize: 15,
  autoScroll: true,
  expandExecutionWhileRunning: true,
  agentPanelPosition: "right",
  sidebarCollapsed: false,
  sidebarProjectsCollapsed: false,
  sidebarStandaloneCollapsed: false,
  sidebarCollapsedProjectIds: [],
  agentPanelVisible: false,
  agentAudience: "developer",
  agentWorkMode: "edit",
  agentApprovalMode: "request_approval",
  thinkingDefault: "follow_global",
  locale: DEFAULT_LOCALE,
  agentMessageOpacity: 0,
  // 用户消息默认显示实心浅灰气泡（Codex 风格），与无底色的 Agent 回复形成主次
  userMessageOpacity: 100,
  themeMode: "light",
  uiContrast: "default",
  fontFamily: "default",
  customFontFamily: "",
  lightTheme: { ...DEFAULT_LIGHT_THEME },
  darkTheme: { ...DEFAULT_DARK_THEME },
  codeTheme: "auto",
  reflectionMode: "smart",
  // 默认关：绝大多数场景下"进程崩溃"不是常态，没必要让每一轮都背上帧级写库的开销
  crashProtection: false,
  imageCompressTier: "standard",
  imageMaxWidth: IMAGE_COMPRESS_TIERS.standard.maxWidth,
  imageMaxHeight: IMAGE_COMPRESS_TIERS.standard.maxHeight,
  imageQuality: IMAGE_COMPRESS_TIERS.standard.quality,
  inputDrafts: {},
  gitStatusLimit: 300,
  gitLogPageSize: 100,
  githubPageSize: 30,
  notificationSoundMode: "when_unfocused",
  notificationSoundPreset: "chime",
  notificationSoundVolume: 60,
  notificationTaskbarFlash: true,
  showMemoryIndicator: true,
  memoryIndicatorUnit: "mb",
  showProviderBalance: true,
  apiRetryPolicy: "persistent",
  mainLoopConfirmLimit: AGENT_LOOP_LIMIT_DEFAULTS.mainLoopConfirmLimit,
  mainLoopAbsoluteLimit: AGENT_LOOP_LIMIT_DEFAULTS.mainLoopAbsoluteLimit,
  mainLoopConsecutiveFailLimit: AGENT_LOOP_LIMIT_DEFAULTS.mainLoopConsecutiveFailLimit,
  subagentMaxLoops: AGENT_LOOP_LIMIT_DEFAULTS.subagentMaxLoops,
  promptLanguage: "auto",
};

/** 构造一份深拷贝隔离的默认偏好，防止引用字段（数组/对象）污染模块级 defaults 常量 */
function createDefaultPrefs(): UiPreferences {
  return {
    ...defaults,
    sidebarCollapsedProjectIds: [...defaults.sidebarCollapsedProjectIds],
    lightTheme: { ...defaults.lightTheme },
    darkTheme: { ...defaults.darkTheme },
    inputDrafts: { ...defaults.inputDrafts },
  };
}

/** 运行时纯对象守卫：排除 null、undefined、原始值与数组 */
function isPlainObject(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

/**
 * 按 defaults 的键集裁剪入参：未声明的键（改名/退役字段）一律丢弃。
 *
 * 与 `normalizeInputDrafts` 同属「读的时候就收敛」这一层：这份 JSON 可以被手改，
 * 旧版本也会留下废弃键，脏值一旦进了 prefs 就会被原样写回磁盘。
 */
type RawUiPreferencesInput = (Partial<UiPreferences> | Partial<BackendUiPreferences>) & {
  agentDisplayMode?: string | null;
  agentReadOnly?: boolean;
};

function pickKnownKeys(value: unknown): Partial<UiPreferences> {
  if (!isPlainObject(value)) return {};
  const picked: Record<string, unknown> = {};
  for (const key of Object.keys(defaults)) {
    if (key in value) picked[key] = value[key];
  }
  return picked as Partial<UiPreferences>;
}

/**
 * 归一化 UI 偏好配置。
 *
 * 契约：本函数永远返回一份完整、独立、合法的偏好对象，不接受任何抛错路径；
 * 入参为 null / undefined / 畸形非对象时安全回落为默认偏好副本。
 */
export function normalizePrefs(value: unknown): UiPreferences {
  if (!isPlainObject(value)) {
    return createDefaultPrefs();
  }
  const source = value as RawUiPreferencesInput;
  // 只取 defaults 里声明过的键：偏好是**全量替换**式落库的，`{ ...defaults, ...value }`
  // 会把后端返回的历史遗留键（改名/退役前的字段）原样带回来，再被下一次保存写回磁盘，
  // 废弃字段于是永远清不掉。这里是「旧字段」的统一删除点，不需要为每个改名单独写迁移。
  const known = pickKnownKeys(source);
  const result = { ...createDefaultPrefs(), ...known };
  // 向后兼容：旧 agentDisplayMode 值自动迁移
  if (source.agentDisplayMode !== undefined && !source.agentAudience) {
    result.agentAudience = source.agentDisplayMode === "developer" ? "developer" : "user";
    result.agentWorkMode = "edit";
  }
  result.agentAudience = result.agentAudience === "user" ? "user" : "developer";
  // 兼容旧版本：chat（只读保护）与 agentReadOnly 都已取消，
  // 统一迁移成"编辑模式 + 请求审批档"——安全等价：改动都会先问用户
  if ((result.agentWorkMode as string) === "chat") {
    result.agentWorkMode = "edit";
  }
  result.agentWorkMode = result.agentWorkMode === "plan" ? "plan" : "edit";
  if (source.agentReadOnly) {
    result.agentApprovalMode = "request_approval";
  }
  result.agentApprovalMode =
    result.agentApprovalMode === "auto_approve" ? "auto_approve" : "request_approval";
  // 老配置里的旧值（'auto'/'on'/'off' 或脏值）统一收敛到三值域；
  // 与后端 `migrate_legacy_work_mode` 的收敛口径保持一致
  result.thinkingDefault = parseThinkingDefault(result.thinkingDefault);
  result.agentPanelPosition = result.agentPanelPosition === "left" ? "left" : "right";
  result.locale = normalizeLocale(result.locale);
  result.promptLanguage = normalizePromptLanguageMode(result.promptLanguage);
  normalizeImageCompress(result);
  // 字号吸附：挡位是唯一写入口，但库里可能存着旧版本写的、不在任何挡位上的值。
  // 不吸附就会出现「四个按钮一个都不高亮、也没有别的入口能改回来」的死角
  // —— 旧版默认 15 落在旧挡位 12/14/16/18 之外，正是这个状态。
  // 口径与 normalizeImageCompress 一致：以落库的数值为准，反推出最接近的挡位。
  result.fontSize = snapToNearestPreset(Number(result.fontSize) || defaults.fontSize, FONT_SIZE_PRESETS);
  result.themeMode = normalizeThemeMode(result.themeMode);
  result.uiContrast = normalizeUiContrast(result.uiContrast);
  result.fontFamily = normalizeFontFamilyPreset(result.fontFamily);
  result.customFontFamily = typeof result.customFontFamily === "string" ? result.customFontFamily.slice(0, 120) : "";
  result.lightTheme = normalizeThemeColorConfig(result.lightTheme, DEFAULT_LIGHT_THEME, LIGHT_THEME_PRESETS);
  result.darkTheme = normalizeThemeColorConfig(result.darkTheme, DEFAULT_DARK_THEME, DARK_THEME_PRESETS);
  result.codeTheme = normalizeCodeThemePreset(result.codeTheme);
  normalizeInputDrafts(result);
  result.gitStatusLimit = snapToNearestPreset(
    Number(result.gitStatusLimit) || defaults.gitStatusLimit,
    GIT_STATUS_LIMIT_PRESETS,
  );
  result.gitLogPageSize = snapToNearestPreset(
    Number(result.gitLogPageSize) || defaults.gitLogPageSize,
    GIT_LOG_PAGE_SIZE_PRESETS,
  );
  result.githubPageSize = snapToNearestPreset(
    Number(result.githubPageSize) || defaults.githubPageSize,
    GITHUB_PAGE_SIZE_PRESETS,
  );
  result.notificationSoundMode =
    result.notificationSoundMode === "always" || result.notificationSoundMode === "off"
      ? result.notificationSoundMode
      : "when_unfocused";
  result.notificationSoundPreset =
    result.notificationSoundPreset === "marimba" || result.notificationSoundPreset === "drop"
      ? result.notificationSoundPreset
      : "chime";
  const rawVolume = Number(result.notificationSoundVolume);
  result.notificationSoundVolume = Number.isFinite(rawVolume)
    ? Math.max(0, Math.min(100, Math.round(rawVolume)))
    : defaults.notificationSoundVolume;
  result.notificationTaskbarFlash =
    typeof result.notificationTaskbarFlash === "boolean"
      ? result.notificationTaskbarFlash
      : defaults.notificationTaskbarFlash;
  result.showMemoryIndicator =
    typeof result.showMemoryIndicator === "boolean"
      ? result.showMemoryIndicator
      : defaults.showMemoryIndicator;
  result.memoryIndicatorUnit =
    result.memoryIndicatorUnit === "percent" ? "percent" : "mb";
  result.showProviderBalance =
    typeof result.showProviderBalance === "boolean"
      ? result.showProviderBalance
      : defaults.showProviderBalance;
  result.apiRetryPolicy = normalizeApiRetryPolicy(result.apiRetryPolicy);
  result.mainLoopConfirmLimit = clampPositiveInt(
    result.mainLoopConfirmLimit,
    AGENT_LOOP_LIMIT_DEFAULTS.mainLoopConfirmLimit,
    AGENT_LOOP_LIMIT_BOUNDS.confirmMin,
    AGENT_LOOP_LIMIT_BOUNDS.confirmMax,
  );
  const normalizedAbsolute = clampPositiveInt(
    result.mainLoopAbsoluteLimit,
    AGENT_LOOP_LIMIT_DEFAULTS.mainLoopAbsoluteLimit,
    AGENT_LOOP_LIMIT_BOUNDS.absoluteMin,
    AGENT_LOOP_LIMIT_BOUNDS.absoluteMax,
  );
  // 强不变式：绝对硬上限不得小于分段确认轮数
  result.mainLoopAbsoluteLimit = Math.max(normalizedAbsolute, result.mainLoopConfirmLimit);
  result.mainLoopConsecutiveFailLimit = normalizeConsecutiveFailLimit(
    result.mainLoopConsecutiveFailLimit,
  );
  result.subagentMaxLoops = clampPositiveInt(
    result.subagentMaxLoops,
    AGENT_LOOP_LIMIT_DEFAULTS.subagentMaxLoops,
    AGENT_LOOP_LIMIT_BOUNDS.subagentMin,
    AGENT_LOOP_LIMIT_BOUNDS.subagentMax,
  );
  return result;
}

/**
 * 输入草稿单条长度上限（字符）。
 *
 * 超出上限的草稿**不落盘**：`app-config.json` 在窗口拖动、缩放时会被整份重写，
 * 一条几万字的草稿会把每次重写的体积拉大可观。取舍很直白——两万字以上的未发送
 * 输入极少见，而它一旦切走就丢；这里宁愿丢它，也不愿拖累整个偏好文件的写入。
 */
export const INPUT_DRAFT_MAX_CHARS = 20_000;

/**
 * 净化草稿表：挡掉非字符串、空串和超长条目。
 *
 * 需要这层是因为 `save_ui_preferences` 是**全量替换结构体**，而这份 JSON 是可以被
 * 手改的。脏值一旦进来，会被原样写回磁盘并持续传给后端，所以读的时候就收敛掉。
 */
function normalizeInputDrafts(result: UiPreferences) {
  const source = result.inputDrafts;
  if (!source || typeof source !== "object" || Array.isArray(source)) {
    result.inputDrafts = {};
    return;
  }
  const clean: Record<string, string> = {};
  for (const [key, value] of Object.entries(source)) {
    if (typeof key !== "string" || !key) continue;
    if (typeof value !== "string" || !value) continue;
    if (value.length > INPUT_DRAFT_MAX_CHARS) continue;
    clean[key] = value;
  }
  result.inputDrafts = clean;
}

/**
 * 归一图片压缩字段，保持「档位 ↔ 宽高数值」一致。
 *
 * 档位与数值是一份数据的两种视图：档位是用户的**选择意图**，数值是它的实现细节，
 * 两者都会落库（后端 `UiPreferences` 是两个独立字段），因此读取时要防它们对不上。
 * **以数值为准反推档位** —— 数值才是压缩算法实际用的东西，反推出的档位才是事实。
 *
 * 后端 C 侧有同构的 `normalize_image_tier()`：那边兜住"前端漏送字段"，
 * 这边兜住"后端数据被手改/旧版本写入"。两处逻辑必须保持一致。
 */
function normalizeImageCompress(result: UiPreferences) {
  const tiers = Object.entries(IMAGE_COMPRESS_TIERS) as [
    ImageCompressTier,
    { maxWidth: number; maxHeight: number; quality: number },
  ][];
  const matched = tiers.find(
    ([, t]) => t.maxWidth === result.imageMaxWidth && t.maxHeight === result.imageMaxHeight,
  );
  if (matched) {
    result.imageCompressTier = matched[0];
    return;
  }
  // 数值不在任何档上（档位功能上线前存下的自定义值）：
  // 收敛到标准档，并把三个数值一起校正，避免"显示一档、实际压另一套参数"
  result.imageCompressTier = "standard";
  applyImageTier(result, "standard");
}

const prefs = ref<UiPreferences>(createDefaultPrefs());
/**
 * 后端偏好是否已经拉取完成。
 *
 * 存在意义：异步加载意味着任何在 setup 里"读一次"偏好并缓存到本地 ref 的写法
 * 都会错过真实值。需要做一次性迁移或本地快照的调用方（如 Sidebar 迁移旧
 * localStorage）用 `watch(prefsReady, ...)` 等就绪后再读，才能拿到库里的值。
 */
export const prefsReady = ref(false);
let loaded = false;
let watchersInitialized = false;

// ── DOM 应用 ──

/** 跟踪操作系统当前的浅/深色偏好，供 themeMode === "system" 实时响应 */
const systemPrefersDark = ref(
  typeof window !== "undefined" && typeof window.matchMedia === "function"
    ? window.matchMedia("(prefers-color-scheme: dark)").matches
    : false,
);

let mediaQueryBound = false;
function ensureSystemThemeListener() {
  if (mediaQueryBound || typeof window === "undefined" || typeof window.matchMedia !== "function") return;
  mediaQueryBound = true;
  const mq = window.matchMedia("(prefers-color-scheme: dark)");
  const onChange = (e: MediaQueryListEvent) => {
    systemPrefersDark.value = e.matches;
    if (prefs.value.themeMode === "system") {
      applyAppearance(prefs.value);
    }
  };
  if (typeof mq.addEventListener === "function") {
    mq.addEventListener("change", onChange);
  }
}

export function isResolvedDarkMode(mode: ThemeMode): boolean {
  if (mode === "dark") return true;
  if (mode === "system") return systemPrefersDark.value;
  return false;
}

function applyFontSize(size: number) {
  document.documentElement.style.fontSize = `${size}px`;
}

function applyMessageOpacity() {
  document.documentElement.style.setProperty("--agent-message-opacity", String(prefs.value.agentMessageOpacity ?? 0));
  document.documentElement.style.setProperty("--user-message-opacity", String(prefs.value.userMessageOpacity ?? 100));
}

function applyAppearance(p: UiPreferences) {
  const dark = isResolvedDarkMode(p.themeMode);
  if (document.body) {
    document.body.classList.toggle("dark-mode", dark);
  }
  try {
    localStorage.setItem("darkMode", String(dark));
  } catch {
    // ignore storage errors in restricted environments
  }
  applyFontFamilyToDom(p.fontFamily, p.customFontFamily);
  const activeTheme = dark ? p.darkTheme : p.lightTheme;
  applyThemeAppearanceToDom(dark, activeTheme, p.uiContrast);
  applyCodeThemeToDom(p.codeTheme, activeTheme.preset);
}

function applyAll(p: UiPreferences) {
  applyFontSize(p.fontSize);
  applyMessageOpacity();
  applyAppearance(p);
}

// ── 持久化（Rust 后端 → data/app-config.json） ──

/**
 * UI 视觉改版（Codex 风格）一次性迁移：用户消息透明度默认值 0 → 100。
 *
 * 旧默认值 0 与「用户主动调到 0」在落库数据里无法区分，因此用一个迁移标记兜住：
 * 标记只在本机写入一次，迁移之后用户再手动设成 0 的选择会被尊重，不会被反复覆盖。
 * 不为此新增后端字段，避免为一次性迁移引入长期的数据结构负担。
 */
const UI_REDESIGN_MIGRATION_KEY = "jarvis.ui-redesign-v1.migrated";

function migrateUiRedesign(p: UiPreferences): boolean {
  try {
    if (localStorage.getItem(UI_REDESIGN_MIGRATION_KEY)) return false;
    localStorage.setItem(UI_REDESIGN_MIGRATION_KEY, "1");
  } catch {
    // localStorage 不可用时放弃迁移，宁可不迁也不要每次启动都覆盖
    return false;
  }
  if (p.userMessageOpacity !== 0) return false;
  p.userMessageOpacity = defaults.userMessageOpacity;
  return true;
}

let saveTimer: ReturnType<typeof setTimeout> | null = null;

function scheduleSave() {
  if (!loaded) return;
  if (saveTimer !== null) clearTimeout(saveTimer);
  const timer = setTimeout(async () => {
    try {
      await saveUiPreferences(prefs.value);
    } catch {
      // ignore save errors
    } finally {
      // 只清自己的令牌：写入期间可能已经排了新的 timer，
      // 无条件置 null 会把那个新 timer 的「未落盘」状态误报成已落盘。
      if (saveTimer === timer) saveTimer = null;
    }
  }, 200);
  saveTimer = timer;
}

/**
 * 从后端整份拉取偏好。
 *
 * `reason` 决定拉取失败时的行为：
 * - `init`：首次加载，失败退回默认值（没有更好的选择）；
 * - `remote`：收到 `ui-preferences-changed` 广播，失败就保持现状
 *   （把界面推回默认值比不同步更糟）。
 *
 * 两道闸门是「侧边栏折叠点了又弹回」的根治点，去掉任一道都会复发：
 *
 * 1. **本地有未落盘的改动时不接受远端快照**。
 *    该快照来自远端窗口「读到磁盘」的时刻，可能早于用户刚做的那次修改；
 *    应用它等于把操作抹掉。表现就是「点一下，展开后立刻折叠」——
 *    一次点击的效果被两次状态写抵消。
 * 2. **归一化后与当前值完全相同则不赋值**。
 *    `prefs.value` 整体替换会让 `sidebarCollapsedProjectIds` / `inputDrafts`
 *    拿到新引用，watcher 因此误判「有变化」再存一次，
 *    形成 save → emit → loadFromBackend → save 的 200ms 空转闭环。
 *    那个闭环也是本地改动被反复覆盖的舞台。
 */
async function loadFromBackend(reason: "init" | "remote" = "init") {
  if (reason === "remote" && saveTimer !== null) return;

  let saved: unknown;
  try {
    saved = await getUiPreferences();
  } catch (e) {
    if (reason === "remote") return;
    console.error("[Preferences] 加载失败，使用默认值（已暂停自动写盘，避免覆盖磁盘配置）:", e);
    prefs.value = createDefaultPrefs();
    applyAll(prefs.value);
    // 关键保护：启动期加载失败时绝不置 loaded = true，防止后续草稿/折叠变更把默认值写回覆盖真实配置
    prefsReady.value = true;
    return;
  }

  // IPC 往返期间本地可能又产生了新的改动，落地前再判一次
  if (reason === "remote" && saveTimer !== null) return;

  // 运行时形状校验：区分 IPC 异常与非对象畸形返回，禁止把损坏回退后的默认值静默写回磁盘
  if (!isPlainObject(saved)) {
    if (reason === "remote") return;
    console.warn("[Preferences] 返回数据形状非法，使用默认值（已暂停自动写盘，避免覆盖磁盘配置）:", saved);
    prefs.value = createDefaultPrefs();
    applyAll(prefs.value);
    prefsReady.value = true;
    return;
  }

  const next = normalizePrefs(saved);
  // 字段顺序由 defaults 决定，normalizePrefs 每次产出同一套键序，可以直接比字符串
  if (JSON.stringify(next) === JSON.stringify(prefs.value)) {
    loaded = true;
    prefsReady.value = true;
    return;
  }

  prefs.value = next;
  applyAll(prefs.value);
  loaded = true;
  prefsReady.value = true;
  if (migrateUiRedesign(prefs.value)) scheduleSave();
}

function startWatchers() {
  if (watchersInitialized) return;
  watchersInitialized = true;

  watch(() => prefs.value.fontSize, (val) => { applyFontSize(val); scheduleSave(); });
  watch(() => prefs.value.agentPanelPosition, () => scheduleSave());
  watch(() => prefs.value.sidebarCollapsed, () => scheduleSave());
  watch(() => prefs.value.sidebarProjectsCollapsed, () => scheduleSave());
  watch(() => prefs.value.sidebarStandaloneCollapsed, () => scheduleSave());
  // 项目分组折叠列表是整体替换写入的，不要 deep：
  // deep 会让「远端整份重载」这种引用替换也触发一次保存，
  // 正是那条 save → emit → load 循环的燃料。
  watch(() => prefs.value.sidebarCollapsedProjectIds, () => scheduleSave());
  // 输入草稿同理：所有写入口都是整体替换，不存在就地修改
  watch(() => prefs.value.inputDrafts, () => scheduleSave());
  watch(() => prefs.value.agentPanelVisible, () => scheduleSave());
  watch(() => prefs.value.agentAudience, () => scheduleSave());
  watch(() => prefs.value.agentWorkMode, () => scheduleSave());
  watch(() => prefs.value.agentApprovalMode, () => scheduleSave());
  watch(() => prefs.value.thinkingDefault, () => scheduleSave());
  watch(() => prefs.value.locale, () => scheduleSave());
  watch(() => prefs.value.expandExecutionWhileRunning, () => scheduleSave());
  // 崩溃保护只是给后端读的开关：没有 DOM 副作用，落到后端即可
  watch(() => prefs.value.crashProtection, () => scheduleSave());
  watch(() => prefs.value.autoScroll, () => scheduleSave());
  watch(() => prefs.value.agentMessageOpacity, () => { applyMessageOpacity(); scheduleSave(); });
  watch(() => prefs.value.userMessageOpacity, () => { applyMessageOpacity(); scheduleSave(); });
  watch(() => prefs.value.themeMode, () => { applyAppearance(prefs.value); scheduleSave(); });
  watch(() => prefs.value.uiContrast, () => { applyAppearance(prefs.value); scheduleSave(); });
  watch(() => prefs.value.fontFamily, () => { applyAppearance(prefs.value); scheduleSave(); });
  watch(() => prefs.value.customFontFamily, () => { applyAppearance(prefs.value); scheduleSave(); });
  // 浅/深色主题对象均通过整体替换写入，不开启 deep，避免跨窗口快照触发保存闭环
  watch(() => prefs.value.lightTheme, () => { applyAppearance(prefs.value); scheduleSave(); });
  watch(() => prefs.value.darkTheme, () => { applyAppearance(prefs.value); scheduleSave(); });
  watch(() => prefs.value.codeTheme, () => { applyAppearance(prefs.value); scheduleSave(); });
  watch(() => prefs.value.gitStatusLimit, () => scheduleSave());
  watch(() => prefs.value.gitLogPageSize, () => scheduleSave());
  watch(() => prefs.value.githubPageSize, () => scheduleSave());
  watch(() => prefs.value.notificationSoundMode, () => scheduleSave());
  watch(() => prefs.value.notificationSoundPreset, () => scheduleSave());
  watch(() => prefs.value.notificationSoundVolume, () => scheduleSave());
  watch(() => prefs.value.notificationTaskbarFlash, () => scheduleSave());
  watch(() => prefs.value.showMemoryIndicator, () => scheduleSave());
  watch(() => prefs.value.memoryIndicatorUnit, () => scheduleSave());
  watch(() => prefs.value.showProviderBalance, () => scheduleSave());
  watch(() => prefs.value.apiRetryPolicy, () => scheduleSave());
  watch(() => prefs.value.mainLoopConfirmLimit, () => scheduleSave());
  watch(() => prefs.value.mainLoopAbsoluteLimit, () => scheduleSave());
  watch(() => prefs.value.mainLoopConsecutiveFailLimit, () => scheduleSave());
  watch(() => prefs.value.subagentMaxLoops, () => scheduleSave());
  watch(() => prefs.value.promptLanguage, () => scheduleSave());
  // 图片压缩档位是唯一"档位→数值"的写入点：改档位必须同时把三组数值写进去，
  // 否则后端拿到的是旧数值、界面显示的是新档位。
  // 档位与数值是两个独立字段，两者都会随 prefs 整体落库。
  watch(() => prefs.value.imageCompressTier, (tier) => {
    applyImageTier(prefs.value, tier);
    scheduleSave();
  });
  // 数值被外部改动（例如后端广播回来的数据）时反向回填档位，维持两个字段一致
  watch(
    () => [prefs.value.imageMaxWidth, prefs.value.imageMaxHeight] as const,
    () => {
      const matched = (Object.entries(IMAGE_COMPRESS_TIERS) as [
        ImageCompressTier,
        { maxWidth: number; maxHeight: number },
      ][]).find(
        ([, t]) => t.maxWidth === prefs.value.imageMaxWidth && t.maxHeight === prefs.value.imageMaxHeight,
      );
      if (matched && prefs.value.imageCompressTier !== matched[0]) {
        prefs.value.imageCompressTier = matched[0];
      }
    },
  );
}

let initStarted = false;

function ensureInit() {
  if (initStarted) return;
  initStarted = true;
  ensureSystemThemeListener();

  // 先用默认值渲染，避免阻塞 UI
  applyAll(defaults);

  // 异步加载后端数据
  loadFromBackend().catch((e) => {
    console.error("[Preferences] 加载失败，使用默认值（已暂停自动写盘，避免覆盖磁盘配置）:", e);
    prefs.value = createDefaultPrefs();
    applyAll(prefs.value);
    // 异常兜底同样必须释放 prefsReady，避免依赖它的订阅方永久挂起，同时保持 loaded = false 防覆盖写盘
    prefsReady.value = true;
  });

  // 注册跨窗口同步
  // 远端广播：走 remote 分支——失败保持现状，且本地有未落盘改动时不覆盖
  listenTyped("ui-preferences-changed", async () => {
    try {
      await loadFromBackend("remote");
    } catch {
      // ignore
    }
  }).catch((e) => {
    console.error("[Preferences] 注册跨窗口同步监听失败:", e);
  });

  startWatchers();
}

// ── 同步 API ──

/**
 * 零副作用读取当前生效的 Git / GitHub 单批拉取上限（供 Pinia Store 与后台刷新读取）。
 * 不触发 `ensureInit()`，确保纯 Store 单测不会发出额外的 `get_ui_preferences` IPC 请求；
 * 应用运行期由 App 启动时初始化 `usePreferences()` 同步落盘值。
 */
export function getGitLimitPrefs(): {
  gitStatusLimit: number;
  gitLogPageSize: number;
  githubPageSize: number;
} {
  return {
    gitStatusLimit: prefs.value.gitStatusLimit,
    gitLogPageSize: prefs.value.gitLogPageSize,
    githubPageSize: prefs.value.githubPageSize,
  };
}

/** 零副作用同步读取当前生效的提示音与任务栏闪烁偏好（供事件域与音频模块随时读取） */
export function getNotificationPrefs(): {
  mode: NotificationSoundMode;
  preset: NotificationSoundPreset;
  volume: number;
  taskbarFlash: boolean;
} {
  return {
    mode: prefs.value.notificationSoundMode,
    preset: prefs.value.notificationSoundPreset,
    volume: prefs.value.notificationSoundVolume,
    taskbarFlash: prefs.value.notificationTaskbarFlash,
  };
}

export function usePreferences() {
  ensureInit();
  const agentAudience = computed<AgentAudience>({
    get: () => prefs.value.agentAudience,
    set: (val) => { prefs.value.agentAudience = val; },
  });
  const agentWorkMode = computed<AgentUserMode>({
    get: () => (prefs.value.agentWorkMode === "plan" ? "plan" : "edit"),
    set: (val) => { prefs.value.agentWorkMode = val; },
  });
  // 全局白名单只有两档：库里即便被手改成 full_approve（或任何脏值），读出来也收敛成
  // request_approval；写入口的类型同样只接受两档，从编译期堵住「把完全批准存成默认」。
  const agentApprovalMode = computed<AgentApprovalDefaultMode>({
    get: () => (prefs.value.agentApprovalMode === "auto_approve" ? "auto_approve" : "request_approval"),
    set: (val) => { prefs.value.agentApprovalMode = val; },
  });

  const thinkingDefault = computed<ThinkingDefault>({
    get: () => parseThinkingDefault(prefs.value.thinkingDefault),
    set: (val) => { prefs.value.thinkingDefault = parseThinkingDefault(val); },
  });

  const locale = computed<AppLocale>({
    get: () => prefs.value.locale,
    set: (val) => { prefs.value.locale = normalizeLocale(val); },
  });

  const promptLanguage = computed<PromptLanguageMode>({
    get: () => normalizePromptLanguageMode(prefs.value.promptLanguage),
    set: (val) => { prefs.value.promptLanguage = normalizePromptLanguageMode(val); },
  });

  const effectivePromptLang = computed<PromptLang>(() =>
    resolvePromptLang(promptLanguage.value, locale.value),
  );

  return {
    get sidebarCollapsed() { return prefs.value.sidebarCollapsed; },
    setSidebarCollapsed: (val: boolean) => { prefs.value.sidebarCollapsed = val; },
    // 会话列表内的分层折叠：与上面的「整个侧边栏收起」是两层，互不影响
    get sidebarProjectsCollapsed() { return prefs.value.sidebarProjectsCollapsed; },
    setSidebarProjectsCollapsed: (val: boolean) => { prefs.value.sidebarProjectsCollapsed = val; },
    get sidebarStandaloneCollapsed() { return prefs.value.sidebarStandaloneCollapsed; },
    setSidebarStandaloneCollapsed: (val: boolean) => { prefs.value.sidebarStandaloneCollapsed = val; },
    get sidebarCollapsedProjectIds() { return prefs.value.sidebarCollapsedProjectIds; },
    // 整体替换而非原地修改：偏好对象是快照式落库的，原地改 Set/数组不利于 watch 比对
    setSidebarCollapsedProjectIds: (ids: string[]) => { prefs.value.sidebarCollapsedProjectIds = [...ids]; },
    /** 读某个会话的未发送草稿；没有则返回空串 */
    getInputDraft: (sessionId: string) => prefs.value.inputDrafts?.[sessionId] ?? '',
    /**
     * 写某个会话的未发送草稿。
     *
     * 空文本等同于删除；与当前值相同的写入直接忽略——切会话时每次都会调到这里，
     * 不比对就会无意义地触发一轮 `scheduleSave`。
     *
     * 超长文本不写入（见 `INPUT_DRAFT_MAX_CHARS`）：宁可切走即丢，也不拖累
     * `app-config.json` 的整份重写。
     */
    setInputDraft: (sessionId: string, text: string) => {
      const current = prefs.value.inputDrafts ?? {};
      if (text === (current[sessionId] ?? '')) return;
      const next = { ...current };
      if (!text || text.length > INPUT_DRAFT_MAX_CHARS) {
        delete next[sessionId];
      } else {
        next[sessionId] = text;
      }
      prefs.value.inputDrafts = next;
    },
    get agentPanelVisible() { return prefs.value.agentPanelVisible; },
    setAgentPanelVisible: (val: boolean) => { prefs.value.agentPanelVisible = val; },
    get fontSize() { return prefs.value.fontSize; },
    setFontSize: (val: number) => { prefs.value.fontSize = val; },
    agentAudience,
    setAgentAudience: (val: AgentAudience) => { prefs.value.agentAudience = val; },
    agentWorkMode,
    setAgentWorkMode: (val: AgentUserMode) => { prefs.value.agentWorkMode = val; },
    agentApprovalMode,
    setAgentApprovalMode: (val: AgentApprovalDefaultMode) => { prefs.value.agentApprovalMode = val; },
    thinkingDefault,
    setThinkingDefault: (val: ThinkingDefault) => { prefs.value.thinkingDefault = parseThinkingDefault(val); },
    locale,
    setLocale: (val: AppLocale) => { prefs.value.locale = normalizeLocale(val); },
    promptLanguage,
    effectivePromptLang,
    setPromptLanguage: (val: PromptLanguageMode) => {
      prefs.value.promptLanguage = normalizePromptLanguageMode(val);
    },
    get expandExecutionWhileRunning() { return prefs.value.expandExecutionWhileRunning; },
    setExpandExecutionWhileRunning: (val: boolean) => { prefs.value.expandExecutionWhileRunning = val; },
    get autoScroll() { return prefs.value.autoScroll; },
    setAutoScroll: (val: boolean) => { prefs.value.autoScroll = val; },
    get agentPanelPosition() { return prefs.value.agentPanelPosition; },
    setAgentPanelPosition: (val: AgentPanelPosition) => { prefs.value.agentPanelPosition = val; },
    get agentMessageOpacity() { return prefs.value.agentMessageOpacity; },
    setAgentMessageOpacity: (val: number) => { prefs.value.agentMessageOpacity = Math.round(val); },
    get userMessageOpacity() { return prefs.value.userMessageOpacity; },
    setUserMessageOpacity: (val: number) => { prefs.value.userMessageOpacity = Math.round(val); },
    get themeMode() { return prefs.value.themeMode; },
    setThemeMode: (val: ThemeMode) => { prefs.value.themeMode = normalizeThemeMode(val); },
    get resolvedDark() { return isResolvedDarkMode(prefs.value.themeMode); },
    get uiContrast() { return prefs.value.uiContrast; },
    setUiContrast: (val: UiContrast) => { prefs.value.uiContrast = normalizeUiContrast(val); },
    get fontFamily() { return prefs.value.fontFamily; },
    setFontFamily: (val: FontFamilyPreset) => { prefs.value.fontFamily = normalizeFontFamilyPreset(val); },
    get customFontFamily() { return prefs.value.customFontFamily; },
    setCustomFontFamily: (val: string) => { prefs.value.customFontFamily = val.slice(0, 120); },
    get lightTheme() { return prefs.value.lightTheme; },
    setLightTheme: (val: Partial<ThemeColorConfig>) => {
      prefs.value.lightTheme = normalizeThemeColorConfig(val, DEFAULT_LIGHT_THEME, LIGHT_THEME_PRESETS);
    },
    get darkTheme() { return prefs.value.darkTheme; },
    setDarkTheme: (val: Partial<ThemeColorConfig>) => {
      prefs.value.darkTheme = normalizeThemeColorConfig(val, DEFAULT_DARK_THEME, DARK_THEME_PRESETS);
    },
    get codeTheme() { return prefs.value.codeTheme; },
    setCodeTheme: (val: CodeThemePreset) => { prefs.value.codeTheme = normalizeCodeThemePreset(val); },
    get reflectionMode() { return prefs.value.reflectionMode; },
    setReflectionMode: (val: "always" | "smart" | "off") => { prefs.value.reflectionMode = val; },
    get crashProtection() { return prefs.value.crashProtection; },
    setCrashProtection: (val: boolean) => { prefs.value.crashProtection = val; },
    get imageCompressTier() { return prefs.value.imageCompressTier; },
    setImageCompressTier: (val: ImageCompressTier) => { prefs.value.imageCompressTier = val; },
    // 数值只读：唯一写入途径是上面的档位 setter（由 watcher 统一换算），
    // 避免出现"档位是省流、数值却是高清"的错位状态
    get imageMaxWidth() { return prefs.value.imageMaxWidth; },
    get imageMaxHeight() { return prefs.value.imageMaxHeight; },
    get imageQuality() { return prefs.value.imageQuality; },
    get gitStatusLimit() { return prefs.value.gitStatusLimit; },
    setGitStatusLimit: (val: number) => {
      prefs.value.gitStatusLimit = snapToNearestPreset(val, GIT_STATUS_LIMIT_PRESETS);
    },
    get gitLogPageSize() { return prefs.value.gitLogPageSize; },
    setGitLogPageSize: (val: number) => {
      prefs.value.gitLogPageSize = snapToNearestPreset(val, GIT_LOG_PAGE_SIZE_PRESETS);
    },
    get githubPageSize() { return prefs.value.githubPageSize; },
    setGithubPageSize: (val: number) => {
      prefs.value.githubPageSize = snapToNearestPreset(val, GITHUB_PAGE_SIZE_PRESETS);
    },
    get notificationSoundMode() { return prefs.value.notificationSoundMode; },
    setNotificationSoundMode: (val: NotificationSoundMode) => {
      prefs.value.notificationSoundMode =
        val === "always" || val === "off" ? val : "when_unfocused";
    },
    get notificationSoundPreset() { return prefs.value.notificationSoundPreset; },
    setNotificationSoundPreset: (val: NotificationSoundPreset) => {
      prefs.value.notificationSoundPreset =
        val === "marimba" || val === "drop" ? val : "chime";
    },
    get notificationSoundVolume() { return prefs.value.notificationSoundVolume; },
    setNotificationSoundVolume: (val: number) => {
      prefs.value.notificationSoundVolume = Math.max(0, Math.min(100, Math.round(val)));
    },
    get notificationTaskbarFlash() { return prefs.value.notificationTaskbarFlash; },
    setNotificationTaskbarFlash: (val: boolean) => {
      prefs.value.notificationTaskbarFlash = val;
    },
    get showMemoryIndicator() { return prefs.value.showMemoryIndicator; },
    setShowMemoryIndicator: (val: boolean) => {
      prefs.value.showMemoryIndicator = val;
    },
    get memoryIndicatorUnit() { return prefs.value.memoryIndicatorUnit; },
    setMemoryIndicatorUnit: (val: MemoryIndicatorUnit) => {
      prefs.value.memoryIndicatorUnit = val === "percent" ? "percent" : "mb";
    },
    get showProviderBalance() { return prefs.value.showProviderBalance; },
    setShowProviderBalance: (val: boolean) => {
      prefs.value.showProviderBalance = val;
    },
    get apiRetryPolicy() { return prefs.value.apiRetryPolicy; },
    setApiRetryPolicy: (val: ApiRetryPolicy) => {
      prefs.value.apiRetryPolicy = normalizeApiRetryPolicy(val);
    },
    get mainLoopConfirmLimit() { return prefs.value.mainLoopConfirmLimit; },
    setMainLoopConfirmLimit: (val: number) => {
      const next = clampPositiveInt(
        val,
        AGENT_LOOP_LIMIT_DEFAULTS.mainLoopConfirmLimit,
        AGENT_LOOP_LIMIT_BOUNDS.confirmMin,
        AGENT_LOOP_LIMIT_BOUNDS.confirmMax,
      );
      prefs.value.mainLoopConfirmLimit = next;
      // 联动兜底：分段确认轮数超过当前硬上限时，同步抬高硬上限
      if (prefs.value.mainLoopAbsoluteLimit < next) {
        prefs.value.mainLoopAbsoluteLimit = next;
      }
    },
    get mainLoopAbsoluteLimit() { return prefs.value.mainLoopAbsoluteLimit; },
    setMainLoopAbsoluteLimit: (val: number) => {
      const clamped = clampPositiveInt(
        val,
        AGENT_LOOP_LIMIT_DEFAULTS.mainLoopAbsoluteLimit,
        AGENT_LOOP_LIMIT_BOUNDS.absoluteMin,
        AGENT_LOOP_LIMIT_BOUNDS.absoluteMax,
      );
      prefs.value.mainLoopAbsoluteLimit = Math.max(clamped, prefs.value.mainLoopConfirmLimit);
    },
    get mainLoopConsecutiveFailLimit() { return prefs.value.mainLoopConsecutiveFailLimit; },
    setMainLoopConsecutiveFailLimit: (val: number) => {
      prefs.value.mainLoopConsecutiveFailLimit = normalizeConsecutiveFailLimit(val);
    },
    get subagentMaxLoops() { return prefs.value.subagentMaxLoops; },
    setSubagentMaxLoops: (val: number) => {
      prefs.value.subagentMaxLoops = clampPositiveInt(
        val,
        AGENT_LOOP_LIMIT_DEFAULTS.subagentMaxLoops,
        AGENT_LOOP_LIMIT_BOUNDS.subagentMin,
        AGENT_LOOP_LIMIT_BOUNDS.subagentMax,
      );
    },
    resetAgentLoopLimits: () => {
      prefs.value.mainLoopConfirmLimit = AGENT_LOOP_LIMIT_DEFAULTS.mainLoopConfirmLimit;
      prefs.value.mainLoopAbsoluteLimit = AGENT_LOOP_LIMIT_DEFAULTS.mainLoopAbsoluteLimit;
      prefs.value.mainLoopConsecutiveFailLimit =
        AGENT_LOOP_LIMIT_DEFAULTS.mainLoopConsecutiveFailLimit;
      prefs.value.subagentMaxLoops = AGENT_LOOP_LIMIT_DEFAULTS.subagentMaxLoops;
    },
  };
}
