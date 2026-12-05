//! # pipeline/setup.rs — 管线阶段 1（初始化）与阶段 2（循环前准备）

use super::*;

impl PipelineState {
    /// **首次固化**会话的深度思考档位。
    ///
    /// ## 为什么需要它
    ///
    /// 新建会话时（`create_session`）还不知道本次要用哪个模型，因此拿不到
    /// `thinking_forced`，无法解析"跟随全局"的默认档位，只能先写占位 `false`。
    /// 真正可解析的时点是**第一条消息**——此时 `model_id` 已确定。
    ///
    /// ## 判定"是否需要固化"
    ///
    /// 用 `ctx` 里是否已有"用户表态"来区分。但 `ctx.thinking_mode` 只是布尔，
    /// 无法区分"占位 false"与"用户主动选的 false"。因此这里改用**另一条事实**：
    /// 会话行是否已被固化过。
    ///
    /// 为免再加一列，采用更简单的口径：**只有"本会话从未跑过主 Agent"时才固化**，
    /// 判据是 `ctx.turn_think` 尚未被写过（`None`）。跑过一轮之后，用户若拨了开关，
    /// 值会由 `set_session_thinking_enabled` 命令直接写入，不会再进这里。
    ///
    /// 这样"用户拨过 → 用用户的值"与"用户没拨 → 用设置默认"两条路径不会互相覆盖。
    pub(super) async fn ensure_session_thinking_initialized(
        app: &tauri::AppHandle,
        session_id: &str,
        ctx: &std::sync::Arc<crate::core::runtime::SessionContext>,
        thinking_forced: bool,
    ) {
        // 已经跑过主 Agent：说明值已固化（或用户已表态），不再改动
        if ctx.turn_think.lock().await.is_some() {
            return;
        }

        // 读设置里的默认档位（L1），解析为确定布尔
        let default_raw = crate::infra::config::app_config::read_file()
            .ui_preferences
            .thinking_default;
        let resolved = crate::core::session::thinking::ThinkingDefault::parse(&default_raw)
            .resolve(thinking_forced);

        // 写内存态 + 落库（**只在这里写一次**，此后设置改动不再影响本会话）
        *ctx.thinking_mode.lock().await = resolved;
        if let Err(e) = crate::core::session::update_session_thinking_mode(session_id, resolved) {
            // 落库失败不阻断本轮：内存值仍然生效，下轮会重试固化
            eprintln!("[JARVIS] 固化会话思考档位失败（不阻断本轮）: {}", e);
            return;
        }
        // 若用户在会话首次建行前已预选上下文上限或思考强度覆盖，此时会话行已存在，顺手同步落库
        if let Some(limit) = ctx.context_window_override() {
            if let Err(e) =
                crate::core::session::update_session_max_context_tokens(session_id, Some(limit))
            {
                eprintln!("[JARVIS] 固化会话上下文上限失败（不阻断本轮）: {}", e);
            }
        }
        if let Some(effort) = ctx.thinking_effort_override() {
            if let Err(e) =
                crate::core::session::update_session_thinking_effort(session_id, Some(&effort))
            {
                eprintln!("[JARVIS] 固化会话思考强度失败（不阻断本轮）: {}", e);
            }
        }
        // 通知前端刷新（监控窗口 / 主窗口的开关都需要跟着显示）
        let _ = app.emit(
            "session-thinking-mode-changed",
            crate::infra::types::events::SessionThinkingModeChangedEvent {
                session_id: session_id.to_string(),
                thinking_enabled: resolved,
            },
        );
    }

