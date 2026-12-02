/**
 * # htmlPreview.ts — Markdown HTML/SVG 代码块沙箱预览工具
 *
 * 将 AI 输出的 HTML / SVG 代码片段安全包裹为可用于 `<iframe sandbox="allow-scripts" srcdoc="...">`
 * 的离线隔离文档：
 * 1. 默认注入严格 CSP（Content-Security-Policy），禁止一切外网请求，仅允许内联样式/脚本与 data:/blob: 资源；
 * 2. 注入轻量 ResizeObserver，通过 postMessage 向父页面上报真实内容高度，避免预览截断或双滚动条；
 * 3. 提供严格载荷校验函数，防止异常消息把预览区撑爆。
 */

export const PREVIEW_HEIGHT_MSG_TYPE = "jarvis-md-preview-height";
export const PREVIEW_MIN_HEIGHT = 180;
export const PREVIEW_DEFAULT_HEIGHT = 420;
export const PREVIEW_MAX_HEIGHT = 900;

const PREVIEWABLE_LANGS = new Set(["html", "htm", "svg"]);

/** 判断代码块语言是否支持沙箱预览 */
export function isPreviewableCodeLang(lang: string): boolean {
  return PREVIEWABLE_LANGS.has(lang.trim().toLowerCase());
}

/** 严格离线 CSP：禁止外网请求，只允许内联样式/脚本与 data:/blob: 图片字体 */
const STRICT_OFFLINE_CSP =
  "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data: blob:; font-src data:;";

/** 生成注入到沙箱文档末尾的高度上报脚本 */
function buildResizeReporterScript(previewId: string): string {
  const safeId = JSON.stringify(previewId);
  return `<script>(function(){var id=${safeId};var last=0;function report(){try{var de=document.documentElement;var b=document.body;var h=Math.max(de?de.scrollHeight:0,b?b.scrollHeight:0,b?b.offsetHeight:0);if(h&&Math.abs(h-last)>1){last=h;window.parent.postMessage({type:${JSON.stringify(PREVIEW_HEIGHT_MSG_TYPE)},previewId:id,height:h},'*');}}catch(_){}}if(typeof ResizeObserver!=='undefined'){var ro=new ResizeObserver(report);if(document.documentElement)ro.observe(document.documentElement);if(document.body)ro.observe(document.body);}window.addEventListener('load',report);document.addEventListener('DOMContentLoaded',report);setTimeout(report,60);setTimeout(report,240);})();</script>`;
}

/**
 * 构造供沙箱 iframe `srcdoc` 使用的安全 HTML 文档。
 *
 * - `svg`：包裹在居中自适应画布中，避免小尺寸矢量图贴边或溢出；
 * - 完整 HTML 文档（含 `<html` 或 `<head`）：向 `<head>` 注入离线 CSP，向文档尾部注入高度上报脚本；
 * - HTML 片段：包裹基础文档壳，提供干净的默认排版与边距。
 */
export function buildSandboxedPreviewSrcdoc(
  rawCode: string,
  lang: string,
  previewId: string,
): string {
  const cspMeta = `<meta charset="UTF-8"><meta http-equiv="Content-Security-Policy" content="${STRICT_OFFLINE_CSP}">`;
  const reporter = buildResizeReporterScript(previewId);
  const normalizedLang = lang.trim().toLowerCase();

  if (normalizedLang === "svg") {
    return `<!DOCTYPE html><html><head>${cspMeta}<style>html,body{margin:0;padding:16px;background:#ffffff;color:#1a1a1a;display:flex;align-items:center;justify-content:center;min-height:120px;box-sizing:border-box;}svg{max-width:100%;height:auto;display:block;}</style></head><body>${rawCode}${reporter}</body></html>`;
  }

  const trimmed = rawCode.trim();
  const hasHtmlShell = /<html[\s>]/i.test(trimmed) || /<!doctype\s+html/i.test(trimmed);

  if (hasHtmlShell) {
    let doc = trimmed;
    if (/<head[\s>]/i.test(doc)) {
      doc = doc.replace(/<head([^>]*)>/i, `<head$1>${cspMeta}`);
    } else if (/<html[^>]*>/i.test(doc)) {
      doc = doc.replace(/<html([^>]*)>/i, `<html$1><head>${cspMeta}</head>`);
    } else {
      doc = `${cspMeta}${doc}`;
    }
    if (/<\/body>/i.test(doc)) {
      doc = doc.replace(/<\/body>/i, `${reporter}</body>`);
    } else {
      doc = `${doc}${reporter}`;
    }
    return doc;
  }

  return `<!DOCTYPE html><html><head>${cspMeta}<style>html,body{margin:0;padding:14px 16px;background:#ffffff;color:#1a1a1a;font-family:-apple-system,BlinkMacSystemFont,"Segoe UI","PingFang SC","Microsoft YaHei",sans-serif;line-height:1.6;box-sizing:border-box;}</style></head><body>${rawCode}${reporter}</body></html>`;
}

/** 校验并解析来自预览 iframe 的高度同步消息 */
export function parsePreviewHeightMessage(
  data: unknown,
): { previewId: string; height: number } | null {
  if (!data || typeof data !== "object") return null;
  const payload = data as Record<string, unknown>;
  if (payload.type !== PREVIEW_HEIGHT_MSG_TYPE) return null;
  if (typeof payload.previewId !== "string" || !payload.previewId) return null;
  const rawHeight = Number(payload.height);
  if (!Number.isFinite(rawHeight) || rawHeight <= 0) return null;
  const clamped = Math.min(PREVIEW_MAX_HEIGHT, Math.max(PREVIEW_MIN_HEIGHT, Math.ceil(rawHeight)));
  return { previewId: payload.previewId, height: clamped };
}
