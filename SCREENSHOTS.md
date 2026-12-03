# 功能与界面导览

[<- 返回 README](README.md)

以下 20 张截图均取自实际运行的 JarvisAgent `v0.12.0` 桌面端（Windows 11），按日常编程工作流分组，标题采用 Agent 行业通用术语配中文说明。

**目录**
- [一、Agent 核心协作（Core Workflow）](#一agent-核心协作core-workflow)
  - [1. Workspace（主工作区与对话）](#1-workspace主工作区与对话)
  - [2. Plan Mode（规划模式与方案审批）](#2-plan-mode规划模式与方案审批)
  - [3. Permission Approval（操作前权限确认）](#3-permission-approval操作前权限确认)
  - [4. AskUser（运行期交互咨询）](#4-askuser运行期交互咨询)
- [二、快照与多分支（Checkpoints）](#二快照与多分支checkpoints)
  - [5. Change History（改动记录与多分支对话树）](#5-change-history改动记录与多分支对话树)
- [三、Git 与 GitHub 工作台（Git Workbench）](#三git-与-github-工作台git-workbench)
  - [6. Git Changes（工作区变更与 AI 提交）](#6-git-changes工作区变更与-ai-提交)
  - [7. Git Log（提交历史与分支拓扑图）](#7-git-log提交历史与分支拓扑图)
  - [8. AI Code Review（GitHub PR 三栏审查）](#8-ai-code-reviewgithub-pr-三栏审查)
  - [9. GitHub Issues（Issue 联动开发）](#9-github-issuesissue-联动开发)
- [四、扩展与代码智能（Extensions）](#四扩展与代码智能extensions)
  - [10. Skills（技能管理）](#10-skills技能管理)
  - [11. MCP（外部工具与数据服务）](#11-mcp外部工具与数据服务)
  - [12. LSP（语言服务引擎）](#12-lsp语言服务引擎)
- [五、可观测性与系统设置（Monitor 与 Settings）](#五可观测性与系统设置monitor-与-settings)
  - [13. Prompt Cache（上下文与缓存命中）](#13-prompt-cache上下文与缓存命中)
  - [14. Agent Monitor（独立监控窗口与 Sub-Agents）](#14-agent-monitor独立监控窗口与-sub-agents)
  - [15. Model Presets（模型预设与能力识别）](#15-model-presets模型预设与能力识别)
  - [16. General Settings（常规设置）](#16-general-settings常规设置)
  - [17. Appearance（外观与主题定制）](#17-appearance外观与主题定制)
  - [18. System Prompts（提示词、个人规范与拼装预览）](#18-system-prompts提示词个人规范与拼装预览)
  - [19. Tools（内置工具开关）](#19-tools内置工具开关)

---

## 一、Agent 核心协作（Core Workflow）

### 1. Workspace（主工作区与对话）

<img src="screenshots/01-main-chat.png" alt="JarvisAgent 主工作区与对话界面" width="880">

- **左侧导航栏**：集中提供「新建对话」「打开项目」「克隆 GitHub 仓库」「扩展」「归档」五大高频入口，下方按项目清晰分组展示各会话的更新时间与 Token 消耗。
- **顶部标题栏**：左侧可随时折叠侧边栏或进入当前项目的 Git 工作台；右侧按需浮现后台克隆、语言服务安装与应用更新状态胶囊，零干扰展示后台进度。
- **底部输入栏**：快速切换模型预设、工作模式（编辑 / 规划）及更多会话级控制项，未绑定项目目录时左上角清晰标出「独立对话」范围提示。

---

### 2. Plan Mode（规划模式与方案审批）

<img src="screenshots/03-plan-approval.png" alt="Plan Mode 规划模式与方案审批面板" width="880">

- 面对跨文件改造或较复杂需求时，切换到 **规划模式（Plan Mode）**，助手会先调研代码并提交结构化实施方案，在审批通过前不会改动任何工作区文件。
- 右侧 **方案审批（Plan Review）** 面板以 Markdown 清晰展示需求理解、变更范围、目录结构与实施步骤，支持点击 **编辑** 直接在线微调方案细节。
- 审阅无误后点击 **同意** 即可自动开始执行，不满意时点击 **拒绝** 继续调整。

---

### 3. Permission Approval（操作前权限确认）

<img src="screenshots/02-permission-modal.png" alt="Permission Approval 操作前权限确认卡片" width="880">

- 采用 **Human-in-the-Loop（人机协同确认）** 机制：当助手准备新建、修改、删除文件或运行命令时，输入栏正上方会贴合弹出权限确认卡片，清楚列出待执行工具、目标路径与允许范围。
- 提供 **允许一次（A）**、**本项目允许（S）** 与 **拒绝（R）** 三个快捷按钮。
- 无论允许还是拒绝，都可以直接在卡片内输入附言（例如「允许，顺便清理引用」或「别删，改成加注释」），助手会立即按你的指示调整操作。

---

### 4. AskUser（运行期交互咨询）

<img src="screenshots/12-ask-user-card.png" alt="AskUser 运行期交互咨询卡片" width="880">

- 执行或规划过程中遇到需求歧义或方案分叉时，助手不会擅自猜测，而是调用 **AskUser** 在输入栏上方弹出结构化选择题卡片。
- 支持多题分步切换、单选 / 多选选项说明与自定义补充回答；如果不想细选，也可以直接点击 **跳过，按推荐继续** 让助手按推荐方案推进。

---

## 二、快照与多分支（Checkpoints）

### 5. Change History（改动记录与多分支对话树）

<img src="screenshots/11-change-history-branch.png" alt="Change History 改动记录与多分支对话树" width="880">

- 当会话产生文件改动或派发子助手后，对话区顶部会出现 **主对话 / 子 Agent / 改动记录** 页签栏，随时切换查看不同维度信息。
- 左侧以彩色轨道快照树记录每一次代码变更节点（含文件数与增删行统计），支持在任意节点点击 **分叉** 创建新分支，也可通过右上角下拉菜单跨分支切换——切换时工作区代码、对话流与助手记忆同步联动。
- 右侧展示选中节点的改动文件列表与行级 Diff 预览，并支持一键 **回滚到此版本**，改坏了随时退得回去。

---

## 三、Git 与 GitHub 工作台（Git Workbench）

### 6. Git Changes（工作区变更与 AI 提交）

<img src="screenshots/13-git-changes-log.png" alt="Git Changes 工作区变更与 AI 提交" width="880">

- 点击标题栏左侧的 Git 状态胶囊即可进入整页 Git 工作台，支持在工作台顶部一键跨项目切换仓库。
- **变更（Changes）** 页签左侧支持按路径筛选文件、批量勾选暂存 / 撤销与管理工作区储藏（Stash），下方提交区支持点击 **AI 生成** 自动归纳本次改动并撰写提交说明。
- 右侧实时渲染选中文件的行级绿增红删 Diff 预览。

---

### 7. Git Log（提交历史与分支拓扑图）

<img src="screenshots/13b-git-log-graph.png" alt="Git Log 提交历史与分支拓扑图" width="880">

- **历史（Log）** 页签采用三栏布局：左侧管理本地分支、远程分支与 Tags 标签（支持快捷新建分支与标签）。
- 中间展示带搜索过滤的连续分支拓扑图与提交记录，清晰标出当前 HEAD、远程跟踪分支及各个版本标签。
- 右侧列出选中提交涉及的改动文件列表与提交详情，支持直接给指定提交打标签或点击文件查看当次代码对比。

---

### 8. AI Code Review（GitHub PR 三栏审查）

<img src="screenshots/14-github-pr-review.png" alt="AI Code Review GitHub PR 三栏审查工作台" width="880">

- **审查（Review）** 页签提供完整的三栏 Pull Request 代码审查体验：左侧支持粘贴 GitHub PR 链接直达，或按「当前仓库 / 我创建的 / 待我审查」快速筛选。
- 中间展示 PR 分支流向、变更统计与逐文件行级 Diff，顶部同步显示仓库 GitHub Actions 的 CI 状态灯。
- 右侧内置 **AI 审查** 面板：可输入自定义审查重点并一键发起扫描，自动输出审查总览与分级别问题卡片（严重缺陷 / 潜在风险 / 改进建议），支持勾选后直接 **提交评审到 GitHub**，或点击 **在对话中让 Jarvis 修复** 一键带回主对话落地修改。

---

### 9. GitHub Issues（Issue 联动开发）

<img src="screenshots/15-github-issues.png" alt="GitHub Issues 浏览与一键建分支开发" width="880">

- **Issues** 页签支持按编号/标题/标签搜索、按状态与「仅看指派给我」筛选，也可点击 **+ 新建** 在客户端内直接起草并发布 Issue。
- 右侧完整呈现 Issue 正文，并自动推荐规范分支名（如 `feat/issue-1`）。
- 点击 **建分支并交给 Jarvis 解决** 即可自动切出对应分支，并将 Issue 上下文带入新对话开始开发；也可以选择 **仅带入对话（不切分支）** 灵活处理。

---

## 四、扩展与代码智能（Extensions）

### 10. Skills（技能管理）

<img src="screenshots/09-skills.png" alt="Skills 技能管理界面" width="880">

- 侧边栏点击 **扩展** 即可进入整合了「技能 / MCP 服务 / 市场」的扩展中心。
- **技能（Skills）** 页签以卡片形式展示本地 `SKILL.md` 技能，清晰标注每项技能的说明与 Token 占用，支持一键开关或点击 **查看详情** 阅读完整规范。

---

### 11. MCP（外部工具与数据服务）

<img src="screenshots/16-extensions-mcp.png" alt="MCP Model Context Protocol 外部服务管理" width="880">

- **MCP 服务（Model Context Protocol）** 页签用于给助手接入外部工具、数据库与云端能力，支持可视化 **+ 添加服务** 或直接 **导入 JSON** 配置。
- 同时兼容 **远程 HTTP**（支持 **GitHub 令牌桥接**，免手动复制个人访问令牌）与 **本地 stdio** 服务；卡片直观展示运行状态、工具数、资源数、模板数与信任状态，支持手动启停、编辑与详情查看。

---

### 12. LSP（语言服务引擎）

<img src="screenshots/18-settings-lsp.png" alt="LSP 语言服务引擎管理界面" width="880">

- 在「设置 -> 语言服务」中可一键启用 **LSP（Language Server Protocol）** 语义增强，让助手在查找定义、追踪引用、提取代码骨架与写后编译检查时获得编译器级精度。
- 支持配置最大同时活跃进程数与空闲自动回收时间以严格控制内存；下方覆盖 TypeScript / Rust / Python / Java / Go / C++ 多语言环境，支持一键受管安装/卸载、启停控制及自定义本机路径配置。

---

## 五、可观测性与系统设置（Monitor 与 Settings）

### 13. Prompt Cache（上下文与缓存命中）

<img src="screenshots/04-context-usage.png" alt="Prompt Cache 上下文占用与缓存命中提示" width="880">

- 将鼠标悬停在输入栏底部的指标上，即可查看本次请求与整个会话的 **缓存命中率（Prompt Cache）** 及详细 Token 消耗。
- 明细按 **主对话 / 子 Agent / 系统开销** 分行列出输入、命中、未命中与输出量，让你一眼看清长对话的真实开销与缓存省费效果。

---

### 14. Agent Monitor（独立监控窗口与 Sub-Agents）

<img src="screenshots/10-monitor-window.png" alt="Agent Monitor 独立监控窗口与 Sub-Agents 进度" width="880">

- 点击主界面右上角图标即可打开独立监控窗口，适合放在副屏或主窗口旁持续观察，并与主窗口自动同步当前会话、主题和语言。
- 窗口顶部展示当前项目已允许的权限条数并支持 **全部撤销**；中部以环形图呈现上下文预算（已用 / 剩余 / 输出预算）、手动 **压缩** 入口与分项占用构成（System Prompt / Tools Schema / Session Messages）。
- 底部实时追踪 **子 Agent（Sub-Agents）** 各任务执行进度与步数，点击 **查看对话** 可直达对应子助手的完整执行轨迹。

---

### 15. Model Presets（模型预设与能力识别）

<img src="screenshots/06-settings-presets.png" alt="Model Presets 模型预设与能力识别界面" width="880">

- 在「设置 -> 模型预设」中管理多套 API 预设，支持同时配置 `OpenAI 兼容` 与 `Anthropic 原生` 接口，并可设置全局预设与自定义排序。
- 输入模型名称后自动识别并展示能力徽章（已识别 / 深度思考 / 多模态 / 上下文窗口 / 最大输出），支持独立配置输出上限、工具代理模型与采样高级参数，点击 API Key 右侧图标可临时明文核对。

---

### 16. General Settings（常规设置）

<img src="screenshots/05-settings-general.png" alt="General Settings 常规设置界面" width="880">

- 左侧导航清晰划分为 **常规设置 / 外观 / 模型预设 / 提示词 / 工具 / 语言服务 / 账号 / 关于** 共 8 个页签。
- 常规设置页集中管理界面语言、用户类型（普通 / 开发者）、默认工作模式（编辑 / 规划）、默认权限档位、深度思考默认档位、**Reflection（反思模式）**、Shell 执行环境与崩溃保护等常用偏好。

---

### 17. Appearance（外观与主题定制）

<img src="screenshots/17-settings-appearance.png" alt="Appearance 外观与主题定制界面" width="880">

- 独立的外观设置页支持切换跟随系统 / 浅色 / 深色模式、默认 / 高对比度、界面字体与 12px–18px 全局字号。
- 浅色与深色主题各自独立保存配色预设（如「Claude 暖纸」），并支持自由定制背景色、前景色、强调色、代码高亮风格与消息气泡透明度，随时可一键恢复默认。

---

### 18. System Prompts（提示词、个人规范与拼装预览）

<img src="screenshots/07-settings-prompts.png" alt="System Prompts 提示词与个人开发规范编辑" width="880">

<img src="screenshots/07b-settings-prompts-preview.png" alt="System Prompts 拼装结果预览弹窗" width="880">

- 支持在界面中直接管理跨项目生效的 **个人开发规范（`custom_rules.md`）**，以及基础规则、回复风格、工作模式与系统环境等全部内置提示词，随时编辑保存或恢复出厂版本。
- 点击左上角 **预览拼装全文** 即可弹出拼装预览窗口，分别查看 `主 Agent system`、`子代理 system` 与 `动态上下文` 三条链路最终发给模型的完整文本，透明可控。

---

### 19. Tools（内置工具开关）

<img src="screenshots/08-settings-tools.png" alt="Tools 内置工具按需开关界面" width="880">

- 支持按名称、分类或描述快速搜索，并逐个开启或关闭助手可用的内置工具（如 `RunCommand`、`FindFiles`、`SearchRepo`、`SymbolSearch`、`ListDirectory` 等）。
- 关闭工具后，助手在后续新会话中将无法看到或调用对应能力，方便按不同项目场景精细控制工具范围。
