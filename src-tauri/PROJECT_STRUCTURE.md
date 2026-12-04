# src-tauri 项目结构说明

本文档只总结 `E:\demo\JarvisAgent\src-tauri` Rust/Tauri 后端结构，面向开发者与 Agent 快速定位后端入口、核心模块和修改位置。

## 目录定位

`src-tauri` 是 JarvisAgent 的桌面端后端工程，负责：

- 初始化 Tauri 应用、插件、全局状态与前端可调用命令。
- 执行 Agent 主循环、LLM 流式请求、工具调用、权限审批与事件回传。
- 管理会话、配置、任务、子代理、快照、检查点、沙盒与合并。
- 提供跨平台桌面应用打包配置、权限能力声明与图标资源。

## 顶层结构

```text
src-tauri/
├── Cargo.toml                   # Rust crate 配置、依赖声明、lib crate 类型
├── Cargo.lock                   # Rust 依赖锁文件
├── build.rs                     # Tauri 构建脚本
├── tauri.conf.json              # Tauri 应用配置：窗口、打包、bundle、权限等
├── tauri.windows.conf.json      # Windows 平台打包覆盖配置：统一收口为 NSIS 安装器（规避 msiexec RedirectionGuard）
├── .taurignore                  # Tauri 打包忽略规则
├── .gitignore                   # src-tauri 内部 Git 忽略规则
├── model_registry.json          # 模型能力注册表（include_str! 编译时内嵌，context/thinking/vision 等）
├── PROJECT_STRUCTURE.md         # src-tauri 后端结构导航文档
├── capabilities/
│   └── default.json             # Tauri 2 capability 权限声明
├── gen/                         # Tauri 生成的 schema/权限辅助文件（勿手动修改）
├── icons/                       # 桌面端、Windows、macOS、iOS、Android 图标资源
├── target/                      # Cargo 构建产物，开发时可忽略
└── src/                         # Rust 后端源码
```

## 源码入口：`src/` 与三层架构

```text
src/
├── main.rs                      # 二进制入口，启动 jarvisagent_lib::run()
├── lib.rs                       # Tauri 后端入口：数据目录、状态、插件、自定义协议、invoke_handler 与架构守卫测试
├── ts_bindings.rs               # 顶层 #[cfg(test)] 跨端 ts-rs 契约导出与一致性守卫（133 命令 + 28 类事件）
├── infra/                       # 基础设施层：配置 / SQLite 读写池 / LLM / 后台进程 / 日志 / 类型（零反向依赖）
├── core/                        # 业务层：runtime / Agent 与子代理执行器 / MCP / 工具 / 编排 / 回滚 / 会话
└── command/                     # Tauri 命令层：133 个前端可调用命令薄封装（高频核心域统一 CommandError）
```

### `src/lib.rs`

`lib.rs` 是 Tauri 后端的真实启动入口，主要职责：

1. 检测并锁定运行时 `data/` 目录（`AGENT_HOME_DIR`）。
2. `infra::db::init()` 初始化 SQLite（20 张表 + v1~v29 增量迁移 + WAL 只读连接池）。
3. 恢复上次工作目录、初始化 Shell 方言与启动会话。
4. 注册全局状态：`SessionManager`、`BackgroundState`、`CompactingState`、`SubAgentMonitorState`、`ConfigState`、`WorkspaceState`、`SnapshotRegistry`、`McpManagerState`。
5. 在 `setup` 中异步初始化 MCP 服务管理器，并挂载每 10 分钟执行一次的空闲会话/快照缓存回收任务。
6. 注册 Tauri 插件（opener、dialog、fs、window-state、updater、process）与 `jarvis-attachment` 只读自定义协议（直接从 SQLite 提供会话图片附件）。
7. 在 `invoke_handler` 中注册全部前端可调用命令（133 个）。
8. 退出时刷新异步调试日志（`debug_logger().flush()`）、收尾活跃会话记忆与运行记录，并清理所有后台任务进程（`kill_all_process_tree`）。
9. 内置 `architecture_guards` 单元测试，静态锁死 `infra`/`core` 零反向依赖 `command`、`infra` 零反向依赖 `core`。

## 基础设施层：`src/infra/`

