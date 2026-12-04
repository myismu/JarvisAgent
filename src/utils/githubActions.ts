/**
 * # githubActions.ts — GitHub Actions 流水线状态归类、执行耗时与展示格式化纯函数
 *
 * 集中收敛 GitHub Actions 运行记录（Run）、作业（Job）与步骤（Step）的状态判定、
 * 顶栏 CI 聚合摘要、实时/已完成耗时计算及时间展示逻辑，供 `GitView.vue` 与
 * `GitActionsModal.vue` 共同复用，避免多处状态口径不一致。
 *
 * ## Key Exports
 * - `WorkflowVisualKind`: 统一视觉状态枚举（`running` / `success` / `failure` / `cancelled` / `skipped` / `neutral`）
 * - `isWorkflowStatusActive()` / `isWorkflowRunActive()`: 判断运行、作业或步骤是否处于活跃/可取消态
 * - `classifyWorkflowState()` / `getWorkflowStatusI18nKey()`: 归类状态视觉等级与国际化词条键
 * - `getWorkflowEventI18nKey()`: 映射触发事件（`push` / `pull_request` 等）国际化词条键
 * - `computeWorkflowRunDurationMs()` / `computeSpanDurationMs()` / `formatDurationCompact()`: 计算与格式化执行耗时
 * - `formatRelativeWorkflowTime()` / `formatFullLocalDateTime()` / `shortCommitSha()`: 时间与短哈希展示
 * - `summarizeRepoCiStatus()`: 聚合全仓库最近运行态供顶栏 CI 状态灯使用
 *
 * ## Dependencies
 * - Internal: `@/types`
 */
import type { GitHubWorkflowJobStep, GitHubWorkflowRun } from "../types";
import { stripAnsi } from "./ansi";

export type WorkflowVisualKind =
  | "running"
  | "success"
  | "failure"
  | "cancelled"
  | "skipped"
  | "neutral";

/** 顶栏 CI 状态灯聚合结果 */
export interface RepoCiSummary {
  kind: "running" | "success" | "failure" | "idle";
  /** 当前正在运行或排队中的流水线总数（含分支 CI 与标签发版 Release） */
  activeCount: number;
  /** 最值得展示的代表性流水线（有运行中任务时优先取最新运行中的那条，否则取最新一条） */
  primaryRun: GitHubWorkflowRun | null;
}

const ACTIVE_WORKFLOW_STATUSES = new Set([
  "queued",
  "in_progress",
  "waiting",
  "requested",
  "pending",
]);

/** 判断原始状态字符串是否属于进行中/排队等待态（即尚未进入 `completed` 终态） */
export function isWorkflowStatusActive(status?: string | null): boolean {
  if (!status) return false;
  return ACTIVE_WORKFLOW_STATUSES.has(status.trim().toLowerCase());
}

/** 判断一条流水线运行是否处于活跃态（活跃态支持在界面上请求停止运行） */
export function isWorkflowRunActive(run: Pick<GitHubWorkflowRun, "status">): boolean {
  return isWorkflowStatusActive(run.status);
}

/** 将 GitHub Actions 的 `status` + `conclusion` 组合归类为统一视觉状态 */
export function classifyWorkflowState(
  status?: string | null,
  conclusion?: string | null,
): WorkflowVisualKind {
  const normStatus = (status ?? "").trim().toLowerCase();
  if (ACTIVE_WORKFLOW_STATUSES.has(normStatus)) {
    return "running";
  }
  const normConclusion = (conclusion ?? "").trim().toLowerCase();
  if (normConclusion === "success") return "success";
  if (
    normConclusion === "failure" ||
    normConclusion === "timed_out" ||
    normConclusion === "startup_failure" ||
    normConclusion === "action_required"
  ) {
    return "failure";
  }
  if (normConclusion === "cancelled") return "cancelled";
  if (
    normConclusion === "skipped" ||
    normConclusion === "neutral" ||
    normConclusion === "stale"
  ) {
    return "skipped";
  }
  return "neutral";
}

