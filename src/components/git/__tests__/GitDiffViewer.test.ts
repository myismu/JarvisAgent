// @vitest-environment happy-dom
/**
 * # GitDiffViewer.test.ts — Git Diff 图片可视化对比与 SVG 双模式单元测试
 *
 * 覆盖核心行为：
 * 1. 位图修改场景：跳过二进制占位提示，展示新旧双图并排对比、体积增减，并支持切换卷帘 / 叠加模式与灯箱预览
 * 2. 新增 / 删除单图场景：展示对应徽章与单卡视图，不渲染双图重叠模式切换器
 * 3. 超大图片场景（tooLarge=true）：展示安全体积上限提示，不渲染损坏图片标签
 * 4. SVG 双模式场景：默认展示代码 Diff，顶栏可切换至图片预览，切换文件后自动重置回代码视图
 * 5. 非图片二进制文件：保持原有二进制占位文案
 */
import { nextTick } from "vue";
import { afterEach, describe, expect, it } from "vitest";
import { mount, type VueWrapper } from "@vue/test-utils";
import GitDiffViewer from "../GitDiffViewer.vue";
import { createTestPlugins } from "../../../test-utils/componentTestHelper";
import type { GitDiffResponse, GitImageVersion } from "../../../types";

const SAMPLE_PNG_OLD =
  "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO7Z0XQAAAAASUVORK5CYII=";
const SAMPLE_PNG_NEW =
  "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
const SAMPLE_SVG_URL =
  "data:image/svg+xml;base64,PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHdpZHRoPSIxMCIgaGVpZ2h0PSIxMCI+PC9zdmc+";

function makeImg(overrides: Partial<GitImageVersion> = {}): GitImageVersion {
  return {
    dataUrl: SAMPLE_PNG_NEW,
    mimeType: "image/png",
    byteSize: 2048,
    tooLarge: false,
    ...overrides,
  };
}

