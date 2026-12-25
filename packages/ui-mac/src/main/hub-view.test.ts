import { buildWriteScopeRequest, parseWriteScopeReply } from "../../../ext/host/main/codepuppy-sidecar-messages"
import { buildPackageManagerControlRequest, parsePackageManagerControlReply } from "../../../ext/host/main/codepuppy-sidecar-messages"
// REQ-234 `#1529`(基线 §2.5 / §2.3 / §2.2;不变量 I4、I6、I9 的 main 半边)。
//
// 夹具:真实 SQLite 账本+ 引擎在 HTTP 层的替身(只替换 fetch,SDK 客户端与 tool-policy 客户端都是生产的)。
// 定制中心那一侧的调用**只带目录**(renderer 从不发送会话字段);agent 那一侧带 sessionID / agent。
import { afterEach, afterAll, describe, expect, test } from "bun:test"
import { mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { Wildcard } from "../../../core/src/util/wildcard"
import { CLOUD_NATIVE_TOOLS } from "../../../schema/src/codepuppy-cloud-tools"
import type { CatalogEntry } from "../renderer/extensions/catalog-types"
import { AGENT_NOTE_DENIED, AGENT_NOTE_UNVERIFIED, type CodePuppySidecarOutbound, type HubViewRow } from "../../../ext/host/main/codepuppy-sidecar-messages"
import { packageStoreFixture, seedInstalledPackage } from "../../test-component/package-store-fixture"
import { installedPackages, projectScopeIdentity } from "./packages-store/queries"
import { installPackage, packageAfterCommit, packageScope } from "./packages-store/packages"

import type { CatalogPackageViewV1 } from "../shared/catalog-package-view"
import type { HostCodeRuntimeView } from "../../../ext/host/shared/host-code"
import type { CloudBehaviorV1 } from "@codepuppy/kernel"
import {
  CLOUD_DISPATCH_TOOL,
  buildDiagnosticsReport,
  createCodePuppySidecarHost,
  createHubRequestStages,
  createActivePackageOperations,
  createHubViewService,
  skillActionFor,
  wildcardMatch,
  type CodePuppySidecarHost,
  type HubViewDeps,
} from "./hub-view"
import { createReloadCoordinator } from "./reload-coordinator"
import { PROJECT_HIDDEN_DIR } from "../../../ext/host/shared/project-hidden-dir"

const tmp = realpathSync(mkdtempSync(join(tmpdir(), "hub-view-")))
afterAll(() => rmSync(tmp, { recursive: true, force: true }))

const entry = (over: Partial<CatalogEntry> & { id: string; type: CatalogEntry["type"]; name: string }): CatalogEntry => ({
  displayName: `${over.name} display`,
  description: `${over.name} description`,
  source: "official",
  category: "test",
  ...over,
})

const CATALOG: CatalogEntry[] = [
  entry({ id: "skill:writer", type: "skill", name: "writer" }),
  entry({ id: "skill:twin", type: "skill", name: "twin" }),
  entry({ id: "mcp:files", type: "mcp", name: "files", installSpec: { kind: "mcp", mcpType: "local", command: ["x"], requiredEnvVars: ["FILES_TOKEN"] } }),
  entry({ id: "mcp:off", type: "mcp", name: "off", installSpec: { kind: "mcp", mcpType: "local", command: ["x"] } }),
  entry({ id: "agent:planner", type: "agent", name: "planner" }),
  entry({ id: "cloud:docs", type: "cloud", name: "cloud-docs" }),
  entry({ id: "skill:browse-only", type: "skill", name: "browse-only" }),
  entry({ id: "skill:unverified", type: "skill", name: "unverified", _verify: "claim not checked" }),
]

let ledger: ReturnType<typeof packageStoreFixture> | undefined
let userData = ""
afterEach(async () => { await ledger?.close(); ledger = undefined })
const record = async (_root: string, input: Parameters<typeof seedInstalledPackage>[0]) => seedInstalledPackage(input, userData)
function skillFile(name: string) {
  const pkg = installedPackages().find(pkg => pkg.entries.some(item => item.hostName === name && item.entry.kind === "skill"))!
  return join(pkg.root, pkg.entries.find(item => item.hostName === name)!.entry.sourcePath)
}

type Engine = {
  mcp: Record<string, { status: string; error?: string }>
  skills: Array<{ name: string; path: string }>
  agents: Array<Record<string, unknown>>
  commands: Array<{ name: string }>
  sessions: Record<string, { permissions?: unknown }>
  cloudDispatch?: "enabled" | "ask" | "disabled"
  /** main 推给 hub 的云能力就绪态(`#1897`;生产取 `cloudAccessState()`)。 */
  cloudAccess: "ready" | "recovering" | "logged-out"
}

function engineFetch(engine: Engine, seen: string[]): typeof fetch {
  return (async (input: RequestInfo | URL, init?: RequestInit) => {
    const request = new Request(input, init)
    const url = new URL(request.url)
    // `#1667`:OpenCode 2 的路由与形状 —— 列表是 `{ location, data }`,目录经 `location[directory]`(或 RPC 的目录头)。
    const directory = url.searchParams.get("location[directory]") ?? decodeURIComponent(request.headers.get("x-opencode-directory") ?? "")
    seen.push(`${url.pathname}@${directory}`)
    const located = (data: unknown) => Response.json({ location: { directory }, data })
    if (url.pathname === "/api/mcp") return located(Object.entries(engine.mcp).map(([name, status]) => ({ name, status })))
    if (url.pathname === "/api/skill") return located(engine.skills.map((skill) => ({ id: skill.name, content: "", ...skill })))
    if (url.pathname === "/api/agent") return located(engine.agents)
    if (url.pathname === "/api/command") return located(engine.commands)
    if (url.pathname.startsWith("/api/session/")) {
      const session = engine.sessions[url.pathname.slice("/api/session/".length)]
      return session ? Response.json({ data: { id: "x", ...session } }) : Response.json({ message: "not found" }, { status: 404 })
    }
    if (url.pathname === "/api/rpc/codepuppy.tool-policy/inventory")
      return Response.json({
        output: {
          version: 1,
          partition: { account: "anonymous", workspace: "prj_1" },
          user: { status: "absent" },
          managed: { status: "ok" },
          classRecords: [],
          services: engine.cloudDispatch
            ? [
                {
                  // `#1897`(ADR-055):原生插件工具,服务来源 codepuppy-cloud(ADR-041 修订段的铸造路径)
                  source: "plugin",
                  origin: "codepuppy-cloud",
                  class: "codepuppy-cloud",
                  authority: { kind: "not-asserted" },
                  tools: [
                    {
                      canonical: "plugin:codepuppy-cloud:cloud_dispatch",
                      identity: { source: "plugin", origin: "codepuppy-cloud", name: "cloud_dispatch" },
                      technicalId: "cloud_dispatch",
                      authority: { kind: "not-asserted" },
                      effective: { state: engine.cloudDispatch, action: "allow", reason: { kind: "default", class: "codepuppy-cloud" } },
                      newlyDiscovered: false,
                    },
                  ],
                },
              ]
            : [],
          invalid: { count: 0, entries: [] },
        },
      })
    return new Response("not found", { status: 404 })
  }) as typeof fetch
}

async function world(
  name: string,
  extra: { packages?: CatalogPackageViewV1[]; projectMcpState?: HubViewDeps["projectMcpState"]; hostCodeView?: HubViewDeps["hostCodeView"]; packageAuthorization?: HubViewDeps["packageAuthorization"] } = {},
) {
  userData = join(tmp, name, "user-data")
  ledger = packageStoreFixture(userData)
  const globalRoot = ledger.paths.engine
  const projectDir = join(tmp, name, "project")
  const workspace = join(tmp, name, "workspace")
  mkdirSync(globalRoot, { recursive: true })
  mkdirSync(join(projectDir, PROJECT_HIDDEN_DIR), { recursive: true })
  mkdirSync(workspace, { recursive: true })
  const elsewhere = join(tmp, name, "elsewhere", "twin")
  mkdirSync(elsewhere, { recursive: true })
  writeFileSync(join(elsewhere, "SKILL.md"), "---\nname: twin\n---\n")
  mkdirSync(join(globalRoot, "skills", "twin"), { recursive: true })

  await record(globalRoot, { id: "skill:writer", name: "writer", kind: "skill" })
  await record(globalRoot, { id: "skill:twin", name: "twin", kind: "skill" })
  await record(globalRoot, { id: "mcp:files", name: "files", kind: "mcp" })
  await record(globalRoot, { id: "mcp:off", name: "off", kind: "mcp", desiredState: "disabled" })
  await record(globalRoot, { id: "agent:planner", name: "planner", kind: "agent" })
  await record(globalRoot, { id: "cloud:docs", name: "cloud-docs", kind: "cloud" })

  const engine: Engine = {
    mcp: { files: { status: "connected" } },
    skills: [
      { name: "writer", path: skillFile("writer") },
      { name: "twin", path: join(elsewhere, "SKILL.md") },
    ],
    agents: [{ id: "planner", name: "planner", mode: "subagent", permissions: [] }],
    commands: [],
    sessions: {},
    cloudDispatch: "enabled",
    cloudAccess: "ready",
  }
  const seen: string[] = []
  const coordinator = createReloadCoordinator({ log: () => {}, onChange: () => {} })
  const operations = createActivePackageOperations()
  const deps: HubViewDeps = {
    resolveCatalog: async () => ({ entries: CATALOG, channel: "cache", version: "1.0.0", ...(extra.packages ? { packages: extra.packages } : {}) }),
    advisoryBlocked: () => new Set(),
    seedDir: null,
    globalRoot: () => globalRoot,
    projectEntry: (directory) =>
      directory === projectDir ? { ok: true, projectDir, root: join(projectDir, PROJECT_HIDDEN_DIR) } : { ok: false, reason: "not a project" },
    defaultDirectory: () => workspace,
    projectMcpState: extra.projectMcpState ?? (async () => "unverifiable"),
    mcpDependencyError: () => undefined,
    awaitServer: async () => ({ url: "http://127.0.0.1:39117", username: "opencode", password: "pw" }),
    operations,
    fetch: engineFetch(engine, seen),
    cloudAccess: () => engine.cloudAccess,
    timeoutMs: 30_000,
    ...(extra.hostCodeView ? { hostCodeView: extra.hostCodeView } : {}),
    ...(extra.packageAuthorization ? { packageAuthorization: extra.packageAuthorization } : {}),
  }
  return { globalRoot, projectDir, workspace, engine, seen, coordinator, operations, service: createHubViewService(deps) }
}

const row = (rows: HubViewRow[], id: string) => {
  const found = rows.filter((r) => r.id === id)
  if (found.length !== 1) throw new Error(`expected one row for ${id}, got ${found.length}`)
  return found[0]!
}

describe("hub-view 三档状态(§2.5)", () => {
  test("各种类按本目录即时核验:可用 / 待重载(带原因)/ 已安装(停用)/ 未安装", async () => {
    const w = await world("kinds")
    const view = await w.service.view(w.projectDir)
    expect(view.directory).toBe(w.projectDir)
    expect(row(view.rows, "skill:writer")).toMatchObject({ scope: "global", installed: true, enabled: true, state: "available" })
    // 同名但 location 不在 main 为它装的目录里 = 引擎加载的是另一个技能
    expect(row(view.rows, "skill:twin")).toMatchObject({
      state: "installed",
      stateReason: { code: "not-loaded", detail: "a different skill with this name is loaded" },
    })
    expect(row(view.rows, "mcp:files")).toMatchObject({ state: "available", authorization: "secret:FILES_TOKEN" })
    expect(row(view.rows, "mcp:off")).toMatchObject({ installed: true, enabled: false, state: "installed", stateReason: { code: "disabled" } })
    expect(row(view.rows, "agent:planner")).toMatchObject({ state: "available" })
    expect(row(view.rows, "cloud:docs")).toMatchObject({ state: "available", authorization: "platform-login" })
    expect(row(view.rows, "skill:browse-only")).toMatchObject({
      scope: null,
      installed: false,
      state: "not-installed",
      displayName: "browse-only display",
      description: "browse-only description",
    })
    // 不在可安装视图里的目录条目不出现(未核实声明)
    expect(view.rows.some((r) => r.id === "skill:unverified")).toBe(false)
    // 每一次引擎读都带着查询的目录
    expect(w.seen.length).toBeGreaterThan(0)
    expect(w.seen.every((line) => line.endsWith(`@${w.projectDir}`))).toBe(true)
  })

  // #1994 §2.2-A/C:核验没过 = 没拿到新证据,不是「本包正在执行操作」;在途重载(哪怕失败)也不让任何行转圈。
  test("#1994 未装上:核验细节原样;在途 / 失败的重载都不让任何行进入 reload-pending", async () => {
    const w = await world("reasons")
    w.engine.skills = []
    w.engine.mcp.files = { status: "failed" }
    let view = await w.service.view(w.projectDir)
    expect(row(view.rows, "skill:writer")).toMatchObject({ state: "installed", stateReason: { code: "not-loaded", detail: "skill not loaded" } })
    expect(row(view.rows, "mcp:files")).toMatchObject({ state: "installed", stateReason: { code: "not-loaded", detail: "MCP failed" } })

    const sent: CodePuppySidecarOutbound[] = []
    w.coordinator.attach((m) => void sent.push(m))
    const { generation } = w.coordinator.request({ origin: "ledger-commit", scope: "global", items: [{ id: "skill:writer", scope: "global" }], reason: "installed skill writer" })
    view = await w.service.view(w.projectDir)
    expect(row(view.rows, "skill:writer")).toMatchObject({ state: "installed", stateReason: { code: "not-loaded", detail: "skill not loaded" } })
    expect(row(view.rows, "mcp:files").state).toBe("installed")
    w.coordinator.receiveReport({ type: "codepuppy.reload.report", generation, scope: "global", outcome: "failed", directories: [], error: "dispose refused" })
    view = await w.service.view(w.projectDir)
    expect(view.rows.some((r) => r.state === "reload-pending")).toBe(false)
    // 核验通过就是可用
    w.engine.skills = [{ name: "writer", path: skillFile("writer") }]
    view = await w.service.view(w.projectDir)
    expect(row(view.rows, "skill:writer").state).toBe("available")
  })

  // #1994 §2.2-A–E:只有本包自己受理中的操作才转圈;旁观包在别的包操作、在途重载、核验超时时都保持静态。
  test("#1994 只有本包自己的操作让它进入 reload-pending;投影里旁观包 operation 恒为 idle", async () => {
    const w = await world("bystander")
    w.engine.mcp.files = { status: "failed" }
    w.coordinator.request({ origin: "ledger-commit", scope: "global", items: [{ id: "agent:planner", scope: "global" }], reason: "another package" })
    const files = installedPackages().find((pkg) => pkg.entries.some((item) => item.hostName === "files"))!.manifest.id
    let release!: () => void
    const running = w.operations.run({ targetKey: files, scopeKey: "" }, "reconnecting", () => new Promise<void>((resolve) => { release = resolve }))
    await new Promise((resolve) => setTimeout(resolve, 0))
    let view = await w.service.view(w.projectDir)
    expect(row(view.rows, "mcp:files")).toMatchObject({ state: "reload-pending", stateReason: { code: "reload-waiting", detail: "reconnecting" } })
    expect(view.rows.filter((r) => r.id !== "mcp:files" && r.state === "reload-pending")).toEqual([])
    const projection = await w.service.status({ directory: w.projectDir })
    expect(projection.find((p) => p.packageId === files)?.operation.kind).toBe("reconnecting")
    expect(projection.filter((p) => p.packageId !== files).map((p) => p.operation.kind)).toEqual(projection.filter((p) => p.packageId !== files).map(() => "idle"))
    release()
    await running
    view = await w.service.view(w.projectDir)
    expect(row(view.rows, "mcp:files")).toMatchObject({ state: "installed", stateReason: { code: "not-loaded", detail: "MCP failed" } })
    expect((await w.service.status({ directory: w.projectDir })).every((p) => p.operation.kind === "idle")).toBe(true)
  })

  test("#1994 status:连接器连上 = 已启用;断连 = 工具未连接 + 重连;读不到引擎 = 沿用上次观测并标 unavailable", async () => {
    const w = await world("projection")
    const files = installedPackages().find((pkg) => pkg.entries.some((item) => item.hostName === "files"))!.manifest.id
    const of = async () => (await w.service.status({ directory: w.projectDir })).find((p) => p.packageId === files)!
    expect(await of()).toMatchObject({ installed: true, enabled: true, observation: "current", display: { state: "enabled", actions: ["reconnect", "details"] }, readiness: { connection: { kind: "connected" } } })
    w.engine.mcp.files = { status: "failed", error: "boom" }
    expect(await of()).toMatchObject({ display: { state: "error", actions: ["reconnect", "details"] }, readiness: { connection: { kind: "disconnected", error: "boom" } } })
    w.engine.mcp.files = { status: "connected" }
    await of()
    const down = createHubViewService({ ...({} as HubViewDeps), resolveCatalog: async () => null, advisoryBlocked: () => new Set(), seedDir: null, globalRoot: () => w.globalRoot, projectEntry: () => ({ ok: false, reason: "no" }), defaultDirectory: () => w.workspace, projectMcpState: async () => "unverifiable", mcpDependencyError: () => undefined, awaitServer: async () => ({ url: "http://127.0.0.1:39117", username: "opencode", password: "pw" }), fetch: (async () => new Response("boom", { status: 500 })) as unknown as typeof fetch, timeoutMs: 500 })
    const cold = (await down.status()).find((p) => p.packageId === files)!
    expect(cold).toMatchObject({ observation: "unavailable", operation: { kind: "idle" }, display: { state: "connecting" } })
    expect((await w.service.status({ kind: "agent", directory: w.projectDir })).every((p) => p.components.some((c) => c.kind === "agent"))).toBe(true)
  })

  // #2000:原因不在路上丢 —— 服务要求登录 = 待授权(工具连接等授权后);Git 连接器开在非 Git 文件夹 = 不适用(不是故障,没有重连)。
  test("#2000 status carries the reason: a live needs_auth is needs_auth with no tool connection yet; workspace_not_git is inapplicable", async () => {
    const w = await world("reasons")
    const files = installedPackages().find((pkg) => pkg.entries.some((item) => item.hostName === "files"))!.manifest.id
    const of = async () => (await w.service.status({ directory: w.projectDir })).find((p) => p.packageId === files)!
    w.engine.mcp.files = { status: "needs_auth", error: "MCP server \"files\" needs authorization" }
    expect(await of()).toMatchObject({ display: { state: "needs_auth", actions: ["authorize"] }, readiness: { auth: { kind: "needs_auth" }, connection: { kind: "not_applicable" } } })
    w.engine.mcp.files = { status: "failed", error: "[codepuppy:workspace_not_git] workspace" }
    expect(await of()).toMatchObject({ display: { state: "inapplicable", actions: ["details"] }, readiness: { connection: { kind: "inapplicable", reason: "not_git_repo" } } })
    w.engine.mcp.files = { status: "failed", error: "[codepuppy:spawn_failed] workspace" }
    expect((await of()).display.state).toBe("error")
  })

  // U-27: 「需要登录」 only when it really is — the service answers that it needs an account (`needs_auth`), or the package declares
  // the account required and nobody signed in. An account the service only offers, unused, leaves a connected connector 已启用.
  test("U-27 an account the service only offers is not 需要登录; a required one or a service that asks for one is", async () => {
    let account = { required: false, authenticated: false, status: "connected" }
    let componentId = ""
    const w = await world("account", { packageAuthorization: async (packageId) => ({ ok: true, packageId, items: [{ kind: "mcp-oauth", componentId, prerequisiteId: "login", serviceName: "files", label: "files", ...account }] }) })
    const files = installedPackages().find((pkg) => pkg.entries.some((item) => item.hostName === "files"))!.manifest.id
    const of = async () => (await w.service.status({ directory: w.projectDir })).find((p) => p.packageId === files)!
    componentId = (await of()).components[0]!.componentId
    expect(await of()).toMatchObject({ display: { state: "enabled" }, readiness: { auth: { kind: "not_required" }, connection: { kind: "connected" } } })
    w.engine.mcp.files = { status: "needs_auth", error: "MCP server \"files\" needs authorization" }
    account = { ...account, status: "needs_auth" }
    expect(await of()).toMatchObject({ display: { state: "needs_auth", actions: ["authorize"] }, readiness: { auth: { kind: "needs_auth" } } })
    w.engine.mcp.files = { status: "connected" }
    account = { required: true, authenticated: false, status: "connected" }
    expect(await of()).toMatchObject({ display: { state: "needs_auth", actions: ["authorize"] }, readiness: { auth: { kind: "needs_auth" } } })
    account = { required: true, authenticated: true, status: "connected" }
    expect(await of()).toMatchObject({ display: { state: "enabled" }, readiness: { auth: { kind: "authenticated" } } })
  })

  // Integration layer: projection uses scoped authorization; an optional credential never blocks readiness.
  test("optional connector credentials do not block readiness and authorization reads carry the package scope", async () => {
    let optional = true
    let componentId = ""
    const scopes: string[] = []
    const w = await world("optional-key", { packageAuthorization: async (packageId, scopeKey) => {
      scopes.push(scopeKey)
      return { ok: true, packageId, items: [{ kind: "secret", componentId, prerequisiteId: "optional-token", serviceName: "files", label: "访问令牌", optional, saved: false }] }
    } })
    const files = installedPackages().find(pkg => pkg.entries.some(item => item.hostName === "files"))!.manifest.id
    const of = async () => (await w.service.status({ directory: w.projectDir })).find(item => item.packageId === files)!
    componentId = (await of()).components[0]!.componentId
    expect(await of()).toMatchObject({ display: { state: "enabled" }, readiness: { auth: { kind: "not_required" } } })
    optional = false
    expect(await of()).toMatchObject({ display: { state: "needs_config" }, readiness: { auth: { kind: "needs_api_key", missingKeys: [{ id: "optional-token" }] } } })
    expect(scopes.length).toBeGreaterThan(0)
    expect(scopes.every(scope => scope === "")).toBe(true)
  })

  // U-27: a connector that needs a key installs the same way from any source — on and shown 待配置 with 「连接」 until the key is
  // saved. A catalog install used to land 已停用, so the user had to turn the switch on as well before 「连接」 appeared.
  test("U-27 a catalog package that needs a key installs on and shows 待配置 until the key is saved", async () => {
    const { catalogFixture, catalogWithPackages, producerArchive } = await import("../../test-fixtures/catalog-v2/fixture")
    const { prepareCatalogPackage, commitCatalogPackage } = await import("./packages-store/catalog")
    const { readPackageAuthorizationV1 } = await import("./package-admission")
    const { savePackageConfiguration } = await import("./packages-store/configuration")
    const manifest = catalogFixture().usable.find((item) => item.manifest.id === "package:github")!.manifest
    expect(manifest.secrets.length).toBeGreaterThan(0)
    let globalRoot = ""
    const w = await world("needs-key", { packageAuthorization: (packageId) => readPackageAuthorizationV1(packageId, { root: () => globalRoot, userDataPath: userData, loadVerifiedCatalog: async () => ({ source: "none" }), advisoryGate: () => ({ allowed: true }) } as never) })
    globalRoot = w.globalRoot
    const prepared = await prepareCatalogPackage({ catalog: catalogWithPackages(manifest), packageId: manifest.id, fetchAsset: producerArchive })
    expect(await commitCatalogPackage(userData, prepared, "global", "manual")).toMatchObject({ enabled: true })
    const status = async () => (await w.service.status({ directory: w.projectDir })).find((p) => p.packageId === manifest.id)!
    expect(await status()).toMatchObject({ enabled: true, display: { state: "needs_config", actions: ["configure", "get_api_key"] } })
    expect(installedPackages().find((pkg) => pkg.manifest.id === manifest.id)!.entries.every((item) => item.enabled)).toBe(true)
    await savePackageConfiguration(userData, { packageId: manifest.id, scope: "global", secrets: Object.fromEntries(manifest.secrets.map((need) => [need.id, "test-value"])) })
    expect(await status()).toMatchObject({ enabled: true, readiness: { auth: { kind: "not_required" } } })
    expect((await status()).display.state).not.toBe("needs_config")
  })

  test("#2000 a single-connector package is projected under its own display name, never the internal host name", async () => {
    const w = await world("names")
    await record(w.globalRoot, { id: "mcp:blender-bridg-a91fcb0990", name: "blender-bridg-a91fcb0990", kind: "mcp", presentation: { displayName: "Blender Bridge" } as never })
    const blender = (await w.service.status({ directory: w.projectDir })).find((p) => p.packageId === "mcp:blender-bridg-a91fcb0990")
    expect(blender?.displayName).toBe("Blender Bridge")
  })

  // #1994 R1 #2:包账本的图不含 opencode-plugin 节点;运行代码组件按 packageId + scopeKey 从 host-code 运行视图接回同一个包。
  test("#1994 host-code:熔断 ⇒ startup_isolated;确定性拒绝 ⇒ error;换代 pending ⇒ 沿用上次稳态并标 unavailable", async () => {
    let runtime: HostCodeRuntimeView | undefined
    const w = await world("host-code", { hostCodeView: () => (runtime ? [runtime] : []) })
    const files = installedPackages().find((pkg) => pkg.entries.some((item) => item.hostName === "files"))!.manifest.id
    const of = async () => (await w.service.status({ directory: w.projectDir })).find((p) => p.packageId === files)!
    expect((await of()).components.some((c) => c.kind === "opencode-plugin")).toBe(false)
    // R1 #9:连接器组件带上它的服务名,问题提醒据此认出归属(不另读已装列表)。
    expect((await of()).components.find((c) => c.kind === "mcp")?.name).toBe("files")
    expect(["package", "native"]).toContain((await of()).surface!)
    const base = { packageId: files, scopeKey: "", name: "files", sourceLabel: "x", revisionLabel: "1" }
    runtime = { ...base, state: "normal" }
    expect(await of()).toMatchObject({ observation: "current", display: { state: "enabled" } })
    expect((await of()).components.find((c) => c.kind === "opencode-plugin")).toMatchObject({ componentId: `${files}#host-code`, loaded: "loaded" })
    runtime = { ...base, state: "pending", reason: "runtime-unavailable" }
    expect(await of()).toMatchObject({ observation: "unavailable", operation: { kind: "idle" }, display: { state: "enabled" } })
    runtime = { ...base, state: "quarantined", reason: "quarantined", tripReason: "load-failed" }
    expect(await of()).toMatchObject({ observation: "current", display: { state: "startup_isolated", actions: ["details", "retry"] } })
    runtime = { ...base, state: "pending", reason: "policy-denied" }
    expect(await of()).toMatchObject({ observation: "current", display: { state: "error" } })
    expect((await w.service.status({ kind: "opencode-plugin", directory: w.projectDir })).map((p) => p.packageId)).toEqual([files])
    runtime = { ...base, scopeKey: "other-project", state: "quarantined", tripReason: "load-failed" }
    expect((await of()).components.some((c) => c.kind === "opencode-plugin")).toBe(false)
  })

  test("#1658 AC3: 云连接、工具清单、权限策略分别给出原因码;状态最高 installed,不取在途重载的原因", async () => {
    const w = await world("cloud")
    w.coordinator.request({ scope: "global", items: [], reason: "x" })
    w.engine.cloudDispatch = "ask"
    expect(row((await w.service.view(w.projectDir)).rows, "cloud:docs")).toMatchObject({
      installed: true,
      enabled: true,
      state: "installed",
      stateReason: { code: "cloud-policy", detail: "cloud_dispatch is ask by tool policy" },
    })
    w.engine.cloudDispatch = undefined
    expect(row((await w.service.view(w.projectDir)).rows, "cloud:docs")).toMatchObject({
      state: "installed",
      stateReason: { code: "cloud-tools", detail: "cloud_dispatch is not in this directory's tool list" },
    })
    w.engine.cloudDispatch = "enabled"
    // `#1897` D-12:云连接的判据是 main 的云能力就绪态(原判据是云 MCP connected,随云 MCP 退役)
    w.engine.cloudAccess = "recovering"
    expect(row((await w.service.view(w.projectDir)).rows, "cloud:docs")).toMatchObject({
      state: "installed",
      stateReason: { code: "cloud-connection", detail: "cloud access is recovering" },
    })
    w.engine.cloudAccess = "ready"
    expect(row((await w.service.view(w.projectDir)).rows, "cloud:docs").state).toBe("available")
    expect(CLOUD_NATIVE_TOOLS).toContain(CLOUD_DISPATCH_TOOL)
  })

  // `#1531`(#1529 审计 Minor ①②):重载修不好的不给重载 —— MCP 要授权(原状态词透传)、没有核验判据的种类(存量 plugin)
  // 落 installed + 原因,即使有在途重载也不说「等重载」(那会让定制中心出一个只会打断会话的「现在重载」)。
  test("要授权的 MCP / 没有核验判据的种类 ⇒ installed + not-loaded 原因,不取在途重载的原因", async () => {
    const w = await world("not-reloadable")
    w.coordinator.request({ scope: "global", items: [], reason: "x" })
    // `#1667`:2.x 的 `Mcp.Status` 只有五种,要授权只剩 needs_auth(v1 的 needs_client_registration 不存在了)。
    for (const status of ["needs_auth"]) {
      w.engine.mcp.files = { status, error: "login required" }
      expect(row((await w.service.view(w.projectDir)).rows, "mcp:files")).toMatchObject({
        installed: true,
        enabled: true,
        state: "installed",
        stateReason: { code: "not-loaded", detail: `MCP ${status}` },
      })
    }
    // #1994:普通失败同样只是核验细节,不取在途重载的原因、不转圈
    w.engine.mcp.files = { status: "failed" }
    expect(row((await w.service.view(w.projectDir)).rows, "mcp:files")).toMatchObject({ state: "installed", stateReason: { code: "not-loaded", detail: "MCP failed" } })

  })

  // `#1563`:引擎在后台启动 MCP 时报 pending。它是准备中,不是失败 —— 落 installed、不出重载入口、不取在途重载
  // 的原因(重载修不好「还没连上」)。对照:failed 仍是待重载。`#1667`:2.x 的 pending 不带上一次失败(`Mcp.Status`
  // 的 pending 只有 status),引擎给什么细节就显示什么 —— 多余的字段不再拼进原因。
  test("#1563:pending 的 MCP / 云条目 ⇒ installed(准备中),不出重载入口", async () => {
    const w = await world("pending")
    w.coordinator.request({ scope: "global", items: [], reason: "x" })
    w.engine.mcp.files = { status: "pending" }
    expect(row((await w.service.view(w.projectDir)).rows, "mcp:files")).toMatchObject({
      installed: true,
      enabled: true,
      state: "installed",
      stateReason: { code: "not-loaded", detail: "MCP pending" },
    })
    w.engine.mcp.files = { status: "pending", error: "fetch failed: connect ECONNREFUSED 127.0.0.1:443" }
    expect(row((await w.service.view(w.projectDir)).rows, "mcp:files").stateReason).toEqual({ code: "not-loaded", detail: "MCP pending" })
    // `#1897`:云条目的「准备中」= main 的云能力就绪态在恢复中(原判据是云 MCP pending,随云 MCP 退役);有在途重载也不出重载入口。
    w.engine.cloudDispatch = "enabled"
    w.engine.cloudAccess = "recovering"
    expect(row((await w.service.view(w.projectDir)).rows, "cloud:docs")).toMatchObject({
      state: "installed",
      stateReason: { code: "cloud-connection", detail: "cloud access is recovering" },
    })
    w.engine.mcp.files = { status: "failed" }
    expect(row((await w.service.view(w.projectDir)).rows, "mcp:files")).toMatchObject({ state: "installed", stateReason: { code: "not-loaded", detail: "MCP failed" } })
  })

  // 审计 F2:项目范围的 MCP 走既有 D-scoped 判据(projectMcpState)。引擎报 pending 时判据给的是独立的 pending,
  // 不能落成「待重载 + 现在重载」(重载修不好「还没连上」);对照:shadowed 仍是待重载。
  test("#1563:项目范围的 MCP 判据为 pending ⇒ installed(准备中),不出重载入口", async () => {
    let state = "pending"
    const w = await world("project-pending", { projectMcpState: async () => state })
    const identity = projectScopeIdentity(w.projectDir)
    if (!identity.ok) throw new Error(identity.reason)
    await record(join(w.projectDir, PROJECT_HIDDEN_DIR), { id: "mcp:proj", name: "proj", kind: "mcp", origin: "created", scope: { project: w.projectDir } })
    w.coordinator.request({ scope: "project", items: [], reason: "x" })
    expect(row((await w.service.view(w.projectDir)).rows, "mcp:proj")).toMatchObject({
      scope: "project",
      state: "installed",
      stateReason: { code: "not-loaded", detail: "project MCP pending" },
    })
    state = "shadowed"
    expect(row((await w.service.view(w.projectDir)).rows, "mcp:proj")).toMatchObject({ state: "installed", stateReason: { code: "not-loaded", detail: "project MCP shadowed" } })
  })

  test("#1533:真实 cloud@1 载荷的预留说明进包行与云组件行;旧云条目缺席 priceNote", async () => {
    // 来源:2ddd2fb0cfb79d6af64fcb91569c27202c579772 的
    // docs/verification/2026-10-15-req235-cloud-package-evidence/results/html-preview.json → payloads["cloud:html"]。
    const captured = await Bun.file(join(import.meta.dir, "fixtures/hub-cloud-payload.json")).json() as { behavior: CloudBehaviorV1 }
    const pkg: CatalogPackageViewV1 = {
      catalogId: "package:cloud-html",
      verdict: "compatible",
      action: { kind: "install", enabled: true, reasonCode: "package-compatible" },
      components: [{ componentId: "cloud:html", role: "root", required: true, included: true, skipReasonCode: null }],
      prerequisites: { status: "ready", items: [] },
      presentation: { displayName: "云端网页生成", description: "描述页面内容与样式，云端生成可下载的 HTML 网页。", version: "1.0.0" },
      cloud: captured.behavior,
    }
    const w = await world("prices", { packages: [pkg] })
    await record(w.globalRoot, { id: "cloud:html", kind: "cloud", name: "html" })
    for (const view of [await w.service.view(w.projectDir), await w.service.viewForAgent({ directory: w.projectDir })]) {
      for (const id of ["package:cloud-html", "cloud:html"])
        expect(row(view.rows, id).priceNote).toBe("按实际用量结算;失败时已产生的费用仍会结算。")
      expect(row(view.rows, "cloud:docs")).not.toHaveProperty("priceNote")
    }
  })

  // 审计 R1 Major 2:签名包(catalog.packages,main 评估过的 CatalogPackageViewV1)也是「客户端可安装的条目」——
  // agent 的视图里必须有它(否则 codepuppy_hub_install 对 package:* 答 unknown entry);装上之后按它的组件行定档。
  test("签名包进视图:可安装 ⇒ not-installed 包行(带前置条件名);装上 ⇒ 按组件行定档(全可用 = available,缺加载 = 待重载 + 组件原因)", async () => {
    const pkg: CatalogPackageViewV1 = {
      catalogId: "package:kit",
      verdict: "compatible",
      action: { kind: "install", enabled: true, reasonCode: "package-compatible" },
      components: [{ componentId: "skill:kit-skill", role: "root", required: true, included: true, skipReasonCode: null }],
      prerequisites: { status: "required-action", items: [{ prerequisiteId: "skill:kit-skill#KIT_TOKEN", label: "Kit token", required: true }] },
      presentation: { displayName: "Kit", description: "a kit", version: "1.0.0" },
    }
    const blocked: CatalogPackageViewV1 = { ...pkg, catalogId: "package:blocked", verdict: "blocked", action: { kind: "none", enabled: false, reasonCode: "package-invalid" } }
    const w = await world("packages", { packages: [pkg, blocked] })
    const before = await w.service.viewForAgent({ directory: w.projectDir })
    expect(row(before.rows, "package:kit")).toMatchObject({
      scope: null,
      kind: "package",
      displayName: "Kit",
      description: "a kit",
      installed: false,
      state: "not-installed",
      authorization: "secret:skill:kit-skill#KIT_TOKEN",
    })
    expect(before.rows.some((r) => r.id === "package:blocked")).toBe(false)

    await record(w.globalRoot, { id: "package:kit", name: "kit-skill", kind: "skill", origin: "catalog" })
    const kitDir = skillFile("kit-skill").slice(0, -"/SKILL.md".length)
    expect(row((await w.service.viewForAgent({ directory: w.projectDir })).rows, "package:kit")).toMatchObject({
      scope: "global",
      kind: "package",
      installed: true,
      enabled: true,
      state: "installed",
      stateReason: { code: "not-loaded", detail: "skill kit-skill: skill not loaded" },
    })
    w.engine.skills.push({ name: "kit-skill", path: join(kitDir, "SKILL.md") })
    const after = await w.service.view(w.projectDir)
    expect(row(after.rows, "package:kit")).toMatchObject({ scope: "global", installed: true, state: "available" })
    // 定制中心那一侧读的是同一档(I4)
    expect(row((await w.service.viewForAgent({ directory: w.projectDir })).rows, "package:kit").state).toBe("available")
    const scope = packageScope({ project: w.globalRoot })
    await ledger!.store.mutate("set-state", async () => {}, db => {
      const pkg = db.prepare("SELECT pkg FROM packages WHERE package_id = ?").get("package:kit")!
      db.prepare("UPDATE packages SET scope = ?, scope_key = ?, project_path = ? WHERE pkg = ?").run(scope.scope, scope.scopeKey, scope.projectPath, pkg.pkg!)
      db.prepare("UPDATE components SET scope = ?, scope_key = ? WHERE pkg = ?").run(scope.scope, scope.scopeKey, pkg.pkg!)
      return { value: undefined, afterCommit: packageAfterCommit(scope) }
    })
    const outside = await w.service.view(w.projectDir)
    expect(row(outside.rows, "package:kit").state).toBe("installed")
    expect(outside.rows.some(row => row.id === "skill:kit-skill")).toBe(false)
    expect(installedPackages().find(pkg => pkg.manifest.id === "package:kit")!.entries[0]!.enabled).toBe(true)
  })

  test("a linked package whose printed directory is gone names the missing source; nothing is removed", async () => {
    const w = await world("linked-missing")
    const printed = join(tmp, "linked-missing", "xcode-output")
    mkdirSync(join(printed, "skills"), { recursive: true })
    await record(w.globalRoot, { id: "claude:xcode", name: "xcode", kind: "skill" })
    const existing = installedPackages().find(pkg => pkg.manifest.id === "claude:xcode")!.manifest
    const { tree, treeDigest, ...base } = existing.materialization === "copy" ? existing : (() => { throw Error("copy fixture required") })()
    await installPackage(ledger!.store, userData, { manifest: { ...base, provider: "claude-code", source: { kind: "marketplace", locator: printed, ecosystem: "claude", entryName: "xcode" }, ownership: { ...base.ownership, authored: "fixture" }, materialization: "link", link: { bindingId: `sha256:${"e".repeat(64)}`, topLevel: [{ kind: "directory", path: "skills", mode: 0o755 }] } }, scope: "global", linkRoot: printed, installMetadata: { linkView: [{ kind: "symlink", path: "skills", target: join(printed, "skills") }] }, readFile: async () => { throw Error("link never reads bytes") } })
    rmSync(join(printed, "skills"), { recursive: true })
    expect(row((await w.service.view(w.projectDir)).rows, "claude:xcode")).toMatchObject({
      installed: true, state: "installed", stateReason: { code: "not-loaded", detail: "Linked plugin source is missing: " + join(printed, "skills") },
    })
  })

  test("引擎读不出 ⇒ 不标可用(核不了 = 已安装 + 原因,不转圈),停用条目照旧只看账本", async () => {
    const w = await world("engine-down")
    const service = createHubViewService({
      resolveCatalog: async () => ({ entries: CATALOG, channel: "cache", version: "1.0.0" }),
      advisoryBlocked: () => new Set(),
      seedDir: null,
      globalRoot: () => w.globalRoot,
      projectEntry: () => ({ ok: false, reason: "no" }),
      defaultDirectory: () => w.workspace,
      projectMcpState: async () => "unverifiable",
      mcpDependencyError: () => undefined,
      awaitServer: async () => ({ url: "http://127.0.0.1:39117", username: "opencode", password: "pw" }),
      fetch: (async () => new Response("boom", { status: 500 })) as unknown as typeof fetch,
      timeoutMs: 30_000,
    })
    const view = await service.view()
    expect(view.directory).toBe(w.workspace)
    for (const id of ["skill:writer", "mcp:files", "agent:planner"])
      expect(row(view.rows, id)).toMatchObject({ state: "installed", stateReason: { code: "not-loaded" } })
    expect(row(view.rows, "cloud:docs")).toMatchObject({ state: "installed", stateReason: { code: "cloud-connection" } })
    expect(row(view.rows, "mcp:off").state).toBe("installed")
  })
})

describe("I4:定制中心与 agent 读同一档,会话只进 agentNote", () => {
  test("同一夹具两侧逐行同档同原因;agent 侧多出的只有技能行的 agentNote", async () => {
    const w = await world("i4")
    w.engine.skills = [{ name: "writer", path: skillFile("writer") }]
    w.engine.agents = [
      { id: "planner", name: "planner", mode: "subagent", permissions: [] },
      { id: "build", name: "build", mode: "primary", permissions: [{ action: "*", resource: "*", effect: "allow" }] },
    ]
    w.engine.sessions = { ses_1: { permissions: [{ action: "skill", resource: "writ*", effect: "deny" }] } }
    const hub = await w.service.view(w.projectDir)
    const agent = await w.service.viewForAgent({ directory: w.projectDir, sessionID: "ses_1", agent: "build" })
    const strip = (rows: HubViewRow[]) => rows.map(({ agentNote: _note, ...rest }) => rest)
    expect(strip(agent.rows)).toEqual(strip(hub.rows))
    expect(hub.rows.every((r) => r.agentNote === undefined)).toBe(true)
    // 会话规则拒绝 writer:状态词不变(仍 available),只多一条 agentNote
    expect(row(agent.rows, "skill:writer")).toMatchObject({ state: "available", agentNote: AGENT_NOTE_DENIED })
    // twin 没被拒:无 agentNote;非技能行永远没有
    expect(row(agent.rows, "skill:twin").agentNote).toBeUndefined()
    expect(row(agent.rows, "mcp:files").agentNote).toBeUndefined()
  })

  test("缺会话输入 / 会话读不出 / agent 不在:技能行 agentNote = 本会话权限未核验,状态词不变", async () => {
    const w = await world("i4-missing")
    const hub = await w.service.view(w.projectDir)
    for (const request of [
      { directory: w.projectDir },
      { directory: w.projectDir, sessionID: "ses_missing", agent: "planner" },
      { directory: w.projectDir, sessionID: "ses_1", agent: "nobody" },
    ]) {
      w.engine.sessions = { ses_1: {} }
      const agent = await w.service.viewForAgent(request)
      expect(row(agent.rows, "skill:writer")).toMatchObject({ state: row(hub.rows, "skill:writer").state, agentNote: AGENT_NOTE_UNVERIFIED })
    }
  })

  test("query 只过滤行,不改任何一行的档", async () => {
    const w = await world("query")
    const all = await w.service.view(w.projectDir)
    const filtered = await w.service.viewForAgent({ directory: w.projectDir, query: "FILES" })
    expect(filtered.rows.map((r) => r.id)).toEqual(["mcp:files"])
    expect(row(filtered.rows, "mcp:files").state).toBe(row(all.rows, "mcp:files").state)
  })

  test("技能权限求值与引擎同规则:扁平拼接 + findLast,通用 * 规则参与;wildcard 与上游 match 逐例一致", () => {
    expect(skillActionFor("writer", [{ action: "*", resource: "*", effect: "allow" }], [])).toBe("allow")
    expect(skillActionFor("writer", [{ action: "*", resource: "*", effect: "deny" }], [{ action: "skill", resource: "writer", effect: "allow" }])).toBe("allow")
    expect(skillActionFor("writer", [{ action: "skill", resource: "writer", effect: "allow" }], [{ action: "*", resource: "*", effect: "deny" }])).toBe("deny")
    expect(skillActionFor("writer", [], [])).toBe("ask")
    const cases: Array<[string, string]> = [
      ["skill", "*"], ["skill", "skill"], ["skill", "sk?ll"], ["skill", "skills"], ["writer", "wr*"], ["a.b", "a.b"], ["axb", "a.b"],
      ["ls -la", "ls *"], ["ls", "ls *"], ["a\\b", "a/b"], ["(x)", "(x)"], ["x+y", "x+y"], ["line\nbreak", "line*"], ["", "*"], ["$HOME", "$HOME"],
    ]
    for (const [input, pattern] of cases) expect(wildcardMatch(input, pattern)).toBe(Wildcard.match(input, pattern))
  })
})

describe("A3 main alone owns install stages", () => {
 const ID="req_abcdef12"
 test("submitted settles once; late errors cannot replace the result",()=>{
  const stages=createHubRequestStages({log:()=>{}})
  expect(stages.submit(ID,"candidate-1")).toBe("created")
  expect(stages.submit(ID,"candidate-1")).toBe("existing")
  expect(stages.submit(ID,"candidate-2")).toBe("conflict")
  expect(stages.get(ID)).toEqual({requestId:ID,stage:"submitted"})
  const outcome={ok:true as const,packageId:"claude:writer",displayName:"writer",source:{kind:"catalog" as const},installed:[],notRunning:[]}
  stages.settleInstall(ID,outcome)
  expect(stages.get(ID)).toEqual({requestId:ID,stage:"committed",packageId:outcome.packageId,displayName:"writer",outcome})
  stages.settleInstall(ID,{ok:false,code:"transaction-failed",detail:"late"})
  expect(stages.get(ID)?.stage).toBe("committed")
 })
 test("unadmitted records cannot settle; returned data cannot mutate main",()=>{
  const stages=createHubRequestStages({log:()=>{}})
  const outcome={ok:false as const,code:"source-changed" as const,detail:"search again"}
  stages.settleInstall(ID,outcome)
  expect(stages.get(ID)).toBeNull()
  expect(stages.submit("bad id","x")).toBe("conflict")
  stages.submit(ID,"x");stages.settleInstall(ID,outcome)
  const record=stages.get(ID)!
  record.stage="committed"
  expect(stages.get(ID)).toEqual({requestId:ID,stage:"failed",outcome})
  expect("record" in stages).toBe(false)
 })
 test("existing 256-record capacity evicts only memory, never repeats installation",()=>{
  const stages=createHubRequestStages({log:()=>{}})
  for(let index=0;index<257;index++) stages.submit("request_"+index,"source_"+index)
  expect(stages.get("request_0")).toBeNull()
  expect(stages.get("request_256")).toMatchObject({stage:"submitted"})
 })
})

describe("#1994 AC-01:agent 的状态 / 诊断 / 安装主题经同一投影", () => {
  test("status replies with the projection summary; diagnostics and install-subject answer from main's deps; a host without them says unavailable", async () => {
    const w = await world("status-host")
    const deps = { installName: () => undefined, packageAuthorization: async () => ({ ok: false as const, reason: "not installed" }), view: w.service, requests: createHubRequestStages({ log: () => {} }), searchSources: async () => ({ searchId: "search", query: "", sources: [], candidates: [] }), install: async () => ({ ok: false as const, code: "unknown-id" as const, detail: "unknown" }), reloads: w.coordinator, log: () => {} }
    const posted: CodePuppySidecarOutbound[] = []
    const post = (m: CodePuppySidecarOutbound) => void posted.push(m)
    const bare = createCodePuppySidecarHost(deps)
    bare.receive({ type: "codepuppy.hub.install-subject.request", id: 1, ref: "package:x" }, post)
    expect(posted.pop()).toEqual({ type: "codepuppy.hub.install-subject.reply", id: 1, ok: false, code: "unavailable" })
    bare.receive({ type: "codepuppy.hub.diagnostics.request", id: 2 }, post)
    expect(posted.pop()).toEqual({ type: "codepuppy.hub.diagnostics.reply", id: 2, error: "unavailable" })
    const host = createCodePuppySidecarHost({ ...deps,
      installSubject: async (ref, call) => (ref === "package:x" && call.scope === "this-project" && call.directory === "/work/a" && call.connector?.loopbackPorts?.[0] === 7000 ? { ok: true as const, subject: { name: "X", source: "catalog" as const }, referenceDigest: "sha256:" + "b".repeat(64) } : { ok: false as const, code: "unknown_entry" as const }),
      diagnostics: async (directory?: string) =>
        buildDiagnosticsReport({ version: "0.3.3", channel: "prod", os: "darwin", extensions: await w.service.status({ directory }), diagnostics: [{ at: 1, event: "secret-mask.failed" as const, phase: "read", errorCode: "EIO", sourceKind: "shell-capture", outcome: "call-hidden" }] }),
    })
    // #2000: main plans the call the card shows — where it installs and what it declares go with the ref.
    host.receive({ type: "codepuppy.hub.install-subject.request", id: 3, ref: "package:x", scope: "this-project", directory: "/work/a", connector: { loopbackPorts: [7000] } }, post)
    await new Promise((resolve) => setTimeout(resolve, 20))
    expect(posted.pop()).toMatchObject({ id: 3, ok: true, subject: { name: "X", source: "catalog" } })
    host.receive({ type: "codepuppy.hub.diagnostics.request", id: 4, directory: w.projectDir }, post)
    await new Promise((resolve) => setTimeout(resolve, 200))
    const diagnostics = posted.pop()
    if (!diagnostics || diagnostics.type !== "codepuppy.hub.diagnostics.reply" || !("report" in diagnostics)) throw new Error(`expected diagnostics report, got ${JSON.stringify(diagnostics)}`)
    expect(diagnostics.report).toMatchObject({ version: "0.3.3", channel: "prod", os: "darwin", diagnostics: [{ errorCode: "EIO" }] })
    expect(diagnostics.report.extensions.length).toBeGreaterThan(0)
    host.receive({ type: "codepuppy.hub.status.request", id: 5, directory: w.projectDir }, post)
    await new Promise((resolve) => setTimeout(resolve, 200))
    const reply = posted.pop()
    if (!reply || reply.type !== "codepuppy.hub.status.reply" || !("items" in reply)) throw new Error(`expected status reply, got ${JSON.stringify(reply)}`)
    expect(reply.items.every((item) => typeof item.state === "string" && item.operation === "idle")).toBe(true)
  })
})

// #1994 R1 #10:诊断报告按白名单重建 —— 错误正文、账户名、shell 路径都不进报告;不合白名单整份失败。
test("#1994 diagnostics report keeps only allowlisted fields", () => {
  const projection = {
    v: 1 as const, packageId: "package:files", scopeKey: "", revision: 1, observedAt: 0, installed: true, enabled: true, operation: { kind: "idle" as const },
    readiness: { auth: { kind: "authenticated" as const, accountLabel: "me@example.com" }, connection: { kind: "disconnected" as const, error: "spawn /Users/me/bin/server ENOENT token=sk_live_SECRET", canReconnect: true as const }, loaded: "loaded" as const },
    components: [{ auth: { kind: "client_config_error" as const, code: "invalid_client", message: "https://idp.example/cb?code=leak" }, connection: { kind: "disconnected" as const, error: "/Users/me/x", canReconnect: true as const }, loaded: "loaded" as const, componentId: "c1", kind: "mcp" as const, name: "files" }],
    observation: "current" as const, display: { state: "authorized_disconnected" as const, actions: ["reconnect" as const, "reauthorize" as const] }, displayName: "Files",
  }
  const report = buildDiagnosticsReport({ version: "0.3.3", channel: "prod", os: "darwin 25.3.0 arm64", shell: "/bin/zsh", extensions: [projection], diagnostics: [] })
  const text = JSON.stringify(report)
  for (const leak of ["/Users/me", "sk_live_SECRET", "me@example.com", "code=leak", "/bin/zsh"]) expect(text).not.toContain(leak)
  expect(report).toMatchObject({ version: "0.3.3", channel: "prod", os: "darwin 25.3.0 arm64", shell: "zsh", diagnostics: [] })
  expect(report.extensions[0]).toMatchObject({ packageId: "package:files", readiness: { auth: { kind: "authenticated" }, connection: { kind: "disconnected", canReconnect: true } }, components: [{ name: "files", auth: { kind: "client_config_error", code: "invalid_client" } }] })
  expect(() => buildDiagnosticsReport({ version: "0.3.3", channel: "prod", os: "darwin", extensions: [], diagnostics: [{ at: 1, event: "secret-mask.failed", phase: "read /Users/me", errorCode: "EIO", sourceKind: "x", outcome: "y" }] })).toThrow()
})

describe("I6:main 侧 alpha.* 分发只做只读查询与重载记录", () => {
  test("视图请求 → 应答;阶段查询 → 应答(没有记录 = null);重载报告进 coordinator;形状不对丢弃并记一行;不是本族 = false", async () => {
    const w = await world("host")
    const logs: string[] = []
    const stages = createHubRequestStages({ log: () => {} })
    const host = createCodePuppySidecarHost({ installName: () => undefined, packageAuthorization: async () => ({ ok: false, reason: "not installed" }), view: w.service, requests: stages, searchSources: async () => ({ searchId: "search", query: "", sources: [], candidates: [] }), install: async () => ({ ok: false, code: "unknown-id", detail: "unknown" }), reloads: w.coordinator, log: (line) => logs.push(line) })
    const posted: CodePuppySidecarOutbound[] = []
    const post = (m: CodePuppySidecarOutbound) => void posted.push(m)

    expect(host.receive({ type: "write-probe-result", id: 1, outcome: "writable" }, post)).toBe(false)
    expect(host.receive({ type: "codepuppy.hub.install", catalogId: "mcp:files" }, post)).toBe(true)
    expect(host.receive({ type: "codepuppy.hub.view.request", id: "1", directory: w.projectDir }, post)).toBe(true)
    expect(posted).toEqual([])
    expect(logs.filter((l) => l.includes("dropped malformed")).length).toBe(2)

    expect(host.receive({ type: "codepuppy.hub.request.request", id: 5, requestId: "req_abcdef12" }, post)).toBe(true)
    expect(posted.pop()).toEqual({ type: "codepuppy.hub.request.reply", id: 5, record: null })

    host.receive({ type: "codepuppy.hub.view.request", id: 6, directory: w.projectDir, sessionID: "ses_1", agent: "build" }, post)
    await new Promise((resolve) => setTimeout(resolve, 200))
    const reply = posted.pop()
    if (!reply || reply.type !== "codepuppy.hub.view.reply" || !("view" in reply)) throw new Error(`expected view reply, got ${JSON.stringify(reply)}`)
    expect(reply.id).toBe(6)
    expect(row(reply.view.rows, "mcp:files").state).toBe("available")

    const sent: CodePuppySidecarOutbound[] = []
    host.attach((m) => void sent.push(m))
    const { generation } = w.coordinator.request({ scope: "global", items: [], reason: "x" })
    expect(sent.map((m) => m.type)).toEqual(["codepuppy.reload.request"])
    host.receive({ type: "codepuppy.reload.report", generation, scope: "global", outcome: "waiting", directories: [], error: "1 session(s) busy" }, post)
    expect(w.coordinator.pendingFor("/any")).toEqual({ code: "reload-waiting", detail: "1 session(s) busy" })

    // DESIGN-v033-core-reliability §4.6:凭据恢复 = 一次非强制的 credential-recovery 重载(不重启引擎)。
    host.credentialRecovery("pull-timeout")
    expect(sent.at(-1)).toMatchObject({ type: "codepuppy.reload.request", origin: "credential-recovery", scope: "global", items: [] })
    expect(sent.at(-1)).not.toHaveProperty("force", true)
  })

  test("language server states reach main's latest-value store and preview opens reach only the attached sidecar", async () => {
    const w = await world("host-language")
    const logs: string[] = []
    let changes = 0
    const host = createCodePuppySidecarHost({ installName: () => undefined, packageAuthorization: async () => ({ ok: false, reason: "not installed" }), view: w.service, requests: createHubRequestStages({ log: () => {} }), searchSources: async () => ({ searchId: "search", query: "", sources: [], candidates: [] }), install: async () => ({ ok: false, code: "unknown-id", detail: "unknown" }), reloads: w.coordinator, languageStatusChanged: () => { changes++ }, log: (line) => logs.push(line) })
    const treeDigest = "sha256:" + "1".repeat(64)
    const status = { type: "codepuppy.package.lsp.status", packageId: "claude:pyright-lsp", entryId: "lsp:.claude-plugin/plugin.json#pyright", sourceName: "pyright", treeDigest, state: "dependency-missing", detail: "pyright-langserver" }
    expect(host.receive(status, () => {})).toBe(true)
    expect(host.receive({ ...status, state: "running" }, () => {})).toBe(true)
    expect(host.receive({ ...status, path: "/private/tree" }, () => {})).toBe(true)
    expect(host.languageServers("claude:pyright-lsp", treeDigest)).toEqual([{ sourceName: "pyright", state: "dependency-missing", detail: "pyright-langserver" }])
    expect(changes).toBe(1)
    expect(logs.filter((line) => line.includes("dropped malformed"))).toHaveLength(2)
    host.openLanguageFile(w.projectDir, "file:///before-attach.py")
    const sent: CodePuppySidecarOutbound[] = []
    const detach = host.attach((message) => void sent.push(message))
    host.openLanguageFile(w.projectDir, "file:///project/typed.py")
    detach("exit")
    host.openLanguageFile(w.projectDir, "file:///after-detach.py")
    expect(sent.filter((message) => message.type === "codepuppy.package.lsp.open")).toEqual([{ type: "codepuppy.package.lsp.open", projectRoot: w.projectDir, fileUri: "file:///project/typed.py" }])
  })

  test("language server states follow the package's installed tree and drop with it", async () => {
    const w = await world("host-language-tree")
    let changes = 0
    const host = createCodePuppySidecarHost({ installName: () => undefined, packageAuthorization: async () => ({ ok: false, reason: "not installed" }), view: w.service, requests: createHubRequestStages({ log: () => {} }), searchSources: async () => ({ searchId: "search", query: "", sources: [], candidates: [] }), install: async () => ({ ok: false, code: "unknown-id", detail: "unknown" }), reloads: w.coordinator, languageStatusChanged: () => { changes++ }, log: () => {} } as never) as CodePuppySidecarHost & { languageServers(packageId: string, treeDigest: string | undefined): unknown[] }
    const first = "sha256:" + "1".repeat(64)
    const updated = "sha256:" + "2".repeat(64)
    const status = { type: "codepuppy.package.lsp.status", packageId: "claude:pyright-lsp", entryId: "lsp:.claude-plugin/plugin.json#pyright", sourceName: "pyright", state: "dependency-missing", detail: "pyright-langserver", treeDigest: first }
    host.receive(status, () => {})
    expect(host.languageServers("claude:pyright-lsp", first)).toEqual([{ sourceName: "pyright", state: "dependency-missing", detail: "pyright-langserver" }])
    // An update renamed the server: the old tree's state is no longer the package's state.
    host.receive({ ...status, entryId: "lsp:.claude-plugin/plugin.json#renamed", sourceName: "renamed", state: "enabled", detail: undefined, treeDigest: updated }, () => {})
    expect(host.languageServers("claude:pyright-lsp", updated)).toEqual([{ sourceName: "renamed", state: "enabled" }])
    expect(host.languageServers("claude:pyright-lsp", first)).toEqual([])
    expect(host.languageServers("claude:pyright-lsp", undefined)).toEqual([])
    expect(changes).toBe(2)
  })

  test("应答发不出去(sidecar 已退出):记一行,不抛", async () => {
    const w = await world("host-dead")
    const logs: string[] = []
    const stages = createHubRequestStages({ log: () => {} })
    const host = createCodePuppySidecarHost({ installName: () => undefined, packageAuthorization: async () => ({ ok: false, reason: "not installed" }), view: w.service, requests: stages, searchSources: async () => ({ searchId: "search", query: "", sources: [], candidates: [] }), install: async () => ({ ok: false, code: "unknown-id", detail: "unknown" }), reloads: w.coordinator, log: (line) => logs.push(line) })
    expect(() =>
      host.receive({ type: "codepuppy.hub.request.request", id: 1, requestId: "req_abcdef12" }, () => {
        throw new Error("Cannot post to a dead process")
      }),
    ).not.toThrow()
    expect(logs.some((l) => l.includes("could not be delivered"))).toBe(true)
  })
})

test("A3 main accepts before a slow install finishes and owns the submitted/committed result", async () => {
  const { createHubRequestStages, createCodePuppySidecarHost } = await import("./hub-view")
  const w = await world("source-install-acceptance")
  const changes: string[] = []
  const requests = createHubRequestStages({ log: () => {}, onChange: () => { changes.push("changed") } })
  let finish!: (outcome: import("../../../ext/host/shared/plugin-install").InstallOutcomeV1) => void
  const pending = new Promise<import("../../../ext/host/shared/plugin-install").InstallOutcomeV1>((resolve) => { finish = resolve })
  const inputs: unknown[] = []
  const host = createCodePuppySidecarHost({ installName: () => undefined, packageAuthorization: async () => ({ ok: false, reason: "not installed" }), view: w.service, requests, reloads: w.coordinator, log: () => {}, searchSources: async () => ({ searchId: "search_main", query: "playwright", sources: [], candidates: [] }), install: async (input) => { inputs.push(input); return pending } })
  const posted: unknown[] = []
  expect(host.receive({ type: "codepuppy.hub.install.request", id: 1, requestId: "request_a3", directory: w.projectDir, sessionID: "ses_1", agent: "build", ref: { kind: "id", id: "cand_main_issued" }, scope: "all-projects" }, (message) => { posted.push(message) })).toBe(true)
  expect(posted).toEqual([{ type: "codepuppy.hub.install.reply", id: 1, accepted: true }])
  expect(requests.get("request_a3")).toMatchObject({ stage: "submitted" })
  expect(inputs).toHaveLength(1)
  expect(changes).toHaveLength(1)
  finish({ ok: true, packageId: "claude:playwright", displayName: "playwright", source: { kind: "marketplace", ecosystem: "claude", repository: "https://github.com/anthropics/claude-plugins-official", commit: "fixed", path: "external_plugins/playwright", entryName: "playwright" }, installed: [{ kind: "mcp", sourceName: "playwright", hostName: "playwright" }], notRunning: [] })
  await Bun.sleep(0)
  expect(requests.get("request_a3")).toMatchObject({ stage: "committed", packageId: "claude:playwright", outcome: { ok: true } })
  expect(changes).toHaveLength(2)
})

test("plugin SessionEnd requester awaits the real receiver reply and rejects a dead generation", async () => {
  const { createPluginSessionRequester } = await import("../../../ext/host/main/plugin-session-lifecycle")
  const sent: unknown[] = []
  const requester = createPluginSessionRequester(message => { sent.push(message) })
  let done = false
  const leave = requester.request({ sessionId: "ses_leave", action: "leave", reason: "resume" }).then(() => { done = true })
  await Promise.resolve()
  expect(done).toBe(false)
  expect(sent).toEqual([{ type: "codepuppy.plugin.session", id: expect.any(Number), sessionId: "ses_leave", action: "leave", reason: "resume" }])
  const id = (sent[0] as { id: number }).id
  expect(requester.receive({ type: "unrelated", id, ok: true })).toBe(false)
  expect(requester.receive({ id, ok: true })).toBe(true)
  await leave
  expect(done).toBe(true)
  const pending = requester.request({ sessionId: "ses_other", action: "leave", reason: "other" })
  requester.close()
  await expect(pending).rejects.toThrow("runtime-failed")
})

test("a deleted or archived session reaches the session-close listener once each, without a session read", async () => {
  const { watchPluginSessionNotifications } = await import("../../../ext/host/main/plugin-session-lifecycle")
  const closed: string[] = []
  let reads = 0
  const client = {
    event: {
      subscribe: ({ signal }: { signal: AbortSignal }) => (async function* () {
        yield { id: "evt_1", type: "session.deleted", data: { sessionID: "ses_deleted" } }
        yield { id: "evt_2", type: "session.archived", data: { sessionID: "ses_archived" } }
        await new Promise<void>((resolve) => signal.addEventListener("abort", () => resolve(), { once: true }))
      })(),
    },
    session: { get: async () => ((reads += 1), {}) },
  }
  const watcher = watchPluginSessionNotifications(client as never, async (sessionId) => void closed.push(sessionId))
  for (let i = 0; i < 6000 && closed.length < 2; i += 1) await Bun.sleep(5)
  await watcher.stop()
  expect(closed).toEqual(["ses_deleted", "ses_archived"])
  expect(reads).toBe(0)
})

test("main settles every actually viewed Session before stopping without inventing a Session", async () => {
  const { createPluginSessionRequester, notePluginSessionViewed, endViewedPluginSessions } = await import("../../../ext/host/main/plugin-session-lifecycle")
  const sent: Array<{ id: number; sessionId: string }> = []
  const requester = createPluginSessionRequester(message => { sent.push(message) })
  notePluginSessionViewed(1776, "ses_left")
  notePluginSessionViewed(1777, "ses_right")
  notePluginSessionViewed(1778, "ses_left")
  const end = endViewedPluginSessions("logout")
  expect(sent.map(message => message.sessionId).toSorted()).toEqual(["ses_left", "ses_right"])
  for (const message of sent) requester.receive({ id: message.id, ok: true })
  await end
  notePluginSessionViewed(1776, undefined)
  notePluginSessionViewed(1777, undefined)
  notePluginSessionViewed(1778, undefined)
  requester.close()
})

test("unified plugin notifications retain the original occurrence identity across duplicate producers", async () => {
  const { createPluginSessionRequester } = await import("../../../ext/host/main/plugin-session-lifecycle")
  const sent: Array<{ id: number }> = []
  const requester = createPluginSessionRequester(message => { sent.push(message) })
  const action = { sessionId: "ses_notification", action: "notification" as const, notification: { message: "Native permission", notificationType: "permission_prompt", occurrenceId: "evt_original_notification" } }
  const first = requester.request(action)
  const duplicate = requester.request(action)
  expect(sent).toHaveLength(1)
  requester.receive({ id: sent[0]!.id, ok: true })
  await Promise.all([first, duplicate])
  requester.close()
})

test("plugin quit does not intercept when no viewed Sessions need settlement", async () => {
  const { createPluginSessionRequester, createPluginSessionQuitHandler, notePluginSessionViewed } = await import("../../../ext/host/main/plugin-session-lifecycle")
  const requester = createPluginSessionRequester(() => {})
  let prevented = 0
  let stopped = 0
  let quit = 0
  const beforeQuit = createPluginSessionQuitHandler(async () => { stopped++ }, () => { quit++ })
  try {
    beforeQuit({ preventDefault: () => { prevented++ } })
    expect(prevented).toBe(0)
    expect(stopped).toBe(0)
    expect(quit).toBe(0)
    requester.close()
    notePluginSessionViewed(2128, "ses_no_live_generation")
    beforeQuit({ preventDefault: () => { prevented++ } })
    expect(prevented).toBe(0)
    expect(stopped).toBe(0)
  } finally { requester.close(); notePluginSessionViewed(2128, undefined) }
})

test("plugin quit waits for actual viewed Session receipts and then quits once", async () => {
  const { createPluginSessionRequester, createPluginSessionQuitHandler, notePluginSessionViewed, endViewedPluginSessions } = await import("../../../ext/host/main/plugin-session-lifecycle")
  const sent: Array<{ id: number }> = []
  const requester = createPluginSessionRequester(message => { sent.push(message) })
  let prevented = 0
  let quit = 0
  const beforeQuit = createPluginSessionQuitHandler(async () => { await endViewedPluginSessions("other") }, () => { quit++ })
  notePluginSessionViewed(2128, "ses_real_quit")
  try {
    beforeQuit({ preventDefault: () => { prevented++ } })
    expect(prevented).toBe(1)
    expect(sent).toHaveLength(1)
    expect(quit).toBe(0)
    requester.receive({ id: sent[0]!.id, ok: true })
    await Bun.sleep(0)
    expect(quit).toBe(1)
    beforeQuit({ preventDefault: () => { prevented++ } })
    expect(prevented).toBe(1)
    expect(quit).toBe(1)
  } finally { requester.close(); notePluginSessionViewed(2128, undefined) }
})

test("plugin notification dedup ends with its Session receipt and engine generation", async () => {
  const { createPluginSessionRequester } = await import("../../../ext/host/main/plugin-session-lifecycle")
  const sent: Array<{ id: number }> = []
  const requester = createPluginSessionRequester(message => { sent.push(message) })
  const notification = (sessionId: string) => ({ sessionId, action: "notification" as const, notification: { message: "Native occurrence", notificationType: "idle_prompt", occurrenceId: "evt_same_occurrence" } })
  const settle = async (result: Promise<void>) => { requester.receive({ id: sent.at(-1)!.id, ok: true }); await result }
  try {
    await settle(requester.request(notification("ses_first")))
    await settle(requester.request(notification("ses_second")))
    await requester.request(notification("ses_first"))
    expect(sent).toHaveLength(2)
    const leaving = requester.request({ sessionId: "ses_first", action: "leave", reason: "clear" })
    await requester.request(notification("ses_first"))
    expect(sent).toHaveLength(3)
    await settle(leaving)
    const resumed = requester.request(notification("ses_first"))
    expect(sent).toHaveLength(4)
    await settle(resumed)
    await requester.request(notification("ses_second"))
    expect(sent).toHaveLength(4)
    requester.close()
    const nextSent: Array<{ id: number }> = []
    const next = createPluginSessionRequester(message => { nextSent.push(message) })
    try {
      const result = next.request(notification("ses_first"))
      expect(nextSent).toHaveLength(1)
      next.receive({ id: nextSent[0]!.id, ok: true })
      await result
    } finally { next.close() }
  } finally { requester.close() }
})


test("external write scope dispatch reads main's projection without any install or registration", async () => {
  const w = await world("write-scope")
  const queries: unknown[] = [], posted: unknown[] = []
  const host = createCodePuppySidecarHost({ installName: () => undefined, packageAuthorization: async () => ({ ok: false, reason: "not installed" }), view: w.service, requests: createHubRequestStages({ log: () => {} }), searchSources: async () => ({ searchId: "search", query: "", sources: [], candidates: [] }), install: async () => { throw Error("query must not install") }, reloads: w.coordinator, log: () => {} })
  const request = buildWriteScopeRequest(1, { access: "write", targets: [{ absolute: "/outside/a", directory: "/outside" }] })
  expect(host.receive(request, (message) => void posted.push(message), async (input) => { queries.push(input); return { revision: 4, targets: input.targets.map((target) => ({ absolute: target.absolute, outcome: "needs-approval" as const, realDirectory: target.directory, kind: "directory" as const })) } })).toBe(true)
  await Promise.resolve()
  expect(queries).toHaveLength(1)
  expect(parseWriteScopeReply(posted[0])?.result).toEqual({ revision: 4, targets: [{ absolute: "/outside/a", outcome: "needs-approval", realDirectory: "/outside", kind: "directory" }] })
})

test("package-manager control dispatch uses only the handler of the sending generation", async () => {
  const w = await world("prepared-shell")
  const host = createCodePuppySidecarHost({ installName: () => undefined, packageAuthorization: async () => ({ ok: false, reason: "not installed" }), view: w.service, requests: createHubRequestStages({ log: () => {} }), searchSources: async () => ({ searchId: "search", query: "", sources: [], candidates: [] }), install: async () => { throw Error("must not install") }, reloads: w.coordinator, log: () => {} })
  const seen: unknown[] = [], replies: unknown[] = []
  const request = buildPackageManagerControlRequest(8, { op: "bind", executionID: "execution", pid: 42 })
  host.receive(request, (reply) => replies.push(reply), async () => { throw Error("must not query scope") }, async (control) => { seen.push(control); return { ok: true } })
  await Promise.resolve()
  expect(seen).toEqual([request.request])
  expect(parsePackageManagerControlReply(replies[0])?.result).toEqual({ ok: true })
  host.receive({ ...request, request: { ...request.request, argv: [] } }, (reply) => replies.push(reply), async () => { throw Error("must not query scope") }, async (control) => { seen.push(control); return { ok: true } })
  expect(seen).toHaveLength(1)
})

test("video requests use the existing host channel with a correlated durable receipt",async()=>{
 let disconnected=0
 const w=await world("video-host"),seen:unknown[]=[],gate=Promise.withResolvers<import("../../../ext/host/shared/video-understanding").VideoBridgeReply>()
 const host=createCodePuppySidecarHost({videoDisconnected:async()=>{disconnected++},video:async request=>{if(request.id===7)throw new Error("component_download_failed");seen.push(request);return gate.promise},installName:()=>undefined,packageAuthorization:async()=>({ok:false,reason:"not installed"}),view:w.service,requests:createHubRequestStages({log:()=>{}}),searchSources:async()=>({searchId:"search",query:"",sources:[],candidates:[]}),install:async()=>({ok:false,code:"unknown-id",detail:"unknown"}),reloads:w.coordinator,log:()=>{}})
 const postedEvent=Promise.withResolvers<void>()
 const posted:CodePuppySidecarOutbound[]=[],call={directory:w.projectDir,sessionID:"session",agent:"build",callID:"call",messageID:"message"}
 expect(host.receive({type:"codepuppy.video.understand",id:5,call,action:"query",requestId:"durable-request"},value=>{posted.push(value);postedEvent.resolve()})).toBe(true)
 expect(seen).toHaveLength(1);expect(posted).toEqual([])
 gate.resolve({type:"codepuppy.video.understand.reply",id:5,ok:true,requestId:"durable-request",state:{progress:{phase:"uploading",completed:1019,unit:"bytes"}}})
 await postedEvent.promise
 expect(posted[0]).toMatchObject({id:5,requestId:"durable-request",state:{progress:{completed:1019}}})
 expect(host.receive({type:"codepuppy.video.understand",id:6,call:{...call,authority:"self"},action:"query",requestId:"durable-request"},value=>{posted.push(value)})).toBe(true)
 expect(seen).toHaveLength(1)
 const failure=Promise.withResolvers<CodePuppySidecarOutbound>();host.receive({type:"codepuppy.video.understand",id:7,call,action:"query",requestId:"durable-request"},value=>failure.resolve(value));expect(await failure.promise).toMatchObject({ok:false,error:"component_download_failed"})
 const old=host.attach(()=>{}),latest=host.attach(()=>{});old("old");expect(disconnected).toBe(0);latest("exit");expect(disconnected).toBe(1)
})

test("native source sync writes the ledger and returns states; write failure answers write-failed", async () => {
  const { createHubRequestStages, createCodePuppySidecarHost } = await import("./hub-view")
  const { syncNativeSources, readNativeSources } = await import("./packages-store/native-sources")
  const w = await world("native-sync")
  const root = mkdtempSync(join(tmpdir(), "native-sync-"))
  const logs: string[] = []
  const deps = { installName: () => undefined, packageAuthorization: async () => ({ ok: false as const, reason: "not installed" }), view: w.service, requests: createHubRequestStages({ log: () => {} }), searchSources: async () => ({ searchId: "search", query: "", sources: [], candidates: [] }), install: async () => ({ ok: false as const, code: "unknown-id" as const, detail: "unknown" }), reloads: w.coordinator, log: (line: string) => logs.push(line) }
  const source = { file: join(root, "agents/a.md"), kind: "agent" as const, entry: "a", active: true }
  const posted: unknown[] = []
  const host = createCodePuppySidecarHost({ ...deps, nativeSources: async (_directory, sources) => syncNativeSources(sources.map(source => ({ scopeKey: "", source }))) })
  expect(host.receive({ type: "codepuppy.package.source", operation: "sync", id: 7, directory: root, sources: [source] }, (m) => void posted.push(m))).toBe(true)
  await new Promise((resolve) => setTimeout(resolve, 20))
  expect(posted).toEqual([{ id: 7, ok: true, states: [{ file: source.file, kind: "agent", entry: "a", desiredState: "enabled", removed: false }] }])
  expect(readNativeSources("")).toHaveLength(1)
  const failing = createCodePuppySidecarHost({ ...deps, nativeSources: async () => ({ ok: false, reason: "disk full" }) })
  failing.receive({ type: "codepuppy.package.source", operation: "sync", id: 8, directory: root, sources: [source] }, (m) => void posted.push(m))
  await new Promise((resolve) => setTimeout(resolve, 20))
  expect(posted.at(-1)).toEqual({ id: 8, ok: false, code: "write-failed", message: "native source bindings could not be written" })
  createCodePuppySidecarHost(deps).receive({ type: "codepuppy.package.source", operation: "sync", id: 9, directory: root, sources: [] }, (m) => void posted.push(m))
  expect(posted.at(-1)).toMatchObject({ id: 9, ok: false, code: "unavailable" })
  rmSync(root, { recursive: true, force: true })
})

// #1897(AC-02 N5 / AC-08 S2 的 main 一侧):云桥消息经同一个 sidecar 宿主收发 —— 接上即推就绪态、云调用交给执行面、
// 回流推到受理为止:本台投进(admitted)或本台有该目录却没有会话(missing)⇒ 不再推;本台没有该目录(elsewhere)⇒ 留着,
// 下次接上再推一次。
describe("#1897 cloud bridge on the sidecar host", () => {
  const run = { directory: "/work/project", sessionID: "ses_1", runId: "job_7", dir: "/work/project/.codepuppy/runs/job_7/artifacts", files: ["report.md"] }
  type World = Awaited<ReturnType<typeof world>>
  const host = (w: World, cloud?: Parameters<typeof createCodePuppySidecarHost>[0]["cloud"]) => {
    return createCodePuppySidecarHost({
      installName: () => undefined,
      packageAuthorization: async () => ({ ok: false, reason: "not installed" }),
      view: w.service,
      requests: createHubRequestStages({ log: () => {} }),
      searchSources: async () => ({ searchId: "search", query: "", sources: [], candidates: [] }),
      install: async () => ({ ok: false, code: "unknown-id", detail: "unknown" }),
      reloads: w.coordinator,
      languageStatusChanged: () => {},
      log: () => {},
      ...(cloud ? { cloud } : {}),
    })
  }
  const runs = (sent: CodePuppySidecarOutbound[]) => sent.filter((message) => message.type === "codepuppy.cloud.run-ready")
  const admit = (target: CodePuppySidecarHost, runId: string, status: "admitted" | "missing" | "elsewhere") =>
    target.receive({ type: "codepuppy.cloud.run-admission", directory: run.directory, runId, status }, () => {}, async () => ({ error: "unavailable" }) as never, (() => {}) as never)

  test("a run is pushed until admitted or missing; elsewhere keeps it for the next attach", async () => {
    const settled: string[] = []
    const target = host(await world("cloud-runs"), {
      call: async () => { throw new Error("unused") },
      cancel: () => {},
      access: () => ({ state: "ready", host: "cloud.test" }),
      admissionSettled: (directory, runId) => void settled.push(`${directory}:${runId}`),
    })
    let sent: CodePuppySidecarOutbound[] = []
    let detach = target.attach((message) => void sent.push(message))
    expect(sent).toContainEqual({ type: "codepuppy.cloud.access", state: "ready", host: "cloud.test" })
    target.cloudRunReady(run)
    target.cloudRunReady({ ...run, runId: "job_8" })
    target.cloudRunReady({ ...run, runId: "job_9" })
    expect(runs(sent).map((message) => (message as { run: { runId: string } }).run.runId)).toEqual(["job_7", "job_8", "job_9"])
    expect(admit(target, "job_7", "admitted")).toBe(true)
    admit(target, "job_8", "missing")
    admit(target, "job_9", "elsewhere")
    // main 的待会话受理清单只因 admitted / missing 去掉;elsewhere 留着,退出重开后再交。
    expect(settled).toEqual([`${run.directory}:job_7`, `${run.directory}:job_8`])
    detach("exit")
    sent = []
    detach = target.attach((message) => void sent.push(message))
    expect(runs(sent).map((message) => (message as { run: { runId: string } }).run.runId)).toEqual(["job_9"])
    detach("exit")
  })

  test("a run handed over before any sidecar attaches (replayed at start) is pushed on the first attach", async () => {
    const target = host(await world("cloud-replay"), { call: async () => { throw new Error("unused") }, cancel: () => {}, access: () => ({ state: "ready" }), admissionSettled: () => {} })
    target.cloudRunReady(run)
    const sent: CodePuppySidecarOutbound[] = []
    const detach = target.attach((message) => void sent.push(message))
    expect(runs(sent)).toEqual([{ type: "codepuppy.cloud.run-ready", run }])
    detach("exit")
  })

  test("a cloud call goes to the execution face and its reply comes back on the same id; no execution face ⇒ not-authenticated", async () => {
    const calls: unknown[] = []
    const w = await world("cloud-calls")
    const target = host(w, {
      call: async (request) => {
        calls.push(request)
        return { type: "codepuppy.cloud.call.reply", id: request.id, ok: true, output: { query: "q", provider: "tavily", results: [] } }
      },
      cancel: () => {},
      access: () => ({ state: "ready" }),
      admissionSettled: () => {},
    })
    const posted: unknown[] = []
    const request = { type: "codepuppy.cloud.call", id: 4, tool: "cloud_web_search", input: { query: "q" }, call: { directory: run.directory, sessionID: "ses_1", agent: "build", callID: "call_1", messageID: "msg_1" } }
    expect(target.receive(request, (message) => void posted.push(message), async () => ({ error: "unavailable" }) as never, (() => {}) as never)).toBe(true)
    await Bun.sleep(0)
    expect(calls).toEqual([request])
    expect(posted).toEqual([{ type: "codepuppy.cloud.call.reply", id: 4, ok: true, output: { query: "q", provider: "tavily", results: [] } }])
    const bare = host(w)
    const refused: unknown[] = []
    bare.receive(request, (message) => void refused.push(message), async () => ({ error: "unavailable" }) as never, (() => {}) as never)
    bare.receive({ type: "codepuppy.cloud.access.get", id: 5 }, (message) => void refused.push(message), async () => ({ error: "unavailable" }) as never, (() => {}) as never)
    expect(refused).toEqual([
      { type: "codepuppy.cloud.call.reply", id: 4, ok: false, failure: { ok: false, code: "not-authenticated", message: "the cloud is not available in this host", next: "codepuppy_access" } },
      { type: "codepuppy.cloud.access", id: 5, state: "logged-out" },
    ])
  })

  test("call and cancel carry the connection they arrived on: two sidecars' id 1 stay two different calls", async () => {
    // 交互 / 自动化两台 sidecar 的请求号各自从 1 起;执行面靠宿主给的连接身份区分它们(cloud-native-tools 的在途表)。
    const seen: Array<{ op: "call" | "cancel"; id: number; connection: object }> = []
    const target = host(await world("cloud-connections"), {
      call: (request, connection) => {
        seen.push({ op: "call", id: request.id, connection })
        return new Promise(() => {})
      },
      cancel: (id, connection) => void seen.push({ op: "cancel", id, connection }),
      access: () => ({ state: "ready" }),
      admissionSettled: () => {},
    })
    const interactive = (_message: CodePuppySidecarOutbound) => {}
    const automation = (_message: CodePuppySidecarOutbound) => {}
    const request = { type: "codepuppy.cloud.call", id: 1, tool: "cloud_web_search", input: { query: "q" }, call: { directory: run.directory, sessionID: "ses_1", agent: "build", callID: "call_1", messageID: "msg_1" } }
    for (const post of [interactive, automation]) target.receive(request, post, async () => ({ error: "unavailable" }) as never, (() => {}) as never)
    target.receive({ type: "codepuppy.cloud.call.cancel", id: 1 }, interactive, async () => ({ error: "unavailable" }) as never, (() => {}) as never)
    expect(seen.map(({ op, id }) => `${op}:${id}`)).toEqual(["call:1", "call:1", "cancel:1"])
    expect(seen[0]!.connection).toBe(interactive)
    expect(seen[1]!.connection).toBe(automation)
    expect(seen[2]!.connection).toBe(interactive)
  })
})

// Fast layer: main overlays presentation only; an unverified read-only hint never lowers the risk tag.
test("connector declarations fill missing Hub copy and raise destructive risk without granting trust", async () => {
  const { connectorToolPresentation } = await import("./hub-view")
  expect(connectorToolPresentation(undefined, undefined)).toBeUndefined()
  const declared = [{ name: "read", title: "读取文档", description: "读取文档正文", readOnlyHint: true }, { name: "delete", title: "删除文档", destructiveHint: true }]
  expect(connectorToolPresentation(declared, undefined)).toMatchObject([{ title: "读取文档", risk: "mid" }, { title: "删除文档", risk: "high" }])
  const live = declared.map(tool => ({ canonical: "mcp:files:" + tool.name, identity: { source: "mcp" as const, origin: "files", name: tool.name }, technicalId: tool.name, authority: { kind: "not-asserted" as const }, effective: { state: "ask" as const, action: "ask" as const, reason: { kind: "default" as const, class: "third-party-mcp" as const } }, newlyDiscovered: false }))
  expect(connectorToolPresentation(declared, live)).toMatchObject([{ title: "读取文档", description: "读取文档正文", risk: "mid" }, { risk: "high" }])
  expect(connectorToolPresentation(declared, [{ ...live[0]!, title: "服务端中文名", annotations: { readOnlyHint: false, destructiveHint: true } }], { read: "本地化说明" })).toMatchObject([{ title: "服务端中文名", description: "本地化说明", risk: "high" }])
  const w = await world("component-enabled")
  const of = async () => (await w.service.status({ directory: w.projectDir })).find(item => item.components.some(component => component.name === "files"))!
  expect((await of()).components[0]).toMatchObject({ enabled: true })
  const { setComponentState } = await import("./packages-store/packages")
  const { packagesStore } = await import("./packages-store/service")
  const pkg = installedPackages().find(item => item.entries.some(component => component.hostName === "files"))!
  await setComponentState(packagesStore(), userData, pkg.manifest.id, "global", pkg.entries[0]!.entry.id, false)
  expect((await of()).components[0]).toMatchObject({ enabled: false, connection: { kind: "not_applicable" } })
})

// Integration: use the recorded MCP Registry package with two connectors in the canonical ledger.
test("enabled multi-connector packages retain missing-key readiness", async () => {
  const { convertMcpServerDefinition } = await import("@codepuppy/kernel")
  const { default: registry } = await import("../../../ext/test-fixtures/plugin-helper/registry/github-registry-version.json")
  let componentId = ""
  const w = await world("multi-key", { packageAuthorization: async packageId => ({ ok: true, packageId, items: [{ kind: "secret", componentId, prerequisiteId: "TOKEN", serviceName: "second", label: "Token", saved: false }] }) })
  const converted = convertMcpServerDefinition(registry.server, { kind: "mcp-registry", locator: "https://registry.modelcontextprotocol.io" }, { id: "package:multi-key", ownership: { authored: "recorded registry fixture", curated: false, distributed: "third-party", supportTier: "community" } })
  const first = converted.package.entries.find(entry => entry.kind === "mcp")!
  const manifest = { ...converted.package, entries: [first, { ...first, id: "mcp:second", sourceName: "second" }] }
  await installPackage(ledger!.store, userData, { manifest, scope: "global", readFile: async path => converted.replacements.get(path)! })
  componentId = (await w.service.status({ directory: w.projectDir })).find(item => item.packageId === manifest.id)!.components[1]!.componentId
  const projected = (await w.service.status({ directory: w.projectDir })).find(item => item.packageId === manifest.id)!
  expect(projected).toMatchObject({ enabled: true, display: { state: "needs_config" }, readiness: { auth: { kind: "needs_api_key" } } })
})

// Integration: KR7 Markdown remains the source of agent/command descriptions in both host read models.
test("instruction descriptions reach installed capabilities and status without copied display metadata", async () => {
  const { convertPluginTree, pluginInstructionDefinition } = await import("@codepuppy/kernel")
  const { captureStandardFixture } = await import("../../../ext/test-fixtures/plugin-helper/fixture")
  const { installedPackageCapabilities } = await import("./packages-store/queries")
  const w = await world("instruction-copy")
  const capture = await captureStandardFixture("claude:feature-dev")
  const converted = await convertPluginTree(capture, { id: "package:instruction-copy", ownership: { authored: "recorded upstream", curated: false, distributed: "third-party", supportTier: "community" } })
  await installPackage(ledger!.store, userData, { manifest: converted.package, scope: "global", readFile: async path => converted.replacements.get(path) ?? capture.readFile(path) })
  const capabilities = installedPackageCapabilities(converted.package.id, "global")!
  const projected = (await w.service.status({ directory: w.projectDir })).find(item => item.packageId === converted.package.id)!
  for (const entry of converted.package.entries) {
    if (entry.kind !== "agent" && entry.kind !== "command") continue
    const description = pluginInstructionDefinition(entry.instruction).description
    expect(description).toBeTruthy()
    expect(entry.display).toBeUndefined()
    const component = capabilities.components.find(component => component.componentId === entry.id)!
    expect(component.shortDescription).toBe(description)
    expect(projected.components.find(item => item.kind === entry.kind && item.shortDescription === description)).toBeDefined()
  }
})
