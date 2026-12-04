// @vitest-environment happy-dom
/**
 * TerminalInput.vue 组件测试
 *
 * 重点演示复杂交互组件的测试方法：
 * 1. Mock Tauri 原生模块（@tauri-apps/api/core、event、window），让桌面组件可以在无原生壳子的测试环境里挂载
 * 2. 用 vi.spyOn 拦截 chatStore.sendToJarvis / cancelJarvis，聚焦验证“用户输入 → 发送/停止/草稿切换”行为
 * 3. 使用 flushPromises + nextTick 等待 Vue 响应式更新与异步挂载完成，再做断言
 */
import { afterEach, describe, expect, it, vi } from "vitest";
import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { nextTick } from "vue";
import TerminalInput from "../TerminalInput.vue";
import { useSessionStore } from "../../../stores/session";
import { useChatStore } from "../../../stores/chat";
import { closeImageLightbox, lightboxState } from "../../../composables/useImageLightbox";
import { createTestPlugins } from "../../../test-utils/componentTestHelper";

let mockPermissionSettings: { approvalMode: string; readOnly: boolean } = {
  approvalMode: "request_approval",
  readOnly: false,
};

// ── 1. Mock 打桩：屏蔽 Tauri 桌面原生依赖 ──
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async (cmd: string) => {
    if (cmd === "get_ui_preferences") {
      return {};
    }
    if (cmd === "get_config") {
      return {
        activeProfileId: "p1",
        activeThinkingEffort: null,
        activeContextWindow: null,
        profiles: [
          {
            id: "p1",
            name: "默认预设",
            config: {
              apiKey: "test-key",
              baseUrl: "https://example.com",
              mainModel: "gpt-4o",
              utilityModel: "gpt-4o-mini",
              apiFormat: "openai",
            },
          },
        ],
      };
    }
    if (cmd === "get_session_work_mode") {
      return "edit";
    }
    if (cmd === "get_session_permission_settings") {
      return { ...mockPermissionSettings };
    }
    if (cmd === "get_compacting_status") return false;
    if (cmd === "get_model_capabilities") {
      return { supportsThinking: true, supportsVision: true, thinkingForced: false };
    }
    return null;
  }),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn().mockResolvedValue(() => {}),
}));

let dragDropHandler: ((event: { payload: { type: string; paths?: string[] } }) => void) | null = null;

vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({
    onDragDropEvent: vi.fn(async (cb: typeof dragDropHandler) => {
      dragDropHandler = cb;
      return () => {
        dragDropHandler = null;
      };
    }),
  }),
}));

vi.mock("@tauri-apps/plugin-fs", () => ({
  readFile: vi.fn(async () => new Uint8Array([137, 80, 78, 71])),
}));