    /// 阶段 1：初始化 — 会话与配置准备
    ///
    /// 相当于“启动前检查 + 上下文准备”，产出可执行的 PipelineState。核心逻辑：
    /// 1. 校验：会话是否正忙（已有任务在跑则拒绝）、是否配置了 API Key
    /// 2. 创建本次执行的取消令牌（用户随时可停止），并记录请求工作区；校验沙箱目录仍存在
    /// 3. 读取会话级双轴配置：受众（developer/user）× 工作模式（edit/plan），
    ///    据此组装系统提示词并**按会话缓存**（会话内字节恒定，保证 prompt cache 命中）；
    ///    同时固化本会话的工具开关快照与能力清单
    /// 4. 不再通过正则强切模式，工作模式切换完全交给用户或模型按影响面自主决策
    pub(super) async fn setup(
        input: PipelineRunInput,
        app: tauri::AppHandle,
        session_manager: tauri::State<'_, crate::core::runtime::SessionManager>,
        config_state: tauri::State<'_, crate::infra::config::config::ConfigState>,
    ) -> Result<Self, AgentError> {
        let PipelineRunInput {
            session_id,
            msg,
            thinking_override,
            image_base64_list,
            agent_display_mode: _agent_display_mode,
            reflection_mode_override,
            display_msg,
            inject_user_message: _inject_user_message,
        } = input;
        println!("\n{}", "=".repeat(60));
        println!(
            "[贾维斯] 收到用户消息: {} (图片数量: {})",
            msg,
            image_base64_list.as_ref().map(|l| l.len()).unwrap_or(0)
        );
        println!("{}", "=".repeat(60));

        let sid = session_id.clone();
        let ctx = session_manager.get_or_create(&session_id).await;
        // 步骤 1：用同一把会话锁完成“检查并占用”，并给本轮分配独立编号。
        // 取消信号和占用状态一起登记，避免并发请求同时通过检查、互相覆盖令牌。
        let execution_id = format!("ex_{}", uuid::Uuid::new_v4());
        let cancel_token = tokio_util::sync::CancellationToken::new();
        let mut execution_lease = match ctx
            .try_start_execution(execution_id.clone(), cancel_token.clone())
            .await
        {
            Ok(lease) => lease,
            Err(is_stopping) => {
                return Err(if is_stopping {
                    AgentError::ExecutionStopping(
                        "上一轮正在停止中，请等待完成后再发送。".to_string(),
                    )
                } else {
                    AgentError::ExecutionBusy(
                        "当前会话已有任务正在执行，请等待完成或先停止当前任务。".to_string(),
                    )
                })
            }
        };

        // 步骤 3：记录本次请求的工作区（文件操作 / 沙箱边界根目录）
        let request_workspace = ctx.workspace.lock().await.clone();
        println!(
            "[DEBUG] Current Workspace for session {}: {:?}",
            sid, request_workspace
        );

        // 步骤 3.5：沙箱目录存在性校验。
        // 会话绑定的项目目录可能事后被删除/移动：目录没了还继续跑，
        // 校验层按沙箱 join 放行、执行层却找不到文件，模型会在错误目录里打转。
        if let Some(ws) = &request_workspace {
            if !ws.exists() {
                execution_lease.finish();
                return Err(AgentError::Session(format!(
                    "会话绑定的项目目录已不存在: {}（可能已被删除或移动）。请重建会话并重新挂载项目后再试。",
                    ws.display()
                )));
            }
        }

        // 步骤 4：读取用户配置，校验 API Key 是否已配置
        let app_cfg = config_state.0.lock().await.clone();
        let cfg = app_cfg.active_config();

        if cfg.api_key.is_empty() {
            execution_lease.finish();
            return Err(AgentError::Config(
                "未配置 API Key，请在设置中填写".to_string(),
            ));
        }
        let api_key = cfg.api_key.clone();
        let base_url = cfg.base_url.clone();
        let model_id = cfg.main_model.clone();
        let utility_model_id = cfg.utility_model.clone();
        let api_format = cfg.api_format_enum();
        println!(
            "[JARVIS] Using model: {} (utility: {})",
            model_id, utility_model_id
        );

        // 步骤 5：创建 HTTP 客户端（后续所有 LLM 调用共用）
        // 统一构造：带连接超时与 TCP keepalive，避免半开连接永久挂起。
        // 不在此设置整体 timeout —— 会误杀长时间流式生成，分层时限见
        // api_client::build_client 的说明。
        let client = api_client::build_streaming_client();

        // 步骤 6：工作模式 / 权限档位 / 用户类型以会话上下文为准。
        //
        // 三者已是会话级属性（sessions 表落库，get_or_create 恢复：落库值，否则设置默认），
        // pipeline 不再做任何"按偏好覆盖"——否则会把用户在本会话内的切换/落库值冲掉
        // （历史包袱：这里曾按 has_history 用偏好覆盖模式与档位、每轮覆盖受众；
        // 设置里的默认现在只决定"新会话的初始值"这一个用途）。
        let current_work_mode = ctx.agent_work_mode.lock().await.clone();
        let current_audience = ctx.agent_audience.lock().await.clone();
        let current_project_id = ctx.project_id.lock().await.clone();
        // 会话级系统提示词语言：
        // - 已锁定的会话（老会话或已完成首轮）直接沿用；
        // - 新建空会话在首次发消息时按当前 UiPreferences 解析并锁定，保证整个会话前缀恒定。
        let prompt_lang = {
            let mut slot = ctx.prompt_lang.lock().await;
            match *slot {
                Some(lang) => lang,
                None => {
                    let resolved =
                        crate::core::agent::prompts::PromptLang::from_current_preferences();
                    *slot = Some(resolved);
                    resolved
                }
            }
        };
        // system 提示词：**会话级缓存，get_or_assemble**。
        // 提示词磁盘化后（data/prompts/ 与 data/projects/<id>/PROJECT.md），如果不缓存，
        // 改动文件后同一会话的下一个 turn 会重组 system → 缓存前缀整体失效。
        // 首次组装时同时把当前 PROJECT.md 快照记进 `ctx.injected_project_guide`，
        // 后续轮次仅在磁盘规范实际变化时通过尾部 `<project_guide_update>` 追加 Diff。
        let system_prompt = {
            let mut cache = ctx.system_prompt_cache.lock().await;
            if cache.is_none() {
                let initial_guide = current_project_id
                    .as_deref()
                    .and_then(crate::core::session::project_knowledge::read_project_guide);
                *cache = Some(crate::core::agent::prompts::get_system_prompt_for(
                    prompt_lang,
                    &current_audience,
                    &current_work_mode,
                    request_workspace.as_deref(),
                    initial_guide.as_deref(),
                ));
                drop(cache);
                *ctx.injected_project_guide.lock().await = initial_guide;
                ctx.system_prompt_cache
                    .lock()
                    .await
                    .clone()
                    .expect("just populated")
            } else {
                cache.clone().expect("cache is Some")
            }
        };

        // 步骤 6.4：取本会话的工具开关快照
        //
        // 在这里取（而不是每轮现取）有两层用意：
        // 1. `ctx.tool_filter()` 会按需从配置固化一份快照，此后本会话复用 —— 于是
        //    `current_tools()` 每轮拿到的 tools 参数字节恒定，prompt cache 照常命中；
        // 2. 它是异步的，而 `current_tools()` 是同步的，只能在这里取好存进 PipelineState。
        let tool_filter = ctx.tool_filter().await;

        // 步骤 6.5：能力清单
        //
        // 只用于注入"能力边界声明"（动态上下文 + 工具目录结论），让模型第一轮就知道
        // 哪些能力在本模式不存在，不必用发现类工具去试探。
        // 受限模式（规划）下用户要求改文件时，不再提前截断——交给模型自己解释并走方案审批流程，
        // 这样用户少一次往返（不必先回一句"先给方案"）。
        let capabilities = crate::core::tools::framework::capabilities::Capabilities::for_work_mode(
            &current_work_mode,
            &tool_filter,
        );

        // 步骤 7：直接进入项目操作流程（工作模式由用户或模型按影响面自主切换，不再做关键词正则强切）
        let detected_intent = DIRECT_DEVELOPER_INTENT.to_string();
        println!(
            "[JARVIS] {} 模式：直接进入项目操作流程 (intent={})",
            current_work_mode, detected_intent
        );

        // 步骤 8：确定反思审查模式（取配置默认值，可被本次请求覆盖）
        let resolved_reflection_mode = reflection_mode_override
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| cfg.reflection_mode.clone());

