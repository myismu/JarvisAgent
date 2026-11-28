# JarvisAgent v0.7.0

本次更新正式推出第一期 LSP 语言服务引擎，为代码定位、骨架提取与写盘即时诊断带来编译器级语义精度；同时上线文件写入精确行号 Diff 可视化、外观主题与离线预览体系，并将全仓搜索底层统一升级为 `.gitignore` 感知遍历引擎。

## LSP 语言服务引擎（第一期）

- **本地 LSP 协议栈与进程池**：全新实现 `core/lsp`（JSON-RPC 2.0 `Content-Length` 传输层、Windows 中文路径与 UTF-16 列偏移换算、`$/progress` 索引追踪、按 `(workspace_root, language)` 隔离的进程池），内置 LRU 上限淘汰、10 分钟空闲自动回收与应用退出自动清理，支持 Tauri 等混合仓库的 `src-tauri/Cargo.toml` 自动 `linkedProjects` 挂载与受管 `tsserver.js` 兜底。
- **三大主力语言一键受管安装与设置页管理**：新增设置页「语言服务」页签，支持 TypeScript（`typescript-language-server`）、Rust（`rust-analyzer`）、Python（`basedpyright-langserver`）一键安装/卸载至受管目录 `data/lsp/` 与自定义路径配置；活跃进程按项目分组展示，支持单实例精准启停与点击切换操作项目。
- **工具层透明增强与写盘实时诊断**：`SymbolSearch`（定义/引用）与 `ReadFileSkeleton`（层级骨架树）优先走本地 LSP 语义查询并在冷启动/未安装时无感降级；新增只读按需工具 `LspInspect`（编译诊断 + 悬停类型签名，已接入只读权限策略与子代理白名单）；`WriteFile` / `EditFile` / `ApplyPatch` 落盘后自动向已运行 LSP 同步 `didSave` 并附带实时 Error 诊断摘要。

## 文件写入精确行号 Diff 与界面体验升级

- **精确行号 Diff 可视化**：全栈打通 `WriteFile` / `EditFile` / `ApplyPatch` / `EditNotebook` 的真实文件行号 Diff 通道，通过 `agent-step` 实时推送并零改库持久化（发往模型前强制剥离，零额外 Token 消耗）；新增 `InlineDiffView` 内联 Diff 与文末 `ChangedFilesSummary` 改动文件汇总卡片，并修复快照 `DiffViewer` 的行错位问题。
- **外观主题、字体与离线预览**：新增「外观」设置页签，内置可变字体（Inter / Plus Jakarta Sans / JetBrains Mono / Noto Sans SC）与多套代码语法高亮配色；新增离线沙箱 HTML / SVG 实时预览；更新 2026-11-29 模型注册表。
- **标题栏重构**：将窗口控制按钮切换为原生 Windows 11 右侧布局，标题相对整个窗口居中展示，移除工具栏冗余状态灯。

## 搜索遍历引擎升级与稳定性加固

- **统一 `.gitignore` 感知遍历（`ignore` crate）**：新增 `file_tools::walk`，将 `SearchRepo`、`SymbolSearch` 与 `FindFiles` 三大搜索工具统一迁至 `ripgrep` 同源目录遍历库，自动遵循根目录/嵌套子目录 `.gitignore`、`.ignore` 与 `.git/info/exclude`，同时支持显式点名被忽略目录（如 `dir: "doc"`）自动穿透与非 Git 目录兜底剪枝。
- **性能、限流与防卡死保护**：修复 `SymbolSearch` 正则降级逐行重复编译的性能瓶颈；为 `SearchRepo` 增加单文件 1 MB、单行 300 字符与总输出 32 KB 硬熔断；`tools_runner` 将只读搜索/LSP 工具纳入「停止生成」即时中止名单并在事件推送前按 UTF-8 字符边界安全截断；前端对超 8000 字符工具输出切换轻量 `<pre>` 渲染防止 WebView2 卡顿。
- **Windows 兼容修复与测试矩阵**：修复 `2>/dev/null` 重定向误拦与 MSYS2 `/c/...` 盘符路径归一化问题；全端单测扩充至后端 772 个用例 + 前端 28 个测试文件 / 129 个用例。

## 安装

Windows 安装包见下方 Assets。更新由内置更新器自动检查。
