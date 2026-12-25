// REQ-131 / #1130 —— main 侧对引擎 tool policy 面的客户端(Settings「工具」节的唯一数据通道)。
//
// 为什么走 main 而不是 renderer 直连引擎:与 settings-ipc / automation-llm 同一形态 —— sidecar 的
// 地址与 Basic 凭据住在 main 的 serverReady Deferred 里,renderer 只拿到闭集结果码,不拿引擎原文。
//
// `#1667`(#1662 接口文档 I5):v1 时代打的是 alpha 加在接管文件里的四条 `/api/permission/tool-policy/*` 路由;2.x 里
// 工具策略住在 ext(L4 的 `registerPolicy`),经插件 RPC 暴露:`POST /api/rpc/codepuppy.tool-policy/<method>`
// (`packages/protocol/src/groups/rpc.ts`),请求体 `{ input }`、成功体 `{ output }`。RPC 的错误(400 `RpcError { type }`、
// 500 `RpcInternalError`)按冻结的映射表翻回**现有**失败码,renderer 看到的 `ToolPolicyApi` 与失败码都不变。
// 返回的清单在 main 侧再 decode 一次 wire 契约(`parseToolPolicyInventory`)—— 与 ext 侧 decode 同一份 schema。
import { fetchPluginRpc } from "../shared/engine-plugins-loaded"
import { parseToolPolicyInventory } from "@opencode/schema/codepuppy-tool-inventory"
import { TOOL_POLICY_RPC } from "@opencode/schema/codepuppy-tool-policy"
import {
  approvalScopeOfWorkspace,
  parseApprovalScope,
  parseCapabilityRule,
  USER_GLOBAL_WORKSPACE,
  type CapabilityRule,
  type CapabilityScopeRules,
  type ToolPolicyApi,
  type ToolPolicyInventoryResult,
  type ToolPolicyResetResult,
  type ToolPolicyScope,
  type ToolPolicyWriteResult,
} from "../../../ext/host/shared/tool-policy-wire"
import type { CapabilityPolicyStore } from "../../../ext/host/main/capability-policy-store"

export type ToolPolicyServerInfo = {
  url: string
  username: string | null
  password: string | null
}

export type ToolPolicyClientDeps = {
  awaitServer: () => Promise<ToolPolicyServerInfo>
  fetch?: typeof fetch
  /** 单次请求上限;inventory 要枚举 live registry + MCP,给足但不无限。 */
  timeoutMs?: number
  /** #1994:目录 / 命令 / 能力类的持久规则(main 独写);缺席 = 这一路不可用(写返回 not-wired,清单带空规则)。 */
  capabilities?: Pick<CapabilityPolicyStore, "read" | "add" | "remove" | "clear">
}

type Method = (typeof TOOL_POLICY_RPC.methods)[keyof typeof TOOL_POLICY_RPC.methods]

export const toolPolicyRpcRoute = (method: Method) => `/api/rpc/${TOOL_POLICY_RPC.id}/${method}`

const DEFAULT_TIMEOUT_MS = 15_000

function authorization(server: ToolPolicyServerInfo): Record<string, string> {
  if (!server.username && !server.password) return {}
  const token = Buffer.from(`${server.username ?? ""}:${server.password ?? ""}`).toString("base64")
  return { Authorization: `Basic ${token}` }
}

/** 引擎回的非 200 归成哪一类(接口文档 I5 的表)。 */
type RpcFailure = "starting" | "unwired" | "quarantined" | "invalid" | "write-failed" | "other"

async function rpcFailure(response: Response): Promise<RpcFailure> {
  if (response.status === 503) return "starting"
  if (response.status === 500) return "write-failed"
  if (response.status !== 400) return "other"
  let type: unknown
  try {
    type = ((await response.json()) as { type?: unknown })?.type
  } catch {
    return "other"
  }
  if (type === "rpc.unavailable") return "unwired"
  if (type === TOOL_POLICY_RPC.errors.quarantined) return "quarantined"
  if (type === TOOL_POLICY_RPC.errors.invalidRecord || type === "rpc.invalid_input") return "invalid"
  if (type === TOOL_POLICY_RPC.errors.writeFailed) return "write-failed"
  return "other"
}

function readFailure(failure: RpcFailure): ToolPolicyInventoryResult {
  if (failure === "starting") return { ok: false, code: "engine-unavailable" }
  if (failure === "unwired") return { ok: false, code: "not-wired" }
  return { ok: false, code: "request-failed" }
}

function writeFailure(failure: RpcFailure): ToolPolicyWriteResult {
  if (failure === "starting") return { ok: false, code: "engine-unavailable" }
  if (failure === "unwired") return { ok: false, code: "not-wired" }
  if (failure === "quarantined") return { ok: false, code: "quarantined" }
  if (failure === "invalid") return { ok: false, code: "invalid-record" }
  if (failure === "write-failed") return { ok: false, code: "write-failed" }
  return { ok: false, code: "request-failed" }
}

function resetFailure(failure: RpcFailure): ToolPolicyResetResult {
  if (failure === "starting") return { ok: false, code: "engine-unavailable" }
  if (failure === "unwired") return { ok: false, code: "not-wired" }
  if (failure === "invalid") return { ok: false, code: "request-failed" }
  return { ok: false, code: "write-failed" }
}