        // 步骤 8.5：解析深度思考档位（v14 起只有 L2 会话布尔，不再有 L1 现读）
        //
        // 关键变化：**设置默认值（L1）不在这里参与裁决**。
        // 它只在"会话还没有值"时被解析一次并落库（见下），此后这个会话就只认库里的布尔。
        // 这样设置页改默认档位**永远不会倒灌已有会话**——正是本次重构要修的问题。
        //
        // 落点说明：新建会话时 `create_session` 只能写占位 `false`（那时还不知道主模型），
        // 所以真正的初值必须在**第一条消息**、拿到 `model_id` 之后解析。
        {
            let caps = crate::infra::llm::registry::query_capabilities(&model_id);
            let thinking_forced = caps.as_ref().map(|c| c.thinking_forced).unwrap_or(false);
            Self::ensure_session_thinking_initialized(&app, &sid, &ctx, thinking_forced).await;
        }
        let session_think_mode =
            crate::core::session::thinking::ThinkingMode(*ctx.thinking_mode.lock().await);

        // 读取全局运行偏好快照（已自愈校验），整轮恒定不热改进行中的循环策略
        let ui_prefs = crate::infra::config::app_config::get_ui_preferences();

        // 步骤 9：组装 PipelineState（意图、提示词、取消令牌等已就绪）
        let state = Self {
            app,
            sid,
            ctx,
            execution_lease,
            cancel_token,
            request_workspace,
            cfg,
            api_key,
            base_url,
            model_id,
            api_format,
            client,
            prompt_lang,
            system_prompt,
            msg,
            image_base64_list,
            thinking_override,
            session_think_mode,
            detected_intent: detected_intent.clone(),
            capabilities,
            tool_filter,
            // 以下字段在后续阶段填充
            dynamic_context_str: String::new(),
            user_msg_preview: String::new(),
            initial_msg_index: 0,
            user_message_id: None,
            should_think: false,
            turn_think: false,
            turn_thinking_decision: crate::core::session::thinking::ThinkingDecision::default(),
            run_id: String::new(),
            loop_count: 0,
            total_loop_count: 0,
            loop_confirm_limit: ui_prefs.main_loop_confirm_limit as usize,
            loop_absolute_limit: ui_prefs.main_loop_absolute_limit as usize,
            failure_guard: MainLoopFailureGuard::new(ui_prefs.main_loop_consecutive_fail_limit),
            req_input_tokens: 0,
            req_output_tokens: 0,
            req_sub_input_tokens: 0,
            req_sub_output_tokens: 0,
            final_answer: String::new(),
            reflection_mode: resolved_reflection_mode,
            total_reflections: 0,
            consecutive_reflection_nos: 0,
            interrupted_reason: None,
            notice_i18n_key: None,
            notice_detail: None,
            current_blocks: Vec::new(),
            turn_text_this_turn: String::new(),
            turn_thinking_this_turn: String::new(),
            // 崩溃保护是纯全局设置：读一次当轮快照，中途改设置不影响进行中的轮次
            crash_protection: ui_prefs.crash_protection,
            display_msg,
            tool_execution_summary: None,
        };

