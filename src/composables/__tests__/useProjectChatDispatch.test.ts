// @vitest-environment happy-dom
/**
 * composables/useProjectChatDispatch.ts 单元测试
 *
 * 覆盖核心场景：
 * 1. 当前停留在已有历史会话时，派发任务自动切换到同项目下的空白新会话（绑定 pendingProjectId、保留 workingDirectory）并写入草稿切回聊天页；
 * 2. 当前已经位于同项目的空白待发送新会话时，直接填入草稿不重复清理与调用后端；
 * 3. Windows 反斜杠/大小写路径归一化匹配准确。
 */
import { beforeEach, describe, expect, it, vi } from "vitest";
import { createPinia, setActivePinia } from "pinia";
import { invoke } from "@tauri-apps/api/core";
import { emit } from "@tauri-apps/api/event";
import { useAppViewStore } from "../../stores/appView";
import { useSessionStore } from "../../stores/session";
import { normalizeDirPath, useProjectChatDispatch } from "../useProjectChatDispatch";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(),
  emit: vi.fn(),
}));

const mockedInvoke = vi.mocked(invoke);
const mockedEmit = vi.mocked(emit);

describe("useProjectChatDispatch", () => {
  beforeEach(() => {
    setActivePinia(createPinia());
    mockedInvoke.mockReset();
    mockedEmit.mockReset();
    mockedEmit.mockResolvedValue(undefined);
  });

  it("normalizeDirPath 兼容 Windows 路径分隔符、尾随斜杠与大小写", () => {
    expect(normalizeDirPath("C:\\Users\\Demo\\Test\\")).toBe("c:/users/demo/test");
    expect(normalizeDirPath("  c:/users/demo/test  ")).toBe("c:/users/demo/test");
    expect(normalizeDirPath(null)).toBe("");
  });

  it("当前处于旧会话时，自动为该项目开启干净新会话并填入草稿切回对话页", async () => {
    const session = useSessionStore();
    const appView = useAppViewStore();
    appView.showGit();

    session.activeSessionId = "old-session-1";
    session.workingDirectory = "C:\\Users\\Demo\\GitHubdemo\\test";
    session.replaceSessionMessages("old-session-1", [
      { id: "m1", role: "user", content: "无关旧消息" },
    ]);

    mockedInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === "list_projects") {
        return [
          {
            id: "proj-test",
            name: "test",
            path: "C:/Users/Demo/GitHubdemo/test",
            createdAt: 1700000000,
            updatedAt: 1700000000,
          },
        ];
      }
      if (cmd === "clear_active_session_id") return undefined;
      if (cmd === "get_config") {
        return {
          globalProfileId: "prof-global",
          activeProfileId: "prof-old",
        };
      }
      if (cmd === "save_config_cmd") return undefined;
      return null;
    });

    const { dispatchPromptToNewProjectChat } = useProjectChatDispatch();
    await dispatchPromptToNewProjectChat(
      "请帮我修复 PR #1 的末尾换行问题",
      "C:\\Users\\Demo\\GitHubdemo\\test",
    );

    expect(session.activeSessionId).toBeNull();
    expect(session.pendingProjectId).toBe("proj-test");
    expect(session.workingDirectory).toBe("C:/Users/Demo/GitHubdemo/test");
    expect(session.inputDraft).toBe("请帮我修复 PR #1 的末尾换行问题");
    expect(appView.isChatView).toBe(true);
    expect(mockedInvoke).toHaveBeenCalledWith("clear_active_session_id");
    expect(mockedInvoke).toHaveBeenCalledWith("save_config_cmd", {
      newConfig: {
        globalProfileId: "prof-global",
        activeProfileId: "prof-global",
      },
    });
  });

  it("已处于同项目的空白待发送新会话时，直接写入草稿而不重复重置", async () => {
    const session = useSessionStore();
    const appView = useAppViewStore();
    appView.showGit();

    session.activeSessionId = null;
    session.pendingProjectId = "proj-test";
    session.workingDirectory = "C:/Users/Demo/GitHubdemo/test";

    const { dispatchPromptToNewProjectChat } = useProjectChatDispatch();
    await dispatchPromptToNewProjectChat("新任务草稿", "C:\\Users\\Demo\\GitHubdemo\\test\\");

    expect(mockedInvoke).not.toHaveBeenCalled();
    expect(session.activeSessionId).toBeNull();
    expect(session.pendingProjectId).toBe("proj-test");
    expect(session.inputDraft).toBe("新任务草稿");
    expect(appView.isChatView).toBe(true);
  });
});
