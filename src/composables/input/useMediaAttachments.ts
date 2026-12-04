/**
 * # useMediaAttachments.ts — 输入框图片/媒体附件管理、会话级草稿分桶与持久化管线
 *
 * 封装拖拽文件与剪贴板粘贴图片的解码缩放（`OffscreenCanvas`）、token 估算、
 * 悬停提示文案、非视觉模型警告，以及按会话隔离的「内存热分桶 + 后端独立磁盘缓存」
 * 双层草稿机制（A/B 切换零闪烁，重启后自动恢复，发送确认后清理，失败回填不丢图）。
 *
 * ## Key Exports
 * - `MediaFile`: 待发送附件元信息、预览 ObjectURL 与 base64 数据
 * - `estimateImageTokens()`: 按 Anthropic 官方 `(w * h) / 750` 估算图像 token
 * - `useMediaAttachments()`: 管理会话分桶附件、拖拽/粘贴处理、跨会话切换与发送生命周期
 *
 * ## Dependencies
 * - Internal: `@/api`, `@/composables/usePreferences`, `@/types`
 * - External: `@tauri-apps/plugin-fs`, `vue`, `vue-i18n`
 */
import { computed, nextTick, onBeforeUnmount, ref, watch, type Ref } from "vue";
import { useI18n } from "vue-i18n";
import { readFile } from "@tauri-apps/plugin-fs";
import {
  clearDraftMedia,
  deleteDraftMediaItem,
  loadDraftMedia,
  saveDraftMediaItem,
} from "../../api";
import { usePreferences } from "../usePreferences";
import {
  compressImageBytes,
  dataUrlToObjectUrl,
  extractClipboardImages,
  inferImageMime,
  isSupportedImagePath,
  revokeIfBlobUrl,
} from "../../utils/imageAttachment";
import type { DraftMediaItem } from "../../types";

/** 待发送附件（`natural*` / `compressed*` 仅用于悬停提示，不参与发送） */
export interface MediaFile {
  /** 草稿附件稳定唯一标识（用于与磁盘缓存精确对应与单条删除） */
  id: string;
  path: string;
  type: "image" | "video";
  url: string;
  base64: string;
  naturalWidth: number | null;
  naturalHeight: number | null;
  compressedWidth: number | null;
  compressedHeight: number | null;
}

/** 估算压缩后图像的大致 token 数（仅展示用，不参与请求构造） */
export function estimateImageTokens(w: number | null, h: number | null): number | null {
  if (!w || !h) return null;
  return Math.round((w * h) / 750);
}

/** 生成满足后端白名单校验（仅字母/数字/`_`/`-`）的草稿附件唯一 ID */
function generateMediaId(): string {
  if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
    return `m_${crypto.randomUUID().replace(/-/g, "")}`;
  }
  return `m_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 10)}`;
}

function toDraftMediaItem(media: MediaFile): DraftMediaItem {
  return {
    id: media.id,
    path: media.path,
    mediaType: media.type,
    base64: media.base64,
    naturalWidth: media.naturalWidth,
    naturalHeight: media.naturalHeight,
    compressedWidth: media.compressedWidth,
    compressedHeight: media.compressedHeight,
  };
}

function fromDraftMediaItem(item: DraftMediaItem): MediaFile {
  const isImage = item.mediaType === "image";
  return {
    id: item.id,
    path: item.path,
    type: isImage ? "image" : "video",
    url: isImage && item.base64 ? dataUrlToObjectUrl(item.base64) : "",
    base64: item.base64 || "",
    naturalWidth: item.naturalWidth ?? null,
    naturalHeight: item.naturalHeight ?? null,
    compressedWidth: item.compressedWidth ?? null,
    compressedHeight: item.compressedHeight ?? null,
  };
}

