/**
 * # ansi.test.ts — 终端 ANSI 解析器单元测试
 */
import { describe, expect, it } from "vitest";
import { parseAnsiSegments, stripAnsi } from "../ansi";

describe("ansi 终端输出解析", () => {
  it("准确解析 Vitest 风格的绿勾与弱化灰片段，零控制符残留", () => {
    const sample = "\x1b[32m✓\x1b[39m src/App.test.ts \x1b[2m(2 tests)\x1b[22m";
    const segments = parseAnsiSegments(sample);

    expect(segments).toEqual([
      { text: "✓", color: "green" },
      { text: " src/App.test.ts " },
      { text: "(2 tests)", dim: true },
    ]);
  });

  it("支持复合样式（加粗+颜色）、重置码并剥离光标/清行控制序列", () => {
    const sample = "\x1b[?25l\x1b[1;31mERROR\x1b[0m \x1b[90mdetail\x1b[39m\x1b[2K";
    const segments = parseAnsiSegments(sample);

    expect(segments).toEqual([
      { text: "ERROR", color: "red", bold: true },
      { text: " " },
      { text: "detail", color: "gray" },
    ]);
  });

  it("stripAnsi 彻底移除全部控制序列用于纯文本复制", () => {
    const sample = "\x1b[32m✓\x1b[39m \x1b[1mAll passed\x1b[0m\r\nline2";
    expect(stripAnsi(sample)).toBe("✓ All passed\nline2");
  });
});
