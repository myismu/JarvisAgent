import { i18n } from "../i18n";
import type { AgentDisplayMode, AgentToolCallView, AgentToolStatus } from "../types";

const t = i18n.global.t;
const te = i18n.global.te;

export type ToolDisplayCategory =
  | "task"
  | "file"
  | "search"
  | "command"
  | "subagent"
  | "planning"
  | "memory"
  | "system"
  | "other";

export interface ToolActionSummary {
  key: string;
  label: string;
  status: AgentToolStatus;
  count: number;
  unit: string;
  summary: string;
  names: string[];
}

export interface ToolCallGroup {
  id: string;
  key: string;
  name: string;
  category: ToolDisplayCategory;
  categoryLabel: string;
  tools: AgentToolCallView[];
  actions: ToolActionSummary[];
  status: AgentToolStatus;
  count: number;
  timestamp: number;
  updatedAt: number;
  summary: string;
}

interface ToolDescriptor {
  category: ToolDisplayCategory;
  key: string;
}

const DEFAULT_DESCRIPTOR: ToolDescriptor = {
  category: "other",
  key: "default",
};

const TASK_UPDATE_DESCRIPTOR: ToolDescriptor = {
  category: "task",
  key: "updateTask",
};

const TASK_DEPENDENCY_DESCRIPTOR: ToolDescriptor = {
  category: "task",
  key: "taskDependency",
};

const TOOL_DESCRIPTORS: Record<string, ToolDescriptor> = {
  createtask: { category: "task", key: "createTask" },
  updatetask: TASK_UPDATE_DESCRIPTOR,
  deletetask: { category: "task", key: "deleteTask" },
  listtasks: { category: "task", key: "listTasks" },
  gettask: { category: "task", key: "getTask" },
  summarizetasks: { category: "task", key: "summarizeTasks" },
  gettodos: { category: "task", key: "getTodos" },
  updatetodos: { category: "task", key: "updateTodos" },
  runsubagentssequentially: { category: "task", key: "runSubagentsSequentially" },
  runsubagent: { category: "subagent", key: "runSubagent" },
  proposeplan: { category: "planning", key: "proposePlan" },
  askuser: { category: "planning", key: "askUser" },
  switchworkmode: { category: "planning", key: "switchWorkMode" },
  readfile: { category: "file", key: "readFile" },
  readfileskeleton: { category: "file", key: "readFileSkeleton" },
  writefile: { category: "file", key: "writeFile" },
  editfile: { category: "file", key: "editFile" },
  applypatch: { category: "file", key: "applyPatch" },
  deletefile: { category: "file", key: "deleteFile" },
  renamefile: { category: "file", key: "renameFile" },
  editnotebook: { category: "file", key: "editNotebook" },
  listdirectory: { category: "file", key: "listDirectory" },
  searchrepo: { category: "search", key: "searchRepo" },
  searchtext: { category: "search", key: "searchText" },
  symbolsearch: { category: "search", key: "symbolSearch" },
  lspinspect: { category: "search", key: "lspInspect" },
  findfiles: { category: "search", key: "findFiles" },
  discovertools: { category: "search", key: "discoverTools" },
  gettoolcatalog: { category: "search", key: "getToolCatalog" },
  runcommand: { category: "command", key: "runCommand" },
  startbackgroundcommand: { category: "command", key: "startBackgroundCommand" },
  checkbackgroundcommand: { category: "command", key: "checkBackgroundCommand" },
  stopbackgroundcommand: { category: "command", key: "stopBackgroundCommand" },
  rungitcommand: { category: "command", key: "runGitCommand" },
  loadskill: { category: "memory", key: "loadSkill" },
  compactconversation: { category: "memory", key: "compactConversation" },
  consolidatememory: { category: "memory", key: "consolidateMemory" },
  readmemory: { category: "memory", key: "readMemory" },
  updatememory: { category: "memory", key: "updateMemory" },
  readprojectguide: { category: "memory", key: "readProjectGuide" },
  saveprojectguide: { category: "memory", key: "saveProjectGuide" },
  saveprojectskill: { category: "memory", key: "saveProjectSkill" },
  setworkspace: { category: "system", key: "setWorkspace" },
  connectmcpserver: { category: "system", key: "connectMcpServer" },
  listmcpresources: { category: "system", key: "listMcpResources" },
  readmcpresource: { category: "system", key: "readMcpResource" },
  viewsessionimage: { category: "system", key: "viewSessionImage" },
};

