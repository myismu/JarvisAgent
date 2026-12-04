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
      if (cmd === "recall_message") {
        return { text: "你好", images: ["data:image/png;base64,RECALLED_IMG"] };
      }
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
    // 前端历史消息 images 为空时，自动兜底使用后端撤回还原的权威图片列表重发
    expect(sendSpy).toHaveBeenCalledWith("你好，帮我查一下 LspManager", undefined, [
      "data:image/png;base64,RECALLED_IMG",
    ]);
  });

  it("普通撤回首条带图片的项目消息清空会话后，恢复 pendingProjectId 并完整回填文字与图片", async () => {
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
        return { text: "你好", images: ["data:image/jpeg;base64,SHOT_1"] };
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
    expect(chat.recalledDraft).toEqual({
      text: "你好",
      images: ["data:image/jpeg;base64,SHOT_1"],
    });
    expect(rollback.rollbackError.value).toBe("");
    expect(rollback.rollbackConfirm.value).toBeNull();
    expect(reloadSpy).not.toHaveBeenCalled();
  });

  it("原地编辑显式删光所有图片时，不因后端返回旧图而复活图片", async () => {
    const session = useSessionStore();
    const chat = useChatStore();
    session.activeSessionId = "s-proj-3";

    vi.spyOn(chat, "reloadSessionView").mockResolvedValue();
    const sendSpy = vi.spyOn(chat, "sendToJarvis").mockResolvedValue(undefined);
    vi.spyOn(chat, "triggerRender").mockImplementation(() => {});

    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "recall_message") {
        return { text: "这是谁", images: ["data:image/png;base64,OLD_IMG"] };
      }
      return null;
    });

    const rollback = useChatRollback();
    const onDone = vi.fn();
    const ok = await rollback.submitEditedMessage(
      {
        id: "u2",
        role: "user",
        messageId: "mid-2",
        rollbackMode: "session",
        rollbackCheckpointId: "",
        images: ["data:image/png;base64,OLD_IMG"],
      },
      "改成纯文字问题",
      [],
      onDone,
    );

    expect(ok).toBe(true);
    expect(onDone).toHaveBeenCalledTimes(1);
    expect(sendSpy).toHaveBeenCalledWith("改成纯文字问题", undefined, undefined);
  });

  it("原地编辑增删图片后，重发携带编辑后的最新图片列表", async () => {
    const session = useSessionStore();
    const chat = useChatStore();
    session.activeSessionId = "s-proj-4";

    vi.spyOn(chat, "reloadSessionView").mockResolvedValue();
    const sendSpy = vi.spyOn(chat, "sendToJarvis").mockResolvedValue(undefined);
    vi.spyOn(chat, "triggerRender").mockImplementation(() => {});

    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "recall_message") {
        return {
          text: "这是谁",
          images: ["data:image/png;base64,OLD_1", "data:image/png;base64,OLD_2"],
        };
      }
      return null;
    });

    const rollback = useChatRollback();
    const ok = await rollback.submitEditedMessage(
      {
        id: "u3",
        role: "user",
        messageId: "mid-3",
        rollbackMode: "session",
        rollbackCheckpointId: "",
        images: ["data:image/png;base64,OLD_1", "data:image/png;base64,OLD_2"],
      },
      "这是谁",
      ["data:image/png;base64,OLD_2", "data:image/png;base64,NEW_3"],
    );

    expect(ok).toBe(true);
    expect(sendSpy).toHaveBeenCalledWith("这是谁", undefined, [
      "data:image/png;base64,OLD_2",
      "data:image/png;base64,NEW_3",
    ]);
  });

  it("关联代码变动的编辑重发遇 restoreWarnings 时，按用户修改后的图片回填草稿", async () => {
    const session = useSessionStore();
    const chat = useChatStore();
    session.activeSessionId = "s-proj-5";

    vi.spyOn(chat, "reloadSessionView").mockResolvedValue();
    const sendSpy = vi.spyOn(chat, "sendToJarvis").mockResolvedValue(undefined);
    vi.spyOn(chat, "triggerRender").mockImplementation(() => {});

    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "preview_rollback_to_checkpoint_with_recall") {
        return {
          targetCheckpointId: "cp-1",
          checkpointLabel: "第 1 轮",
          files: [{ path: "src/app.ts", operation: "update", linesAdded: 2, linesRemoved: 1 }],
          initialState: false,
          roundNumber: 1,
          affectedRounds: 1,
        };
      }
      if (cmd === "rollback_to_checkpoint_with_recall") {
        return {
          recalledText: "原消息",
          recalledImages: ["data:image/png;base64,OLD_1"],
          restoreWarnings: ["文件 src/app.ts 已被外部修改"],
        };
      }
      return null;
    });

    const rollback = useChatRollback();
    const submitted = await rollback.submitEditedMessage(
      {
        id: "u4",
        role: "user",
        messageId: "mid-4",
        rollbackMode: "both",
        rollbackCheckpointId: "cp-1",
        images: ["data:image/png;base64,OLD_1"],
      },
      "更新后的提示词",
      ["data:image/png;base64,NEW_ADDED"],
    );

    expect(submitted).toBe(false);
    expect(rollback.editResendConfirm.value?.images).toEqual(["data:image/png;base64,NEW_ADDED"]);
    expect(rollback.editResendConfirm.value?.hasExplicitImages).toBe(true);

    await rollback.confirmEditResend("both");

    expect(sendSpy).not.toHaveBeenCalled();
    expect(chat.recalledDraft).toEqual({
      text: "更新后的提示词",
      images: ["data:image/png;base64,NEW_ADDED"],
    });
  });
});