        Ok(state)
    }

    /// 阶段 2：上下文构建 + 消息注入 + Agent Run 启动
    ///
    /// 主循环开始前的一次性准备：
    /// 1. 构建动态上下文（意图相关提示、工作区信息等）
    /// 2. 崩溃恢复：若上次 run 异常中断（含 InProgress 残留任务），注入“恢复指令”给 LLM
    /// 3. 把用户消息（含图片）注入会话历史，记录其在消息列表中的位置 initial_msg_index
    /// 4. 决定首轮是否深度思考（用户临时开关优先，否则按受众默认值）
    /// 5. 在 agent_runs 表登记本次 run，并保存第一个检查点
    pub(super) async fn pre_loop(&mut self) {
        // 步骤 1：构建动态上下文（意图相关提示 + 工作区信息）
        // 快照 seq 使用 SessionMemory 的持久化单调计数器，压缩/重启后仍严格递增，
        // 保证“以 seq 最大（最新）的快照为准”不会因 messages.len() 回退而失效。
        let current_mode = { self.ctx.agent_work_mode.lock().await.clone() };
        let snapshot_seq = {
            let mut session = self.ctx.memory.lock().await;
            session.snapshot_seq = session.snapshot_seq.saturating_add(1);
            session.snapshot_seq
        };
        // 能力清单位于快照内，必须与当前 work_mode 保持一致（审批通过/首轮强制切 plan 后亦然）；
        // 工具开关则用 setup 时取好的会话快照，保证与 current_tools() 的可见性口径一致
        self.capabilities =
            crate::core::tools::framework::capabilities::Capabilities::for_work_mode(
                &current_mode,
                &self.tool_filter,
            );
        // 项目规范动态同步（保缓存）：
        // - 若项目已绑定且本会话中途 PROJECT.md 发生变动 → 追加 `<project_guide_update>` Diff 块并推进基线；
        // - 若项目已绑定但尚无任何 PROJECT.md → 仅附一行轻量缺省标记，供模型在首次完成项目落地时提议沉淀；
        // - 否则为 None（零额外 token）。
        let project_guide_notice = {
            let project_id = self.ctx.project_id.lock().await.clone();
            if let Some(pid) = project_id.as_deref() {
                let latest_guide = crate::core::session::project_knowledge::read_project_guide(pid);
                let mut baseline = self.ctx.injected_project_guide.lock().await;
                if let Some(diff_block) =
                    crate::core::session::project_knowledge::build_project_guide_update_block(
                        baseline.as_deref(),
                        latest_guide.as_deref(),
                    )
                {
                    *baseline = latest_guide;
                    Some(diff_block)
                } else if latest_guide.is_none() {
                    Some(
                        crate::core::agent::prompts::prompt_strings(self.prompt_lang)
                            .project_guide_missing_notice
                            .clone(),
                    )
                } else {
                    None
                }
            } else {
                None
            }
        };

        self.dynamic_context_str = crate::core::agent::context::build_dynamic_context_for_lang(
            self.prompt_lang,
            &self.detected_intent,
            &self.request_workspace,
            &self.capabilities,
            &current_mode,
            snapshot_seq,
            project_guide_notice.as_deref(),
        );

        // 步骤 2：准备用户消息的短版预览（给 UI 展示）
        self.user_msg_preview = if self.msg.chars().count() > 50 {
            self.msg.chars().take(50).collect::<String>()
        } else {
            self.msg.clone()
        };

        // 步骤 3：恢复 + 注入 —— 处理崩溃残留并把本次用户消息写入历史
        // 注意：active_run_id 在拿 memory 锁**之前**读取（统一锁顺序，避免交叉持有）
        let active_run_id_before_recovery = self.ctx.active_run_id.lock().await.clone();

        // 3a-0. 待办清单恢复通知的素材：先读标记、再取清单快照。
        //
        // 放在拿 memory 锁**之前**是刻意的：`todos` 是另一把异步锁，握着 memory 锁
        // 再去 await 它，等于把"memory → todos"的取锁顺序固化进代码，将来任何反向
        // 取锁的路径都会变成死锁。这里只做一次快照克隆，成本可以忽略。
        //
        // 标记读到就**立刻消费**（置回 false），而不是等注入完成再清：它是"冷加载
        // 恢复过一次"的一次性信号，留着只会在后续每一轮里重复播报同一份清单。
        let todo_recovery_notice = {
            let flagged = self
                .ctx
                .todo_recovery_notice
                .lock()
                .map(|mut flag| std::mem::replace(&mut *flag, false))
                .unwrap_or(false);
            if flagged {
                let groups = self.ctx.todos.lock().await.clone();
                build_todo_recovery_notice(&groups)
            } else {
                None
            }
        };

        let memory_after_user_message = {
            let mut session = self.ctx.memory.lock().await;
            // 3a. 崩溃恢复：上次 run 异常中断时，把残留消息恢复进内存。
            // 走唯一闸门 `ensure_session_recovered`（原子抢占锁 + 闸门内统一落库/盖章），
            // 本入口不再自行 save/mark。
            let recovered = crate::core::session::lifecycle::ensure_session_recovered(
                &self.sid,
                &mut session,
                active_run_id_before_recovery.as_deref(),
            );
            if recovered {
                // 检测程序崩溃时残留的 InProgress 任务，注入恢复指令给 LLM
                let tm = crate::core::orchestration::tasks::TaskManager::for_session(&self.sid);
                let in_progress: Vec<_> = tm
                    .get_all_tasks()
                    .into_iter()
                    .filter(|t| t.status == crate::infra::types::models::TaskStatus::InProgress)
                    .collect();
                if !in_progress.is_empty() {
                    let task_list: String = in_progress
                        .iter()
                        .map(|t| format!("  • Task #{}: {}", t.id, t.subject))
                        .collect::<Vec<_>>()
                        .join("\n");
                    let recovery_msg = format!(
                        "【系统恢复通知】\n\
                        程序上次非正常结束（崩溃/强退），以下 {} 个任务在执行中被中断：\n\
                        {}\n\n\
                        请按以下步骤处理：\n\
                        1. 检查工作目录中的实际文件状态，判断哪些任务已完成、部分完成、未开始\n\
                        2. 已完成的任务 → 用 UpdateTask 标为 completed\n\
                        3. 部分完成的任务 → 用 UpdateTask 标为 pending（或保持 InProgress 不处理），评估剩余工作\n\
                        4. 未开始的任务 → 保持 pending\n\
                        5. 完成状态整理后，重新调用 RunSubagentsSequentially 继续执行未完成的任务",
                        in_progress.len(), task_list
                    );
                    // 来源是 `Inject` 而**不是** `Placeholder`：这条通知的正文写着
                    // "检查文件状态 → UpdateTask → 重新调用 RunSubagentsSequentially"，
                    // 是**写给模型看的动作要求**，必须进模型上下文（`in_llm_context()` 为真）。
                    // 它曾经被标成 `internal`，而 `internal` 不在模型白名单里 ——
                    // 恢复指令从落地那天起就没送到过模型（见
                    // `doc/消息来源与轮次元数据重构方案.md` §2.2）。
                    //
                    // role 从 `Assistant` 改成 `User`：**这条消息以前两侧都不可见，
                    // role 是什么无所谓；一旦真的发给模型，role 就开始表达语义。**
                    // 正文是"请按以下步骤处理"——这是系统对模型下的指令，不是模型自己说过的话。
                    // 留在 `Assistant` 会让模型把它读成自己先前的表态，从而当成已做出的承诺。
                    // 与另外两处 `Inject`（方案重定向通知 / 反思修正建议）保持同为 `User`。
                    append_message(
                        &mut session,
                        Message::User {
                            content: Content::Single(recovery_msg),
                        },
                        MessageSource::Inject,
                    );
                    println!(
                        "[JARVIS] 恢复：检测到 {} 个 InProgress 任务，已注入恢复指令",
                        in_progress.len()
                    );
                }

                let _ = self.app.emit("session-updated", ());
            }

            // 3a-2. 待办清单恢复通知（紧接上面的「系统恢复通知」之后、用户消息之前）。
            //
            // 冷加载会把历史未完成的清单灌回 `ctx.todos`，但那份清单**只有界面看得见**。
            // 不告诉模型，它要么凭印象重开一份（同一批任务出现两套条目），要么把恢复
            // 出来的 `in_progress` 当成自己刚走到这儿直接往下做——而那条进度很可能
            // 是上一轮被中断时留下的，对应文件/命令根本没落地。
            //
            // 来源必须是 `Inject`：正文是"请按以下步骤处理"这类**写给模型看的动作要求**，
            // 只有 `Inject` 同时满足"进模型上下文"与"界面不显示"（`Placeholder` /
            // `Internal` 不在模型白名单里，注了等于没注）。
            // role 必须是 `User` 而**不是** `Assistant`：这是系统下的指令，留在 Assistant
            // 会被模型读成自己先前的表态，当成已经做出的承诺（与上面那条恢复通知同一口径）。
            if let Some(notice) = todo_recovery_notice {
                append_message(
                    &mut session,
                    Message::User {
                        content: Content::Single(notice),
                    },
                    MessageSource::Inject,
                );
                println!("[JARVIS] 待办清单已从本地存储恢复，已把未完成清单注入模型上下文");
            }

            // 3b. 把用户消息（含图片）注入历史，记录起始位置 initial_msg_index
            let mut active_sid = Some(self.sid.clone());
            let (initial_msg_index, user_message_id) = inject_user_message(
                &mut session,
                self.display_msg.as_deref().unwrap_or(&self.msg),
                &self.image_base64_list,
                &self.dynamic_context_str,
                &mut active_sid,
            );
            self.initial_msg_index = initial_msg_index;
            self.user_message_id = Some(user_message_id);
            session.clone()
        };
        // 步骤 4：注入后立即落库（防止崩溃丢消息），并幂等固化本会话的系统提示词语言
        crate::core::session::save_session(&self.sid, &memory_after_user_message, None);
        if let Err(e) = crate::core::session::persist_session_prompt_lang_if_empty(
            &self.sid,
            self.prompt_lang.as_str(),
        ) {
            eprintln!("[JARVIS] 固化会话提示词语言失败（不阻断本轮）: {}", e);
        }
        let _ = self.app.emit("session-updated", ());
        // 可见消息集合变了：让非活跃的会话视图标脏（前端切回时只重拉一次）
        crate::core::session::notify_messages_changed(&self.app, &self.sid, "agent-commit");

        // 深度思考决策（整轮一次性决定，之后不再改变）
        //
        // 优先序（设计文档 §4）：L3 单轮覆盖 ▸ 能力夹紧 ▸ L2 会话档位 ▸ L1 预设默认。
        // 注意"夹紧"：模型硬约束（不支持思考 / 强制思考）会无视会话与覆盖的相反意愿，
        // 但**不回写** sessions.thinking_mode（不变量 I3），用户表态原样保留。
        //
        // 本轮所有 loop 都用同一个值：中途翻转会让 Anthropic 协议的 thinking 链要求不成立
        //（首轮 disabled 就没有 thinking 块可回传，第二轮突然 enabled 会 400）。
        let override_val = self.thinking_override.take();
        let model_caps = crate::infra::llm::registry::query_capabilities(&self.model_id);
        let decision = crate::core::session::thinking::decide(
            override_val,
            self.session_think_mode,
            model_caps.as_ref(),
        );
        self.turn_thinking_decision = decision.clone();
        let turn_think = decision.enabled;
        self.turn_think = turn_think;
        self.should_think = turn_think;
        // 供子 Agent 继承（设计文档 K3）：主 Agent 本轮用什么档位，本轮派生的子 Agent 就用什么
        *self.ctx.turn_think.lock().await = Some(turn_think);
        println!(
            "[JARVIS] 本轮 thinking 状态固定为 {}（override={:?}, 会话档位={}, 裁决={:?}）",
            if turn_think { "enabled" } else { "disabled" },
            override_val,
            self.session_think_mode.0,
            decision.reason
        );

        let user_message_id = {
            let session = self.ctx.memory.lock().await;
            session.message_ids.get(self.initial_msg_index).cloned()
        };
        println!(
            "[JARVIS] start_run: message_id={:?} initial_msg_index={}",
            user_message_id, self.initial_msg_index
        );
        // 步骤 6：在 agent_runs 表登记本次 run（实时进度 + 崩溃恢复用）
        // （不再传用户消息文本：它只曾用于 v19 删掉的 user_message_preview 列）
        //
        // 先清空等待区间：区间表挂在**会话**上，上一轮若没被收尾取走（例如异常退出
        // 导致收尾函数没跑到），残留区间会被算进本轮的 `wait_ms`，让"人类确认耗时"虚高。
        self.ctx.clear_run_wait().await;
        self.run_id = agent_runs::start_run(&self.app, &self.sid, None, user_message_id);
        // 步骤 7：标记当前 run 为活跃。
        //
        // v15 起这里**不再**落 checkpoint：崩溃重建的唯一数据源是「每轮一行」的
        // `agent_run_events`，而本轮还没有任何 loop 走完，落一条空 checkpoint
        // 只会在恢复时重建出空内容（→ NeedsClosure 收口），没有信息增量。
        *self.ctx.active_run_id.lock().await = Some(self.run_id.clone());
    }
}