```text
infra/
├── mod.rs                       # 基础设施模块入口
├── config/
│   ├── app_config.rs            # app-config.json 进程内互斥锁 + 原子写 + 损坏自动备份（窗口状态、UI 偏好、工具/技能开关）
│   ├── config.rs                # config.json 配置加载与原子保存；AgentConfig、ModelProfile、AppConfig
│   └── data_paths.rs            # data 目录、会话、图片、快照等运行期路径管理
├── db/
│   ├── mod.rs                   # SQLite 单写连接 + 零依赖 WAL 只读连接池（ReadConnectionPool）与事务封装
│   └── schema/                  # 20 张表 schema 定义 + 增量迁移分卷
│       ├── mod.rs               # SCHEMA_VERSION、建表 DDL 与迁移编排入口
│       ├── migrations_v1_v15.rs # v3~v15 早期增量迁移
│       ├── migrations_v16_v29.rs# v16~v29 近期增量迁移与毫秒时间戳归一化
│       └── tests.rs             # schema 初始化与历史迁移回归测试
├── llm/
│   ├── api_format.rs            # ApiFormat 枚举（认证头、版本头）
│   ├── api_client.rs            # HTTP 客户端、主/子代理共用阶梯重试（1s/3s/5s）与 429 Retry-After 限流
│   ├── request_builder.rs       # 双协议请求体构建（内部按 Anthropic 建模，OpenAI 出口翻译）
│   ├── adapters.rs              # Anthropic ↔ OpenAI 消息格式转换
│   ├── stream_parse.rs          # SSE 增量解析原语
│   ├── context_budget.rs        # 上下文窗口预算与自动压缩阈值计算
│   ├── usage.rs / usage_memory.rs # 多厂商 Token/缓存命中率归因与端点上报记忆
│   ├── registry.rs              # 读取 model_registry.json 的模型能力与生命周期探测
│   └── token_count.rs           # tiktoken BPE Token 计数
├── types/
│   ├── models.rs                # 消息、工具、会话、计划文档、MCP 状态等共享数据模型
│   ├── events.rs                # 后端 app.emit 推送事件强类型结构体与判别联合枚举
│   ├── error.rs                 # AgentError、ApiError、DbError 与跨端 CommandError / ErrorCode
│   └── constants.rs             # 全局常量
├── background.rs                # 后台任务状态、锁外 spawn_blocking 进程树查杀与 bg-task-done 事件推送
├── debug_logger.rs              # 有界异步通道（mpsc::sync_channel）后台写线程 + 增量 JSONL 日志 + 零分配体积计数
├── log_maintenance.rs           # 日志按大小分片、归档与超期清理策略
├── process_mitigation.rs        # Windows 进程重定向信任策略（RedirectionGuard）启动自检与失败诊断提示
├── shell_command.rs             # 跨平台 Shell 命令分段、引号解析与无窗口执行辅助
└── shell_dialect.rs             # PowerShell / Bash 方言探测与统一口径
```

## 运行时状态与 MCP 客户端：`core/runtime.rs` + `core/mcp/`

```text
core/
├── runtime.rs                   # SessionManager（按会话双检锁 + spawn_blocking 冷加载 + 空闲 LRU 回收）、SessionContext、WorkspaceState、SnapshotRegistry
└── mcp/                         # MCP 扩展服务客户端子系统（4 独立 RwLock + 单服务 start/call 锁 + 空闲回收）
    ├── mod.rs                   # 模块聚合导出
    ├── manager.rs               # McpManager / McpManagerState 服务生命周期、启停、热重载与工具调用调度
    ├── client.rs                # stdio / streamable_http 协议客户端实现
    ├── catalog.rs               # 工具/资源/Prompt 能力缓存目录
    ├── config.rs                # mcp_servers.json 配置持久化与导入校验
    └── naming.rs                # 命名空间工具名（mcp__server__tool）编码与解析
```

## Agent 管线：`core/agent/`

