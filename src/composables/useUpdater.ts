/**
 * # useUpdater.ts — 应用内更新状态（单例）
 *
 * 基于 tauri-plugin-updater：检查更新清单（latest.json）→ 校验签名 → 后台下载 → 用户确认后安装并重启。
 * 状态放模块级单例，顶部更新横幅、详情弹窗与「设置-关于」共享同一份，避免各查一次。
 *
 * ## 阶段（phase，状态机）
 * idle（无更新）→ available（发现新版本）→ downloading（后台下载）→ ready（已下载待安装）→ installing（安装中）
 * 下载或安装失败会回退到上一个稳定阶段（available / ready），并在 error 中给出原因，可重试。
 *
 * ## 约束
 * - 下载与安装拆开：`update.download()` 只下载不影响操作；`update.install()` 由用户点击触发。
 *   Windows 下 install() 会启动 NSIS 安装器并退出当前进程（安装完自动拉起新版本），所以
 *   它之后的代码在 Windows 上不会执行；macOS/Linux 安装返回后再调用 relaunch()；
 * - 开发模式（tauri dev）不检查更新：安装器无法正确替换 dev 进程；
 * - 自动检查失败保持静默（离线启动不该弹错），手动检查才把原因展示出来；
 * - 「忽略本次」只在本次运行内生效；「跳过此版本」把版本号写入 localStorage，
 *   直到出现更新的版本才再次提示。用户手动检查更新视为主动意图，会清除这两种忽略。
 */
import { computed, ref, shallowRef } from 'vue';
import { check, type Update } from '@tauri-apps/plugin-updater';
import { relaunch } from '@tauri-apps/plugin-process';
import { getVersion } from '@tauri-apps/api/app';
import { extractCommandErrorMessage } from '../utils/commandError';
import { useSessionStore } from '../stores/session';

export type UpdatePhase = 'idle' | 'available' | 'downloading' | 'ready' | 'installing';

/** 记录「跳过此版本」的 localStorage 键 */
export const SKIPPED_VERSION_KEY = 'jarvis.update.skippedVersion';

const isDev = import.meta.env.DEV;

const currentVersion = ref('');
const checking = ref(false);
/**
 * Update 实例继承自 Resource，内部用 #私有字段 保存 Rust 侧句柄，download / install
 * 等方法通过 this.rid 访问。必须用 shallowRef 存原始实例：Vue 的深层响应式代理会让
 * 方法里的 this 变成 Proxy，访问 #私有字段时报
 * "Cannot read private member from an object whose class did not declare it"。
 */
const update = shallowRef<Update | null>(null);
const upToDate = ref(false);
const phase = ref<UpdatePhase>('idle');
/** 0-100；-1 表示服务器未给出总大小，只能显示"正在下载" */
const progress = ref(0);
const error = ref('');
/** 详情弹窗（更新说明）是否打开：只在用户点「查看详情」时打开，不再自动弹出 */
const modalVisible = ref(false);
/** 安装前的「会话运行中」确认弹窗是否打开 */
const installConfirmOpen = ref(false);
/** 本次运行内是否已点「忽略本次」 */
const dismissedThisRun = ref(false);

function readSkippedVersion(): string {
  try {
    return localStorage.getItem(SKIPPED_VERSION_KEY) ?? '';
  } catch {
    return '';
  }
}
const skippedVersion = ref(readSkippedVersion());

/** 兼容旧调用：下载中 */
const downloading = computed(() => phase.value === 'downloading');

/**
 * 顶部横幅是否显示：
 * - 下载中与安装中始终显示（让用户看得到后台进度）；
 * - available / ready 阶段尊重「忽略本次」与「跳过此版本」。
 */
const bannerVisible = computed(() => {
  const u = update.value;
  if (!u || phase.value === 'idle') return false;
  if (phase.value === 'downloading' || phase.value === 'installing') return true;
  if (dismissedThisRun.value) return false;
  if (phase.value === 'available' && skippedVersion.value === u.version) return false;
  return true;
});

let versionLoaded: Promise<void> | null = null;

async function init(): Promise<void> {
  if (!versionLoaded) {
    versionLoaded = (async () => {
      try {
        currentVersion.value = await getVersion();
      } catch {
        // 拿不到版本号不影响更新流程，界面按空值处理
        currentVersion.value = '';
      }
    })();
  }
  return versionLoaded;
}

/** 释放不再展示的旧句柄，避免 Rust 侧资源随重复检查累积 */
function releaseHandle(handle: Update | null): void {
  handle?.close().catch(() => {});
}

