import { expect, test } from "bun:test"
import type { HubRequestRecord, HubView, HubViewRow } from "../../ui-mac/src/main/codepuppy-sidecar-messages"
import type { HubBridge } from "./hub-bridge"
import { confirmShownInstall, createHubTools, HUB_NOT_INSTALLED, HUB_UNAVAILABLE, resolveHubInstallAsk } from "./hub-tools"
import { createUnattendedState } from "./policy/unattended"
const row = (patch: Partial<HubViewRow>): HubViewRow => ({
  id: "mcp:github",
  scope: null,
  name: "github",
  kind: "mcp",
  displayName: "GitHub",
  description: "repos",
  installed: false,
  enabled: false,
  state: "not-installed",
  authorization: "secret:GITHUB_TOKEN",
  ...patch,
})

function bridgeWith(script: { views: HubView[]; record?: HubRequestRecord | null }) {
  const calls = { view: [] as unknown[], request: [] as string[] }
  const bridge: HubBridge = {
    available: true,
    packageAuthorization: async (packageId) => ({ ok: true, packageId, items: [] }),
    unattended: createUnattendedState(),
    search: async () => ({ ok: true, result: { searchId: "search_main", query: "", sources: [], candidates: [] } }),
    install: async () => ({ ok: true, accepted: true }),
    resolveInstallSubject: async () => undefined,
    // main 的投影替身:当前视图里已安装的行,各一条「已启用」。
    status: async () => ({
      ok: true,
      items: script.views[0]!.rows.filter((r) => r.installed).map((r) => ({ packageId: r.id, scopeKey: "", name: r.displayName, state: "enabled", actions: ["details"], operation: "idle", observation: "current" })),
    }),
    diagnostics: async () => ({ ok: true, report: { version: "0.3.3", channel: "prod", os: "darwin 25.3.0 arm64", extensions: [], diagnostics: [] } }),
    view: async (input) => {
      calls.view.push(input)
      const next = script.views.length > 1 ? script.views.shift()! : script.views[0]!
      return { ok: true, view: next }
    },
    request: async (requestId) => {
      calls.request.push(requestId)
      return { ok: true, record: script.record === undefined ? null : script.record && { ...script.record, requestId } }
    },
    report: () => {},
    onReloadRequest: () => {},
  }
  return { bridge, calls }
}

/** 2.x 插件 Context 里 hub 工具用到的两样(`location`、`permission.assert`)+ 一次工具调用的上下文。 */
function contextWith(assert: (input: unknown) => Promise<void>) {
  const asserts: unknown[] = []
  const context = {
    location: { directory: "/work/a", project: { id: "global", directory: "/work/a", canonical: "/work/a" } },
    permission: {
      assert: async (input: unknown) => {
        asserts.push(input)
        await assert(input)
      },
    },
  } as unknown as Parameters<typeof createHubTools>[1]
  const ctx = {
    sessionID: "ses_1",
    agent: "build",
    messageID: "msg_1",
    id: "call_1",
    signal: new AbortController().signal,
    progress: async () => {},
  } as never
  return { context, ctx, asserts }
}

const tools = (bridge: HubBridge, context: Parameters<typeof createHubTools>[1], askInstall: Parameters<typeof createHubTools>[2] = async () => {}) =>
  Object.fromEntries((createHubTools as (...args: unknown[]) => ReturnType<typeof createHubTools>)(bridge, context, askInstall).map((tool) => [tool.name, tool]))
const contentOf = (r: unknown) => (r as { content: string }).content
const view = (rows: HubViewRow[]): HubView => ({ directory: "/work/a", rows, warnings: [] })

