import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const REPO_ROOT = path.resolve(__dirname, "../../..");
const SRC_ROOT = path.join(REPO_ROOT, "src");
const RUST_SRC_ROOT = path.join(REPO_ROOT, "src-tauri", "src");

function collectFiles(dir: string, exts: string[], out: string[] = []): string[] {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      collectFiles(full, exts, out);
    } else if (exts.some((ext) => entry.name.endsWith(ext))) {
      out.push(full);
    }
  }
  return out;
}

/** 去除单行注释、块注释与 Vue 模板 HTML 注释，保留换行符以便精准定位行号 */
function stripCommentsPreserveLines(source: string): string {
  return source
    .replace(/<!--[\s\S]*?-->/g, (m) => m.replace(/[^\n]/g, " "))
    .replace(/\/\*[\s\S]*?\*\//g, (m) => m.replace(/[^\n]/g, " "))
    .replace(/(^|[^:\\])\/\/[^\n]*/g, (m, prefix: string) => prefix + " ".repeat(m.length - prefix.length));
}

function rel(file: string): string {
  return path.relative(REPO_ROOT, file).replace(/\\/g, "/");
}

function isProductionSource(file: string): boolean {
  const normalized = rel(file);
  if (normalized.includes("/__tests__/")) return false;
  if (normalized.endsWith(".test.ts") || normalized.endsWith(".spec.ts")) return false;
  return true;
}

describe("跨端强类型契约与 API 边界静态守卫", () => {
  it("前端业务代码禁止在 src/api/commands.ts 之外直接调用裸 invoke()", () => {
    const files = collectFiles(SRC_ROOT, [".ts", ".vue"]).filter(
      (file) => isProductionSource(file) && rel(file) !== "src/api/commands.ts",
    );
    const violations: string[] = [];

    for (const file of files) {
      const cleaned = stripCommentsPreserveLines(fs.readFileSync(file, "utf8"));
      const lines = cleaned.split(/\r?\n/);
      lines.forEach((line, idx) => {
        if (/\bimport\s*\{[^}]*\binvoke\b[^}]*\}\s*from\s*["']@tauri-apps\/api\/core["']/.test(line)) {
          violations.push(`${rel(file)}:${idx + 1}: 禁止直接导入 invoke，请改用 src/api`);
        }
        if (/(?<![.\w$])invoke\s*(<[^()]*>)?\s*\(/.test(line)) {
          violations.push(`${rel(file)}:${idx + 1}: 禁止直接调用裸 invoke() -> ${line.trim()}`);
        }
      });
    }

    expect(violations).toEqual([]);
  });

  it("前端业务代码禁止在 src/api/events.ts 之外直接调用业务 listen() 或 Tauri emit()", () => {
    const files = collectFiles(SRC_ROOT, [".ts", ".vue"]).filter(
      (file) => isProductionSource(file) && rel(file) !== "src/api/events.ts",
    );
    const violations: string[] = [];

    for (const file of files) {
      const cleaned = stripCommentsPreserveLines(fs.readFileSync(file, "utf8"));
      const lines = cleaned.split(/\r?\n/);
      lines.forEach((line, idx) => {
        // 禁止从 @tauri-apps/api/event 直接导入 emit（跨窗口业务事件必须走 emitTyped）
        if (/\bimport\s*\{[^}]*\bemit\b[^}]*\}\s*from\s*["']@tauri-apps\/api\/event["']/.test(line)) {
          violations.push(`${rel(file)}:${idx + 1}: 禁止直接导入 Tauri emit，请改用 emitTyped()`);
        }
        // 允许极少数原生 Tauri 窗口生命周期监听：listen(TauriEvent.*) 或 getCurrentWindow().listen(...)
        const hasBareListen = /(?<![.\w$])listen\s*(<[^()]*>)?\s*\(/.test(line);
        if (hasBareListen && !line.includes("listen(TauriEvent.")) {
          violations.push(`${rel(file)}:${idx + 1}: 禁止直接调用业务 listen()，请改用 listenTyped() -> ${line.trim()}`);
        }
      });
    }

    expect(violations).toEqual([]);
  });

  it("CommandMap 必须与后端 lib.rs 注册的全部 Tauri 命令保持 100% 双向一致", () => {
    const libRs = fs.readFileSync(path.join(RUST_SRC_ROOT, "lib.rs"), "utf8");
    const handlerMatch = libRs.match(/tauri::generate_handler!\[([\s\S]*?)\]/);
    expect(handlerMatch, "未在 src-tauri/src/lib.rs 中找到 tauri::generate_handler!").not.toBeNull();

    const rustCommands = new Set(
      (handlerMatch?.[1] ?? "")
        .split(",")
        .map((item) => item.replace(/\/\/[^\n]*/g, "").trim())
        .filter(Boolean)
        .map((item) => item.split("::").pop() ?? item),
    );

    const commandsTs = fs.readFileSync(path.join(SRC_ROOT, "api", "commands.ts"), "utf8");
    const mapMatch = commandsTs.match(/export interface CommandMap \{([\s\S]*?)\n\}/);
    expect(mapMatch, "未在 src/api/commands.ts 中找到 CommandMap").not.toBeNull();

    const tsCommands = new Set<string>();
    for (const match of (mapMatch?.[1] ?? "").matchAll(/^\s{2}([a-z][a-z0-9_]*)\s*:/gm)) {
      tsCommands.add(match[1]);
    }

    const missingInTs = [...rustCommands].filter((cmd) => !tsCommands.has(cmd)).sort();
    const orphanInTs = [...tsCommands].filter((cmd) => !rustCommands.has(cmd)).sort();

    expect(missingInTs, "Rust 已注册但前端 CommandMap 缺失的命令").toEqual([]);
    expect(orphanInTs, "前端 CommandMap 多出但 Rust 未注册的幽灵命令").toEqual([]);
    expect(rustCommands.size).toBeGreaterThanOrEqual(130);
  });

  it("EventMap 必须覆盖后端 Rust 通过 app.emit(...) 广播的全部事件名", () => {
    const rustFiles = collectFiles(RUST_SRC_ROOT, [".rs"]);
    const rustEvents = new Set<string>();

    for (const file of rustFiles) {
      const content = fs.readFileSync(file, "utf8");
      for (const match of content.matchAll(/\.emit\s*\(\s*"([^"]+)"/g)) {
        rustEvents.add(match[1]);
      }
    }

    const eventsTs = fs.readFileSync(path.join(SRC_ROOT, "api", "events.ts"), "utf8");
    const mapMatch = eventsTs.match(/export interface EventMap \{([\s\S]*?)\n\}/);
    expect(mapMatch, "未在 src/api/events.ts 中找到 EventMap").not.toBeNull();

    const tsEvents = new Set<string>();
    for (const match of (mapMatch?.[1] ?? "").matchAll(/^\s{2}"([^"]+)"\s*:/gm)) {
      tsEvents.add(match[1]);
    }

    const missingInTs = [...rustEvents].filter((ev) => !tsEvents.has(ev)).sort();
    expect(missingInTs, "Rust 后端广播但前端 EventMap 缺失的事件").toEqual([]);
    expect(rustEvents.size).toBeGreaterThanOrEqual(35);
  });
});
