import { describe, expect, it } from "vitest";
import type { AgentToolCallView } from "../../types";
import { buildFallbackDiffsFromTool, inferLangFromPath } from "../diffFallback";

function makeTool(name: string, input: Record<string, unknown>): AgentToolCallView {
  return {
    id: "tool_1",
    loop: 1,
    name,
    status: "completed",
    input: JSON.stringify(input),
    logs: [],
    timestamp: Date.now(),
    updatedAt: Date.now(),
  };
}

describe("diffFallback", () => {
  it("infers language from file path", () => {
    expect(inferLangFromPath("src/App.vue")).toBe("vue");
    expect(inferLangFromPath("src-tauri\\src\\main.rs")).toBe("rs");
    expect(inferLangFromPath("Dockerfile")).toBe("dockerfile");
    expect(inferLangFromPath("README")).toBe("");
  });

  it("builds diff from EditFile input with LCS alignment", () => {
    const tool = makeTool("EditFile", {
      path: "src/foo.ts",
      old_text: "const a = 1;\nconst b = 2;",
      new_text: "const a = 1;\nconst b = 3;\nconst c = 4;",
    });
    const diffs = buildFallbackDiffsFromTool(tool);
    expect(diffs).toHaveLength(1);
    expect(diffs[0].path).toBe("src/foo.ts");
    expect(diffs[0].kind).toBe("update");
    expect(diffs[0].additions).toBe(2);
    expect(diffs[0].deletions).toBe(1);
    expect(diffs[0].hunks[0].lines.map((l) => l.type)).toEqual([
      "Context",
      "Deletion",
      "Addition",
      "Addition",
    ]);
  });

  it("parses ApplyPatch unified diff with exact line numbers", () => {
    const patch = [
      "--- a/src/demo.rs",
      "+++ b/src/demo.rs",
      "@@ -10,3 +10,4 @@",
      " fn main() {",
      "-    old();",
      "+    new_a();",
      "+    new_b();",
      " }",
    ].join("\n");
    const tool = makeTool("ApplyPatch", { patch });
    const diffs = buildFallbackDiffsFromTool(tool);
    expect(diffs).toHaveLength(1);
    expect(diffs[0].path).toBe("src/demo.rs");
    expect(diffs[0].additions).toBe(2);
    expect(diffs[0].deletions).toBe(1);
    expect(diffs[0].hunks[0].old_start).toBe(9);
    expect(diffs[0].hunks[0].new_start).toBe(9);
  });

  it("builds diff from WriteFile input", () => {
    const tool = makeTool("WriteFile", {
      path: "hello.txt",
      content: "line1\nline2",
    });
    const diffs = buildFallbackDiffsFromTool(tool);
    expect(diffs).toHaveLength(1);
    expect(diffs[0].kind).toBe("create");
    expect(diffs[0].additions).toBe(2);
    expect(diffs[0].deletions).toBe(0);
  });

  it("unwraps ExecuteTool proxy for notebook_edit", () => {
    const tool = makeTool("ExecuteTool", {
      name: "notebook_edit",
      args: {
        notebook_path: "analysis.ipynb",
        edit_mode: "replace",
        new_source: "import pandas as pd\ndf.head()",
      },
    });
    const diffs = buildFallbackDiffsFromTool(tool);
    expect(diffs).toHaveLength(1);
    expect(diffs[0].path).toBe("analysis.ipynb");
    expect(diffs[0].additions).toBe(2);
  });
});
