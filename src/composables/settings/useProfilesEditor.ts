/**
 * # useProfilesEditor.ts — 设置面板模型预设管理、厂商模板联动、生命周期探测与拖拽排序
 *
 * 封装预设草稿（`draftConfig`）与已保存态（`savedConfig`）的同步、后端厂商预设与模型注册表
 * 加载、从厂商预设模板一键建档、协议切换时的官方 Base URL 自动联动、模型能力与生命周期
 * （retired / deprecated / unverifiable / alias）缓存探测、新引入退役模型保存阻断、
 * 预设增删复制/拖拽排序以及关窗前未保存完整新预设的自动落盘逻辑。
 *
 * ## Key Exports
 * - `RetiredHit`: 阻断保存的单条退役模型命中记录
 * - `formatTokenCompact()`: 将 token 数值格式化为紧凑人类可读标签（如 1M / 384K）
 * - `useProfilesEditor()`: 提供预设管理页所需的全部响应式状态与操作方法
 *
 * ## Dependencies
 * - Internal: `@/api`, `@/types`, `@/utils/commandError`
 * - External: `vue`, `vue-i18n`
 *
 * ## Constraints
 * - 退役阻断判据为“草稿相比已保存态**新引入**的 retired 模型”，避免老默认预设卡死保存按钮
 * - 切换 `API 风格` 时仅当当前 `baseUrl` 命中该厂商官方端点（或为空）才联动替换，绝不覆盖用户自定义代理地址
 * - 从厂商模板新建但尚未填写 `apiKey` 的未完成草稿在关窗时自动丢弃，避免卡死设置弹窗
 */
import { computed, onBeforeUnmount, ref, watch, type Ref } from "vue";
import { useI18n } from "vue-i18n";
import {
  getConfig,
  getModelCapabilities,
  listModelRegistry,
  listProviderPresets,
  saveConfig,
} from "../../api";
import type {
  AgentConfig,
  AppConfig,
  ModelCapabilities,
  ModelProfile,
  ModelRegistryEntry,
  ProviderPreset,
} from "../../types";
import { extractCommandErrorMessage } from "../../utils/commandError";
import { urlMatchesEndpoint } from "../../utils/providerIdentity";
import { useProfileDragSort } from "./useProfileDragSort";

export interface RetiredHit {
  profileName: string;
  field: "mainModel" | "utilityModel";
  modelId: string;
}

interface ModelLifecycle {
  status: string;
}

interface ProfilesEditorOptions {
  open: () => boolean;
  activeTab: Ref<
    "general" | "appearance" | "presets" | "prompts" | "tools" | "lsp" | "account" | "about"
  >;
  onClose: () => void;
}

const createEmptyConfig = (): AppConfig => ({
  activeProfileId: "default",
  activeThinkingEffort: null,
  activeContextWindow: null,
  profiles: [],
});

const cloneConfig = <T>(value: T): T => JSON.parse(JSON.stringify(value));

const normalizeProfileConfig = (config: AppConfig): AppConfig => {
  config.profiles.forEach((p) => {
    p.config.temperature = p.config.temperature == null ? null : Number(p.config.temperature);
    p.config.topP = p.config.topP == null ? null : Number(p.config.topP);
    p.config.topK = p.config.topK == null ? null : Number(p.config.topK);
    p.config.maxTokens = p.config.maxTokens == null ? null : Number(p.config.maxTokens);
    const effort = p.config.thinkingEffort?.trim();
    p.config.thinkingEffort = effort ? effort : null;
    // 老配置文件缺省该字段时默认开启单预设余额查询
    p.config.balanceQueryEnabled = p.config.balanceQueryEnabled !== false;
  });
  return config;
};

/** 常用输出上限档位（升序，展示时按当前模型 maxTokens 动态过滤） */
const MAX_TOKEN_PRESETS = [8192, 16384, 32768, 65536, 131072, 262144];

/** 将 token 数值格式化为紧凑人类可读标签（如 1M / 384K / 200K / 128K） */
export const formatTokenCompact = (tokens: number): string => {
  if (tokens >= 1_000_000) {
    // 1_000_000 / 1_048_576 / 1_050_000 统一按百万级显示，避免 1.05M 显得杂乱
    const m = tokens / 1_000_000;
    return m >= 1.5 ? `${Number(m.toFixed(1))}M` : "1M";
  }
  // 仅当不是整千十进制数（例如 131072 / 65536 / 393216）且能被 1024 整除时按二进制 KiB 换算；
  // 避免 384000（官方 384K）因为恰好能被 1024 整除而被误算成 375K。
  if (tokens >= 1024 && tokens % 1024 === 0 && tokens % 1000 !== 0) {
    return `${tokens / 1024}K`;
  }
  if (tokens >= 1000) {
    return `${Math.round(tokens / 1000)}K`;
  }
  return String(tokens);
};

