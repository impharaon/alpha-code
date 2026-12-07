import { expect, test } from "bun:test"
import { authenticateMcp } from "./engine-mcp-signin"
import type { EngineApi } from "../../shared/engine-types"

// #1994 AC-03:授权服务器拒绝客户端 / 用户拒绝 / 过期,一到终态就结束并带登记码;尝试身份交给 main(D-1)。
function engine(status: { status: string; message?: string }) {
  const calls: string[] = []
  const api = {
    integration: {
      list: async () => ({ data: [{ id: "int_github", name: "github", metadata: { source: "mcp" } }] }),
      get: async () => ({ data: { methods: [{ type: "oauth", id: "oauth" }] } }),
      oauth: {
        connect: async () => ({ data: { attemptID: "att_1", url: "https://auth.example.com/authorize", time: { created: 0, expires: Date.now() + 60_000 } } }),
        status: async () => { calls.push("status"); return { data: { ...status, time: { created: 0, expires: 1 } } } },
        cancel: async () => { calls.push("cancel") },
        complete: async () => {},
      },
    },
    mcp: { list: async () => { calls.push("mcp.list"); return { data: [] } } },
  } as unknown as EngineApi
  return { api, calls }
}

test.each([
  [{ status: "failed", message: "[codepuppy:unrecognized_client_id] Unrecognized client_id" }, "unrecognized_client_id", "Unrecognized client_id"],
  [{ status: "failed", message: "[codepuppy:access_denied] user said no" }, "access_denied", "user said no"],
  [{ status: "expired" }, "expired", "授权已过期"],
] as const)("a terminal attempt %o ends at once with code %s", async (status, code, message) => {
  const { api, calls } = engine(status)
  const attempts: unknown[] = []
  const result = await authenticateMcp(api, { name: "github", openLink: () => {}, track: () => () => {}, onAttempt: (attempt) => attempts.push(attempt) })
  expect(result).toMatchObject({ status: "failed", code, error: message })
  expect(attempts).toEqual([{ integrationID: "int_github", attemptID: "att_1" }])
  // 终态即结束:只读了一次尝试状态,不再去读连接器,也不发取消。
  expect(calls).toEqual(["status"])
})
