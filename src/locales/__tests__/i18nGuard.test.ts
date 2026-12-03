/**
 * # i18nGuard.test.ts — 双语词条对齐与 vue-i18n 消息编译守卫
 *
 * 防止未转义的 `@`、`{`、`}` 等 vue-i18n 保留语法字符流入生产构建，
 * 导致组件在正式版渲染期抛出 `INVALID_LINKED_FORMAT` / `SyntaxError` 而静默无法弹出。
 */
import { describe, expect, it, vi } from "vitest";
import { createI18n } from "vue-i18n";
import zhCN from "../zh-CN.json";
import enUS from "../en-US.json";
import { listToolDescriptorsForGuard } from "../../utils/toolDisplay";

function collectStringKeys(obj: Record<string, unknown>, prefix = ""): string[] {
  const keys: string[] = [];
  for (const [k, v] of Object.entries(obj)) {
    const path = prefix ? `${prefix}.${k}` : k;
    if (v && typeof v === "object" && !Array.isArray(v)) {
      keys.push(...collectStringKeys(v as Record<string, unknown>, path));
    } else if (typeof v === "string") {
      keys.push(path);
    }
  }
  return keys;
}

describe("i18n 词条编译与双语一致性守卫", () => {
  it("zh-CN 与 en-US 所有词条键完全一一对应", () => {
    const zhKeys = collectStringKeys(zhCN as Record<string, unknown>).sort();
    const enKeys = collectStringKeys(enUS as Record<string, unknown>).sort();
    expect(zhKeys).toEqual(enKeys);
  });

  it("zh-CN 与 en-US 全部词条均可通过 vue-i18n 编译器零报错渲染", () => {
    const failures: string[] = [];
    const errorSpy = vi.spyOn(console, "error").mockImplementation((...args) => {
      failures.push(args.map(String).join(" "));
    });

    try {
      for (const [locale, messages] of [
        ["zh-CN", zhCN],
        ["en-US", enUS],
      ] as const) {
        const instance = createI18n({
          legacy: false,
          locale,
          messages: { [locale]: messages },
          missingWarn: false,
          fallbackWarn: false,
        });
        const keys = collectStringKeys(messages as Record<string, unknown>);
        for (const key of keys) {
          const before = failures.length;
          try {
            const rendered = instance.global.t(key);
            expect(typeof rendered).toBe("string");
          } catch (err) {
            failures.push(`[${locale}] ${key} threw: ${String(err)}`);
          }
          if (failures.length > before) {
            failures[before] = `[${locale}] ${key}: ${failures[before]}`;
          }
        }
      }
    } finally {
      errorSpy.mockRestore();
    }

    expect(failures).toEqual([]);
  });

  it("转义后的占位符词条能正确渲染为含 @ 与大括号的自然文本", () => {
    const instance = createI18n({
      legacy: false,
      locale: "zh-CN",
      messages: { "zh-CN": zhCN, "en-US": enUS },
    });
    expect(instance.global.t("git.identityEmailPlaceholder")).toBe("例如：you@example.com");
    expect(instance.global.t("extensions.mcp.editor.argsPlaceholder")).toContain(
      "@modelcontextprotocol/server-filesystem",
    );
    expect(instance.global.t("extensions.mcp.editor.jsonPlaceholder")).toContain(
      '"mcpServers": {',
    );
  });

  it("代码动态拼接的 tools.actions 与权限/模式枚举键在双语词典中全部存在", () => {
    const zhKeySet = new Set(collectStringKeys(zhCN as Record<string, unknown>));
    const enKeySet = new Set(collectStringKeys(enUS as Record<string, unknown>));
    const missing: string[] = [];

    const checkKey = (key: string) => {
      if (!zhKeySet.has(key)) missing.push(`zh-CN 缺失: ${key}`);
      if (!enKeySet.has(key)) missing.push(`en-US 缺失: ${key}`);
    };

    // 1. 校验所有已登记工具描述符（含 default）的必需基础键与 target 键
    const requiredActionFields = [
      "action",
      "unit",
      "pendingVerb",
      "runningVerb",
      "completedVerb",
      "errorVerb",
      "pendingPhrase",
      "runningPhrase",
      "completedPhrase",
      "errorPhrase",
    ];
    const targetFields = ["pendingTarget", "runningTarget", "completedTarget", "errorTarget"];

    for (const descriptor of listToolDescriptorsForGuard()) {
      for (const field of requiredActionFields) {
        checkKey(`tools.actions.${descriptor.key}.${field}`);
      }
      const requiresTarget =
        descriptor.key === "default" ||
        (descriptor.category === "command" && descriptor.key !== "checkBackgroundCommand");
      if (requiresTarget) {
        for (const field of targetFields) {
          checkKey(`tools.actions.${descriptor.key}.${field}`);
        }
      }
    }

    // 2. 校验 TerminalInput 动态拼接的权限档位与工作模式键
    for (const mode of ["request_approval", "auto_approve", "full_approve", "edit", "plan"]) {
      checkKey(`settings.general.${mode}`);
      checkKey(`settings.general.${mode}DescShort`);
    }

    expect(missing).toEqual([]);
  });
});
