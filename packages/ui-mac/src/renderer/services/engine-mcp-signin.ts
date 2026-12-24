// `#1910` 2b:MCP 连接、登录(OAuth)与服务端要用户输入(elicitation)直接对原生 `@opencode/client/promise`。
// 承接已退役引擎适配器的 mcp-sign-in.ts、routes.ts authenticateMcp 与 v1-shapes.ts(I-01、U6、`#1724` H2):
// 登录进行中经登记处让界面交回回调地址或取消;失败状态的 Code Puppy 登记码只用 schema 包的 `parseFailureCode` 读回。
import type { FormInfo, McpServer } from "@opencode/client/promise"
import { parseFailureCode } from "@opencode/schema/codepuppy-net-failure"
import { connectorAuthFailureOf } from "../../../../ext/host/shared/extension-status-projection"
import type { ElicitationField, EngineApi, McpElicitationReply, McpElicitationRequest, McpSignInRequest, McpSignIns, McpStatus } from "../../shared/engine-types"

const at = (directory?: string) => (directory ? { location: { directory } } : {})

/** failed 的登记码进 `code`(定制中心据 `dependency_missing` 给「重新安装」);前缀从文本里去掉。认不出原样。 */
export function mcpStatus(status: McpServer["status"]): McpStatus {
  if (!("error" in status) || typeof status.error !== "string") return status
  const parsed = parseFailureCode(status.error)
  if (!parsed) return status
  return { ...status, error: parsed.text, ...(status.status === "failed" ? { code: parsed.code } : {}) } as McpStatus
}

export const mcpStatusMap = (servers: readonly McpServer[]): Record<string, McpStatus> =>
  Object.fromEntries(servers.map((server) => [server.name, mcpStatus(server.status)]))

/** MCP 服务端要用户输入是一张 `metadata.kind === "mcp-elicitation"` 的表单。 */
export function toMcpElicitation(form: FormInfo): McpElicitationRequest | undefined {
  const metadata = form.metadata as { kind?: string; server?: unknown; message?: unknown } | undefined
  if (metadata?.kind !== "mcp-elicitation") return undefined
  return {
    id: form.id,
    sessionID: form.sessionID,
    server: typeof metadata.server === "string" ? metadata.server : "",
    title: form.title,
    ...(typeof metadata.message === "string" ? { message: metadata.message } : {}),
    fields: form.fields as readonly ElicitationField[],
  }
}

/** 用户明确拒绝时告诉 MCP 服务端的理由(引擎把「带理由的取消」回成 decline,不带的回成 cancel)。 */
export const ELICITATION_DECLINED = "The user declined the request."

export async function replyElicitation(api: EngineApi, request: Pick<McpElicitationRequest, "id" | "sessionID">, reply: McpElicitationReply, directory?: string) {
  const target = { sessionID: request.sessionID, formID: request.id }
  // 不归会话的表单("global")按目录找。
  const located = directory ? { headers: { "x-opencode-directory": encodeURIComponent(directory) } } : undefined
  if (reply.action === "accept") await api.session.form.reply({ ...target, answer: reply.content }, located)
  else if (reply.action === "decline") await api.session.form.cancel({ ...target, message: ELICITATION_DECLINED }, located)
  else await api.session.form.cancel(target, located)
}

// ── 连接管理 ─────────────────────────────────────────────────────────────────────────────────────
export function createMcpControl(api: EngineApi) {
  return {
    list: async (directory?: string) => mcpStatusMap((await api.mcp.list(at(directory))).data),
    add: (directory: string | undefined, server: string, config: Parameters<EngineApi["experimental"]["mcp"]["add"]>[0]["config"]) =>
      api.experimental.mcp.add({ ...at(directory), server, config }),
    remove: (directory: string | undefined, server: string) => api.experimental.mcp.remove({ ...at(directory), server }),
    connect: (directory: string | undefined, server: string) => api.experimental.mcp.connect({ ...at(directory), server }),
    disconnect: (directory: string | undefined, server: string) => api.experimental.mcp.disconnect({ ...at(directory), server }),
    /** 资源与模板(模板的 `uri` 是待填的 RFC 6570 模板)。 */
    async resources(directory?: string) {
      const catalog = (await api.mcp.resource.catalog(at(directory))).data
      return Object.fromEntries([
        ...catalog.resources.map((resource) => [`${resource.server}:${resource.uri}`, { ...resource, client: resource.server }] as const),
        ...catalog.templates.map((template) => [`${template.server}:${template.uriTemplate}`, { ...template, uri: template.uriTemplate, client: template.server }] as const),
      ])
    },
  }
}

