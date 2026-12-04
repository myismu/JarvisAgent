/**
 * # providerIdentity.ts — 模型厂商身份识别、端点归一化与简称映射工具
 *
 * 为设置页（5×2 厂商宫格、左侧预设列表、厂商选择弹窗）与聊天输入栏（模型下拉菜单）
 * 提供单一事实来源的厂商识别规则，支持通过官方 Base URL 精确匹配与模型 ID 前缀兜底，
 * 确保即使经过自定义中转网关也能正确展示对应的厂商头像。
 *
 * ## Key Exports
 * - `ProviderBrandId`: 支持头像展示的标准厂商品牌标识枚举类型
 * - `normalizeBaseUrlForMatch()` / `urlMatchesEndpoint()`: Base URL 归一比对工具
 * - `mapRegistryProviderToBrand()`: 注册表 `provider` 字段转标准品牌标识
 * - `resolveProfileBrand()`: 根据预设配置推导归属厂商头像标识
 * - `getProviderShortName()`: 获取适合紧凑宫格卡片展示的厂商短名称
 *
 * ## Dependencies
 * - Internal: `@/types`
 */
import type { ModelProfile, ModelRegistryEntry, ProviderPreset } from "../types";

export type ProviderBrandId =
  | "deepseek"
  | "moonshot"
  | "zhipu"
  | "alibaba"
  | "bytedance"
  | "xiaomi"
  | "minimax"
  | "tencent"
  | "baidu"
  | "anthropic"
  | "openai"
  | "google"
  | "custom";

/** 紧凑 5×2 宫格卡片使用的短品牌名，避免长括号副标题在小格内折行截断 */
const PROVIDER_SHORT_NAMES: Record<Exclude<ProviderBrandId, "custom">, { zh: string; en: string }> = {
  deepseek: { zh: "DeepSeek", en: "DeepSeek" },
  moonshot: { zh: "Kimi", en: "Kimi" },
  zhipu: { zh: "智谱 GLM", en: "Zhipu" },
  alibaba: { zh: "通义千问", en: "Qwen" },
  bytedance: { zh: "豆包", en: "Doubao" },
  xiaomi: { zh: "小米 MiMo", en: "MiMo" },
  minimax: { zh: "MiniMax", en: "MiniMax" },
  tencent: { zh: "腾讯混元", en: "Hunyuan" },
  baidu: { zh: "百度文心", en: "ERNIE" },
  anthropic: { zh: "Claude", en: "Claude" },
  openai: { zh: "OpenAI", en: "OpenAI" },
  google: { zh: "Gemini", en: "Gemini" },
};

/**
 * 将 Base URL 归一为便于比对的基础形态（去首尾空白、去 query、去尾部斜杠及标准协议尾段，小写）。
 * 类似 Java 工具类里的 URL 归一化方法，避免用户多写 `/` 或 `/chat/completions` 导致识别失败。
 */
export function normalizeBaseUrlForMatch(raw: string): string {
  const trimmed = raw.trim().toLowerCase();
  const noQuery = trimmed.split("?")[0].replace(/\/+$/, "");
  return noQuery
    .replace(/\/v1\/chat\/completions$/, "/v1")
    .replace(/\/chat\/completions$/, "")
    .replace(/\/v1\/messages$/, "/v1")
    .replace(/\/messages$/, "");
}

/** 判断用户输入的 URL 是否与某个厂商预设端点的官方 Base URL 等价（兼容是否省略 `/v1`） */
export function urlMatchesEndpoint(inputUrl: string, endpointBaseUrl: string): boolean {
  const a = normalizeBaseUrlForMatch(inputUrl);
  const b = normalizeBaseUrlForMatch(endpointBaseUrl);
  if (!a || !b) return false;
  return a === b || a === `${b}/v1` || `${a}/v1` === b;
}

/** 将 model_registry.json 的 provider 字段映射为统一的品牌图标标识 */
export function mapRegistryProviderToBrand(registryProvider?: string | null): ProviderBrandId {
  switch ((registryProvider ?? "").trim().toLowerCase()) {
    case "deepseek":
      return "deepseek";
    case "moonshot":
    case "kimi":
      return "moonshot";
    case "zhipuai":
    case "zhipu":
      return "zhipu";
    case "alibaba":
    case "qwen":
      return "alibaba";
    case "bytedance":
    case "doubao":
      return "bytedance";
    case "xiaomi":
    case "mimo":
      return "xiaomi";
    case "minimax":
      return "minimax";
    case "tencent":
    case "hunyuan":
      return "tencent";
    case "baidu":
    case "ernie":
      return "baidu";
    case "anthropic":
    case "claude":
      return "anthropic";
    case "openai":
      return "openai";
    case "google":
    case "gemini":
      return "google";
    default:
      return "custom";
  }
}

