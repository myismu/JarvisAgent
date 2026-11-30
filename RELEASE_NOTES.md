# JarvisAgent v0.9.1

本次版本完成 LSP 语言服务二期能力扩展，新增 Java、Go 与 C/C++ 一键接入、调用链上下游分析、自定义路径快捷选择与实时校验，并统一了项目目录树的 `.gitignore` 过滤规则。

## 语言服务（LSP）二期升级

- **新增 Java / Go / C++ 支持**：支持 `jdtls`（Java）、`gopls`（Go）与 `clangd`（C/C++）受管目录一键安装与按需启停；工作区语言推导同步识别 Maven/Gradle（`pom.xml` / `build.gradle`）、Go（`go.mod`）与 C/C++（`CMakeLists.txt` / `compile_commands.json`）。
- **Java 独立运行配置**：支持单独指定 `jdtls` 专用的 JDK 17+ 路径（不影响本机系统默认 JDK 8/11），提供 `1 GB / 2 GB / 4 GB` 三档 JVM 最大堆内存（`-Xmx`）下拉选择，并按项目路径哈希隔离各工程的索引缓存目录。
- **调用链上下游分析（CallHierarchy）**：按需工具 `LspInspect` 新增 `incoming_calls`（谁调用了我）与 `outgoing_calls`（我调用了谁）能力，辅助定位深层方法调用关系与变更影响范围。
- **自定义路径快捷选择与实时校验**：设置页所有自定义路径输入框旁新增系统原生文件/目录快捷选择按钮；选完路径立即校验、手动输入 400ms 防抖校验，校验期间展示非阻塞加载提示且不打断输入，后端保存前自动做硬校验兜底，杜绝误填目录或无效文件。
- **Windows 安装稳定性修复**：语言服务一键安装提交目录时增加渐进退避与安全复制兜底，解决 Windows Defender 实时查杀刚解压的批量 `.jar`/`.exe` 文件导致的 `拒绝访问 (os error 5)` 安装失败问题。

## 工具与上下文优化

- **项目目录树遵循 `.gitignore`**：修复每轮发送给模型的项目结构树未完全应用 `.gitignore` 过滤的问题，现与文件搜索工具统一过滤口径，避免 `doc/` 等本地忽略目录占用上下文。

## 安装

Windows 安装包见下方 Assets。更新由内置更新器自动检查。
