/**
 * # imageAttachment.ts — 聊天图片附件公用校验、压缩与编解码工具
 *
 * 为底部输入框（`useMediaAttachments`）与消息气泡原地编辑（`UserMessageBubble`）提供
 * 统一的图片格式判定、MIME 推断、基于偏好档位的 `OffscreenCanvas` 缩放压缩，以及
 * 剪贴板图片提取与 Data URL / ObjectURL 互转能力，避免两处出现不同的压缩口径或上限。
 *
 * ## Key Exports
 * - `MAX_MESSAGE_IMAGES`: 单条用户消息允许携带的最大图片数量（与后端草稿上限 20 张对齐）
 * - `SUPPORTED_IMAGE_ACCEPT`: 原生文件选择框的 `accept` 属性值
 * - `isSupportedImagePath()` / `inferImageMime()`: 路径后缀校验与 MIME 类型推断
 * - `compressImageBytes()` / `compressImageFile()`: 统一等比缩放压缩并输出 Data URL
 * - `extractClipboardImages()`: 提取剪贴板中的所有图片文件
 * - `dataUrlToObjectUrl()` / `revokeIfBlobUrl()`: Data URL 与预览 Blob URL 互转与释放
 *
 * ## Dependencies
 * - External: Web Canvas / File / URL APIs
 */

/** 单条消息允许携带的最大图片数量（与后端 `draft_media::MAX_ITEMS_PER_SESSION` 保持一致） */
export const MAX_MESSAGE_IMAGES = 20;

/** 原生文件选择框支持的图片 MIME 过滤串 */
export const SUPPORTED_IMAGE_ACCEPT = "image/png,image/jpeg,image/gif,image/webp";

/** 图片缩放压缩配置（来源于 `usePreferences` 的省流/标准/高清档位） */
export interface ImageCompressOptions {
  maxWidth: number;
  maxHeight: number;
  quality: number;
}

/** 压缩后的图片输出结构（`natural*` / `compressed*` 在环境不支持画布解码时为 null） */
export interface CompressedImageResult {
  base64: string;
  mimeType: string;
  naturalWidth: number | null;
  naturalHeight: number | null;
  compressedWidth: number | null;
  compressedHeight: number | null;
}

/** 从文件名或路径推断图片 MIME 类型（兜底 WebView2 `DataTransferItem.type` 为空的场景） */
export function inferImageMime(name: string): string | null {
  const ext = name.split(".").pop()?.toLowerCase() || "";
  if (ext === "jpg" || ext === "jpeg") return "image/jpeg";
  if (ext === "png") return "image/png";
  if (ext === "gif") return "image/gif";
  if (ext === "webp") return "image/webp";
  return null;
}

/** 判断本地文件路径是否为受支持的图片格式 */
export function isSupportedImagePath(filePath: string): boolean {
  return inferImageMime(filePath) !== null;
}

/** 将二进制字节分块编码为标准 Base64 Data URL（避免大数组调用 `String.fromCharCode(...bytes)` 溢出调用栈） */
export function bytesToDataUrl(fileData: Uint8Array, mimeType: string): string {
  const chunkSize = 0x8000;
  let binary = "";
  for (let i = 0; i < fileData.length; i += chunkSize) {
    const slice = fileData.subarray(i, i + chunkSize);
    binary += String.fromCharCode(...slice);
  }
  return `data:${mimeType};base64,${btoa(binary)}`;
}

/** 将 Data URL 转为浏览器 Blob ObjectURL（供缩略图与灯箱预览，降低长 base64 字符串反复拷贝开销） */
export function dataUrlToObjectUrl(dataUrl: string): string {
  if (!dataUrl || typeof URL === "undefined" || typeof URL.createObjectURL !== "function") {
    return dataUrl;
  }
  try {
    const match = /^data:([^;,]+);base64,(.+)$/s.exec(dataUrl.trim());
    if (!match) return dataUrl;
    const mime = match[1];
    const binary = atob(match[2]);
    const bytes = new Uint8Array(binary.length);
    for (let i = 0; i < binary.length; i++) {
      bytes[i] = binary.charCodeAt(i);
    }
    return URL.createObjectURL(new Blob([bytes], { type: mime }));
  } catch {
    return dataUrl;
  }
}

