/**
 * stores/permission.ts 单元测试
 *
 * 验证多会话并发权限审批与运行期咨询队列的状态隔离：
 * 1. 同会话多个权限请求按 FIFO 排队、去重，不互相覆盖
 * 2. 切换会话时仅展示当前会话的队头请求，跨会话不串台
 * 3. 运行期咨询队列与权限队列独立隔离并正确汇总等待态
 */
import { describe, it, expect, beforeEach } from "vitest";
import { createPinia, setActivePinia } from "pinia";
import { usePermissionStore } from "../permission";
import { useSessionStore } from "../session";
import type { PermissionRequest, UserQuestionRequestEvent } from "../../types";

function makeRequest(id: string, sessionId: string): PermissionRequest {
  return {
    id,
    message: `执行命令 ${id}`,
    sessionId,
    kind: "tool",
  };
}

function makeQuestion(id: string, sessionId: string): UserQuestionRequestEvent {
  return {
    id,
    sessionId,
    title: `确认问题 ${id}`,
    questions: [
      {
        id: "q1",
        header: "选项",
        question: "请选择方案",
        multiSelect: false,
        allowCustom: true,
        options: [
          { label: "方案 A", recommended: true },
          { label: "方案 B", recommended: false },
        ],
      },
    ],
  };
}

describe("usePermissionStore", () => {
  beforeEach(() => {
    // 每个用例初始化全新 Pinia 实例，保证测试间零状态残留
    setActivePinia(createPinia());
  });

  it("同会话多条权限请求按到达顺序排队且按 id 去重，跨会话严格隔离", () => {
    const session = useSessionStore();
    const perm = usePermissionStore();

    session.activeSessionId = "s1";
    perm.enqueuePermission(makeRequest("req_1", "s1"));
    perm.enqueuePermission(makeRequest("req_2", "s1"));
    // 重复 id 不应重复入队
    perm.enqueuePermission(makeRequest("req_1", "s1"));
    // 另一会话的请求入队
    perm.enqueuePermission(makeRequest("req_b1", "s2"));

    expect(perm.permissionQueue.map((r) => r.id)).toEqual(["req_1", "req_2"]);
    expect(perm.permissionRequest?.id).toBe("req_1");

    // 切到 s2，只看到 s2 的请求
    session.activeSessionId = "s2";
    expect(perm.permissionQueue.map((r) => r.id)).toEqual(["req_b1"]);
    expect(perm.permissionRequest?.id).toBe("req_b1");

    // 移除 s1 队头，s1 的队头顺延为 req_2，不影响 s2
    perm.removePermission("s1", "req_1");
    expect(perm.permissionRequest?.id).toBe("req_b1");

    session.activeSessionId = "s1";
    expect(perm.permissionRequest?.id).toBe("req_2");

    // 清空 s1
    perm.clearPermissions("s1");
    expect(perm.permissionQueue).toEqual([]);
    expect(perm.permissionRequest).toBeNull();
  });

  it("运行期咨询队列按会话隔离并驱动 isSessionWaitingForUser 状态", () => {
    const session = useSessionStore();
    const perm = usePermissionStore();
    session.activeSessionId = "s1";

    expect(perm.isSessionWaitingForUser("s1")).toBe(false);
    perm.enqueueUserQuestion(makeQuestion("uq_1", "s1"));
    expect(perm.isSessionWaitingForUser("s1")).toBe(true);
    expect(perm.userQuestion?.id).toBe("uq_1");

    perm.removeUserQuestion("s1", "uq_1");
    expect(perm.isSessionWaitingForUser("s1")).toBe(false);
    expect(perm.userQuestion).toBeNull();
  });
});