/** 映射状态与结论到 `github.ciStatus*` 国际化词条键（未知值返回 null 由调用方兜底展示原值） */
export function getWorkflowStatusI18nKey(
  status?: string | null,
  conclusion?: string | null,
): string | null {
  const normStatus = (status ?? "").trim().toLowerCase();
  if (normStatus === "in_progress") return "github.ciStatusRunning";
  if (normStatus === "queued") return "github.ciStatusQueued";
  if (normStatus === "waiting") return "github.ciStatusWaiting";
  if (normStatus === "requested" || normStatus === "pending") return "github.ciStatusPending";

  const normConclusion = (conclusion ?? "").trim().toLowerCase();
  if (normConclusion === "success") return "github.ciStatusSuccess";
  if (normConclusion === "failure" || normConclusion === "startup_failure") {
    return "github.ciStatusFailure";
  }
  if (normConclusion === "timed_out") return "github.ciStatusTimedOut";
  if (normConclusion === "cancelled") return "github.ciStatusCancelled";
  if (normConclusion === "skipped") return "github.ciStatusSkipped";
  if (normConclusion === "neutral") return "github.ciStatusNeutral";
  if (normConclusion === "action_required") return "github.ciStatusActionRequired";
  if (normConclusion === "stale") return "github.ciStatusStale";
  return null;
}

/** 将 GitHub 触发事件名映射为中文/英文可读文案词条键 */
export function getWorkflowEventI18nKey(event?: string | null): string | null {
  const norm = (event ?? "").trim().toLowerCase();
  if (norm === "push") return "github.ciEventPush";
  if (norm === "pull_request" || norm === "pull_request_target") return "github.ciEventPullRequest";
  if (norm === "workflow_dispatch") return "github.ciEventManual";
  if (norm === "schedule") return "github.ciEventSchedule";
  if (norm === "release") return "github.ciEventRelease";
  if (norm === "workflow_call") return "github.ciEventWorkflowCall";
  return null;
}

/** 解析 ISO 8601 时间字符串为毫秒时间戳，非法或空串返回 null */
export function parseIsoTimestamp(iso?: string | null): number | null {
  if (!iso || !iso.trim()) return null;
  const ms = Date.parse(iso);
  return Number.isFinite(ms) ? ms : null;
}

/**
 * 计算单次流水线运行的执行耗时（毫秒）。
 *
 * - 进行中：基于 `runStartedAt`（排队尚未开始时退回 `createdAt`）到 `nowMs` 实时递增；
 * - 已完成：基于 `runStartedAt`（缺失时退回 `createdAt`）到 `updatedAt` 计算总耗时；
 * - 被直接跳过且无实际启动时间的运行返回 `null`。
 */
export function computeWorkflowRunDurationMs(
  run: Pick<GitHubWorkflowRun, "status" | "conclusion" | "createdAt" | "runStartedAt" | "updatedAt">,
  nowMs = Date.now(),
): number | null {
  const startedMs = parseIsoTimestamp(run.runStartedAt) ?? parseIsoTimestamp(run.createdAt);
  if (startedMs === null) return null;

  if (isWorkflowRunActive(run)) {
    return Math.max(0, nowMs - startedMs);
  }

  if (
    (run.conclusion ?? "").trim().toLowerCase() === "skipped" &&
    parseIsoTimestamp(run.runStartedAt) === null
  ) {
    return null;
  }

  const endMs = parseIsoTimestamp(run.updatedAt);
  if (endMs === null) return null;
  return Math.max(0, endMs - startedMs);
}

/** 计算作业（Job）或步骤（Step）的执行耗时（毫秒，精确消费 `/jobs` 接口返回的起止时间） */
export function computeSpanDurationMs(
  startedAt?: string | null,
  completedAt?: string | null,
  status?: string | null,
  nowMs = Date.now(),
): number | null {
  const startMs = parseIsoTimestamp(startedAt);
  if (startMs === null) return null;

  const endMs = parseIsoTimestamp(completedAt);
  if (endMs !== null) {
    return Math.max(0, endMs - startMs);
  }
  if (isWorkflowStatusActive(status)) {
    return Math.max(0, nowMs - startMs);
  }
  return null;
}

/** 将毫秒耗时格式化为贴近 GitHub Actions 风格的紧凑时长（如 `45s`、`1m 14s`、`37m 11s`、`1h 05m`） */
export function formatDurationCompact(ms: number | null): string {
  if (ms === null || !Number.isFinite(ms) || ms < 0) return "";
  const totalSecs = Math.floor(ms / 1000);
  if (totalSecs < 60) {
    return `${totalSecs}s`;
  }
  const totalMins = Math.floor(totalSecs / 60);
  const secs = totalSecs % 60;
  if (totalMins < 60) {
    return secs === 0 ? `${totalMins}m` : `${totalMins}m ${secs}s`;
  }
  const hours = Math.floor(totalMins / 60);
  const mins = totalMins % 60;
  return mins === 0 ? `${hours}h` : `${hours}h ${mins}m`;
}

