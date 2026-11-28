/**
 * # appearance.ts — 外观主题、对比度与字体系统配置工具
 *
 * 集中管理界面外观的所有预设与 CSS 变量派生规则：
 * 1. 字体预设栈（默认 Plus Jakarta Sans + 思源黑体 / Inter / 系统原生 / 等宽极客 / 自定义本机字体）
 * 2. 浅色与深色主题预设表（Background / Foreground / Accent）
 * 3. 基于 color-mix() 的动态色板派生与对比度调节（写入 document.body.style，确保覆盖 body.dark-mode）
 */

export type ThemeMode = "system" | "light" | "dark";
export type UiContrast = "default" | "strong";
export type FontFamilyPreset = "default" | "inter" | "system" | "mono" | "custom";
export type CodeThemePreset =
  | "auto"
  | "github"
  | "one_dark"
  | "tokyo_night"
  | "catppuccin"
  | "nord"
  | "monokai";

export interface CodeThemeOption {
  id: CodeThemePreset;
  labelKey: string;
}

/** 设置页展示的代码高亮风格列表 */
export const CODE_THEME_PRESETS: readonly CodeThemeOption[] = [
  { id: "auto", labelKey: "settings.appearance.codeThemeAuto" },
  { id: "github", labelKey: "settings.appearance.codeThemeGithub" },
  { id: "one_dark", labelKey: "settings.appearance.codeThemeOneDark" },
  { id: "tokyo_night", labelKey: "settings.appearance.codeThemeTokyoNight" },
  { id: "catppuccin", labelKey: "settings.appearance.codeThemeCatppuccin" },
  { id: "nord", labelKey: "settings.appearance.codeThemeNord" },
  { id: "monokai", labelKey: "settings.appearance.codeThemeMonokai" },
];

export interface ThemeColorConfig {
  preset: string;
  background: string;
  foreground: string;
  accent: string;
}

export interface ThemePresetOption {
  id: string;
  labelKey: string;
  background: string;
  foreground: string;
  accent: string;
}

export interface FontPresetOption {
  id: FontFamilyPreset;
  labelKey: string;
  previewFont: string;
}

/** 默认无衬线字体栈（与 global.css 一致） */
export const DEFAULT_FONT_SANS =
  '"Plus Jakarta Sans Variable", "Noto Sans SC Variable", -apple-system, BlinkMacSystemFont, "Segoe UI", "PingFang SC", "Hiragino Sans GB", "Microsoft YaHei", sans-serif';

/** 极简科技字体栈（Inter + 思源黑体） */
export const INTER_FONT_SANS =
  '"Inter Variable", "Noto Sans SC Variable", -apple-system, BlinkMacSystemFont, "Segoe UI", "PingFang SC", "Microsoft YaHei", sans-serif';

/** 系统原生字体栈 */
export const SYSTEM_FONT_SANS =
  '-apple-system, BlinkMacSystemFont, "Segoe UI", "PingFang SC", "Hiragino Sans GB", "Microsoft YaHei", "Helvetica Neue", Roboto, Arial, sans-serif';

/** 等宽极客字体栈 */
export const MONO_FONT_SANS =
  '"JetBrains Mono Variable", "SF Mono", Consolas, "Noto Sans SC Variable", "PingFang SC", "Microsoft YaHei", monospace';

/** 设置页展示的字体预设列表 */
export const FONT_PRESETS: readonly FontPresetOption[] = [
  { id: "default", labelKey: "settings.appearance.fontDefault", previewFont: DEFAULT_FONT_SANS },
  { id: "inter", labelKey: "settings.appearance.fontInter", previewFont: INTER_FONT_SANS },
  { id: "system", labelKey: "settings.appearance.fontSystem", previewFont: SYSTEM_FONT_SANS },
  { id: "mono", labelKey: "settings.appearance.fontMono", previewFont: MONO_FONT_SANS },
  { id: "custom", labelKey: "settings.appearance.fontCustom", previewFont: DEFAULT_FONT_SANS },
];