/** 导出全部工具动作描述元数据（含 default 与 taskDependency），供 i18nGuard 做词条完整性守卫 */
export function listToolDescriptorsForGuard(): ReadonlyArray<{ category: ToolDisplayCategory; key: string }> {
  const unique = new Map<string, ToolDescriptor>();
  unique.set(DEFAULT_DESCRIPTOR.key, DEFAULT_DESCRIPTOR);
  unique.set(TASK_DEPENDENCY_DESCRIPTOR.key, TASK_DEPENDENCY_DESCRIPTOR);
  for (const descriptor of Object.values(TOOL_DESCRIPTORS)) {
    unique.set(descriptor.key, descriptor);
  }
  return Array.from(unique.values());
}

function translate(key: string, params?: Record<string, unknown>) {
  return t(key, params ?? {}) as string;
}

/** 先检查词条是否存在再翻译；缺失时返回 null，避免触发 intlify 告警或把裸键名暴露到界面 */
function tryDescriptorText(
  descriptor: ToolDescriptor,
  field: string,
  params?: Record<string, unknown>,
): string | null {
  const fullKey = `tools.actions.${descriptor.key}.${field}`;
  if (!te(fullKey)) return null;
  return translate(fullKey, params);
}

function descriptorText(descriptor: ToolDescriptor, field: string, params?: Record<string, unknown>) {
  return tryDescriptorText(descriptor, field, params) ?? translate(`tools.actions.default.${field}`, params);
}

function categoryText(category: ToolDisplayCategory) {
  return translate(`tools.categories.${category}`);
}

function defaultActionText(status: AgentToolStatus) {
  return translate(`tools.status.${status}`);
}

function normalizeToolName(name: string) {
  const trimmed = (name || "").trim();
  return trimmed || "unknown_tool";
}

function toolKey(name: string) {
  return normalizeToolName(name).toLowerCase();
}

/**
 * ExecuteTool 包装了真实工具调用，从 input JSON 中提取内部工具名。
 * 返回 displayName 为核心工具名，同时附加内部工具名：如 "执行工具 → ReadFile"
 * 同时返回解析后的内部 input（args 字段），用于生成 targeted 描述。
 */
export function unwrapDeferredTool(tool: AgentToolCallView): { displayName: string; innerName: string | null; input: Record<string, unknown> | null } {
  const name = normalizeToolName(tool.name);
  if (toolKey(name) !== "executetool") {
    return { displayName: name, innerName: null, input: parseInputSummary(tool.input) };
  }
  const parsed = parseInputSummary(tool.input);
  if (parsed && typeof parsed.name === "string" && parsed.name.trim()) {
    const innerName = parsed.name.trim();
    const innerInput = parsed.args && typeof parsed.args === "object" && !Array.isArray(parsed.args)
      ? parsed.args as Record<string, unknown>
      : parsed;
    const deferredLabel = translate("tools.deferred.label");
    return { displayName: `${deferredLabel} → ${innerName}`, innerName, input: innerInput };
  }
  return { displayName: name, innerName: null, input: parsed };
}

/**
 * 统一解包延迟工具（ExecuteTool），返回用于描述符查表与目标提取的规范化工具视图。
 * 避免 buildActionSummary / createToolCallGroup 漏解包导致误落 default 描述符或分组分类错误。
 */