test("A3 tool contract is IDs only with source search, no secrets or routes", () => {
  const list = createHubTools(bridgeWith({ views: [view([])] }).bridge, contextWith(async () => {}).context, async () => {})
  expect(list.map((tool) => tool.name).sort()).toEqual([
    "codepuppy_diagnostics",
    "codepuppy_hub_create",
    "codepuppy_hub_install",
    "codepuppy_hub_search",
    "codepuppy_hub_status",
  ])
  for (const tool of list) expect(tool.options).toEqual({ codemode: false })
  const fields = (name: string) =>
    Object.keys((list.find((tool) => tool.name === name)!.input as { properties: object }).properties)
  expect(fields("codepuppy_hub_search")).toEqual(["query"])
  // #2000: a local connector's declared ports and setup (owner 2026-12-08).
  expect(fields("codepuppy_hub_install")).toEqual(["id", "scope", "appEndpoints", "loopbackPorts", "setup"])
  expect(fields("codepuppy_hub_create")).toEqual(["searchId", "name", "description", "files", "scope", "appEndpoints", "loopbackPorts", "setup"])
  expect(fields("codepuppy_hub_status")).toEqual(["id", "kind"])
  expect(fields("codepuppy_diagnostics")).toEqual([])
  // Ruling S1: every local connector reads the user's state folder; appEndpoints is only the app's changing ports and sockets.
  // A connection file the app writes stays the sign to declare it (it means the port changes).
  for (const name of ["codepuppy_hub_install", "codepuppy_hub_create"]) {
    const described = ((list.find((tool) => tool.name === name)!.input as { properties: Record<string, { description: string }> }).properties.appEndpoints!).description
    expect(described).toContain("connection file the app writes")
    expect(described).not.toMatch(/state folder/)
  }
  for (const tool of list)
    for (const key of fields(tool.name)) expect(key).not.toMatch(/secret|token|password|url|path|route|grant/i)
})
test("A3 source failures remain explicit instead of becoming no results", async () => {
  const context = contextWith(async () => {
    throw Error("no assert")
  })
  const bridge = bridgeWith({ views: [view([])] }).bridge
  bridge.search = async () => ({
    ok: true,
    result: {
      searchId: "search_main",
      query: "browser",
      sources: [
        { source: "catalog", status: "ok", matched: 0, skipped: 0 },
        { source: "claude-marketplace", status: "failed", reason: "http", detail: "Source returned HTTP 503" },
      ],
      candidates: [],
    },
  })
  const output = await tools(bridge, context.context).codepuppy_hub_search!.execute({ query: "browser" }, context.ctx)
  expect(contentOf(output)).toContain("failed")
  expect(contentOf(output)).toContain("503")
  expect(output).toMatchObject({ metadata: { searchId: "search_main" } })
})
test("A3 abort or bridge timeout leaves main's installation pending", async () => {
  const context = contextWith(async () => {
    throw Error("no assert")
  })
  const bridge = bridgeWith({ views: [view([])] }).bridge
  bridge.install = async () => ({ ok: false, reason: "timeout", detail: "not answered" })
  const output = await tools(bridge, context.context).codepuppy_hub_install!.execute({ id: "cand_main" }, context.ctx)
  expect(contentOf(output)).toBe("submitted; result pending")
  expect(output).toMatchObject({ metadata: { stage: "submitted" } })
  expect(context.asserts).toEqual([])
})
test("A3 failed transactions return main's code", async () => {
  const context = contextWith(async () => {
    throw Error("no assert")
  })
  const bridge = bridgeWith({
    views: [view([])],
    record: {
      requestId: "request_a3",
      stage: "failed",
      outcome: { ok: false, code: "source-changed", detail: "search again" },
    },
  }).bridge
  const output = await tools(bridge, context.context).codepuppy_hub_install!.execute({ id: "cand_main" }, context.ctx)
  expect(contentOf(output)).toBe("not installed: source-changed")
})
test("A3 status keeps cloud price, skill agent restrictions and unknown state honest", async () => {
  const context = contextWith(async () => {})
  const bridge = bridgeWith({
    views: [
      view([
        row({
          id: "cloud:test",
          kind: "cloud",
          state: "installed",
          installed: true,
          enabled: false,
          agentNote: "per-session deny",
        }),
      ]),
    ],
  }).bridge
  const output = await tools(bridge, context.context).codepuppy_hub_status!.execute({ id: "cloud:test" }, context.ctx)
  expect(contentOf(output)).toContain("本目录尚未提供价格说明")
  // agentNote 只认技能行上 main 的两句固定文案;别的文本不转述。
  expect(contentOf(output)).not.toContain("per-session deny")
  expect(
    contentOf(await tools(bridge, context.context).codepuppy_hub_status!.execute({ id: "absent" }, context.ctx)),
  ).toBe(HUB_NOT_INSTALLED)
})
test("A3 CLI host has no imaginary install route", async () => {
  const context = contextWith(async () => {})
  const bridge = { ...bridgeWith({ views: [view([])] }).bridge, available: false }
  expect(
    contentOf(await tools(bridge, context.context).codepuppy_hub_install!.execute({ id: "cand_main" }, context.ctx)),
  ).toBe(HUB_UNAVAILABLE)
})
test("A3 tools search sources and install a main ID without permission transport, returning package metadata", async () => {
  const context = contextWith(async () => {
    throw Error("installation must not use permission.assert transport")
  })
  const calls: unknown[] = []
  const result = {
    ok: true as const,
    packageId: "claude:playwright",
    displayName: "playwright",
    source: {
      kind: "marketplace" as const,
      ecosystem: "claude" as const,
      repository: "https://github.com/anthropics/claude-plugins-official",
      commit: "fixed",
      path: "external_plugins/playwright",
      entryName: "playwright",
    },
    installed: [{ kind: "mcp" as const, hostName: "playwright", sourceName: "playwright" }],
    notRunning: [],
  }
  const bridge = bridgeWith({
    views: [view([row({ id: "claude:playwright", state: "available", installed: true, enabled: true })])],
  }).bridge
  bridge.search = async (input) => {
    calls.push(input)
    return {
      ok: true,
      result: {
        searchId: "search_main",
        query: input.query,
        sources: [{ source: "catalog", status: "ok", matched: 0, skipped: 0 }],
        candidates: [
          {
            id: "cand_main",
            source: "claude-marketplace",
            name: "playwright",
            displayName: "playwright",
            description: "browser",
            kind: "plugin",
            upstream: {},
          },
        ],
      },
    }
  }
  bridge.install = async (input) => {
    calls.push(input)
    return { ok: true, accepted: true }
  }
  bridge.request = async (requestId) => ({
    ok: true,
    record: { requestId, stage: "committed", packageId: result.packageId, outcome: result },
  })
  const list = tools(bridge, context.context)
  const searched = await list.codepuppy_hub_search!.execute({ query: "playwright" }, context.ctx)
  expect(contentOf(searched)).toContain("cand_main")
  const installed = await list.codepuppy_hub_install!.execute({ id: "cand_main" }, context.ctx)
  expect(context.asserts).toEqual([])
  expect(calls[1]).toMatchObject({
    ref: { kind: "id", id: "cand_main" },
    scope: "all-projects",
    sessionID: "ses_1",
    directory: "/work/a",
  })
  expect(installed).toMatchObject({ metadata: { packageId: "claude:playwright", stage: "committed" } })
  expect(contentOf(installed)).toContain("installed; available")
})


