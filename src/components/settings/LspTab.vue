<!--
# LspTab.vue — 设置面板「语言服务（LSP）」管理页签

展示并管理本地外部 LSP Server：
- 全局总开关、最大活跃进程数（LRU 上限）、空闲自动回收时长与当前运行实例释放；
- 支持 TypeScript / Rust / Python / Java / Go / C++ 六语言三级探测状态、单语言开关、受管一键安装/卸载、实时安装日志，以及带原生快捷选择与异步防抖校验的自定义路径配置。
-->
<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import type { UnlistenFn } from "@tauri-apps/api/event";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import {
  getLspStatus,
  installLspServer,
  listenTyped,
  restartLspServers,
  saveLspSettings,
  startLspServer,
  stopLspServer,
  uninstallLspServer,
  validateLspPath,
} from "../../api";
import { useSessionStore } from "../../stores/session";
import { extractCommandErrorMessage } from "../../utils/commandError";
import type {
  ActiveLspInstanceView,
  LspLanguageOverride,
  LspLanguageStatusView,
  LspPathValidation,
  LspSettings,
  LspStatusResponse,
} from "../../types";

const session = useSessionStore();
const sessionWorkspace = computed(() => (session.workingDirectory || "").trim());
/** 当前在设置页中选中的操作目标项目（默认跟随当前会话项目，可在活跃项目列表单击切换） */
const selectedWorkspace = ref(sessionWorkspace.value);
const targetWorkspace = computed(() => (selectedWorkspace.value || sessionWorkspace.value).trim());

watch(sessionWorkspace, (next, prev) => {
  if (!selectedWorkspace.value || normalizePathKey(selectedWorkspace.value) === normalizePathKey(prev || "")) {
    selectedWorkspace.value = next;
  }
});

const loading = ref(false);
const saving = ref(false);
const errorText = ref("");
const statusData = ref<LspStatusResponse | null>(null);
const installingLang = ref<string | null>(null);
const togglingLang = ref<string | null>(null);
const installLogs = ref<Record<string, string[]>>({});
const editingPathLang = ref<string | null>(null);
const customPathDraft = ref("");
const javaHomeDraft = ref("");
const javaMemDraft = ref<number>(1024);

interface PathFieldCheckState {
  checking: boolean;
  result: LspPathValidation | null;
}

const customPathCheck = ref<PathFieldCheckState>({ checking: false, result: null });
const javaHomeCheck = ref<PathFieldCheckState>({ checking: false, result: null });

/** 防抖定时器与请求递增序号：确保不禁用输入的同时，晚到的旧校验响应不会覆盖最新输入 */
let customPathTimer: ReturnType<typeof setTimeout> | null = null;
let javaHomeTimer: ReturnType<typeof setTimeout> | null = null;
let customPathSeq = 0;
let javaHomeSeq = 0;

let unlistenProgress: UnlistenFn | null = null;

function resetPathChecks() {
  if (customPathTimer) {
    clearTimeout(customPathTimer);
    customPathTimer = null;
  }
  if (javaHomeTimer) {
    clearTimeout(javaHomeTimer);
    javaHomeTimer = null;
  }
  customPathSeq += 1;
  javaHomeSeq += 1;
  customPathCheck.value = { checking: false, result: null };
  javaHomeCheck.value = { checking: false, result: null };
}

function schedulePathValidation(
  langId: string,
  field: "customPath" | "javaHome",
  rawPath: string,
  immediate = false,
) {
  if (field === "javaHome") {
    if (javaHomeTimer) {
      clearTimeout(javaHomeTimer);
      javaHomeTimer = null;
    }
    javaHomeSeq += 1;
    const seq = javaHomeSeq;
    if (!rawPath.trim()) {
      javaHomeCheck.value = { checking: false, result: null };
      return;
    }
    const run = async () => {
      javaHomeCheck.value = { checking: true, result: null };
      try {
        const res = await validateLspPath(langId, "javaHome", rawPath);
        if (seq !== javaHomeSeq || editingPathLang.value !== langId) return;
        javaHomeCheck.value = { checking: false, result: res };
      } catch (err) {
        if (seq !== javaHomeSeq || editingPathLang.value !== langId) return;
        javaHomeCheck.value = {
          checking: false,
          result: {
            valid: false,
            level: "error",
            message: extractCommandErrorMessage(err),
          },
        };
      }
    };
    if (immediate) {
      void run();
    } else {
      javaHomeCheck.value = { checking: false, result: null };
      javaHomeTimer = setTimeout(() => {
        javaHomeTimer = null;
        void run();
      }, 400);
    }
    return;
  }

  if (customPathTimer) {
    clearTimeout(customPathTimer);
    customPathTimer = null;
  }
  customPathSeq += 1;
  const seq = customPathSeq;
  if (!rawPath.trim()) {
    customPathCheck.value = { checking: false, result: null };
    return;
  }
  const run = async () => {
    customPathCheck.value = { checking: true, result: null };
    try {
      const res = await validateLspPath(langId, "customPath", rawPath);
      if (seq !== customPathSeq || editingPathLang.value !== langId) return;
      customPathCheck.value = { checking: false, result: res };
    } catch (err) {
      if (seq !== customPathSeq || editingPathLang.value !== langId) return;
      customPathCheck.value = {
        checking: false,
        result: {
          valid: false,
          level: "error",
          message: extractCommandErrorMessage(err),
        },
      };
    }
  };
  if (immediate) {
    void run();
  } else {
    customPathCheck.value = { checking: false, result: null };
    customPathTimer = setTimeout(() => {
      customPathTimer = null;
      void run();
    }, 400);
  }
}

