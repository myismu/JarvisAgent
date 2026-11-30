//! # request_builder.rs — LLM 请求体构建（模型接入层）
//!
//! 职责单一：把「已经备好的请求输入」组装成发往厂商的 wire format。
//!
//! ## 为什么在这里，而不是在 agent pipeline 里
//!
//! 构建请求体做的是**协议适配**——把内部数据结构翻译成 Anthropic / OpenAI 的
//! 报文形状。这是 transport 关注点，属于基建层；放在 core 的 pipeline 里，等于
//! 让编排层知道协议细节。
//!
//! ## 设计约定（与 `core/tools/framework/policy.rs::JudgementInput` 同源）
//!
//! `LlmRequestInput` 里**全部是「已经查明的事实」**，本模块不做 IO、不改状态。
//! 需要副作用的动作（例如更新上下文监控快照）由调用方在组装输入**之前**完成，
//! 不得混进这里——构建函数不该有副作用。
//!
//! ## 约束
//!
//! - 内部统一按 Anthropic 结构建模（`AnthropicRequest`）；OpenAI 出口再翻译
//! - 模型相关的决策（是否支持采样参数、思考参数怎么写、思考是否真的开着）
//!   一律查注册表，不在本模块里硬编码厂商判断
//! - 主对话 / 子代理使用 `build_request_body()`（流式）；
//!   工具代理辅助任务（命名 / 反思审查 / 摘要压缩 / 记忆整理）统一使用
//!   `build_utility_request_body()`（非流式、无工具、能关思考则关、强制思考则降最低档）

use serde_json::Value;

use crate::infra::llm::api_format::ApiFormat;
use crate::infra::llm::{adapters, registry};
use crate::infra::types::models::{AnthropicRequest, Message, OpenAIRequest, StreamOptions};

/// 思考开启时输出预算下限判据：低于等于该阈值会被抬高到 [`THINKING_OUTPUT_FLOOR_TOKENS`]，
/// 防止思考过程占满预算导致正文被截断或返回空串（同时也满足 Anthropic `max_tokens > budget_tokens` 约束）。
const THINKING_OUTPUT_FLOOR_THRESHOLD: i32 = 1024;
const THINKING_OUTPUT_FLOOR_TOKENS: i32 = 4096;

/// 计算带思考兜底的有效输出上限（主对话与工具代理辅助调用共用，保证两条链路同源）。
fn apply_thinking_output_floor(max_tokens: i32, thinking_active: bool) -> i32 {
    if thinking_active && max_tokens <= THINKING_OUTPUT_FLOOR_THRESHOLD {
        THINKING_OUTPUT_FLOOR_TOKENS
    } else {
        max_tokens
    }
}

/// 构建请求体所需的全部输入。
///
/// 刻意**不接整个 pipeline 状态**：把依赖从「隐含」变成「声明」，这样
/// ① 看结构体就知道这个函数依赖什么；② 不搭 pipeline 也能测；③ 想搬走随时能搬。
#[derive(Debug, Clone)]
pub struct LlmRequestInput {
    /// 模型 ID。用于查注册表：思考参数写法、是否支持采样参数、输出预算
    pub model_id: String,
    /// 端点地址。用于判断是否为需要在请求侧回填思考链的端点（DeepSeek 这类）
    pub base_url: String,
    /// 本会话固化的出口协议（Anthropic / OpenAI），决定走哪条翻译分支
    pub api_format: ApiFormat,
    /// 系统提示词。会话内保持字节恒定，是 prompt cache 命中的前提
    pub system_prompt: String,
    /// 已备好的历史快照：内部消息已过滤、图片已恢复、残缺工具配对已修复
    pub messages: Vec<Message>,
    /// 本轮的工具 schema
    pub tools: Vec<Value>,
    /// 输出预算。已由调用方经 `context_budget::resolve_output_budget` 解析完毕
    /// （该解析含「用户配置 > 注册表 > 常量兜底」三级，属调用方的职责）
    pub max_tokens: i32,
    /// 本轮的深度思考开关
    pub should_think: bool,
    /// 用户期望的思考深度档位（如 "low" / "high" / "max"），None 表示跟随模型默认
    pub thinking_effort: Option<String>,
    /// 采样参数。**是否真正下发由注册表决定**，此处只提供配置值
    pub temperature: Option<f32>,
    pub top_p: Option<f32>,
    pub top_k: Option<u32>,
}

