import { describe, it, expect, beforeEach, vi } from "vitest";
import { createPinia, setActivePinia } from "pinia";

const invokeMock = vi.fn();

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));

vi.mock("vue-i18n", async (importOriginal) => {
  const actual = await importOriginal<typeof import("vue-i18n")>();
  return {
    ...actual,
    useI18n: () => ({ t: (key: string) => key }),
  };
});

import { useChatRollback } from "../useChatRollback";
import { useSessionStore } from "../../../stores/session";
import { useChatStore } from "../../../stores/chat";

describe("useChatRollback", () => {
  beforeEach(() => {
    setActivePinia(createPinia());
    invokeMock.mockReset();
  });

  it("原地修改首条消息重发时传 keepEmptySession: true，原地保留原项目会话并在同会话内重发", async () => {
    const session = useSessionStore();
    const chat = useChatStore();
    session.activeSessionId = "s-proj-1";
    session.workingDirectory = "E:\\demo\\JarvisAgent";

    const reloadSpy = vi.spyOn(chat, "reloadSessionView").mockResolvedValue();
    const sendSpy = vi.spyOn(chat, "sendToJarvis").mockResolvedValue(undefined);
    vi.spyOn(chat, "triggerRender").mockImplementation(() => {});

    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "recall_message") return "你好";
      if (cmd === "list_plan_documents") return [];
      return null;
    });

    const rollback = useChatRollback();
    const ok = await rollback.submitEditedMessage(
      {
        id: "u1",
        role: "user",
        messageId: "mid-1",
        rollbackMode: "session",
        rollbackCheckpointId: "",
        images: [],
      },
      "你好，帮我查一下 LspManager",
    );

    expect(ok).toBe(true);
    expect(invokeMock).toHaveBeenCalledWith("recall_message", {
      sessionId: "s-proj-1",
      messageId: "mid-1",
      keepEmptySession: true,
    });
    expect(session.activeSessionId).toBe("s-proj-1");
    expect(session.workingDirectory).toBe("E:\\demo\\JarvisAgent");
    expect(reloadSpy).toHaveBeenCalledWith("s-proj-1", "rollback");
    expect(sendSpy).toHaveBeenCalledWith("你好，帮我查一下 LspManager", undefined, undefined);
  });

  it("普通撤回首条项目消息清空会话后，恢复 pendingProjectId 并跳过已删会话重载", async () => {
    const session = useSessionStore();
    const chat = useChatStore();
    session.activeSessionId = "s-proj-2";
    session.workingDirectory = "E:\\demo\\JarvisAgent";

    const reloadSpy = vi.spyOn(chat, "reloadSessionView").mockResolvedValue();
    vi.spyOn(chat, "triggerRender").mockImplementation(() => {});

    let metaCalls = 0;
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "get_session_meta") {
        metaCalls += 1;
        if (metaCalls === 1) {
          return {
            id: "s-proj-2",
            title: "你好",
            projectId: "proj-jarvis",
            workingDirectory: "E:\\demo\\JarvisAgent",
          };
        }
        // 撤回后空会话已被后端归档删除
        throw new Error("会话不存在");
      }
      if (cmd === "recall_message") {
        session.activeSessionId = null;
        session.workingDirectory = null;
        return "你好";
      }
      return null;
    });

    const rollback = useChatRollback();
    rollback.rollbackConfirm.value = {
      mode: "session",
      snapshotId: "",
      fallbackSnapshotId: "",
      messageId: "mid-1",
      title: "confirm",
      message: "confirm",
      files: [],
    };

    await rollback.confirmRollback();

    expect(invokeMock).toHaveBeenCalledWith("recall_message", {
      sessionId: "s-proj-2",
      messageId: "mid-1",
      keepEmptySession: false,
    });
    expect(session.pendingProjectId).toBe("proj-jarvis");
    expect(chat.rollbackRecalledMessage).toBe("你好");
    expect(rollback.rollbackError.value).toBe("");
    expect(rollback.rollbackConfirm.value).toBeNull();
    expect(reloadSpy).not.toHaveBeenCalled();
  });
});