function onCustomPathInput(langId: string) {
  schedulePathValidation(langId, "customPath", customPathDraft.value, false);
}

function onJavaHomeInput(langId: string) {
  schedulePathValidation(langId, "javaHome", javaHomeDraft.value, false);
}

async function pickPath(
  langId: string,
  field: "customPath" | "javaHome",
  directory: boolean,
) {
  const currentVal = (field === "javaHome" ? javaHomeDraft.value : customPathDraft.value).trim();
  const title =
    field === "javaHome"
      ? "选择 JDK 17+ 根目录"
      : langId === "java"
        ? directory
          ? "选择本地 jdtls 解压根目录"
          : "选择本地 jdtls 启动脚本"
        : "选择本地语言服务可执行文件";
  try {
    const selected = await openDialog({
      directory,
      multiple: false,
      title,
      defaultPath: currentVal || undefined,
    });
    if (typeof selected !== "string" || !selected.trim()) {
      return;
    }
    if (field === "javaHome") {
      javaHomeDraft.value = selected;
    } else {
      customPathDraft.value = selected;
    }
    schedulePathValidation(langId, field, selected, true);
  } catch (err) {
    errorText.value = extractCommandErrorMessage(err);
  }
}

const isPathValidating = computed(
  () =>
    customPathCheck.value.checking ||
    (editingPathLang.value === "java" && javaHomeCheck.value.checking),
);

const hasPathValidationError = computed(
  () =>
    customPathCheck.value.result?.valid === false ||
    (editingPathLang.value === "java" && javaHomeCheck.value.result?.valid === false),
);

async function refreshStatus() {
  loading.value = true;
  errorText.value = "";
  try {
    statusData.value = await getLspStatus();
  } catch (err) {
    errorText.value = extractCommandErrorMessage(err);
  } finally {
    loading.value = false;
  }
}

async function saveSettings(next: LspSettings): Promise<boolean> {
  saving.value = true;
  errorText.value = "";
  try {
    statusData.value = await saveLspSettings(next);
    return true;
  } catch (err) {
    errorText.value = extractCommandErrorMessage(err);
    return false;
  } finally {
    saving.value = false;
  }
}

function cloneSettings(): LspSettings {
  const cur = statusData.value?.settings;
  return {
    enabled: cur?.enabled ?? true,
    maxActiveServers: cur?.maxActiveServers ?? 2,
    idleTimeoutSecs: cur?.idleTimeoutSecs ?? 600,
    languages: Object.fromEntries(
      Object.entries(cur?.languages ?? {}).map(([k, v]) => [
        k,
        {
          enabled: v?.enabled ?? true,
          customPath: v?.customPath,
          javaHome: v?.javaHome,
          jvmMaxMemoryMb: v?.jvmMaxMemoryMb,
        },
      ]),
    ),
  };
}

function toggleGlobalEnabled(ev: Event) {
  const checked = (ev.target as HTMLInputElement).checked;
  const next = cloneSettings();
  next.enabled = checked;
  void saveSettings(next);
}

function updateMaxServers(ev: Event) {
  const val = Number((ev.target as HTMLSelectElement).value);
  const next = cloneSettings();
  next.maxActiveServers = val;
  void saveSettings(next);
}

function updateIdleTimeout(ev: Event) {
  const val = Number((ev.target as HTMLSelectElement).value);
  const next = cloneSettings();
  next.idleTimeoutSecs = val;
  void saveSettings(next);
}

function toggleLanguageEnabled(lang: LspLanguageStatusView, ev: Event) {
  const checked = (ev.target as HTMLInputElement).checked;
  const next = cloneSettings();
  const prev: LspLanguageOverride = next.languages[lang.language] ?? { enabled: true };
  next.languages[lang.language] = { ...prev, enabled: checked };
  void saveSettings(next);
}

function openCustomPathEditor(lang: LspLanguageStatusView) {
  if (editingPathLang.value === lang.language) {
    editingPathLang.value = null;
    resetPathChecks();
    return;
  }
  resetPathChecks();
  editingPathLang.value = lang.language;
  customPathDraft.value = lang.customPath ?? "";
  if (lang.language === "java") {
    javaHomeDraft.value = lang.javaHome ?? "";
    javaMemDraft.value = lang.jvmMaxMemoryMb ?? 1024;
    if (javaHomeDraft.value.trim()) {
      schedulePathValidation(lang.language, "javaHome", javaHomeDraft.value, true);
    }
  }
  if (customPathDraft.value.trim()) {
    schedulePathValidation(lang.language, "customPath", customPathDraft.value, true);
  }
}

