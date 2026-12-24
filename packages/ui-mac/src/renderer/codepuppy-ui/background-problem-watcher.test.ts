import type { LaunchSnapshot } from "../../../../util/src/codepuppy-connector-launch"
// `#1687` SPEC-error-message-lifetime v2 AC-01 / AC-05 / AC-06:连不上的工具服务只进「未恢复问题」入口,不弹提示。
// 真挂生产 BackgroundProblemWatcher + ToastViewport + ProblemsEntry(vite 构建同 toast-lifetime.test.ts);
// 状态来源是替身 fetch:`GET /api/mcp` 回当前状态表,`GET /api/event` 是可推送的 SSE 流 —— 走的是
// 观察件真实使用的 SDK 客户端与订阅,不是绕过它们的内部函数。假定时器推进时间。
import { GlobalRegistrator } from "@happy-dom/global-registrator"
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, jest, test } from "bun:test"
import solidPlugin from "vite-plugin-solid"
import { mkdtempSync, readFileSync, rmSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { pathToFileURL } from "node:url"
import { build } from "vite"
import type * as Runtime from "./toast-lifetime-test-runtime"
import { dict as zh } from "../i18n/zh"
import { serverInfoFor } from "../../../test-component/server-info.fixture"

const runtimeDirectory = mkdtempSync(join(tmpdir(), "codepuppy-connector-watcher-"))
await build({
  configFile: false,
  logLevel: "silent",
  plugins: [solidPlugin()],
  build: {
    emptyOutDir: true,
    outDir: runtimeDirectory,
    lib: {
      entry: join(import.meta.dir, "toast-lifetime-test-runtime.tsx"),
      formats: ["es"],
      fileName: () => "toast-lifetime-test-runtime.js",
    },
    rollupOptions: { output: { inlineDynamicImports: true } },
  },
})

GlobalRegistrator.register()
const runtime = (await import(
  pathToFileURL(join(runtimeDirectory, "toast-lifetime-test-runtime.js")).href
)) as typeof Runtime

/** 引擎替身:状态表 + 每次 `GET /mcp` 的时刻 + 可推送的事件流。 */
/** `integrationsAt`:只有这些目录认得这些连接器的集成(只在项目里配置的远程连接器);不给 = 每个目录都认得。 */
function engine(initial: Record<string, unknown>, options: { integrationsAt?: string[] } = {}) {
  let status = initial
  const statusReads: number[] = []
  /** #2000 F1:每次状态读带的目录(不带 = 引擎为它的临时目录另起一个实例与全部连接器)。 */
  const statusDirectories: Array<string | null> = []
  const auths: string[] = []
  /** 每次集成请求带的目录(#2000 Codex review 2)。 */
  const authDirectories: Array<string | null> = []
  let push: ((type: string, directory: string) => void) | undefined
  const encoder = new TextEncoder()
  const fetch = async (input: RequestInfo | URL, init?: RequestInit) => {
    const request = input instanceof Request ? input : new Request(String(input), init)
    const path = new URL(request.url).pathname
    if (path === "/api/mcp" && request.method === "GET") {
      statusReads.push(Date.now())
      statusDirectories.push(new URL(request.url).searchParams.get("location[directory]"))
      return Response.json({ data: Object.entries(status).map(([name, value]) => ({ name, status: value })) })
    }
    // 2.x 的授权走 integration:列表 → 详情(方法)→ 发起 OAuth → 完成(真实形状见 session-timeline.cases.ts BC4)。
    const integration = path.match(/^\/api\/integration(?:\/mcp_([^/]+))?(\/connect\/oauth(\/attempt)?)?$/)
    if (integration) {
      const directory = new URL(request.url).searchParams.get("location[directory]")
      authDirectories.push(directory)
      const known = !options.integrationsAt || options.integrationsAt.includes(directory ?? "")
      if (!integration[1]) return Response.json({ data: known ? Object.keys(status).map((name) => ({ id: `mcp_${name}`, name, metadata: { source: "mcp" } })) : [] })
      if (!integration[2]) return Response.json({ data: { methods: [{ type: "oauth", id: "oauth" }] } })
      if (!integration[3]) {
        auths.push(decodeURIComponent(integration[1]))
        return Response.json({ data: { attemptID: "attempt", url: "https://auth.example/authorize", instructions: "", mode: "auto", paste: true, time: { created: 1, expires: 2 } } })
      }
      return Response.json({ data: { status: "complete" } })
    }
    if (path === "/api/event") {
      const body = new ReadableStream<Uint8Array>({
        start(controller) {
          push = (type, directory) => controller.enqueue(encoder.encode(`data: ${JSON.stringify({ type, location: { directory }, data: {} })}\n\n`))
        },
      })
      return new Response(body, { headers: { "content-type": "text/event-stream" } })
    }
    return new Response("{}", { status: 404 })
  }
  return {
    server: ((info) => () => info)(serverInfoFor({ baseUrl: "http://127.0.0.1:4096", fetch: fetch as typeof globalThis.fetch })),
    statusReads,
    statusDirectories,
    auths,
    authDirectories,
    set(next: Record<string, unknown>) {
      status = next
    },
    /** 引擎报一次事件(默认:用户在看的目录 /w 的 MCP 变化,观察件据此重读状态)。`location.shutdown` = 这个目录的实例被释放。 */
    emit(type = "mcp.status.changed", directory = "/w") {
      push?.(type, directory)
    },
  }
}

const disposers: Array<() => void> = []
let page = 0
const advance = (ms: number) => jest.advanceTimersByTime(ms)
/** 让出足够多的微任务与 I/O 轮次:SDK 的 fetch → json / SSE 解析都是 promise 链。 */
async function settle() {
  for (let i = 0; i < 40; i++) await Promise.resolve()
}
const toasts = () => [...document.querySelectorAll<HTMLElement>(".a-toast")]
const entry = () => document.querySelector<HTMLButtonElement>(".codepuppy-problems-entry")
const entryLabel = () => entry()?.querySelector(".codepuppy-problems-label")?.textContent
const countLabel = (count: number) => zh["codepuppy.problems.entry"].replace("{{count}}", String(count))
const items = () => [...document.querySelectorAll<HTMLElement>(".codepuppy-problems-item")]
const failed = (name: string) => zh["codepuppy.problems.connectorFailed"].replace("{{name}}", name)
async function openList() {
  entry()!.click()
  await settle()
}

/** `directory`:窗口正在看的那个目录(#2000 K2:窗口给出唯一的一个,观察件只读它);用例没给就是 /w。 */
function mount(source: ReturnType<typeof engine>, directory: () => string | undefined = () => "/w") {
  // 生产里总有一个用户在看的目录(当前会话的,或默认对话目录);用例没给就是默认对话目录 /w。
  ;(window as unknown as { api?: unknown }).api ??= { workspaceDefaultDir: async () => "/w" }
  const host = document.createElement("div")
  document.body.append(host)
  disposers.push(runtime.render(() => runtime.RoutedToastHarness(), host))
  const watcher = document.createElement("div")
  document.body.append(watcher)
  const props = { server: source.server, directory }
  disposers.push(runtime.render(() => runtime.BackgroundProblemWatcher(props), watcher))
}

beforeAll(() => runtime.setLocale("zh"))
beforeEach(() => jest.useFakeTimers())
afterEach(async () => {
  disposers.splice(0).forEach((dispose) => dispose())
  delete (window as unknown as { api?: unknown }).api
  for (const problem of runtime.unresolvedProblems()) runtime.resolveProblem(problem.key)
  runtime.navigateTo(`/page-${++page}`)
  await settle()
  document.body.replaceChildren()
  jest.useRealTimers()
})
afterAll(async () => {
  await GlobalRegistrator.unregister()
  rmSync(runtimeDirectory, { recursive: true, force: true })
})

describe("#1687 v2 connector failures go only to the entry", () => {
  test("AC-01: a disconnected connector is listed without a toast; on reconnect it leaves the entry within 1 s", async () => {
    const source = engine({ feishu: { status: "connected" } })
    mount(source)
    await settle()
    source.emit()
    source.set({ feishu: { status: "failed", error: "spawn ENOENT" } })
    source.emit()
    await settle()
    expect(toasts()).toHaveLength(0)
    expect(entryLabel()).toBe(countLabel(1))
    await openList()
    expect(items()[0]!.querySelector("b")?.textContent).toBe(failed("feishu"))
    expect(items()[0]!.querySelector(".codepuppy-problems-act")?.textContent).toBe(zh["codepuppy.problems.view"])
    advance(30_000)
    await settle()
    expect(toasts(), "a connector failure never pops").toHaveLength(0)
    source.set({ feishu: { status: "connected" } })
    source.emit()
    advance(1_000)
    await settle()
    expect(entry()).toBeNull()
    expect(toasts()).toHaveLength(0)
  })

  test("AC-01: 查看 opens the Customization Center on its connectors page; the item stays until reconnect", async () => {
    const source = engine({ github: { status: "failed" } })
    mount(source)
    await settle()
    runtime.setHubSection("skills")
    await openList()
    items()[0]!.querySelector<HTMLButtonElement>(".codepuppy-problems-act")!.click()
    await settle()
    expect(runtime.hubState()).toEqual({ open: true, section: "connectors" })
    // `#1691` AC-01:「查看」带着这个服务的身份 —— 定位目标正是它在已安装组里的那一行(行如何滚动高亮见 hub-three-pages.cases.ts)。
    expect(runtime.takeHubLocateTarget("mcp:github"), "查看 carries the connector identity to the hub").toBe(true)
    expect(entryLabel()).toBe(countLabel(1))
  })

  test("needs_auth is an attention item whose action signs in; it leaves when the action is taken", async () => {
    const source = engine({ notion: { status: "needs_auth" } })
    mount(source)
    await settle()
    await openList()
    expect(items()[0]!.querySelector("b")?.textContent).toBe(zh["codepuppy.problems.connectorNeedsAuth"].replace("{{name}}", "notion"))
    source.set({ notion: { status: "connected" } })
    items()[0]!.querySelector<HTMLButtonElement>(".codepuppy-problems-act")!.click()
    await settle()
    expect(source.auths).toEqual(["notion"])
    expect(entry()).toBeNull()
  })

  // #2000 Codex review 2: red on d753d3ef7b — the status came from the watched folder but 登录 was sent without one, so the
  // engine looked in its scratch folder, found no such integration, and the error was swallowed.
  test("#2000 登录 signs in in the folder whose status asked for it; a connector only that folder has is found", async () => {
    const source = engine({ notion: { status: "needs_auth" } }, { integrationsAt: ["/w"] })
    mount(source)
    await settle()
    await openList()
    source.set({ notion: { status: "connected" } })
    items()[0]!.querySelector<HTMLButtonElement>(".codepuppy-problems-act")!.click()
    await settle()
    expect(source.auths).toEqual(["notion"])
    expect(source.authDirectories.length).toBeGreaterThan(0)
    expect(source.authDirectories.filter((directory) => directory !== "/w")).toEqual([])
    expect(entry()).toBeNull()
  })

  test("#2000 a sign-in that cannot complete puts the item back in place with why, and 登录 stays on it", async () => {
    const source = engine({ notion: { status: "needs_auth" } }, { integrationsAt: [] })
    mount(source)
    await settle()
    await openList()
    items()[0]!.querySelector<HTMLButtonElement>(".codepuppy-problems-act")!.click()
    await settle()
    await openList()
    expect(items()).toHaveLength(1)
    expect(items()[0]!.querySelector("b")?.textContent).toBe(zh["codepuppy.problems.connectorNeedsAuth"].replace("{{name}}", "notion"))
    expect(items()[0]!.querySelector("small")?.textContent).toBe(zh["codepuppy.ext.mcpAuthFailed"])
    expect(items()[0]!.querySelector(".codepuppy-problems-act")?.textContent).toBe(zh["codepuppy.ext.mcpAuthorize"])
    expect(toasts()).toHaveLength(0)
  })

  test("AC-05: two connectors failing at startup and reconnecting inside the window: no status request, no toast, no mark", async () => {
    runtime.beginStartupQuiet()
    const source = engine({ feishu: { status: "failed" }, github: { status: "failed" } })
    mount(source)
    for (let at = 0; at < 9_000; at += 1_000) {
      await settle()
      expect(source.statusReads, "an MCP status request was made inside the quiet window").toHaveLength(0)
      expect(toasts()).toHaveLength(0)
      expect(entry()).toBeNull()
      advance(1_000)
    }
    source.set({ feishu: { status: "connected" }, github: { status: "connected" } })
    for (let at = 9_000; at < 30_000; at += 1_000) {
      advance(1_000)
      await settle()
      expect(toasts()).toHaveLength(0)
      expect(entry()).toBeNull()
    }
    expect(source.statusReads.length, "the first read happens once the window ends").toBeGreaterThan(0)
  })

  test("a service that is off on purpose is not a problem: user-disabled connectors", async () => {
    // 2.x 引擎对配置 `disabled: true` 的服务报 `{ status: "disabled" }`(packages/core/src/mcp/index.ts 启动 reconcile
    // 与 replaceServer 两处);用户在定制中心关掉的连接器走 disconnect,同样报 `disabled`。(这里两个关掉的服务里有一个叫
    // codepuppy:0.3.0 kill-switch 下的云服务中和条目就是这个名字、这个形状,`#1897` 起不再产生,但用户全局里同名的旧条目照样不算问题。)
    runtime.beginStartupQuiet()
    const source = engine({ codepuppy: { status: "disabled" }, notion: { status: "disabled" }, feishu: { status: "failed" } })
    mount(source)
    advance(10_000)
    await settle()
    expect(source.statusReads.length).toBeGreaterThan(0)
    expect(entryLabel(), "only the genuinely failed connector is listed").toBe(countLabel(1))
    // 用户把正在失败的那一个也关掉 → 它离开入口,入口为空。
    source.set({ codepuppy: { status: "disabled" }, notion: { status: "disabled" }, feishu: { status: "disabled" } })
    source.emit("mcp.status.changed")
    await settle()
    expect(entry()).toBeNull()
    expect(toasts()).toHaveLength(0)
  })

  // `#1897`(ADR-055)退役两条 kill-switch 用例(「withheld 的云服务失败不列」「放开后云服务真失败要列」):桌面不再配云 MCP,
  // main 不再写中和条目,`ext.cloudWithheld` 随之删除;入口里不会再出现名为 codepuppy 的云服务。

  test("AC-06: a connector still failing after the window is listed (count 1, cause and action); no toast", async () => {
    runtime.beginStartupQuiet()
    const start = Date.now()
    const source = engine({ feishu: { status: "failed" } })
    mount(source)
    advance(9_999)
    await settle()
    expect(source.statusReads).toHaveLength(0)
    expect(entry()).toBeNull()
    advance(1)
    await settle()
    expect(source.statusReads[0]! - start).toBe(10_000)
    // #2000 F1(红在 08c18a2c30:不带目录读):状态只按用户在看的目录读。
    expect(source.statusDirectories).toEqual(source.statusReads.map(() => "/w"))
    expect(entryLabel()).toBe(countLabel(1))
    expect(toasts()).toHaveLength(0)
    await openList()
    expect(items()[0]!.querySelector("b")?.textContent).toBe(failed("feishu"))
    expect(items()[0]!.querySelector(".codepuppy-problems-act")).not.toBeNull()
    advance(30_000)
    await settle()
    expect(toasts()).toHaveLength(0)
  })

  // #2000 item 21:空闲回收释放一个目录的实例(引擎发 `location.shutdown`)。这时再读这个目录的连接器状态或包状态,
  // 引擎(`GET /api/mcp`、main 的投影读引擎)就把它连同远端连接器一起重新起来 —— 打包版 20261218T045242:默认目录被回收
  // 98 ms 后又被起来。别的目录的事件也说明不了正在看的这个目录。目录回来了(它的连接器又在报状态)才重读。
  // Codex review of 86e9357844 (Major): main's extension-state notification (reload-coordinator → ext-ipc onStatusChanged) is global;
  // after the folder was released it re-read that folder's package status, and with MCP packages main's projection reads the engine,
  // which rebuilds the folder. The notification is fired here, not just subscribed to.
  test("#2000 a reclaimed folder is not read back up, and another folder's events read nothing", async () => {
    const packageReads: string[] = []
    const statusChanged = new Set<() => void>()
    ;(window as unknown as { api: unknown }).api = {
      workspaceDefaultDir: async () => "/w",
      extensions: {
        status: async (query?: { directory?: string }) => (packageReads.push(query?.directory ?? ""), []),
        onStatusChanged: (listener: () => void) => (statusChanged.add(listener), () => void statusChanged.delete(listener)),
      },
    }
    const source = engine({ github: { status: "failed" } })
    mount(source)
    await settle()
    expect(entryLabel()).toBe(countLabel(1))
    const statusBefore = source.statusReads.length
    const packagesBefore = packageReads.length
    expect(statusBefore).toBeGreaterThan(0)

    source.emit("location.shutdown", "/w")
    source.emit("location.shutdown", "/other")
    source.emit("mcp.status.changed", "/other")
    await settle()
    expect(statusChanged.size, "the watcher listens for main's extension-state notification").toBe(1)
    statusChanged.forEach((listener) => listener())
    await settle()
    expect({ status: source.statusReads.length - statusBefore, packages: packageReads.length - packagesBefore }).toEqual({ status: 0, packages: 0 })
    expect(entryLabel(), "the last known problem stays listed").toBe(countLabel(1))

    source.set({ github: { status: "connected" } })
    source.emit("mcp.status.changed", "/w")
    await settle()
    expect(source.statusDirectories.slice(statusBefore)).toEqual(["/w"])
    expect(packageReads.slice(packagesBefore)).toEqual(["/w"])
    expect(entry()).toBeNull()
    // The folder reported again: the notification reads its package status again.
    statusChanged.forEach((listener) => listener())
    await settle()
    expect(packageReads.slice(packagesBefore)).toEqual(["/w", "/w"])
  })

  // The window rebuilds the folder it shows right after a shutdown (engine-sync view). A folder whose packages carry no
  // connector reports no MCP event when it comes back; any event of its own says its instance is up again, and its package
  // problems (a plugin that failed to load after a reload) must be read then, not only after a connector event.
  test("#2000 a released folder that comes back without a connector event is read again", async () => {
    const packageReads: string[] = []
    const statusChanged = new Set<() => void>()
    ;(window as unknown as { api: unknown }).api = {
      workspaceDefaultDir: async () => "/w",
      extensions: {
        status: async (query?: { directory?: string }) => (packageReads.push(query?.directory ?? ""), []),
        onStatusChanged: (listener: () => void) => (statusChanged.add(listener), () => void statusChanged.delete(listener)),
      },
    }
    const source = engine({})
    mount(source)
    await settle()
    const statusBefore = source.statusReads.length
    const packagesBefore = packageReads.length
    expect(packagesBefore).toBeGreaterThan(0)

    source.emit("location.shutdown", "/w")
    await settle()
    statusChanged.forEach((listener) => listener())
    await settle()
    expect(packageReads.length - packagesBefore, "released: the notification reads nothing").toBe(0)

    source.emit("skill.updated", "/w")
    await settle()
    expect(packageReads.slice(packagesBefore), "back: read once").toEqual(["/w"])
    expect(source.statusDirectories.slice(statusBefore)).toEqual(["/w"])
    statusChanged.forEach((listener) => listener())
    await settle()
    expect(packageReads.slice(packagesBefore)).toEqual(["/w", "/w"])
    // Only the comeback reads; later non-connector events of a live folder do not.
    source.emit("skill.updated", "/w")
    await settle()
    expect(packageReads.slice(packagesBefore)).toEqual(["/w", "/w"])
  })
})

// #2000 item 21 (K2), Codex review of 86e9357844: the watcher took the default folder whenever no session page was open, so on
// home with another folder picked, or in a draft in another folder, it read (and could start up again) the default folder and
// dropped the real folder's events. It reads only the folder the window shows, and nothing until the window has resolved it.
describe("#2000 K2 the watcher reads the folder the window shows", () => {
  test("nothing is read until the window has resolved its folder; then that folder alone is read and followed", async () => {
    const packageReads: string[] = []
    const launchReads: string[] = []
    const source = engine({ github: { status: "failed" } })
    ;(window as unknown as { api: unknown }).api = {
      workspaceDefaultDir: async () => "/w",
      awaitInitialization: async () => ({ url: source.server().baseUrl }),
      sidecarGeneration: { subscribe: () => () => {} },
      connectorLaunch: { list: async (directory: string) => (launchReads.push(directory), []), subscribe: () => () => {}, retry: async () => ({ ok: true }) },
      extensions: { status: async (query?: { directory?: string }) => (packageReads.push(query?.directory ?? ""), []), onStatusChanged: () => () => {} },
    }
    const [folder, setFolder] = runtime.createSignal<string | undefined>(undefined)
    mount(source, folder)
    await settle()
    expect({ status: source.statusDirectories, packages: packageReads, launch: launchReads }).toEqual({ status: [], packages: [], launch: [] })

    setFolder("/b")
    await settle()
    expect({ status: source.statusDirectories, packages: packageReads, launch: launchReads }).toEqual({ status: ["/b"], packages: ["/b"], launch: ["/b"] })
    expect(entryLabel()).toBe(countLabel(1))

    source.emit("mcp.status.changed", "/w")
    await settle()
    expect({ status: source.statusDirectories.length, packages: packageReads.length }).toEqual({ status: 1, packages: 1 })
    source.set({ github: { status: "connected" } })
    source.emit("mcp.status.changed", "/b")
    await settle()
    expect({ status: source.statusDirectories, packages: packageReads }).toEqual({ status: ["/b", "/b"], packages: ["/b", "/b"] })
    expect(entry()).toBeNull()
  })
})

// #2000 item 21 (K2): the window resolves the folder it shows once (the session's, the draft's, or the one home reports) and
// hands that same value to the view lease, this watcher and the Customization Center.
test("#2000 K2 production wiring: one folder the window shows feeds the view lease, the watcher and the Customization Center", () => {
  const source = readFileSync(join(import.meta.dir, "../index.tsx"), "utf8")
  const window = source.slice(source.indexOf("function Window("), source.indexOf("function ChatMain("))
  expect(window).toContain('const viewedDirectory = createMemo(() => (props.route().kind === "home" ? homeDirectory() : workspaceDirectory()))')
  expect(window).toContain("sync.view(viewedDirectory())")
  expect(window).not.toContain("sync.view(workspaceDirectory())")
  expect(window).toContain("<BackgroundProblemWatcher server={serverInfo} directory={viewedDirectory} />")
  expect(window).toContain("viewedDirectory={viewedDirectory}")
  expect(window).toContain("onHomeDirectory={setHomeDirectory}")
})

test("production wiring: the window mounts the connector watcher on the active engine connection", () => {
  const source = readFileSync(join(import.meta.dir, "../index.tsx"), "utf8")
  const window = source.indexOf("function Window(")
  const watcher = source.indexOf("<BackgroundProblemWatcher server={serverInfo} directory={viewedDirectory} />")
  expect(window).toBeGreaterThan(-1)
  expect(watcher).toBeGreaterThan(window)
})

// Functional component proof; no clock advance or timing assertion.
test("launcher snapshots suppress preparing problems and use the row projection for reasons and retry", async () => {
  const source = engine({ sample: { status: "failed", error: "stale generic failure" } })
  let snapshot: LaunchSnapshot = { identity: { directory: "/project", server: "sample", attempt: "one" }, sidecarGeneration: "7", sequence: 0, state: { phase: "preparing", stage: "python", progress: { unit: "bytes", completed: 10, total: 100 } } }
  let changed: ((value: LaunchSnapshot) => void) | undefined
  let retries = 0
  ;(window as unknown as { api: unknown }).api = {
    workspaceDefaultDir: async () => "/project",
    awaitInitialization: async () => ({ url: source.server().baseUrl }),
    sidecarGeneration: { subscribe: () => () => {} },
    connectorLaunch: { list: async () => [snapshot], subscribe: (listener: typeof changed) => { changed = listener; return () => { changed = undefined } }, retry: async (identity: unknown) => { expect(identity).toEqual(snapshot.identity); retries++; return { ok: true } } },
  }
  mount(source, () => "/project")
  await settle()
  expect(entry()).toBeNull()
  expect(toasts()).toHaveLength(0)
  // A Location-only connector need not appear in the SDK default-directory table (the watched folder here is /project).
  source.set({})
  source.emit("mcp.status.changed", "/project")
  await settle()
  snapshot = { ...snapshot, sequence: 1, state: { phase: "failed", failure: { kind: "download", detail: "connection interrupted" }, diagnostic: "one" } }
  changed?.(snapshot)
  await settle()
  await openList()
  expect(items()[0]?.textContent).toContain("下载没有完成")
  expect(items()[0]?.textContent).toContain("connection interrupted")
  const action = items()[0]!.querySelector<HTMLButtonElement>(".codepuppy-problems-act")!
  expect(action.textContent).toBe("重试")
  action.click()
  await settle()
  expect(retries).toBe(1)
  expect(entryLabel()).toBe(countLabel(1))
  for (const [failure, reason, label] of [[{ kind: "secret", fields: ["API_KEY"], packageId: "owned-package" }, "需要填写密钥", "去填写"], [{ kind: "workspace", reason: "missing" }, "这个文件夹不存在", "换文件夹"]] as const) {
    snapshot = { ...snapshot, sequence: snapshot.sequence + 1, state: { phase: "failed", failure: failure.kind === "secret" ? { ...failure, fields: [...failure.fields] } : failure, diagnostic: "one" } }
    changed?.(snapshot)
    await settle()
    if (items().length === 0) await openList()
    expect(items()[0]?.textContent).toContain(reason)
    expect(items()[0]?.querySelector(".codepuppy-problems-act")?.textContent).toBe(label)
    if (failure.kind === "secret") {
      items()[0]!.querySelector<HTMLButtonElement>(".codepuppy-problems-act")!.click()
      await settle()
      expect(runtime.takePackageManagementTarget()).toBe(failure.packageId)
      runtime.setExtHubOpen(false)
    }
  }
  // DESIGN-v033-plugins-preview-office §4.4(#1931):非 Git 文件夹只是这个连接器不适用,不进全局问题条。
  snapshot = { ...snapshot, sequence: snapshot.sequence + 1, state: { phase: "failed", failure: { kind: "workspace", reason: "not-git" }, diagnostic: "one" } }
  changed?.(snapshot)
  await settle()
  expect(entry()).toBeNull()
  expect(toasts()).toHaveLength(0)
  snapshot = { ...snapshot, sequence: snapshot.sequence + 1, state: { phase: "connected" } }
  changed?.(snapshot)
  await settle()
  expect(entry()).toBeNull()
})

// #1760 Q1, functional component proof: the document runtime row uses its reserved name; the entry shows the localized label and
// the shared download reason/action, never the raw reserved identifier.
test("the document runtime's failed preparation row appears under its own label with the shared retry", async () => {
  const { DOCUMENT_RUNTIME_LAUNCH_SERVER } = await import("../../../../util/src/codepuppy-document")
  const source = engine({})
  const snapshot: LaunchSnapshot = { identity: { directory: "/project", server: DOCUMENT_RUNTIME_LAUNCH_SERVER, attempt: "document-runtime:7" }, sidecarGeneration: "7", sequence: 3, state: { phase: "failed", failure: { kind: "download", detail: "ECONNREFUSED relay" }, diagnostic: "document-runtime:7" } }
  ;(window as unknown as { api: unknown }).api = {
    workspaceDefaultDir: async () => "/project",
    awaitInitialization: async () => ({ url: source.server().baseUrl }),
    sidecarGeneration: { subscribe: () => () => {} },
    connectorLaunch: { list: async () => [snapshot], subscribe: () => () => {}, retry: async () => ({ ok: true }) },
  }
  mount(source, () => "/project")
  await settle()
  await openList()
  expect(items()[0]?.textContent).toContain("文档制作环境")
  expect(items()[0]?.textContent).toContain("下载没有完成")
  expect(items()[0]?.textContent).not.toContain(DOCUMENT_RUNTIME_LAUNCH_SERVER)
  expect(items()[0]?.querySelector(".codepuppy-problems-act")?.textContent).toBe("重试")
})

// #1994 §4.3.3(样张 #hub-in-chat):已装扩展包的问题只读 main 的状态投影;包里的连接器不再按 `mcp.list` 再列一遍,
// 恢复(已启用)即离开入口。投影由 `extensions.status()` 给出,变化经 `onStatusChanged` 推来。
describe("#1994 package problems come from the extension status projection", () => {
  type Projection = import("../../../../ext/host/shared/extension-status-projection").ExtensionStatusProjectionV1
  const projection = (packageId: string, displayName: string, display: Projection["display"], readiness: Projection["readiness"]): Projection => ({
    v: 1, packageId, scopeKey: "", revision: 1, observedAt: 0, installed: true, enabled: true, operation: { kind: "idle" },
    readiness, components: [{ ...readiness, componentId: `${packageId}#mcp`, kind: "mcp", name: packageId.replace(/^package:/, "") }], observation: "current", display, displayName,
  })
  const needsAuth = projection("package:supabase", "Supabase", { state: "needs_auth", actions: ["authorize"] }, { auth: { kind: "needs_auth" }, connection: { kind: "disconnected", canReconnect: true }, loaded: "loaded" })
  const enabled = projection("package:supabase", "Supabase", { state: "enabled", actions: ["details"] }, { auth: { kind: "authenticated" }, connection: { kind: "connected", toolCount: 12 }, loaded: "loaded" })
  const isolated = projection("package:superpowers", "superpowers", { state: "startup_isolated", actions: ["details", "retry"] }, { auth: { kind: "not_required" }, connection: { kind: "tripped", error: "load-failed" }, loaded: "tripped" })

  // 归属只读投影:不给另一份已装列表(`ext.installedPackages`),有它也不该被读。
  function extensionsApi(initial: readonly Projection[]) {
    let current = initial
    const listeners = new Set<() => void>()
    const reads: string[] = []
    ;(window as unknown as { api: unknown }).api = {
      workspaceDefaultDir: async () => "/w",
      extensions: {
        status: async (query?: { directory?: string }) => (reads.push(query?.directory ?? ""), current),
        onStatusChanged: (listener: () => void) => (listeners.add(listener), () => void listeners.delete(listener)),
      },
    }
    return {
      reads,
      set(next: readonly Projection[], notify = true) {
        current = next
        if (notify) listeners.forEach((listener) => listener())
      },
    }
  }

  test("a package that needs sign-in is one attention item from the projection, not a second 连不上 from mcp.list", async () => {
    const api = extensionsApi([needsAuth])
    const source = engine({ supabase: { status: "failed", error: "401" } })
    mount(source)
    await settle()
    expect(entryLabel()).toBe(countLabel(1))
    await openList()
    expect(items()).toHaveLength(1)
    expect(items()[0]!.querySelector("b")?.textContent).toBe("Supabase 需要登录")
    expect(items()[0]!.textContent).not.toContain(failed("supabase"))
    const action = items()[0]!.querySelector<HTMLButtonElement>(".codepuppy-problems-act")!
    expect(action.textContent).toBe("登录")
    action.click()
    await settle()
    expect(runtime.takePackageManagementRequest()).toEqual({ packageId: "package:supabase", stage: "prompt_oauth" })
    runtime.setExtHubOpen(false)
    // main 的投影一变成已启用,条目立即离开入口(不等 mcp.list)。
    api.set([enabled])
    await settle()
    expect(entry()).toBeNull()
    expect(toasts()).toHaveLength(0)
  })

  // R1 #9:原生单条连接器也归投影管 —— 不在 mcp.list 那边再列一次;没有包管理页,「查看」定位到连接器那一行。
  test("a native single-connector entry is deduped by the projection's ownership and its action reaches the connector row", async () => {
    const native = { ...projection("files", "Files", { state: "error", actions: ["reconnect", "details"] }, { auth: { kind: "not_required" }, connection: { kind: "disconnected", error: "boom", canReconnect: true }, loaded: "loaded" }), surface: "native" as const }
    extensionsApi([{ ...native, components: [{ ...native.components[0]!, name: "files" }] }])
    mount(engine({ files: { status: "failed", error: "boom" } }))
    await settle()
    await openList()
    expect(items()).toHaveLength(1)
    expect(items()[0]!.textContent).not.toContain(failed("files"))
    const action = items()[0]!.querySelector<HTMLButtonElement>(".codepuppy-problems-act")!
    expect(action.textContent).toBe("查看")
    action.click()
    await settle()
    expect(runtime.takePackageManagementRequest()).toBeUndefined()
    expect(runtime.takeHubLocateTarget("mcp:files")).toBe(true)
    runtime.setExtHubOpen(false)
  })

  // #2000:已装包里的连接器只有一个状态 —— 投影说了算;它的启动快照不再在入口里另列一条(同一个连接器两种说法)。
  // Git 连接器开在非 Git 文件夹:投影是「不适用」,入口里什么都没有。
  test("#2000 a managed connector is listed once from its projection; its launch snapshot is not a second item, and not-a-Git-repo is no item", async () => {
    const git = projection("package:git", "Git", { state: "inapplicable", actions: ["details"] }, { auth: { kind: "not_required" }, connection: { kind: "inapplicable", reason: "not_git_repo" }, loaded: "loaded" })
    const api = extensionsApi([needsAuth, git])
    const snapshot: LaunchSnapshot = { identity: { directory: "/w", server: "supabase", attempt: "one" }, sidecarGeneration: "7", sequence: 1, state: { phase: "failed", failure: { kind: "download", detail: "connection interrupted" }, diagnostic: "one" } }
    const host = (window as unknown as { api: Record<string, unknown> }).api
    host.sidecarGeneration = { subscribe: () => () => {} }
    host.connectorLaunch = { list: async () => [snapshot], subscribe: () => () => {}, retry: async () => ({ ok: true }) }
    // 引擎对 Git 报的是带登记码的启动失败(`[codepuppy:workspace_not_git]`);入口(设置 › 诊断与恢复读的同一份)只听投影。
    mount(engine({ supabase: { status: "needs_auth" }, git: { status: "failed", error: "[codepuppy:workspace_not_git] workspace is not a git repository" } }))
    await settle()
    await openList()
    expect(items().map((item) => item.querySelector("b")?.textContent)).toEqual(["Supabase 需要登录"])
    api.set([enabled, git])
    await settle()
    expect(entry()).toBeNull()
    expect(toasts()).toHaveLength(0)
  })

  // R1 #8:连接器状态事件到来 ⇒ 包状态同一刻重读(不只等 main 的推送)。
  test("an MCP status event re-reads the package projection", async () => {
    const api = extensionsApi([needsAuth])
    const source = engine({ supabase: { status: "failed", error: "401" } })
    mount(source)
    await settle()
    expect(entryLabel()).toBe(countLabel(1))
    const before = api.reads.length
    api.set([enabled], false)
    source.emit("mcp.status.changed")
    await settle()
    expect(api.reads.length).toBeGreaterThan(before)
    expect(entry()).toBeNull()
  })

  test("a host-code package isolated at startup is listed as 启动异常,已暂停 with 重试", async () => {
    extensionsApi([isolated])
    mount(engine({}))
    await settle()
    await openList()
    expect(items()[0]!.querySelector("b")?.textContent).toBe("superpowers 启动异常，已暂停")
    expect(items()[0]!.querySelector(".codepuppy-problems-act")?.textContent).toBe("重试")
    expect(toasts()).toHaveLength(0)
  })
})
