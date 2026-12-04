// @vitest-environment happy-dom
/**
 * UserMessageBubble.vue 原地编辑图片增删组件测试
 *
 * 覆盖核心交互：
 * 1. 编辑态展示图片删除按钮与底部添加图片图标按钮，无修改时禁用确认按钮；
 * 2. 仅删除图片（不改文字）即可提交，取消编辑后不污染原消息，文字图片均删光时禁止提交；
 * 3. 支持点击选图、Ctrl+V 粘贴图片、Tauri 窗口拖放路由（图片被编辑框消费，非图片交回底部输入框）；
 * 4. 20 张数量上限提示与纯文本模型非视觉警告提示。
 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { nextTick } from "vue";
import { readFile } from "@tauri-apps/plugin-fs";
import UserMessageBubble from "../UserMessageBubble.vue";
import { useChatStore } from "../../../stores/chat";
import { createTestPlugins } from "../../../test-utils/componentTestHelper";
import { MAX_MESSAGE_IMAGES } from "../../../utils/imageAttachment";
import type { ChatViewMessage } from "../../../types";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async (cmd: string) => {
    if (cmd === "get_ui_preferences") return {};
    return null;
  }),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn().mockResolvedValue(() => {}),
  emit: vi.fn().mockResolvedValue(undefined),
}));

vi.mock("@tauri-apps/plugin-fs", () => ({
  readFile: vi.fn(),
}));

const mockedReadFile = vi.mocked(readFile);

const IMG_1 = "data:image/png;base64,AAAA";
const IMG_2 = "data:image/jpeg;base64,BBBB";

function makeUserMessage(overrides: Partial<ChatViewMessage> = {}): ChatViewMessage {
  return {
    id: "msg-1",
    role: "user",
    messageId: "mid-1",
    text: "这是谁",
    images: [IMG_1, IMG_2],
    rollbackMode: "session",
    ...overrides,
  };
}

describe("UserMessageBubble 原地编辑图片增删", () => {
  const wrappers: VueWrapper[] = [];

  beforeEach(() => {
    mockedReadFile.mockReset();
  });

  afterEach(() => {
    while (wrappers.length > 0) {
      wrappers.pop()?.unmount();
    }
    vi.restoreAllMocks();
  });

  function mountBubble(propsOverrides: Record<string, unknown> = {}) {
    const { plugins } = createTestPlugins();
    const wrapper = mount(UserMessageBubble, {
      props: {
        message: makeUserMessage(),
        index: 0,
        isEditing: true,
        menuOpen: false,
        disabled: false,
        rollbackLoading: false,
        canModelVision: true,
        isDraggingFile: false,
        copyPlainText: vi.fn().mockResolvedValue(true),
        ...propsOverrides,
      },
      global: { plugins },
    });
    wrappers.push(wrapper);
    return wrapper;
  }

  it("仅删除图片即可点亮确认修改并提交删除后的图片列表，取消编辑不污染原图", async () => {
    const wrapper = mountBubble();
    await flushPromises();

    const confirmBtn = () => wrapper.find(".user-edit-btn.confirm");
    expect(wrapper.findAll(".user-edit-image-card")).toHaveLength(2);
    expect(wrapper.find(".user-edit-add-image-btn").exists()).toBe(true);
    // 未作任何改动前禁用确认
    expect((confirmBtn().element as HTMLButtonElement).disabled).toBe(true);

    // 删除第一张图片（文字保持不变）
    await wrapper.findAll(".user-edit-image-remove")[0].trigger("click");
    expect(wrapper.findAll(".user-edit-image-card")).toHaveLength(1);
    expect((confirmBtn().element as HTMLButtonElement).disabled).toBe(false);

    await confirmBtn().trigger("click");
    const emitted = wrapper.emitted("confirm-edit");
    expect(emitted).toBeTruthy();
    expect(emitted?.[0]?.[1]).toBe("这是谁");
    expect(emitted?.[0]?.[2]).toEqual([IMG_2]);

    // 退出编辑再重新进入：原消息图片未被污染
    await wrapper.setProps({ isEditing: false });
    await wrapper.setProps({ isEditing: true });
    expect(wrapper.findAll(".user-edit-image-card")).toHaveLength(2);
  });

  it("将文字和图片全部清空时禁用确认修改，防止提交空消息", async () => {
    const wrapper = mountBubble({
      message: makeUserMessage({ images: [IMG_1] }),
    });
    await flushPromises();

    await wrapper.find(".user-edit-textarea").setValue("   ");
    await wrapper.find(".user-edit-image-remove").trigger("click");
    await nextTick();

    expect(wrapper.findAll(".user-edit-image-card")).toHaveLength(0);
    expect((wrapper.find(".user-edit-btn.confirm").element as HTMLButtonElement).disabled).toBe(true);
  });

  it("支持通过文件选择框、剪贴板粘贴与 Tauri 窗口拖放路由追加图片", async () => {
    const wrapper = mountBubble({
      message: makeUserMessage({ images: [] }),
    });
    const chat = useChatStore();
    await flushPromises();

    // 1. 点击文件选择器选图（触发 hidden file input change）
    const selectedFile = new File([new Uint8Array([1, 2, 3, 4])], "pick.png", {
      type: "image/png",
    });
    const fileInputEl = wrapper.find(".user-edit-file-input").element as HTMLInputElement;
    Object.defineProperty(fileInputEl, "files", {
      configurable: true,
      value: [selectedFile],
    });
    await wrapper.find(".user-edit-file-input").trigger("change");
    await flushPromises();
    expect(wrapper.findAll(".user-edit-image-card")).toHaveLength(1);

    // 2. 在编辑框内粘贴图片
    const pastedFile = new File([new Uint8Array([5, 6, 7, 8])], "clip.jpg", {
      type: "image/jpeg",
    });
    const preventDefault = vi.fn();
    await wrapper.find(".user-edit-textarea").trigger("paste", {
      preventDefault,
      clipboardData: {
        items: [
          {
            kind: "file",
            type: "image/jpeg",
            getAsFile: () => pastedFile,
          },
        ],
      },
    });
    await flushPromises();
    expect(preventDefault).toHaveBeenCalledTimes(1);
    expect(wrapper.findAll(".user-edit-image-card")).toHaveLength(2);

    // 3. Tauri 窗口拖放路由：非图片路径返回 false，图片路径被编辑气泡消费并返回 true
    const ignored = await chat.dispatchInlineEditDrop(["E:\\demo\\notes.txt"]);
    expect(ignored).toBe(false);

    mockedReadFile.mockResolvedValue(new Uint8Array([9, 10, 11, 12]));
    const consumed = await chat.dispatchInlineEditDrop(["E:\\demo\\drop.webp"]);
    await flushPromises();
    expect(consumed).toBe(true);
    expect(mockedReadFile).toHaveBeenCalledWith("E:\\demo\\drop.webp");
    expect(wrapper.findAll(".user-edit-image-card")).toHaveLength(3);

    // 提交时携带全部 3 张新增图片
    await wrapper.find(".user-edit-btn.confirm").trigger("click");
    const emitted = wrapper.emitted("confirm-edit");
    const submittedImages = emitted?.[0]?.[2] as string[];
    expect(submittedImages).toHaveLength(3);
    expect(submittedImages[0]).toMatch(/^data:image\/png;base64,/);
    expect(submittedImages[1]).toMatch(/^data:image\/jpeg;base64,/);
    expect(submittedImages[2]).toMatch(/^data:image\/webp;base64,/);
  });

  it("达到 20 张图片上限时禁用添加按钮，并在非视觉模型下显示温和提示", async () => {
    const twentyImages = Array.from(
      { length: MAX_MESSAGE_IMAGES },
      (_, i) => `data:image/png;base64,IMG_${i}`,
    );
    const wrapper = mountBubble({
      message: makeUserMessage({ images: twentyImages }),
      canModelVision: false,
    });
    await flushPromises();

    const addBtn = wrapper.find(".user-edit-add-image-btn").element as HTMLButtonElement;
    expect(addBtn.disabled).toBe(true);
    expect(wrapper.find(".user-edit-notice.is-warning").exists()).toBe(true);

    // 删掉 1 张后，添加按钮重新可用
    await wrapper.findAll(".user-edit-image-remove")[0].trigger("click");
    expect(addBtn.disabled).toBe(false);
  });
});
