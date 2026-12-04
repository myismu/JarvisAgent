# JarvisAgent v0.18.1

本版重构 Shell 命令引号感知词法层，彻底修复 `node -e` 等命令因引号内箭头符号被误拦为重定向写盘的问题，同时闭合多处重定向与只读判定边界缺口，并将长周期开发服务器检测收口至段首命令。

## Shell 词法与安全判定修复

- **统一引号感知词法层**：抽取 `shell_tools/lexer.rs` 作为唯一词法真相源，统一承担引号与转义感知的命令分段、词法切分、输出重定向操作符识别与嵌套 Shell 包装器（`cmd /c` / `powershell -Command` / `bash -c`）解包，供 `path_analysis`、`execution`、`readonly` 与 `guards` 共用。
- **修复内联代码与引号内符号误拦**：`node -e`（箭头函数 `=>`、打印 `->`）、`python -c`、`rg "=>"`、`jq`、`git commit -m` 等引号内含 `>` 或 `;` 的正常开发排查命令不再被误判为 Shell 写文件硬拒绝，且 `rg "=>"` 恢复只读免弹窗体验。
- **收紧真实落盘重定向与只读边界**：移除旧版脆弱的 `git` / `npm` / `cargo` / `pnpm` 关键词豁免补丁，所有真实落盘重定向（含 `>"file"` 紧贴引号、`>|` 强制覆盖与无命令裸重定向）均统一拦截并引导使用 `WriteFile` / `EditFile`；同时修复 `readonly` 只检查首个 `>` 导致 `2>/dev/null > out.txt` 漏判的问题。
- **长周期开发服务器检测收口至段首**：废弃整串正则 `vite\b`，改为按词法段首识别 `npm run dev` / `pnpm dev` / `vite` / `flask run` / `uvicorn` 等常驻开发服务器，不再因路径或参数里出现 `node_modules/vite`、`vite.config.ts` 或 `vite build` 触发误报警示。

## 安装

Windows 安装包见下方 Assets。更新由内置更新器自动检查。