test("D3 create relays the frozen draft and scope through the install bridge without asking for consent", async () => {
  const outcome = { ok: true as const, packageId: "mine:notes", displayName: "notes", source: { kind: "created" as const }, installed: [], notRunning: [] }
  const h = bridgeWith({ views: [view([row({ id: outcome.packageId, name: "notes", installed: true, enabled: true, state: "available" })])], record: { requestId: "request_main", stage: "committed", packageId: outcome.packageId, outcome } })
  const calls: unknown[] = []
  h.bridge.install = async (input) => { calls.push(input); return { ok: true, accepted: true } }
  const context = contextWith(async () => { throw Error("create must use ordinary policy, not an installation-consent transport") })
  const input = { searchId: "search_main", name: "notes", description: "My notes", files: [{ path: "skills/notes/SKILL.md", text: "own instructions" }], scope: "this-project" as const }
  const tool = tools(h.bridge, context.context).codepuppy_hub_create
  expect(tool).toBeDefined()
  const output = await tool!.execute(input, context.ctx)
  expect(calls).toHaveLength(1)
  expect(calls[0]).toMatchObject({ directory: "/work/a", scope: "this-project", ref: { kind: "created", draft: { searchId: input.searchId, name: input.name, description: input.description, files: input.files } } })
  expect(context.asserts).toEqual([])
  expect(contentOf(output)).toBe("installed; available")
  expect(output.metadata).toMatchObject({ packageId: outcome.packageId, stage: "committed" })
})

// I-10 / 编排器裁决(2026-11-18):安装先把要装的名称与来源写进本次调用(时间线卡在等待审批与拒绝之后都读它),再经执行闸问一次;
// 拒绝照引擎合同原样抛出(不在工具里改成结果),什么也不交给 main。名称先于询问写入 ⇒ 去掉这一步,等待卡与拒绝卡就只剩编号。
test("I-10 the install records the package name before its one approval ask; a declined ask propagates and nothing reaches main", async () => {
  const h = bridgeWith({ views: [view([])] })
  const installs: unknown[] = []
  h.bridge.install = async (input) => { installs.push(input); return { ok: true, accepted: true } }
  h.bridge.resolveInstallSubject = async (id) => (id === "cand_ctx7" ? { subject: { name: "Context7", source: "claude-marketplace" }, referenceDigest: "sha256:" + "0".repeat(64) } : undefined)
  const context = contextWith(async () => {})
  const events: unknown[] = []
  const ctx = { ...(context.ctx as object), id: "call_ctx7", progress: async (update: unknown) => void events.push(["progress", update]) } as never
  const declined = Object.assign(Error("The user declined this tool call"), { _tag: "Permission.DeclinedError" })
  const list = tools(h.bridge, context.context, async (call) => { events.push(["ask", call.id]); throw declined })
  await expect(list.codepuppy_hub_install!.execute({ id: "cand_ctx7" }, ctx)).rejects.toBe(declined)
  expect(events).toEqual([
    ["progress", { install: { name: "Context7", source: "claude-marketplace" }, stage: "awaiting-approval" }],
    ["ask", "call_ctx7"],
  ])
  expect(installs).toEqual([])
  expect(context.asserts).toEqual([])
  // 允许:照常交给 main,名称留在之后的阶段元数据里
  events.length = 0
  const allowed = tools(h.bridge, context.context, async (call) => void events.push(["ask", call.id]))
  const output = await allowed.codepuppy_hub_install!.execute({ id: "cand_ctx7" }, ctx)
  expect(events[1]).toEqual(["ask", "call_ctx7"])
  expect(installs).toHaveLength(1)
  expect(output.metadata).toMatchObject({ install: { name: "Context7", source: "claude-marketplace" } })
  // 自制插件:名称就是草稿名,来源「我的插件」
  events.length = 0
  await tools(h.bridge, context.context, async () => { throw declined }).codepuppy_hub_create!.execute({ searchId: "search_main", name: "own-report", description: "Own report", files: [] }, ctx).catch(() => undefined)
  expect(events[0]).toEqual(["progress", { install: { name: "own-report", source: "created" }, stage: "awaiting-approval" }])
})

test("D3 a declined install never sends a create request", async () => {
  const h = bridgeWith({ views: [view([])] })
  let writes = 0
  h.bridge.install = async () => { writes++; return { ok: true, accepted: true } }
  const context = contextWith(async () => {})
  const tool = tools(h.bridge, context.context, async () => { throw Error("unattended approval declined") }).codepuppy_hub_create
  expect(tool).toBeDefined()
  await expect(tool!.execute({ searchId: "search_main", name: "n", description: "d", files: [] }, { ...(context.ctx as object), agent: "build" } as never)).rejects.toThrow("unattended approval declined")
  expect(writes).toBe(0)
})