/** 截取 Git 提交 SHA 的前 7 位短哈希 */
export function shortCommitSha(sha?: string | null): string {
  const trimmed = (sha ?? "").trim();
  if (!trimmed) return "";
  return trimmed.slice(0, 7);
}

function pad2(n: number): string {
  return String(n).padStart(2, "0");
}

/** 格式化为完整本地时间字符串（`YYYY-MM-DD HH:mm:ss`），用于悬浮 tooltip 精确查看 */
export function formatFullLocalDateTime(iso?: string | null): string {
  const ms = parseIsoTimestamp(iso);
  if (ms === null) return "";
  const d = new Date(ms);
  return `${d.getFullYear()}-${pad2(d.getMonth() + 1)}-${pad2(d.getDate())} ${pad2(d.getHours())}:${pad2(d.getMinutes())}:${pad2(d.getSeconds())}`;
}

/**
 * 按 GitHub Actions 列表风格格式化触发时间：
 * - 1 分钟内：刚刚
 * - 1 小时内：N 分钟前
 * - 当天：今天 HH:mm
 * - 当年：MM/DD HH:mm
 * - 跨年：YYYY/MM/DD HH:mm
 */
export function formatRelativeWorkflowTime(
  iso: string | null | undefined,
  nowMs: number,
  t: (key: string, params?: Record<string, unknown>) => string,
): string {
  const ms = parseIsoTimestamp(iso);
  if (ms === null) return "";

  const diffSecs = Math.floor((nowMs - ms) / 1000);
  if (diffSecs >= 0 && diffSecs < 60) {
    return t("github.ciTimeJustNow");
  }
  if (diffSecs >= 60 && diffSecs < 3600) {
    return t("github.ciTimeMinutesAgo", { count: Math.floor(diffSecs / 60) });
  }

  const target = new Date(ms);
  const now = new Date(nowMs);
  const timePart = `${pad2(target.getHours())}:${pad2(target.getMinutes())}`;
  const isSameDay =
    target.getFullYear() === now.getFullYear() &&
    target.getMonth() === now.getMonth() &&
    target.getDate() === now.getDate();

  if (isSameDay) {
    return t("github.ciTimeTodayAt", { time: timePart });
  }
  if (target.getFullYear() === now.getFullYear()) {
    return `${pad2(target.getMonth() + 1)}/${pad2(target.getDate())} ${timePart}`;
  }
  return `${target.getFullYear()}/${pad2(target.getMonth() + 1)}/${pad2(target.getDate())} ${timePart}`;
}

/**
 * 聚合全仓库最近 GitHub Actions 运行状态供顶栏 CI 胶囊展示：
 * 只要仓库内仍有任意流水线（分支 CI 或标签 Release）处于活跃态，优先亮运行中黄灯并汇报活跃总数。
 */
export function summarizeRepoCiStatus(runs: GitHubWorkflowRun[]): RepoCiSummary {
  if (runs.length === 0) {
    return { kind: "idle", activeCount: 0, primaryRun: null };
  }
  const activeRuns = runs.filter(isWorkflowRunActive);
  if (activeRuns.length > 0) {
    return {
      kind: "running",
      activeCount: activeRuns.length,
      primaryRun: activeRuns[0],
    };
  }
  const latest = runs[0];
  const visual = classifyWorkflowState(latest.status, latest.conclusion);
  const kind = visual === "success" ? "success" : visual === "failure" ? "failure" : "idle";
  return {
    kind,
    activeCount: 0,
    primaryRun: latest,
  };
}

export type WorkflowJobLogLineKind = "normal" | "error" | "warning" | "group";

/** 解析后的单行 GitHub Actions 作业日志（供原位终端组件按行号与 ANSI 彩色渲染） */
export interface WorkflowJobLogLine {
  /** 从 1 开始的原始行号 */
  lineNumber: number;
  /** 行首解析出的 ISO 时间戳毫秒值（无时间戳时为 null） */
  timestampMs: number | null;
  /** 保留 ANSI 颜色序列的正文（已剥离行首 ISO 时间戳与 ##[group] 标记） */
  rawText: string;
  /** 剥离 ANSI 后的纯文本（用于关键字搜索与错误特征匹配） */
  plainText: string;
  /** 行语义等级（用于高亮报错、警告与分组头） */
  kind: WorkflowJobLogLineKind;
}