interface MediaAttachmentsOptions {
  /** 当前输入区对应的草稿分桶键（sessionId 或 "__new__"） */
  draftKey: Ref<string>;
  canModelVision: Ref<boolean>;
  userInput: Ref<string>;
  inputRef: Ref<HTMLTextAreaElement | null>;
  adjustHeight: () => void;
}

export function useMediaAttachments(options: MediaAttachmentsOptions) {
  const { draftKey, canModelVision, userInput, inputRef, adjustHeight } = options;
  const { t } = useI18n();
  const uiPrefs = usePreferences();

  /** 按 draftKey 隔离的内存热缓存分桶（切会话零 IPC、零闪烁） */
  const buckets = ref<Record<string, MediaFile[]>>({});
  /** 已完成首次磁盘加载的 draftKey 集合 */
  const loadedKeys = new Set<string>();
  /** 正在从磁盘加载中的 draftKey，避免同键并发重复加载 */
  const inflightLoads = new Set<string>();
  /** 各会话待忽略的已删除/已清空代次，防止异步磁盘加载晚到把刚删掉或刚发掉的草稿复活 */
  const bucketRevision = new Map<string, number>();

  const showVisionWarning = ref(false);

  /** 当前活跃会话的待发送附件列表（响应式投影） */
  const mediaFiles = computed<MediaFile[]>(() => buckets.value[draftKey.value] ?? []);

  const bumpRevision = (key: string): number => {
    const next = (bucketRevision.get(key) ?? 0) + 1;
    bucketRevision.set(key, next);
    return next;
  };

  const getRevision = (key: string): number => bucketRevision.get(key) ?? 0;

  const setBucket = (key: string, items: MediaFile[]) => {
    if (items.length === 0) {
      if (!(key in buckets.value)) return;
      const next = { ...buckets.value };
      delete next[key];
      buckets.value = next;
      return;
    }
    buckets.value = { ...buckets.value, [key]: items };
  };

  const appendToBucket = (key: string, item: MediaFile, persist = true) => {
    const current = buckets.value[key] ?? [];
    setBucket(key, [...current, item]);
    if (persist) {
      void saveDraftMediaItem(key, toDraftMediaItem(item)).catch((e) => {
        console.error("持久化草稿媒体失败:", e);
      });
    }
  };

  /** 首次切入某个会话（或重启后恢复）时，从本地草稿缓存目录按需恢复该会话的媒体附件 */
  const syncDraftMediaForKey = async (key: string) => {
    if (!key || loadedKeys.has(key) || inflightLoads.has(key)) return;
    inflightLoads.add(key);
    const revAtStart = getRevision(key);
    try {
      const raw = await loadDraftMedia(key);
      const persisted = Array.isArray(raw) ? raw : [];
      // 加载期间若该桶被发送清空或显式清理，丢弃过期回包，避免旧图复活
      if (getRevision(key) !== revAtStart) {
        loadedKeys.add(key);
        return;
      }
      loadedKeys.add(key);
      if (persisted.length === 0) return;

      const existing = buckets.value[key] ?? [];
      const existingIds = new Set(existing.map((m) => m.id));
      const restored = persisted
        .filter((item) => !existingIds.has(item.id))
        .map(fromDraftMediaItem);
      if (restored.length > 0) {
        setBucket(key, [...restored, ...existing]);
        if (key === draftKey.value && !canModelVision.value) {
          showVisionWarning.value = true;
        }
      }
    } catch (e) {
      console.error("加载草稿媒体失败:", e);
    } finally {
      inflightLoads.delete(key);
    }
  };

  // 会话切换时切分桶并按需恢复磁盘草稿（不再清掉上一个会话的图片与 ObjectURL）
  watch(
    draftKey,
    (nextKey) => {
      const currentItems = buckets.value[nextKey] ?? [];
      showVisionWarning.value = currentItems.length > 0 && !canModelVision.value;
      void syncDraftMediaForKey(nextKey);
    },
    { immediate: true },
  );

  const imageCompressConfig = computed(() => ({
    maxWidth: uiPrefs.imageMaxWidth,
    maxHeight: uiPrefs.imageMaxHeight,
    quality: uiPrefs.imageQuality,
  }));

  const compressImage = (fileData: Uint8Array, mimeType: string) =>
    compressImageBytes(fileData, mimeType, imageCompressConfig.value);

  const mediaTooltip = (media: MediaFile): string => {
    const lines: string[] = [media.path.split(/[/\\]/).pop() || media.path];

    if (media.naturalWidth && media.naturalHeight) {
      let sizeLine = `${media.naturalWidth}×${media.naturalHeight}`;
      if (
        media.compressedWidth &&
        media.compressedHeight &&
        (media.compressedWidth !== media.naturalWidth ||
          media.compressedHeight !== media.naturalHeight)
      ) {
        sizeLine += ` → ${media.compressedWidth}×${media.compressedHeight}`;
      } else {
        sizeLine += ` → ${t("input.imageNotCompressed")}`;
      }
      lines.push(sizeLine);
    }

    const tokens = estimateImageTokens(media.compressedWidth, media.compressedHeight);
    if (tokens !== null) {
      lines.push(t("input.imageTokenEstimate", { count: tokens.toLocaleString() }));
    }

    if (media.type === "video") {
      lines.push(t("input.videoTokenUnknown"));
    }

    return lines.join("\n");
  };

  const processDroppedFiles = async (paths: string[]) => {
    // 锁定拖拽发生时的目标会话，避免异步读取压缩期间用户切会话把图片误放到新会话里
    const targetKey = draftKey.value;
    let hasMediaFiles = false;

    for (const droppedPath of paths) {
      const lowerPath = droppedPath.toLowerCase();
      const isImage = isSupportedImagePath(droppedPath);
      const isVideo =
        lowerPath.endsWith(".mp4") ||
        lowerPath.endsWith(".webm") ||
        lowerPath.endsWith(".mov");

      if (isImage || isVideo) {
        hasMediaFiles = true;
        let url = "";
        let base64 = "";
        let naturalWidth: number | null = null;
        let naturalHeight: number | null = null;
        let compressedWidth: number | null = null;
        let compressedHeight: number | null = null;

        if (isImage) {
          try {
            const fileData = await readFile(droppedPath);
            const mimeType = inferImageMime(droppedPath) ?? "image/png";

            // 无论当前模型是否开启多模态，均生成预览并压缩落盘，方便切到视觉模型后直接发送
            url = URL.createObjectURL(new Blob([new Uint8Array(fileData)], { type: mimeType }));

            try {
              const compressed = await compressImage(new Uint8Array(fileData), mimeType);
              base64 = compressed.base64;
              naturalWidth = compressed.naturalWidth;
              naturalHeight = compressed.naturalHeight;
              compressedWidth = compressed.compressedWidth;
              compressedHeight = compressed.compressedHeight;
            } catch (compressErr) {
              console.error("压缩草稿图片失败:", compressErr);
            }
          } catch (e) {
            console.error("Failed to read image file:", e);
          }
        }

        appendToBucket(targetKey, {
          id: generateMediaId(),
          path: droppedPath,
          type: isImage ? "image" : "video",
          url,
          base64,
          naturalWidth,
          naturalHeight,
          compressedWidth,
          compressedHeight,
        });
      } else {
        if (userInput.value) {
          userInput.value += ` ${droppedPath}`;
        } else {
          userInput.value = droppedPath;
        }
      }
    }

    if (hasMediaFiles && targetKey === draftKey.value && !canModelVision.value) {
      showVisionWarning.value = true;
    }

    nextTick(() => {
      inputRef.value?.focus();
      adjustHeight();
    });
  };

  const handlePaste = async (event: ClipboardEvent) => {
    const pastedImages = extractClipboardImages(event.clipboardData);
    if (pastedImages.length === 0) return;

    if (!canModelVision.value) {
      showVisionWarning.value = true;
      return;
    }

    // 必须在事件同步阶段拦截，否则 await 之后默认粘贴已经执行
    event.preventDefault();
    const targetKey = draftKey.value;
    const { file, mimeType } = pastedImages[0];

    try {
      const bytes = new Uint8Array(await file.arrayBuffer());
      const compressed = await compressImage(bytes, mimeType);
      const ext = compressed.mimeType === "image/png" ? "png" : "jpg";
      const now = new Date();
      const stamp = [now.getHours(), now.getMinutes(), now.getSeconds()]
        .map((n) => String(n).padStart(2, "0"))
        .join("");
      appendToBucket(targetKey, {
        id: generateMediaId(),
        path: `粘贴图片-${stamp}.${ext}`,
        type: "image",
        url: URL.createObjectURL(file),
        base64: compressed.base64,
        naturalWidth: compressed.naturalWidth,
        naturalHeight: compressed.naturalHeight,
        compressedWidth: compressed.compressedWidth,
        compressedHeight: compressed.compressedHeight,
      });
    } catch (e) {
      console.error("Failed to paste image:", e);
    }
  };

  const removeMediaFile = (index: number) => {
    const key = draftKey.value;
    const current = buckets.value[key] ?? [];
    if (index < 0 || index >= current.length) return;

    const removed = current[index];
    const next = [...current.slice(0, index), ...current.slice(index + 1)];
    setBucket(key, next);
    revokeIfBlobUrl(removed.url);

    if (next.length === 0) {
      showVisionWarning.value = false;
    }
    void deleteDraftMediaItem(key, removed.id).catch((e) => {
      console.error("删除草稿媒体失败:", e);
    });
  };

  /** 清空指定（或当前）会话分桶的附件并同步删除磁盘草稿 */
  const clearMediaFiles = (targetKey?: string) => {
    const key = targetKey ?? draftKey.value;
    bumpRevision(key);
    const current = buckets.value[key] ?? [];
    current.forEach((m) => revokeIfBlobUrl(m.url));
    setBucket(key, []);
    if (key === draftKey.value) {
      showVisionWarning.value = false;
    }
    void clearDraftMedia(key).catch((e) => {
      console.error("清空草稿媒体失败:", e);
    });
  };

  /**
   * 仅释放某会话的前端内存分桶与 ObjectURL，不删除磁盘草稿（供会话归档/切走回收内存用，
   * 取消归档再次切回时会自动从磁盘无损恢复）。
   */
  const evictDraftBucket = (key: string) => {
    const current = buckets.value[key] ?? [];
    current.forEach((m) => revokeIfBlobUrl(m.url));
    setBucket(key, []);
    loadedKeys.delete(key);
  };

  /**
   * 提交发送时摘出当前会话的待发附件（清空界面预览，但暂不释放 ObjectURL 也不删磁盘，
   * 留待后端确认受理后再清理，确保失败回填 retryDraft 时零丢图）。
   */
  const takeSubmittedMedia = (key: string): MediaFile[] => {
    bumpRevision(key);
    const current = buckets.value[key] ?? [];
    setBucket(key, []);
    if (key === draftKey.value) {
      showVisionWarning.value = false;
    }
    return current;
  };

  /** 后端已受理本次发送后，释放预览 ObjectURL 并删除对应草稿的磁盘缓存 */
  const commitSubmittedMedia = (submittedKey: string, submittedItems: MediaFile[]) => {
    submittedItems.forEach((m) => revokeIfBlobUrl(m.url));
    if (submittedItems.length === 0) return;

    // 若用户在发送等待期间又向同一个桶追加了新图，只精准删除已发出的那批条目，不误删新图
    const stillInBucket = buckets.value[submittedKey] ?? [];
    if (stillInBucket.length === 0) {
      void clearDraftMedia(submittedKey).catch((e) => {
        console.error("清理已发送草稿媒体失败:", e);
      });
    } else {
      for (const item of submittedItems) {
        void deleteDraftMediaItem(submittedKey, item.id).catch((e) => {
          console.error("清理单条已发送草稿媒体失败:", e);
        });
      }
    }
  };

  /**
   * 发送被后端拒绝触发 retryDraft 时，将附件无损回填到目标会话分桶与磁盘缓存中
   * （即使用户已经切去了其他会话也不会丢失；若从 `__new__` 建行后失败则自动迁移到新 sessionId）。
   */
  const restoreSubmittedMedia = (
    targetKey: string,
    submittedKey: string,
    submittedItems: MediaFile[],
  ) => {
    if (submittedItems.length === 0) return;
    const current = buckets.value[targetKey] ?? [];
    const existingIds = new Set(current.map((m) => m.id));
    const toRestore = submittedItems.filter((m) => !existingIds.has(m.id));
    setBucket(targetKey, [...toRestore, ...current]);
    loadedKeys.add(targetKey);

    if (targetKey === draftKey.value && !canModelVision.value) {
      showVisionWarning.value = true;
    }

    if (targetKey !== submittedKey) {
      for (const item of toRestore) {
        void saveDraftMediaItem(targetKey, toDraftMediaItem(item)).catch((e) => {
          console.error("迁移回填草稿媒体失败:", e);
        });
      }
      // 只有当旧键（例如 __new__）下已无用户新贴的草稿时才整目录清理
      if ((buckets.value[submittedKey] ?? []).length === 0) {
        void clearDraftMedia(submittedKey).catch((e) => {
          console.error("清理旧键草稿媒体失败:", e);
        });
      } else {
        for (const item of toRestore) {
          void deleteDraftMediaItem(submittedKey, item.id).catch(() => {});
        }
      }
    }
  };

  const hideVisionWarning = () => {
    showVisionWarning.value = false;
  };

  /**
   * 将撤回/回滚退回的图片 Data URL 列表还原到指定会话的媒体草稿分桶，并同步落盘到独立草稿缓存目录。
   * 即使撤回后用户立刻切去别的会话或重启应用，退回的图片也不会丢失。
   */
  const appendRecalledImages = (targetKey: string, dataUrls: string[]) => {
    const valid = dataUrls.map((u) => u.trim()).filter((u) => u.length > 0);
    if (valid.length === 0) return;

    valid.forEach((dataUrl, idx) => {
      const mimeMatch = /^data:image\/([a-zA-Z0-9.+-]+);base64,/i.exec(dataUrl);
      const rawExt = mimeMatch?.[1]?.toLowerCase() ?? "png";
      const ext = rawExt === "jpeg" ? "jpg" : rawExt;
      const item: MediaFile = {
        id: generateMediaId(),
        path: `撤回图片-${idx + 1}.${ext}`,
        type: "image",
        url: dataUrlToObjectUrl(dataUrl),
        base64: dataUrl,
        naturalWidth: null,
        naturalHeight: null,
        compressedWidth: null,
        compressedHeight: null,
      };
      appendToBucket(targetKey, item, true);
    });

    if (targetKey === draftKey.value && !canModelVision.value) {
      showVisionWarning.value = true;
    }
  };

  onBeforeUnmount(() => {
    for (const items of Object.values(buckets.value)) {
      items.forEach((m) => revokeIfBlobUrl(m.url));
    }
    buckets.value = {};
    loadedKeys.clear();
  });

  return {
    mediaFiles,
    showVisionWarning,
    mediaTooltip,
    processDroppedFiles,
    handlePaste,
    removeMediaFile,
    clearMediaFiles,
    evictDraftBucket,
    takeSubmittedMedia,
    commitSubmittedMedia,
    restoreSubmittedMedia,
    appendRecalledImages,
    hideVisionWarning,
  };
}
