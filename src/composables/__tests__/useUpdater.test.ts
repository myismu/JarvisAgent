// @vitest-environment happy-dom
/**
 * useUpdater 状态机测试
 *
 * 覆盖：发现更新 → 后台下载（进度）→ ready → 安装；下载失败回退并可重试；
 * 「忽略本次」与「跳过此版本」对横幅可见性的影响；下载期间不被新一轮检查替换句柄。
 * 打桩（mock）Tauri 的 updater / process / app 插件，不触碰真实网络与安装器。
 */
import { beforeEach, describe, expect, it, vi } from "vitest";
import { createPinia, setActivePinia } from "pinia";

const checkMock = vi.fn();
const relaunchMock = vi.fn().mockResolvedValue(undefined);

vi.mock("@tauri-apps/plugin-updater", () => ({ check: (...a: unknown[]) => checkMock(...a) }));
vi.mock("@tauri-apps/plugin-process", () => ({ relaunch: () => relaunchMock() }));
vi.mock("@tauri-apps/api/app", () => ({ getVersion: vi.fn().mockResolvedValue("0.7.1") }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn().mockResolvedValue(undefined) }));

/** 构造一个假的 Update 句柄 */
function fakeUpdate(version = "0.8.0") {
  return {
    version,
    body: "notes",
    close: vi.fn().mockResolvedValue(undefined),
    download: vi.fn(async (cb?: (e: unknown) => void) => {
      cb?.({ event: "Started", data: { contentLength: 100 } });
      cb?.({ event: "Progress", data: { chunkLength: 40 } });
      cb?.({ event: "Finished" });
    }),
    install: vi.fn().mockResolvedValue(undefined),
  };
}

async function loadUpdater() {
  // 单例状态在模块级：每个用例重新加载模块，并让 isDev 为 false 才会真正检查
  vi.resetModules();
  vi.stubEnv("DEV", false);
  const mod = await import("../useUpdater");
  return mod.useUpdater();
}

describe("useUpdater", () => {
  beforeEach(() => {
    setActivePinia(createPinia());
    localStorage.clear();
    checkMock.mockReset();
    relaunchMock.mockClear();
  });

  it("检查到更新后进入 available 并显示横幅", async () => {
    checkMock.mockResolvedValue(fakeUpdate());
    const u = await loadUpdater();
    await u.checkForUpdate(false);
    expect(u.phase.value).toBe("available");
    expect(u.bannerVisible.value).toBe(true);
  });

  it("下载在后台完成后进入 ready，不自动安装", async () => {
    const upd = fakeUpdate();
    checkMock.mockResolvedValue(upd);
    const u = await loadUpdater();
    await u.checkForUpdate(false);
    await u.download();
    expect(u.phase.value).toBe("ready");
    expect(upd.install).not.toHaveBeenCalled();
  });

  it("下载失败回到 available 并记录错误，可重试", async () => {
    const upd = fakeUpdate();
    upd.download.mockRejectedValueOnce(new Error("network down"));
    checkMock.mockResolvedValue(upd);
    const u = await loadUpdater();
    await u.checkForUpdate(false);
    await u.download();
    expect(u.phase.value).toBe("available");
    expect(u.error.value).not.toBe("");
    await u.download();
    expect(u.phase.value).toBe("ready");
    expect(u.error.value).toBe("");
  });

  it("仅 ready 阶段可安装，安装后调用 relaunch", async () => {
    const upd = fakeUpdate();
    checkMock.mockResolvedValue(upd);
    const u = await loadUpdater();
    await u.checkForUpdate(false);
    await u.install();
    expect(upd.install).not.toHaveBeenCalled();
    await u.download();
    await u.install();
    expect(upd.install).toHaveBeenCalledTimes(1);
    expect(relaunchMock).toHaveBeenCalledTimes(1);
  });

  it("忽略本次隐藏横幅，下载完成后重新亮出", async () => {
    checkMock.mockResolvedValue(fakeUpdate());
    const u = await loadUpdater();
    await u.checkForUpdate(false);
    u.dismiss();
    expect(u.bannerVisible.value).toBe(false);
    await u.download();
    expect(u.bannerVisible.value).toBe(true);
  });

  it("跳过此版本会持久化，下次自动检查不再提示，手动检查清除", async () => {
    checkMock.mockResolvedValue(fakeUpdate("0.8.0"));
    const u = await loadUpdater();
    await u.checkForUpdate(false);
    u.skipVersion();
    expect(localStorage.getItem("jarvis.update.skippedVersion")).toBe("0.8.0");
    expect(u.bannerVisible.value).toBe(false);

    // 模拟重启应用：重新加载模块后仍然读到跳过记录
    const u2 = await loadUpdater();
    await u2.checkForUpdate(false);
    expect(u2.bannerVisible.value).toBe(false);

    // 更新的版本出现时重新提示
    checkMock.mockResolvedValue(fakeUpdate("0.9.0"));
    await u2.checkForUpdate(false);
    expect(u2.bannerVisible.value).toBe(true);
  });

  it("ready 阶段的新一轮检查不会替换已下载的句柄", async () => {
    const upd = fakeUpdate();
    checkMock.mockResolvedValue(upd);
    const u = await loadUpdater();
    await u.checkForUpdate(false);
    await u.download();
    checkMock.mockClear();
    await u.checkForUpdate(true);
    expect(checkMock).not.toHaveBeenCalled();
    expect(u.phase.value).toBe("ready");
  });
});