const GH_LOG_TIMESTAMP_RE = /^(\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?Z)\s+/;
const ERROR_LINE_HINT_RE =
  /(^|\s)(failures:|panicked at|error(\[[^\]]+\])?:|FAILED\b|Process completed with exit code [1-9])/i;

/**
 * 将 GitHub Actions 作业原始日志解析为结构化行数组：
 * - 自动剥离 UTF-8 BOM 与行首 ISO 时间戳（保留毫秒值供按步骤时间区间精准定位）；
 * - 隐藏 `##[endgroup]` 噪音标记，将 `##[group]` 转为可读分组头；
 * - 识别 `##[error]` / `##[warning]` 以及 Rust / Node 常见错误行便于高亮和一键定位。
 */
export function parseWorkflowJobLogLines(raw: string): WorkflowJobLogLine[] {
  if (!raw) return [];
  const normalized = raw.replace(/^\uFEFF/, "").replace(/\r\n/g, "\n").replace(/\r/g, "\n");
  const rawLines = normalized.split("\n");
  const result: WorkflowJobLogLine[] = [];

  for (let i = 0; i < rawLines.length; i += 1) {
    let body = rawLines[i];
    let timestampMs: number | null = null;
    const tsMatch = GH_LOG_TIMESTAMP_RE.exec(body);
    if (tsMatch) {
      const parsed = Date.parse(tsMatch[1]);
      if (Number.isFinite(parsed)) {
        timestampMs = parsed;
      }
      body = body.slice(tsMatch[0].length);
    }

    const plainRaw = stripAnsi(body);
    if (plainRaw.trim() === "##[endgroup]") {
      continue;
    }

    let kind: WorkflowJobLogLineKind = "normal";
    if (body.startsWith("##[group]")) {
      kind = "group";
      body = body.slice("##[group]".length);
    } else if (body.startsWith("##[error]")) {
      kind = "error";
      body = body.slice("##[error]".length);
    } else if (body.startsWith("##[warning]")) {
      kind = "warning";
      body = body.slice("##[warning]".length);
    } else if (ERROR_LINE_HINT_RE.test(plainRaw)) {
      kind = "error";
    }

    result.push({
      lineNumber: i + 1,
      timestampMs,
      rawText: body,
      plainText: stripAnsi(body),
      kind,
    });
  }

  return result;
}

/**
 * 基于整份作业的步骤列表（`job.steps`）对日志行做**顺序单调、互不重叠**的切分，
 * 返回 `Map<stepNumber, WorkflowJobLogLine[]>`：
 *
 * 相比对单个步骤做 `±1s` 模糊过滤，顺序切分有三个关键保证：
 * 1. 每行日志至多归属一个步骤，不会因为 `-1s` 容差把上一步的构建日志偷到相邻 0s 步骤里；
 * 2. 当上一步结束与下一步开始落在同一秒时，在同秒内优先以 `##[group]` 分组边界切开；
 * 3. 耗时 0s 且原始日志中无独立输出的步骤返回空数组 `[]`，交由界面如实展示「该步骤无日志输出」。
 */
