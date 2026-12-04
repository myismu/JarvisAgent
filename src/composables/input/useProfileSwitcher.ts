/**
 * # useProfileSwitcher.ts — 输入框预设切换、模型能力探测与深度思考联动
 *
 * 管理 `AppConfig` 加载、模型能力（视觉/深度思考/退役状态）探测、切换预设时的
 * 退役模型阻断与缓存失效二次确认，以及预设下拉菜单的动态可视高度计算。
 *
 * ## Key Exports
 * - `useProfileSwitcher()`: 暴露配置状态、预设切换流程、思考开关投影与菜单布局辅助
 *
 * ## Dependencies
 * - Internal: `@/stores/session`, `@/stores/agent`, `@/composables/useThinkingMode`, `@/utils/thinking`, `@/types`
 * - External: `@tauri-apps/api/core`, `vue`, `vue-i18n`
 */
import { computed, nextTick, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import {
  getActiveSessionId,
  getConfig,
  getModelCapabilities,
  getSessionContextWindow,
  getSessionThinkingEffort,
  saveConfig,
  setSessionContextWindow,
  setSessionThinkingEffort,
  updateSessionProfile,
} from "../../api";
import { useSessionStore } from "../../stores/session";
import { useAgentStore } from "../../stores/agent";
import { useThinkingMode } from "../useThinkingMode";
import { isThinkingToggleDisabled, type ThinkingCaps } from "../../utils/thinking";
import { formatTokenCompact } from "../settings/useProfilesEditor";
import type { AppConfig, ModelCapabilities, ModelProfile } from "../../types";

const MENU_GAP = 10;
const MENU_SAFE_MARGIN = 12;
const MENU_MAX_HEIGHT = 360;

/** 归一化模型名用于判重（忽略大小写、空格、短横线与下划线） */
function normalizeModelIdent(raw: string): string {
  return raw.trim().toLowerCase().replace(/[\s_-]+/g, "");
}

export interface ProfileMenuRowMeta {
  /** 行内次级文字（优先展示注册表原文思考强度；若预设名与底层模型不同则同步展示模型名） */
  secondaryText: string;
  /** 右侧轻中性微标文案（生命周期告警或上下文窗口大小） */
  pillText: string;
  /** 轻微标语义样式 */
  pillKind: "neutral" | "warning" | "danger";
  /** 是否存在可交互的右侧级联子菜单（有思考强度档位或多档上下文窗口） */
  hasSubmenu: boolean;
  /** 完整悬停提示（底层模型 ID + 窗口大小 + 状态备注） */
  tooltip: string;
}

export function useProfileSwitcher() {
  const { t } = useI18n();
  const session = useSessionStore();
  const agent = useAgentStore();

  const appConfig = ref<AppConfig | null>(null);
  const agentModel = computed(() => {
    const active = appConfig.value?.profiles.find(
      (p) => p.id === appConfig.value?.activeProfileId,
    );
    return active?.config.mainModel || "—";
  });
  const showProfileMenu = ref(false);
  const profileMenuRef = ref<HTMLElement | null>(null);
  const showProfileCacheWarning = ref(false);
  const pendingProfileId = ref<string | null>(null);
  /** 切预设触发缓存二次确认时，暂存用户在右侧子面板中同时选中的上下文档位/思考强度 */
  const pendingSwitchOverrides = ref<{
    contextWindow?: number | null;
    thinkingEffort?: string | null;
  } | null>(null);

  /** 按 modelId 缓存注册表能力，供模型列表悬停右侧子面板零延迟展示 */
  const profileCapsCache = ref<Record<string, ModelCapabilities | null>>({});
  const hoveredProfileId = ref<string | null>(null);
  const submenuTopPx = ref(0);
  let submenuCloseTimer: ReturnType<typeof setTimeout> | null = null;

  const prefetchAllProfileCaps = async () => {
    const profiles = appConfig.value?.profiles ?? [];
    const missing = [
      ...new Set(profiles.map((p) => p.config.mainModel?.trim()).filter(Boolean) as string[]),
    ].filter((id) => !(id in profileCapsCache.value));
    if (missing.length === 0) return;

    const results = await Promise.all(
      missing.map(async (id) => {
        try {
          const caps = await getModelCapabilities(id);
          return [id, caps] as const;
        } catch {
          return [id, null] as const;
        }
      }),
    );
    const next = { ...profileCapsCache.value };
    for (const [id, caps] of results) {
      next[id] = caps;
    }
    profileCapsCache.value = next;
  };

  const cancelSubmenuClose = () => {
    if (submenuCloseTimer) {
      clearTimeout(submenuCloseTimer);
      submenuCloseTimer = null;
    }
  };

  const scheduleSubmenuClose = () => {
    cancelSubmenuClose();
    submenuCloseTimer = setTimeout(() => {
      hoveredProfileId.value = null;
    }, 160);
  };

  const onProfileItemEnter = (profileId: string, event: MouseEvent) => {
    cancelSubmenuClose();
    hoveredProfileId.value = profileId;
    const itemEl = event.currentTarget as HTMLElement | null;
    const menuEl = profileMenuRef.value;
    if (itemEl && menuEl) {
      // 计算悬停项相对于滚动容器可视顶部的偏移，确保右侧子面板与悬停行对齐
      const rawTop = itemEl.offsetTop - menuEl.scrollTop;
      submenuTopPx.value = Math.max(0, rawTop);
    }
  };

  const hoveredProfile = computed(
    () => appConfig.value?.profiles.find((p) => p.id === hoveredProfileId.value) ?? null,
  );

  const hoveredProfileCaps = computed<ModelCapabilities | null>(() => {
    const modelId = hoveredProfile.value?.config.mainModel?.trim();
    if (!modelId) return null;
    return profileCapsCache.value[modelId] ?? null;
  });

  const hoveredContextWindowOptions = computed(() => {
    const tiers = [...(hoveredProfileCaps.value?.contextWindowTiers ?? [])].sort((a, b) => a - b);
    if (tiers.length < 2) return [];
    const maxTier = tiers[tiers.length - 1];
    return tiers.map((v) => ({
      value: v === maxTier ? null : v,
      label: formatTokenCompact(v),
    }));
  });

  const hoveredContextWindowLabel = computed(() => {
    const maxCtx = hoveredProfileCaps.value?.maxContextTokens;
    return maxCtx ? formatTokenCompact(maxCtx) : "";
  });

  const hoveredThinkingEffortValues = computed(() =>
    (hoveredProfileCaps.value?.thinkingEffortValues ?? []).filter((level) => level !== "none"),
  );

  const isHoveredActiveProfile = computed(
    () => !!hoveredProfile.value && hoveredProfile.value.id === appConfig.value?.activeProfileId,
  );

  /** 判断右侧子面板中上下文档位是否高亮（当前预设取会话覆盖值，非当前预设高亮最高档） */
  const isHoveredContextActive = (value: number | null): boolean => {
    if (isHoveredActiveProfile.value) {
      return activeContextWindowOptionValue.value === value;
    }
    return value === null;
  };

  /** 判断右侧子面板中思考强度是否高亮（当前预设取会话覆盖值，非当前预设取其预设默认值） */
  const isHoveredEffortActive = (level: string | null): boolean => {
    if (isHoveredActiveProfile.value) {
      return activeThinkingEffortValue.value === level;
    }
    const presetEffort = hoveredProfile.value?.config.thinkingEffort ?? null;
    if (!presetEffort) return level === null;
    return hoveredThinkingEffortValues.value.includes(presetEffort)
      ? presetEffort === level
      : level === null;
  };

  /** 判断悬停预设是否具有需要在右侧展示的可交互配置（思考强度或多档上下文窗口） */
  const hasHoveredSubmenuContent = computed(
    () =>
      hoveredContextWindowOptions.value.length > 0 ||
      hoveredThinkingEffortValues.value.length > 0,
  );

  /** 为主菜单的每一条预设派生展示所需的行内次级信息、轻微标及子菜单可用态 */
  const getProfileRowMeta = (profile: ModelProfile): ProfileMenuRowMeta => {
    const modelId = profile.config.mainModel?.trim() ?? "";
    const caps = modelId ? (profileCapsCache.value[modelId] ?? null) : null;
    const isActive = appConfig.value?.activeProfileId === profile.id;

    const effortValues = (caps?.thinkingEffortValues ?? []).filter((lv) => lv !== "none");
    const tiers = [...(caps?.contextWindowTiers ?? [])].sort((a, b) => a - b);
    const hasSubmenu = effortValues.length > 0 || tiers.length >= 2;

    // 推导该预设当前生效或预设默认的思考强度文案
    let effectiveEffort: string | null = null;
    if (effortValues.length > 0) {
      if (isActive) {
        if (isThinkingActive.value || isThinkingForced.value) {
          effectiveEffort =
            activeThinkingEffortValue.value ??
            (profile.config.thinkingEffort && effortValues.includes(profile.config.thinkingEffort)
              ? profile.config.thinkingEffort
              : null);
        }
      } else if (
        profile.config.thinkingEffort &&
        effortValues.includes(profile.config.thinkingEffort)
      ) {
        effectiveEffort = profile.config.thinkingEffort;
      }
    }
    // 严格保留厂商注册表原文，不改写大小写或做别名翻译
    const effortLabel = effectiveEffort ?? "";

    // 若预设名与底层模型名已等价（如 "Claude Sonnet 4.6" vs "claude-sonnet-4-6"），不重复显示模型 ID
    const isSameAsModel =
      Boolean(modelId) && normalizeModelIdent(profile.name) === normalizeModelIdent(modelId);
    const secondaryParts: string[] = [];
    if (!isSameAsModel && modelId) {
      secondaryParts.push(modelId);
    }
    if (effortLabel) {
      secondaryParts.push(effortLabel);
    }
    const secondaryText = secondaryParts.join(" · ");

    // 轻中性微标优先级：退役/即将下线状态 > 当前上下文档位/窗口上限
    let pillText = "";
    let pillKind: "neutral" | "warning" | "danger" = "neutral";
    if (caps?.status === "retired") {
      pillText = t("settings.profileEditor.statusRetired");
      pillKind = "danger";
    } else if (caps?.status === "deprecated") {
      pillText = t("settings.profileEditor.statusDeprecated");
      pillKind = "warning";
    } else if (isActive && activeContextWindowOptionValue.value !== null) {
      pillText = formatTokenCompact(activeContextWindowOptionValue.value);
    } else if (tiers.length >= 2) {
      pillText = formatTokenCompact(tiers[tiers.length - 1]);
    } else if (caps?.maxContextTokens) {
      pillText = formatTokenCompact(caps.maxContextTokens);
    }

    const tooltipParts = [modelId];
    if (caps?.maxContextTokens) {
      tooltipParts.push(formatTokenCompact(caps.maxContextTokens));
    }
    if (caps?.statusNote) {
      tooltipParts.push(caps.statusNote);
    }

    return {
      secondaryText,
      pillText,
      pillKind,
      hasSubmenu,
      tooltip: tooltipParts.filter(Boolean).join(" · "),
    };
  };

  /** 在右侧子面板点击上下文窗口：若是当前预设直接应用，否则顺带切换到该预设并应用 */
  const selectHoveredContextWindow = async (tokens: number | null) => {
    const target = hoveredProfile.value;
    if (!target) return;
    if (target.id === appConfig.value?.activeProfileId) {
      await selectContextWindow(tokens);
      return;
    }
    pendingSwitchOverrides.value = { contextWindow: tokens };
    await switchProfile(target.id);
  };

  /** 在右侧子面板点击思考强度：若是当前预设直接应用，否则顺带切换到该预设并应用 */
  const selectHoveredThinkingEffort = async (level: string | null) => {
    const target = hoveredProfile.value;
    if (!target) return;
    if (target.id === appConfig.value?.activeProfileId) {
      await selectThinkingEffort(level);
      return;
    }
    pendingSwitchOverrides.value = { thinkingEffort: level };
    await switchProfile(target.id);
  };

  watch(showProfileMenu, (open) => {
    if (!open) {
      cancelSubmenuClose();
      hoveredProfileId.value = null;
    }
  });

  /** 切预设时撞到退役模型的阻断提示 */
  const retiredSwitchNotice = ref<{
    profileName: string;
    field: "mainModel" | "utilityModel";
    modelId: string;
  } | null>(null);

  const retiredSwitchMessage = computed(() => {
    const n = retiredSwitchNotice.value;
    if (!n) return "";
    const key =
      n.field === "mainModel"
        ? "settings.profiles.switchBlockedRetired"
        : "settings.profiles.switchBlockedRetiredUtility";
    return t(key, { name: n.profileName, model: n.modelId });
  });

  /** 模型思考、视觉与上下文窗口能力（只影响 UI 投影，不决定后端下发参数） */
  const modelThinkingCaps = ref<ThinkingCaps | null>(null);
  const modelMaxContextTokens = ref<number | null>(null);
  /** 注册表声明的官方上下文窗口分档（升序；空数组表示官方全窗口平价无分档） */
  const modelContextWindowTiers = ref<number[]>([]);
  /** 注册表声明的官方思考强度档位（已剔除仅用于关思考的 none） */
  const modelThinkingEffortValues = ref<string[]>([]);
  const contextWindowOverride = ref<number | null>(null);
  const thinkingEffortOverride = ref<string | null>(null);
  const isThinkingForced = computed(() => modelThinkingCaps.value?.thinking_forced ?? false);
  const canModelThink = computed(() => modelThinkingCaps.value?.thinking ?? true);
  const canModelVision = ref(true);

  /** 当前模型官方上下文窗口分档选项（完全由注册表 contextWindowTiers 驱动，绝不硬编码） */
  const contextWindowOptions = computed(() => {
    const tiers = modelContextWindowTiers.value;
    if (tiers.length < 2) return [];
    const maxTier = tiers[tiers.length - 1];
    return tiers.map((v) => ({
      // 最高档对应 null（跟随模型注册表最大值），低档位对应具体封顶 token 数
      value: v === maxTier ? null : v,
      label: formatTokenCompact(v),
    }));
  });

  /** 模型无分档时的只读上下文窗口标签（如 "1M" / "200K"） */
  const modelContextWindowLabel = computed(() => {
    const maxCtx = modelMaxContextTokens.value;
    return maxCtx ? formatTokenCompact(maxCtx) : "";
  });

  /** 当前会话级覆盖的上下文档位在当前模型下是否合法匹配（切模型后不匹配则高亮最高档） */
  const activeContextWindowOptionValue = computed<number | null>(() => {
    const ov = contextWindowOverride.value;
    if (ov === null) return null;
    const matched = contextWindowOptions.value.some((opt) => opt.value === ov);
    return matched ? ov : null;
  });

  /** 当前会话级覆盖的思考强度在当前模型下是否合法匹配（切模型后不匹配则高亮默认） */
  const activeThinkingEffortValue = computed<string | null>(() => {
    const ov = thinkingEffortOverride.value;
    if (!ov) return null;
    return modelThinkingEffortValues.value.includes(ov) ? ov : null;
  });

  /** 思考强度严格展示模型注册表提供的厂商原文（如 minimal / low / medium / high / xhigh / max） */
  const effortShortLabel = (level: string): string => level;

  /** 工具栏模型按钮右侧的极轻次级摘要（优先展示生效思考强度与自定义上下文档位） */
  const activeProfileBadge = computed(() => {
    const parts: string[] = [];
    if (activeContextWindowOptionValue.value !== null) {
      parts.push(formatTokenCompact(activeContextWindowOptionValue.value));
    }
    if (isThinkingActive.value || isThinkingForced.value) {
      const activeProfile = appConfig.value?.profiles.find(
        (p) => p.id === appConfig.value?.activeProfileId,
      );
      const presetEffort =
        activeProfile?.config.thinkingEffort &&
        modelThinkingEffortValues.value.includes(activeProfile.config.thinkingEffort)
          ? activeProfile.config.thinkingEffort
          : null;
      const effectiveEffort = activeThinkingEffortValue.value ?? presetEffort;
      if (effectiveEffort) {
        parts.push(effortShortLabel(effectiveEffort));
      }
    }
    return parts.join(" · ");
  });

  /** 将无会话态的覆盖值与 AppConfig 中持久化的激活三元组对齐 */
  const applyConfigOverrides = (cfg: AppConfig | null) => {
    contextWindowOverride.value = cfg?.activeContextWindow ?? null;
    thinkingEffortOverride.value = cfg?.activeThinkingEffort ?? null;
  };

  const syncSessionModelOverrides = async (sessionId: string | null) => {
    if (!sessionId) {
      // 无会话态（新建对话 / 归档回到欢迎页）：直接沿用 AppConfig 持久化的上个对话覆盖值
      if (appConfig.value) {
        applyConfigOverrides(appConfig.value);
      }
      return;
    }
    const [ctxRes, effortRes] = await Promise.allSettled([
      getSessionContextWindow(sessionId),
      getSessionThinkingEffort(sessionId),
    ]);
    contextWindowOverride.value = ctxRes.status === "fulfilled" ? ctxRes.value : null;
    thinkingEffortOverride.value = effortRes.status === "fulfilled" ? effortRes.value : null;
  };

  const selectContextWindow = async (tokens: number | null) => {
    const normalized = tokens && tokens > 0 ? tokens : null;
    contextWindowOverride.value = normalized;
    if (appConfig.value) {
      // 前端内存态立即同步，确保点“新建对话”瞬间零闪烁
      appConfig.value.activeContextWindow = normalized;
    }
    if (session.activeSessionId) {
      try {
        await setSessionContextWindow(session.activeSessionId, normalized);
      } catch (e) {
        console.error("Failed to save session context window:", e);
      }
    } else if (appConfig.value) {
      // 无会话态直接落盘到 AppConfig，供本次及后续新对话沿用
      try {
        await saveConfig(appConfig.value);
      } catch (e) {
        console.error("Failed to save active context window:", e);
      }
    }
  };

  const selectThinkingEffort = async (level: string | null) => {
    const normalized = level?.trim() ? level.trim() : null;
    thinkingEffortOverride.value = normalized;
    if (appConfig.value) {
      // 前端内存态立即同步，确保点“新建对话”瞬间零闪烁
      appConfig.value.activeThinkingEffort = normalized;
    }
    if (session.activeSessionId) {
      try {
        await setSessionThinkingEffort(session.activeSessionId, normalized);
      } catch (e) {
        console.error("Failed to save session thinking effort:", e);
      }
    } else if (appConfig.value) {
      // 无会话态直接落盘到 AppConfig，供本次及后续新对话沿用
      try {
        await saveConfig(appConfig.value);
      } catch (e) {
        console.error("Failed to save active thinking effort:", e);
      }
    }
  };

  watch(
    () => session.activeSessionId,
    (sid) => {
      void syncSessionModelOverrides(sid);
    },
    { immediate: true },
  );

  const {
    isThinkingActive,
    saving: thinkingSaving,
    toggleThinking: toggleThinkingMode,
  } = useThinkingMode(modelThinkingCaps);

  const toggleThinking = () => {
    toggleThinkingMode();
    if (!session.activeSessionId) {
      session.pendingThinkingEnabled = isThinkingActive.value;
    }
  };

  const thinkingToggleDisabled = computed(() => isThinkingToggleDisabled(modelThinkingCaps.value));
  const thinkingLocked = computed(
    () => isThinkingForced.value && canModelThink.value && !thinkingSaving.value,
  );

  const checkModelCapabilities = async (modelId: string) => {
    if (!modelId) return;
    try {
      const caps = await getModelCapabilities(modelId);
      if (caps) {
        canModelVision.value = caps.vision ?? true;
        modelMaxContextTokens.value = caps.maxContextTokens ?? null;
        modelContextWindowTiers.value = [...(caps.contextWindowTiers ?? [])].sort((a, b) => a - b);
        modelThinkingEffortValues.value = (caps.thinkingEffortValues ?? []).filter(
          (level) => level !== "none",
        );
        modelThinkingCaps.value = {
          thinking: caps.thinking ?? true,
          thinking_forced: caps.thinkingForced ?? false,
        };
      } else {
        canModelVision.value = true;
        modelMaxContextTokens.value = null;
        modelContextWindowTiers.value = [];
        modelThinkingEffortValues.value = [];
        modelThinkingCaps.value = { thinking: true, thinking_forced: false };
      }
    } catch (e) {
      console.error("Failed to check model capabilities:", e);
      canModelVision.value = true;
      modelMaxContextTokens.value = null;
      modelContextWindowTiers.value = [];
      modelThinkingEffortValues.value = [];
      modelThinkingCaps.value = { thinking: true, thinking_forced: false };
    }
  };

  const loadConfig = async () => {
    try {
      appConfig.value = await getConfig();
      if (!session.activeSessionId) {
        // 无会话态下以 AppConfig 持久化的三元组作为唯一真相源
        applyConfigOverrides(appConfig.value);
      }
      const activeProfile = appConfig.value.profiles.find(
        (p) => p.id === appConfig.value?.activeProfileId,
      );
      if (activeProfile) {
        await checkModelCapabilities(activeProfile.config.mainModel);
      }
      // 提前后台预取各预设的模型注册表能力，确保首次点开模型菜单即零闪烁展示档位与窗口微标
      void prefetchAllProfileCaps();
    } catch (e) {
      console.error("Failed to load config for input box:", e);
    }
  };

  watch(
    () => appConfig.value?.activeProfileId,
    (profileId, prevId) => {
      if (!profileId || profileId === prevId || !appConfig.value) return;
      const activeProfile = appConfig.value.profiles?.find((p) => p.id === profileId);
      if (activeProfile) {
        void checkModelCapabilities(activeProfile.config.mainModel);
      }
    },
  );

  const findRetiredModel = async (profile: ModelProfile) => {
    for (const field of ["mainModel", "utilityModel"] as const) {
      const modelId = profile?.config?.[field];
      if (!modelId) continue;
      try {
        const caps = await getModelCapabilities(modelId);
        if (caps?.status === "retired") {
          return { field, modelId };
        }
      } catch {
        // 探测失败按未知处理，不阻断切换
      }
    }
    return null;
  };

  const doSwitchProfile = async (id: string) => {
    if (!appConfig.value) return;
    const overrides = pendingSwitchOverrides.value;
    pendingSwitchOverrides.value = null;

    const currentSessionId = await getActiveSessionId().catch(() => null);
    const prevContextWindow = contextWindowOverride.value;
    const prevThinkingEffort = thinkingEffortOverride.value;

    appConfig.value.activeProfileId = id;
    try {
      // 先探测目标预设的模型能力，再据此校验/归一化思考强度与上下文窗口，防止旧模型不兼容档位残留
      const activeProfile = appConfig.value.profiles.find((p) => p.id === id);
      if (activeProfile) {
        await checkModelCapabilities(activeProfile.config.mainModel);
      }

      let nextContextWindow: number | null;
      if (overrides && "contextWindow" in overrides) {
        nextContextWindow = overrides.contextWindow && overrides.contextWindow > 0
          ? overrides.contextWindow
          : null;
      } else {
        // 未在右侧子菜单显式指定时：若新模型兼容原上下文档位则沿用，否则重置为 null（跟随新模型最高档）
        const compatible =
          prevContextWindow !== null &&
          contextWindowOptions.value.some((opt) => opt.value === prevContextWindow);
        nextContextWindow = compatible ? prevContextWindow : null;
      }

      let nextThinkingEffort: string | null;
      if (overrides && "thinkingEffort" in overrides) {
        const raw = overrides.thinkingEffort?.trim();
        nextThinkingEffort = raw ? raw : null;
      } else {
        // 未在右侧子菜单显式指定时：若新模型支持原思考强度则沿用，否则重置为 null（跟随新预设/新模型默认）
        const compatible =
          prevThinkingEffort !== null &&
          modelThinkingEffortValues.value.includes(prevThinkingEffort);
        nextThinkingEffort = compatible ? prevThinkingEffort : null;
      }

      contextWindowOverride.value = nextContextWindow;
      thinkingEffortOverride.value = nextThinkingEffort;
      appConfig.value.activeContextWindow = nextContextWindow;
      appConfig.value.activeThinkingEffort = nextThinkingEffort;

      await saveConfig(appConfig.value);
      if (currentSessionId) {
        await updateSessionProfile(currentSessionId, id);
        if (nextContextWindow !== prevContextWindow) {
          await setSessionContextWindow(currentSessionId, nextContextWindow);
        }
        if (nextThinkingEffort !== prevThinkingEffort) {
          await setSessionThinkingEffort(currentSessionId, nextThinkingEffort);
        }
      }
      showProfileMenu.value = false;
    } catch (e) {
      console.error("Failed to switch profile:", e);
    }
  };

  const switchProfile = async (id: string) => {
    if (!appConfig.value) return;

    // 退役模型拦截优先级高于 prompt cache 失效确认
    const targetProfile = appConfig.value.profiles?.find((p) => p.id === id);
    if (targetProfile) {
      const hit = await findRetiredModel(targetProfile);
      if (hit) {
        retiredSwitchNotice.value = { profileName: targetProfile.name, ...hit };
        return;
      }
    }

    if (session.activeSessionId) {
      const snap = agent.currentContextSnapshot;
      if ((snap?.messageCount ?? 0) > 0) {
        pendingProfileId.value = id;
        showProfileCacheWarning.value = true;
        return;
      }
    }
    await doSwitchProfile(id);
  };

  const confirmSwitchProfile = async () => {
    showProfileCacheWarning.value = false;
    if (pendingProfileId.value) {
      await doSwitchProfile(pendingProfileId.value);
      pendingProfileId.value = null;
    }
  };

  const openProfileMenuLayout = async () => {
    void prefetchAllProfileCaps();
    await nextTick();
    const menu = profileMenuRef.value;
    if (!menu) return;

    const btn = menu.closest(".profile-selector")?.querySelector<HTMLElement>(".profile-btn");
    if (btn) {
      const spaceAbove = btn.getBoundingClientRect().top - MENU_GAP - MENU_SAFE_MARGIN;
      const height = Math.max(120, Math.min(MENU_MAX_HEIGHT, Math.floor(spaceAbove)));
      menu.style.maxHeight = `${height}px`;
    }

    const activeItem = menu.querySelector<HTMLElement>(".profile-menu-item.active");
    activeItem?.scrollIntoView({ block: "nearest" });
  };

  return {
    appConfig,
    agentModel,
    showProfileMenu,
    profileMenuRef,
    showProfileCacheWarning,
    pendingProfileId,
    retiredSwitchNotice,
    retiredSwitchMessage,
    isThinkingForced,
    canModelThink,
    canModelVision,
    modelMaxContextTokens,
    modelContextWindowLabel,
    modelThinkingEffortValues,
    contextWindowOptions,
    activeContextWindowOptionValue,
    activeThinkingEffortValue,
    activeProfileBadge,
    effortShortLabel,
    selectContextWindow,
    selectThinkingEffort,
    hoveredProfile,
    hoveredProfileId,
    submenuTopPx,
    hoveredContextWindowOptions,
    hoveredContextWindowLabel,
    hoveredThinkingEffortValues,
    isHoveredActiveProfile,
    hasHoveredSubmenuContent,
    getProfileRowMeta,
    isHoveredContextActive,
    isHoveredEffortActive,
    onProfileItemEnter,
    cancelSubmenuClose,
    scheduleSubmenuClose,
    selectHoveredContextWindow,
    selectHoveredThinkingEffort,
    isThinkingActive,
    thinkingSaving,
    thinkingToggleDisabled,
    thinkingLocked,
    toggleThinking,
    loadConfig,
    switchProfile,
    confirmSwitchProfile,
    openProfileMenuLayout,
  };
}
