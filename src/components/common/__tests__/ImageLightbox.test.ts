// @vitest-environment happy-dom
/**
 * # ImageLightbox.test.ts — 全局图片灯箱宿主与主对话图片预览集成测试
 *
 * 覆盖核心行为：
 * 1. `ImageLightbox` 宿主支持多图切换（按钮 / 方向键）、缩放（按钮 / 键盘 / 双击 1:1 切换）、加载失败兜底与 Escape/遮罩关闭
 * 2. `UserMessageBubble` 点击任意用户图片后唤起灯箱并定位到对应索引
 * 3. `StreamingMarkdown` 点击 Agent 正文图片自动收集同条正文全部非链接图片进入画廊，且不劫持 `<a>` 包裹的徽章图片
 */
import { nextTick } from "vue";
import { afterEach, describe, expect, it, vi } from "vitest";
import { mount, type VueWrapper } from "@vue/test-utils";
import ImageLightbox from "../ImageLightbox.vue";
import StreamingMarkdown from "../StreamingMarkdown.vue";
import UserMessageBubble from "../../chat/UserMessageBubble.vue";
import {
  closeImageLightbox,
  lightboxState,
  openImageLightbox,
} from "../../../composables/useImageLightbox";
import { createTestPlugins } from "../../../test-utils/componentTestHelper";
import type { ChatViewMessage } from "../../../types";

vi.mock("@tauri-apps/api/core", () => ({
  convertFileSrc: (path: string, protocol = "asset") => `${protocol}://localhost/${path}`,
}));

describe("ImageLightbox 全局图片预览与主对话入口集成", () => {
  const wrappers: VueWrapper[] = [];

  afterEach(() => {
    closeImageLightbox();
    while (wrappers.length > 0) {
      wrappers.pop()?.unmount();
    }
    document.body.innerHTML = "";
  });

  function mountLightbox() {
    const { plugins } = createTestPlugins();
    const wrapper = mount(ImageLightbox, {
      global: { plugins },
      attachTo: document.body,
    });
    wrappers.push(wrapper);
    return wrapper;
  }

  it("支持多图翻页、缩放与快捷键、加载失败兜底以及 Escape 关闭", async () => {
    mountLightbox();

    openImageLightbox(
      [
        { src: "data:image/png;base64,AAA", title: "截图一.png", meta: "1200×800" },
        { src: "data:image/png;base64,BBB", title: "截图二.png" },
      ],
      0,
    );
    await nextTick();

    const overlay = document.body.querySelector(".chat-lightbox-overlay");
    expect(overlay).not.toBeNull();
    expect(document.body.querySelector(".chat-lightbox-counter")?.textContent?.trim()).toBe("1 / 2");
    expect(document.body.querySelector(".chat-lightbox-title")?.textContent?.trim()).toBe("截图一.png");
    expect(document.body.querySelector(".chat-lightbox-meta")?.textContent?.trim()).toContain("1200×800");

    // 点击放大按钮，缩放百分比上升且脱离适应模式
    const zoomBtns = document.body.querySelectorAll<HTMLButtonElement>(".chat-lightbox-icon-btn");
    zoomBtns[1].click();
    await nextTick();
    expect(document.body.querySelector(".chat-lightbox-zoom-pct")?.textContent?.trim()).toBe("125%");

    // 键盘右键切到下一张
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight" }));
    await nextTick();
    expect(document.body.querySelector(".chat-lightbox-counter")?.textContent?.trim()).toBe("2 / 2");
    expect(document.body.querySelector(".chat-lightbox-title")?.textContent?.trim()).toBe("截图二.png");

    // 模拟图片加载失败，应展示友好错误提示
    const imgEl = document.body.querySelector<HTMLImageElement>(".chat-lightbox-img");
    imgEl?.dispatchEvent(new Event("error"));
    await nextTick();
    expect(document.body.querySelector(".chat-lightbox-error")).not.toBeNull();

    // 按 Escape 关闭灯箱
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    await nextTick();
    expect(lightboxState.value.open).toBe(false);
    expect(document.body.querySelector(".chat-lightbox-overlay")).toBeNull();
  });

  it("UserMessageBubble 点击多图中的第二张可打开灯箱并定位到第二张", async () => {
    const { plugins } = createTestPlugins();
    const message: ChatViewMessage = {
      id: "msg-1",
      role: "user",
      text: "请看这两张截图",
      images: ["data:image/png;base64,IMG1", "data:image/png;base64,IMG2"],
    };
    const wrapper = mount(UserMessageBubble, {
      props: {
        message,
        index: 0,
        isEditing: false,
        menuOpen: false,
        disabled: false,
        rollbackLoading: false,
        copyPlainText: vi.fn().mockResolvedValue(true),
      },
      global: { plugins },
    });
    wrappers.push(wrapper);

    const imgs = wrapper.findAll("img.user-image");
    expect(imgs).toHaveLength(2);

    await imgs[1].trigger("click");
    expect(lightboxState.value.open).toBe(true);
    expect(lightboxState.value.images).toHaveLength(2);
    expect(lightboxState.value.activeIndex).toBe(1);
    expect(lightboxState.value.images[1].src).toBe("data:image/png;base64,IMG2");
  });

  it("StreamingMarkdown 点击正文图片打开同组画廊，且不劫持超链接包裹的徽章图片", async () => {
    const { plugins } = createTestPlugins();
    const md = [
      "第一张图：![架构图](https://example.com/arch.png)",
      "",
      "第二张图：![流程图](attachment://flow.png)",
      "",
      "链接徽章：[![build](https://example.com/badge.svg)](https://example.com/ci)",
    ].join("\n");

    const wrapper = mount(StreamingMarkdown, {
      props: { content: md },
      global: { plugins },
      attachTo: document.body,
    });
    wrappers.push(wrapper);
    await nextTick();

    const imgs = wrapper.findAll("img.markdown-image");
    expect(imgs).toHaveLength(3);

    // 点击第二张正文图片：收集到的画廊只包含 2 张非链接图片，并定位到索引 1
    await imgs[1].trigger("click");
    expect(lightboxState.value.open).toBe(true);
    expect(lightboxState.value.images).toHaveLength(2);
    expect(lightboxState.value.activeIndex).toBe(1);
    expect(lightboxState.value.images[1].alt).toBe("流程图");

    closeImageLightbox();

    // 点击被 <a> 包裹的徽章图片：不得劫持打开灯箱
    await imgs[2].trigger("click");
    expect(lightboxState.value.open).toBe(false);
  });
});