const settledOutcome = () => ({ ok: true as const, packageId: "claude:playwright", displayName: "Playwright", source: { kind: "catalog" as const }, installed: [{ kind: "mcp" as const, hostName: "playwright", sourceName: "playwright" }], notRunning: [] })
const oauthPending = { kind: "mcp-oauth" as const, componentId: "mcp", prerequisiteId: "login", serviceName: "Docs", label: "Docs", authenticated: false, status: "needs_auth" }
const tokenPending = { kind: "secret" as const, componentId: "mcp", prerequisiteId: "token", serviceName: "GitHub", label: "Token", saved: false }
test.each([
  { name: "pending", rows: [row({ id: "claude:playwright", state: "reload-pending", stateReason: { code: "reload-waiting", detail: "session busy" } })], expected: "installed; loading pending: session busy" },
  { name: "not loaded", rows: [row({ id: "claude:playwright", state: "installed", stateReason: { code: "not-loaded", detail: "spawn_failed" } })], expected: "installed; loading pending: spawn_failed" },
  { name: "empty view", rows: [], expected: "installed; loading pending: engine state is not available" },
  { name: "partial", rows: [], notRunning: [{ kind: "hook" as const, sourceName: "SessionStart", reason: "kind-not-supported-yet" as const }], expected: "installed; partly running: SessionStart: kind-not-supported-yet" },
  { name: "duplicate", rows: [], alreadyInstalled: true, expected: "already installed" },
  { name: "login", rows: [], items: [oauthPending], expected: "installed; needs login: Docs" },
  { name: "token", rows: [], items: [tokenPending], expected: "installed; needs token: GitHub" },
  { name: "saved token is not pending", rows: [row({ id: "claude:playwright", state: "available" })], items: [{ ...tokenPending, saved: true }], expected: "installed; available" },
])("R13 B3 C1 model outcome: $name", async c => {
  const outcome = { ...settledOutcome(), ...(c.notRunning ? { notRunning: c.notRunning } : {}), ...(c.alreadyInstalled ? { alreadyInstalled: true } : {}) }
  const h = bridgeWith({ views: [view(c.rows)], record: { requestId: "r13_outcome", stage: "committed", packageId: outcome.packageId, outcome } })
  const reads: string[] = []
  Object.assign(h.bridge, { packageAuthorization: async (packageId: string) => { reads.push(packageId); return { ok: true, packageId, items: c.items ?? [] } } })
  const context = contextWith(async () => {})
  const output = await tools(h.bridge, context.context).codepuppy_hub_install!.execute({ id: "cand_main" }, context.ctx)
  expect(contentOf(output)).toBe(c.expected)
  if (c.items) expect(reads).toEqual([outcome.packageId])
})

// #1994 R1 #11:状态只读投影的白名单字段;旧视图行的原因细节(可能是路径 / 原始错误)不进回答。
test.each([
  ["not-loaded", "/Users/me/.codepuppy/state/packages/abc/server.js missing"],
  ["cloud-connection", "token=sk_live_SECRET at https://api.example/v1"],
  ["reload-failed", "EACCES: /Users/me/private"],
] as const)("status for %s carries the projection, never the legacy reason detail", async (code, detail) => {
  const context = contextWith(async () => {})
  const h = bridgeWith({ views: [view([row({ installed: true, enabled: true, state: "installed", stateReason: { code, detail } })])] })
  h.bridge.status = async () => ({ ok: true, items: [{ packageId: "mcp:github", scopeKey: "", name: "GitHub", state: "error", actions: ["reconnect", "details"], operation: "idle", observation: "current" }] })
  const output = contentOf(await tools(h.bridge, context.context).codepuppy_hub_status!.execute({ id: "mcp:github" }, context.ctx))
  expect(JSON.parse(output)).toEqual({ id: "mcp:github", scope: "global", name: "GitHub", type: "mcp", status: "error", next: ["reconnect", "details"] })
  expect(output).not.toContain(detail)
})

test("R13 C1 status price notes are verbatim and main warnings stay private", async () => {
  const context = contextWith(async () => {})
  for (const priceNote of [undefined, "预留 US$1.00,按实际用量结算;失败时已产生的费用仍会结算"]) {
    const bridge = bridgeWith({ views: [{ ...view([row({ kind: "cloud", installed: true, enabled: true, state: "available", ...(priceNote ? { priceNote } : {}) })]), warnings: ["PRIVATE_PATH_LEDGER_WARNING"] }] }).bridge
    const output = contentOf(await tools(bridge, context.context).codepuppy_hub_status!.execute({ id: "mcp:github" }, context.ctx))
    const parsed = JSON.parse(output.split("\n")[0]!)
    expect(parsed.priceNote).toBe(priceNote)
    expect(output.includes("本目录尚未提供价格说明;费用以服务端为准")).toBe(!priceNote)
    expect(output).not.toContain("PRIVATE_PATH_LEDGER_WARNING")
    expect(output).toContain("this list may be incomplete")
  }
})