const hasMeaningfulDraftValue = (value: unknown): boolean => {
  if (value === null || value === undefined || value === false) return false;
  if (typeof value === "number") return Number.isFinite(value);
  return String(value).trim().length > 0;
};

export function useProfilesEditor(options: ProfilesEditorOptions) {
  const { open, activeTab, onClose } = options;
  const { t, locale } = useI18n();

  const createBlankProfile = (id: string): ModelProfile => ({
    id,
    name: t("settings.profiles.newName"),
    config: {
      apiFormat: "openai",
      apiKey: "",
      baseUrl: "",
      mainModel: "",
      utilityModel: "",
      reflectionMode: "smart",
      temperature: null,
      topP: null,
      topK: null,
      maxTokens: null,
      thinkingEffort: null,
      balanceQueryEnabled: true,
    },
  });

  const savedConfig = ref<AppConfig>(createEmptyConfig());
  const draftConfig = ref<AppConfig>(createEmptyConfig());
  const selectedProfileId = ref("default");
  const showAdvanced = ref(false);
  const showApiKey = ref(false);
  const showPresetPicker = ref(false);
  const providerPresets = ref<ProviderPreset[]>([]);
  const modelRegistry = ref<ModelRegistryEntry[]>([]);
  const catalogLoaded = ref(false);
  const isSaving = ref(false);
  const actionLoading = ref(false);
  const statusMsg = ref("");
  const isError = ref(false);
  const isSuccess = ref(false);
  const deleteConfirm = ref<{ id: string; title: string; message: string; warning: string } | null>(
    null,
  );

  const ensureValidSelection = (config: AppConfig, preferredId?: string) => {
    if (config.profiles.length === 0) {
      config.activeProfileId = "default";
      config.activeThinkingEffort = null;
      config.activeContextWindow = null;
      selectedProfileId.value = "default";
      return;
    }

    const fallbackId =
      preferredId && config.profiles.find((p) => p.id === preferredId)
        ? preferredId
        : config.profiles[0].id;

    if (!config.profiles.find((p) => p.id === config.activeProfileId)) {
      config.activeProfileId = config.profiles[0].id;
      config.activeThinkingEffort = null;
      config.activeContextWindow = null;
    }
    if (!config.profiles.find((p) => p.id === selectedProfileId.value)) {
      selectedProfileId.value = fallbackId;
    }
  };

  const syncConfigs = (config: AppConfig, preferredId?: string) => {
    const normalized = normalizeProfileConfig(cloneConfig(config));
    ensureValidSelection(normalized, preferredId);
    savedConfig.value = cloneConfig(normalized);
    draftConfig.value = cloneConfig(normalized);
  };

  const editingProfile = computed(() =>
    draftConfig.value.profiles.find((p) => p.id === selectedProfileId.value),
  );

  /**
   * 识别当前正在编辑的预设归属于哪一家厂商预设模板：
   * 1. 优先按 Base URL 精确/归一匹配官方端点（最可靠，能区分官方直连与第三方代理）；
   * 2. 若 Base URL 未命中（例如刚清空或走了自定义中转），再按主模型在注册表里的 provider 反查兜底。
   */
  const matchedProviderPreset = computed<ProviderPreset | null>(() => {
    const profile = editingProfile.value;
    if (!profile || providerPresets.value.length === 0) return null;

    const baseUrl = profile.config.baseUrl?.trim() ?? "";
    if (baseUrl) {
      const byUrl = providerPresets.value.find((preset) =>
        preset.endpoints.some((ep) => urlMatchesEndpoint(baseUrl, ep.baseUrl)),
      );
      if (byUrl) return byUrl;
    }

    const mainModel = profile.config.mainModel?.trim().toLowerCase() ?? "";
    if (mainModel && modelRegistry.value.length > 0) {
      const entry = modelRegistry.value.find((m) => m.id.toLowerCase() === mainModel);
      if (entry) {
        return (
          providerPresets.value.find((preset) => preset.registryProvider === entry.provider) ?? null
        );
      }
    }
    return null;
  });

  /** 当前正在编辑的端点若命中了带补充说明的官方端点（如套餐专属路径提示），则返回本地化说明文案 */
  const matchedEndpointNote = computed<string>(() => {
    const profile = editingProfile.value;
    const preset = matchedProviderPreset.value;
    if (!profile || !preset) return "";
    const baseUrl = profile.config.baseUrl?.trim() ?? "";
    const ep = preset.endpoints.find(
      (item) =>
        item.apiFormat === profile.config.apiFormat &&
        (!baseUrl || urlMatchesEndpoint(baseUrl, item.baseUrl)),
    );
    if (!ep) return "";
    const isZh = locale.value.toLowerCase().startsWith("zh");
    return (isZh ? ep.note : ep.noteEn) || ep.note || ep.noteEn || "";
  });

  /** 生成防重名的默认预设名称（如“DeepSeek 官方”已存在时自动顺延为“DeepSeek 官方 2”） */
  const buildUniqueProfileName = (baseName: string, excludeId?: string): string => {
    const existing = new Set(
      draftConfig.value.profiles
        .filter((p) => p.id !== excludeId)
        .map((p) => p.name.trim().toLowerCase()),
    );
    if (!existing.has(baseName.trim().toLowerCase())) {
      return baseName;
    }
    let suffix = 2;
    while (existing.has(`${baseName} ${suffix}`.toLowerCase())) {
      suffix += 1;
    }
    return `${baseName} ${suffix}`;
  };

  /** 按当前语言环境取厂商预设的本地化默认预设名称 */
  const localizedDefaultProfileName = (preset: ProviderPreset): string => {
    const isZh = locale.value.toLowerCase().startsWith("zh");
    return isZh ? preset.defaultProfileName : preset.defaultProfileNameEn;
  };

  // ── 模型能力与生命周期状态缓存 ──
  const mainModelCaps = ref<ModelCapabilities | null | undefined>(undefined);

  /** 当前模型是否接受 temperature / top_p / top_k 采样参数（未识别的自定义模型默认放行） */
  const samplingParamsSupported = computed(() => {
    if (!mainModelCaps.value) return true;
    return mainModelCaps.value.temperature !== false;
  });

  /** 当前模型可选的思考深度档位（剔除仅用于关思考的 none） */
  const thinkingEffortOptions = computed(() => {
    const raw = mainModelCaps.value?.thinkingEffortValues ?? [];
    return raw.filter((level) => level !== "none");
  });

  /** 当前模型可选的输出上限档位下拉项（动态按模型上限过滤，保留历史自定义值回显） */
  const maxTokenOptions = computed(() => {
    const modelMax = mainModelCaps.value?.maxTokens ?? null;
    const current = editingProfile.value?.config.maxTokens ?? null;
    const tiers = MAX_TOKEN_PRESETS.filter((v) => (modelMax ? v < modelMax : true));
    const options: Array<{ value: number; label: string }> = tiers.map((v) => ({
      value: v,
      label: `${formatTokenCompact(v)} (${v.toLocaleString()})`,
    }));
    // 若用户旧配置中保存了非标准自定义数值，自动补为回显项避免静默丢失
    if (current != null && Number.isFinite(current) && !tiers.includes(current)) {
      options.push({
        value: current,
        label: t("settings.profileEditor.customTokensOption", { count: current.toLocaleString() }),
      });
    }
    return options;
  });
  let capQueryTimer: ReturnType<typeof setTimeout> | null = null;
  const modelLifecycleCache = ref<Record<string, ModelLifecycle>>({});

  const lifecycleOf = (modelId: string): ModelLifecycle =>
    modelLifecycleCache.value[modelId] ?? { status: "" };

  const cacheLifecycle = (modelId: string, caps: ModelCapabilities | null) => {
    modelLifecycleCache.value = {
      ...modelLifecycleCache.value,
      [modelId]: { status: caps?.status ?? "" },
    };
  };

  const probeModelLifecycles = async (ids: string[]) => {
    const missing = [...new Set(ids.map((id) => id.trim()).filter(Boolean))].filter(
      (id) => !(id in modelLifecycleCache.value),
    );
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

    const next = { ...modelLifecycleCache.value };
    for (const [id, caps] of results) {
      next[id] = { status: caps?.status ?? "" };
    }
    modelLifecycleCache.value = next;
  };

  const draftModelIds = computed(() => {
    const ids: string[] = [];
    for (const p of draftConfig.value.profiles) {
      const main = p.config.mainModel?.trim();
      const utility = p.config.utilityModel?.trim();
      if (main) ids.push(main);
      if (utility) ids.push(utility);
    }
    return ids;
  });

  const retiredHitsIn = (profiles: ModelProfile[]): RetiredHit[] => {
    const hits: RetiredHit[] = [];
    for (const p of profiles) {
      const saved = savedConfig.value.profiles.find((s) => s.id === p.id);
      for (const field of ["mainModel", "utilityModel"] as const) {
        const id = p.config[field]?.trim();
        if (!id || lifecycleOf(id).status !== "retired") continue;
        // 与已保存值一致 → 既有状态，放行
        if (saved?.config?.[field]?.trim() === id) continue;
        hits.push({ profileName: p.name, field, modelId: id });
      }
    }
    return hits;
  };

  const retiredBlockMessage = (hit: RetiredHit) => {
    const key =
      hit.field === "mainModel"
        ? "settings.validation.mainModelRetired"
        : "settings.validation.utilityModelRetired";
    return t(key, { name: hit.profileName, model: hit.modelId });
  };

  const retiredBlockers = computed(() => retiredHitsIn(draftConfig.value.profiles));
  const retiredBlockLines = computed(() =>
    retiredBlockers.value.map((hit) => retiredBlockMessage(hit)),
  );

  let lifecycleProbeTimer: ReturnType<typeof setTimeout> | null = null;
  watch(
    draftModelIds,
    (ids) => {
      if (lifecycleProbeTimer) clearTimeout(lifecycleProbeTimer);
      lifecycleProbeTimer = setTimeout(() => {
        void probeModelLifecycles(ids);
      }, 300);
    },
    { immediate: true },
  );

  /** 仅提取需要展示徽章/提示的非在售生命周期状态（active 正常在售不渲染空徽章占位） */
  const nonActiveStatusOf = (modelId?: string): string => {
    const id = modelId?.trim();
    if (!id) return "";
    const status = lifecycleOf(id).status;
    return status && status !== "active" ? status : "";
  };

  const editingMainStatus = computed(() =>
    nonActiveStatusOf(editingProfile.value?.config.mainModel),
  );
  const editingUtilityStatus = computed(() =>
    nonActiveStatusOf(editingProfile.value?.config.utilityModel),
  );

  const statusBadgeClass = (status: string) => {
    switch (status) {
      case "retired":
        return "badge-retired";
      case "deprecated":
        return "badge-deprecated";
      case "unverifiable":
        return "badge-unverifiable";
      case "alias":
        return "badge-info";
      default:
        return "";
    }
  };

  const statusLabel = (status: string) => {
    switch (status) {
      case "retired":
        return t("settings.profileEditor.statusRetired");
      case "deprecated":
        return t("settings.profileEditor.statusDeprecated");
      case "unverifiable":
        return t("settings.profileEditor.statusUnverifiable");
      case "alias":
        return t("settings.profileEditor.statusAlias");
      default:
        return "";
    }
  };

  const statusHint = (status: string) => {
    switch (status) {
      case "retired":
        return t("settings.profileEditor.retiredHint");
      case "deprecated":
        return t("settings.profileEditor.deprecatedHint");
      case "unverifiable":
        return t("settings.profileEditor.unverifiableHint");
      case "alias":
        return t("settings.profileEditor.aliasHint");
      default:
        return "";
    }
  };

  const resetStatus = () => {
    statusMsg.value = "";
    isError.value = false;
    isSuccess.value = false;
  };

  const setErrorStatus = (message: string) => {
    statusMsg.value = message;
    isError.value = true;
    isSuccess.value = false;
  };

  const setSuccessStatus = (message: string) => {
    statusMsg.value = message;
    isError.value = false;
    isSuccess.value = true;
  };

  /** 单调递增的探测代次号：防止旧请求的慢返回反过来覆盖更新的输入结果 */
  let capQuerySeq = 0;

  /** 立即查询并刷新当前主模型能力徽章（下拉选中或套用厂商预设时调用，无需等防抖） */
  const queryMainModelCapsNow = async (overrideModelId?: string) => {
    if (capQueryTimer) {
      clearTimeout(capQueryTimer);
      capQueryTimer = null;
    }
    const seq = ++capQuerySeq;
    const modelId = (overrideModelId ?? editingProfile.value?.config.mainModel ?? "").trim();
    if (!modelId) {
      mainModelCaps.value = undefined;
      return;
    }
    try {
      const caps = await getModelCapabilities(modelId);
      if (seq !== capQuerySeq) return;
      mainModelCaps.value = caps;
      cacheLifecycle(modelId, caps);
    } catch {
      if (seq !== capQuerySeq) return;
      mainModelCaps.value = null;
      cacheLifecycle(modelId, null);
    }
  };

  /**
   * 手动输入主模型时采用「保旧换新」防抖策略：
   * - 输入框被彻底清空时立即清空徽章（mainModelCaps = undefined）；
   * - 非空键入期间保留上一次能力徽章原地不动，避免每按一个键就销毁再重建导致界面上下晃动，
   *   停顿 200ms 后再静默探测并原地替换为最新结果。
   */
  const onMainModelInput = (overrideModelId?: string) => {
    if (capQueryTimer) {
      clearTimeout(capQueryTimer);
      capQueryTimer = null;
    }
    const raw =
      typeof overrideModelId === "string"
        ? overrideModelId
        : (editingProfile.value?.config.mainModel ?? "");
    if (!raw.trim()) {
      capQuerySeq++;
      mainModelCaps.value = undefined;
      return;
    }
    capQueryTimer = setTimeout(() => {
      void queryMainModelCapsNow();
    }, 200);
  };

  watch(selectedProfileId, () => {
    showApiKey.value = false;
    const modelId = editingProfile.value?.config.mainModel?.trim();
    if (modelId) {
      void queryMainModelCapsNow(modelId);
    } else {
      if (capQueryTimer) {
        clearTimeout(capQueryTimer);
        capQueryTimer = null;
      }
      capQuerySeq++;
      mainModelCaps.value = undefined;
    }
  });

  onBeforeUnmount(() => {
    if (capQueryTimer) {
      clearTimeout(capQueryTimer);
      capQueryTimer = null;
    }
    if (lifecycleProbeTimer) {
      clearTimeout(lifecycleProbeTimer);
      lifecycleProbeTimer = null;
    }
  });

  /** 懒加载厂商预设模板与全量模型注册表（只在首次打开设置窗时拉取并缓存，容错降级为空数组） */
  const loadProviderCatalog = async () => {
    if (catalogLoaded.value) return;
    const [presetsRes, registryRes] = await Promise.allSettled([
      listProviderPresets(),
      listModelRegistry(),
    ]);
    if (presetsRes.status === "fulfilled" && Array.isArray(presetsRes.value)) {
      providerPresets.value = presetsRes.value;
    }
    if (registryRes.status === "fulfilled" && Array.isArray(registryRes.value)) {
      modelRegistry.value = registryRes.value;
    }
    catalogLoaded.value = true;
  };

  const loadConfig = async () => {
    try {
      const res = await getConfig();
      syncConfigs(res, res.activeProfileId || res.profiles[0]?.id);
    } catch (e) {
      console.error("Failed to load config:", e);
    }
  };

  watch(open, (newVal) => {
    if (newVal) {
      resetStatus();
      deleteConfirm.value = null;
      showPresetPicker.value = false;
      void loadConfig();
      void loadProviderCatalog();
    } else {
      showPresetPicker.value = false;
    }
  });

  const selectProfile = (id: string) => {
    selectedProfileId.value = id;
    activeTab.value = "presets";
  };

  const openPresetPicker = () => {
    resetStatus();
    void loadProviderCatalog();
    showPresetPicker.value = true;
  };

  const closePresetPicker = () => {
    showPresetPicker.value = false;
  };

  const addProfile = () => {
    resetStatus();
    showPresetPicker.value = false;
    const newId = `profile_${Date.now()}`;
    draftConfig.value.profiles.push(createBlankProfile(newId));
    selectedProfileId.value = newId;
    activeTab.value = "presets";
  };

  /**
   * 基于厂商预设模板一键创建新的配置预设草稿。
   * 自动填充推荐协议、官方 Base URL、主力模型与工具代理模型，API Key 留空待用户粘贴。
   */
  const addProfileFromPreset = (preset: ProviderPreset, preferredFormat?: string) => {
    resetStatus();
    showPresetPicker.value = false;
    const targetFormat = preferredFormat || preset.defaultApiFormat;
    const endpoint =
      preset.endpoints.find((ep) => ep.apiFormat === targetFormat) ??
      preset.endpoints.find((ep) => ep.apiFormat === preset.defaultApiFormat) ??
      preset.endpoints[0];
    const resolvedFormat = endpoint?.apiFormat || preset.defaultApiFormat || "openai";
    const newId = `profile_${Date.now()}`;
    const baseName = localizedDefaultProfileName(preset);
    const uniqueName = buildUniqueProfileName(baseName);

    const newProfile: ModelProfile = {
      id: newId,
      name: uniqueName,
      config: {
        apiFormat: resolvedFormat,
        apiKey: "",
        baseUrl: endpoint?.baseUrl ?? "",
        mainModel: preset.recommendedMainModel,
        utilityModel: preset.recommendedUtilityModel,
        reflectionMode: "smart",
        temperature: null,
        topP: null,
        topK: null,
        maxTokens: null,
        thinkingEffort: null,
        balanceQueryEnabled: true,
      },
    };

    draftConfig.value.profiles.push(newProfile);
    selectedProfileId.value = newId;
    activeTab.value = "presets";
    void queryMainModelCapsNow(newProfile.config.mainModel);
  };

  /**
   * 在编辑页内直接套用某个厂商预设模板到当前选中的预设。
   * 刻意保留用户已经填写的 `apiKey`，避免误清空密钥；
   * 若当前预设名仍是默认空白名（如“新预设”），则自动补上该厂商默认名称。
   */
  const applyProviderPreset = (presetId: string) => {
    const profile = editingProfile.value;
    if (!profile || !presetId) return;
    const preset = providerPresets.value.find((item) => item.id === presetId);
    if (!preset) return;

    resetStatus();
    // 若该厂商支持用户当前已选的协议风格，则保持协议不变；否则切换为厂商推荐默认协议
    const endpoint =
      preset.endpoints.find((ep) => ep.apiFormat === profile.config.apiFormat) ??
      preset.endpoints.find((ep) => ep.apiFormat === preset.defaultApiFormat) ??
      preset.endpoints[0];

    const blankDefaultName = t("settings.profiles.newName").trim();
    if (!profile.name.trim() || profile.name.trim() === blankDefaultName) {
      profile.name = buildUniqueProfileName(localizedDefaultProfileName(preset), profile.id);
    }

    profile.config.apiFormat = endpoint?.apiFormat || preset.defaultApiFormat || "openai";
    profile.config.baseUrl = endpoint?.baseUrl ?? "";
    profile.config.mainModel = preset.recommendedMainModel;
    profile.config.utilityModel = preset.recommendedUtilityModel;
    // 切换厂商后清空可能不兼容旧模型的自定义 maxTokens / thinkingEffort 覆盖，跟随新模型默认
    profile.config.maxTokens = null;
    profile.config.thinkingEffort = null;

    void queryMainModelCapsNow(profile.config.mainModel);
  };

  /**
   * 切换当前预设到「自定义」模式：
   * 若当前 Base URL 仍是某家内置厂商的官方地址，则清空 Base URL 方便用户填入第三方代理/私有网关，
   * 同时保留用户已填写的 API Key 与模型名，不误清关键凭证。
   */
  const switchToCustomProvider = () => {
    const profile = editingProfile.value;
    if (!profile) return;
    resetStatus();
    const currentUrl = profile.config.baseUrl?.trim() ?? "";
    const isOfficialUrl =
      Boolean(currentUrl) &&
      providerPresets.value.some((preset) =>
        preset.endpoints.some((ep) => urlMatchesEndpoint(currentUrl, ep.baseUrl)),
      );
    if (isOfficialUrl) {
      profile.config.baseUrl = "";
    }
  };

  /**
   * 切换 `API 风格`（OpenAI 兼容 <-> Anthropic 原生）时的智能 URL 联动。
   * 规则：仅当当前 Base URL 属于某个已知厂商的官方端点（或为空）且该厂商提供目标协议端点时，
   * 才自动切换为目标协议官方 Base URL；若用户填的是第三方代理/自建网关地址，绝不擅自覆盖。
   */
  const onApiFormatChange = (nextFormat: string) => {
    const profile = editingProfile.value;
    if (!profile) return;

    const currentUrl = profile.config.baseUrl?.trim() ?? "";
    // 先判断当前 URL 是否命中某家厂商的官方端点
    const matchedByUrl = currentUrl
      ? providerPresets.value.find((preset) =>
          preset.endpoints.some((ep) => urlMatchesEndpoint(currentUrl, ep.baseUrl)),
        )
      : matchedProviderPreset.value;

    profile.config.apiFormat = nextFormat;

    if (matchedByUrl) {
      const targetEndpoint = matchedByUrl.endpoints.find((ep) => ep.apiFormat === nextFormat);
      if (targetEndpoint) {
        profile.config.baseUrl = targetEndpoint.baseUrl;
      }
    }
  };

  const copyProfile = (id: string) => {
    resetStatus();
    const source = draftConfig.value.profiles.find((p) => p.id === id);
    if (!source) return;
    const newId = `profile_${Date.now()}`;
    const copy = cloneConfig(source);
    copy.id = newId;
    copy.name = `${copy.name} - ${t("settings.profiles.copySuffix")}`;
    draftConfig.value.profiles.push(copy);
    selectedProfileId.value = newId;
    activeTab.value = "presets";
  };

  // ── 平滑拖拽排序（委托独立状态机：全局 Pointer Events + 兄弟项实时让位 + 边缘自动滚动） ──
  const {
    dragIndex,
    dragOverIndex,
    dragOffsetY,
    dragMoved,
    isSorting,
    onProfilePointerDown,
    getProfileItemStyle,
  } = useProfileDragSort({
    getCount: () => draftConfig.value.profiles.length,
    isDisabled: () => actionLoading.value,
    onSelect: (index) => {
      const target = draftConfig.value.profiles[index];
      if (target) selectProfile(target.id);
    },
    onReorder: (from, to) => {
      const profiles = draftConfig.value.profiles;
      if (from < 0 || from >= profiles.length || to < 0 || to >= profiles.length) return;
      const [moved] = profiles.splice(from, 1);
      profiles.splice(to, 0, moved);
    },
  });

  /** 判断指定预设是否尚未落盘到 savedConfig（新建空白、从厂商模板建档、或复制但尚未保存） */
  const isUnsavedDraftProfile = (id: string): boolean =>
    !savedConfig.value.profiles.some((p) => p.id === id);

  /**
   * 仅从内存草稿列表移除一个尚未落盘的预设，并把选中态平滑落到相邻预设。
   * 用于根治「新建未保存预设点击删除毫无反应」的问题。
   */
  const removeUnsavedDraftProfile = (targetId: string) => {
    const draftIndex = draftConfig.value.profiles.findIndex((p) => p.id === targetId);
    if (draftIndex === -1 || draftConfig.value.profiles.length <= 1) {
      deleteConfirm.value = null;
      return;
    }
    draftConfig.value.profiles.splice(draftIndex, 1);
    const fallbackIndex = Math.min(draftIndex, draftConfig.value.profiles.length - 1);
    const fallbackId = draftConfig.value.profiles[fallbackIndex]?.id ?? draftConfig.value.profiles[0].id;
    if (selectedProfileId.value === targetId) {
      selectedProfileId.value = fallbackId;
    }
    ensureValidSelection(draftConfig.value, selectedProfileId.value);
    deleteConfirm.value = null;
    setSuccessStatus(t("settings.profiles.deleteSuccess"));
  };

  const requestDeleteProfile = (id: string) => {
    if (draftConfig.value.profiles.length <= 1) return;
    const profile = draftConfig.value.profiles.find((p) => p.id === id);
    if (!profile) return;

    // 尚未保存且未填写 API Key 的新建草稿（例如刚点“+”新建或仅点开厂商模板预览）：
    // 无持久化数据可损毁，直接从列表移除，避免弹窗确认却删不掉或多余打扰
    if (isUnsavedDraftProfile(id) && !hasMeaningfulDraftValue(profile.config.apiKey)) {
      resetStatus();
      removeUnsavedDraftProfile(id);
      return;
    }

    deleteConfirm.value = {
      id,
      title: t("settings.profiles.deleteTitle"),
      message: t("settings.profiles.deleteMessage", { name: profile.name }),
      warning: t("settings.profiles.deleteWarning"),
    };
  };

  const confirmDeleteProfile = async () => {
    if (!deleteConfirm.value || actionLoading.value) return;

    const targetId = deleteConfirm.value.id;
    // 未落盘草稿（如已填 API Key 或刚复制但未点击保存的预设）直接从草稿移除，无需写磁盘
    if (isUnsavedDraftProfile(targetId)) {
      resetStatus();
      removeUnsavedDraftProfile(targetId);
      return;
    }

    actionLoading.value = true;
    resetStatus();
    try {
      const nextConfig = cloneConfig(savedConfig.value);
      const index = nextConfig.profiles.findIndex((p) => p.id === targetId);
      if (index === -1) {
        removeUnsavedDraftProfile(targetId);
        return;
      }

      nextConfig.profiles.splice(index, 1);
      if (nextConfig.profiles.length === 0) {
        throw new Error(t("settings.validation.keepOneProfile"));
      }

      const fallbackId = nextConfig.profiles[0].id;
      if (nextConfig.activeProfileId === targetId) {
        nextConfig.activeProfileId = fallbackId;
        // 当前激活预设被删除时，一并清空旧模型的思考强度与最大上下文覆盖，避免串味
        nextConfig.activeThinkingEffort = null;
        nextConfig.activeContextWindow = null;
      }

      const nextSelectedId =
        selectedProfileId.value === targetId ? fallbackId : selectedProfileId.value;
      ensureValidSelection(nextConfig, nextSelectedId);
      await saveConfig(nextConfig);
      syncConfigs(nextConfig, nextSelectedId);
      deleteConfirm.value = null;
      setSuccessStatus(t("settings.profiles.deleteSuccess"));
    } catch (e) {
      console.error("删除配置预设失败:", e);
      setErrorStatus(t("settings.status.deleteError", { error: extractCommandErrorMessage(e) }));
    } finally {
      actionLoading.value = false;
    }
  };

  const hasNewProfileContent = (profile: ModelProfile): boolean => {
    const blank = createBlankProfile(profile.id);
    if (profile.name.trim() && profile.name.trim() !== blank.name) return true;
    if (profile.config.apiFormat !== blank.config.apiFormat) return true;

    const contentKeys: Array<keyof AgentConfig> = [
      "apiKey",
      "baseUrl",
      "mainModel",
      "utilityModel",
      "temperature",
      "topP",
      "topK",
      "maxTokens",
    ];
    return contentKeys.some((key) => hasMeaningfulDraftValue(profile.config[key]));
  };

  /**
   * 判断新建且未落盘的预设是否已经填写完整、满足后端 `validate_config` 落盘条件。
   * 避免从厂商模板一键新建但尚未填 API Key 时，直接关闭设置窗被后端校验拦截卡死。
   */
  const isAutoPersistableNewProfile = (profile: ModelProfile): boolean => {
    if (!hasNewProfileContent(profile)) return false;
    return (
      hasMeaningfulDraftValue(profile.name) &&
      hasMeaningfulDraftValue(profile.config.apiKey) &&
      hasMeaningfulDraftValue(profile.config.baseUrl) &&
      hasMeaningfulDraftValue(profile.config.mainModel) &&
      hasMeaningfulDraftValue(profile.config.utilityModel)
    );
  };

  const persistFilledNewProfilesBeforeClose = async () => {
    const savedIds = new Set(savedConfig.value.profiles.map((profile) => profile.id));
    const filledNewProfiles = draftConfig.value.profiles.filter(
      (profile) => !savedIds.has(profile.id) && isAutoPersistableNewProfile(profile),
    );
    if (filledNewProfiles.length === 0) return;

    await probeModelLifecycles(
      filledNewProfiles.flatMap((p) => [p.config.mainModel ?? "", p.config.utilityModel ?? ""]),
    );
    const hits = retiredHitsIn(filledNewProfiles);
    if (hits.length > 0) {
      throw new Error(retiredBlockMessage(hits[0]));
    }

    const nextConfig = cloneConfig(savedConfig.value);
    nextConfig.profiles.push(...filledNewProfiles.map((profile) => cloneConfig(profile)));
    ensureValidSelection(nextConfig, selectedProfileId.value);
    const normalized = normalizeProfileConfig(nextConfig);

    await saveConfig(normalized);
    syncConfigs(normalized, selectedProfileId.value);
  };

  const close = async () => {
    if (isSaving.value || actionLoading.value) return;
    try {
      await persistFilledNewProfilesBeforeClose();
    } catch (e) {
      console.error("保存已填写的新预设失败:", e);
      setErrorStatus(t("settings.status.filledProfileSaveError", { error: extractCommandErrorMessage(e) }));
      return;
    }

    draftConfig.value = cloneConfig(savedConfig.value);
    ensureValidSelection(draftConfig.value, selectedProfileId.value);
    deleteConfirm.value = null;
    resetStatus();
    onClose();
  };

  const save = async () => {
    if (!draftConfig.value.profiles || draftConfig.value.profiles.length === 0) return;
    ensureValidSelection(draftConfig.value, selectedProfileId.value);

    for (const p of draftConfig.value.profiles) {
      if (!p.name || !p.name.trim()) {
        setErrorStatus(t("settings.validation.nameRequired"));
        return;
      }
      if (!p.config.baseUrl || !p.config.baseUrl.trim()) {
        setErrorStatus(t("settings.validation.baseUrlRequired", { name: p.name }));
        return;
      }
      if (!p.config.mainModel || !p.config.mainModel.trim()) {
        setErrorStatus(t("settings.validation.mainModelRequired", { name: p.name }));
        return;
      }
      if (!p.config.utilityModel || !p.config.utilityModel.trim()) {
        setErrorStatus(t("settings.validation.utilityModelRequired", { name: p.name }));
        return;
      }
    }

    await probeModelLifecycles(draftModelIds.value);
    if (retiredBlockers.value.length > 0) {
      setErrorStatus(retiredBlockMessage(retiredBlockers.value[0]));
      return;
    }

    isSaving.value = true;
    resetStatus();
    try {
      const nextConfig = normalizeProfileConfig(cloneConfig(draftConfig.value));
      ensureValidSelection(nextConfig, selectedProfileId.value);
      await saveConfig(nextConfig);
      syncConfigs(nextConfig, selectedProfileId.value);
      setSuccessStatus(t("settings.status.saveSuccess"));
      setTimeout(() => {
        void close();
      }, 800);
    } catch (e) {
      setErrorStatus(t("settings.status.saveError", { error: extractCommandErrorMessage(e) }));
    } finally {
      isSaving.value = false;
    }
  };

  return {
    savedConfig,
    draftConfig,
    selectedProfileId,
    showAdvanced,
    showApiKey,
    showPresetPicker,
    providerPresets,
    modelRegistry,
    isSaving,
    actionLoading,
    statusMsg,
    isError,
    isSuccess,
    deleteConfirm,
    editingProfile,
    matchedProviderPreset,
    matchedEndpointNote,
    mainModelCaps,
    samplingParamsSupported,
    thinkingEffortOptions,
    maxTokenOptions,
    formatTokenCompact,
    retiredBlockers,
    retiredBlockLines,
    editingMainStatus,
    editingUtilityStatus,
    dragIndex,
    dragOverIndex,
    dragOffsetY,
    dragMoved,
    isSorting,
    statusBadgeClass,
    statusLabel,
    statusHint,
    resetStatus,
    setErrorStatus,
    setSuccessStatus,
    onMainModelInput,
    queryMainModelCapsNow,
    selectProfile,
    openPresetPicker,
    closePresetPicker,
    addProfile,
    addProfileFromPreset,
    applyProviderPreset,
    switchToCustomProvider,
    onApiFormatChange,
    copyProfile,
    onProfilePointerDown,
    getProfileItemStyle,
    requestDeleteProfile,
    confirmDeleteProfile,
    close,
    save,
  };
}