/** 浅色模式内置配色预设（default 与 global.css :root 完全一致；其余采用业界公认官方色板） */
export const LIGHT_THEME_PRESETS: readonly ThemePresetOption[] = [
  { id: "default", labelKey: "settings.appearance.presetDefaultLight", background: "#FFFFFF", foreground: "#1A1A1A", accent: "#2563EB" },
  { id: "claude_light", labelKey: "settings.appearance.presetClaudeLight", background: "#FAF9F5", foreground: "#141413", accent: "#D97757" },
  { id: "github_light", labelKey: "settings.appearance.presetGithubLight", background: "#FFFFFF", foreground: "#1F2328", accent: "#0969DA" },
  { id: "catppuccin_latte", labelKey: "settings.appearance.presetCatppuccinLatte", background: "#EFF1F5", foreground: "#4C4F69", accent: "#8839EF" },
  { id: "solarized_light", labelKey: "settings.appearance.presetSolarizedLight", background: "#FDF6E3", foreground: "#657B83", accent: "#268BD2" },
  { id: "cool_gray", labelKey: "settings.appearance.presetCoolGray", background: "#F7F8FA", foreground: "#14171F", accent: "#2F75C3" },
];

/** 深色模式内置配色预设（default 与 global.css body.dark-mode 完全一致；其余采用业界公认官方色板） */
export const DARK_THEME_PRESETS: readonly ThemePresetOption[] = [
  { id: "default", labelKey: "settings.appearance.presetDefaultDark", background: "#0F0F0F", foreground: "#E5E5E5", accent: "#60A5FA" },
  { id: "github_dark", labelKey: "settings.appearance.presetGithubDark", background: "#0D1117", foreground: "#E6EDF3", accent: "#2F81F7" },
  { id: "catppuccin_mocha", labelKey: "settings.appearance.presetCatppuccinMocha", background: "#1E1E2E", foreground: "#CDD6F4", accent: "#CBA6F7" },
  { id: "tokyo_night", labelKey: "settings.appearance.presetTokyoNight", background: "#1A1B26", foreground: "#A9B1D6", accent: "#7AA2F7" },
  { id: "nord", labelKey: "settings.appearance.presetNord", background: "#2E3440", foreground: "#D8DEE9", accent: "#88C0D0" },
  { id: "one_dark", labelKey: "settings.appearance.presetOneDark", background: "#282C34", foreground: "#ABB2BF", accent: "#61AFEF" },
  { id: "oled", labelKey: "settings.appearance.presetOled", background: "#000000", foreground: "#F2F2F2", accent: "#60A5FA" },
];

export const DEFAULT_LIGHT_THEME: ThemeColorConfig = {
  preset: "default",
  background: "#FFFFFF",
  foreground: "#1A1A1A",
  accent: "#2563EB",
};

export const DEFAULT_DARK_THEME: ThemeColorConfig = {
  preset: "default",
  background: "#0F0F0F",
  foreground: "#E5E5E5",
  accent: "#60A5FA",
};

const HEX_COLOR_RE = /^#[0-9A-Fa-f]{6}$/;

/** 规范化 6 位大写 Hex 颜色；非法时回退默认值 */
export function normalizeHexColor(value: unknown, fallback: string): string {
  if (typeof value !== "string") return fallback;
  const trimmed = value.trim();
  const withHash = trimmed.startsWith("#") ? trimmed : `#${trimmed}`;
  if (HEX_COLOR_RE.test(withHash)) {
    return withHash.toUpperCase();
  }
  return fallback;
}

export function normalizeThemeMode(value: unknown): ThemeMode {
  if (value === "system" || value === "light" || value === "dark") return value;
  return "light";
}

export function normalizeUiContrast(value: unknown): UiContrast {
  return value === "strong" ? "strong" : "default";
}

export function normalizeFontFamilyPreset(value: unknown): FontFamilyPreset {
  if (value === "default" || value === "inter" || value === "system" || value === "mono" || value === "custom") {
    return value;
  }
  return "default";
}

export function normalizeCodeThemePreset(value: unknown): CodeThemePreset {
  if (
    value === "auto" ||
    value === "github" ||
    value === "one_dark" ||
    value === "tokyo_night" ||
    value === "catppuccin" ||
    value === "nord" ||
    value === "monokai"
  ) {
    return value;
  }
  return "auto";
}