function resolveDisplayTool(tool: AgentToolCallView): { lookupName: string; lookupTool: AgentToolCallView } {
  const unwrapped = unwrapDeferredTool(tool);
  if (unwrapped.innerName) {
    return {
      lookupName: unwrapped.innerName,
      lookupTool: {
        ...tool,
        name: unwrapped.innerName,
        input: unwrapped.input ? JSON.stringify(unwrapped.input) : tool.input,
      },
    };
  }
  return { lookupName: tool.name, lookupTool: tool };
}

function hasDependencyUpdate(tools: AgentToolCallView[]) {
  return tools.some((tool) => {
    const text = `${tool.input || ""}\n${tool.output || ""}`.toLowerCase();
    return (
      text.includes("add_blocked_by") ||
      text.includes("add_blocks") ||
      text.includes("blockedby") ||
      text.includes("blocked_by") ||
      text.includes("dependency") ||
      text.includes("dependencies") ||
      text.includes("依赖") ||
      // ⚠️ 不要删：`渚濊禆` 是「依赖」的 UTF-8 字节被按 GBK 解码后的样子。
      // 后端只有一处 GBK 解码 —— `file_tools/common.rs::decode_text` 在**严格 UTF-8 校验失败**时
      // 会整篇按 GBK 重解，一个坏字节就能把全文中文变成这种乱码（静默、不报错）。
      // 所以运行时确实可能收到乱码；删掉这行会让兜底静默失效。根治前两条并存。
      text.includes("渚濊禆")
    );
  });
}

function descriptorForTools(name: string, tools: AgentToolCallView[] = []): ToolDescriptor {
  const key = toolKey(name);
  if (key === "updatetask" && hasDependencyUpdate(tools)) {
    return TASK_DEPENDENCY_DESCRIPTOR;
  }
  return TOOL_DESCRIPTORS[key] ?? DEFAULT_DESCRIPTOR;
}

function groupingKeyForTool(tool: AgentToolCallView) {
  const { innerName } = unwrapDeferredTool(tool);
  const lookupName = innerName ?? tool.name;
  const descriptor = descriptorForTools(lookupName, [tool]);
  return descriptor.category === "other" ? `other:${toolKey(lookupName)}` : descriptor.category;
}

function actionKeyForTool(tool: AgentToolCallView) {
  const { innerName } = unwrapDeferredTool(tool);
  const lookupName = innerName ?? tool.name;
  const descriptor = descriptorForTools(lookupName, [tool]);
  return `${descriptor.category}:${descriptor.key}`;
}

function actionVerb(descriptor: ToolDescriptor, status: AgentToolStatus) {
  return descriptorText(descriptor, `${status}Verb`);
}

function phraseWithoutCount(descriptor: ToolDescriptor, status: AgentToolStatus) {
  return descriptorText(descriptor, `${status}Phrase`);
}

function formatCount(count: number, unit: string) {
  return translate("tools.summary.count", { count, unit: unit || translate("tools.units.time") });
}

function commandFromInput(tool: AgentToolCallView) {
  const input = parseInputSummary(tool.input);
  if (!input || typeof input !== "object" || Array.isArray(input)) return null;

  if (typeof input.command === "string" && input.command.trim()) {
    return input.command.trim();
  }

  if (Array.isArray(input.args) && input.args.length) {
    const args = input.args
      .filter((item): item is string => typeof item === "string")
      .map((item) => item.trim())
      .filter(Boolean);
    if (args.length) return `git ${args.join(" ")}`;
  }

  return null;
}

function labelTargetFromInput(tool: AgentToolCallView) {
  const input = parseInputSummary(tool.input);
  if (!input || typeof input !== "object" || Array.isArray(input)) return null;

  const candidates = [
    "name",
    "title",
    "path",
    "notebook_path",
    "pattern",
    "symbol",
    "query",
    "server",
    "uri",
    "filename",
    "section",
    "mode",
    "dir",
    "task_id",
    "id",
  ];
  for (const key of candidates) {
    const value = input[key];
    if (typeof value === "string" && value.trim()) return value.trim();
    if (typeof value === "number" && Number.isFinite(value)) return String(value);
  }
  return null;
}