```text
agent/
├── mod.rs                       # ask_jarvis / resume_jarvis Tauri 命令入口
├── pipeline/                    # run_pipeline / resume_pipeline 四阶段流水线目录
│   ├── mod.rs                   # 管线总入口与编排
│   ├── setup.rs                 # 初始化与复杂任务检测
│   ├── main_loop.rs             # 主循环与模型/工具调度
│   ├── finalize.rs              # 回合收尾、持久化与标题生成
│   ├── recovery.rs              # 中断与崩溃恢复
│   ├── context_metrics.rs       # 上下文快照与 token 用量入账
│   ├── helpers.rs               # 管线辅助函数
│   └── tests.rs                 # 管线单元测试
├── context.rs                   # 动态上下文注入：记忆、技能、目录结构等
├── context_format.rs            # 消息可读摘要格式化（上下文检查器与诊断视图共用）
├── subagent_runner.rs           # 子代理执行引擎（复用 request_builder 与 api_client 阶梯重试/429 限流）
├── stream.rs                    # SSE 流解析：文本、thinking、tool_use
├── tools_runner.rs              # 执行模型返回的工具调用并回填观察结果
├── prompts.rs                   # 系统提示词三层组装（Base + Audience + WorkMode）
├── prompts/                     # 提示词模板目录
│   ├── base_p0.md ~ base_p2.md  # 基础提示词
│   ├── subagent.md              # 子代理提示词
│   ├── audience/                # user.md / developer.md 交流风格
│   ├── mode/                    # edit.md / plan.md 工作模式规则（Chat 模式已取消，无 chat.md）
│   └── os/                      # linux.md / macos.md / windows.md OS 规则
└── reflection/                  # 反思审查机制
    ├── mod.rs
    ├── prompt.rs                # 反思提示词
    └── strategy.rs              # 反思策略与防循环控制
```

主流程：

```text
前端 invoke("ask_jarvis")
  → core::agent::ask_jarvis
  → pipeline::run_pipeline（初始化[含复杂任务检测] → 循环前准备 → 主循环 → 收尾）
  → complex_task 判定 → tools 按 WorkMode 加载 → context 组装动态上下文
  → provider 发起 LLM 流式请求 → stream 解析输出块与工具调用
  → tools_runner 执行工具 → reflection 反思审查
  → 压缩检查 → 写回消息与执行记录 → emit 事件回前端
```

关键约束：

- 取消令牌（`CancellationToken`）贯穿全流程，用户可随时中断；中断可恢复（`resume_jarvis`）。
- 循环次数受常量限制（超 30 轮暂停确认，绝对上限 200 轮）。
- 流式中断会触发 `fix_broken_tool_call_pairs` 防御性修复，保证 tool_calls 与 tool_result 配对。

## Tauri 命令层：`src/command/`

```text
command/
├── mod.rs                       # command 模块声明
├── config.rs                    # get_config、save_config_cmd、get_image_compress_config（统一 CommandError）
├── app_config.rs                # 窗口状态、UI 偏好、输入草稿、工具与技能开关
├── permission.rs                # cancel_jarvis、resolve_permission、权限/咨询管理（统一 CommandError）
├── session.rs                   # 会话 CRUD、归档/恢复、思考档位、撤回、压缩与 Agent run（统一 CommandError）
├── project.rs                   # 项目打开、列表、归档、重命名与工作区目录查询（统一 CommandError）
├── background.rs                # 后台任务、子代理轨迹与运行状态查询/取消
├── history.rs                   # 历史消息分页查询（核心读模型位于 core/session/history_view.rs）
├── checkpoint.rs                # 检查点、分支、回滚、提交薄封装（统一 CommandError）
├── snapshot.rs                  # 快照创建、查询、详情、分支、回滚
├── sandbox.rs                   # 多 Agent 沙盒创建、查询、完成、放弃、发布、对比
├── merge.rs                     # 合并预览、执行、冲突查询
├── mcp.rs                       # MCP 服务配置、启停、导入、测试连接、工具/资源/模板/日志（统一 CommandError）
├── prompt.rs                    # 系统提示词模板查询、磁盘覆盖保存与重置
├── shell.rs                     # Shell 终端设置查询、保存与探测
├── tool.rs                      # 工具元信息列表与开关状态查询
└── skill.rs                     # 技能列表与详情查询
```

新增前端 `invoke` 命令时通常需要两步：

1. 在 `src/command/` 的对应文件中实现 `#[tauri::command]` 函数。
2. 在 `src/lib.rs` 的 `tauri::generate_handler![...]` 中注册。

## LLM 抽象：`infra/llm/`

```text
infra/llm/
├── api_format.rs                # ApiFormat：OpenAI / Anthropic 协议差异
├── api_client.rs                # HTTP 客户端、重试、流式请求
├── request_builder.rs           # 双协议请求体构建（build_request_body）
├── adapters.rs                  # 消息格式转换适配器
├── registry.rs                  # 读取 model_registry.json，提供模型能力查询命令
└── token_count.rs               # tiktoken BPE 精确 Token 计数
```