describe("TerminalInput.vue", () => {
  const wrappers: VueWrapper[] = [];

  afterEach(() => {
    mockPermissionSettings = { approvalMode: "request_approval", readOnly: false };
    closeImageLightbox();
    dragDropHandler = null;
    while (wrappers.length > 0) {
      wrappers.pop()?.unmount();
    }
    vi.unstubAllGlobals();
    vi.clearAllMocks();
  });

  const setupInput = async (initialSessionId = "s-1") => {
    const { plugins } = createTestPlugins();
    const sessionStore = useSessionStore();
    const chatStore = useChatStore();

    sessionStore.activeSessionId = initialSessionId;
    sessionStore.getSessionView(initialSessionId).status = "IDLE";

    const sendSpy = vi
      .spyOn(chatStore, "sendToJarvis")
      .mockResolvedValue({ sent: true } as never);
    const cancelSpy = vi
      .spyOn(chatStore, "cancelJarvis")
      .mockResolvedValue(true);

    const wrapper = mount(TerminalInput, {
      global: {
        plugins,
        stubs: {
          ConfirmModal: true,
          CacheHitTooltip: true,
        },
      },
    });
    wrappers.push(wrapper);

    // 等待 onMounted 里的异步配置加载完成
    await flushPromises();
    await nextTick();

    return { wrapper, sessionStore, chatStore, sendSpy, cancelSpy };
  };

  it("输入有效文本后点击发送触发 sendToJarvis 并清空输入框；纯空白不发送", async () => {
    const { wrapper, sendSpy } = await setupInput();
    const textarea = wrapper.find("textarea.editor-input");

    // 1. 纯空白不应触发发送
    await textarea.setValue("   \n  ");
    await wrapper.find("button.send-btn").trigger("click");
    expect(sendSpy).not.toHaveBeenCalled();

    // 2. 有效文本点击发送后触发调用并清空输入框
    await textarea.setValue("请帮我检查这段 Rust 代码");
    await wrapper.find("button.send-btn").trigger("click");

    expect(sendSpy).toHaveBeenCalledTimes(1);
    expect(sendSpy).toHaveBeenCalledWith("请帮我检查这段 Rust 代码", null, []);
    expect((textarea.element as HTMLTextAreaElement).value).toBe("");
  });

  it("按 Enter 直接发送，按 Shift+Enter 换行不发送", async () => {
    const { wrapper, sendSpy } = await setupInput();
    const textarea = wrapper.find("textarea.editor-input");

    await textarea.setValue("第一行");
    await textarea.trigger("keydown", { key: "Enter", shiftKey: true });
    expect(sendSpy).not.toHaveBeenCalled();

    await textarea.trigger("keydown", { key: "Enter", shiftKey: false });
    expect(sendSpy).toHaveBeenCalledTimes(1);
    expect(sendSpy).toHaveBeenCalledWith("第一行", null, []);
  });

  it("会话处于 RUNNING 状态时切换为停止按钮，点击后调用 cancelJarvis 且回车不重复发送", async () => {
    const { wrapper, sessionStore, sendSpy, cancelSpy } = await setupInput("s-run");
    sessionStore.getSessionView("s-run").status = "RUNNING";
    await nextTick();

    // 运行态下按钮应呈现 stop-state
    const stopBtn = wrapper.find("button.send-btn.stop-state");
    expect(stopBtn.exists()).toBe(true);

    // 运行态按 Enter 不应发送新消息
    const textarea = wrapper.find("textarea.editor-input");
    await textarea.setValue("运行中误按回车");
    await textarea.trigger("keydown", { key: "Enter", shiftKey: false });
    expect(sendSpy).not.toHaveBeenCalled();

    // 点击停止按钮触发 cancelJarvis
    await stopBtn.trigger("click");
    expect(cancelSpy).toHaveBeenCalledTimes(1);
    expect(cancelSpy).toHaveBeenCalledWith("s-run");
  });

  it("切换会话时按会话 ID 独立保存并恢复未发送草稿", async () => {
    const { wrapper, sessionStore } = await setupInput("s-a");
    const textarea = wrapper.find("textarea.editor-input");

    // 在会话 A 输入草稿
    await textarea.setValue("会话 A 的未发送草稿");
    expect((textarea.element as HTMLTextAreaElement).value).toBe("会话 A 的未发送草稿");

    // 切换到会话 B，输入框应清空
    sessionStore.activeSessionId = "s-b";
    await nextTick();
    expect((textarea.element as HTMLTextAreaElement).value).toBe("");

    // 在会话 B 输入草稿
    await textarea.setValue("会话 B 的草稿");

    // 切回会话 A，应恢复会话 A 的草稿
    sessionStore.activeSessionId = "s-a";
    await nextTick();
    expect((textarea.element as HTMLTextAreaElement).value).toBe("会话 A 的未发送草稿");
  });

  it("拖入图片附件后走通压缩链路并打开全局图片灯箱，点击移除按钮不误触发预览", async () => {
    const createObjectURLSpy = vi
      .spyOn(URL, "createObjectURL")
      .mockReturnValueOnce("blob:img-1")
      .mockReturnValueOnce("blob:img-2");
    const revokeSpy = vi.spyOn(URL, "revokeObjectURL").mockImplementation(() => {});
    const consoleErrorSpy = vi.spyOn(console, "error").mockImplementation(() => {});

    // happy-dom 不支持原生解码位图与 OffscreenCanvas，这里显式打桩验证压缩链路零报错跑通
    const closeBitmapMock = vi.fn();
    vi.stubGlobal(
      "createImageBitmap",
      vi.fn(async () => ({ width: 800, height: 600, close: closeBitmapMock })),
    );
    class MockOffscreenCanvas {
      width: number;
      height: number;
      constructor(width: number, height: number) {
        this.width = width;
        this.height = height;
      }
      getContext() {
        return { drawImage: vi.fn() };
      }
      async convertToBlob() {
        return new Blob([new Uint8Array([1, 2, 3])], { type: "image/png" });
      }
    }
    vi.stubGlobal("OffscreenCanvas", MockOffscreenCanvas);

    try {
      const { wrapper } = await setupInput("s-img");
      expect(dragDropHandler).not.toBeNull();

      dragDropHandler?.({
        payload: {
          type: "drop",
          paths: ["E:/demo/first.png", "E:/demo/second.png"],
        },
      });
      // processDroppedFiles 按顺序逐张压缩（含 FileReader 异步回调），等待两张图片均落盘渲染到卡片列表
      await vi.waitFor(() => {
        expect(wrapper.findAll(".media-preview-item")).toHaveLength(2);
      });
      await nextTick();

      expect(closeBitmapMock).toHaveBeenCalledTimes(2);
      expect(consoleErrorSpy).not.toHaveBeenCalled();

      const cards = wrapper.findAll(".media-preview-item");
      expect(cards).toHaveLength(2);
      expect(cards[1].classes()).toContain("is-previewable");

      // 点击第二张图片卡片：打开全局灯箱并定位到第二张
      await cards[1].trigger("click");
      expect(lightboxState.value.open).toBe(true);
      expect(lightboxState.value.images).toHaveLength(2);
      expect(lightboxState.value.activeIndex).toBe(1);
      expect(lightboxState.value.images[1].src).toBe("blob:img-2");
      expect(lightboxState.value.images[1].title).toBe("second.png");

      closeImageLightbox();

      // 点击删除按钮：仅移除附件，不误打开灯箱
      await cards[0].find(".remove-media-btn").trigger("click");
      await nextTick();
      expect(lightboxState.value.open).toBe(false);
      expect(wrapper.findAll(".media-preview-item")).toHaveLength(1);
      expect(revokeSpy).toHaveBeenCalledWith("blob:img-1");
    } finally {
      createObjectURLSpy.mockRestore();
      revokeSpy.mockRestore();
      consoleErrorSpy.mockRestore();
    }
  });

  it("后端返回非法审批档位时自动收敛且无 intlify 告警；full_approve 时展示危险安全微标", async () => {
    const warnSpy = vi.spyOn(console, "warn").mockImplementation(() => {});
    try {
      // 1. 脏枚举值应被 useSessionControlModes 收敛为合法默认档位 request_approval
      mockPermissionSettings = { approvalMode: "legacy_invalid_mode", readOnly: false };
      const { wrapper } = await setupInput("s-invalid-mode");
      const triggerTitle = wrapper.find("button.options-trigger-btn").attributes("title") ?? "";
      expect(triggerTitle).not.toContain("legacy_invalid_mode");
      expect(triggerTitle).not.toContain("settings.general.");
      expect(wrapper.find(".safety-pill").exists()).toBe(false);

      // 2. full_approve 且非只读时应渲染危险安全微标
      mockPermissionSettings = { approvalMode: "full_approve", readOnly: false };
      const { wrapper: fullWrapper } = await setupInput("s-full-approve");
      const safetyPill = fullWrapper.find(".safety-pill.is-danger");
      expect(safetyPill.exists()).toBe(true);

      const intlifyWarnings = warnSpy.mock.calls.filter((args) =>
        args.some((arg) => String(arg).includes("[intlify]")),
      );
      expect(intlifyWarnings).toEqual([]);
    } finally {
      warnSpy.mockRestore();
    }
  });
});