/** 当用户选择「跟随主题（auto）」时，按当前外观预设自动匹配最协调的语法高亮风格 */
export function resolveEffectiveCodeTheme(
  codeTheme: CodeThemePreset,
  activeThemePreset: string,
): Exclude<CodeThemePreset, "auto"> {
  if (codeTheme !== "auto") return codeTheme;
  if (activeThemePreset.includes("catppuccin")) return "catppuccin";
  if (activeThemePreset === "tokyo_night") return "tokyo_night";
  if (activeThemePreset === "nord") return "nord";
  if (activeThemePreset === "one_dark") return "one_dark";
  return "github";
}

/** 将生效的代码高亮风格写入 body[data-code-theme]，毫秒级全局换肤 */
export function applyCodeThemeToDom(codeTheme: CodeThemePreset, activeThemePreset: string): void {
  const body = document.body;
  if (!body) return;
  const effective = resolveEffectiveCodeTheme(codeTheme, activeThemePreset);
  body.dataset.codeTheme = effective;
}

export function normalizeThemeColorConfig(
  value: Partial<ThemeColorConfig> | null | undefined,
  fallback: ThemeColorConfig,
  presets: readonly ThemePresetOption[],
): ThemeColorConfig {
  const background = normalizeHexColor(value?.background, fallback.background);
  const foreground = normalizeHexColor(value?.foreground, fallback.foreground);
  const accent = normalizeHexColor(value?.accent, fallback.accent);

  // 若三色正好匹配某个内置预设，自动对齐 preset 标识，避免下拉显示失步
  const matched = presets.find(
    (p) =>
      p.background.toUpperCase() === background &&
      p.foreground.toUpperCase() === foreground &&
      p.accent.toUpperCase() === accent,
  );
  return {
    preset: matched ? matched.id : "custom",
    background,
    foreground,
    accent,
  };
}