async function saveCustomPath(langId: string) {
  if (hasPathValidationError.value || isPathValidating.value) {
    return;
  }
  const next = cloneSettings();
  const prev: LspLanguageOverride = next.languages[langId] ?? { enabled: true };
  const trimmed = customPathDraft.value.trim();
  const updated: LspLanguageOverride = {
    ...prev,
    customPath: trimmed ? trimmed : undefined,
  };
  if (langId === "java") {
    const trimmedJava = javaHomeDraft.value.trim();
    updated.javaHome = trimmedJava ? trimmedJava : undefined;
    updated.jvmMaxMemoryMb = javaMemDraft.value;
  }
  next.languages[langId] = updated;
  const ok = await saveSettings(next);
  if (ok) {
    editingPathLang.value = null;
    resetPathChecks();
  }
}

async function handleInstall(langId: string) {
  installingLang.value = langId;
  installLogs.value = { ...installLogs.value, [langId]: [] };
  errorText.value = "";
  try {
    statusData.value = await installLspServer(langId);
  } catch (err) {
    errorText.value = extractCommandErrorMessage(err);
  } finally {
    installingLang.value = null;
  }
}

async function handleUninstall(langId: string) {
  saving.value = true;
  errorText.value = "";
  try {
    statusData.value = await uninstallLspServer(langId);
  } catch (err) {
    errorText.value = extractCommandErrorMessage(err);
  } finally {
    saving.value = false;
  }
}

async function handleRestartAll() {
  saving.value = true;
  errorText.value = "";
  try {
    statusData.value = await restartLspServers();
  } catch (err) {
    errorText.value = extractCommandErrorMessage(err);
  } finally {
    saving.value = false;
  }
}

function normalizePathKey(raw: string): string {
  const cleaned = (raw || "").replace(/\\/g, "/").replace(/\/+$/, "").trim();
  if (/^[a-zA-Z]:/.test(cleaned)) {
    return cleaned.toLowerCase();
  }
  return cleaned;
}

function projectNameFromPath(raw: string): string {
  const cleaned = (raw || "").replace(/\\/g, "/").replace(/\/+$/, "");
  const idx = cleaned.lastIndexOf("/");
  return idx >= 0 ? cleaned.slice(idx + 1) : cleaned || raw;
}

interface ActiveProjectGroup {
  key: string;
  workspaceRoot: string;
  projectName: string;
  instances: ActiveLspInstanceView[];
}

/** 将活跃进程按项目目录分组，避免同一项目重复占据多行 */
const groupedActiveProjects = computed<ActiveProjectGroup[]>(() => {
  const list = statusData.value?.activeInstances ?? [];
  const map = new Map<string, ActiveProjectGroup>();
  const ordered: ActiveProjectGroup[] = [];
  for (const inst of list) {
    const key = normalizePathKey(inst.workspaceRoot);
    let group = map.get(key);
    if (!group) {
      group = {
        key,
        workspaceRoot: inst.workspaceRoot,
        projectName: projectNameFromPath(inst.workspaceRoot),
        instances: [],
      };
      map.set(key, group);
      ordered.push(group);
    }
    group.instances.push(inst);
  }
  return ordered;
});

function isSelectedProject(workspaceRoot: string): boolean {
  const targetKey = normalizePathKey(targetWorkspace.value);
  return Boolean(targetKey && normalizePathKey(workspaceRoot) === targetKey);
}

function selectTargetWorkspace(workspaceRoot: string) {
  selectedWorkspace.value = workspaceRoot;
}

/** 严格匹配「当前选中目标项目 + 指定语言」的活跃实例 */
function activeInstanceFor(langId: string): ActiveLspInstanceView | undefined {
  const curKey = normalizePathKey(targetWorkspace.value);
  if (!curKey) return undefined;
  return statusData.value?.activeInstances.find(
    (inst) => inst.language === langId && normalizePathKey(inst.workspaceRoot) === curKey,
  );
}

async function handleStartServer(langId: string) {
  if (!targetWorkspace.value) {
    errorText.value = "请先打开一个已绑定项目的会话后再手动启动语言服务";
    return;
  }
  togglingLang.value = `${langId}:${targetWorkspace.value}`;
  errorText.value = "";
  try {
    statusData.value = await startLspServer(langId, targetWorkspace.value);
  } catch (err) {
    errorText.value = extractCommandErrorMessage(err);
  } finally {
    togglingLang.value = null;
  }
}

async function handleStopServer(langId: string, workspaceRoot?: string) {
  const targetWs = workspaceRoot ?? targetWorkspace.value;
  togglingLang.value = `${langId}:${targetWs}`;
  errorText.value = "";
  try {
    statusData.value = await stopLspServer(langId, targetWs || undefined);
  } catch (err) {
    errorText.value = extractCommandErrorMessage(err);
  } finally {
    togglingLang.value = null;
  }
}