function parseInputSummary(summary?: string): Record<string, unknown> | null {
  if (!summary) return null;
  const trimmed = summary.trim();
  if (!trimmed || trimmed.endsWith("...")) return null;
  try {
    const parsed = JSON.parse(trimmed);
    return parsed && typeof parsed === "object" && !Array.isArray(parsed)
      ? (parsed as Record<string, unknown>)
      : null;
  } catch {
    return null;
  }
}

function commandSentence(tool: AgentToolCallView, descriptor: ToolDescriptor, status: AgentToolStatus) {
  if (descriptor.key === "stopBackgroundCommand") {
    const target = labelTargetFromInput(tool);
    if (!target) return null;
    return tryDescriptorText(descriptor, `${status}Target`, { target });
  }

  const command = commandFromInput(tool);
  if (!command) return null;

  if (descriptor.key === "checkBackgroundCommand") {
    return tryDescriptorText(descriptor, `${status}Phrase`);
  }

  // 与 targetedSentence 共用 tryDescriptorText 存在性检查：若未定义 *Target 键返回 null 回退通用短语，绝不裸露键名
  return tryDescriptorText(descriptor, `${status}Target`, { command });
}

function targetedSentence(tool: AgentToolCallView, descriptor: ToolDescriptor, status: AgentToolStatus) {
  if (descriptor.category === "command") {
    return commandSentence(tool, descriptor, status);
  }

  // 文件/搜索/系统类工具：提取目标路径/名称；先通过 tryDescriptorText 校验词条存在，零缺键告警
  const target = labelTargetFromInput(tool);
  if (target) {
    return tryDescriptorText(descriptor, `${status}Target`, { target });
  }

  return null;
}

export function aggregateToolStatus(tools: AgentToolCallView[]): AgentToolStatus {
  if (tools.some((tool) => tool.status === "error")) return "error";
  if (tools.some((tool) => tool.status === "running")) return "running";
  if (tools.some((tool) => tool.status === "pending")) return "pending";
  return "completed";
}

function buildActionSummary(tools: AgentToolCallView[]): ToolActionSummary {
  const first = tools[0];
  const resolvedFirst = first ? resolveDisplayTool(first) : null;
  const resolvedTools = tools.map((tool) => resolveDisplayTool(tool).lookupTool);
  const descriptor = descriptorForTools(resolvedFirst?.lookupName ?? "", resolvedTools);
  const status = aggregateToolStatus(tools);
  const count = tools.length;
  const singleTargeted =
    count === 1 && resolvedFirst
      ? targetedSentence(resolvedFirst.lookupTool, descriptor, status)
      : null;
  const completed = tools.filter((tool) => tool.status === "completed").length;
  const verb = actionVerb(descriptor, status);
  const unit = descriptorText(descriptor, "unit");
  const countLabel =
    status === "running" && completed > 0 && completed < count
      ? translate("tools.summary.progress", { completed, count, unit })
      : count > 1
        ? formatCount(count, unit)
        : "";
  const summary = singleTargeted ?? (countLabel ? translate("tools.summary.verbCount", { verb, count: countLabel }) : phraseWithoutCount(descriptor, status));
  const names = Array.from(new Set(tools.map((tool) => normalizeToolName(tool.name))));

  return {
    key: actionKeyForTool(first),
    label: descriptorText(descriptor, "action"),
    status,
    count,
    unit,
    summary,
    names,
  };
}

function buildActionSummaries(tools: AgentToolCallView[]) {
  const buckets = new Map<string, AgentToolCallView[]>();

  tools.forEach((tool) => {
    const key = actionKeyForTool(tool);
    const bucket = buckets.get(key);
    if (bucket) {
      bucket.push(tool);
    } else {
      buckets.set(key, [tool]);
    }
  });

  return Array.from(buckets.values()).map(buildActionSummary);
}