describe("GitDiffViewer.vue 图片预览与 SVG 双视图切换", () => {
  const wrappers: VueWrapper[] = [];

  afterEach(() => {
    while (wrappers.length > 0) {
      wrappers.pop()?.unmount();
    }
    document.body.innerHTML = "";
  });

  function mountViewer(diff: GitDiffResponse | null) {
    const { plugins } = createTestPlugins();
    const wrapper = mount(GitDiffViewer, {
      props: {
        diff,
        loading: false,
      },
      global: {
        plugins,
      },
      attachTo: document.body,
    });
    wrappers.push(wrapper);
    return wrapper;
  }

  it("修改位图时渲染并排/卷帘/叠加三模式与灯箱，不再显示二进制占位文案", async () => {
    const wrapper = mountViewer({
      path: "screenshots/05-settings-general.png",
      diff: "Binary files a/screenshots/05-settings-general.png and b/screenshots/05-settings-general.png differ",
      additions: 0,
      deletions: 0,
      isBinary: true,
      truncated: false,
      imageDiff: {
        oldImage: makeImg({ dataUrl: SAMPLE_PNG_OLD, byteSize: 1024 }),
        newImage: makeImg({ dataUrl: SAMPLE_PNG_NEW, byteSize: 2048 }),
        isSvg: false,
      },
    });

    expect(wrapper.find(".diff-placeholder").exists()).toBe(false);
    expect(wrapper.find(".image-diff-view").exists()).toBe(true);
    expect(wrapper.findAll(".image-card").length).toBe(2);
    expect(wrapper.text()).toContain("1.0 KB -> 2.0 KB (+100.0%)");

    // 切换至卷帘对比模式
    const modeButtons = wrapper.findAll(".mode-switcher .mode-btn");
    expect(modeButtons.length).toBe(3);
    await modeButtons[1].trigger("click");
    await nextTick();
    expect(wrapper.find(".swipe-stage").exists()).toBe(true);

    // 切换至洋葱皮叠加模式
    await modeButtons[2].trigger("click");
    await nextTick();
    expect(wrapper.find(".onion-stage").exists()).toBe(true);

    // 打开全屏灯箱并按 Esc 关闭
    await wrapper.find(".zoom-trigger-btn").trigger("click");
    await nextTick();
    expect(document.body.querySelector(".image-lightbox-overlay")).not.toBeNull();

    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    await nextTick();
    expect(document.body.querySelector(".image-lightbox-overlay")).toBeNull();
  });

  it("新增或删除单图时展示对应徽章且隐藏卷帘/叠加切换器", () => {
    const added = mountViewer({
      path: "screenshots/18-settings-lsp.png",
      diff: "",
      additions: 0,
      deletions: 0,
      isBinary: true,
      truncated: false,
      imageDiff: {
        oldImage: null,
        newImage: makeImg({ byteSize: 5120 }),
        isSvg: false,
      },
    });

    expect(added.find(".change-pill.kind-added").exists()).toBe(true);
    expect(added.findAll(".image-card").length).toBe(1);
    expect(added.find(".mode-switcher").exists()).toBe(false);

    const deleted = mountViewer({
      path: "screenshots/old.png",
      diff: "",
      additions: 0,
      deletions: 0,
      isBinary: true,
      truncated: false,
      imageDiff: {
        oldImage: makeImg({ byteSize: 4096 }),
        newImage: null,
        isSvg: false,
      },
    });

    expect(deleted.find(".change-pill.kind-deleted").exists()).toBe(true);
    expect(deleted.findAll(".image-card").length).toBe(1);
    expect(deleted.find(".mode-switcher").exists()).toBe(false);
  });

  it("单图超过体积上限时显示清晰提示且不渲染 img 标签", () => {
    const wrapper = mountViewer({
      path: "assets/raw-banner.png",
      diff: "",
      additions: 0,
      deletions: 0,
      isBinary: true,
      truncated: false,
      imageDiff: {
        oldImage: null,
        newImage: makeImg({
          dataUrl: "",
          byteSize: 12 * 1024 * 1024,
          tooLarge: true,
        }),
        isSvg: false,
      },
    });

    expect(wrapper.find(".image-notice").text()).toContain("12.00 MB");
    expect(wrapper.find("img.preview-img").exists()).toBe(false);
  });

  it("SVG 文件默认展示代码 Diff，顶栏可切换至图像预览，切换文件后重置回代码模式", async () => {
    const svgDiff: GitDiffResponse = {
      path: "src/assets/logo.svg",
      diff: "@@ -1,1 +1,1 @@\n-<svg width=\"10\"></svg>\n+<svg width=\"20\"></svg>\n",
      additions: 1,
      deletions: 1,
      isBinary: false,
      truncated: false,
      imageDiff: {
        oldImage: makeImg({ dataUrl: SAMPLE_SVG_URL, mimeType: "image/svg+xml", byteSize: 120 }),
        newImage: makeImg({ dataUrl: SAMPLE_SVG_URL, mimeType: "image/svg+xml", byteSize: 140 }),
        isSvg: true,
      },
    };

    const wrapper = mountViewer(svgDiff);
    // 默认处于代码 Diff 模式
    expect(wrapper.find(".svg-mode-toggle").exists()).toBe(true);
    expect(wrapper.find(".diff-body").exists()).toBe(true);
    expect(wrapper.find(".image-diff-view").exists()).toBe(false);

    // 切换至图片预览模式
    const buttons = wrapper.findAll(".svg-mode-btn");
    await buttons[1].trigger("click");
    await nextTick();
    expect(wrapper.find(".image-diff-view").exists()).toBe(true);
    expect(wrapper.find(".diff-body").exists()).toBe(false);

    // 切换到另一个 SVG 文件后，自动重置回默认代码模式
    await wrapper.setProps({
      diff: { ...svgDiff, path: "src/assets/icon.svg" },
    });
    await nextTick();
    expect(wrapper.find(".diff-body").exists()).toBe(true);
    expect(wrapper.find(".image-diff-view").exists()).toBe(false);
  });

  it("非图片二进制文件仍展示原有二进制不可预览提示", () => {
    const wrapper = mountViewer({
      path: "data/jarvis.sqlite3",
      diff: "Binary files a/data/jarvis.sqlite3 and b/data/jarvis.sqlite3 differ",
      additions: 0,
      deletions: 0,
      isBinary: true,
      truncated: false,
      imageDiff: null,
    });

    expect(wrapper.find(".image-diff-view").exists()).toBe(false);
    expect(wrapper.find(".diff-placeholder").text()).toContain("二进制文件");
  });
});