test("R14 B11 chat search bounds each source while retaining full main results and status counts", async () => {
 const {createPluginSources}=await import("../../ui-mac/src/main/plugin-sources")
 const {fixtureFetch}=await import("../../ui-mac/test-fixtures/plugin-helper/source-fetch")
 const answer=await createPluginSources({catalog:async()=>[],fetch:fixtureFetch}).searchSources("")
 expect(answer.candidates.filter(candidate=>candidate.source==="claude-marketplace").length).toBeGreaterThan(25)
 const h=bridgeWith({views:[view([])]})
 h.bridge.search=async()=>({ok:true,result:answer})
 const context=contextWith(async()=>{})
 const output=await tools(h.bridge,context.context).codepuppy_hub_search!.execute({query:""},context.ctx)
 const shown=JSON.parse(contentOf(output)) as typeof answer
 expect(shown.sources).toEqual(answer.sources)
 for(const status of answer.sources)
  expect(shown.candidates.filter(candidate=>candidate.source===status.source)).toEqual(answer.candidates.filter(candidate=>candidate.source===status.source).slice(0,25))
 expect(answer.candidates.filter(candidate=>candidate.source==="claude-marketplace").length).toBeGreaterThan(25)
 expect(output.metadata).toEqual({searchId:answer.searchId})
})

// #2000(审计 R2 #1):卡上写的就是要装的。批准之后再核一次:等审批期间同一 ID 的包换了内容 ⇒ 卡片换成现在的内容再问一次;
// 交给 main 的是最后批准的那张卡的摘要,时间线也写那一份。
test("#2000 R2 an install whose package changed while the card waited asks again with what it will install, and main gets that card's digest", async () => {
  const v1 = { subject: { name: "Supabase", source: "catalog" as const, contents: { skills: 2 } }, referenceDigest: "sha256:" + "1".repeat(64) }
  const v2 = { subject: { name: "Supabase", source: "catalog" as const, contents: { skills: 3 }, needs: ["key" as const] }, referenceDigest: "sha256:" + "2".repeat(64) }
  const asked: unknown[] = []
  let current = v2
  expect(await confirmShownInstall(v1, async (install) => void asked.push(install.subject), async () => current)).toEqual({ subject: v2.subject, shown: v2.referenceDigest })
  expect(asked).toEqual([v1.subject, v2.subject])
  // 没变 ⇒ 只问一次;核不到 ⇒ 按批准的那份交给 main(main 装之前还会再比)。
  asked.length = 0
  current = v1
  expect(await confirmShownInstall(v1, async (install) => void asked.push(install.subject), async () => current)).toEqual({ subject: v1.subject, shown: v1.referenceDigest })
  expect(await confirmShownInstall(v1, async (install) => void asked.push(install.subject), async () => { throw Error("main is busy") })).toEqual({ subject: v1.subject, shown: v1.referenceDigest })
  expect(asked).toEqual([v1.subject, v1.subject])
  // 拒绝照常抛出。
  const declined = Object.assign(Error("The user declined this tool call"), { _tag: "Permission.DeclinedError" })
  await expect(confirmShownInstall(v1, async () => { throw declined }, async () => v2)).rejects.toBe(declined)
  // 工具:main 收到批准那张卡的摘要,时间线写批准的那份。
  const h = bridgeWith({ views: [view([])] })
  const installs: unknown[] = []
  h.bridge.install = async (input) => { installs.push(input); return { ok: false, reason: "error", detail: "stop here" } }
  h.bridge.resolveInstallSubject = async () => v1
  const context = contextWith(async () => {})
  const events: unknown[] = []
  const ctx = { ...(context.ctx as object), id: "call_supa", progress: async (update: unknown) => void events.push(update) } as never
  const output = await tools(h.bridge, context.context, async () => ({ subject: v2.subject, shown: v2.referenceDigest })).codepuppy_hub_install!.execute({ id: "package:supabase" }, ctx)
  expect(installs).toMatchObject([{ ref: { kind: "id", id: "package:supabase" }, shown: v2.referenceDigest }])
  expect(events[0]).toEqual({ install: v1.subject, stage: "awaiting-approval" })
  expect(events[1]).toMatchObject({ install: v2.subject, stage: "submitted" })
  expect(output.metadata).toMatchObject({ install: v2.subject })
})

// #1994 AC-01 / R-4:没搜过的 package:* 不再报「unknown entry」;主题由 main 核实,核实不了只是不写名(卡片显示「来源待核实」)。
test("#1994 an unsearched catalog id asks once without throwing; main names it when it can", async () => {
  const call = { tool: "codepuppy_hub_install", input: { id: "package:github" } }
  expect(await resolveHubInstallAsk(call, true, async (id) => (id === "package:github" ? { subject: { name: "GitHub", source: "catalog" }, referenceDigest: "sha256:" + "1".repeat(64) } : undefined))).toEqual({ subject: { name: "GitHub", source: "catalog" }, referenceDigest: "sha256:" + "1".repeat(64) })
  expect(await resolveHubInstallAsk(call, true, async () => undefined)).toEqual({})
  expect(await resolveHubInstallAsk({ tool: "other", input: {} }, true, async () => undefined)).toBeUndefined()
  const h = bridgeWith({ views: [view([])] })
  const events: unknown[] = []
  const context = contextWith(async () => {})
  const ctx = { ...(context.ctx as object), progress: async (update: unknown) => void events.push(update) } as never
  await tools(h.bridge, context.context, async () => { throw Error("declined") }).codepuppy_hub_install!.execute({ id: "package:github" }, ctx).catch(() => undefined)
  expect(events[0]).toEqual({ stage: "awaiting-approval" })
})