function formatSize(bytes: number): string {
  if (bytes <= 0) return "";
  if (bytes < 1024 * 1024) return `${Math.max(1, Math.round(bytes / 1024))} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

function statusBadgeText(lang: LspLanguageStatusView): string {
  switch (lang.status) {
    case "ready_custom":
      return "自定义路径就绪";
    case "ready_system":
      return "系统已就绪";
    case "ready_managed": {
      const size = formatSize(lang.managedSizeBytes);
      return size ? `受管已安装 · ${size}` : "受管已安装";
    }
    case "missing_runtime":
      return "缺少前置环境";
    default:
      return "未安装";
  }
}

function statusBadgeClass(status: string): string {
  if (status.startsWith("ready_")) return "badge-ready";
  if (status === "missing_runtime") return "badge-warn";
  return "badge-muted";
}

onMounted(async () => {
  await refreshStatus();
  try {
    unlistenProgress = await listenTyped("lsp-install-progress", (ev) => {
      const { language, message } = ev.payload;
      const prev = installLogs.value[language] ?? [];
      const next = [...prev.slice(-24), message];
      installLogs.value = { ...installLogs.value, [language]: next };
    });
  } catch {
    // 测试或非 Tauri 环境忽略
  }
});

onBeforeUnmount(() => {
  resetPathChecks();
  unlistenProgress?.();
  unlistenProgress = null;
});
</script>

<template>
  <div class="lsp-tab">
    <div v-if="errorText" class="lsp-error-banner">{{ errorText }}</div>

    <!-- 顶部总览与进程池控制 -->
    <div class="setting-card">
      <div class="card-header">
        <h4>语言服务（LSP）引擎</h4>
        <button
          type="button"
          class="lsp-secondary-btn"
          :disabled="loading || saving"
          @click="refreshStatus"
        >
          刷新探测
        </button>
      </div>
      <p class="lsp-intro">
        接入本地外部语言服务器后，代码定义跳转、引用查找与骨架提取将获得编译器级精度，且写文件后自动附带实时编译报错；未安装时无感降级回正则搜索。
      </p>

      <div v-if="statusData" class="lsp-control-grid">
        <div class="lsp-control-row">
          <div class="lsp-control-meta">
            <span class="lsp-control-title">启用 LSP 语义增强</span>
            <span class="lsp-control-desc">仅在绑定项目的会话中按需懒启动，独立对话不启动</span>
          </div>
          <label class="lsp-switch">
            <input
              type="checkbox"
              :checked="statusData.settings.enabled"
              :disabled="saving"
              @change="toggleGlobalEnabled"
            />
            <span class="lsp-slider" />
          </label>
        </div>

        <div class="lsp-control-row">
          <div class="lsp-control-meta">
            <span class="lsp-control-title">最大同时活跃进程数（LRU 上限）</span>
            <span class="lsp-control-desc">超出上限自动关闭最久未使用的语言服务器，严格控制内存</span>
          </div>
          <select
            class="lsp-select"
            :value="statusData.settings.maxActiveServers"
            :disabled="saving"
            @change="updateMaxServers"
          >
            <option :value="1">1 个实例</option>
            <option :value="2">2 个实例（推荐）</option>
            <option :value="3">3 个实例</option>
            <option :value="4">4 个实例</option>
          </select>
        </div>

        <div class="lsp-control-row">
          <div class="lsp-control-meta">
            <span class="lsp-control-title">空闲自动回收时间</span>
            <span class="lsp-control-desc">长时间无语义查询时自动销毁后台子进程</span>
          </div>
          <select
            class="lsp-select"
            :value="statusData.settings.idleTimeoutSecs"
            :disabled="saving"
            @change="updateIdleTimeout"
          >
            <option :value="300">5 分钟</option>
            <option :value="600">10 分钟（推荐）</option>
            <option :value="900">15 分钟</option>
            <option :value="1800">30 分钟</option>
          </select>
        </div>

        <div class="lsp-control-row">
          <div class="lsp-control-meta">
            <span class="lsp-control-title">
              当前活跃进程：{{ statusData.activeInstances.length }} 个
            </span>
            <span v-if="statusData.activeInstances.length === 0" class="lsp-control-desc">
              当前无运行中的 LSP 子进程（按需懒启动）
            </span>
          </div>
          <button
            type="button"
            class="lsp-secondary-btn"
            :disabled="saving || statusData.activeInstances.length === 0"
            @click="handleRestartAll"
          >
            释放全部进程
          </button>
        </div>

        <!-- 按项目分组展示活跃 LSP 实例；单击项目名切换下方语言服务的启停目标 -->
        <div v-if="groupedActiveProjects.length > 0" class="lsp-project-groups">
          <div
            v-for="group in groupedActiveProjects"
            :key="group.key"
            class="lsp-project-group"
            :class="{ selected: isSelectedProject(group.workspaceRoot) }"
          >
            <button
              type="button"
              class="lsp-project-group-head"
              :title="`点击切换下方操作目标到 ${group.workspaceRoot}`"
              @click="selectTargetWorkspace(group.workspaceRoot)"
            >
              <span class="lsp-project-head-left">
                <span class="lsp-active-project">{{ group.projectName }}</span>
                <span class="lsp-active-path">{{ group.workspaceRoot }}</span>
              </span>
              <span
                class="lsp-project-select-tag"
                :class="{ active: isSelectedProject(group.workspaceRoot) }"
              >
                {{ isSelectedProject(group.workspaceRoot) ? "正在管理" : "点击管理" }}
              </span>
            </button>
            <div class="lsp-project-chips">
              <div
                v-for="inst in group.instances"
                :key="`${inst.language}:${inst.workspaceRoot}`"
                class="lsp-instance-chip"
              >
                <span class="chip-dot" :class="{ indexing: inst.indexing }" />
                <span class="chip-name">{{ inst.serverName }}</span>
                <span class="chip-state">{{ inst.indexing ? "索引中" : "运行中" }}</span>
                <button
                  type="button"
                  class="chip-stop-btn"
                  title="停止此实例"
                  aria-label="停止此实例"
                  :disabled="togglingLang !== null || saving"
                  @click.stop="handleStopServer(inst.language, inst.workspaceRoot)"
                >
                  ×
                </button>
              </div>
            </div>
          </div>
        </div>
      </div>
    </div>

    <!-- 各语言服务列表 -->
    <div v-if="statusData" class="setting-card">
      <div class="card-header">
        <h4>
          支持的语言服务
          <span v-if="targetWorkspace" class="lsp-current-ws-tag" :title="targetWorkspace">
            操作项目：{{ projectNameFromPath(targetWorkspace) }}
          </span>
        </h4>
        <button
          v-if="
            sessionWorkspace &&
            normalizePathKey(targetWorkspace) !== normalizePathKey(sessionWorkspace)
          "
          type="button"
          class="lsp-secondary-btn"
          @click="selectTargetWorkspace(sessionWorkspace)"
        >
          切回当前会话
        </button>
      </div>
      <div class="lsp-lang-list">
        <div
          v-for="lang in statusData.languages"
          :key="lang.language"
          class="lsp-lang-item"
        >
          <div class="lsp-lang-main">
            <div class="lsp-lang-info">
              <div class="lsp-lang-title-row">
                <span class="lsp-lang-name">{{ lang.displayName }}</span>
                <code class="lsp-server-name">{{ lang.serverName }}</code>
                <span class="lsp-badge" :class="statusBadgeClass(lang.status)">
                  {{ statusBadgeText(lang) }}
                </span>
                <span
                  v-if="activeInstanceFor(lang.language)"
                  class="lsp-badge badge-running"
                >
                  {{ activeInstanceFor(lang.language)?.indexing ? "索引中" : "运行中" }}
                </span>
              </div>
              <div v-if="lang.binaryPath" class="lsp-lang-path" :title="lang.binaryPath">
                {{ lang.binaryPath }}
              </div>
              <div v-if="lang.runtimeHint" class="lsp-lang-hint">
                {{ lang.runtimeHint }}
              </div>
              <div v-if="lang.language === 'java' && (lang.javaHome || lang.jvmMaxMemoryMb)" class="lsp-lang-meta">
                <span>JVM 内存上限：{{ (lang.jvmMaxMemoryMb ?? 1024) / 1024 }} GB</span>
                <span v-if="lang.javaHome" :title="lang.javaHome"> · JDK：{{ lang.javaHome }}</span>
              </div>
            </div>

            <div class="lsp-lang-actions">
              <button
                v-if="lang.status.startsWith('ready_') && !activeInstanceFor(lang.language)"
                type="button"
                class="lsp-primary-btn"
                :disabled="
                  togglingLang !== null ||
                  saving ||
                  !statusData.settings.enabled ||
                  !lang.enabled ||
                  !targetWorkspace
                "
                :title="
                  targetWorkspace
                    ? `在项目 (${targetWorkspace}) 中手动启动`
                    : '请先进入已绑定项目的会话后再手动启动'
                "
                @click="handleStartServer(lang.language)"
              >
                {{ togglingLang === `${lang.language}:${targetWorkspace}` ? "启动中..." : "启动" }}
              </button>
              <button
                v-if="activeInstanceFor(lang.language)"
                type="button"
                class="lsp-secondary-btn"
                :disabled="togglingLang !== null || saving"
                @click="handleStopServer(lang.language, targetWorkspace)"
              >
                {{ togglingLang === `${lang.language}:${targetWorkspace}` ? "停止中..." : "停止" }}
              </button>
              <button
                v-if="!lang.status.startsWith('ready_')"
                type="button"
                class="lsp-primary-btn"
                :disabled="installingLang !== null || lang.status === 'missing_runtime'"
                @click="handleInstall(lang.language)"
              >
                {{ installingLang === lang.language ? "安装中..." : "一键安装" }}
              </button>
              <button
                v-if="lang.managedSizeBytes > 0"
                type="button"
                class="lsp-danger-btn"
                :disabled="saving || installingLang !== null"
                @click="handleUninstall(lang.language)"
              >
                卸载
              </button>
              <button
                type="button"
                class="lsp-secondary-btn"
                :disabled="saving"
                @click="openCustomPathEditor(lang)"
              >
                {{ lang.language === "java" ? "Java 配置" : "自定义路径" }}
              </button>
              <label class="lsp-switch" title="启用/禁用该语言服务">
                <input
                  type="checkbox"
                  :checked="lang.enabled"
                  :disabled="saving || !statusData.settings.enabled"
                  @change="toggleLanguageEnabled(lang, $event)"
                />
                <span class="lsp-slider" />
              </label>
            </div>
          </div>

          <!-- 自定义路径 / Java 专属内嵌配置区 -->
          <div v-if="editingPathLang === lang.language" class="lsp-config-drawer">
            <template v-if="lang.language === 'java'">
              <div class="lsp-drawer-field">
                <label class="lsp-drawer-label">jdtls 专用 JDK 17+ 路径（可选，不影响系统默认 JDK 8）</label>
                <div class="lsp-custom-path-row">
                  <input
                    v-model="javaHomeDraft"
                    type="text"
                    class="lsp-path-input"
                    placeholder="填 JDK 17+ 根目录或 java.exe 路径（留空自动探测 JAVA_HOME / PATH）"
                    @input="onJavaHomeInput(lang.language)"
                  />
                  <button
                    type="button"
                    class="lsp-secondary-btn lsp-pick-btn"
                    @click="pickPath(lang.language, 'javaHome', true)"
                  >
                    选择目录
                  </button>
                </div>
                <div
                  v-if="javaHomeCheck.checking || javaHomeCheck.result"
                  class="lsp-path-feedback"
                  :class="
                    javaHomeCheck.checking
                      ? 'feedback-checking'
                      : `feedback-${javaHomeCheck.result?.level}`
                  "
                >
                  <template v-if="javaHomeCheck.checking">
                    <span class="lsp-inline-spinner" aria-hidden="true" />
                    <span>正在校验路径...</span>
                  </template>
                  <template v-else-if="javaHomeCheck.result">
                    <span>{{ javaHomeCheck.result.message }}</span>
                  </template>
                </div>
              </div>
              <div class="lsp-drawer-inline">
                <label class="lsp-drawer-label">JVM 最大堆内存（-Xmx）</label>
                <select v-model.number="javaMemDraft" class="lsp-select" :disabled="saving">
                  <option :value="1024">1 GB（默认 / 轻量）</option>
                  <option :value="2048">2 GB（中大型工程推荐）</option>
                  <option :value="4096">4 GB（超大型多模块工程）</option>
                </select>
              </div>
            </template>
            <div class="lsp-drawer-field">
              <label v-if="lang.language === 'java'" class="lsp-drawer-label">
                自定义本地 jdtls 路径（可选，留空走自动探测）
              </label>
              <div class="lsp-custom-path-row">
                <input
                  v-model="customPathDraft"
                  type="text"
                  class="lsp-path-input"
                  :placeholder="
                    lang.language === 'java'
                      ? '填本地 jdtls 解压根目录或启动脚本路径（留空走自动探测）'
                      : '输入本地 LSP 可执行文件绝对路径（留空则恢复自动探测）'
                  "
                  @input="onCustomPathInput(lang.language)"
                />
                <template v-if="lang.language === 'java'">
                  <button
                    type="button"
                    class="lsp-secondary-btn lsp-pick-btn"
                    @click="pickPath(lang.language, 'customPath', true)"
                  >
                    选目录
                  </button>
                  <button
                    type="button"
                    class="lsp-secondary-btn lsp-pick-btn"
                    @click="pickPath(lang.language, 'customPath', false)"
                  >
                    选文件
                  </button>
                </template>
                <button
                  v-else
                  type="button"
                  class="lsp-secondary-btn lsp-pick-btn"
                  @click="pickPath(lang.language, 'customPath', false)"
                >
                  选择文件
                </button>
                <button
                  type="button"
                  class="lsp-primary-btn"
                  :disabled="saving || hasPathValidationError || isPathValidating"
                  @click="saveCustomPath(lang.language)"
                >
                  {{ isPathValidating ? "校验中..." : "保存" }}
                </button>
              </div>
              <div
                v-if="customPathCheck.checking || customPathCheck.result"
                class="lsp-path-feedback"
                :class="
                  customPathCheck.checking
                    ? 'feedback-checking'
                    : `feedback-${customPathCheck.result?.level}`
                "
              >
                <template v-if="customPathCheck.checking">
                  <span class="lsp-inline-spinner" aria-hidden="true" />
                  <span>正在校验路径...</span>
                </template>
                <template v-else-if="customPathCheck.result">
                  <span>{{ customPathCheck.result.message }}</span>
                </template>
              </div>
            </div>
          </div>

          <!-- 安装实时日志 -->
          <div v-if="installLogs[lang.language]?.length" class="lsp-install-log">
            <div v-for="(line, idx) in installLogs[lang.language]" :key="idx" class="log-line">
              {{ line }}
            </div>
          </div>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
.lsp-tab {
  display: flex;
  flex-direction: column;
  gap: 14px;
}

.lsp-error-banner {
  padding: 8px 12px;
  border-radius: var(--radius-md);
  border: 1px solid color-mix(in srgb, var(--accent-red) 35%, transparent);
  background: color-mix(in srgb, var(--accent-red) 10%, transparent);
  color: var(--accent-red);
  font-size: 0.78rem;
}

.setting-card {
  background: var(--glass-bg-light);
  border: 1px solid var(--glass-border-subtle);
  border-radius: var(--radius-md);
  padding: 14px 16px;
}

.card-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
  margin-bottom: 10px;
}

.card-header h4 {
  margin: 0;
  font-size: 0.88rem;
  font-weight: 600;
  color: var(--text-main);
}

.lsp-intro {
  margin: 0 0 12px;
  font-size: 0.78rem;
  line-height: 1.55;
  color: var(--text-muted);
}

.lsp-lang-meta {
  margin-top: 2px;
  font-size: 0.72rem;
  color: var(--text-muted);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.lsp-config-drawer {
  display: flex;
  flex-direction: column;
  gap: 8px;
  margin-top: 8px;
  padding-top: 8px;
  border-top: 1px dashed var(--glass-border-subtle);
}

.lsp-drawer-field {
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.lsp-drawer-inline {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
}

.lsp-drawer-label {
  font-size: 0.74rem;
  color: var(--text-muted);
}

.lsp-control-grid {
  display: flex;
  flex-direction: column;
  gap: 10px;
}

.lsp-control-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding-top: 8px;
  border-top: 1px solid var(--glass-border-subtle);
}

.lsp-control-meta {
  display: flex;
  flex-direction: column;
  gap: 2px;
  min-width: 0;
}

.lsp-control-title {
  font-size: 0.82rem;
  font-weight: 500;
  color: var(--text-main);
}

.lsp-control-desc {
  font-size: 0.74rem;
  color: var(--text-muted);
}

.lsp-select {
  padding: 5px 10px;
  border-radius: var(--radius-sm, 6px);
  border: 1px solid var(--glass-border);
  background: var(--bg-panel);
  color: var(--text-main);
  font-size: 0.78rem;
}

.lsp-lang-list {
  display: flex;
  flex-direction: column;
  gap: 10px;
}

.lsp-lang-item {
  padding: 10px 12px;
  border-radius: var(--radius-md);
  border: 1px solid var(--glass-border-subtle);
  background: var(--bg-panel);
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.lsp-lang-main {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
}

.lsp-lang-info {
  min-width: 0;
  display: flex;
  flex-direction: column;
  gap: 4px;
}

.lsp-lang-title-row {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}

.lsp-lang-name {
  font-size: 0.84rem;
  font-weight: 600;
  color: var(--text-main);
}

.lsp-server-name {
  font-family: var(--font-mono);
  font-size: 0.72rem;
  color: var(--text-muted);
  background: color-mix(in srgb, var(--text-muted) 10%, transparent);
  padding: 1px 6px;
  border-radius: 4px;
}

.lsp-badge {
  font-size: 0.7rem;
  font-weight: 600;
  padding: 1px 7px;
  border-radius: 999px;
}

.lsp-badge.badge-ready {
  color: var(--accent-green);
  background: color-mix(in srgb, var(--accent-green) 14%, transparent);
}

.lsp-badge.badge-running {
  color: var(--accent-blue);
  background: color-mix(in srgb, var(--accent-blue) 14%, transparent);
}

.lsp-project-groups {
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.lsp-project-group {
  border-radius: var(--radius-md);
  border: 1px solid var(--glass-border-subtle);
  background: var(--bg-panel);
  overflow: hidden;
  transition: border-color 0.14s ease, background-color 0.14s ease;
}

.lsp-project-group.selected {
  border-color: color-mix(in srgb, var(--accent-blue) 45%, transparent);
  background: color-mix(in srgb, var(--accent-blue) 4%, var(--bg-panel));
}

.lsp-project-group-head {
  width: 100%;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 10px;
  padding: 7px 10px;
  border: 0;
  background: transparent;
  cursor: pointer;
  text-align: left;
  transition: background-color 0.12s ease;
}

.lsp-project-group-head:hover {
  background: color-mix(in srgb, var(--text-muted) 6%, transparent);
}

.lsp-project-head-left {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
  overflow: hidden;
}

.lsp-project-select-tag {
  flex-shrink: 0;
  font-size: 0.68rem;
  font-weight: 500;
  padding: 1px 7px;
  border-radius: 999px;
  color: var(--text-muted);
  background: color-mix(in srgb, var(--text-muted) 10%, transparent);
}

.lsp-project-select-tag.active {
  color: var(--accent-blue);
  background: color-mix(in srgb, var(--accent-blue) 14%, transparent);
}

.lsp-project-chips {
  display: flex;
  flex-wrap: wrap;
  gap: 6px;
  padding: 0 10px 8px;
}

.lsp-instance-chip {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 3px 8px;
  border-radius: 999px;
  border: 1px solid var(--glass-border-subtle);
  background: var(--glass-bg-light);
  font-size: 0.72rem;
}

.chip-dot {
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: var(--accent-green);
  flex-shrink: 0;
}

.chip-dot.indexing {
  background: var(--accent-blue);
}

.chip-name {
  font-family: var(--font-mono);
  color: var(--text-main);
  font-weight: 500;
}

.chip-state {
  color: var(--text-muted);
  font-size: 0.68rem;
}

.chip-stop-btn {
  border: 0;
  background: transparent;
  color: var(--text-muted);
  cursor: pointer;
  padding: 0 2px;
  font-size: 0.85rem;
  line-height: 1;
  border-radius: 4px;
  transition: color 0.12s ease, background-color 0.12s ease;
}

.chip-stop-btn:hover:not(:disabled) {
  color: var(--accent-red);
  background: color-mix(in srgb, var(--accent-red) 12%, transparent);
}

.lsp-active-project {
  font-size: 0.8rem;
  font-weight: 600;
  color: var(--text-main);
  flex-shrink: 0;
}

.lsp-active-path {
  font-family: var(--font-mono);
  font-size: 0.69rem;
  color: var(--text-muted);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.lsp-current-ws-tag {
  margin-left: 8px;
  font-size: 0.72rem;
  font-weight: 500;
  color: var(--accent-blue);
}

.lsp-badge.badge-warn {
  color: var(--text-warning);
  background: color-mix(in srgb, var(--text-warning) 14%, transparent);
}

.lsp-badge.badge-muted {
  color: var(--text-muted);
  background: color-mix(in srgb, var(--text-muted) 12%, transparent);
}

.lsp-lang-path {
  font-family: var(--font-mono);
  font-size: 0.7rem;
  color: var(--text-muted);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.lsp-lang-hint {
  font-size: 0.72rem;
  color: var(--text-warning);
}

.lsp-lang-actions {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-shrink: 0;
}

.lsp-primary-btn,
.lsp-secondary-btn,
.lsp-danger-btn {
  padding: 4px 10px;
  border-radius: var(--radius-sm, 6px);
  font-size: 0.75rem;
  font-weight: 500;
  cursor: pointer;
  border: 1px solid transparent;
  transition: all 0.14s ease;
}

.lsp-primary-btn {
  background: var(--accent-blue);
  color: #ffffff;
}

.lsp-primary-btn:hover:not(:disabled) {
  filter: brightness(1.08);
}

.lsp-secondary-btn {
  background: transparent;
  border-color: var(--glass-border);
  color: var(--text-soft);
}

.lsp-secondary-btn:hover:not(:disabled) {
  background: var(--glass-bg-light);
  color: var(--text-main);
}

.lsp-danger-btn {
  background: transparent;
  border-color: color-mix(in srgb, var(--accent-red) 35%, transparent);
  color: var(--accent-red);
}

.lsp-danger-btn:hover:not(:disabled) {
  background: color-mix(in srgb, var(--accent-red) 10%, transparent);
}

.lsp-primary-btn:disabled,
.lsp-secondary-btn:disabled,
.lsp-danger-btn:disabled {
  opacity: 0.45;
  cursor: not-allowed;
}

.lsp-custom-path-row {
  display: flex;
  align-items: center;
  gap: 8px;
}

.lsp-pick-btn {
  flex-shrink: 0;
  white-space: nowrap;
}

.lsp-path-feedback {
  display: flex;
  align-items: center;
  gap: 6px;
  font-size: 0.72rem;
  line-height: 1.4;
  padding: 2px 2px 0;
  word-break: break-all;
}

.lsp-path-feedback.feedback-checking {
  color: var(--text-muted);
}

.lsp-path-feedback.feedback-ok {
  color: var(--accent-green, #2ea043);
}

.lsp-path-feedback.feedback-warning {
  color: var(--text-warning);
}

.lsp-path-feedback.feedback-error {
  color: var(--accent-red);
}

.lsp-inline-spinner {
  width: 11px;
  height: 11px;
  border-radius: 50%;
  border: 1.6px solid color-mix(in srgb, var(--text-muted) 28%, transparent);
  border-top-color: var(--accent-blue);
  flex-shrink: 0;
  animation: lsp-spin 0.75s linear infinite;
}

@keyframes lsp-spin {
  to {
    transform: rotate(360deg);
  }
}

.lsp-path-input {
  flex: 1;
  padding: 5px 10px;
  border-radius: var(--radius-sm, 6px);
  border: 1px solid var(--glass-border);
  background: var(--glass-bg-light);
  color: var(--text-main);
  font-family: var(--font-mono);
  font-size: 0.74rem;
}

.lsp-install-log {
  max-height: 110px;
  overflow-y: auto;
  padding: 6px 10px;
  border-radius: var(--radius-sm, 6px);
  background: color-mix(in srgb, var(--text-muted) 8%, transparent);
  font-family: var(--font-mono);
  font-size: 0.7rem;
  color: var(--text-soft);
  line-height: 1.45;
}

/* 统一全站强调色 Toggle 开关风格 */
.lsp-switch {
  position: relative;
  display: inline-block;
  width: 34px;
  height: 18px;
  flex-shrink: 0;
}

.lsp-switch input {
  opacity: 0;
  width: 0;
  height: 0;
}

.lsp-slider {
  position: absolute;
  inset: 0;
  cursor: pointer;
  background-color: color-mix(in srgb, var(--text-muted) 28%, transparent);
  border-radius: 999px;
  transition: background-color 0.2s ease;
}

.lsp-slider::before {
  content: "";
  position: absolute;
  width: 14px;
  height: 14px;
  left: 2px;
  top: 2px;
  background-color: #ffffff;
  border-radius: 50%;
  transition: transform 0.2s ease;
  box-shadow: 0 1px 2px rgba(0, 0, 0, 0.18);
}

.lsp-switch input:checked + .lsp-slider {
  background-color: var(--accent-blue);
}

.lsp-switch input:checked + .lsp-slider::before {
  transform: translateX(16px);
}

.lsp-switch input:disabled + .lsp-slider {
  opacity: 0.45;
  cursor: not-allowed;
}
</style>
