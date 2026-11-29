import { describe, it, expect, beforeEach } from "vitest";
import { createPinia, setActivePinia } from "pinia";
import {
  agentMessageId,
  buildFinalResponseParts,
  extractErrorMessage,
  isExecutionAdmissionError,
  resolveRunDurationMs,
  tryParseApiErrorBody,
} from "../helpers";
import { useAgentStore } from "../../agent";

describe("stores/chat/helpers 纯函数与错误归一化", () => {
  beforeEach(() => {
    setActivePinia(createPinia());
  });

  it("tryParseApiErrorBody 精准归类余额不足、限流与鉴权错误", () => {
    expect(
      tryParseApiErrorBody(
        JSON.stringify({ error: { type: "insufficient_balance", message: "quota exceeded", code: 402 } }),
      ),
    ).toBe("账户余额不足，请前往 API 平台充值后重试。 (HTTP 402)");

    expect(
      tryParseApiErrorBody(JSON.stringify({ error: { message: "Too many requests (rate limit)", code: "429" } })),
    ).toBe("API 请求频率过高，请稍后重试。 (HTTP 429)");

    expect(
      tryParseApiErrorBody(JSON.stringify({ error: { message: "Invalid API key unauthorized" } })),
    ).toBe("API Key 无效或已过期，请在设置中检查密钥配置。");

    expect(tryParseApiErrorBody(JSON.stringify({ error: { message: "upstream timeout" } }))).toBe(
      "upstream timeout",
    );
    expect(tryParseApiErrorBody("not-json")).toBeNull();
  });

  it("extractErrorMessage 兼容 CommandError、嵌套 AgentError 与 Error 实例", () => {
    expect(
      extractErrorMessage({ code: "CONFIG_ERROR", message: "缺少模型配置", retryable: false }),
    ).toBe("缺少模型配置");
    expect(extractErrorMessage({ ExecutionBusy: "会话运行中" })).toBe("会话运行中");
    expect(
      extractErrorMessage({
        Api: { body: JSON.stringify({ error: { message: "unauthorized api key", code: 401 } }) },
      }),
    ).toBe("API Key 无效或已过期，请在设置中检查密钥配置。 (HTTP 401)");
    expect(extractErrorMessage(new Error("boom"))).toBe("boom");
  });

  it("isExecutionAdmissionError 递归识别 ExecutionBusy / ExecutionStopping", () => {
    expect(isExecutionAdmissionError({ ExecutionBusy: "busy" })).toBe(true);
    expect(isExecutionAdmissionError({ outer: { ExecutionStopping: "stopping" } })).toBe(true);
    expect(isExecutionAdmissionError({ code: "INTERNAL", message: "fail" })).toBe(false);
    expect(isExecutionAdmissionError("ExecutionBusy")).toBe(false);
  });

  it("buildFinalResponseParts 合并流式正文与思考块并回退兜底正文", () => {
    const merged = buildFinalResponseParts(
      {
        contentBuffer: "你好",
        tempBuffer: "世界",
        toolBuffer: "已读取文件",
        thinkingBuffer: "先分析结构",
      },
      "兜底文本",
    );
    expect(merged.finalContent).toBe("你好世界");
    expect(merged.finalToolBuffer).toBe("先分析结构\n\n已读取文件");

    const fallback = buildFinalResponseParts(
      {
        contentBuffer: "  ",
        tempBuffer: "",
        toolBuffer: "",
        thinkingBuffer: "兜底文本",
      },
      "兜底文本",
    );
    expect(fallback.finalContent).toBe("兜底文本");
    // 思考文本与正文完全一致时不重复拼入 toolBuffer
    expect(fallback.finalToolBuffer).toBe("");
  });

  it("agentMessageId 优先复用 liveTurnId 保证 Vue vnode key 稳定", () => {
    expect(agentMessageId({ liveTurnId: "live_abc" })).toBe("live_abc");
    expect(agentMessageId({ liveTurnId: null })).toMatch(/^agent_\d+$/);
  });

  it("resolveRunDurationMs 取最新完成 run 并扣除等待审批耗时且不小于 0", () => {
    const agent = useAgentStore();
    agent.agentRuns = {
      r1: {
        runId: "r1",
        sessionId: "s1",
        messageId: "m1",
        status: "completed",
        startedAt: 1000,
        finishedAt: 5000,
        updatedAt: 5000,
        waitMs: 500,
        loopCount: 1,
        inputTokens: 0,
        outputTokens: 0,
        resumable: false,
      },
      r2: {
        runId: "r2",
        sessionId: "s1",
        messageId: "m1",
        status: "completed",
        startedAt: 6000,
        finishedAt: 10000,
        updatedAt: 10000,
        waitMs: 1500,
        loopCount: 2,
        inputTokens: 0,
        outputTokens: 0,
        resumable: false,
      },
    };
    expect(resolveRunDurationMs("s1", "m1")).toBe(2500);
    expect(resolveRunDurationMs("s1", null)).toBeNull();
    expect(resolveRunDurationMs("s1", "missing")).toBeNull();
  });
});