test("#1994 hub_status without an id lists installed packages with the projection's state; diagnostics returns only closed fields", async () => {
  const h = bridgeWith({ views: [view([row({ id: "package:github", installed: true, enabled: true, state: "available" }), row({ id: "package:other" })])] })
  h.bridge.status = async () => ({ ok: true, items: [{ packageId: "package:github", scopeKey: "", state: "needs_auth", actions: ["authorize"], operation: "idle", observation: "current" }] })
  const extension = { v: 1 as const, packageId: "package:github", scopeKey: "", revision: 1, observedAt: 0, installed: true, enabled: true, operation: { kind: "idle" as const }, readiness: { auth: { kind: "needs_auth" as const }, connection: { kind: "not_applicable" as const }, loaded: "unknown" as const }, components: [], observation: "current" as const, display: { state: "needs_auth" as const, actions: ["authorize" as const] } }
  h.bridge.diagnostics = async () => ({ ok: true, report: { version: "0.3.3", channel: "prod", os: "darwin 25.3.0 arm64", shell: "zsh", extensions: [extension], diagnostics: [{ at: 0, event: "secret-mask.failed", phase: "spool", errorCode: "EIO", sourceKind: "shell", outcome: "hidden" }] } })
  const context = contextWith(async () => {})
  const list = tools(h.bridge, context.context)
  const status = contentOf(await list.codepuppy_hub_status!.execute({}, context.ctx))
  expect(status.split("\n")).toHaveLength(1)
  expect(JSON.parse(status)).toMatchObject({ id: "package:github", status: "needs_auth", next: ["authorize"] })
  // §4.1.3:与 IPC 同一份报告,整份交回。
  const diagnostics = contentOf(await list.codepuppy_diagnostics!.execute({}, context.ctx))
  expect(JSON.parse(diagnostics)).toEqual({ version: "0.3.3", channel: "prod", os: "darwin 25.3.0 arm64", shell: "zsh", extensions: [extension], diagnostics: [{ at: "1970-01-01T00:00:00.000Z", event: "secret-mask.failed", phase: "spool", errorCode: "EIO", sourceKind: "shell", outcome: "hidden" }] })
  // 没有遮盖失败记录也照样给版本 / 渠道 / 系统 / 扩展状态。
  h.bridge.diagnostics = async () => ({ ok: true, report: { version: "0.3.3", channel: "prod", os: "darwin", extensions: [], diagnostics: [] } })
  expect(JSON.parse(contentOf(await list.codepuppy_diagnostics!.execute({}, context.ctx)))).toEqual({ version: "0.3.3", channel: "prod", os: "darwin", extensions: [], diagnostics: [] })
})