设计约束：

- API 协议差异应沉到 `ApiFormat` 与 `request_builder.rs`，避免在业务流程里散落字符串判断。
- 新模型能力优先更新 `model_registry.json`，再检查 `infra/llm/registry.rs` 的读取逻辑。
- 修改流式能力、thinking 参数、工具调用格式时先看 `infra/llm/api_format.rs` 与 `request_builder.rs`。

## 工具系统：`core/tools/`

```text
tools/
├── mod.rs                       # 工具系统中枢：能力过滤、路由分发、技能加载、写工具拦截
├── file_tools/                  # 文件读取、写入、编辑、搜索、符号、目录（14 个文件）
│   ├── mod.rs                   # 聚合导出与注册入口
│   ├── registry.rs              # read/write/edit/search/list 等工具 schema
│   ├── read.rs / write.rs / edit.rs / patch.rs
│   ├── delete.rs / rename.rs
│   ├── directory.rs / search.rs / symbol.rs
│   ├── diff.rs / common.rs / workspace.rs
├── shell_tools/                 # Shell 执行（10 个文件）
│   ├── mod.rs                   # 聚合导出与注册入口
│   ├── execution.rs / background.rs / readonly.rs / git.rs
│   └── security.rs / guards.rs / regexes.rs / types.rs / utils.rs
├── agent_tools/                 # Agent 专用工具
│   ├── mod.rs                   # 注册入口（LoadSkill / GetToolCatalog 等）
│   ├── subagent.rs              # 子代理薄委托入口（核心执行器已抽离至 core/agent/subagent_runner.rs）
│   ├── ask_user.rs              # 运行期结构化咨询工具（AskUser）
│   ├── mcp_resource.rs          # MCP 资源读取工具
│   ├── memory.rs / session_image.rs # 记忆检索与会话图片读取工具
│   ├── skill.rs                 # 技能加载
│   ├── compact.rs               # 上下文压缩 + 记忆整理（CompactConversation / ConsolidateMemory）
│   ├── plan.rs                  # 方案审批（ProposePlan）
│   └── switch_mode.rs           # 模式切换（SwitchWorkMode）
├── task_tools/                  # 任务与待办
│   ├── mod.rs
│   ├── registry.rs / todo_write.rs
│   └── persistent/              # 持久化任务 CRUD 与摘要
├── search_tools/                # Glob + Grep 搜索（FindFiles / SearchText / CodeSearch）
├── notebook_tools/              # Notebook cell 级编辑
│   ├── mod.rs
│   └── notebook_guard.rs        # 阻止文本工具直接改写 Notebook
├── system_tools/                # 工作区设置（SetWorkspace；OS/CWD/Home 已由提示词自动注入）
└── framework/                   # 工具框架层
    ├── registry.rs              # 全局工具注册表（define_tools! / tool_def! 宏）
    ├── tool_search.rs           # 渐进式工具披露（DiscoverTools / ExecuteTool）
    ├── permission.rs            # 工具权限审批、沙箱路径策略
    ├── agent_registry.rs        # 内置子代理定义与注册
    └── tool_call_logger.rs      # 工具调用审计日志
```

工具调用链：

```text
模型返回 tool_use
  → agent/tools_runner.rs
  → tools/mod.rs 路由（含能力清单与 WorkMode 过滤）
  → framework/permission.rs 判断是否需要审批
  → 具体工具模块执行
  → 执行结果写回 Agent 循环
```

修改建议：

- 新增工具：在对应子模块实现执行函数，再通过 `define_tools!` 宏注册到 `framework/registry.rs`，并在 `tools/mod.rs` 的路由中分发。
- 工具集保持稳定（tool 参数顺序不变）以利于 prompt cache 命中，不要随意增删工具定义。
- 文件修改类工具要复用时 `file_tools` 中的检查点、快照与 Notebook 防护逻辑，避免绕过变更追踪。
- Shell 类工具必须同步考虑 `framework/permission.rs` 审批与 `shell_tools/security.rs` 安全检查。
- 写工具（WriteFile、EditFile、RunCommand 等）默认注册为按需工具，Plan 模式下禁止调用。

