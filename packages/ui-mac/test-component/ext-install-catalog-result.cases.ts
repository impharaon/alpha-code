import { catalogFixture } from "../test-fixtures/catalog-v2/fixture"
import { readPreinstallSeed } from "../src/main/first-party-seed"
import { evaluateCatalogPackagesForHost } from "../src/main/package-installability"
import { verifyCatalogSnapshot, type SignedCatalogSnapshot } from "../src/main/catalog-channels"
import signedSnapshot from "../resources/catalog-v2/snapshot.json"
import { DatabaseSync } from "node:sqlite"
import { restoreWritable } from "../src/main/packages-store"
import { closePackagesStore, initializePackagesStore } from "../src/main/packages-store/service"
import { configureMainEngineStorage } from "./codepuppy-bootstrap-fixture"
import { afterAll, afterEach, expect, mock, spyOn, test } from "bun:test"
import { fetchStub } from "./fetch-stub"
import { mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"

// DBHub 来自 src/renderer/extensions/testvectors/d5-old-catalog.json(2026-08-31.2 的真实历史目录样本)。
import catalogProvenance from "../test-fixtures/plugin-helper/catalog/provenance.json"
import { rendererCatalogFixture } from "../test-fixtures/catalog-v2/fixture"
const currentCatalog = await rendererCatalogFixture()
import bundledCatalog from "../src/renderer/extensions/testvectors/d5-old-catalog.json"
// `#777`:本文件跑的是生产 `ext-install-catalog` 全链,里面有 ADR-026 的平台闸
// (`platforms: ["darwin","win32"]`)。在 ubuntu runner 上不声明这一条,两条用例量到的是
// 「runner 不是发布平台」而不是「返回值不回显 canary」。必须在任何生产模块 import 之前调。
import { pinShippedPlatform } from "./pin-shipped-platform"
import { PROJECT_HIDDEN_DIR } from "../../ext/host/shared/project-hidden-dir"
// codepuppySidecar.receive also takes the write-scope reader and the package-manager handler; these cases send neither request.
const unexpectedSidecarCall = (): never => { throw Error("unexpected main-side write-scope or package-manager request") }

pinShippedPlatform()

let pickedDirectory: string | undefined
let catalogOverride: ReturnType<typeof catalogFixture> | undefined

type IpcHandler = (event: { sender: { id: number } }, ...args: unknown[]) => unknown

const handlers = new Map<string, IpcHandler>()
const root = mkdtempSync(join(tmpdir(), "ext-install-result-"))
configureMainEngineStorage(root,join(root,"state/engine/engine-global"))
mkdirSync(join(root, "home"), { recursive: true })
const canary = "REQ128_IPC_CANARY_02c9f86a"
const chatEntry = currentCatalog.entries.find((entry) => entry.id === "mcp:playwright")!
// 两条条目覆盖 `ext-ipc.ts` 的**两条**返回分支。R2 审计实测:只测 source="codepuppy" 那条
// 是不够的 —— shipped catalog 的 8 条 MCP 全是 official/community,`source:"codepuppy"` 一条都没有,
// 所以每一次真实首装走的都是 installedDisabled 那条提前返回。往那条分支塞明文,
// 只测另一条时整包 3269 全绿。
const entry = structuredClone(bundledCatalog.entries.find((item) => item.id === "mcp:dbhub")!)
entry.source = "codepuppy"
delete entry.curation

// 未改 source:保持 catalog 里的真实形状(official)⇒ 落 installedDisabled 提前返回那条。
const disabledEntry = structuredClone(bundledCatalog.entries.find((item) => item.id === "mcp:dbhub")!)
disabledEntry.id = "mcp:dbhub-default-off"
disabledEntry.name = "dbhub-default-off"

// Main-owned request stage uses the real catalog install branch.
const agentEntry = structuredClone(bundledCatalog.entries.find((item) => item.id === "mcp:dbhub")!)
agentEntry.id = "mcp:dbhub-agent"
agentEntry.name = "dbhub-agent"

// 项目作用域重载与 agent 直装的金丝雀端到端,各一条目。
const projectEntry = structuredClone(bundledCatalog.entries.find((item) => item.id === "mcp:dbhub")!)
projectEntry.id = "mcp:dbhub-project"
projectEntry.name = "dbhub-project"
// 项目 MCP 不收密钥(main 拒绝 requiredEnvVars 非空的项目安装)
delete (projectEntry.installSpec as { requiredEnvVars?: string[] }).requiredEnvVars
const canaryEntry = structuredClone(bundledCatalog.entries.find((item) => item.id === "mcp:dbhub")!)
canaryEntry.id = "mcp:dbhub-canary"
canaryEntry.name = "dbhub-canary"
canaryEntry.source = "codepuppy"
delete canaryEntry.curation
// 随包 dbhub 带「待核实」声明 ⇒ 不在可安装视图里(agent 看不见、codepuppy_hub_install 答 unknown entry);金丝雀条目去掉它
delete (canaryEntry.installSpec as { _verify?: string })._verify

const defaultCatalog = catalogFixture()
for (const fixture of [entry, disabledEntry, agentEntry, projectEntry, canaryEntry, chatEntry]) {
  const item = defaultCatalog.usable.find(item => item.manifest.id === fixture.id)
  if (item) continue
  const base = catalogFixture().usable.find(item => item.manifest.id === "package:github")!
  const manifest = structuredClone(base.manifest)
  manifest.id = fixture.id
  manifest.name = fixture.name
  manifest.version = fixture.version ?? bundledCatalog.version
  manifest.presentation = { displayName: fixture.displayName ?? fixture.name }
  const component = manifest.entries[0]!
  if (component.kind !== "mcp" || component.transport === "stdio") throw Error("Remote fixture changed")
  component.id = fixture.id
  component.sourceName = fixture.name
  const variables = fixture.installSpec?.kind === "mcp" ? fixture.installSpec.requiredEnvVars ?? [] : []
  manifest.secrets = variables.map(id => ({ id, componentId: component.id, label: id, targets: [] }))
  component.headers = variables.length ? { Authorization: ["Bearer ", { secret: variables[0]! }] } : {}
  defaultCatalog.usable.push({ ...base, manifest })
}
// `#1889`: the shipped preinstall seed replaces the retired bundled-packages declarations.
for (const item of readPreinstallSeed(new URL("../resources", import.meta.url).pathname).packages) defaultCatalog.usable.push({ manifest: item.manifest })
const nativeFetch = globalThis.fetch
globalThis.fetch = (async (input, init) => String(input).includes("/catalog/v2/") ? (await import("../test-fixtures/plugin-helper/source-fetch")).fixtureFetch(input) : nativeFetch(input, init)) as typeof fetch

mock.module("electron", () => ({
  BrowserWindow: class {
    static fromWebContents() {
      return undefined
    }
  },
  dialog: {
    showMessageBox: async () => ({ response: 1, checkboxChecked: false }),
    showOpenDialog: async () => ({ canceled: !pickedDirectory, filePaths: pickedDirectory ? [pickedDirectory] : [] }),
  },
  ipcMain: {
    handle: (channel: string, handler: IpcHandler) => handlers.set(channel, handler),
  },
}))

mock.module("../src/main/ipc", () => ({
  pickedFiles: {
    read: async () => {
      throw new Error("unexpected picked-file read")
    },
  },
}))

mock.module("../src/main/logging", () => ({
  getLogger: () => ({
    error: () => {},
    log: () => {},
    warn: () => {},
  }),
}))

mock.module("../src/main/ext-advisory-gate", () => ({
  listAdvisoryBlockedFacts: () => ({ ids: [], fresh: true }),
  makeAdvisoryGate: () => () => ({ allowed: true }),
}))

mock.module("../src/main/remote-catalog", () => ({
  downloadRemoteAsset: async () => ({
    ok: false,
    reason: "unexpected remote asset download",
  }),
  readCachedCatalog: () => null,
    readLocalCatalog: async () => {
      const { evaluateCatalogPackagesForHost } = await import("../src/main/package-installability")
      const local = catalogOverride ?? defaultCatalog
      return { entries: [], channel: "cache", version: local.version, packages: (await evaluateCatalogPackagesForHost(local)).views }
    },
  registerPackageCatalogReadIpcHandlers: (
    register: (channel: string, handler: IpcHandler) => void,
    refresh: () => Promise<unknown>,
  ) => {
    register("ext-remote-catalog", () => refresh())
    register("ext-package-detail", () => null)
  },
  refreshRemoteCatalog: async () => ({
    source: "remote",
    snapshotDigest: "a".repeat(64),
    packageViews: (await evaluateCatalogPackagesForHost(catalogOverride ?? defaultCatalog)).views,
    catalog: catalogOverride ?? defaultCatalog,
    version: (catalogOverride ?? defaultCatalog).version,
    fetchedAt: "2026-07-30T00:00:00.000Z",
    via: "channel-dev",
    channel: "dev",
  }),
}))

// `#1529`:安装体不再在当前回答里 dispose + 读 status;MCP 是否连上由 hub-view 按目录核验(这里桩成已连接)。
mock.module("../src/main/ext-mcp-activation", () => ({
  verifyInstalledMcp: async (name: string) => ({
    reference: name,
    status: "connected",
  }),
  probeProjectMcpActivation: async () => "unverifiable" as const,
}))

// Keep the real runtime convergence; record the requested connector names at its single main entry (I-11).
const activationModule = await import("../src/main/package-mcp-activation")
const createRuntime = activationModule.createManagedMcpConvergence
const managedMcpNamesOf = activationModule.managedMcpNamesOf
const packageAppliesAt = activationModule.packageAppliesAt
const credentialActivations: string[][] = []
const runtimeTasks: Promise<unknown>[] = []
let heldRuntime: { entered(): void; release: Promise<void> } | undefined
mock.module("../src/main/package-mcp-activation", () => ({
  createManagedMcpConvergence: (deps: Parameters<typeof createRuntime>[0]) => {
    const converge = createRuntime(deps)
    return (names: readonly string[]) => {
      const task = (async () => { credentialActivations.push([...names]); if(heldRuntime&&names.length){heldRuntime.entered();await heldRuntime.release} return converge(names) })()
      runtimeTasks.push(task)
      return task
    }
  },
  managedMcpNamesOf,
  packageAppliesAt,
}))

const { initCodePuppyEnvironment } = await import("../../ext/host/main/codepuppy-environment")
const { registerExtIpcHandlers } = await import("../src/main/ext-ipc")
const { publishPluginDataHome, publishPluginEnvironment } = await import("../src/main/plugin-package-data")
const { codepuppyGlobalRoot } = await import("../../ext/host/main/engine-config-truth")

delete process.env.CODEPUPPY_GLOBAL_DIR
initCodePuppyEnvironment({ userDataPath: join(root, "user-data"),
  isPackaged: false,
  channel: "dev",
  appDataDir: root,
  baseRoot: join(root, "codepuppy-state"),
  homeDir: join(root, "home"),
})
// The server boot publishes its actual roots/environment before IPC source writes. This harness owns only temporary roots.
publishPluginDataHome(join(root, "runtime-data"))
publishPluginEnvironment({ HOME: join(root, "home") })
const { packageStoreFixture } = await import("./package-store-fixture")
const ledgerFixture = packageStoreFixture(join(root, "user-data"))
const { codepuppySidecar, pluginSources } = registerExtIpcHandlers(
  join(root, "user-data"),
  "dev",
  async () => ({
    url: "http://127.0.0.1:39117",
    username: "opencode",
    password: "route-password",
  }),
  join(root, "home"),
  undefined, async () => undefined,
)
// `#1529`:像 server.ts 在 sidecar ready 时那样接上发送口 —— 装完之后发往 ext 的东西都落在这里。
const toSidecar: Array<Record<string, unknown>> = []
let observeReload: ((message: Record<string, unknown>) => void) | undefined
codepuppySidecar.attach(message => { toSidecar.push(message as Record<string, unknown>); observeReload?.(message as Record<string, unknown>) })

async function settlePackageRuntime() {
  await new Promise<void>(resolve => setImmediate(resolve))
  await Promise.allSettled(runtimeTasks.splice(0))
  await new Promise<void>(resolve => setImmediate(resolve))
}
afterEach(settlePackageRuntime)

afterAll(async () => {
  globalThis.fetch = nativeFetch
  await closePackagesStore()
  restoreWritable(root)
  rmSync(root, { recursive: true, force: true })
})

// Actual IPC/recovery gate; only the external capture or engine boundary is held.
for (const boundary of ["capture", "runtime"] as const) test("R12 A1 " + boundary + " cannot hold the global write mutex",async()=>{
 const {fixtureFetch}=await import("../test-fixtures/plugin-helper/source-fetch")
 const fetchSpy=spyOn(globalThis,"fetch").mockImplementation(fetchStub(fixtureFetch))
 const entered=Promise.withResolvers<void>()
 const release=Promise.withResolvers<void>()
 const candidate=(await pluginSources.searchSources("playwright")).candidates.find(candidate=>candidate.source==="claude-marketplace")!
 const original=pluginSources.convertCandidate
 const conversion=boundary==="capture"?spyOn(pluginSources,"convertCandidate").mockImplementation(async id=>{entered.resolve();await release.promise;return original(id)}):undefined
 if(boundary==="runtime")heldRuntime={entered:()=>entered.resolve(),release:release.promise}
 const installing=handlers.get("ext-install-from-source")!({sender:{id:1}},{requestId:"r12_lock_"+boundary,source:{kind:"candidate",candidateId:candidate.id},effect:{kind:"all-projects"},via:"hub"})
 let reload:Promise<unknown>|undefined
 try{
  await entered.promise
  reload=Promise.resolve(handlers.get("ext-reload-request")!({sender:{id:1}},{scope:"global",items:[],reason:"r12 write availability"}))
  const available=await Promise.race([reload.then(()=>true),Bun.sleep(1000).then(()=>false)])
  expect(available).toBe(true)
 }finally{
  release.resolve()
  conversion?.mockRestore()
  const outcome=await installing as {ok:boolean;packageId?:string}
  heldRuntime=undefined
  await reload
  if(outcome.packageId)await handlers.get("ext-uninstall-package")!({sender:{id:1}},outcome.packageId)
  fetchSpy.mockRestore()
 }
},10000)

test("真实 ext-install-catalog 返回值只含公开状态且不回显 canary", async () => {
  const result = await handlers.get("ext-install-catalog")!({ sender: { id: 1 } }, { catalogId: entry.id, scope: { scope: "global" } })
  // U-27: a first install is on even while its DSN is still to save (待配置).
  expect(result).toMatchObject({ ok: true })
  expect(result).not.toHaveProperty("installedDisabled")
  const allowed = new Set(["ok", "kind", "name", "manifestDigest", "installedDisabled", "warning"])
  expect(Object.keys(result as object).every(key => allowed.has(key))).toBe(true)
  expect(JSON.stringify(result)).not.toContain(canary)
})

test("REQ-128:真 registerExtIpcHandlers 注册了 package detail 通道", () => {
  expect(handlers.has("ext-package-detail")).toBe(true)
})

test("REQ-128:带 attempt identity 的意图走 package admission,不落 legacy planner", async () => {
  const install = handlers.get("ext-install-catalog")
  if (!install) throw new Error("ext-install-catalog handler was not registered")
  const result = await install(
    { sender: { id: 1 } },
    {
      catalogId: "skill:not-in-this-catalog",
      scope: { scope: "global" },
      attemptId: "missing-package-attempt",
    },
  )
  // admission 在场:package 权威接手,在本组件桩缺少 verified snapshot digest 时 fail-closed。
  // package 路由被摘掉:意图掉进不懂 package 的 legacy planner,返回另一条错误。
  //
  // `reason` 不能省:它区分 admission 的已签快照重取边界与 legacy catalog lookup。
  expect(result).toMatchObject({
    ok: false,
    reason: "Package is not in the verified catalog",
  })
})

test("REQ-128:browse 通道的数据源是真的 refreshRemoteCatalog", async () => {
  const browse = (await handlers.get("ext-remote-catalog")!({ sender: { id: 1 } })) as {
    version?: string
  } | null
  // 把 registerPackageCatalogReadIpcHandlers 的 refresh 实参换成不刷新的桩时,本行变红。
  expect(browse?.version).toBe(defaultCatalog.version)
})

// 这一条守的是 `ext-ipc.ts` 里带 `installedDisabled` 的返回形状 —— U-27 起首装总是开着的,只有重装用户关掉的包才回它。
test("重装用户关掉的真实 catalog MCP:installedDisabled 那条返回同样只含公开状态且不回显 canary", async () => {
  expect(await handlers.get("ext-install-catalog")!({ sender: { id: 1 } }, { catalogId: disabledEntry.id, scope: { scope: "global" } })).not.toHaveProperty("installedDisabled")
  expect(await handlers.get("ext-set-package-state")!({ sender: { id: 1 } }, { packageId: disabledEntry.id, state: "disabled" })).toMatchObject({ ok: true })
  const result = await handlers.get("ext-install-catalog")!({ sender: { id: 1 } }, { catalogId: disabledEntry.id, scope: { scope: "global" } })
  expect(result).toMatchObject({ ok: true, installedDisabled: true })
  const allowed = new Set(["ok", "kind", "name", "manifestDigest", "installedDisabled", "warning"])
  expect(Object.keys(result as object).every(key => allowed.has(key))).toBe(true)
  expect(JSON.stringify(result)).not.toContain(canary)
})

const directory = join(root, "workspace")

test("#1529 I4:同一目录,定制中心(IPC)与 agent(parentPort)读到逐行同档同原因", async () => {
  const hubView = handlers.get("ext-hub-view")
  if (!hubView) throw new Error("ext-hub-view handler was not registered")
  await hubView({ sender: { id: 1 } }, directory) // Start the nonblocking catalog refresh.
  const replies: Array<Record<string, unknown>> = []
  expect(
    codepuppySidecar.receive(
      { type: "codepuppy.hub.view.request", id: 41, directory, sessionID: "ses_x", agent: "build" },
      (message) => void replies.push(message as Record<string, unknown>),
      unexpectedSidecarCall,
      unexpectedSidecarCall,
    ),
  ).toBe(true)
  for (let i = 0; i < 100 && replies.length === 0; i++) await new Promise((resolve) => setTimeout(resolve, 20))
  const reply = replies[0] as { id: number; view?: { rows: Array<Record<string, unknown>> } }
  expect(reply.id).toBe(41)
  // Compare both readers after that background catalog update, at the same local snapshot.
  const fromHub = (await hubView({ sender: { id: 1 } }, directory)) as { rows: Array<Record<string, unknown>> }
  const strip = (rows: Array<Record<string, unknown>>) => rows.map(({ agentNote: _note, ...rest }) => rest)
  expect(strip(reply.view!.rows)).toEqual(strip(fromHub.rows))
  const installed = fromHub.rows.find((row) => row.id === entry.id && row.scope === "global")
  expect(installed).toMatchObject({ installed: true, enabled: true, authorization: "secret:DSN" })
  expect(fromHub.rows.find((row) => row.id === disabledEntry.id && row.scope === "global")).toMatchObject({
    installed: true,
    enabled: false,
    state: "installed",
  })
  expect(JSON.stringify(fromHub)).not.toContain(canary)
})

test("A3 sidecar installs a main-known catalog ID and renderer can only read its progress", async () => {
 const requestId="req_agent_0001"
 const replies: unknown[]=[]
 expect(handlers.has("ext-hub-request-stage")).toBe(false)
 const stage=handlers.get("ext-hub-request")!
 codepuppySidecar.receive({type:"codepuppy.hub.install.request",id:50,requestId,directory:join(root,"workspace"),sessionID:"ses_stage",agent:"build",ref:{kind:"id",id:chatEntry.id},scope:"all-projects"},message=>{replies.push(message)}, unexpectedSidecarCall, unexpectedSidecarCall)
 expect(replies).toEqual([{type:"codepuppy.hub.install.reply",id:50,accepted:true}])
 for(let attempt=0;attempt<100;attempt++) {
  const record=await stage({sender:{id:1}},requestId) as {stage:string}
  if(record.stage!=="submitted")break
  await Bun.sleep(10)
 }
 expect(await stage({sender:{id:1}},requestId)).toMatchObject({stage:"committed",packageId:chatEntry.id,outcome:{ok:true}})
 expect(await stage({sender:{id:1}},{requestId,stage:"failed"})).toBeNull()
})

// ── REQ-234 `#1531` ─────────────────────────────────────────────────────────────────────────

/** 两段式安装(授权暂停 → 带全部需确认项重驱),与 Hub / 确认框守望者同一出站形状。 */
async function installTwice(intent: { catalogId: string; scope: { scope: string; projectDir?: string }; grants?: { secrets?: Record<string, string> } }) {
  const result = await handlers.get("ext-install-catalog")!({ sender: { id: 1 } }, { catalogId: intent.catalogId, scope: intent.scope }) as Record<string, unknown>
  // U-27: on at once, also while a declared secret is still missing (待配置).
  expect("installedDisabled" in result).toBe(false)
  expect(result).toMatchObject({ ok: true })
  if (intent.grants?.secrets) expect(await handlers.get("ext-save-package-secrets")!({ sender: { id: 1 } }, { packageId: intent.catalogId, secrets: intent.grants.secrets })).toMatchObject({ ok: true })
  expect(await handlers.get("ext-set-package-state")!({ sender: { id: 1 } }, { packageId: intent.catalogId, state: "enabled", ...(intent.scope.projectDir ? { projectDir: intent.scope.projectDir } : {}) })).toMatchObject({ ok: true })
  return result
}

// #1529 审计 Minor ③:项目作用域提交成功 ⇒ 只请 ext 重载**该项目目录**(items 带 project 作用域),不是 global。
test("#1531:项目作用域安装 ⇒ 发往 ext 的是 { scope:{ directory }, items:[{ scope:'project' }] }", async () => {
  const projectDir = join(root, "project-a")
  mkdirSync(join(projectDir, PROJECT_HIDDEN_DIR), { recursive: true })
  const result = await installTwice({ catalogId: projectEntry.id, scope: { scope: "project", projectDir } })
  expect(result.ok, JSON.stringify(result)).toBe(true)
  // MCP installation is live; an explicit project reload still preserves the scoped envelope.
  expect(await handlers.get("ext-reload-request")!({ sender: { id: 1 } }, { origin: "ledger-commit", scope: { directory: projectDir }, items: [{ id: projectEntry.id, scope: "project" }], reason: "project scope check" })).toMatchObject({ ok: true })
  expect(toSidecar.at(-1)).toMatchObject({
    type: "codepuppy.reload.request",
    scope: { directory: projectDir },
    items: [{ id: projectEntry.id, scope: "project" }],
  })
})

// 基线 §2.4 的金丝雀端到端(I2):agent 的 codepuppy_hub_install(**生产** ext 工具)经 parentPort 形状的消息接到**真** main 分发;
// main 受理请求并通过统一入口提交;工具不通过审批运输安装参数。
// 金丝雀值在工具参数、工具输出与 metadata、审批请求载荷、parentPort 双向全部消息、发往 ext 的重载请求里 **零命中**;
// 对照组:同一个值在 main 落盘的密钥文件里**必须命中**(证明这把 grep 看得见它)。
test("A3 canary stays in main secret files while the production tool/bridge/main chain installs without approval transport", async () => {
 const {createHubBridge}=await import("../../ext/src/hub-bridge")
 const {createHubTools}=await import("../../ext/src/hub-tools")
 const value="REQ234_AGENT_CANARY_7b31e0d4"
 // Account setup uses the existing main-owned secret writer; no secret enters the chat tool.
 expect((await installTwice({catalogId:canaryEntry.id,scope:{scope:"global"},grants:{secrets:{DSN:value}}})).ok).toBe(true)
 const wire:unknown[]=[]
 const listeners:Array<(event:{data:unknown})=>void>=[]
 const bridge=createHubBridge({postMessage:message=>{wire.push(message);codepuppySidecar.receive(message,reply=>{wire.push(reply);for(const listener of listeners)listener({data:reply})}, unexpectedSidecarCall, unexpectedSidecarCall)},on:(_event,listener)=>{listeners.push(listener)}},{log:()=>{}})
 const asks:unknown[]=[]
 const context={location:{directory:join(root,"workspace")},permission:{assert:async(input:unknown)=>{asks.push(input);throw Error("chat must not assert")}}}
 const ctx={sessionID:"ses_canary",messageID:"msg_canary",agent:"build",id:"call_canary",signal:new AbortController().signal,progress:async()=>{}}
 const args={id:canaryEntry.id}
 // I-10:执行闸的那一次审批由生产 policy.askInstall 承接(plugin-host.test.ts 的 I-10 用例判);这里记下它被调用、视为已允许,
 // 它收到的调用身份同样进金丝雀扫描面。
 const approvals:unknown[]=[]
 const install=createHubTools(bridge,context as never,async call=>void approvals.push(call)).find(tool=>tool.name==="codepuppy_hub_install")!
 const result=await install.execute(args,ctx as never)
 expect(asks).toEqual([])
 expect(approvals).toEqual([{sessionID:"ses_canary",messageID:"msg_canary",id:"call_canary"}])
 expect(result).toMatchObject({metadata:{packageId:canaryEntry.id,stage:"committed"}})
 for(const surface of [args,result,asks,approvals,wire,toSidecar])expect(JSON.stringify(surface)).not.toContain(value)
 expect(wire.some(message=>(message as {type:string}).type==="codepuppy.hub.install.request")).toBe(true)
 expect(wire.some(message=>(message as {type:string}).type==="codepuppy.hub.request.reply")).toBe(true)
 expect(await bridge.packageAuthorization("not-in-ledger")).toMatchObject({ok:false})
 const hits:string[]=[]
 const walk=(dir:string):void=>{for(const item of readdirSync(dir,{withFileTypes:true})){const path=join(dir,item.name);if(item.isDirectory())walk(path);else if(readFileSync(path).includes(value))hits.push(path)}}
 walk(root)
 expect(hits.length).toBeGreaterThan(0)
 expect(hits.every(path=>path.startsWith(join(root, "user-data", "credentials") + "/")),JSON.stringify(hits)).toBe(true)
})


test("BC1 renderer source query and sidecar share main IDs, and search selection uses the source entry", async () => {
 const {fixtureFetch}=await import("../test-fixtures/plugin-helper/source-fetch")
 const fetchSpy=spyOn(globalThis,"fetch").mockImplementation(fetchStub(fixtureFetch))
 try {
  const search=handlers.get("ext-sources-search")
  expect(search).toBeFunction()
  for (const [query, id, kind] of [["playwright", "mcp:playwright", "mcp"], ["mcp-builder", "skill:mcp-builder", "skill"], ["bug-triage", "agent:bug-triage", "agent"], ["supabase", "package:supabase", "plugin"]]) {
    const result = await search!({sender:{id:1}}, query) as import("../src/main/plugin-sources").SourceSearchResultV1
    expect(result.candidates.find(candidate => candidate.id === id)).toMatchObject({kind})
  }
  const before=await search!({sender:{id:1}},"context7") as import("../src/main/plugin-sources").SourceSearchResultV1
  const candidate=before.candidates.find(candidate=>candidate.source==="claude-marketplace")!
  expect(candidate).toBeDefined()
  expect(candidate.installed).toBeUndefined()
  const replies:unknown[]=[]
  codepuppySidecar.receive({type:"codepuppy.sources.search.request",id:819,directory:root,query:"context7"}, reply=>replies.push(reply), unexpectedSidecarCall, unexpectedSidecarCall)
  for(let n=0;n<200&&!replies.length;n++)await Bun.sleep(5)
  expect(replies).toMatchObject([{type:"codepuppy.sources.search.reply",result:{candidates:[{id:candidate.id}]}}])
  const installed=await handlers.get("ext-install-from-source")!({sender:{id:1}},{requestId:"bc1_search_install",source:{kind:"candidate",candidateId:candidate.id},effect:{kind:"all-projects"},via:"hub"}) as import("../../ext/host/shared/plugin-install").InstallOutcomeV1
  expect(installed).toMatchObject({ok:true,packageId:"claude:context7"})
  const after=await search!({sender:{id:1}},"context7") as typeof before
  expect(after.candidates.find(item=>item.id===candidate.id)?.installed).toEqual({packageId:"claude:context7",enabled:true})
 } finally {fetchSpy.mockRestore()}
})


test("BC1 real formal GitHub identity wins for both chat and source plus without a second external package",async()=>{
 const verified=verifyCatalogSnapshot(signedSnapshot as SignedCatalogSnapshot,"stable",Date.parse("2026-12-02T12:00:00.000Z"))
 if(!verified)throw Error("Signed producer fixture failed verification")
 const formal=verified.catalog
 const {fixtureFetch}=await import("../test-fixtures/plugin-helper/source-fetch")
 const fetchSpy=spyOn(globalThis,"fetch").mockImplementation(fetchStub(fixtureFetch))
 catalogOverride=formal
 try {
  const search=handlers.get("ext-sources-search")!
  const found=await search({sender:{id:1}},"github") as import("../src/main/plugin-sources").SourceSearchResultV1
  const candidate=found.candidates.find(candidate=>candidate.source==="claude-marketplace"&&candidate.name==="github")!
  expect(candidate.sameAs).toBe("package:github")
  const replies:unknown[]=[]
  codepuppySidecar.receive({type:"codepuppy.hub.install.request",id:820,requestId:"bc1_catalog_chat",directory:root,sessionID:"bc1_session",agent:"build",ref:{kind:"id",id:candidate.id},scope:"all-projects"},reply=>replies.push(reply), unexpectedSidecarCall, unexpectedSidecarCall)
  expect(replies).toMatchObject([{accepted:true}])
  let record:import("../../ext/host/main/codepuppy-sidecar-messages").HubRequestRecord|null=null
  for(let n=0;n<400;n++){record=await handlers.get("ext-hub-request")!({sender:{id:1}},"bc1_catalog_chat") as import("../../ext/host/main/codepuppy-sidecar-messages").HubRequestRecord|null;if(record?.stage!=="submitted")break;await Bun.sleep(5)}
  expect(record?.outcome).toMatchObject({ok:true,packageId:"package:github",resolvedToCatalog:"package:github"})
  const selected=await handlers.get("ext-install-from-source")!({sender:{id:1}},{requestId:"bc1_catalog_plus",source:{kind:"candidate",candidateId:candidate.id},effect:{kind:"all-projects"},via:"hub"})
  expect(selected).toMatchObject({ok:true,packageId:"package:github",resolvedToCatalog:"package:github"})
  const state=await handlers.get("ext-installed-packages")!({sender:{id:1}}) as import("../src/preload/types").InstalledPackagesResultV1
  expect(state.ok).toBe(true)
  if(!state.ok)throw Error(state.reason)
  expect(state.packages.filter(pack=>pack.packageId==="package:github")).toHaveLength(1)
  expect(state.packages.find(pack=>pack.packageId==="package:github")?.version).toBe(formal.usable.find(item=>item.manifest.id==="package:github")!.manifest.version)
  // #2000: GitHub's connector is a hosted server, so the install card's badge reads 云端 (same fact as the search result).
  expect(state.packages.find(pack=>pack.packageId==="package:github")?.runs).toBe("cloud")
  expect(state.packages.some(pack=>pack.source?.kind==="marketplace"&&pack.source.entryName==="github")).toBe(false)
 } finally {catalogOverride=undefined;fetchSpy.mockRestore()}
})


test("BC2a.2 main picker captures a whole package without exposing its path or writing before selection", async () => {
 const {captureFixture}=await import("../test-fixtures/plugin-helper/fixture")
 const {createHash}=await import("node:crypto")
 const capture=await captureFixture("plugins/frontend-design")
 const directory=join(root,"picked-frontend")
 for(const node of capture.nodes)if(node.kind==="file"){
  const path=join(directory,node.path);mkdirSync(join(path,".."),{recursive:true});await Bun.write(path,await capture.readFile(node.path))
 }
 const digest=()=>capture.nodes.filter(node=>node.kind==="file").map(node=>createHash("sha256").update(readFileSync(join(directory,node.path))).digest("hex"))
 const before=digest()
 const list=()=>handlers.get("ext-installed-packages")!({sender:{id:1}})
 const old=await list()
 const prepare=handlers.get("ext-prepare-plugin-source")
 expect(prepare).toBeFunction()
 pickedDirectory=directory
 try {
  const result=await prepare!({sender:{id:1}},{kind:"folder"}) as {ok:true;prepared:{kind:string;candidateId:string;displayName:string}}
  expect(result).toMatchObject({ok:true,prepared:{kind:"package",displayName:"frontend-design"}})
  expect(result.prepared.candidateId).toMatch(/^cand_/)
  expect(JSON.stringify(result)).not.toContain(directory)
  expect(JSON.stringify(result)).not.toContain("SKILL.md")
  expect(await list()).toEqual(old)
  const outcome=await handlers.get("ext-install-from-source")!({sender:{id:1}},{requestId:"bc2a_folder_entry",source:{kind:"folder"},effect:{kind:"all-projects"},via:"hub"})
  expect(outcome).toMatchObject({ok:true,packageId:"local:frontend-design",source:{kind:"local-folder"}})
  expect(digest()).toEqual(before)
 } finally {pickedDirectory=undefined}
 const after=await list()
 expect(await prepare!({sender:{id:1}},{kind:"folder"})).toMatchObject({ok:false,canceled:true})
 expect(await list()).toEqual(after)
 expect(await prepare!({sender:{id:1}},{kind:"folder",path:directory})).toMatchObject({ok:false})
})

test("BC2a.2 Git market transport prepares real choices; only the selected entry reaches the installer",async()=>{
 const {fixtureFetch}=await import("../test-fixtures/plugin-helper/source-fetch")
 const fetchSpy=spyOn(globalThis,"fetch").mockImplementation(fetchStub(url=>fixtureFetch(String(url).replace("/tar.gz/HEAD","/tar.gz/refs/heads/main"))))
 try {
  const list=()=>handlers.get("ext-installed-packages")!({sender:{id:1}})
  const before=await list()
  const prepared=await handlers.get("ext-prepare-plugin-source")!({sender:{id:1}},{kind:"git",url:"https://github.com/anthropics/claude-plugins-official"}) as {ok:true;prepared:{kind:string;entries:{id:string;displayName:string;source:string}[]}}
  expect(prepared).toMatchObject({ok:true,prepared:{kind:"marketplace"}})
  expect(prepared.prepared.entries.length).toBeGreaterThan(300)
  const selected=prepared.prepared.entries.find(entry=>entry.displayName==="context7")!
  expect(selected.source).toBe("claude-marketplace")
  expect(await list()).toEqual(before)
  const outcome=await handlers.get("ext-install-from-source")!({sender:{id:1}},{requestId:"bc2a_market_selected",source:{kind:"candidate",candidateId:selected.id},effect:{kind:"all-projects"},via:"hub"})
  expect(outcome).toMatchObject({ok:true,packageId:"claude:context7"})
  const after=await list() as {ok:true;packages:{packageId:string}[]}
  const previous=before as typeof after
  expect(after.packages.filter(pack=>pack.packageId!=="claude:context7")).toEqual(previous.packages.filter(pack=>pack.packageId!=="claude:context7"))
  expect(after.packages.filter(pack=>pack.packageId==="claude:context7")).toHaveLength(1)
 }finally{fetchSpy.mockRestore()}
})


test("BC2b old Hub skill import and plugin confirmation transports are retired",()=>{
 for(const channel of ["ext-import-skill-folder","ext-import-skill-git","ext-import-claude-plugin-preview","ext-import-claude-plugin-cancel","ext-import-claude-plugin-confirm"])
  expect(handlers.has(channel),channel).toBe(false)
 expect(handlers.has("ext-import-agent-confirm")).toBe(true)
 expect(handlers.has("ext-install-from-source")).toBe(true)
})

test("BC2b ordinary reload transport stays active after old import transports retire",async()=>{
 const reload=handlers.get("ext-reload-request")
 expect(reload).toBeFunction()
 const result=await reload!({sender:{id:1}},{origin:"ledger-commit",scope:"global",items:[],reason:"normal reload after local import retirement"})
 expect(result).toMatchObject({ok:true})
 expect((result as {generation:number}).generation).toBeGreaterThan(0)
})


test("BC3 production account save re-applies the same standalone MCP package and reads its saved state without a Location reload",async()=>{
 const {fixtureFetch}=await import("../test-fixtures/plugin-helper/source-fetch")
 const fetchSpy=spyOn(globalThis,"fetch").mockImplementation(fetchStub(fixtureFetch))
 try{
  const found=await handlers.get("ext-sources-search")!({sender:{id:1}},"io.github.github/github-mcp-server") as import("../src/main/plugin-sources").SourceSearchResultV1
  const candidate=found.candidates.find(candidate=>candidate.source==="mcp-registry")!
  expect(candidate).toBeDefined()
  const result=await handlers.get("ext-install-from-source")!({sender:{id:1}},{requestId:"bc3_registry_account_install",source:{kind:"candidate",candidateId:candidate.id},effect:{kind:"all-projects"},via:"hub"}) as import("../../ext/host/shared/plugin-install").InstallOutcomeV1
  expect(result.ok,JSON.stringify(result)).toBe(true)
  if(!result.ok)throw Error(result.detail)
  await settlePackageRuntime()
  const read=()=>handlers.get("ext-package-authorization")!({sender:{id:1}},result.packageId) as Promise<import("../src/shared/package-admission").PackageAuthorizationResultV1>
  const pending=await read()
  expect(pending).toMatchObject({ok:true,items:[{kind:"secret",saved:false}]})
  if(!pending.ok)throw Error(pending.reason)
  const item=pending.items.find(item=>item.kind==="secret")!
  const before=credentialActivations.length
  const reloads=toSidecar.filter(message=>message.type==="codepuppy.reload.request").length
  const saved=await handlers.get("ext-save-package-secrets")!({sender:{id:1}},{packageId:result.packageId,secrets:{[item.prerequisiteId]:"bc3-production-invalid-token"}})
  expect(saved).toMatchObject({ok:true})
  expect(credentialActivations.slice(before)).toEqual([managedMcpNamesOf(codepuppyGlobalRoot(), result.packageId)])
  expect(credentialActivations.slice(before)[0]?.length).toBeGreaterThan(0)
  expect(toSidecar.filter(message=>message.type==="codepuppy.reload.request")).toHaveLength(reloads)
  expect(await read()).toMatchObject({ok:true,packageId:result.packageId,items:[{saved:true}]})
  expect(JSON.stringify(toSidecar)).not.toContain("bc3-production-invalid-token")
 }finally{fetchSpy.mockRestore()}
})


// secrets design v3.6 §4.3.2 (c): the account save returns only after the engine acknowledged the table holding the new
// token. The package is off here: a disable never waits in convergence, so only the save entry's own wait holds it.
test("the account save returns only after the engine acknowledged the table with the new token",async()=>{
 const {fixtureFetch}=await import("../test-fixtures/plugin-helper/source-fetch")
 const {attachCredentialPublication}=await import("../../ext/host/main/sidecar-credentials")
 const {buildCredentialTable}=await import("../src/main/codepuppy-credential-table")
 const fetchSpy=spyOn(globalThis,"fetch").mockImplementation(fixtureFetch as typeof fetch)
 const sent:Array<{revision:number;credentials:Record<string,{value:string}>}>=[]
 let port: ReturnType<typeof attachCredentialPublication> | undefined
 try{
  const found=await handlers.get("ext-sources-search")!({sender:{id:1}},"io.github.github/github-mcp-server") as import("../src/main/plugin-sources").SourceSearchResultV1
  const candidate=found.candidates.find(candidate=>candidate.source==="mcp-registry")!
  const result=await handlers.get("ext-install-from-source")!({sender:{id:1}},{requestId:"registered_token_save",source:{kind:"candidate",candidateId:candidate.id},effect:{kind:"all-projects"},via:"hub"}) as import("../../ext/host/shared/plugin-install").InstallOutcomeV1
  if(!result.ok)throw Error(result.detail)
  await settlePackageRuntime()
  expect(await handlers.get("ext-set-package-state")!({sender:{id:1}},{packageId:result.packageId,state:"disabled"})).toMatchObject({ok:true})
  await settlePackageRuntime()
  const pending=await handlers.get("ext-package-authorization")!({sender:{id:1}},result.packageId) as import("../src/shared/package-admission").PackageAuthorizationResultV1
  if(!pending.ok)throw Error(pending.reason)
  const item=pending.items.find(item=>item.kind==="secret")!
  port=attachCredentialPublication({table:()=>buildCredentialTable(join(root,"user-data"),()=>{}),post:message=>void sent.push(message as never)})
  const token="REGISTERED_PACKAGE_TOKEN_CANARY"
  sent.length=0
  let returned=false
  const saving=Promise.resolve(handlers.get("ext-save-package-secrets")!({sender:{id:1}},{packageId:result.packageId,secrets:{[item.prerequisiteId]:token}})).then(value=>{returned=true;return value})
  for(let turn=0;turn<300&&!sent.length;turn++)await new Promise(resolve=>setTimeout(resolve,10))
  expect(sent.some(message=>Object.values(message.credentials).some(entry=>entry.value===token))).toBe(true)
  await new Promise(resolve=>setTimeout(resolve,200))
  expect(returned).toBe(false)
  expect(port!.receive({type:"credentials.published",revision:sent.at(-1)!.revision})).toBe(true)
  expect(await saving).toMatchObject({ok:true})
 }finally{port?.detach();fetchSpy.mockRestore()}
})

test("R14 B3 current Registry package account state crosses the real tool bridge and matches renderer state", async () => {
 const {fixtureFetch}=await import("../test-fixtures/plugin-helper/source-fetch")
 const {createHubBridge}=await import("../../ext/src/hub-bridge")
 const fetchSpy=spyOn(globalThis,"fetch").mockImplementation(fetchStub(fixtureFetch))
 try {
  const result=await handlers.get("ext-sources-search")!({sender:{id:1}},"io.github.github/github-mcp-server") as import("../src/main/plugin-sources").SourceSearchResultV1
  const candidate=result.candidates.find(item=>item.source==="mcp-registry")!
  expect(candidate).toBeDefined()
  const installed=await handlers.get("ext-install-from-source")!({sender:{id:1}},{requestId:"r14_account_package",source:{kind:"candidate",candidateId:candidate.id},effect:{kind:"all-projects"},via:"hub"}) as import("../../ext/host/shared/plugin-install").InstallOutcomeV1
  expect(installed.ok).toBe(true)
  if(!installed.ok)throw Error(installed.code)
  const wire:unknown[]=[]
  const listeners:Array<(event:{data:unknown})=>void>=[]
  const bridge=createHubBridge({postMessage:message=>{wire.push(message);codepuppySidecar.receive(message,reply=>{wire.push(reply);listeners.forEach(listener=>listener({data:reply}))}, unexpectedSidecarCall, unexpectedSidecarCall)},on:(_event,listener)=>{listeners.push(listener)}},{log:()=>{}})
  const read=()=>handlers.get("ext-package-authorization")!({sender:{id:1}},installed.packageId)
  const before=await bridge.packageAuthorization(installed.packageId)
  expect(await read()).toEqual(before)
  expect(before).toMatchObject({ok:true,packageId:installed.packageId,items:[{kind:"secret"}]})
  if(!before.ok)throw Error("current package declarations unavailable")
  const secret=before.items.find(item=>item.kind==="secret")!
  const value="R14_DECLARED_PACKAGE_TOKEN_CANARY"
  expect(await handlers.get("ext-save-package-secrets")!({sender:{id:1}},{packageId:installed.packageId,secrets:{[secret.prerequisiteId]:value}})).toMatchObject({ok:true})
  expect(await bridge.packageAuthorization(installed.packageId)).toMatchObject({ok:true,items:[{kind:"secret",saved:true}]})
  expect(await read()).toEqual(await bridge.packageAuthorization(installed.packageId))
  expect(await bridge.packageAuthorization("not-in-ledger")).toMatchObject({ok:false})
  expect(JSON.stringify(wire)).not.toContain(value)
  expect(JSON.stringify(wire)).not.toContain("{file:")
  expect(JSON.stringify(wire)).not.toContain("declarations")
 }finally{fetchSpy.mockRestore()}
})

test("I-07 a Git source that cannot be read reports the status it failed with, not a generic failure", async () => {
 const fetchSpy=spyOn(globalThis,"fetch").mockImplementation(fetchStub(async()=>new Response("missing",{status:404})))
 try{
  expect(await handlers.get("ext-prepare-plugin-source")!({sender:{id:1}},{kind:"git",url:"https://github.com/acme/missing"})).toEqual({ok:false,detail:"Source returned HTTP 404"})
 }finally{fetchSpy.mockRestore()}
})

test("I-07 a GitHub owner/repo shorthand and a #branch prepare from that revision of the repository", async () => {
 const {fixtureFetch}=await import("../test-fixtures/plugin-helper/source-fetch")
 const fetched:string[]=[]
 const fetchSpy=spyOn(globalThis,"fetch").mockImplementation(fetchStub(url=>{fetched.push(String(url));return fixtureFetch(String(url).replace(/\/tar\.gz\/(HEAD|main)$/,"/tar.gz/refs/heads/main"))}))
 try{
  const prepare=(url:string)=>handlers.get("ext-prepare-plugin-source")!({sender:{id:1}},{kind:"git",url}) as Promise<import("../src/main/plugin-sources").PreparePluginSourceResultV1>
  expect(await prepare("anthropics/claude-plugins-official")).toMatchObject({ok:true,prepared:{kind:"marketplace"}})
  expect(fetched.some(url=>url.endsWith("/anthropics/claude-plugins-official/tar.gz/HEAD"))).toBe(true)
  fetched.length=0
  expect(await prepare("https://github.com/anthropics/claude-plugins-official/tree/main/external_plugins/context7")).toMatchObject({ok:true,prepared:{kind:"package",displayName:"context7"}})
  expect(fetched.some(url=>url.endsWith("/anthropics/claude-plugins-official/tar.gz/main"))).toBe(true)
  fetched.length=0
  expect(await prepare("anthropics/claude-plugins-official#main")).toMatchObject({ok:true,prepared:{kind:"marketplace"}})
  expect(fetched.some(url=>url.endsWith("/anthropics/claude-plugins-official/tar.gz/main"))).toBe(true)
  expect(await prepare("anthropics")).toEqual({ok:false,detail:"This address is not a supported Git repository"})
 }finally{fetchSpy.mockRestore()}
})

test("R14 source progress is sent only to its correlated renderer request", async () => {
 const {fixtureFetch}=await import("../test-fixtures/plugin-helper/source-fetch")
 const fetchSpy=spyOn(globalThis,"fetch").mockImplementation(fetchStub(fixtureFetch))
 try{
  const progress:unknown[]=[]
  const result=await handlers.get("ext-sources-search")!({sender:{id:1,send:(...args:unknown[])=>progress.push(args)}} as never,"context7","r14_search_progress")
  expect(progress.length).toBeGreaterThan(0)
  expect(progress.every(message=>Array.isArray(message)&&message[0]==="ext-sources-search-progress"&&message[1]==="r14_search_progress")).toBe(true)
  expect((progress.at(-1) as unknown[])[2]).toEqual(result)
 }finally{fetchSpy.mockRestore()}
})

test("R14 B6 all previously allowed Git forges prepare a whole real MCP package and clean their clone", async () => {
 const processModule=await import("node:child_process")
 const {captureFixture}=await import("../test-fixtures/plugin-helper/fixture")
 const {existsSync,writeFileSync}=await import("node:fs")
 const capture=await captureFixture("external_plugins/playwright")
 const files=await Promise.all(capture.nodes.filter(node=>node.kind==="file").map(async node=>({path:node.path,bytes:await capture.readFile(node.path)})))
 const cloned:string[]=[],directories:string[]=[]
 // Routing variants use real pinned plugin bytes, not claims that these forge mirrors exist.
 // execFile is overloaded per encoding; this stub only serves the git clone call shape.
 const clone=spyOn(processModule,"execFile").mockImplementation(Object.assign((command:string,args?:unknown,_options?:unknown,callback?:unknown)=>{
  if(command!=="git"||!Array.isArray(args)||typeof callback!=="function")throw Error("unexpected clone boundary")
  cloned.push(String(args.at(-2)));const target=String(args.at(-1));directories.push(target)
  for(const file of files){const dest=join(target,file.path);mkdirSync(join(dest,".."),{recursive:true});writeFileSync(dest,file.bytes)}
  // A real clone leaves its checked-out commit in .git; main records it as the package's provenance.
  mkdirSync(join(target,".git"),{recursive:true});writeFileSync(join(target,".git","HEAD"),"0123456789abcdef0123456789abcdef01234567\n")
  callback(null,"","");return {} as never
 },{__promisify__:processModule.execFile.__promisify__}))
 const previousCatalog=catalogOverride
 catalogOverride={...defaultCatalog,usable:[]}
 try{
  let selected=""
  for(const host of ["gitlab.com","bitbucket.org","codeberg.org","git.sr.ht"]){
   const result=await handlers.get("ext-prepare-plugin-source")!({sender:{id:1}},{kind:"git",url:`https://${host}/anthropics/claude-plugins-official`}) as import("../src/main/plugin-sources").PreparePluginSourceResultV1
   expect(result).toMatchObject({ok:true,prepared:{kind:"package",displayName:"playwright"}})
   if(result.ok&&result.prepared.kind==="package")selected=result.prepared.candidateId
  }
  expect(cloned).toHaveLength(4)
  expect(directories.every(directory=>!existsSync(directory))).toBe(true)
  expect(await handlers.get("ext-install-from-source")!({sender:{id:1}},{requestId:"r14_forge_package",source:{kind:"candidate",candidateId:selected},effect:{kind:"all-projects"},via:"hub"})).toMatchObject({ok:true,source:{kind:"git",commit:"0123456789abcdef0123456789abcdef01234567"},installed:[{kind:"mcp",sourceName:"playwright"}]})
  const before=cloned.length
  expect(await handlers.get("ext-prepare-plugin-source")!({sender:{id:1}},{kind:"git",url:"https://localhost/private"})).toMatchObject({ok:false})
  expect(cloned).toHaveLength(before)
 }finally{catalogOverride=previousCatalog;clone.mockRestore()}
})

test("R14 A7 main source installs the real bundled agent on, without forced activation", async () => {
 catalogOverride=defaultCatalog
 try {
  const before=toSidecar.filter(message=>message.type==="codepuppy.reload.request").length
  expect(await handlers.get("ext-install-from-source")!({sender:{id:1}},{requestId:"r14_native_agent_reload",source:{kind:"catalog",catalogId:"package:dev-kit"},effect:{kind:"all-projects"},via:"chat"})).toMatchObject({ok:true,packageId:"package:dev-kit"})
  const { installedPackages } = await import("../src/main/packages-store/queries")
  // `#1889`: the bundled code-reviewer agent ships inside the first-party dev kit.
  const devKit = installedPackages().find(pkg => pkg.manifest.id === "package:dev-kit")
  expect(devKit?.manifest.entries.some(entry => entry.kind === "agent" && entry.sourceName === "code-reviewer")).toBe(true)
  expect(devKit?.enabled).toBe(true)
  expect(toSidecar.filter(message=>message.type==="codepuppy.reload.request").slice(before).every(request=>!request.force)).toBe(true)
 } finally { catalogOverride=undefined }
})

for(const source of ["created","project"] as const)test("R14 A9 renderer cannot submit "+source+" writes", async () => {
 const {fixtureFetch}=await import("../test-fixtures/plugin-helper/source-fetch")
 const {captureFixture}=await import("../test-fixtures/plugin-helper/fixture")
 const fetchSpy=spyOn(globalThis,"fetch").mockImplementation(fetchStub(fixtureFetch))
 try{
  const search=await pluginSources.searchSources("r14-own-review")
  expect(search.sources.every(source=>source.status==="ok")).toBe(true)
  const capture=await captureFixture("plugins/frontend-design")
  const skill=new TextDecoder().decode(await capture.readFile("skills/frontend-design/SKILL.md")).replaceAll("frontend-design","r14-own-review")
  const project=join(root,"r14-renderer-project");mkdirSync(project,{recursive:true})
  const request={requestId:"r14_renderer_"+source,via:"hub",effect:source==="project"?{kind:"project",directory:project}:{kind:"all-projects"},source:source==="created"?{kind:"created",draft:{searchId:search.searchId,name:"r14-own-review",description:"Review notes",files:[{path:"skills/r14-own-review/SKILL.md",text:skill}]}}:{kind:"catalog",catalogId:chatEntry.id}}
  const before=await handlers.get("ext-installed-packages")!({sender:{id:1}})
  expect(await handlers.get("ext-install-from-source")!({sender:{id:1}},request)).toMatchObject({ok:false,code:"unknown-id"})
  expect(await handlers.get("ext-installed-packages")!({sender:{id:1}})).toEqual(before)
  expect(readdirSync(project)).toEqual([])
 }finally{fetchSpy.mockRestore()}
})

for(const kind of ["catalog","candidate"] as const)test("R14 B8 submitted "+kind+" content completion keeps its main-owned display name before runtime settles",async()=>{
 const {fixtureFetch}=await import("../test-fixtures/plugin-helper/source-fetch")
 const fetchSpy=spyOn(globalThis,"fetch").mockImplementation(fetchStub(fixtureFetch))
 const candidate=(await pluginSources.searchSources("context7")).candidates.find(candidate=>candidate.source==="claude-marketplace")!
 const id=kind==="catalog"?chatEntry.id:candidate.id
 const name=kind==="catalog"?chatEntry.displayName:candidate.displayName
 expect(name).not.toBe(id)
 const entered=Promise.withResolvers<void>(),release=Promise.withResolvers<void>()
 const requestId="r14_named_"+kind
 heldRuntime={entered:()=>entered.resolve(),release:release.promise}
 try{
  codepuppySidecar.receive({type:"codepuppy.hub.install.request",id:901,requestId,directory:join(root,"workspace"),sessionID:"ses_name",agent:"build",ref:{kind:"id",id},scope:"all-projects"},()=>{}, unexpectedSidecarCall, unexpectedSidecarCall)
  await entered.promise
  expect(handlers.get("ext-hub-request")!({sender:{id:1}},requestId)).toMatchObject({stage:"committed",displayName:name})
 }finally{
  release.resolve();heldRuntime=undefined
  for(let n=0;n<100;n++){
   const record=handlers.get("ext-hub-request")!({sender:{id:1}},requestId) as {stage:string}
   if(record.stage!=="submitted")break
   await Bun.sleep(10)
  }
  fetchSpy.mockRestore()
 }
})


test("an explicit package off immediately after content completion cancels its queued default activation", async () => {
 const {captureFixture}=await import("../test-fixtures/plugin-helper/fixture")
 const {fixtureFetch}=await import("../test-fixtures/plugin-helper/source-fetch")
 const {readPackageLedgerStateV1}=await import("../src/main/packages-store/queries")
 const fetchSpy=spyOn(globalThis,"fetch").mockImplementation(fetchStub(fixtureFetch))
 try {
  const prepared=await pluginSources.prepareCapture(await captureFixture("external_plugins/context7"))
  if(prepared.kind!=="package")throw Error("expected real package")
  const result=await handlers.get("ext-install-from-source")!({sender:{id:1}},{requestId:"off_before_default_activation",source:{kind:"candidate",candidateId:prepared.candidateId},effect:{kind:"all-projects"},via:"hub"}) as import("../../ext/host/shared/plugin-install").InstallOutcomeV1
  if(!result.ok)throw Error(result.detail)
  expect(await handlers.get("ext-set-package-state")!({sender:{id:1}},{packageId:result.packageId,state:"disabled"})).toMatchObject({ok:true})
  await new Promise<void>(resolve=>setImmediate(resolve))
  const state=readPackageLedgerStateV1(codepuppyGlobalRoot())
  if(!state.ok)throw Error(state.reason)
  const graph=state.packageGraphs.find(graph=>graph.packageId===result.packageId)!
  expect([graph.root,...graph.children].map(node=>state.records.find(record=>record.kind===node.kind&&record.name===node.name)!.desiredState)).toEqual(["disabled","disabled"])
 } finally {fetchSpy.mockRestore()}
})


test("source preparation redacts picked paths, clone temp paths, URL credentials, queries and bearer tokens", async () => {
 const processModule=await import("node:child_process")
 const capture=spyOn(pluginSources,"captureFolder").mockImplementation(async directory=>{throw Error("EACCES reading '"+directory+"/private.json' https://audit-user:audit-password@gitlab.com/acme/plugin?token=audit-query bearer audit-token '"+join(tmpdir(),"codepuppy-import-git-audit","private.json")+"'")})
 pickedDirectory=root
 try {
  const result=await handlers.get("ext-prepare-plugin-source")!({sender:{id:1}},{kind:"folder"})
  expect(result).toMatchObject({ok:false})
  expect(JSON.stringify(result)).not.toContain(root)
  for(const privateValue of ["audit-user","audit-password","audit-query","audit-token","codepuppy-import-git-",tmpdir()])expect(JSON.stringify(result)).not.toContain(privateValue)
 } finally {capture.mockRestore();pickedDirectory=undefined}
 const clone=spyOn(processModule,"execFile").mockImplementation(Object.assign((command:string,args?:unknown,_options?:unknown,callback?:unknown)=>{
  if(command!=="git"||!Array.isArray(args)||typeof callback!=="function")throw Error("unexpected clone boundary")
  callback(Error("Cloning into '"+String(args.at(-1))+"'...\nfailed https://audit-user:audit-password@gitlab.com/acme/plugin?token=audit-query bearer audit-token"),"","");return {} as never
 },{__promisify__:processModule.execFile.__promisify__}))
 try {
  const result=await handlers.get("ext-prepare-plugin-source")!({sender:{id:1}},{kind:"git",url:"https://gitlab.com/acme/plugin"})
  expect(result).toMatchObject({ok:false})
  const wire=JSON.stringify(result)
  for(const privateValue of ["codepuppy-import-git-","Cloning into","audit-user","audit-password","audit-query","audit-token",tmpdir()])expect(wire).not.toContain(privateValue)
  expect(wire).toContain("failed")
 }finally{clone.mockRestore()}
})

test("preflight never converts or executes searched and prepared command candidates", async () => {
 const {fixtureFetch}=await import("../test-fixtures/plugin-helper/source-fetch")
 const {fixtureRoot}=await import("../test-fixtures/plugin-helper/fixture")
 const fetchSpy=spyOn(globalThis,"fetch").mockImplementation(fetchStub(fixtureFetch))
 const commands=await import("../src/main/plugin-command-source")
 const locate=spyOn(commands,"locateCommandSource").mockImplementation(async()=>{throw Error("must never run")})
 const processModule=await import("node:child_process")
 const exec=spyOn(processModule,"spawn").mockImplementation(()=>{throw Error("preflight must never execute sandbox-exec")})
 try {
  const searched=await pluginSources.searchSources("xcode")
  const prepared=await pluginSources.prepareCapture(await pluginSources.captureFolder(fixtureRoot))
  if(prepared.kind!=="marketplace")throw Error("expected recorded marketplace")
  const ids=[searched.candidates.find(item=>item.source==="claude-marketplace"&&item.name==="xcode")!.id,prepared.entries.find(item=>item.displayName==="xcode")!.id]
  const conversion=spyOn(pluginSources,"convertCandidate")
  try {
   for(const id of ids)expect(await handlers.get("ext-preflight-package-source")!({sender:{id:1}},id)).toEqual([])
   expect(conversion).not.toHaveBeenCalled()
   expect(locate).not.toHaveBeenCalled()
   expect(exec).not.toHaveBeenCalled()
  }finally{conversion.mockRestore()}
 }finally{fetchSpy.mockRestore();locate.mockRestore();exec.mockRestore()}
})


test("native catalog graphs infer their catalog source and compare entry or catalog versions", async () => {
 expect(await handlers.get("ext-install-from-source")!({sender:{id:1}},{requestId:"native_catalog_update",source:{kind:"catalog",catalogId:chatEntry.id},effect:{kind:"all-projects"},via:"hub"})).toMatchObject({ok:true,packageId:chatEntry.id})
 const {readPackageLedgerStateV1}=await import("../src/main/packages-store/queries")
 const state=readPackageLedgerStateV1(codepuppyGlobalRoot())
 if(!state.ok)throw Error(state.reason)
 try {
  for(const version of ["9999.0.0",undefined]) {
   const item=defaultCatalog.usable.find(item=>item.manifest.id===chatEntry.id)!
   catalogOverride={...defaultCatalog,version:"9999.1.0",usable:[{...item,manifest:{...item.manifest,version}}]}
   expect(await handlers.get("ext-check-package-updates")!({sender:{id:1}},chatEntry.id)).toMatchObject([{packageId:chatEntry.id,status:"available",latest:version??"9999.1.0",upgrade:{kind:"catalog",catalogId:chatEntry.id}}])
  }
 }finally{catalogOverride=undefined}
})

// Integration layer: real IPC registration and handlers with an unavailable SQLite owner.
test.each(["version", "corrupt"])("degraded %s ledger keeps IPC registration alive and rejects writes with a structured error", async kind => {
  await closePackagesStore()
  const file = ledgerFixture.paths.packagesDb
  if (kind === "version") { const db = new DatabaseSync(file); db.exec("PRAGMA journal_mode=DELETE; PRAGMA user_version=99"); db.close() }
  else { const { writeFileSync } = await import("node:fs"); writeFileSync(file, "This file is deliberately not a SQLite database.") }
  const before = readFileSync(file)
  expect(() => initializePackagesStore(join(root, "user-data"), join(root, "runtime-data"), () => {})).toThrow()
  expect(() => registerExtIpcHandlers(join(root, "user-data"), "dev", async () => ({ url: "http://127.0.0.1:39117", username: "opencode", password: "route-password" }), join(root, "home"), undefined, async () => undefined)).not.toThrow()
  const inventory = await handlers.get("ext-inventory-view")!({ sender: { id: 1 } })
  expect(inventory).toMatchObject({ rows: [], warnings: ["扩展记录无法读取"], error: { code: kind === "version" ? "db-version" : "integrity", message: "扩展记录无法读取" } })
  expect(await handlers.get("ext-set-package-state")!({ sender: { id: 1 } }, { packageId: "package:github", state: "enabled" })).toMatchObject({ ok: false, code: kind === "version" ? "db-version" : "integrity", reason: "扩展记录无法读取" })
  expect(await handlers.get("ext-install-package")!({ sender: { id: 1 } }, "package:github")).toMatchObject({ ok: false, code: "transaction-failed" })
  expect(readFileSync(file)).toEqual(before)
})
