# 系统提示词多语言资源目录（zh / en）

本目录存放 JarvisAgent 全部编译期内嵌的系统提示词、拼装模板与后台辅助提示词，由 [prompts.rs](../prompts.rs) 经 `include_str!()` 在编译期静态打包进二进制，无需额外 i18n 运行时依赖。

## 维护铁律（修改前必读）

1. **中英文严格 1:1 同步**：修改 `zh/` 下任意一条提示词规则、模板或文案时，**必须同步修改 `en/` 下对应文件**，保证中英文两套提示词语义完全等价，防止行为漂移。
2. **不要在 `.md` 正文中写给开发者看的提醒注释**：正文会直接发送给大模型，多余注释只会消耗 token 并干扰模型判断。维护说明统一写在本文件或 `prompts.rs` 中。
3. **严禁破坏机器解析锚点与变量占位符**：
   - 所有工具名、参数名与 XML 标签名（如 `ReadFile`、`RunCommand`、`SwitchWorkMode`、`<context_snapshot>`、`<project_guide_update>`）在中英两版中必须保持原样拼写，不得翻译；
   - `templates/` 下的变量占位符（如 `{{workspace}}`、`{{body}}`、`{{cwd}}`、`{{read}}`）必须在中英两版完整保留，单测会自动校验无遗漏、无残留；
   - `internal/memory_curator.md` 中的五个规范小节标题（`## 身份` / `## 交互偏好` / `## 工程偏好` / `## 审美偏好` / `## 环境`）由 `core/tools/agent_tools/memory.rs` 的 `MEMORY_SECTIONS` 精确解析，英文版同样必须要求模型原样输出这五个小节标题。

## 目录结构

```text
prompts/
├── zh/                              # 中文提示词包
│   ├── strings.json                 # 强类型短标签表（PromptStrings，serde deny_unknown_fields）
│   ├── base_p0.md                   # 14 份可可视化编辑的内置系统提示词
│   ├── base_p0_write.md
│   ├── base_p1.md
│   ├── base_p1_write.md
│   ├── base_p2.md
│   ├── subagent.md
│   ├── audience/{developer,user}.md
│   ├── mode/{edit,plan}.md
│   ├── os/{windows,windows-bash,macos,linux}.md
│   ├── templates/                   # 后端拼装外壳模板（不可在设置页编辑）
│   │   ├── sandbox.md               # 占位符：{{workspace}}
│   │   ├── no_sandbox.md
│   │   ├── context_snapshot_rule.md
│   │   ├── personal_rules_wrap.md   # 占位符：{{body}}
│   │   ├── project_guide_wrap.md    # 占位符：{{body}}
│   │   ├── subagent_env.md          # 占位符：{{cwd}} {{sandbox_line}} {{os}}
│   │   └── capabilities_block.md    # 占位符：{{read}} {{write}} {{run_commands}} {{orchestrate}} {{delegate_line}} {{switch_mode}}
│   └── internal/                    # 后台辅助 Agent 提示词（不可在设置页编辑）
│       ├── memory_curator.md        # 全局记忆整理者
│       └── review_system.md         # 反思审查者（兼容 OK / NO: ... | 建议:/Suggestion: ...）
└── en/                              # 英文提示词包（与 zh/ 1:1 镜像对称）
```

## 新增或调整内置提示词检查清单

- **仅改规则内容**：同步修改 `prompts/zh/<path>` 与 `prompts/en/<path>`。
- **新增 / 删除 / 重命名可编辑内置提示词**：必须同步修改以下 4 处：
  1. `prompts/zh/<path>` 与 `prompts/en/<path>` 两份 `.md` 本体；
  2. `src-tauri/src/core/agent/prompts.rs` 中的 `PROMPT_FILES` 注册表；
  3. `src-tauri/src/core/agent/prompts.rs` 中的 `embedded_prompt_for()` 静态查表（`PromptLang::Zh` 与 `PromptLang::En` 两臂）；
  4. 前端 `src/locales/zh-CN.json` 与 `src/locales/en-US.json` 中的 `settings.prompts.files.<key>` 名称与简介（文件名去 `.md` 后将 `/` 与 `-` 替换为 `_`）。
- **修改短标签字段**：同步更新 `prompts/zh/strings.json`、`prompts/en/strings.json` 与 `prompts.rs::PromptStrings` 结构体。

## 改完必跑的守卫测试

```bash
cargo test --manifest-path src-tauri/Cargo.toml --lib -- core::agent::prompts::tests core::tools::framework::agent_registry core::tools::framework::capabilities core::agent::reflection
```

上述单测会自动检查：
- `zh/` 与 `en/` 全部 14 份内置文件 1:1 存在且非空；
- 两份 `strings.json` 严格匹配 `PromptStrings` 强类型字段（缺字段或拼错即失败）；
- 全部模板占位符完整且拼装产物无未替换的 `{{...}}`；
- 中英文提示词中出现的每一个 PascalCase 工具名均已真实注册于 `ToolRegistry`（防止写错或引用退役工具名）。
