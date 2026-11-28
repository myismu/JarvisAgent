import { describe, expect, it } from "vitest";
import type { AgentToolCallView, FileDiffView } from "../../types";
import { collectTurnChangedFiles } from "../turnChangedFiles";

function makeTool(partial: Partial<AgentToolCallView> & { name: string }): AgentToolCallView {
  return {
    id: partial.id ?? "t1",
    loop: 1,
    name: partial.name,
    status: partial.status ?? "completed",
    input: partial.input,
    diffs: partial.diffs,
    logs: [],
    timestamp: 1,
    updatedAt: 1,
  };
}

function makeDiff(path: string, additions: number, deletions: number, kind = "update"): FileDiffView {
  return {
    path,
    kind,
    additions,
    deletions,
    truncated: false,
    hunks: [
      {
        old_start: 9,
        old_lines: deletions,
        new_start: 9,
        new_lines: additions,
        lines: [{ type: "Addition", content: "const x = 1;" }],
      },
    ],
  };
}

describe("collectTurnChangedFiles", () => {
  it("merges multiple edits to the same file and preserves order", () => {
    const tools: AgentToolCallView[] = [
      makeTool({
        id: "t1",
        name: "EditFile",
        diffs: [makeDiff("E:\\demo\\src\\App.vue", 10, 4)],
      }),
      makeTool({
        id: "t2",
        name: "ReadFile",
      }),
      makeTool({
        id: "t3",
        name: "EditFile",
        diffs: [makeDiff("e:/demo/src/App.vue", 5, 2)],
      }),
      makeTool({
        id: "t4",
        name: "WriteFile",
        diffs: [makeDiff("E:\\demo\\src\\New.ts", 20, 0, "create")],
      }),
    ];

    const files = collectTurnChangedFiles(tools);
    expect(files).toHaveLength(2);
    expect(files[0].fileName).toBe("App.vue");
    expect(files[0].additions).toBe(15);
    expect(files[0].deletions).toBe(6);
    expect(files[0].diffs).toHaveLength(2);
    expect(files[0].isExact).toBe(true);
    expect(files[1].fileName).toBe("New.ts");
    expect(files[1].kind).toBe("create");
  });

  it("ignores failed tool calls and falls back to tool.input for history turns", () => {
    const tools: AgentToolCallView[] = [
      makeTool({
        id: "t1",
        name: "EditFile",
        status: "error",
        diffs: [makeDiff("src/broken.ts", 1, 1)],
      }),
      makeTool({
        id: "t2",
        name: "EditFile",
        input: JSON.stringify({
          path: "src/history.ts",
          old_text: "a",
          new_text: "b\nc",
        }),
      }),
    ];

    const files = collectTurnChangedFiles(tools);
    expect(files).toHaveLength(1);
    expect(files[0].fileName).toBe("history.ts");
    expect(files[0].additions).toBe(2);
    expect(files[0].deletions).toBe(1);
    expect(files[0].isExact).toBe(false);
  });
});