/// 把「从本地存储恢复的待办清单」拼成一条写给模型看的系统通知。
///
/// 返回 `None` 的条件：清单为空，或所有条目都已完成。这两种情况下模型都没有需要
/// 继续处理的东西，注入只会诱发重复劳动。
///
/// 文案里每句话都对应一种真实误判：
/// - 必须说明「已从本地存储恢复」：否则模型会以为这份清单是它自己刚建的；
/// - 必须点明 `in_progress` 可能已在上一轮被中断：恢复出来的进行中条目对应的工作
///   很可能根本没落地，模型若直接接着做，会把半截成果当成已完成；
/// - 必须要求「沿用清单里已有的条目 id」：按内容重新建组会让同一批任务出现两套条目；
/// - 必须提示可用 `GetTodos` 复查：本通知只在恢复后出现一次，后续轮次靠工具读回来。
///
/// 已完成条目**不列正文**（它们不需要模型再处理，列出来只会诱发重复劳动），
/// 只在组行尾注出这组还剩多少条没做完，让模型知道进度不是从零开始。
pub(super) fn build_todo_recovery_notice(
    groups: &[crate::infra::types::models::TodoGroup],
) -> Option<String> {
    use crate::infra::types::models::TodoStatus;

    // 只保留「还有未完成条目」的组：全完成的组既不占编号也不出现（与入库口径一致）
    let live_groups: Vec<_> = groups
        .iter()
        .filter(|group| {
            group
                .items
                .iter()
                .any(|item| item.status != TodoStatus::Completed)
        })
        .collect();
    if live_groups.is_empty() {
        return None;
    }

    let mut body = String::new();
    for (index, group) in live_groups.iter().enumerate() {
        let open_items: Vec<_> = group
            .items
            .iter()
            .filter(|item| item.status != TodoStatus::Completed)
            .collect();
        let hidden_done = group.items.len() - open_items.len();
        if hidden_done > 0 {
            // 省略了已完成条目时补一句剩余工作量；没省略时不补，
            // 保证「第 N 组（组 id: xxx）」始终是连续子串
            body.push_str(&format!(
                "第 {} 组（组 id: {}，其中还有 {} 个条目未完成）：\n",
                index + 1,
                group.id,
                open_items.len()
            ));
        } else {
            body.push_str(&format!("第 {} 组（组 id: {}）：\n", index + 1, group.id));
        }
        for item in open_items {
            let status = match item.status {
                TodoStatus::InProgress => "in_progress",
                TodoStatus::Pending => "pending",
                // 上面的 filter 已排除 completed，这里只是让 match 穷尽
                TodoStatus::Completed => continue,
            };
            body.push_str(&format!("  - [{}] {}\n", status, item.content));
        }
    }

    Some(format!(
        "【系统恢复通知·待办清单】\n\
         程序上次结束前还有未完成的待办清单，已从本地存储恢复：\n\
         {}\n\
         请按以下要求处理：\n\
         1. 恢复出来的 in_progress 条目可能已在上一轮被中断（对应的文件或命令未必真正执行完），\
         先核对工作区实际状态再判断进度；\n\
         2. 已确认完成的条目用 UpdateTodos 标记为 completed，更新时沿用清单里已有的条目 id，\
         不要按内容重新建组；\n\
         3. 决定下一步动作之前，可以调用 GetTodos 复查当前清单。",
        body
    ))
}
