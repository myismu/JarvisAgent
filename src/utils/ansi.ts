/**
 * # ansi.ts — 终端 ANSI 控制符安全解析器
 *
 * 将 Vitest / Cargo / Vite 等命令行输出中的 ANSI SGR 转义序列解析为结构化文本片段，
 * 供终端风格 UI 通过普通 Vue 文本节点渲染彩色日志（绝不拼接 v-html，杜绝 XSS），
 * 并提供 `stripAnsi` 供一键复制输出拿到纯净文本。
 *
 * ## Key Exports
 * - `AnsiSegment`: 单段带样式信息的终端文本节点
 * - `parseAnsiSegments()`: 解析原始终端输出为彩色/加粗/弱化片段数组
 * - `stripAnsi()`: 剥离全部 ANSI 控制序列，返回纯文本
 */

export type AnsiColorName =
  | "black"
  | "red"
  | "green"
  | "yellow"
  | "blue"
  | "magenta"
  | "cyan"
  | "white"
  | "gray"
  | "bright-red"
  | "bright-green"
  | "bright-yellow"
  | "bright-blue"
  | "bright-magenta"
  | "bright-cyan"
  | "bright-white";

export interface AnsiSegment {
  text: string;
  color?: AnsiColorName;
  bold?: boolean;
  dim?: boolean;
}

const ESC = String.fromCharCode(0x1b);
const BEL = String.fromCharCode(0x07);

/** 匹配 SGR 颜色/样式序列：ESC[...m */
const ANSI_SGR_REGEX = new RegExp(`${ESC}\\[([0-9;]*)m`, "g");

/** 匹配非 SGR 的其余 ANSI CSI / OSC 控制序列（排除末尾为小写 m 的 SGR 样式序列） */
const ANSI_NON_SGR_REGEX = new RegExp(
  `${ESC}\\][^${BEL}${ESC}]*(?:${BEL}|${ESC}\\\\)|${ESC}\\[[0-9;?]*[A-Za-ln-z]`,
  "g",
);

/** 匹配全部 ANSI 序列（用于纯文本剥离） */
const ANSI_ALL_REGEX = new RegExp(
  `${ESC}\\][^${BEL}${ESC}]*(?:${BEL}|${ESC}\\\\)|${ESC}\\[[0-9;?]*[A-Za-z]`,
  "g",
);

const FG_COLOR_MAP: Record<number, AnsiColorName> = {
  30: "black",
  31: "red",
  32: "green",
  33: "yellow",
  34: "blue",
  35: "magenta",
  36: "cyan",
  37: "white",
  90: "gray",
  91: "bright-red",
  92: "bright-green",
  93: "bright-yellow",
  94: "bright-blue",
  95: "bright-magenta",
  96: "bright-cyan",
  97: "bright-white",
};

/** 剥离文本中的全部 ANSI 转义控制符与回车符，返回干净的纯文本（适合复制与摘要） */
export function stripAnsi(raw: string): string {
  if (!raw) return "";
  return raw.replace(/\r\n/g, "\n").replace(/\r/g, "\n").replace(ANSI_ALL_REGEX, "");
}

/**
 * 将包含 ANSI SGR 转义码的终端输出解析为结构化样式片段数组。
 * 非颜色类控制序列（清行、隐藏光标等）会被静默剥离，不产生乱码方块。
 */
export function parseAnsiSegments(raw: string): AnsiSegment[] {
  if (!raw) return [];

  // 统一换行并剥离非 SGR 控制序列（光标控制等）
  const cleaned = raw
    .replace(/\r\n/g, "\n")
    .replace(/\r/g, "\n")
    .replace(ANSI_NON_SGR_REGEX, "");

  const segments: AnsiSegment[] = [];
  let currentColor: AnsiColorName | undefined;
  let currentBold = false;
  let currentDim = false;
  let lastIndex = 0;

  const pushText = (text: string) => {
    if (!text) return;
    const prev = segments[segments.length - 1];
    if (
      prev &&
      prev.color === currentColor &&
      Boolean(prev.bold) === currentBold &&
      Boolean(prev.dim) === currentDim
    ) {
      prev.text += text;
      return;
    }
    const seg: AnsiSegment = { text };
    if (currentColor) seg.color = currentColor;
    if (currentBold) seg.bold = true;
    if (currentDim) seg.dim = true;
    segments.push(seg);
  };

  ANSI_SGR_REGEX.lastIndex = 0;
  let match: RegExpExecArray | null;
  while ((match = ANSI_SGR_REGEX.exec(cleaned)) !== null) {
    if (match.index > lastIndex) {
      pushText(cleaned.slice(lastIndex, match.index));
    }
    lastIndex = match.index + match[0].length;

    const params = match[1]
      ? match[1].split(";").map((code) => Number.parseInt(code, 10))
      : [0];

    for (const code of params) {
      if (Number.isNaN(code) || code === 0) {
        currentColor = undefined;
        currentBold = false;
        currentDim = false;
      } else if (code === 1) {
        currentBold = true;
      } else if (code === 2) {
        currentDim = true;
      } else if (code === 22) {
        currentBold = false;
        currentDim = false;
      } else if (code === 39) {
        currentColor = undefined;
      } else if (FG_COLOR_MAP[code]) {
        currentColor = FG_COLOR_MAP[code];
      }
    }
  }

  if (lastIndex < cleaned.length) {
    pushText(cleaned.slice(lastIndex));
  }

  return segments;
}