// ── 登录窗口 ─────────────────────────────────────────────────────────────────────────────────────
/** 一次尝试在浏览器那边进行中时交给界面的东西:地址、能否粘贴回调地址、交回回调地址、取消。 */
export type McpSignInAttempt = { readonly id: string; readonly name: string; readonly url: string; readonly paste: boolean; readonly expires: number; readonly complete: (url: string) => Promise<void>; readonly cancel: () => void }
/** 尝试开始时登记、结束时撤下;不需要界面的调用方给一个什么都不做的。 */
export type McpSignInTrack = (attempt: McpSignInAttempt) => () => void

/** 用户取消、或发起方中止了这次登录。 */
export const MCP_SIGN_IN_CANCELLED = { status: "failed", error: "cancelled", code: "cancelled" } as McpStatus

/**
 * 登录登记(#2000 20c;窗口用 `windowMcpSignIns` 那一份):对话、问题入口、连接器启动、定制中心的登录都进窗口里唯一的那个登录窗口(样张 #hub-stage-oauth)。
 * 发起方拿到的是窗口关上时的结果:登录没成时窗口留着说原因、给「重试」,发起方一直等到用户重试成功或关掉窗口。
 * 发起方中止(换了服务器、离开)⇒ 这次登录以「已取消」结束,窗口关上。
 */
export function createMcpSignIns() {
  const pending: McpSignInRequest[] = []
  const listeners = new Set<() => void>()
  const changed = () => listeners.forEach((listener) => listener())
  let next = 0
  const registry: McpSignIns = {
    list: () => [...pending],
    subscribe(listener) {
      listeners.add(listener)
      return () => void listeners.delete(listener)
    },
  }
  function request(input: { name: string; signal?: AbortSignal; attempt: McpSignInRequest["attempt"] }): Promise<McpStatus> {
    const caller = input.signal
    if (caller?.aborted) return Promise.resolve(MCP_SIGN_IN_CANCELLED)
    return new Promise((resolve) => {
      const abort = () => entry.settle(MCP_SIGN_IN_CANCELLED)
      const entry: McpSignInRequest = {
        id: `signin_${++next}`,
        name: input.name,
        attempt: (hooks) => input.attempt({ ...hooks, signal: caller ? AbortSignal.any([hooks.signal, caller]) : hooks.signal }),
        settle(status) {
          const at = pending.indexOf(entry)
          if (at < 0) return
          pending.splice(at, 1)
          caller?.removeEventListener("abort", abort)
          changed()
          resolve(status)
        },
      }
      caller?.addEventListener("abort", abort, { once: true })
      pending.push(entry)
      changed()
    })
  }
  return { registry, request }
}

/** 窗口里唯一的一份:每台引擎(用户在浏览的、后台自动化的)的登录都进它,窗口里唯一的登录窗口据它显示。 */
export const windowMcpSignIns = createMcpSignIns()

/** 轮询间隔(设计「MCP OAuth on 2.x」§4),固定常量。 */
export const MCP_AUTH_POLL_MS = 1_000

/**
 * 「去授权」:找到这台 MCP 登记的 OAuth 集成、发起、交给系统浏览器、轮询到终态,再回这台 MCP 的状态。complete 之后引擎异步重连,
 * 读到不是 pending 为止。取消要在调用方中止后也送得到引擎(否则引擎那边的尝试与回环监听要等到期才收)。
 */