function summarizeGroup(actions: ToolActionSummary[]) {
  return actions.map((action) => action.summary).join(translate("tools.summary.separator"));
}

export function createToolCallGroup(tools: AgentToolCallView[]): ToolCallGroup {
  const firstTool = tools[0];
  const resolvedFirst = firstTool ? resolveDisplayTool(firstTool) : null;
  const resolvedTools = tools.map((tool) => resolveDisplayTool(tool).lookupTool);
  const descriptor = descriptorForTools(resolvedFirst?.lookupName ?? "", resolvedTools);
  const category = descriptor.category;
  const actions = buildActionSummaries(tools);
  const timestamps = tools.map((tool) => tool.timestamp || 0);
  const updates = tools.map((tool) => tool.updatedAt || tool.timestamp || 0);
  const timestamp = timestamps.length ? Math.min(...timestamps) : 0;
  const updatedAt = updates.length ? Math.max(...updates) : timestamp;
  const key = firstTool ? groupingKeyForTool(firstTool) : "other:empty";

  return {
    id: `${key}-${firstTool?.id ?? "empty"}`,
    key,
    name: firstTool ? normalizeToolName(firstTool.name) : "unknown_tool",
    category,
    categoryLabel: categoryText(category),
    tools,
    actions,
    status: aggregateToolStatus(tools),
    count: tools.length,
    timestamp,
    updatedAt,
    summary: summarizeGroup(actions),
  };
}

export function canMergeToolGroups(a: ToolCallGroup, b: ToolCallGroup) {
  const firstA = a.tools[0];
  const firstB = b.tools[0];
  // Loop ids can advance while one logical task batch is still streaming.
  return Boolean(firstA && firstB && a.key === b.key);
}

export function mergeToolGroups(a: ToolCallGroup, b: ToolCallGroup) {
  return createToolCallGroup([...a.tools, ...b.tools]);
}

export function groupAdjacentToolCalls(tools: AgentToolCallView[]): ToolCallGroup[] {
  const groups: ToolCallGroup[] = [];

  tools.forEach((tool) => {
    const next = createToolCallGroup([tool]);
    const previous = groups[groups.length - 1];

    if (previous && canMergeToolGroups(previous, next)) {
      groups[groups.length - 1] = mergeToolGroups(previous, next);
      return;
    }

    groups.push(next);
  });

  return groups;
}

export function toolActionLabel(name: string, status: AgentToolStatus, tool?: AgentToolCallView) {
  // ExecuteTool: 用内部工具名查找 descriptor 和 targeted 描述
  const unwrapped = tool ? unwrapDeferredTool(tool) : null;
  const lookupName = unwrapped?.innerName ?? name;
  const lookupTool = unwrapped?.innerName && tool
    ? { ...tool, name: unwrapped.innerName, input: unwrapped.input ? JSON.stringify(unwrapped.input) : tool.input }
    : tool;
  const descriptor = descriptorForTools(lookupName, lookupTool ? [lookupTool] : []);
  const targeted = lookupTool ? targetedSentence(lookupTool, descriptor, status) : null;
  if (targeted) return targeted;
  return TOOL_DESCRIPTORS[toolKey(lookupName)]
    ? phraseWithoutCount(descriptor, status)
    : defaultActionText(status);
}

export function toolGroupTitle(group: ToolCallGroup) {
  return group.categoryLabel;
}

export function toolCategoryLabel(name: string) {
  const descriptor = descriptorForTools(name);
  return categoryText(descriptor.category);
}

/**
 * 按工具名取展示分类，供执行时间线选行首图标。
 * 调用方若拿到的是 ExecuteTool 包装（延迟工具），先 unwrapDeferredTool。
 */
