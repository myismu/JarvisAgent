import { describe, expect, it } from "vitest";
import { computeGitGraphLayout } from "../gitGraphLayout";
import type { GitLogCommit } from "../../../types";

function makeCommit(hash: string, parents: string[], isHead = false): GitLogCommit {
  return {
    hash,
    shortHash: hash.slice(0, 7),
    parents,
    authorName: "tester",
    authorTime: 1760000000,
    subject: `commit ${hash}`,
    body: "",
    refs: [],
    isHead,
  };
}

describe("computeGitGraphLayout", () => {
  it("keeps a linear history on lane 0", () => {
    const commits = [
      makeCommit("c3", ["c2"], true),
      makeCommit("c2", ["c1"]),
      makeCommit("c1", []),
    ];
    const layout = computeGitGraphLayout(commits);
    expect(layout.maxLanes).toBe(1);
    expect(layout.rows.map((r) => r.lane)).toEqual([0, 0, 0]);
    expect(layout.rows[0].commit.isHead).toBe(true);
    expect(layout.rows[2].bottomEdges).toHaveLength(0);
  });

  it("allocates a side lane for a merge commit and merges back on common ancestor", () => {
    // c4 合并了 c3(主干) 和 f1(特性分支)，两者共同祖先是 c1
    const commits = [
      makeCommit("c4", ["c3", "f1"], true),
      makeCommit("f1", ["c1"]),
      makeCommit("c3", ["c1"]),
      makeCommit("c1", []),
    ];
    const layout = computeGitGraphLayout(commits);
    expect(layout.maxLanes).toBe(2);
    expect(layout.rows[0].lane).toBe(0);
    // c4 底部应有两条连线：主干 0->0 和分支 0->1
    expect(layout.rows[0].bottomEdges.map((e) => [e.fromLane, e.toLane])).toEqual([
      [0, 0],
      [0, 1],
    ]);
    // f1 在泳道 1，c3 在泳道 0，共同祖先 c1 回到泳道 0
    expect(layout.rows[1].lane).toBe(1);
    expect(layout.rows[2].lane).toBe(0);
    expect(layout.rows[3].lane).toBe(0);
  });
});