export async function authenticateMcp(
  api: EngineApi,
  input: {
    name: string
    directory?: string
    signal?: AbortSignal
    openLink: (url: string) => void
    track: McpSignInTrack
    /** #1994 D-1:尝试身份交给 main(main 自己读终态并投影);不传 = 不上报。 */
    onAttempt?: (attempt: { integrationID: string; attemptID: string }) => void
  },
): Promise<McpStatus> {
  const { name, directory } = input
  const signal = input.signal ?? new AbortController().signal
  const integration = (await api.integration.list(at(directory))).data.find(
    (item) => (item as { metadata?: { source?: string } }).metadata?.source === "mcp" && item.name === name,
  )
  if (!integration) throw Object.assign(new Error(`MCP integration not found: ${name}`), { name: "NotFoundError" })
  const detail = await api.integration.get({ ...at(directory), integrationID: integration.id })
  const method = detail.data.methods.find((item) => item.type === "oauth") as { type: "oauth"; id: string } | undefined
  if (!method) throw new Error(`MCP ${name} has no OAuth method`)
  let attempt: Awaited<ReturnType<typeof api.integration.oauth.connect>>
  try {
    attempt = await api.integration.oauth.connect({ ...at(directory), integrationID: integration.id, methodID: method.id })
  } catch (error) {
    // #1994 R1 #13:尝试还没建出来就被服务方拒绝(例如动态注册客户端时 invalid_client):带登记码的失败照原样结束,
    // 不压成一个笼统的连接失败。没有登记码的照旧抛出。
    const message = error instanceof Error ? error.message : String(error)
    const failure = parseFailureCode(message) ? connectorAuthFailureOf({ status: "failed", message }) : undefined
    if (failure) return { status: "failed", error: failure.message, code: failure.code } as McpStatus
    throw error
  }
  const target = { ...at(directory), integrationID: integration.id, attemptID: attempt.data.attemptID }
  const cancelled = new AbortController()
  const stopped = () => cancelled.signal.aborted || signal.aborted
  /** 取消到了:调用方中止的照它的原因抛出,界面里点的「取消」回 cancelled。 */
  const cancel = () => {
    signal.throwIfAborted()
    return MCP_SIGN_IN_CANCELLED
  }
  const poll = () =>
    new Promise<void>((resolve) => {
      if (stopped()) return resolve()
      const stop = () => {
        clearTimeout(timer)
        cancelled.signal.removeEventListener("abort", stop)
        signal.removeEventListener("abort", stop)
        resolve()
      }
      const timer = setTimeout(stop, MCP_AUTH_POLL_MS)
      cancelled.signal.addEventListener("abort", stop, { once: true })
      signal.addEventListener("abort", stop, { once: true })
    })
  let outcome = "pending"
  let terminal: { status: string; message?: string } = { status: "pending" }
  let settled = false
  let untrack = () => {}
  try {
    // #2000(Codex 复审第 2 轮):建尝试时取消已经到了(迟到的应答)—— 不交给界面、不开浏览器,在引擎那边撤掉这次尝试。
    if (stopped()) return cancel()
    input.onAttempt?.({ integrationID: integration.id, attemptID: attempt.data.attemptID })
    untrack = input.track({
      id: attempt.data.attemptID,
      name,
      url: attempt.data.url,
      paste: attempt.data.paste === true,
      expires: attempt.data.time.expires,
      complete: async (url) => void (await api.integration.oauth.complete({ ...target, code: url })),
      cancel: () => cancelled.abort(),
    })
    input.openLink(attempt.data.url)
    while (outcome === "pending") {
      await poll()
      if (stopped()) return cancel()
      terminal = (await api.integration.oauth.status(target)).data as { status: string; message?: string }
      outcome = terminal.status
    }
    settled = true
  } finally {
    if (!settled) await api.integration.oauth.cancel(target).catch(() => undefined)
    untrack()
  }
  // #1994 AC-03:协议终态(客户端被拒、用户拒绝、过期)到达即结束,带上登记码;不再去读连接器状态。
  const failure = connectorAuthFailureOf(terminal)
  if (failure) return { status: "failed", error: failure.message, code: failure.code } as McpStatus
  for (;;) {
    // 登录已成、等连接器重连时取消到了:不再读这台引擎(`poll` 在取消后立即返回,不查就会连续不停地读)。
    if (outcome === "complete") {
      await poll()
      if (stopped()) return cancel()
    }
    const server = (await api.mcp.list(at(directory))).data.find((item) => item.name === name)
    if (outcome !== "complete" && server?.status.status === "disabled") return { status: "failed", error: outcome } as McpStatus
    if (outcome !== "complete" || server?.status.status !== "pending") return server ? mcpStatus(server.status) : ({ status: "failed", error: outcome } as McpStatus)
  }
}