/** 安全释放由 `URL.createObjectURL` 创建的临时 Blob URL */
export function revokeIfBlobUrl(url: string): void {
  if (
    url &&
    url.startsWith("blob:") &&
    typeof URL !== "undefined" &&
    typeof URL.revokeObjectURL === "function"
  ) {
    URL.revokeObjectURL(url);
  }
}

/** 读取 Blob 为 Base64 Data URL */
function readBlobAsDataUrl(blob: Blob): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result ?? ""));
    reader.onerror = () => reject(reader.error ?? new Error("读取图片数据失败"));
    reader.readAsDataURL(blob);
  });
}

/**
 * 按指定宽高上限与质量等比缩放压缩图片字节流，输出 Data URL。
 * 若运行环境不支持 `createImageBitmap` / `OffscreenCanvas` 或画布解码失败，则回退为原图 Data URL，确保不丢图。
 */
export async function compressImageBytes(
  fileData: Uint8Array,
  mimeType: string,
  config: ImageCompressOptions,
): Promise<CompressedImageResult> {
  const safeBytes = new Uint8Array(fileData);
  const canUseCanvas =
    typeof createImageBitmap === "function" && typeof OffscreenCanvas !== "undefined";

  if (!canUseCanvas) {
    return {
      base64: bytesToDataUrl(safeBytes, mimeType),
      mimeType,
      naturalWidth: null,
      naturalHeight: null,
      compressedWidth: null,
      compressedHeight: null,
    };
  }

  let bitmap: ImageBitmap | null = null;
  try {
    const blob = new Blob([safeBytes], { type: mimeType });
    bitmap = await createImageBitmap(blob);

    const naturalWidth = bitmap.width;
    const naturalHeight = bitmap.height;
    let w = naturalWidth;
    let h = naturalHeight;

    if (w > config.maxWidth || h > config.maxHeight) {
      const ratio = Math.min(config.maxWidth / w, config.maxHeight / h);
      w = Math.round(w * ratio);
      h = Math.round(h * ratio);
    }

    const canvas = new OffscreenCanvas(w, h);
    const ctx = canvas.getContext("2d");
    if (!ctx) {
      throw new Error("无法获取 OffscreenCanvas 2D 上下文");
    }
    ctx.drawImage(bitmap, 0, 0, w, h);

    // PNG 保留透明通道，其余格式统一转 JPEG 以控制体积与 token 开销
    const outputType = mimeType === "image/png" ? "image/png" : "image/jpeg";
    const outputBlob = await canvas.convertToBlob({ type: outputType, quality: config.quality });
    const dataUrl = await readBlobAsDataUrl(outputBlob);

    return {
      base64: dataUrl,
      mimeType: outputType,
      naturalWidth,
      naturalHeight,
      compressedWidth: w,
      compressedHeight: h,
    };
  } catch {
    return {
      base64: bytesToDataUrl(safeBytes, mimeType),
      mimeType,
      naturalWidth: null,
      naturalHeight: null,
      compressedWidth: null,
      compressedHeight: null,
    };
  } finally {
    bitmap?.close();
  }
}

/** 读取浏览器 `File` 对象并执行统一缩放压缩 */
export async function compressImageFile(
  file: File,
  mimeType: string,
  config: ImageCompressOptions,
): Promise<CompressedImageResult> {
  if (typeof file.arrayBuffer === "function") {
    const bytes = new Uint8Array(await file.arrayBuffer());
    return compressImageBytes(bytes, mimeType, config);
  }
  // 极端旧环境兜底：直接经 FileReader 输出 Data URL
  const dataUrl = await readBlobAsDataUrl(file);
  return {
    base64: dataUrl,
    mimeType,
    naturalWidth: null,
    naturalHeight: null,
    compressedWidth: null,
    compressedHeight: null,
  };
}

/** 从剪贴板 `DataTransfer` 中提取全部受支持的图片文件 */
export function extractClipboardImages(
  clipboardData: DataTransfer | null | undefined,
): Array<{ file: File; mimeType: string }> {
  const items = clipboardData?.items;
  if (!items) return [];

  const result: Array<{ file: File; mimeType: string }> = [];
  for (const item of Array.from(items)) {
    if (item.kind !== "file") continue;
    const candidate = item.getAsFile();
    if (!candidate) continue;
    const mime = item.type.startsWith("image/") ? item.type : inferImageMime(candidate.name);
    if (mime) {
      result.push({ file: candidate, mimeType: mime });
    }
  }
  return result;
}
