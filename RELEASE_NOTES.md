# JarvisAgent v0.18.2

本版从根源修复 Windows 端自动更新重启后，Agent 会话内执行 `pnpm` / `node` / `cargo` 等命令无法穿越普通用户符号链接（`os error 448` / `UNKNOWN -4094`）的问题，并补齐进程重定向信任策略启动自检与失败诊断提示。

## Windows 安装与运行环境修复

- **Windows 统一收口为 NSIS 安装包**：新增 `src-tauri/tauri.windows.conf.json` 将 Windows 构建与自动更新目标收口为 `nsis`（当前用户安装模式，支持简体中文与英文界面），并在发版流水线显式启用 `updaterJsonPreferNsis: true`。彻底脱离 WiX MSI（`msiexec.exe`），根除自动更新后子进程树强制继承 Windows 11 RedirectionGuard（`ProcessRedirectionTrustPolicy`）导致 `node_modules` 等用户态符号链接无法遍历的缺陷（对应上游 `tauri-apps/tauri#16642`）。
- **新增重定向信任策略启动自检与失败诊断**：新增 `infra/process_mitigation.rs`，在应用启动阶段通过 Win32 `GetProcessMitigationPolicy(ProcessRedirectionTrustPolicy)` 检测并缓存策略状态；若实例仍由外部受限启动器拉起，将在启动日志与失败命令输出中直接附带 `[环境诊断]` 根因说明与重开指引，避免黑盒排查。

## 安装与升级说明

- Windows 安装包见下方 Assets（`*-setup.exe`），后续更新由内置更新器自动检查并原地覆盖。
- **存量 MSI 旧版用户一次性切换提示**：本版本起 Windows 不再提供 `.msi` 安装包；此前通过 `.msi` 安装的老版本建议先在 Windows「应用和功能」中卸载一次旧版，再运行新版 `*-setup.exe` 安装（会话、配置与数据库独立保存在 `%LOCALAPPDATA%\com.jarvis.agent`，卸载旧版不会删除用户数据）。切换完成后，后续自动更新将永久走 NSIS 通道且不再触发 `448` 受限问题。