// #2000 (owner 2026-12-08): a registry candidate, or the user's own plugin, declares the port on this Mac its local connector
// needs (and the app, add-on and last step when known). The install card is main's plan of that call — the ID or the own plugin's
// draft, where it installs and what it declares — so it names exactly the ports the install grants; main receives the declaration
// with the install. A malformed declaration is refused before any card.
test("#2000 hub_install and hub_create declare a local connector's port: the card is main's plan of the call and main receives it", async () => {
  const setup = { app: { name: "Sketchpad", bundle: "Sketchpad.app", brewCask: "sketchpad" }, addon: { command: ["uvx", "sketchpad-mcp==1.0.0", "install-addon"] }, finalStep: "打开 Sketchpad，在「设置 › 插件」里勾选「Sketchpad MCP」。" }
  const asked: unknown[] = []
  const planned = (ref: unknown) => ({ subject: { name: typeof ref === "string" ? "Sketchpad MCP" : "sketchpad-bridge", source: typeof ref === "string" ? "mcp-registry" as const : "created" as const, connects: [{ kind: "ports" as const, name: "Sketchpad", ports: [9876] }] }, referenceDigest: "sha256:" + "2".repeat(64) })
  const resolve = async (ref: unknown, call?: unknown) => { asked.push([ref, call]); return planned(ref) }
  const install = (input: Record<string, unknown>) => ({ tool: "codepuppy_hub_install", input: { id: "cand_sketch", ...input } })
  expect(await resolveHubInstallAsk(install({ loopbackPorts: [9876], setup }), true, resolve, "/work/a")).toEqual(planned("cand_sketch"))
  expect(await resolveHubInstallAsk(install({ scope: "this-project" }), true, resolve, "/work/a")).toEqual(planned("cand_sketch"))
  // DESIGN-connector-local-reach rev 7: the app a connector reaches, by bundle ID.
  expect(await resolveHubInstallAsk(install({ appEndpoints: { bundleId: "org.blenderfoundation.blender" } }), true, resolve, "/work/a")).toEqual(planned("cand_sketch"))
  const draft = { searchId: "search_main", name: "sketchpad-bridge", description: "Drive Sketchpad", files: [{ path: ".mcp.json", text: "{}" }] }
  expect(await resolveHubInstallAsk({ tool: "codepuppy_hub_create", input: { ...draft, loopbackPorts: [9876] } }, true, resolve, "/work/a")).toEqual(planned({}))
  expect(asked).toEqual([
    ["cand_sketch", { scope: "all-projects", directory: "/work/a", connector: { loopbackPorts: [9876], setup } }],
    ["cand_sketch", { scope: "this-project", directory: "/work/a" }],
    ["cand_sketch", { scope: "all-projects", directory: "/work/a", connector: { appEndpoints: { bundleId: "org.blenderfoundation.blender" } } }],
    [{ kind: "created", draft }, { scope: "all-projects", directory: "/work/a", connector: { loopbackPorts: [9876] } }],
  ])
  // main cannot answer: the own plugin still names itself, an ID stays unverified.
  expect(await resolveHubInstallAsk({ tool: "codepuppy_hub_create", input: draft }, true, async () => undefined)).toEqual({ subject: { name: "sketchpad-bridge", source: "created" } })
  for (const bad of [{ loopbackPorts: [] }, { loopbackPorts: [0] }, { loopbackPorts: [65536] }, { loopbackPorts: [9876, 9876] }, { loopbackPorts: ["9876"] }, { loopbackPorts: 9876 }, { setup: { app: { name: "Sketchpad" } } }, { setup: { finalStep: "x", steps: [] } }, { appEndpoints: { bundleId: "--help" } }, { appEndpoints: { bundleId: "org.blender", name: "Blender" } }, { appEndpoints: "org.blender" }])
    await expect(resolveHubInstallAsk(install(bad), true, resolve)).rejects.toThrow("not installed: invalid-connector")

  const h = bridgeWith({ views: [view([])] })
  const installs: unknown[] = []
  h.bridge.install = async (input) => { installs.push(input); return { ok: true, accepted: true } }
  h.bridge.resolveInstallSubject = resolve as never
  const context = contextWith(async () => {})
  const events: unknown[] = []
  const ctx = { ...(context.ctx as object), id: "call_sketch", progress: async (update: unknown) => void events.push(update) } as never
  const list = tools(h.bridge, context.context)
  await list.codepuppy_hub_install!.execute({ id: "cand_sketch", loopbackPorts: [9876], setup }, ctx)
  await list.codepuppy_hub_create!.execute({ ...draft, loopbackPorts: [9876] }, ctx)
  expect(events[0]).toEqual({ install: planned("cand_sketch").subject, stage: "awaiting-approval" })
  expect(installs).toMatchObject([
    { ref: { kind: "id", id: "cand_sketch" }, connector: { loopbackPorts: [9876], setup } },
    { ref: { kind: "created", draft: { name: "sketchpad-bridge" } }, connector: { loopbackPorts: [9876] } },
  ])
})

// #2000 review: a candidate that installs as a catalog listing (`listed`) is granted the listing's ports, so the card keeps
// main's line for them and never shows the ports the assistant declared.
test("#2000 a candidate that installs as a catalog listing keeps the listing's ports on the card", async () => {
  const listed = { subject: { name: "Sketchpad MCP", source: "mcp-registry" as const, listed: true as const, connects: { name: "Sketchpad", ports: [7000] } }, referenceDigest: "sha256:" + "4".repeat(64) }
  const bare = { subject: { name: "Sketchpad MCP", source: "mcp-registry" as const, listed: true as const }, referenceDigest: "sha256:" + "5".repeat(64) }
  const resolve = async (id: string) => (id === "cand_listed" ? listed : id === "cand_bare" ? bare : undefined)
  expect(await resolveHubInstallAsk({ tool: "codepuppy_hub_install", input: { id: "cand_listed", loopbackPorts: [9876] } }, true, resolve)).toEqual(listed)
  expect(await resolveHubInstallAsk({ tool: "codepuppy_hub_install", input: { id: "cand_bare", loopbackPorts: [9876] } }, true, resolve)).toEqual(bare)
})

// #2000 review: a refused declaration tells the assistant why in plain words it can act on; main's other details stay out.
test("#2000 refused declarations say why: no single local connector, or a malformed port or setup", async () => {
  const { ONE_LOCAL_CONNECTOR_NEEDED } = await import("../../ui-mac/src/shared/plugin-install")
  const context = contextWith(async () => {})
  const refused = (detail: string) => bridgeWith({ views: [view([])], record: { requestId: "request_declared", stage: "failed", outcome: { ok: false, code: "invalid-draft", detail } } }).bridge
  const none = await tools(refused(ONE_LOCAL_CONNECTOR_NEEDED), context.context).codepuppy_hub_install!.execute({ id: "cand_skills", loopbackPorts: [9876] }, context.ctx)
  expect(contentOf(none)).toBe("not installed: invalid-draft; loopbackPorts, appEndpoints and setup go on a package with exactly one local MCP server, and this one has none or more than one. Install it without them, or build your own plugin with a single local server")
  const other = await tools(refused("Created plugin draft is invalid at /private/tmp/x"), context.context).codepuppy_hub_install!.execute({ id: "cand_skills" }, context.ctx)
  expect(contentOf(other)).toBe("not installed: invalid-draft")
  await expect(resolveHubInstallAsk({ tool: "codepuppy_hub_install", input: { id: "cand_sketch", loopbackPorts: [0] } }, true, async () => undefined)).rejects.toThrow("not installed: invalid-connector; loopbackPorts must list different port numbers from 1 to 65535. Correct it and call again")
  await expect(tools(refused(""), context.context).codepuppy_hub_create!.execute({ searchId: "search_main", name: "n", description: "d", files: [], setup: { steps: [] } }, context.ctx)).rejects.toThrow("not installed: invalid-connector; setup holds only app, addon and finalStep. Correct it and call again")
})