## 编排系统：`core/orchestration/`

```text
orchestration/
├── mod.rs                       # 编排模块导出
├── agent_runs.rs                # 主 Agent run 事件与执行历史
├── agent_run_repository.rs      # Agent 运行记录 SQLite 仓储
├── subagents.rs                 # 子代理启动、监控、取消与事件记录
├── tasks.rs                     # 任务系统持久化与依赖管理
├── scheduler.rs                 # 基于依赖图的并行调度（JoinSet 流式调度）
└── multi_agent/                 # 多 Agent 协作
    ├── sandbox.rs               # 沙盒分支生命周期
    └── merge.rs                 # LCA 三方合并、冲突检测与处理
```

调度约束：

- 无依赖任务自动并行，谁先完成就解锁谁的下游。
- 5 分钟超时保护。
- 子代理事件通过 `subagent-updated` 事件批量节流推送前端。

## 会话与记忆：`core/session/`

```text
session/
├── mod.rs                       # 会话创建、切换、删除、重命名、元数据管理
├── lifecycle.rs                 # 会话中断恢复闸门、退出收尾、持锁撤回、归档切走与摘要压缩编排
├── naming.rs                    # 会话智能命名（LLM 自动生成标题）
├── history_view.rs              # 历史消息分页读模型投影与工具调用聚合
├── thinking.rs / usage.rs       # 深度思考裁决与用量聚合视图
├── repository/                  # 会话 SQLite 领域仓储目录（纯读路径走 WAL 只读连接池）
│   ├── mod.rs                   # 仓储统一门面与重导出
│   ├── sessions.rs              # 会话元数据、回收站、项目归档与运行偏好
│   ├── messages.rs              # 消息索引、分页回溯与上下文快照
│   ├── projects.rs              # 项目元数据 CRUD
│   ├── usage.rs                 # 逐请求 token 用量明细与聚合统计
│   └── tests.rs                 # 仓储集成与列一致性测试
├── resource_repository.rs       # 附件/资源 SQLite 仓储
└── memory.rs                    # 会话记忆与上下文压缩（视图引用方案）
```

视图引用方案：`session_messages`（唯一数据源，只增不改） + `session_memory`（只存 message_id 列表），压缩产生 `source='compact'` 摘要消息，原始消息永久可恢复。

关注点：

- 会话生命周期问题优先看 `session/mod.rs` 和 `command/session.rs`。
- Agent 执行记录或前端执行面板异常优先看 `orchestration/agent_runs.rs`。
- 子代理运行、取消、事件查询异常优先看 `orchestration/subagents.rs`。
- 任务列表与任务状态异常优先看 `orchestration/tasks.rs` 和 `tools/task_tools/`。

## 回滚引擎与多 Agent 沙盒：`core/rollback/` + `core/orchestration/multi_agent/`

```text
rollback/
├── mod.rs                       # 回滚引擎模块导出
├── checkpoint_service.rs        # 检查点目标解析、撤回预览与文件回滚编排服务
├── patch_store.rs               # 补丁与用户消息关联 SQLite 仓储
├── snapshot.rs                  # 文件级快照结构与快照树
├── patch.rs                     # 文件变更 Patch（Create/Update/Delete/Rename）
├── replay.rs                    # 快照重放 + 原子文件回滚（staging + rename）
├── store.rs                     # 快照 SQLite 持久化
├── gc.rs                        # 三阶段垃圾回收（脱离分支 → 孤儿快照 → 孤儿内容）
├── trash.rs                     # 软删除回收站管理
├── journal.rs                   # 操作日志
├── session_manager.rs           # 会话级快照管理器与注册表（双检锁 + spawn_blocking + 空闲 LRU 回收）
└── rollback_logger.rs           # 回滚日志

orchestration/multi_agent/
├── sandbox.rs                   # 沙盒隔离
└── merge.rs                     # LCA 三方合并 + 冲突解决
```

相关命令入口：

- 检查点：`command/checkpoint.rs`
- 快照：`command/snapshot.rs`
- 沙盒：`command/sandbox.rs`
- 合并：`command/merge.rs`

## 复杂任务检测：`core/complex_task.rs`

方案审批流程的两道确定性检测（正则，零 LLM 开销），与模型的语义判断互补：