/** 检查更新。manual=true 时反馈"已是最新/失败原因"，自动检查完全静默。 */
async function checkForUpdate(manual = false): Promise<void> {
  // 下载中 / 已下载待安装 / 安装中：当前句柄正在使用，不能被新一轮检查替换
  if (checking.value || phase.value === 'downloading' || phase.value === 'ready' || phase.value === 'installing') {
    return;
  }
  error.value = '';
  upToDate.value = false;
  if (isDev) {
    if (manual) error.value = 'dev';
    return;
  }
  checking.value = true;
  try {
    const found = await check();
    const previous = update.value;
    if (found) {
      update.value = found;
      phase.value = 'available';
      if (previous && previous !== found) releaseHandle(previous);
      if (manual) {
        // 手动检查是主动意图：清除忽略状态，让横幅重新出现
        dismissedThisRun.value = false;
        if (skippedVersion.value === found.version) clearSkippedVersion();
      }
    } else {
      update.value = null;
      phase.value = 'idle';
      releaseHandle(previous);
      if (manual) upToDate.value = true;
    }
  } catch (e) {
    if (manual) error.value = extractCommandErrorMessage(e);
  } finally {
    checking.value = false;
  }
}

/** 后台下载更新包（不安装）。失败回到 available，可重试。 */
async function download(): Promise<void> {
  const target = update.value;
  if (!target || phase.value === 'downloading' || phase.value === 'ready' || phase.value === 'installing') return;
  phase.value = 'downloading';
  error.value = '';
  progress.value = 0;
  // 下载是用户主动点的，期间横幅要可见；结束后沿用既有的忽略状态
  let total: number | null = null;
  let downloaded = 0;
  try {
    await target.download((event) => {
      switch (event.event) {
        case 'Started':
          total = event.data.contentLength ?? null;
          break;
        case 'Progress':
          downloaded += event.data.chunkLength;
          progress.value =
            total && total > 0
              ? Math.min(100, Math.round((downloaded / total) * 100))
              : -1;
          break;
        case 'Finished':
          progress.value = 100;
          break;
        default:
          break;
      }
    });
    phase.value = 'ready';
    // 下载完成要让用户看到「可安装」：即使之前点过忽略本次也重新亮出横幅
    dismissedThisRun.value = false;
  } catch (e) {
    error.value = extractCommandErrorMessage(e);
    phase.value = 'available';
  }
}

/**
 * 安装已下载的更新并重启。仅在 ready 阶段可用。
 * Windows 下 install() 会拉起安装器并退出进程，之后的代码不会执行。
 */
async function install(): Promise<void> {
  const target = update.value;
  if (!target || phase.value !== 'ready') return;
  phase.value = 'installing';
  error.value = '';
  try {
    await target.install();
    await relaunch();
  } catch (e) {
    error.value = extractCommandErrorMessage(e);
    phase.value = 'ready';
  }
}

/**
 * 请求安装（所有安装入口的统一出口：横幅、详情弹窗、设置页）。
 * 当前会话正在执行时先打开确认弹窗（重启会中断任务），空闲则直接安装。
 */
function requestInstall(): void {
  if (useSessionStore().currentSessionView.status === 'RUNNING') {
    installConfirmOpen.value = true;
    return;
  }
  void install();
}

function confirmInstall(): void {
  installConfirmOpen.value = false;
  void install();
}

function cancelInstallConfirm(): void {
  installConfirmOpen.value = false;
}

/** 忽略本次：本次运行内不再显示横幅（下载完成时会重新亮出） */
function dismiss(): void {
  modalVisible.value = false;
  dismissedThisRun.value = true;
}

/** 跳过此版本：记住版本号，直到出现更新的版本才再次提示 */
function skipVersion(): void {
  const version = update.value?.version;
  if (!version) return;
  skippedVersion.value = version;
  try {
    localStorage.setItem(SKIPPED_VERSION_KEY, version);
  } catch {
    // 存储不可用时退化为仅本次运行有效，不影响主流程
  }
  modalVisible.value = false;
}

function clearSkippedVersion(): void {
  skippedVersion.value = '';
  try {
    localStorage.removeItem(SKIPPED_VERSION_KEY);
  } catch {
    // 同上，忽略
  }
}

/** 打开更新详情弹窗（横幅「查看详情」或设置页入口） */
function showModal(): void {
  if (update.value) modalVisible.value = true;
}

function closeModal(): void {
  modalVisible.value = false;
}

export function useUpdater() {
  return {
    isDev,
    currentVersion,
    checking,
    update,
    upToDate,
    phase,
    downloading,
    progress,
    error,
    modalVisible,
    bannerVisible,
    skippedVersion,
    init,
    checkForUpdate,
    download,
    install,
    installConfirmOpen,
    requestInstall,
    confirmInstall,
    cancelInstallConfirm,
    dismiss,
    skipVersion,
    showModal,
    closeModal,
  };
}