export function createToolPolicyClient(deps: ToolPolicyClientDeps): ToolPolicyApi {
  const doFetch = deps.fetch ?? fetch
  const timeoutMs = deps.timeoutMs ?? DEFAULT_TIMEOUT_MS

  type Sent = { ok: true; response: Response } | { ok: false; code: "engine-unavailable" | "request-failed" }

  async function call(method: Method, directory: string, input?: unknown): Promise<Sent> {
    let server: ToolPolicyServerInfo
    try {
      server = await deps.awaitServer()
    } catch {
      return { ok: false, code: "engine-unavailable" }
    }
    if (!server?.url) return { ok: false, code: "engine-unavailable" }
    try {
      const response = await fetchPluginRpc(doFetch, new URL(toolPolicyRpcRoute(method), server.url), {
        method: "POST",
        headers: {
          ...authorization(server),
          // 引擎侧 location 中间件对这个头做 decodeURIComponent(packages/server/src/location.ts);
          // 非 ASCII 路径不 encode 就会在 Headers 构造时被拒。RPC 路由挂着同一个中间件(api.ts)。
          "x-opencode-directory": encodeURIComponent(directory),
          accept: "application/json",
          "content-type": "application/json",
        },
        body: JSON.stringify(input === undefined ? {} : { input }),
        signal: AbortSignal.timeout(timeoutMs),
      })
      return { ok: true, response }
    } catch {
      return { ok: false, code: "request-failed" }
    }
  }

  function requireDirectory(directory: unknown): directory is string {
    return typeof directory === "string" && directory.trim().length > 0
  }

  /** 编排器裁决 r1:显式用户全局 = 让 ext 读写 user-global 分区;缺省 = 按 directory 所在位置。 */
  const scoped = (scope: ToolPolicyScope | undefined) => scope?.kind === "user"
  const capabilityFailure = { ok: false as const, code: "invalid-record" as const }

  return {
    async inventory(input) {
      if (!requireDirectory(input?.directory)) return { ok: false, code: "request-failed" }
      const sent = await call(TOOL_POLICY_RPC.methods.inventory, input.directory, scoped(input.scope) ? { scope: "user" } : undefined)
      if (!sent.ok) return sent
      if (sent.response.status !== 200) return readFailure(await rpcFailure(sent.response))
      let inventory
      try {
        const body = (await sent.response.json()) as { output?: unknown }
        inventory = parseToolPolicyInventory(body?.output)
      } catch {
        return { ok: false, code: "invalid-shape" }
      }
      const own = approvalScopeOfWorkspace(inventory.partition.workspace)
      const scopes = own.kind === "project" ? [own, approvalScopeOfWorkspace(USER_GLOBAL_WORKSPACE)] : [own]
      const capabilities = scopes.map((scope): CapabilityScopeRules => {
        const rules = deps.capabilities ? deps.capabilities.read(scope) : []
        return rules ? { scope, rules } : { scope, rules: [], unreadable: true }
      })
      return { ok: true, inventory, capabilities }
    },
    async setRecord(input) {
      if (input && "capabilityScope" in input) {
        const scope = parseApprovalScope(input.capabilityScope)
        const rules = Array.isArray(input.rules) ? input.rules.map(parseCapabilityRule) : []
        if (!scope || !rules.length || rules.some((rule) => !rule)) return capabilityFailure
        if (!deps.capabilities) return { ok: false, code: "not-wired" }
        return deps.capabilities.add(scope, rules as CapabilityRule[])
      }
      if (!requireDirectory(input?.directory)) return { ok: false, code: "request-failed" }
      const sent = await call(TOOL_POLICY_RPC.methods.setRecord, input.directory, scoped(input.scope) ? { record: input.record, scope: "user" } : input.record)
      if (!sent.ok) return sent
      return sent.response.status === 200 ? { ok: true } : writeFailure(await rpcFailure(sent.response))
    },
    async removeRecord(input) {
      if (input && "capabilityScope" in input) {
        const scope = parseApprovalScope(input.capabilityScope)
        const rule = parseCapabilityRule(input.rule)
        if (!scope || !rule) return capabilityFailure
        if (!deps.capabilities) return { ok: false, code: "not-wired" }
        return deps.capabilities.remove(scope, rule)
      }
      if (!requireDirectory(input?.directory)) return { ok: false, code: "request-failed" }
      const sent = await call(TOOL_POLICY_RPC.methods.removeRecord, input.directory, { selector: input.selector, ...(scoped(input.scope) ? { scope: "user" } : {}) })
      if (!sent.ok) return sent
      return sent.response.status === 200 ? { ok: true } : writeFailure(await rpcFailure(sent.response))
    },
    async reset(input): Promise<ToolPolicyResetResult> {
      if (!requireDirectory(input?.directory)) return { ok: false, code: "request-failed" }
      const sent = await call(TOOL_POLICY_RPC.methods.reset, input.directory, scoped(input.scope) ? { scope: "user" } : undefined)
      if (!sent.ok) return sent
      if (sent.response.status !== 200) return resetFailure(await rpcFailure(sent.response))
      let output: { backup?: unknown; workspace?: unknown } | undefined
      try {
        output = ((await sent.response.json()) as { output?: { backup?: unknown; workspace?: unknown } })?.output
      } catch {
        return { ok: false, code: "invalid-shape" }
      }
      // 恢复默认同时清掉这一分区的文件夹 / 命令规则(分区由 ext 回报,与清单同一个)。
      if (typeof output?.workspace === "string" && deps.capabilities) {
        const cleared = await deps.capabilities.clear(approvalScopeOfWorkspace(output.workspace))
        if (!cleared.ok) return { ok: false, code: "write-failed" }
      }
      return typeof output?.backup === "string" ? { ok: true, backup: output.backup } : { ok: true }
    },
  }
}
