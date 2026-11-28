// --- 主题切换 composable ---
// 基于 usePreferences 统一管理浅色 / 深色 / 跟随系统模式，并保持对历史 toggleTheme / isDark 接口的兼容

import { computed } from "vue";
import { usePreferences } from "./usePreferences";
import { useWindow } from "./useWindow";
import type { ThemeMode } from "../utils/appearance";

export function useTheme() {
  const uiPrefs = usePreferences();
  const { notifyMonitorThemeChanged } = useWindow();

  const isDark = computed(() => uiPrefs.resolvedDark);
  const themeMode = computed<ThemeMode>(() => uiPrefs.themeMode);

  const setThemeMode = async (mode: ThemeMode) => {
    uiPrefs.setThemeMode(mode);
    await notifyMonitorThemeChanged(uiPrefs.resolvedDark);
  };

  // 快捷切换浅/深色（供侧边栏/快捷按钮等保留接口使用）
  const toggleTheme = async () => {
    const next: ThemeMode = uiPrefs.resolvedDark ? "light" : "dark";
    await setThemeMode(next);
  };

  return {
    isDark,
    themeMode,
    setThemeMode,
    toggleTheme,
  };
}