export function partitionLogLinesBySteps(
  lines: WorkflowJobLogLine[],
  steps: Pick<GitHubWorkflowJobStep, "number" | "name" | "startedAt" | "completedAt" | "conclusion">[],
): Map<number, WorkflowJobLogLine[]> {
  const result = new Map<number, WorkflowJobLogLine[]>();
  const orderedSteps = [...steps].sort((a, b) => a.number - b.number);
  for (const step of orderedSteps) {
    result.set(step.number, []);
  }
  if (lines.length === 0 || orderedSteps.length === 0) {
    return result;
  }

  // 仅参与分配已实际启动（存在有效 startedAt 且非 skipped）的步骤
  const activeSteps = orderedSteps
    .map((step) => {
      const startMs = step.startedAt ? Date.parse(step.startedAt) : Number.NaN;
      const endMs = step.completedAt ? Date.parse(step.completedAt) : Number.NaN;
      return {
        step,
        startMs,
        endMs: Number.isFinite(endMs) ? Math.max(startMs, endMs) : Number.POSITIVE_INFINITY,
      };
    })
    .filter(
      (item) =>
        Number.isFinite(item.startMs) &&
        (item.step.conclusion ?? "").trim().toLowerCase() !== "skipped",
    );

  if (activeSteps.length === 0) {
    return result;
  }

  // 若日志完全没有时间戳，无法可靠按步骤切分，直接留空由界面回退到完整日志查看
  const hasAnyTimestamp = lines.some((l) => l.timestampMs !== null);
  if (!hasAnyTimestamp) {
    return result;
  }

  let cursor = 0;

  for (let i = 0; i < activeSteps.length; i += 1) {
    const cur = activeSteps[i];
    const next = i + 1 < activeSteps.length ? activeSteps[i + 1] : null;
    const isZeroDuration = Number.isFinite(cur.endMs) && cur.endMs === cur.startMs;

    // 跳过早于当前步骤开始秒之前的历史行（绝不倒退偷取上一步日志）
    while (cursor < lines.length) {
      const ts = lines[cursor].timestampMs;
      if (ts !== null && ts < cur.startMs) {
        cursor += 1;
      } else {
        break;
      }
    }

    if (cursor >= lines.length) break;

    const bucket: WorkflowJobLogLine[] = [];
    // 允许当前步骤吃到的最大毫秒上界：
    // - 若下一步开始时间严格晚于当前步骤结束秒，当前步骤最多吃到 cur.endMs + 999ms（覆盖结束那一整秒）
    // - 若下一步在当前步骤结束的同一秒启动，需在同秒内遇到下一个 ##[group] 处让出给下一步
    const endWindowMs = Number.isFinite(cur.endMs) ? cur.endMs + 999 : Number.POSITIVE_INFINITY;
    const nextStartMs = next ? next.startMs : Number.POSITIVE_INFINITY;
    const hardStopMs =
      next && nextStartMs > cur.endMs ? Math.min(endWindowMs, nextStartMs - 1) : endWindowMs;
    const sharesEndSecondWithNext = Boolean(next && Number.isFinite(cur.endMs) && nextStartMs <= cur.endMs);

    while (cursor < lines.length) {
      const line = lines[cursor];
      const ts = line.timestampMs;

      if (ts !== null && ts > hardStopMs) {
        break;
      }

      // 与下一步共享结束秒（或两个 0s 步骤在同一秒连续执行）：
      // 当已收集至少一行且在共享秒内遇到新的 ##[group] 起点时，切分给后续步骤
      if (
        sharesEndSecondWithNext &&
        bucket.length > 0 &&
        line.kind === "group" &&
        ts !== null &&
        ts >= nextStartMs
      ) {
        break;
      }

      // 0s 步骤如果当前首行时间戳已经落后于下一个严格更晚的步骤，则不属于本步骤
      if (isZeroDuration && ts !== null && ts > cur.startMs + 999) {
        break;
      }

      bucket.push(line);
      cursor += 1;
    }

    result.set(cur.step.number, bucket);
  }

  return result;
}

/**
 * 兼容辅助：按单步与所属作业完整步骤列表切出目标步骤的日志行。
 */
export function sliceLogLinesForStep(
  lines: WorkflowJobLogLine[],
  step: Pick<GitHubWorkflowJobStep, "number" | "name" | "startedAt" | "completedAt" | "conclusion">,
  allSteps?: Pick<GitHubWorkflowJobStep, "number" | "name" | "startedAt" | "completedAt" | "conclusion">[],
): WorkflowJobLogLine[] {
  const steps = allSteps && allSteps.length > 0 ? allSteps : [step];
  return partitionLogLinesBySteps(lines, steps).get(step.number) ?? [];
}

/** 查找日志行中第一条报错行索引（优先 `failures:` / `##[error]` 等关键错误，便于一键跳转） */
export function findFirstErrorLogLineIndex(lines: WorkflowJobLogLine[]): number {
  const panicOrFailures = lines.findIndex((line) =>
    /^(failures:|thread\s+'.*'\s+panicked|error\[|FAIL\s)/i.test(line.plainText.trim()),
  );
  if (panicOrFailures >= 0) return panicOrFailures;
  return lines.findIndex((line) => line.kind === "error");
}

/** 将字节数格式化为紧凑可读体积文本（如 `128 KB` / `1.4 MB`） */
export function formatByteSizeCompact(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "0 B";
  if (bytes < 1024) return `${Math.round(bytes)} B`;
  const kb = bytes / 1024;
  if (kb < 1024) return `${kb >= 100 ? Math.round(kb) : kb.toFixed(1)} KB`;
  const mb = kb / 1024;
  return `${mb.toFixed(1)} MB`;
}
