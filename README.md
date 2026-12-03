# JarvisAgent

[![CI](https://github.com/myismu/JarvisAgent/actions/workflows/ci.yml/badge.svg)](https://github.com/myismu/JarvisAgent/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/myismu/JarvisAgent)](https://github.com/myismu/JarvisAgent/releases)
[![License](https://img.shields.io/github/license/myismu/JarvisAgent)](LICENSE)

<div align="center">

**自带 API Key 的桌面端 AI 编程助手**

读懂整个项目、先出方案再动手、改错随时退回、客户端内一站式管理 Git 与 GitHub。

Windows 桌面端 · 12 家主流模型厂商与自定义接口 · 内置 Git / GitHub 工作台 · 支持 LSP 与 MCP 扩展

<a href="SCREENSHOTS.md"><img src="screenshots/01-main-chat.png" alt="JarvisAgent 主界面" width="820"></a>

<sub><a href="SCREENSHOTS.md">点击查看全部 20 张功能与界面导览</a> · <a href="https://github.com/myismu/JarvisAgent/releases">下载最新版本（Windows）</a></sub>

</div>

---

## 核心功能

### 1. Core Workflow（读懂项目，先谋后动）

- **Edit / Plan Mode（编辑与规划双模式）**：小改动直接用「编辑模式」落地；跨文件开发或重构可切到 **规划模式（Plan Mode）**，由助手先分析代码并提交结构化实施方案，你可以直接审阅甚至在线修改方案内容，确认同意后再开始写代码。
- **AskUser（运行期交互咨询）**：当需求存在歧义或有多种实现思路时，助手会弹出选择题卡片（支持单选、多选、自定义补充与「跳过，按推荐继续」），听取你的决定后再继续执行，避免跑偏返工。
- **Sub-Agents（复杂任务拆分与多助手协作）**：面对多模块任务时，可将工作拆分为多个子任务并行推进；顶部提供独立的子助手页签，方便随时查看每个子助手的执行进度与完整轨迹。
- **多模态与实时预览**：支持直接粘贴或上传截图辅助定位界面与报错问题；回复中的 HTML / SVG 内容支持内联实时预览，并可拖拽调整预览高度或一键全屏放大。

### 2. Human-in-the-Loop（动手前先问你，安全有底线）

- **Permission Approval（三档权限审批）**：按你的习惯随时切换审批松紧度：
  - **请求审批（默认）**：改文件、删文件、跑命令前都会先征求同意。
  - **帮我批准**：常规编辑自动放行，删除、改名、执行命令或批量修改前再向你确认。
  - **完全批准**：常规改动与命令自动放行，仅对高风险危险命令保留一次确认。
- **审批卡片支持双向附言**：确认时可选择「允许一次」「本项目允许」或「拒绝」。无论允许还是拒绝，都可以附带一句说明（例如「允许，顺便清理引用」或「别删，改成加注释」），助手会立即按你的要求调整做法。
- **一键只读保护**：输入栏提供独立的只读开关，打开后全面禁止写文件和修改工作区的命令，适合只想读代码、查逻辑、做调研的场景。
- **目录边界与异常恢复**：打开本地项目后自动限定在当前项目目录内操作，危险命令自动预警；应用意外中断后，可恢复未完成的会话进度。

### 3. Checkpoints & Branching（改坏了随时退，还能开分支对比思路）

- **单轮改动汇总与行级 Diff**：助手修改文件后，回复底部会自动折叠汇总本轮涉及的文件列表与增删行数，点开即可直接查看绿增红删的行级差异（Diff）。
- **Change History（改动记录与时间线回退）**：顶部「改动记录」页签以彩色轨道快照树记录每一步代码快照，点击任意历史节点即可查看改动明细，并可一键回退到指定状态。
- **Conversation Branching（多分支对话树）**：想在同一基础上对比两种实现思路时，可从任意历史节点新建分支。切换分支时，工作区代码、对话内容与助手记忆会同步切换，互不干扰；不再需要的分支也可随时安全删除。

### 4. Git & GitHub Workbench（不出客户端，一站式协作）

- **Git Changes & Git Log（可视化本地 Git 工作台）**：标题栏实时显示当前分支、未提交改动数与远程同步状态，点击即可进入整页工作台，支持文件暂存与撤销、工作区储藏（Stash）、**AI 自动生成提交说明**、分支拓扑图、分支与标签（Tag）管理以及创建 Release。
- **GitHub 账号与仓库闭环**：在「设置 -> 账号」登录 GitHub 后，可直接在侧边栏后台克隆远程仓库、将本地项目一键发布到 GitHub，并在工作台顶部查看 GitHub Actions 的 CI 状态灯。
- **AI Code Review（PR 三栏代码审查）**：内置三栏 Pull Request（拉取请求）审查工作台，支持按「当前仓库 / 我创建的 / 待我审查」筛选或粘贴链接直达；可一键发起 AI 审查，自动标出严重缺陷、潜在风险与改进建议，支持勾选回写 GitHub 评审，或一键带回主对话交给助手修复。
- **Issue-to-Branch（GitHub Issues 联动开发）**：支持在客户端内浏览、筛选与新建 Issue（可由 AI 根据一句话起草结构化内容）；点击「建分支并交给 Jarvis 解决」，即可自动切出规范分支并将 Issue 上下文带入新对话开始实现。

### 5. Extensions & Code Intelligence（更懂代码，也更易扩展）

- **LSP（Language Server 语言服务）**：内置 TypeScript、Rust、Python、Java、Go、C++ 语言服务管理（用于编译器级查找代码定义、引用、提取骨架与写后编译检查）。在「设置 -> 语言服务」中可一键安装或配置本机路径，安装过程在标题栏后台展示实时日志，不打断当前对话。
- **Skills（技能管理）**：支持在扩展中心浏览、启停和查看本地技能文档（`SKILL.md`），为助手补充团队编码规范或专项工作流。
- **MCP（Model Context Protocol 外部服务）**：支持添加或导入 JSON 配置本地 stdio 与远程 HTTP 型 MCP 服务，提供 **GitHub MCP 令牌桥接**一键接入；在聊天输入框内可快捷选择并渲染 MCP 提供的提示词模板。
- **Memory & Compaction（跨会话记忆与长对话整理）**：自动记住你的身份背景与常用协作偏好，省去每次重复说明；对话较长时自动摘要整理上下文，同时完整保留历史消息。

### 6. BYOK & Observability（自带 API Key，消耗全透明）

- **多厂商自由切换（Bring Your Own Key）**：无需绑定特定平台，使用自己的 API Key 即可运行；内置 **12 家主流模型厂商、87 个在售模型** 的能力识别与模型下线提醒，同时兼容任意 OpenAI / Anthropic 格式的中转服务或本地模型。
- **Model Presets & Thinking（多预设与深度思考控制）**：支持维护多套模型预设并自由排序，对话过程中可在输入栏直接切换预设、上下文窗口与深度思考强度；还可单独配置轻量的工具代理模型处理后台总结与辅助任务，有效控制成本。
- **Prompt Cache & Agent Monitor（缓存命中与独立监控窗口）**：输入栏底部实时展示上下文占用比例与累计 **Prompt Cache（缓存命中率）**（按主对话 / 子 Agent / 系统开销分项拆解）；点击右上角打开独立监控窗口，可随时管理已授权权限、查看上下文构成与各子助手实时进度。

### 7. Personalization（顺手的桌面个性化体验）

- **Appearance（外观与主题自定义）**：支持跟随系统 / 浅色 / 深色模式、高对比度、自定义字体与字号（12px–18px）、浅色与深色两套独立配色自定义（含「Claude 暖纸」等预设）、代码高亮风格以及消息气泡透明度调节。
- **双交流风格与双语言**：支持简体中文与英文界面；提供「普通用户」与「开发者」两种交流风格，按你的偏好调整回复详略与展示方式。
- **System Prompts & Tools（提示词、个人规范与工具开关）**：在设置中可直接管理跨项目的个人开发规范（`custom_rules.md`）与内置提示词，并支持弹窗预览最终拼装全文；内置工具支持按需逐个开关。
- **后台静默更新**：自动检查并后台下载新版本，由你决定何时安装重启。

---

## 快速上手

### 1. 下载安装

前往 [GitHub Releases](https://github.com/myismu/JarvisAgent/releases) 下载最新的 Windows 安装包并安装（后续新版本可在应用内直接更新）。

### 2. 配置你的第一个模型

首次启动后，点击左下角 **设置 -> 模型预设**：

1. 选择接口格式（`OpenAI 兼容` 或 `Anthropic 原生`）。
2. 填入 **Base URL**（接口地址）与 **API Key**。
3. 填写 **主模型**（日常对话与写代码使用）和可选的 **工具模型**（用于摘要整理等后台轻量任务）。
4. 点击保存即可开始使用；需要时可以新建多套预设，在聊天输入栏随时切换。

### 3. 打开项目开始对话

- 点击侧边栏 **打开项目**，选择本地代码文件夹，或点击 **克隆 GitHub 仓库** 拉取远程代码。
- 如果只是日常问答、写独立脚本或排查零散问题，也可以直接点击 **新建对话** 开启独立会话。

### 4. 认识输入栏常用控制项

| 控件 | 可选项 | 使用建议 |
|---|---|---|
| **工作模式** | 编辑 / 规划 | 明确的小改动选「编辑」直接动手；涉及多文件的较大改动选「规划」，先审阅方案再执行 |
| **审批档位** | 请求审批 / 帮我批准 / 完全批准 | 按信任程度调整操作前是否需要你确认；审批卡拒绝时可附带说明引导修改 |
| **只读保护** | 开 / 关 | 只想阅读代码、分析问题时开启，避免任何文件改动 |
| **深度思考** | 开 / 关 / 思考强度 | 常规问答可关闭以加快响应，复杂设计与疑难排查时开启并按需调高强度 |

---

## 支持的模型厂商

内置以下 12 家主流厂商的模型能力识别（自动识别上下文窗口、视觉输入、深度思考能力及模型生命周期状态），并支持任意兼容 OpenAI 或 Anthropic 协议的第三方接口：

| 厂商 | 代表模型系列 | 厂商 | 代表模型系列 |
|---|---|---|---|
| **OpenAI** | GPT 系列 | **字节跳动** | 豆包 Seed 系列 |
| **Anthropic** | Claude 系列 | **百度** | 文心 ERNIE 系列 |
| **Google** | Gemini 系列 | **腾讯** | 混元 Hy 系列 |
| **DeepSeek** | DeepSeek V4 / Flash 系列 | **月之暗面** | Kimi 系列 |
| **阿里云** | 通义千问 Qwen 系列 | **MiniMax** | MiniMax M 系列 |
| **智谱** | GLM 系列 | **小米** | MiMo 系列 |

---

## 相关文档

- [功能与界面导览（SCREENSHOTS.md）](SCREENSHOTS.md) — 图文浏览核心交互界面与设置页面
- [版本更新日志（RELEASE_NOTES.md）](RELEASE_NOTES.md) — 查看最新版本的详细功能与修复说明
- 系统内部设计与技术架构文档将在后续单独提供

<details>
<summary>从源码运行与构建（开发者）</summary>

JarvisAgent 基于 Tauri 2 + Rust + Vue 3 构建，本地编译需准备 Node.js >= 18、pnpm 与 Rust 1.95.0（见 `rust-toolchain.toml`）。

```bash
pnpm install        # 安装前端依赖
pnpm tauri dev      # 开发模式（热更新）
pnpm test           # 前端单元测试（后端测试在 src-tauri/ 下运行 cargo test）
pnpm build          # 前端类型检查与构建
pnpm tauri build    # 生产打包（本地打包安装包需配置 TAURI_SIGNING_PRIVATE_KEY）
```

</details>

---

## 致谢

- **[learn-claude-code](https://github.com/shareAI-lab/learn-claude-code)** — 早期 Agent 设计思路的灵感来源

## 许可证

MIT License
