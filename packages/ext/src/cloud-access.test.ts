// #1897(ADR-055,D-12):`codepuppy_access` 的答案只来自 main 推来的云能力就绪态 —— 不看云 MCP 定义、不碰凭据表。
import { describe, expect, test } from "bun:test"
import { cloudAccessState } from "./cloud-access"

const HINT = "在 CodePuppy 左侧栏账户区点「登录」,或打开定制中心的云端页点登录;登录完成后下一条消息起云端工具可用。"

describe("REQ-232 AC1 local cloud access", () => {
  test("main has not pushed yet (or there is no parent port) ⇒ logged-out with the login entry", () => {
    expect(cloudAccessState({ cloudAccess: () => undefined })).toEqual({ state: "logged-out", loginHint: HINT })
  })

  test("the pushed state is the answer, whatever the model mode", () => {
    for (const state of ["ready", "recovering", "logged-out"] as const)
      expect(cloudAccessState({ cloudAccess: () => ({ state, host: "cloud.invalid" }) }).state).toBe(state)
  })
})
