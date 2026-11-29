# JarvisAgent v0.7.1

本次版本聚焦跨端强类型契约 100% 收口、核心前后端大模块解耦、工程静态门禁（ESLint + Clippy）接入，以及多处交互与运行时隐性缺陷修复。

## 交互与运行时缺陷修复

- **项目会话首条消息原地修改**：修复在项目对话中修改第一条用户消息时误删原会话并重建为独立非项目会话的问题，现在会原地保留会话及其项目归属、模型预设与工作模式。
- **子代理运行时准确性修复**：修复子代理流式输出中途取消时丢弃前序轮次 token 统计的问题；修复工具摘要按 UTF-8 字节长度截断导致短中文字符串误加省略号的问题；修复去重目标匹配大小写敏感导致小写工具名绕过去重保护的问题。
- **`break_loop` 工具摘要字段修复**：修复前端读取 `JarvisResult` 字段名大小写错配（`toolExecutionSummary` -> `tool_execution_summary`）导致 `break_loop` 工具执行摘要丢失的问题。

## 跨端强类型契约与错误体系 100% 收口

- **后端统一 `CommandError`**：将命令层剩余 57 个 `#[tauri::command]` 全部迁移至结构化 `Result<_, CommandError>`，并新增 Rust 架构守卫测试禁止命令层回退到裸 `Result<_, String>`。
- **前端 API 与事件契约收口**：补齐 140 个后端命令与 46 个前后端事件的强类型映射表（`CommandMap` / `EventMap`），清零业务侧裸 `invoke()` / `listen()` / `emit()`，新增双向静态守卫测试（`contractsGuard.test.ts`）持续校验 Rust 与 TypeScript 契约同步，并修正 `resolve_user_question` 参数命名与 `mcp-server-status` 事件名错配。

## 架构解耦与工程门禁加固

- **后端模块化与单测补齐**：将 1,744 行单体 `subagent_runner.rs` 拆分为 7 个职责清晰的子模块并新增 10 项核心单元测试；将全仓 26 处非 IPC 内部多参函数统一收束为强类型上下文/参数结构体，清理 LSP 存量 Clippy 告警与废弃死代码。
- **前端强类型与 Store 拆分**：全仓清零前端显式 `any`，引入 `ChatViewMessage` / `ChatTurnSnapshot` 统一消息模型；将 1,344 行 `stores/chat.ts` 按子域拆分为 5 个高内聚模块与薄门面并补充纯函数单测。
- **前端 ESLint 接入 CI**：新增 Vue 3 + TypeScript ESLint 扁平配置与 `pnpm lint` 命令并接入 GitHub Actions CI 流水线；全端验证覆盖后端 782 项单测与前端 31 个测试文件 / 141 项单测。

## 安装

Windows 安装包见下方 Assets。更新由内置更新器自动检查。
