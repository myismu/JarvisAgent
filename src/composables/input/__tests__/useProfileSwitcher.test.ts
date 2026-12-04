// @vitest-environment happy-dom
/**
 * composables/input/useProfileSwitcher.ts 单元测试
 *
 * 重点覆盖取消全局默认预设后的三元组沿用逻辑：
 * 1. 从已有对话切到新建对话（activeSessionId -> null）时，直接沿用上个对话的模型预设、思考强度与最大上下文；
 * 2. 在无会话态下调整思考强度与最大上下文，直接落盘到 AppConfig；
 * 3. 手动切换到新模型预设时，兼容的档位自动保留，不兼容的档位自动重置为 null 防止串味。
 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { defineComponent, h, nextTick } from "vue";
import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { invoke } from "@tauri-apps/api/core";
import { useProfileSwitcher } from "../useProfileSwitcher";
import { useSessionStore } from "../../../stores/session";
import { createTestPlugins } from "../../../test-utils/componentTestHelper";
import type { AppConfig, ModelCapabilities } from "../../../types";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn().mockResolvedValue(() => {}),
  emit: vi.fn().mockResolvedValue(undefined),
}));

const mockedInvoke = vi.mocked(invoke);

const MODEL_CAPS: Record<string, ModelCapabilities> = {
  "claude-sonnet-4-6": {
    thinking: true,
    thinkingForced: false,
    vision: true,
    streaming: true,
    temperature: true,
    notes: "",
    status: "active",
    maxTokens: 64000,
    maxContextTokens: 1_000_000,
    contextWindowTiers: [200_000, 1_000_000],
    thinkingEffortValues: ["low", "medium", "high", "max"],
  },
  "deepseek-chat": {
    thinking: true,
    thinkingForced: false,
    vision: false,
    streaming: true,
    temperature: true,
    notes: "",
    status: "active",
    maxTokens: 32000,
    maxContextTokens: 128_000,
    contextWindowTiers: [],
    thinkingEffortValues: ["low", "medium", "high"],
  },
};

function createConfig(overrides: Partial<AppConfig> = {}): AppConfig {
  return {
    activeProfileId: "p-claude",
    activeThinkingEffort: "max",
    activeContextWindow: 200_000,
    profiles: [
      {
        id: "p-claude",
        name: "Claude 4.6",
        config: {
          apiFormat: "anthropic",
          apiKey: "sk-claude",
          baseUrl: "https://api.anthropic.com",
          mainModel: "claude-sonnet-4-6",
          utilityModel: "claude-sonnet-4-6",
          reflectionMode: "smart",
          balanceQueryEnabled: true,
        },
      },
      {
        id: "p-deepseek",
        name: "DeepSeek",
        config: {
          apiFormat: "openai",
          apiKey: "sk-ds",
          baseUrl: "https://api.deepseek.com",
          mainModel: "deepseek-chat",
          utilityModel: "deepseek-chat",
          reflectionMode: "smart",
          balanceQueryEnabled: true,
        },
      },
    ],
    ...overrides,
  };
}

describe("useProfileSwitcher 三元组沿用与跨模型校验", () => {
  const wrappers: VueWrapper[] = [];

  beforeEach(() => {
    mockedInvoke.mockReset();
  });

  afterEach(() => {
    while (wrappers.length > 0) {
      wrappers.pop()?.unmount();
    }
  });

  const mountSwitcher = async (initialConfig: AppConfig, activeSessionId: string | null = null) => {
    let persistedConfig: AppConfig = JSON.parse(JSON.stringify(initialConfig));
    const sessionOverrides = {
      contextWindow: initialConfig.activeContextWindow ?? null,
      thinkingEffort: initialConfig.activeThinkingEffort ?? null,
    };

    mockedInvoke.mockImplementation(async (cmd: string, rawArgs?: unknown) => {
      const args = (rawArgs && typeof rawArgs === "object" && !Array.isArray(rawArgs)
        ? rawArgs
        : undefined) as Record<string, unknown> | undefined;
      if (cmd === "get_config") return JSON.parse(JSON.stringify(persistedConfig));
      if (cmd === "save_config_cmd") {
        persistedConfig = JSON.parse(JSON.stringify(args?.newConfig));
        return null;
      }
      if (cmd === "get_model_capabilities") {
        return MODEL_CAPS[String(args?.modelId ?? "")] ?? null;
      }
      if (cmd === "get_active_session_id") return activeSessionId;
      if (cmd === "get_session_context_window") return sessionOverrides.contextWindow;
      if (cmd === "get_session_thinking_effort") return sessionOverrides.thinkingEffort;
      if (cmd === "set_session_context_window") {
        sessionOverrides.contextWindow = (args?.maxContextTokens as number | null) ?? null;
        persistedConfig.activeContextWindow = sessionOverrides.contextWindow;
        return sessionOverrides.contextWindow;
      }
      if (cmd === "set_session_thinking_effort") {
        sessionOverrides.thinkingEffort = (args?.thinkingEffort as string | null) ?? null;
        persistedConfig.activeThinkingEffort = sessionOverrides.thinkingEffort;
        return sessionOverrides.thinkingEffort;
      }
      if (cmd === "update_session_profile") {
        persistedConfig.activeProfileId = String(args?.profileId ?? persistedConfig.activeProfileId);
        return null;
      }
      if (cmd === "get_pending_thinking_enabled" || cmd === "get_session_thinking") {
        return {
          sessionId: activeSessionId ?? "",
          thinkingEnabled: true,
          resolvedEnabled: true,
          reason: "SessionSetting",
        };
      }
      return null;
    });

    const { plugins } = createTestPlugins();
    let exposed!: ReturnType<typeof useProfileSwitcher>;
    const Harness = defineComponent({
      setup() {
        const session = useSessionStore();
        session.activeSessionId = activeSessionId;
        exposed = useProfileSwitcher();
        return () => h("div");
      },
    });

    const wrapper = mount(Harness, { global: { plugins } });
    wrappers.push(wrapper);
    await exposed.loadConfig();
    await flushPromises();
    await nextTick();
    return {
      switcher: exposed,
      session: useSessionStore(),
      getPersistedConfig: () => persistedConfig,
    };
  };

  it("从已有对话点新建对话后，自动沿用上个对话的模型预设、思考强度与最大上下文", async () => {
    const { switcher, session } = await mountSwitcher(createConfig(), "sess-1");

    // 先在已有会话中调整思考强度与最大上下文
    await switcher.selectThinkingEffort("high");
    await switcher.selectContextWindow(200_000);
    await flushPromises();

    // 模拟点击“新建对话”回到无会话态
    session.activeSessionId = null;
    await flushPromises();
    await nextTick();

    expect(switcher.appConfig.value?.activeProfileId).toBe("p-claude");
    expect(switcher.activeThinkingEffortValue.value).toBe("high");
    expect(switcher.activeContextWindowOptionValue.value).toBe(200_000);
  });

  it("在无会话态下修改思考强度与最大上下文，直接持久化到 AppConfig", async () => {
    const { switcher, getPersistedConfig } = await mountSwitcher(
      createConfig({ activeThinkingEffort: null, activeContextWindow: null }),
      null,
    );

    await switcher.selectThinkingEffort("medium");
    await switcher.selectContextWindow(200_000);
    await flushPromises();

    expect(getPersistedConfig().activeThinkingEffort).toBe("medium");
    expect(getPersistedConfig().activeContextWindow).toBe(200_000);
    expect(switcher.activeThinkingEffortValue.value).toBe("medium");
    expect(switcher.activeContextWindowOptionValue.value).toBe(200_000);
  });

  it("切换到新模型预设时，不兼容旧模型的档位自动重置为 null，兼容档位保留", async () => {
    const { switcher, getPersistedConfig } = await mountSwitcher(
      createConfig({ activeThinkingEffort: "max", activeContextWindow: 200_000 }),
      null,
    );

    // DeepSeek 不支持 200K 分档，也不支持 max 思考强度，切过去后应自动归 null
    await switcher.switchProfile("p-deepseek");
    await flushPromises();

    expect(getPersistedConfig().activeProfileId).toBe("p-deepseek");
    expect(getPersistedConfig().activeThinkingEffort).toBeNull();
    expect(getPersistedConfig().activeContextWindow).toBeNull();

    // 在 DeepSeek 选择 high，再切回同样支持 high 的 Claude 4.6，应自然保留 high
    await switcher.selectThinkingEffort("high");
    await switcher.switchProfile("p-claude");
    await flushPromises();

    expect(getPersistedConfig().activeProfileId).toBe("p-claude");
    expect(getPersistedConfig().activeThinkingEffort).toBe("high");
    expect(getPersistedConfig().activeContextWindow).toBeNull();
  });
});
