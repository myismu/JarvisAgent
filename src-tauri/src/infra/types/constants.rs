//! # constants.rs — 常量定义模块
//!
//! 集中定义目录名、文件名、限制阈值等常量。确保整个应用使用一致的命名和限制。
//!
//! ## 关键导出
//! - 目录常量: `DIR_IMAGES`, `DIR_TASKS`, `DIR_LOGS` 等
//! - 文件常量: `FILE_WORKSPACE`, `FILE_CONFIG`, `FILE_GLOBAL_MEMORY` 等
//! - 限制常量: `MAX_TOKENS_CONTEXT`, `MAX_AGENT_LOOP_BEFORE_CONFIRM`, `MAX_SESSION_TITLE_LEN` 等
//!
//! ## 依赖
//! - 无外部依赖
//!
//! ## 约束
//! - 所有常量均为 `pub const`，可直接访问
//! - 修改限制常量可能影响系统稳定性和性能

// --- Directory Names ---
pub const DIR_IMAGES: &str = "images";
pub const DIR_TASKS: &str = "tasks";
pub const DIR_LOGS: &str = "logs";
pub const DIR_PLANS: &str = "plans";
pub const DIR_AGENT_RUNS: &str = "agent_runs";
pub const DIR_SKILLS: &str = "skills";
pub const DIR_TRANSCRIPTS: &str = "transcripts";

// --- File Names ---
pub const FILE_WORKSPACE: &str = ".jarvis_workspace";
pub const FILE_CONFIG: &str = "config.json";
pub const FILE_GLOBAL_MEMORY: &str = "global_memory.md";
pub const FILE_LAST_ACTIVE_SESSION: &str = "_last_active.txt";

// --- Limits & Thresholds ---
pub const MAX_TOKENS_CONTEXT: i32 = 8192;
// 上下文压缩的触发阈值已不再是一个固定常量：它 =（模型窗口 − 输出预算）× 85%，
// 见 `infra::llm::context_budget`（主 Agent 与子代理共用）。
/// 主 Agent 分段循环确认阈值：每跑满该轮数暂停弹窗询问用户是否继续。
pub const MAX_AGENT_LOOP_BEFORE_CONFIRM: usize = 50;
/// 主 Agent 单次任务的绝对循环上限，达到后强制终止以防死循环。
pub const MAX_AGENT_LOOP_ABSOLUTE: usize = 200;
/// 主 Agent 连续全败轮数阈值：连续这么多轮所有工具调用均失败时，提前弹窗询问用户是否继续。
/// （子代理无人值守直接熔断，阈值为 3；主 Agent 面向复杂工程试错，放宽至 5 避免误打扰正常修错）
pub const MAX_MAIN_AGENT_CONSECUTIVE_FAILED_LOOPS: u32 = 5;
/// 子代理默认循环硬上限（设置页未自定义时的兜底值，与 UI 偏好默认值同源）。
pub const DEFAULT_SUBAGENT_MAX_LOOPS: usize = 50;
pub const MAX_SESSION_TITLE_LEN: usize = 30;
pub const MAX_BACKGROUND_OUTPUT_LEN: usize = 50000;
pub const MAX_BACKGROUND_NOTIFY_LEN: usize = 500;
/// 上下文快照里保留的"逐 loop 缓存命中"记录条数（用于渲染趋势曲线）
pub const CACHE_HISTORY_MAX_POINTS: usize = 12;
/// 手动压缩的**消息条数下限**：少于这个条数不值得压（压了等于没压）。
///
/// ⚠️ 2026-09-17 改名 + 改语义。旧名 `COMPACT_KEEP_RECENT_MESSAGES` 兼管两件事：
/// ① 自动压缩后保留几条第尾（**已撤销** —— 现在"不留尾巴"，压缩后只剩 2 条）；
/// ② 手动压缩低于几条直接拒绝（**保留** —— 就是本常量现在的唯一含义）。
/// 前端 `src/utils/contextUsage.ts` 有一份同值镜像，改一侧必须同步另一侧。
pub const COMPACT_MIN_MESSAGES: usize = 6;