/** 基于官方域名关键字识别厂商品牌（无需额外 IPC，聊天菜单等轻场景可零延迟识别） */
function inferBrandFromHost(baseUrl: string): ProviderBrandId | null {
  const lower = baseUrl.trim().toLowerCase();
  if (!lower) return null;
  if (lower.includes("deepseek.com")) return "deepseek";
  if (lower.includes("moonshot.cn") || lower.includes("moonshot.ai") || lower.includes("kimi.com")) {
    return "moonshot";
  }
  if (lower.includes("bigmodel.cn") || lower.includes("zhipuai.cn")) return "zhipu";
  if (lower.includes("dashscope") || lower.includes("aliyuncs.com")) return "alibaba";
  if (lower.includes("volces.com") || lower.includes("volcengine.com") || lower.includes("byteplus.com")) {
    return "bytedance";
  }
  if (lower.includes("xiaomimimo.com")) return "xiaomi";
  if (lower.includes("minimaxi.com") || lower.includes("minimax.io") || lower.includes("minimax.chat")) {
    return "minimax";
  }
  if (lower.includes("hunyuan.cloud.tencent.com") || lower.includes("tencentmaas.com")) {
    return "tencent";
  }
  if (lower.includes("baidubce.com") || lower.includes("baiduqianfan")) return "baidu";
  if (lower.includes("api.anthropic.com")) return "anthropic";
  if (lower.includes("api.openai.com")) return "openai";
  if (lower.includes("generativelanguage.googleapis.com")) return "google";
  return null;
}

/** 基于模型 ID 命名规范兜底识别厂商（覆盖经由中转代理访问主流模型的场景） */
function inferBrandFromModelId(modelId: string): ProviderBrandId | null {
  const m = modelId.trim().toLowerCase();
  if (!m) return null;
  if (m.includes("deepseek")) return "deepseek";
  if (m.startsWith("kimi") || m.includes("moonshot")) return "moonshot";
  if (m.startsWith("glm") || m.includes("chatglm")) return "zhipu";
  if (m.startsWith("qwen") || m.startsWith("qwq")) return "alibaba";
  if (m.startsWith("doubao")) return "bytedance";
  if (m.startsWith("mimo")) return "xiaomi";
  if (m.startsWith("minimax") || m.startsWith("abab")) return "minimax";
  if (m.startsWith("hunyuan") || m === "hy3" || m === "hy4" || m.startsWith("hy4-") || m.startsWith("hy-")) {
    return "tencent";
  }
  if (m.startsWith("ernie")) return "baidu";
  if (m.includes("claude")) return "anthropic";
  if (m.startsWith("gpt-") || m.startsWith("gpt4") || /^o[134](-|$)/.test(m)) return "openai";
  if (m.includes("gemini")) return "google";
  return null;
}

/**
 * 推导单个模型配置预设对应的品牌图标标识。
 * 优先级：预设模板端点精确命中 > 域名关键字命中 > 注册表精确归属 > 模型 ID 前缀兜底 > custom。
 */
export function resolveProfileBrand(
  profile: ModelProfile | null | undefined,
  presets?: ProviderPreset[],
  registry?: ModelRegistryEntry[],
): ProviderBrandId {
  if (!profile) return "custom";
  const baseUrl = profile.config.baseUrl?.trim() ?? "";
  const mainModel = profile.config.mainModel?.trim() ?? "";

  if (baseUrl && presets && presets.length > 0) {
    const matched = presets.find((preset) =>
      preset.endpoints.some((ep) => urlMatchesEndpoint(baseUrl, ep.baseUrl)),
    );
    if (matched) return mapRegistryProviderToBrand(matched.registryProvider);
  }

  if (baseUrl) {
    const byHost = inferBrandFromHost(baseUrl);
    if (byHost) return byHost;
  }

  if (mainModel && registry && registry.length > 0) {
    const lower = mainModel.toLowerCase();
    const entry = registry.find((m) => m.id.toLowerCase() === lower);
    if (entry) return mapRegistryProviderToBrand(entry.provider);
  }

  if (mainModel) {
    const byModel = inferBrandFromModelId(mainModel);
    if (byModel) return byModel;
  }

  return "custom";
}

/** 获取适合 5×2 宫格卡片展示的精炼厂商名称 */
export function getProviderShortName(preset: ProviderPreset, isZh: boolean): string {
  const brand = mapRegistryProviderToBrand(preset.registryProvider);
  if (brand !== "custom") {
    return isZh ? PROVIDER_SHORT_NAMES[brand].zh : PROVIDER_SHORT_NAMES[brand].en;
  }
  return isZh ? preset.name : preset.nameEn;
}