- 前置 `is_complex_task`：识别用户输入中"需要方案审批的复杂任务"表达，命中则
  pipeline 首轮强制切换 Plan 模式；其余输入不做意图区分，直接交给主 LLM 结合
  上下文处理。误判可按 mode/plan.md 的降级条件自行切回 Edit。
- 后置 `detect_plan_in_text`：Edit/Plan 模式下检测 LLM 是否绕过 `ProposePlan`
  把方案写进回复正文，命中则重定向到方案审批流程。

## 运行时数据路径

`src/lib.rs` 会检测运行环境并把数据目录锁定到 `data/`（`AGENT_HOME_DIR`）：

```text
pnpm tauri dev：       项目根目录/data/
cargo run（src-tauri）：项目根目录/data/
打包后：               可执行文件所在目录/data/
```

后端路径相关逻辑集中在：

- `src/lib.rs`：启动时检测、创建数据目录。
- `infra/config/data_paths.rs`：统一生成 SQLite、全局数据、图片、会话、快照等路径。

## 常用开发命令

在仓库根目录运行：

```bash
pnpm tauri dev                   # 启动桌面开发模式
pnpm tauri build                 # 打包桌面应用
```

在 `src-tauri/` 目录运行：

```bash
cargo test                       # 运行 Rust 测试
cargo check                      # Rust 类型检查
cargo fmt                        # Rust 格式化
cargo clippy                     # Rust lint 检查
```

## Agent 快速定位表

| 需求 | 优先查看 |
| --- | --- |
| 前端调用后端命令失败 | `src/lib.rs`、`src/command/*` |
| 用户发送消息后的 Agent 主流程 | `core/agent/mod.rs`、`core/agent/pipeline/` |
| 中断恢复 Agent run | `core/agent/pipeline/`（`resume_pipeline` / `recovery.rs`）、`command/session.rs`（`prepare_resume_agent_run`） |
| SSE 流式输出、thinking、工具调用解析异常 | `core/agent/stream.rs` |
| 反思审查行为异常 | `core/agent/reflection/` |
| 工具执行结果异常 | `core/agent/tools_runner.rs`、`core/tools/mod.rs`、具体工具文件 |
| 文件读写/搜索/目录工具异常 | `core/tools/file_tools/` |
| 权限弹窗或危险命令判断异常 | `core/tools/framework/permission.rs`、`core/tools/shell_tools/security.rs`、`command/permission.rs` |
| 模型参数、thinking、vision 能力异常 | `model_registry.json`、`infra/llm/registry.rs`、`infra/llm/api_format.rs` |
| OpenAI/Anthropic 协议兼容问题 | `infra/llm/request_builder.rs`、`infra/llm/api_format.rs`、`infra/llm/adapters.rs` |
| Token 计数不准确 | `infra/llm/token_count.rs` |
| 会话、历史、工作区恢复异常 | `core/session/`、`command/session.rs`、`infra/config/data_paths.rs` |
| 数据库 schema / 迁移异常 | `infra/db/schema/`、`infra/db/mod.rs` |
| Agent 执行记录或执行面板异常 | `core/orchestration/agent_runs.rs`、`command/session.rs` |
| 子代理异常 | `core/agent/subagent_runner.rs`、`core/orchestration/subagents.rs`、`core/tools/agent_tools/subagent.rs` |
| 任务系统异常 | `core/orchestration/tasks.rs`、`core/tools/task_tools/` |
| 快照、回滚异常 | `core/rollback/`、`command/{snapshot,checkpoint}.rs` |
| 沙盒、合并异常 | `core/orchestration/multi_agent/`、`command/{sandbox,merge}.rs` |
| 复杂任务误判 | `core/complex_task.rs` |
| 配置读写异常 | `infra/config/config.rs`、`command/config.rs` |

## 修改约束

- 不要删除已有中文注释。
- 新增后端错误类型优先使用 `thiserror`，不要随意返回裸字符串错误。
- 新 API 格式应扩展 `ApiFormat` 与 `infra/llm/request_builder.rs`，不要在业务代码中新增零散格式判断。
- 新 Tauri 命令需要同时实现命令函数并在 `src/lib.rs` 注册。
- 工具定义统一通过 `define_tools!` / `tool_def!` 宏注册，保证工具 schema 稳定以利于 prompt cache。
- 修改工具、Shell、文件写入、回滚、合并等能力时，必须考虑权限审批、快照记录和用户数据安全。