/** 构造最终写入 --font-sans 的 CSS 字体栈 */
export function resolveFontSansStack(preset: FontFamilyPreset, customFont: string): string {
  switch (preset) {
    case "inter":
      return INTER_FONT_SANS;
    case "system":
      return SYSTEM_FONT_SANS;
    case "mono":
      return MONO_FONT_SANS;
    case "custom": {
      const cleaned = customFont.trim().replace(/[;"'<>]/g, "");
      if (!cleaned) return DEFAULT_FONT_SANS;
      return `"${cleaned}", ${DEFAULT_FONT_SANS}`;
    }
    case "default":
    default:
      return DEFAULT_FONT_SANS;
  }
}

/** 由动态主题控制的全部 CSS 变量名，恢复默认时逐一清理 */
const DYNAMIC_THEME_VARS = [
  "--bg-dark",
  "--bg-panel",
  "--bg-sidebar",
  "--surface-1",
  "--surface-2",
  "--surface-overlay",
  "--surface-strong",
  "--border-color",
  "--border-strong",
  "--glass-border-subtle",
  "--msg-block-tint",
  "--msg-block-tint-strong",
  "--code-inline-bg",
  "--text-main",
  "--text-soft",
  "--text-muted",
  "--text-faint",
  "--text-inverse",
  "--btn-primary-bg",
  "--btn-primary-bg-hover",
  "--btn-primary-fg",
  "--accent-blue",
  "--accent-blue-hover",
] as const;

/** 将字体方案应用到根节点（覆盖 html 与 body） */
export function applyFontFamilyToDom(preset: FontFamilyPreset, customFont: string): void {
  const stack = resolveFontSansStack(preset, customFont);
  document.documentElement.style.setProperty("--font-sans", stack);
}

/**
 * 将当前亮/暗模式的主题色彩与对比度应用到 document.body.style。
 *
 * 为什么写到 body 而不是 documentElement：
 * global.css 中暗色变量定义在 `body.dark-mode` 上；若只写到 :root，会被 body.dark-mode 覆盖。
 * 写到 document.body.style 则拥有最高内联优先级，且当配色与对比度均为默认时清空内联变量，
 * 100% 回落到 global.css 手调的精确色值。
 */
export function applyThemeAppearanceToDom(
  isDark: boolean,
  themeColor: ThemeColorConfig,
  contrast: UiContrast,
): void {
  const body = document.body;
  if (!body) return;

  const baseDefault = isDark ? DEFAULT_DARK_THEME : DEFAULT_LIGHT_THEME;
  const isDefaultColors =
    themeColor.background.toUpperCase() === baseDefault.background &&
    themeColor.foreground.toUpperCase() === baseDefault.foreground &&
    themeColor.accent.toUpperCase() === baseDefault.accent;

  // 完全默认状态：清除全部内联覆写，保持与原始 CSS 变量逐像素一致
  if (isDefaultColors && contrast === "default") {
    for (const key of DYNAMIC_THEME_VARS) {
      body.style.removeProperty(key);
    }
    return;
  }

  const bg = themeColor.background;
  const fg = themeColor.foreground;
  const accent = themeColor.accent;
  const strong = contrast === "strong";

  const set = (name: string, val: string) => body.style.setProperty(name, val);

  // 表面层级：以主背景为基准向前景/纯黑微混派生，维持实心分层
  set("--bg-dark", bg);
  set("--bg-panel", bg);
  set("--surface-overlay", bg);
  set("--surface-strong", isDark ? `color-mix(in srgb, ${bg} 88%, ${fg})` : bg);
  set("--bg-sidebar", isDark ? `color-mix(in srgb, ${bg} 92%, #000000)` : `color-mix(in srgb, ${bg} 96%, ${fg})`);
  set("--surface-1", isDark ? `color-mix(in srgb, ${bg} 92%, ${fg})` : `color-mix(in srgb, ${bg} 93%, ${fg})`);
  set("--surface-2", isDark ? `color-mix(in srgb, ${bg} 86%, ${fg})` : `color-mix(in srgb, ${bg} 89%, ${fg})`);
  set("--msg-block-tint", isDark ? `color-mix(in srgb, ${bg} 94%, ${fg})` : bg);
  set("--msg-block-tint-strong", isDark ? `color-mix(in srgb, ${bg} 90%, ${fg})` : `color-mix(in srgb, ${bg} 97%, ${fg})`);
  set("--code-inline-bg", isDark ? `color-mix(in srgb, ${bg} 89%, ${fg})` : `color-mix(in srgb, ${bg} 94%, ${fg})`);

  // 边框层级：高对比模式显著抬升线条清晰度
  if (strong) {
    set("--border-color", isDark ? `color-mix(in srgb, ${bg} 68%, ${fg})` : `color-mix(in srgb, ${bg} 64%, ${fg})`);
    set("--border-strong", isDark ? `color-mix(in srgb, ${bg} 54%, ${fg})` : `color-mix(in srgb, ${bg} 48%, ${fg})`);
    set("--glass-border-subtle", isDark ? `color-mix(in srgb, ${bg} 76%, ${fg})` : `color-mix(in srgb, ${bg} 78%, ${fg})`);
  } else {
    set("--border-color", isDark ? `color-mix(in srgb, ${bg} 84%, ${fg})` : `color-mix(in srgb, ${bg} 82%, ${fg})`);
    set("--border-strong", isDark ? `color-mix(in srgb, ${bg} 74%, ${fg})` : `color-mix(in srgb, ${bg} 70%, ${fg})`);
    set("--glass-border-subtle", isDark ? `color-mix(in srgb, ${bg} 88%, ${fg})` : `color-mix(in srgb, ${bg} 92%, ${fg})`);
  }

  // 文字四档与主按钮：高对比模式提高次级文字比重
  set("--text-main", fg);
  set("--text-soft", `color-mix(in srgb, ${fg} ${strong ? 94 : 85}%, ${bg})`);
  set("--text-muted", `color-mix(in srgb, ${fg} ${strong ? 80 : 65}%, ${bg})`);
  set("--text-faint", `color-mix(in srgb, ${fg} ${strong ? 62 : 48}%, ${bg})`);
  set("--text-inverse", bg);
  set("--btn-primary-bg", fg);
  set("--btn-primary-bg-hover", `color-mix(in srgb, ${fg} 82%, ${bg})`);
  set("--btn-primary-fg", bg);

  // 强调色与悬停态
  set("--accent-blue", accent);
  set(
    "--accent-blue-hover",
    isDark ? `color-mix(in srgb, ${accent} 80%, #FFFFFF)` : `color-mix(in srgb, ${accent} 84%, #000000)`,
  );
}