export function toolDisplayCategory(name: string): ToolDisplayCategory {
  return descriptorForTools(name).category;
}

export function toolGroupActionLabel(group: ToolCallGroup) {
  return group.summary || defaultActionText(group.status);
}

export function toolActionCountLabel(action: ToolActionSummary) {
  return action.count > 1 ? translate("tools.summary.actionCount", { action: action.label, count: action.count }) : action.label;
}

export function summarizeToolGroupsForPanel(groups: ToolCallGroup[], totalCount: number) {
  if (!groups.length) return translate("execution.noToolActivity");
  // 优先展示具体工具操作摘要（如"读取 main.rs"），而非笼统分类标签（如"文件操作"）
  const summaries: string[] = [];
  for (const group of groups) {
    for (const action of group.actions) {
      if (action.summary) summaries.push(action.summary);
    }
  }
  if (summaries.length > 0) {
    const sep = translate("tools.summary.labelSeparator");
    const visible = summaries.slice(0, 4).join(sep);
    const text = summaries.length > 4
      ? translate("tools.summary.moreCategories", { count: summaries.length })
      : visible;
    return translate("tools.summary.panel", { categories: text, count: totalCount });
  }
  // 回退：无具体摘要时用分类标签
  const labels = Array.from(new Set(groups.map((group) => group.categoryLabel)));
  const visible = labels.slice(0, 3).join(translate("tools.summary.labelSeparator"));
  return translate("tools.summary.panel", { categories: visible, count: totalCount });
}

/** 将全局参数/输出截断为摘要文本（前端自行控制显示长度）*/
export function truncateToolContent(content: string | undefined, maxLen = 120): string {
  if (!content) return "";
  const s = content.trim();
  if (s.length <= maxLen) return s;
  return s.slice(0, maxLen) + "...";
}

export function hasToolDetails(tool: AgentToolCallView) {
  return Boolean(tool.input || tool.output || tool.error || tool.logs.length);
}

export function hasToolGroupDetails(group: ToolCallGroup) {
  // error 分组一律算「有内容」：失败本身就是要看的事件。
  // 后端可能只落了失败状态、没有参数/输出/错误文本，若只按正文判断，
  // 这种分组会被认为无可展开内容，折叠入口与自动展开（见 shouldOpenToolGroup）全部失效。
  // 与 ExecutionTimeline 的 rowExpandable 保持同一口径。
  return group.status === "error" || group.count > 1 || group.actions.length > 0 || group.tools.some(hasToolDetails);
}

export function isSubAgentToolName(name: string) {
  const normalized = toolKey(name);
  return normalized === "runsubagent" || normalized.includes("subagent");
}

export function isSubAgentToolGroup(group: ToolCallGroup) {
  return group.category === "subagent" || group.tools.some((tool) => isSubAgentToolName(tool.name));
}

export function shouldOpenToolGroup(group: ToolCallGroup, _mode: AgentDisplayMode) {
  // 折叠口径（2026-11 改造后）：**行内一律不自展开**。
  //   - 没正文的分组不展开（展开也是空白）；
  //   - error 分组展开，失败现场是用户必须看到的信息；
  //   - 其余情况（运行中 / 待定 / 已完成 / 开发者模式）全部收起，由用户自己点开。
  // 原先的「开发者模式始终展开」与「用户模式运行中展开」两条分支已删除：
  // 那两条会把工具细节无条件铺开，与“外层由开关控制、行内由用户控制”的新口径冲突。
  //
  // 为什么还留着 mode 形参（以 `_` 开头是因为 tsconfig 开了 noUnusedParameters）：
  // 调用方（ToolCallGroup）仍按 (group, mode) 两参调用，保留位置便于将来再引入
  // 按视图区分的口径时不用改签名；而且它清楚标出了“这里曾经与视图相关”。
  if (!hasToolGroupDetails(group)) return false;
  return group.status === "error";
}
