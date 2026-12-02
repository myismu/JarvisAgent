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
});
