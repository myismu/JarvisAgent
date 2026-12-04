// @vitest-environment happy-dom
/**
 * composables/input/useMediaAttachments.ts 单元测试
 *
 * 覆盖方案 B（前端内存热分桶 + 后端独立草稿缓存目录）的核心链路：
 * 1. A/B 对话之间切换时各自保留媒体草稿，不清空彼此且切回不重复发 load_draft_media IPC；
 * 2. 首次切入会话（模拟重启后恢复）从后端磁盘恢复图片草稿，删除单张图同步调用 delete_draft_media_item；
 * 3. 归档驱逐内存桶（evictDraftBucket）不删磁盘，再次切回时自动从磁盘无损恢复；
 * 4. 发送确认（commitSubmittedMedia）清理磁盘，失败回填（restoreSubmittedMedia）跨键迁移不丢图。
 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { defineComponent, h, nextTick, ref } from "vue";
import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { invoke } from "@tauri-apps/api/core";
import { useMediaAttachments, type MediaFile } from "../useMediaAttachments";
import { createTestPlugins } from "../../../test-utils/componentTestHelper";
import type { DraftMediaItem } from "../../../types";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn().mockResolvedValue(() => {}),
  emit: vi.fn().mockResolvedValue(undefined),
}));

vi.mock("@tauri-apps/plugin-fs", () => ({
  readFile: vi.fn(),
}));

const mockedInvoke = vi.mocked(invoke);

const SAMPLE_DATA_URL = "data:image/png;base64,iVBORw0KGgo=";

function makePersistedItem(id: string, path: string): DraftMediaItem {
  return {
    id,
    path,
    mediaType: "image",
    base64: SAMPLE_DATA_URL,
    naturalWidth: 800,
    naturalHeight: 600,
    compressedWidth: 400,
    compressedHeight: 300,
  };
}

describe("useMediaAttachments 会话分桶与磁盘草稿持久化", () => {
  const wrappers: VueWrapper[] = [];
  const createdUrls: string[] = [];
  const revokedUrls: string[] = [];

  beforeEach(() => {
    mockedInvoke.mockReset();
    createdUrls.length = 0;
    revokedUrls.length = 0;
    vi.spyOn(URL, "createObjectURL").mockImplementation(() => {
      const url = `blob:mock-${createdUrls.length + 1}`;
      createdUrls.push(url);
      return url;
    });
    vi.spyOn(URL, "revokeObjectURL").mockImplementation((url) => {
      revokedUrls.push(url);
    });
  });

  afterEach(() => {
    while (wrappers.length > 0) {
      wrappers.pop()?.unmount();
    }
    vi.restoreAllMocks();
  });

  const mountAttachments = async (diskStore: Record<string, DraftMediaItem[]>, initialKey = "sess-a") => {
    mockedInvoke.mockImplementation(async (cmd: string, rawArgs?: unknown) => {
      const args = (rawArgs && typeof rawArgs === "object" && !Array.isArray(rawArgs)
        ? rawArgs
        : undefined) as Record<string, unknown> | undefined;
      if (cmd === "get_ui_preferences") return {};
      if (cmd === "load_draft_media") {
        const key = String(args?.draftKey ?? "");
        return JSON.parse(JSON.stringify(diskStore[key] ?? []));
      }
      if (cmd === "save_draft_media_item") {
        const key = String(args?.draftKey ?? "");
        const item = args?.item as DraftMediaItem;
        const list = diskStore[key] ?? [];
        const idx = list.findIndex((x) => x.id === item.id);
        if (idx >= 0) list[idx] = item;
        else list.push(item);
        diskStore[key] = list;
        return null;
      }
      if (cmd === "delete_draft_media_item") {
        const key = String(args?.draftKey ?? "");
        const itemId = String(args?.itemId ?? "");
        diskStore[key] = (diskStore[key] ?? []).filter((x) => x.id !== itemId);
        return null;
      }
      if (cmd === "clear_draft_media") {
        const key = String(args?.draftKey ?? "");
        delete diskStore[key];
        return null;
      }
      return null;
    });

    const draftKey = ref(initialKey);
    const canModelVision = ref(true);
    const userInput = ref("");
    const inputRef = ref<HTMLTextAreaElement | null>(null);
    let exposed!: ReturnType<typeof useMediaAttachments>;

    const { plugins } = createTestPlugins();
    const Harness = defineComponent({
      setup() {
        exposed = useMediaAttachments({
          draftKey,
          canModelVision,
          userInput,
          inputRef,
          adjustHeight: vi.fn(),
        });
        return () => h("div");
      },
    });

    const wrapper = mount(Harness, { global: { plugins } });
    wrappers.push(wrapper);
    await flushPromises();
    await nextTick();
    return { attachments: exposed, draftKey, diskStore };
  };

  it("A/B 会话切换保持各自图片草稿，不清空彼此且切回复用内存热分桶不重复读盘", async () => {
    const diskStore: Record<string, DraftMediaItem[]> = {
      "sess-a": [makePersistedItem("img-a1", "a.png")],
      "sess-b": [makePersistedItem("img-b1", "b.png")],
    };
    const { attachments, draftKey } = await mountAttachments(diskStore, "sess-a");

    // 首次进入 A：从磁盘恢复 a.png
    expect(attachments.mediaFiles.value).toHaveLength(1);
    expect(attachments.mediaFiles.value[0].id).toBe("img-a1");
    expect(attachments.mediaFiles.value[0].url).toBe("blob:mock-1");

    // 切到 B：显示 b.png，A 的预览 ObjectURL 不被释放
    draftKey.value = "sess-b";
    await flushPromises();
    await nextTick();
    expect(attachments.mediaFiles.value).toHaveLength(1);
    expect(attachments.mediaFiles.value[0].id).toBe("img-b1");
    expect(revokedUrls).toHaveLength(0);

    // 切回 A：直接命中内存热分桶，不再次发 load_draft_media("sess-a")
    draftKey.value = "sess-a";
    await flushPromises();
    await nextTick();
    expect(attachments.mediaFiles.value).toHaveLength(1);
    expect(attachments.mediaFiles.value[0].id).toBe("img-a1");
    const loadACalls = mockedInvoke.mock.calls.filter(
      ([cmd, args]) => cmd === "load_draft_media" && (args as { draftKey: string }).draftKey === "sess-a",
    );
    expect(loadACalls).toHaveLength(1);
  });

  it("删除单张图同步删磁盘；归档驱逐内存桶不删磁盘，重新切回时无损恢复", async () => {
    const diskStore: Record<string, DraftMediaItem[]> = {
      "sess-a": [makePersistedItem("img-1", "1.png"), makePersistedItem("img-2", "2.png")],
    };
    const { attachments, draftKey } = await mountAttachments(diskStore, "sess-a");
    expect(attachments.mediaFiles.value).toHaveLength(2);

    // 移除第 1 张图：内存与磁盘同步删除，并释放其 ObjectURL
    attachments.removeMediaFile(0);
    await flushPromises();
    expect(attachments.mediaFiles.value.map((m) => m.id)).toEqual(["img-2"]);
    expect(diskStore["sess-a"].map((m) => m.id)).toEqual(["img-2"]);
    expect(revokedUrls).toContain("blob:mock-1");

    // 模拟会话被归档切走：驱逐内存桶，但磁盘保留 img-2
    draftKey.value = "__new__";
    await flushPromises();
    attachments.evictDraftBucket("sess-a");
    expect(diskStore["sess-a"].map((m) => m.id)).toEqual(["img-2"]);

    // 模拟取消归档后再次点开 sess-a：自动从磁盘把 img-2 恢复回来
    draftKey.value = "sess-a";
    await flushPromises();
    await nextTick();
    expect(attachments.mediaFiles.value.map((m) => m.id)).toEqual(["img-2"]);
  });

  it("发送确认清理磁盘，发送失败回填可跨键迁移且不丢失图片", async () => {
    const diskStore: Record<string, DraftMediaItem[]> = {
      __new__: [makePersistedItem("img-new", "new.png")],
      "sess-a": [makePersistedItem("img-a", "a.png")],
    };
    const { attachments, draftKey } = await mountAttachments(diskStore, "__new__");

    // 场景 1：从 __new__ 发送首条消息，建出 sess-created 后被后端拒绝触发 retryDraft
    const submittedFromNew: MediaFile[] = attachments.takeSubmittedMedia("__new__");
    expect(attachments.mediaFiles.value).toHaveLength(0);
    expect(diskStore["__new__"]).toHaveLength(1);

    attachments.restoreSubmittedMedia("sess-created", "__new__", submittedFromNew);
    await flushPromises();
    expect(diskStore["sess-created"].map((m) => m.id)).toEqual(["img-new"]);
    expect(diskStore["__new__"]).toBeUndefined();

    // 场景 2：sess-a 正常发送成功 -> commitSubmittedMedia 释放 ObjectURL 并清磁盘
    draftKey.value = "sess-a";
    await flushPromises();
    const submittedFromA = attachments.takeSubmittedMedia("sess-a");
    attachments.commitSubmittedMedia("sess-a", submittedFromA);
    await flushPromises();
    expect(diskStore["sess-a"]).toBeUndefined();
    expect(revokedUrls).toContain(submittedFromA[0].url);
  });

  it("撤回带图片的消息后，通过 appendRecalledImages 写入分桶并落盘，切走再切回仍保留", async () => {
    const diskStore: Record<string, DraftMediaItem[]> = {};
    const { attachments, draftKey } = await mountAttachments(diskStore, "sess-a");

    attachments.appendRecalledImages("sess-a", [SAMPLE_DATA_URL]);
    await flushPromises();

    expect(attachments.mediaFiles.value).toHaveLength(1);
    expect(attachments.mediaFiles.value[0].base64).toBe(SAMPLE_DATA_URL);
    expect(diskStore["sess-a"]).toHaveLength(1);

    // 切去 sess-b 再切回 sess-a，撤回的图片草稿仍完整存在
    draftKey.value = "sess-b";
    await flushPromises();
    expect(attachments.mediaFiles.value).toHaveLength(0);

    draftKey.value = "sess-a";
    await flushPromises();
    expect(attachments.mediaFiles.value).toHaveLength(1);
    expect(attachments.mediaFiles.value[0].base64).toBe(SAMPLE_DATA_URL);
  });
});