/// 子代理**无进展**超时（秒）：连续这么久收不到任何"链路仍在流动"的信号
/// （SSE 帧 / 工具返回）就判定失联并终止。
///
/// 语义边界（重要）：
/// - **只管"等模型 / 流式静默"**，不管工具执行。工具执行期间本来就没有 SSE 帧，
///   一条 600 秒的 `cargo build` 是正常行为；若让本阈值笼罩工具阶段，
///   等于把过去"整体超时 480 秒一刀切"的误杀原样搬到新机制里。
///   工具阶段由工具自身 timeout（≤ 600 秒）兜底，见
///   `core::tools::agent_tools::subagent_budget::judge_phase_aware`。
/// - 取 180 而非 120：给工具间隙（tool result 回送、下一请求建连）和模型首帧
///   （pro 档推理更久）留余量。
///
/// 修改本值前请先读 `subagent_budget.rs` 顶部的设计说明，不要把它和
/// 主 Agent 的 `STREAM_IDLE_TIMEOUT_SECS`（120，单个 HTTP 流的静默）混为一谈。
pub const SUBAGENT_IDLE_TIMEOUT_SECS: u64 = 180;

/// 子代理**硬上限**（秒）：从启动到现在的总时长上限，只用于防真死循环
/// （模型反复调工具直到天荒地老）。正常任务永远碰不到它。
///
/// 与 `SUBAGENT_IDLE_TIMEOUT_SECS` 的关系：两者是**不同形态**的超时，
/// 绝不是"一个大一个小"的重复常量——idle 看"多久没动静"，hard 看"总共跑了多久"。
/// 历史上只有 `SUBAGENT_TIMEOUT_SECS = 480` 一个值同时充当两者，结果慢命令被误杀、
/// 真空转却要等满 480 秒，故于 2026-11-23 拆开。
pub const SUBAGENT_HARD_TIMEOUT_SECS: u64 = 3600;

// --- HTTP 超时（分层，覆盖不同的沉默形态，详见 doc/流式请求超时与中断落库机制方案.md 第 11 节）---

/// ① TCP 建连超时：对方端口不通／网络不可达时快速失败。
///
/// 请求发出后若 TCP/TLS 建连 15 秒无反应即触发连接错误，随即进入
/// `ApiRetryPolicy` 对应的指数退避重试（默认持久策略 10 次重试，可在设置页切换）。
///
/// 注意：这**不是**响应头超时（②，单次 60s）——真实模型在思考阶段可能长时间
/// 不吐首字节，属正常；建连阶段 15 秒无反应才是异常。
pub const HTTP_CONNECT_TIMEOUT_SECS: u64 = 15;

/// ④ TCP keepalive 探测间隔：连接空闲多久后开始发探测包。
///
/// 注意它**不是**客户端超时——探测用于让内核发现"半开连接"（对方进程已死、
/// 中间设备静默丢包），检测完成还需依赖 OS 的探测次数与间隔，通常是分钟级。
/// 因此它只是最后一道防线，流式请求的主力兜底是 `stream.rs` 的流内空闲超时。
pub const HTTP_TCP_KEEPALIVE_SECS: u64 = 30;

/// ② 单次请求尝试的响应头超时（流式）：单次 `send()` 发出 → 收到 HTTP 响应头。
///
/// 覆盖「已连上本地代理或上游端口，但迟迟不吐响应头（例如代理节点假死/上游排队）」场景。
/// 本阈值施加在**每次重试尝试内部**（而非套在重试循环外层）：
/// 单次满 60 秒未收到响应头即主动断开旧连接、重建新鲜客户端进入下一次退避重试；
/// 拿到响应头之后由 `stream.rs` 的流内空闲超时（120 秒）接管。
pub const API_RESPONSE_HEADER_TIMEOUT_SECS: u64 = 60;

/// ③ 非流式辅助调用的整体超时：请求 → 完整响应体。
///
/// 适用于标题生成、消息压缩、全局记忆整理、反思审查这类"顺手做的事"。
/// 取值较短是有意的：这些调用失败不影响主流程（都有兜底），
/// 但若长时间挂起会拖住调用它的命令，用户界面会莫名卡住。
pub const API_NON_STREAM_TIMEOUT_SECS: u64 = 60;

// （原 `API_WAITING_HINT_SECS = 30` 已于 2026-09-21 **移除**。）
//
// 界面"仍在等待"提示的阈值，现由**流空闲超时派生**：
// `core::agent::stream::waiting_hint_secs()`（= 超时阈值 / 3）。
//
// 移除原因：它与超时阈值原本是两个互不相干的常量，必须人工同步。超时放宽到
// 120 后，提示若仍停在 30 秒，用户会"刚看完提示还要干等 90 秒"。派生之后，
// 调超时阈值时提示自动跟随，不可能再漏改。

/// 断流后"自动重试一次"的整体预算（秒），**覆盖请求头 + 读流首段**。
///
/// 2026-12-05 由 15s 放宽至 60s：配合国外模型与代理节点切换场景，15s 在跨区握手 + 深度思考
/// 首包前极易再次超时；60s 既与单次响应头超时口径一致，又能避免无限长等。
pub const API_STREAM_RETRY_BUDGET_SECS: u64 = 60;