/// 构建 LLM API 请求体（内部统一按 Anthropic 结构建模）
///
/// - 总是流式请求（`stream: true`），写入系统提示词、工具 schema、思考配置、温度等
/// - OpenAI 格式模型：经 adapters 翻译消息/工具，并按模型注册表注入各家「思考参数」
/// - 返回值第二项 `ApiFormat` 交给 stream.rs 与 UsageObservation，
///   协议差异在模型接入层内部消化
///
/// **纯函数**：不改入参、不读全局状态、不写日志以外的副作用。唯一的输出是返回值
/// 与一条 Anthropic 出口的调试打印。
pub fn build_request_body(input: LlmRequestInput) -> (Value, ApiFormat) {
    // 采样参数：注册表声明不接受的模型一律剥离。Anthropic 自 Opus 4.7 起、
    // 以及 Opus 5 / Sonnet 5 / Fable 5 全系已废弃 temperature/top_p/top_k，
    // 传了直接 400（改造前这个能力标志全仓没人读）。
    let sampling_ok = registry::supports_sampling_params(&input.model_id);

    // 思考参数走注册表统一决策（`registry::plan_anthropic_thinking`）。原先这里
    // 写死 `{type: enabled|disabled, budget_tokens: 1024}`，而该形态在 Opus 4.7
    // 及之后已被移除（Fable 5 系连 disabled 都拒），直连必然 400。
    let thinking_plan = registry::plan_anthropic_thinking(
        &input.model_id,
        input.should_think,
        input.thinking_effort.as_deref(),
    );
    let thinking_active = thinking_plan.thinking_active();

    // 输出预算兜底：思考模型需要思考空间，上限过小（≤1024）时抬到 4096。
    //
    // 用计划里的实际状态判断，而不是 `input.should_think`：`adaptive_only` 类模型
    // 无法关闭，调用方传 false 时思考依然是开着的。
    //
    // **提到变量、两条出口共用**。早先的写法是在 Anthropic 结构体上就地改字段
    // （`request_body.max_tokens = 4096`），而 OpenAI 出口读的是那个从未被改过的
    // 原值 —— 于是同一个模型、同一份配置，只因出口协议不同就发出不同的 max_tokens
    // （Anthropic 拿 4096，OpenAI 拿原值）。兜底的理由与协议无关，两条分支应当同源。
    let effective_max_tokens = apply_thinking_output_floor(input.max_tokens, thinking_active);

    let mut request_body = AnthropicRequest {
        model: input.model_id.clone(),
        max_tokens: effective_max_tokens,
        system: input.system_prompt.clone(),
        messages: input.messages,
        tools: input.tools,
        stream: true,
        thinking: thinking_plan.thinking,
        output_config: thinking_plan.output_config,
        temperature: if sampling_ok { input.temperature } else { None },
        top_p: if sampling_ok { input.top_p } else { None },
        top_k: if sampling_ok { input.top_k } else { None },
    };

    // 出网前把内部 Context 块降级为普通 Text（协议不认 "context" 类型）
    adapters::materialize_context_blocks_for_wire(&mut request_body.messages);

    if input.api_format.is_openai() {
        let backfill_reasoning = adapters::should_backfill_deepseek_reasoning_content(
            &input.model_id,
            &input.base_url,
            input.should_think,
        );
        let openai_msgs = adapters::translate_messages_to_openai_with_reasoning_backfill(
            &request_body.system,
            &request_body.messages,
            backfill_reasoning,
        );
        let openai_tools = adapters::translate_tools_to_openai(&request_body.tools);

        // OpenAI 出口：翻译消息/工具，并按模型注册表注入该模型的思考参数
        let mut openai_req = OpenAIRequest {
            model: input.model_id.clone(),
            max_tokens: Some(effective_max_tokens),
            messages: openai_msgs,
            tools: if openai_tools.is_empty() {
                None
            } else {
                Some(openai_tools)
            },
            stream: true,
            stream_options: Some(StreamOptions {
                include_usage: true,
            }),
            reasoning_effort: None,
            thinking: None,
            thinking_budget: None,
            enable_thinking: None,
            extra_body: None,
            parameters: None,
            temperature: request_body.temperature,
            top_p: request_body.top_p,
        };

        registry::apply_thinking_for_model(
            &mut openai_req,
            &input.model_id,
            input.should_think,
            input.thinking_effort.as_deref(),
        );
        (serde_json::to_value(openai_req).unwrap(), ApiFormat::OpenAI)
    } else {
        // Anthropic 出口的 thinking 块策略按服务商分两种：
        // - 真 Anthropic：无 signature 的 thinking 回传会被判 400 → 必须剥掉；
        // - DeepSeek 这类端点：思考模式下**要求**把 thinking 原样带回，剥掉会报
        //   `content[].thinking in the thinking mode must be passed back to the API`
        //   （与 OpenAI 出口的 reasoning_content 回填是同一件事的两面）。
        if adapters::should_strip_unsigned_thinking(
            &input.model_id,
            &input.base_url,
            input.should_think,
        ) {
            request_body.messages =
                adapters::strip_unsigned_thinking_for_anthropic(&request_body.messages);
        } else {
            println!(
                "[JARVIS] Anthropic 出口：保留无签名 thinking 块（{} 要求回传思考链）",
                input.model_id
            );
        }
        (
            serde_json::to_value(request_body).unwrap(),
            ApiFormat::Anthropic,
        )
    }
}