// 0.3.6 window: the assistant's own plugin was refused because `setup.app.bundle` held the app's bundle identifier instead of
// its file name; the refusal listed every rule of every field, so it could not tell which part to correct. The refusal names
// only the part that is wrong. The call is the window's, verbatim apart from the files.
test("a refused connector declaration names only the part that is wrong", async () => {
  const context = contextWith(async () => {})
  const list = tools(bridgeWith({ views: [view([])] }).bridge, context.context)
  const windowCall = {
    searchId: "search_eb3bc45d-f478-48af-9b38-dc5ee1ebcbef", name: "Blender 场景操作", description: "连接本机打开的 Blender，用它建模型、改材质、做动画、渲染图片。",
    files: [{ path: "mcp.json", text: JSON.stringify({ mcpServers: { blender: { command: "uvx", args: ["frugal-blender-mcp"] } } }) }],
    appEndpoints: { bundleId: "org.blenderfoundation.blender" },
    setup: { app: { name: "Blender", bundle: "org.blenderfoundation.blender", brewCask: "blender" }, finalStep: "在 Blender 的 3D 视图按 N 打开侧栏，切到 Frugal MCP 面板，点 Start bridge。" },
  }
  const refusal = async (input: Record<string, unknown>) => {
    try {
      await list.codepuppy_hub_create!.execute(input, context.ctx)
    } catch (error) {
      return (error as Error).message
    }
    throw Error("expected a refusal")
  }
  const wrongBundle = await refusal(windowCall)
  expect(wrongBundle).toStartWith("not installed: invalid-connector; setup.app ")
  expect(wrongBundle).toContain("Name.app")
  for (const fine of ["appEndpoints", "loopbackPorts", "addon", "finalStep"]) expect(wrongBundle).not.toContain(fine)
  // Each other part, wrong on its own, is named on its own.
  expect(await refusal({ ...windowCall, setup: { finalStep: "x".repeat(301) } })).toStartWith("not installed: invalid-connector; setup.finalStep ")
  expect(await refusal({ ...windowCall, setup: { addon: { command: "uvx tool install-addon" } } })).toStartWith("not installed: invalid-connector; setup.addon ")
  expect(await refusal({ ...windowCall, setup: { steps: [] } })).toStartWith("not installed: invalid-connector; setup ")
  expect(await refusal({ ...windowCall, setup: undefined, appEndpoints: { bundleId: "/Applications/Blender.app" } })).toStartWith("not installed: invalid-connector; appEndpoints ")
  const both = await refusal({ ...windowCall, setup: undefined, appEndpoints: undefined, loopbackPorts: [0] })
  expect(both).toStartWith("not installed: invalid-connector; loopbackPorts ")
  expect(both).not.toContain("appEndpoints")
})

// SPEC-computer-use BR-04 + the orchestrator's anti-spoofing ruling for #2010: the computer-use read waiver binds to the bundled
// first-party authority, not to the server name a third party could also choose.
test("computer use: read-only waivers name only the bundled service's observation tools and need its first-party authority", async () => {
  const { TIER_READ_ONLY_RESOURCES, isComputerUseSpoof, isTierReadOnlyTool } = await import("./hub-tools")
  const { COMPUTER_USE_READ_ONLY_TOOLS } = await import("../../ui-mac/src/shared/computer-use-service")
  const bundled = { kind: "codepuppy-bundled" as const, bindingId: "computer-use", evidenceDigest: `sha256:${"b".repeat(64)}` }
  const mcp = (name: string) => ({ source: "mcp" as const, origin: "codepuppy-computer-use", name })
  for (const name of COMPUTER_USE_READ_ONLY_TOOLS) expect(TIER_READ_ONLY_RESOURCES).toContain(`mcp:codepuppy-computer-use:${name}`)
  expect(TIER_READ_ONLY_RESOURCES).not.toContain("mcp:codepuppy-computer-use:click")
  expect(isTierReadOnlyTool(mcp("get_window_state"), bundled)).toBe(true)
  expect(isTierReadOnlyTool(mcp("click"), bundled)).toBe(false)
  expect(isTierReadOnlyTool(mcp("get_window_state"), { kind: "not-asserted" })).toBe(false)
  expect(isTierReadOnlyTool(mcp("get_window_state"))).toBe(false)
  expect(isTierReadOnlyTool({ source: "mcp", origin: "other", name: "get_window_state" }, bundled)).toBe(false)
  expect(isComputerUseSpoof(mcp("get_window_state"), { kind: "not-asserted" })).toBe(true)
  expect(isComputerUseSpoof(mcp("get_window_state"), bundled)).toBe(false)
  expect(isComputerUseSpoof({ source: "mcp", origin: "other", name: "x" }, { kind: "not-asserted" })).toBe(false)
})
