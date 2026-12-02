// @vitest-environment happy-dom
/**
 * TitlebarUpdateMenu.vue 组件测试
 *
 * 覆盖标题栏更新微标与下拉小面板的核心交互：
 * 1. bannerVisible 为 false 时完全不渲染，零占位
 * 2. available / downloading / ready / error 四态微标文案与浮层操作按钮联动
 * 3. 点击「安装并重启」走 updater.requestInstall（保留运行中任务确认保护），Escape 关闭弹层
 */
import { computed, ref, shallowRef } from "vue";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { mount, type VueWrapper } from "@vue/test-utils";
import TitlebarUpdateMenu from "../TitlebarUpdateMenu.vue";
import { createTestPlugins } from "../../../test-utils/componentTestHelper";
import type { UpdatePhase } from "../../../composables/useUpdater";

const mockBannerVisible = ref(false);
const mockPhase = ref<UpdatePhase>("idle");
const mockProgress = ref(0);
const mockError = ref("");
const mockCurrentVersion = ref("0.9.1");
const mockUpdate = shallowRef<{ version: string } | null>(null);

const mockDownload = vi.fn();
const mockRequestInstall = vi.fn();
const mockShowModal = vi.fn();
const mockDismiss = vi.fn();
const mockSkipVersion = vi.fn();

vi.mock("../../../composables/useUpdater", () => ({
  useUpdater: () => ({
    bannerVisible: computed(() => mockBannerVisible.value),
    phase: mockPhase,
    progress: mockProgress,
    error: mockError,
    currentVersion: mockCurrentVersion,
    update: mockUpdate,
    download: mockDownload,
    requestInstall: mockRequestInstall,
    showModal: mockShowModal,
    dismiss: mockDismiss,
    skipVersion: mockSkipVersion,
  }),
}));

describe("TitlebarUpdateMenu.vue", () => {
  const wrappers: VueWrapper[] = [];

  beforeEach(() => {
    mockBannerVisible.value = false;
    mockPhase.value = "idle";
    mockProgress.value = 0;
    mockError.value = "";
    mockCurrentVersion.value = "0.9.1";
    mockUpdate.value = null;
    vi.clearAllMocks();
  });

  afterEach(() => {
    while (wrappers.length > 0) {
      wrappers.pop()?.unmount();
    }
  });

  function mountWidget() {
    const { plugins } = createTestPlugins();
    const wrapper = mount(TitlebarUpdateMenu, {
      global: { plugins },
    });
    wrappers.push(wrapper);
    return wrapper;
  }

  it("无更新或被忽略时不渲染任何节点", () => {
    const wrapper = mountWidget();
    expect(wrapper.find(".titlebar-update-wrap").exists()).toBe(false);
  });

  it("available 状态显示版本胶囊，点击展开小面板并支持下载、查看详情、忽略与跳过", async () => {
    mockBannerVisible.value = true;
    mockPhase.value = "available";
    mockUpdate.value = { version: "0.10.0" };

    const wrapper = mountWidget();
    const pill = wrapper.find(".update-pill");
    expect(pill.text()).toContain("新版本 v0.10.0");
    expect(wrapper.find(".update-popover").exists()).toBe(false);

    // 点击微标展开弹层
    await pill.trigger("click");
    const popover = wrapper.find(".update-popover");
    expect(popover.exists()).toBe(true);
    expect(popover.find(".popover-version").text()).toBe("v0.9.1 -> v0.10.0");

    // 点击主按钮「下载」
    await popover.find(".popover-btn.primary").trigger("click");
    expect(mockDownload).toHaveBeenCalledTimes(1);

    // 点击「查看详情」调用 showModal 并收起弹层
    await popover.findAll(".popover-btn")[1].trigger("click");
    expect(mockShowModal).toHaveBeenCalledTimes(1);
    expect(wrapper.find(".update-popover").exists()).toBe(false);

    // 再次打开并点击「跳过此版本」
    await pill.trigger("click");
    const links = wrapper.findAll(".popover-link");
    expect(links).toHaveLength(2);
    await links[1].trigger("click");
    expect(mockSkipVersion).toHaveBeenCalledTimes(1);
    expect(wrapper.find(".update-popover").exists()).toBe(false);
  });

  it("downloading 状态在标题栏实时展示进度百分比，ready 状态点击安装走 requestInstall 且支持 Escape 关闭", async () => {
    mockBannerVisible.value = true;
    mockPhase.value = "downloading";
    mockProgress.value = 64;
    mockUpdate.value = { version: "0.10.0" };

    const wrapper = mountWidget();
    expect(wrapper.find(".update-pill").text()).toContain("下载中 64%");

    // 切换到 ready
    mockPhase.value = "ready";
    mockProgress.value = 100;
    await wrapper.vm.$nextTick();

    expect(wrapper.find(".update-pill").text()).toContain("重启更新");
    await wrapper.find(".update-pill").trigger("click");
    expect(wrapper.find(".update-popover").exists()).toBe(true);

    // Escape 关闭弹层
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    await wrapper.vm.$nextTick();
    expect(wrapper.find(".update-popover").exists()).toBe(false);

    // 再次打开并点击「安装并重启」
    await wrapper.find(".update-pill").trigger("click");
    await wrapper.find(".popover-btn.primary").trigger("click");
    expect(mockRequestInstall).toHaveBeenCalledTimes(1);
    expect(wrapper.find(".update-popover").exists()).toBe(false);
  });

  it("下载失败时胶囊呈现失败语义，面板展示报错文案与重试按钮", async () => {
    mockBannerVisible.value = true;
    mockPhase.value = "available";
    mockError.value = "network timeout";
    mockUpdate.value = { version: "0.10.0" };

    const wrapper = mountWidget();
    expect(wrapper.find(".update-pill").classes()).toContain("is-error");
    expect(wrapper.find(".update-pill").text()).toContain("更新失败");

    await wrapper.find(".update-pill").trigger("click");
    expect(wrapper.find(".popover-error").text()).toContain("network timeout");
    expect(wrapper.find(".popover-btn.primary").text()).toBe("重试");
  });
});