/// 工具代理非流式辅助调用的请求构建输入。
///
/// 统一服务于自动会话命名、反思审查、上下文压缩摘要、全局记忆整理 4 类任务：
/// - 始终非流式（`stream: false`）、不注入工具（`tools: []`）、不透传主预设采样参数；
/// - 思考策略固定为「能关闭就显式关闭；无法关闭则降到模型支持的最低思考档位」；
/// - 若模型被迫开启思考且 `max_tokens <= 1024`，自动抬高至 `4096` 防止思考链挤空正文。
#[derive(Debug, Clone)]
pub struct UtilityRequestInput {
    /// 工具代理模型 ID（`AgentConfig.utility_model`）
    pub model_id: String,
    /// 端点地址（用于判断 DeepSeek 等是否需回填思考链）
    pub base_url: String,
    /// 出口协议风格（Anthropic / OpenAI）
    pub api_format: ApiFormat,
    /// 系统提示词
    pub system_prompt: String,
    /// 消息序列（单轮提示或历史上下文）
    pub messages: Vec<Message>,
    /// 调用方期望的输出预算（开启思考且过小时会自动兜底抬升）
    pub max_tokens: i32,
}

/// 构建工具代理非流式请求体（纯函数，无 IO 副作用）。
///
/// 返回 `(序列化后的请求 JSON, 出口协议)`，让上层无需再各自拼装 OpenAI / Anthropic
/// 结构体，消除多处辅助调用思考参数与消息清洗策略分裂的问题。
pub fn build_utility_request_body(input: UtilityRequestInput) -> (Value, ApiFormat) {
    let mut messages = input.messages;
    // 出网前把内部 Context 块降级为普通 Text（协议不认 "context" 类型，反思审查等会携带会话历史）
    adapters::materialize_context_blocks_for_wire(&mut messages);

    if input.api_format.is_openai() {
        let mut openai_req = OpenAIRequest {
            model: input.model_id.clone(),
            max_tokens: Some(input.max_tokens),
            messages: Vec::new(),
            tools: None,
            stream: false,
            stream_options: None,
            reasoning_effort: None,
            thinking: None,
            thinking_budget: None,
            enable_thinking: None,
            extra_body: None,
            parameters: None,
            temperature: None,
            top_p: None,
        };

        // 工具代理思考策略：能关则关，不可关闭的模型压到最低思考档位
        let thinking_active =
            registry::apply_utility_thinking_for_openai(&mut openai_req, &input.model_id);
        let effective_max_tokens = apply_thinking_output_floor(input.max_tokens, thinking_active);
        openai_req.max_tokens = Some(effective_max_tokens);

        let backfill_reasoning = adapters::should_backfill_deepseek_reasoning_content(
            &input.model_id,
            &input.base_url,
            thinking_active,
        );
        openai_req.messages = adapters::translate_messages_to_openai_with_reasoning_backfill(
            &input.system_prompt,
            &messages,
            backfill_reasoning,
        );

        (serde_json::to_value(openai_req).unwrap(), ApiFormat::OpenAI)
    } else {
        // Anthropic 出口：走统一决策函数，确保 adaptive_default 显式 disabled、adaptive_only 降到最低档
        let thinking_plan = registry::plan_utility_anthropic_thinking(&input.model_id);
        let thinking_active = thinking_plan.thinking_active();
        let effective_max_tokens = apply_thinking_output_floor(input.max_tokens, thinking_active);

        if adapters::should_strip_unsigned_thinking(
            &input.model_id,
            &input.base_url,
            thinking_active,
        ) {
            messages = adapters::strip_unsigned_thinking_for_anthropic(&messages);
        }

        let request_body = AnthropicRequest {
            model: input.model_id,
            max_tokens: effective_max_tokens,
            system: input.system_prompt,
            messages,
            tools: Vec::new(),
            stream: false,
            thinking: thinking_plan.thinking,
            output_config: thinking_plan.output_config,
            temperature: None,
            top_p: None,
            top_k: None,
        };

        (
            serde_json::to_value(request_body).unwrap(),
            ApiFormat::Anthropic,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infra::types::models::Content;

    /// 造一份最小输入。各用例只覆盖自己关心的字段，其余走这里的默认值。
    fn input_with(model_id: &str, api_format: ApiFormat) -> LlmRequestInput {
        LlmRequestInput {
            model_id: model_id.to_string(),
            base_url: "https://example.invalid".to_string(),
            api_format,
            system_prompt: "系统提示词".to_string(),
            messages: vec![Message::User {
                content: Content::Single("你好".to_string()),
            }],
            tools: Vec::new(),
            max_tokens: 4096,
            should_think: false,
            thinking_effort: None,
            temperature: Some(0.7),
            top_p: Some(0.9),
            top_k: Some(40),
        }
    }

    /// Anthropic 出口：返回 Anthropic 格式，且是流式、带 system 字段。
    #[test]
    fn anthropic_export_is_anthropic_format_and_streams() {
        let (body, format) = build_request_body(input_with("claude-opus-5", ApiFormat::Anthropic));

        assert_eq!(format, ApiFormat::Anthropic);
        assert_eq!(body["stream"], serde_json::json!(true));
        assert_eq!(body["system"], serde_json::json!("系统提示词"));
        assert_eq!(body["model"], serde_json::json!("claude-opus-5"));
    }

    /// OpenAI 出口：返回 OpenAI 格式，且开启 usage 上报。
    ///
    /// 流式请求下 token 用量只能靠 `stream_options.include_usage` 回来，缺了它
    /// 上下文监控就没有实测值可用（`context_budget` 的校准依赖它）。
    #[test]
    fn openai_export_is_openai_format_with_usage_enabled() {
        let (body, format) = build_request_body(input_with("deepseek-v4-pro", ApiFormat::OpenAI));

        assert_eq!(format, ApiFormat::OpenAI);
        assert_eq!(body["stream"], serde_json::json!(true));
        assert_eq!(
            body["stream_options"]["include_usage"],
            serde_json::json!(true)
        );
        // OpenAI 协议没有顶层 system，系统提示词被并进 messages
        assert!(body.get("system").is_none());
    }

    /// 注册表声明「不接受采样参数」的模型，即便输入带了也必须剥掉——传了会 400。
    #[test]
    fn sampling_params_are_stripped_for_models_that_reject_them() {
        let input = input_with("deepseek-v4-pro", ApiFormat::Anthropic);
        assert!(input.temperature.is_some(), "前提：输入确实带了采样参数");

        let (body, _) = build_request_body(input);

        assert!(body.get("temperature").is_none(), "temperature 应被剥离");
        assert!(body.get("top_p").is_none(), "top_p 应被剥离");
        assert!(body.get("top_k").is_none(), "top_k 应被剥离");
    }

    /// 注册表里查不到的模型（自定义端点）保守放行——不擅自替用户剥参数。
    ///
    /// 只断言「参数还在」，不断言具体数值：`temperature` / `top_p` 是 f32，经
    /// serde_json 序列化后呈 `0.699999988079071` 这类长尾小数（浮点精度所致，
    /// 属既有行为，非本模块引入）。
    #[test]
    fn sampling_params_survive_for_unknown_models() {
        let input = input_with("my-self-hosted-model", ApiFormat::Anthropic);
        assert!(input.temperature.is_some(), "前提：输入确实带了采样参数");

        let (body, _) = build_request_body(input);

        assert!(body.get("temperature").is_some(), "temperature 应保留");
        assert!(body.get("top_p").is_some(), "top_p 应保留");
        assert!(body.get("top_k").is_some(), "top_k 应保留");
    }

    /// 思考模型输出预算过小时，**两条出口都要**抬到 4096。
    ///
    /// 回归用例：早先的写法在 Anthropic 结构体上就地改字段（`request_body.max_tokens
    /// = 4096`），而 OpenAI 出口读的是那个从未被改过的原值 —— 同一个模型、同一份配置，
    /// 只因出口协议不同就发出不同的 `max_tokens`。
    #[test]
    fn thinking_models_get_the_output_floor_on_both_exports() {
        // deepseek-v4-pro 在注册表里 `thinkingForced: true`，思考无法关闭
        let mut input = input_with("deepseek-v4-pro", ApiFormat::Anthropic);
        input.max_tokens = 512;

        let (anthropic_body, _) = build_request_body(input.clone());
        assert_eq!(
            anthropic_body["max_tokens"],
            serde_json::json!(4096),
            "前提确认：思考开着且预算 ≤1024 时应抬到 4096"
        );

        input.api_format = ApiFormat::OpenAI;
        let (openai_body, _) = build_request_body(input);
        assert_eq!(
            openai_body["max_tokens"],
            serde_json::json!(4096),
            "OpenAI 出口应与 Anthropic 同源，一并抬到 4096"
        );
    }

    /// 预算充足时不抬 —— 兜底只在过小时生效。
    #[test]
    fn output_budget_is_untouched_when_large_enough() {
        let mut input = input_with("deepseek-v4-pro", ApiFormat::Anthropic);
        input.max_tokens = 8192;

        let (body, _) = build_request_body(input);

        assert_eq!(body["max_tokens"], serde_json::json!(8192));
    }

    fn utility_input(
        model_id: &str,
        api_format: ApiFormat,
        max_tokens: i32,
    ) -> UtilityRequestInput {
        UtilityRequestInput {
            model_id: model_id.to_string(),
            base_url: "https://example.invalid".to_string(),
            api_format,
            system_prompt: "辅助系统提示词".to_string(),
            messages: vec![Message::User {
                content: Content::Single("帮我起个标题".to_string()),
            }],
            max_tokens,
        }
    }

    /// 工具代理调用：能关思考的模型显式关闭，不透传采样参数，且保持原始小 max_tokens。
    #[test]
    fn utility_builder_disables_thinking_and_keeps_small_max_tokens() {
        let (claude_body, fmt) =
            build_utility_request_body(utility_input("claude-haiku-5-5", ApiFormat::Anthropic, 30));
        assert_eq!(fmt, ApiFormat::Anthropic);
        assert_eq!(claude_body["stream"], serde_json::json!(false));
        assert_eq!(
            claude_body["thinking"],
            serde_json::json!({ "type": "disabled" }),
            "adaptive_default 模型做工具调用必须显式传 disabled，否则 Anthropic 默认开启思考"
        );
        assert!(claude_body.get("output_config").is_none());
        assert_eq!(claude_body["max_tokens"], serde_json::json!(30));
        assert!(claude_body.get("temperature").is_none());

        let (gpt_body, fmt2) =
            build_utility_request_body(utility_input("gpt-6-luna", ApiFormat::OpenAI, 30));
        assert_eq!(fmt2, ApiFormat::OpenAI);
        assert_eq!(gpt_body["stream"], serde_json::json!(false));
        assert_eq!(gpt_body["reasoning_effort"], serde_json::json!("none"));
        assert_eq!(gpt_body["max_tokens"], serde_json::json!(30));
        assert!(gpt_body.get("temperature").is_none());
    }

    /// 工具代理调用：强制思考模型自动降到最低档，且过小的 max_tokens 抬高至 4096 防止正文被思考链挤空。
    #[test]
    fn utility_builder_lowers_forced_models_to_lowest_effort_and_raises_output_floor() {
        // DeepSeek Flash（命名场景 max_tokens=30）→ 开启思考 + low 档 + 预算抬到 4096
        let (ds_body, _) =
            build_utility_request_body(utility_input("deepseek-flash", ApiFormat::OpenAI, 30));
        assert_eq!(ds_body["thinking"]["type"], serde_json::json!("enabled"));
        assert_eq!(ds_body["reasoning_effort"], serde_json::json!("low"));
        assert_eq!(ds_body["max_tokens"], serde_json::json!(4096));

        // Claude Fable 5.2（反思审查 max_tokens=512）→ adaptive + low 档 + 预算抬到 4096
        let (fable_body, _) = build_utility_request_body(utility_input(
            "claude-fable-5-2",
            ApiFormat::Anthropic,
            512,
        ));
        assert_eq!(
            fable_body["thinking"]["type"],
            serde_json::json!("adaptive")
        );
        assert_eq!(
            fable_body["output_config"]["effort"],
            serde_json::json!("low")
        );
        assert_eq!(fable_body["max_tokens"], serde_json::json!(4096));

        // GPT-6.2 Astra（无 none 档位，max_tokens=30）→ 显式降到 low + 预算抬到 4096
        let (astra_body, _) =
            build_utility_request_body(utility_input("gpt-6.2-astra", ApiFormat::OpenAI, 30));
        assert_eq!(astra_body["reasoning_effort"], serde_json::json!("low"));
        assert_eq!(astra_body["max_tokens"], serde_json::json!(4096));

        // 摘要压缩等大预算场景（16000 > 1024）：保持原预算不变
        let (ds_large, _) =
            build_utility_request_body(utility_input("deepseek-flash", ApiFormat::OpenAI, 16000));
        assert_eq!(ds_large["max_tokens"], serde_json::json!(16000));
    }

    /// 反思审查等携带历史消息的工具代理调用：必须将内部 Context 块降级为 Text 并剥离无签名 Thinking 块。
    #[test]
    fn utility_builder_sanitizes_context_and_unsigned_thinking_blocks() {
        use crate::infra::types::models::ContentBlock;

        let mut input = utility_input("claude-haiku-5-5", ApiFormat::Anthropic, 512);
        input.messages = vec![
            Message::User {
                content: Content::Multiple(vec![
                    ContentBlock::Context {
                        text: "动态上下文".to_string(),
                    },
                    ContentBlock::Text {
                        text: "用户问题".to_string(),
                    },
                ]),
            },
            Message::Assistant {
                content: Content::Multiple(vec![
                    ContentBlock::Thinking {
                        thinking: "未签名的思考过程".to_string(),
                        signature: String::new(),
                    },
                    ContentBlock::Text {
                        text: "助手回答".to_string(),
                    },
                ]),
            },
        ];

        let (body, _) = build_utility_request_body(input);
        let user_blocks = body["messages"][0]["content"].as_array().unwrap();
        assert!(
            user_blocks.iter().all(|b| b["type"] == "text"),
            "内部 Context 块必须已降级为标准 text 块"
        );
        // 剥离无签名 Thinking 块后仅剩单段 Text，适配器会自动规约成字符串 content
        assert_eq!(
            body["messages"][1]["content"],
            serde_json::json!("助手回答")
        );
    }
}
