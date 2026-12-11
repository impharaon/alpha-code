// DESIGN-v033-plugins-preview-office §4.9 / §10 R28(`#1951`):「打开自动化运行会话」到得了那段会话。
//
// 换活动服务器会卸载并重挂整个路由(EngineServerProvider 按同步 store 键控)。过去 root.tsx 先 `server.add`(换活动服务器)
// 再在已被卸载的旧路由里 `navigate`,重挂的新路由从「/」起步 —— 用户落在后台自动化引擎的首页,而不是那段会话。
// 现在一条规则:路由所指的服务器就是活动服务器。要换服务器的导航先 handOffRoute(目标键, href),再改活动服务器。
//
// 挂的是生产的那几层:页签 → 布局 → 引擎服务器(真 createEngineServer + 真同步 store,引擎站在 fetch 后面)→ ShellRoutes
// (路由出口 RouteOutlet 与它登记的自动化打开方式)+ reload-place 的 RestoredMemoryRouter。判据只看路由落在哪、活动服务器是谁。
// 宿主是 src/renderer/subprocess-cases.test.ts 的一行(独立子进程,mock 不泄漏)。
import { transformAsync } from "@babel/core"
import presetTypescript from "@babel/preset-typescript"
import { GlobalRegistrator } from "@happy-dom/global-registrator"
import { afterEach, describe, expect, mock, test } from "bun:test"
import presetSolid from "babel-preset-solid"

GlobalRegistrator.register()
const solid = await import("solid-js/dist/solid.js")
mock.module("solid-js", () => solid)
const solidWeb = await import("solid-js/web/dist/web.js")
mock.module("solid-js/web", () => solidWeb)
const storeRuntime = await import("solid-js/store/dist/store.js")
mock.module("solid-js/store", () => storeRuntime)

Bun.plugin({
  name: "automation-run-route-component-test",
  setup(builder) {
    builder.onLoad({ filter: /packages\/ui-mac\/src\/.*\.tsx$/ }, async (args) => {
      const transformed = await transformAsync(await Bun.file(args.path).text(), {
        filename: args.path,
        presets: [
          [presetSolid, { generate: "dom", hydratable: false }],
          [presetTypescript, { allExtensions: true, isTSX: true, onlyRemoveTypeImports: true }],
        ],
        sourceMaps: "inline",
      })
      return { contents: transformed?.code ?? "", loader: "js" }
    })
  },
})

// 路由出口只用到插件会话生命周期这两个窗口能力;其余一律空回答。
;(window as unknown as { api: unknown }).api = {
  pluginSessionViewed: async () => {},
  pluginSessionLeave: async () => {},
}

const router = await import("@solidjs/router")
const { ShellRoutes, shellMode, setShellMode } = await import("../src/renderer/shell")
const { RestoredMemoryRouter } = await import("../src/renderer/reload-place")
const { automationRunOpener } = await import("../src/renderer/automations/automation-state")
const { useServer, createEngineServer } = await import("../src/renderer/stores/engine-server")
const { McpSignInHost } = await import("../src/renderer/codepuppy-ui/mcp-sign-in-dialog")
const { hrefFor } = await import("../src/shared/route-manifest")
const engineFixture = await import("./fake-engine.fixture")
type Route = import("../src/shared/route-manifest").Route

const AUTOMATION_URL = "http://127.0.0.1:65534"
const disposers: Array<() => void> = []
afterEach(() => disposers.splice(0).reverse().forEach((dispose) => dispose()))

const settle = async (rounds = 6) => {
  for (let i = 0; i < rounds; i++) await new Promise((resolve) => setTimeout(resolve, 0))
}

async function waitFor(check: () => void, rounds = 60) {
  let last: unknown
  for (let i = 0; i < rounds; i++) {
    try {
      return check()
    } catch (error) {
      last = error
      await settle(1)
    }
  }
  throw last
}

// 用户在浏览的引擎(本机 sidecar)与后台自动化引擎各是一台假引擎,按地址分流:断言能分清事件流开在哪一台上。
function mountRoutes(primaryRoutes: Parameters<typeof engineFixture.fakeEngine>[0] = [], signInHost = false, automationRoutes: Parameters<typeof engineFixture.fakeEngine>[0] = []) {
  const primary = engineFixture.fakeEngine(primaryRoutes)
  const automation = engineFixture.fakeEngine(automationRoutes)
  const fetch = ((input: RequestInfo | URL, init?: RequestInit) =>
    (new URL(String(input instanceof Request ? input.url : input)).origin === AUTOMATION_URL ? automation : primary).fetch(input, init)) as typeof globalThis.fetch
  const server = createEngineServer({ defaultServer: "sidecar" as never, servers: () => [engineFixture.SIDECAR, { type: "http", http: { url: AUTOMATION_URL } }], client: { fetch } })
  const seen = { route: undefined as undefined | (() => Route), navigate: (_href: string) => {}, mounts: 0 }
  const Probe = (props: { route: () => Route }) => {
    const navigate = router.useNavigate()
    seen.route = props.route
    seen.navigate = (href) => navigate(href)
    seen.mounts++
    useServer()
    const node = document.createElement("div")
    node.setAttribute("data-probe", "")
    return node
  }
  const host = document.createElement("div")
  document.body.append(host)
  const dispose = solidWeb.render(
    () =>
      engineFixture.EngineProviders({
        server,
        get children() {
          // 窗口里的登录对话框与路由同住(生产的 Window 挂在路由里)。
          const render = (route: () => Route) => (signInHost ? [Probe({ route }), solid.createComponent(McpSignInHost, {})] : Probe({ route }))
          return ShellRoutes({ router: RestoredMemoryRouter as never, render: render as never })
        },
      }) as never,
    host,
  )
  disposers.push(() => {
    dispose()
    server.dispose()
    host.remove()
  })
  const where = () => {
    const route = seen.route?.()
    return route ? { kind: route.kind, serverKey: route.kind === "session" ? route.serverKey : undefined, id: route.kind === "session" ? route.id : undefined } : undefined
  }
  return { server, seen, where, primary, automation }
}

// 窗口里的登录窗口(定制中心的同一个登录窗口,标题「连接 … 账户」)。
const signInWindow = () => document.querySelector<HTMLElement>("[data-stage-oauth]")?.closest<HTMLElement>('[role="dialog"], [role="alertdialog"]') ?? null

describe("打开自动化运行会话到得了那段会话", () => {
  test("面板点「打开会话」⇒ 主引擎打开运行会话，不新增服务器", async () => {
    const { server, where } = mountRoutes()
    await waitFor(() => expect(where()).toEqual({ kind: "home", serverKey: undefined, id: undefined }))
    setShellMode("automations")
    const open = automationRunOpener()
    expect(open, "路由出口应登记打开方式").toBeDefined()
    open!({ serverKey: "sidecar", url: engineFixture.SIDECAR.http.url }, "ses_run")
    await waitFor(() => expect(where()).toEqual({ kind: "session", serverKey: "sidecar", id: "ses_run" }))
    expect(server.key).toBe("sidecar" as never)
    expect(server.list).toHaveLength(2)
    expect(server.primaryKey).toBe("sidecar" as never)
    expect(shellMode()).toBe("chat")
  })

  test("看着自动化会话时去首页 ⇒ 回到用户在浏览的那台服务器的首页", async () => {
    const { server, seen, where } = mountRoutes()
    await waitFor(() => expect(where()?.kind).toBe("home"))
    automationRunOpener()!({ serverKey: AUTOMATION_URL, url: AUTOMATION_URL }, "ses_run")
    await waitFor(() => expect(where()).toEqual({ kind: "session", serverKey: AUTOMATION_URL, id: "ses_run" }))
    seen.navigate(hrefFor.home())
    await waitFor(() => expect(server.key).toBe("sidecar" as never))
    await waitFor(() => expect(where()).toEqual({ kind: "home", serverKey: undefined, id: undefined }))
    expect(server.primaryKey).toBe("sidecar" as never)
  })

  test("看着自动化会话时点左栏里主引擎的会话 ⇒ 活动服务器切回主引擎,路由落在那段会话", async () => {
    const { server, seen, where } = mountRoutes()
    await waitFor(() => expect(where()?.kind).toBe("home"))
    automationRunOpener()!({ serverKey: AUTOMATION_URL, url: AUTOMATION_URL }, "ses_run")
    await waitFor(() => expect(where()).toEqual({ kind: "session", serverKey: AUTOMATION_URL, id: "ses_run" }))
    seen.navigate(hrefFor.session("sidecar", "ses_mine"))
    await waitFor(() => expect(where()).toEqual({ kind: "session", serverKey: "sidecar", id: "ses_mine" }))
    expect(server.key).toBe("sidecar" as never)
  })
})

// R1 审计 Blocker 2:看着后台自动化会话时(活动服务器 = 自动化引擎),用户在浏览的那台服务器的同步 store 不能停流 ——
// 左栏、⌘K、定制中心的事件读它,连接器授权也从它发起。
describe("看着自动化会话时,用户在浏览的服务器照样连着", () => {
  const events = (engine: ReturnType<typeof engineFixture.fakeEngine>) => engine.calls.filter((call) => call.path === "/api/event").length

  test("主引擎 → 自动化会话 → 回首页:主引擎的事件流一直是同一条、照样收到事件;离开自动化会话后它的事件流停掉", async () => {
    const { server, seen, where, primary, automation } = mountRoutes()
    await waitFor(() => expect(where()?.kind).toBe("home"))
    await waitFor(() => expect(primary.connections()).toBe(1))
    const primarySync = server.sync(server.primaryKey)!
    const received: string[] = []
    primarySync.on((_directory, event) => received.push(event.type))

    automationRunOpener()!({ serverKey: AUTOMATION_URL, url: AUTOMATION_URL }, "ses_run")
    await waitFor(() => expect(where()).toEqual({ kind: "session", serverKey: AUTOMATION_URL, id: "ses_run" }))
    await waitFor(() => expect(automation.connections()).toBe(1))
    const automationSync = server.sync(AUTOMATION_URL as never)!
    const fromAutomation: string[] = []
    automationSync.on((_directory, event) => fromAutomation.push(event.type))
    await settle()
    expect(primary.connections()).toBe(1)
    expect(server.sync(server.primaryKey)).toBe(primarySync)
    primary.push({ type: "filesystem.changed", location: { directory: "/work/app" }, data: { file: "a.ts", event: "change" } })
    await waitFor(() => expect(received).toContain("file.watcher.updated"))

    seen.navigate(hrefFor.home())
    await waitFor(() => expect(where()?.kind).toBe("home"))
    await settle()
    // 没人看的自动化引擎:它的事件不再进来,事件流在下一帧到达时收掉。
    automation.push({ type: "filesystem.changed", location: { directory: "/work/app" }, data: { file: "b.ts", event: "change" } })
    await waitFor(() => expect(automation.connections()).toBe(0))
    expect(fromAutomation).not.toContain("file.watcher.updated")
    expect(primary.connections()).toBe(1)
    expect(events(primary)).toBe(1)
  })

  test("看着自动化会话时从用户在浏览的服务器发起连接器授权 ⇒ 登录对话框照样弹出", async () => {
    const attempt = { attemptID: "att_1", url: "https://auth.example/authorize", paste: false, time: { expires: Date.now() + 600_000 } }
    const { server, where } = mountRoutes([
      ["GET", /^\/api\/integration$/, () => Response.json({ data: [{ id: "int_gh", name: "github", metadata: { source: "mcp" } }] })],
      ["GET", /^\/api\/integration\/int_gh$/, () => Response.json({ data: { methods: [{ type: "oauth", id: "oauth" }] } })],
      ["POST", /^\/api\/integration\/int_gh\/connect\/oauth$/, () => Response.json({ data: attempt })],
      ["GET", /^\/api\/integration\/int_gh\/connect\/oauth\/att_1$/, () => Response.json({ data: { status: "pending" } })],
      ["DELETE", /^\/api\/integration\/int_gh\/connect\/oauth\/att_1$/, () => new Response(null, { status: 204 })],
    ], true)
    await waitFor(() => expect(where()?.kind).toBe("home"))
    automationRunOpener()!({ serverKey: AUTOMATION_URL, url: AUTOMATION_URL }, "ses_run")
    await waitFor(() => expect(where()).toEqual({ kind: "session", serverKey: AUTOMATION_URL, id: "ses_run" }))
    const stop = new AbortController()
    const signIn = server.sync(server.primaryKey)!.mcp.authenticate(undefined, "github", stop.signal).catch(() => undefined)
    await waitFor(() => expect(signInWindow()?.textContent ?? "").toContain("github"))
    stop.abort()
    await signIn
    await waitFor(() => expect(signInWindow()).toBeNull())
  })

  // #2000 20c:看着后台自动化会话时,对话里的卡片经那台自动化引擎发起登录(活动服务器是它);登录同样进窗口里唯一的登录窗口,
  // 而不是排在一份没人显示的登记里、点了没反应。
  test("a sign-in started through the automation engine while its session is open shows in the same sign-in window", async () => {
    const attempt = { attemptID: "att_auto", url: "https://auth.example/authorize", paste: false, time: { expires: Date.now() + 600_000 } }
    const { server, where } = mountRoutes([], true, [
      ["GET", /^\/api\/integration$/, () => Response.json({ data: [{ id: "int_gh", name: "github", metadata: { source: "mcp" } }] })],
      ["GET", /^\/api\/integration\/int_gh$/, () => Response.json({ data: { methods: [{ type: "oauth", id: "oauth" }] } })],
      ["POST", /^\/api\/integration\/int_gh\/connect\/oauth$/, () => Response.json({ data: attempt })],
      ["GET", /^\/api\/integration\/int_gh\/connect\/oauth\/att_auto$/, () => Response.json({ data: { status: "pending" } })],
      ["DELETE", /^\/api\/integration\/int_gh\/connect\/oauth\/att_auto$/, () => new Response(null, { status: 204 })],
    ])
    await waitFor(() => expect(where()?.kind).toBe("home"))
    automationRunOpener()!({ serverKey: AUTOMATION_URL, url: AUTOMATION_URL }, "ses_run")
    await waitFor(() => expect(where()).toEqual({ kind: "session", serverKey: AUTOMATION_URL, id: "ses_run" }))
    const stop = new AbortController()
    const signIn = server.sync(AUTOMATION_URL as never)!.mcp.authenticate(undefined, "github", stop.signal).catch(() => undefined)
    await waitFor(() => expect(signInWindow()?.textContent ?? "", "the automation engine's sign-in never reached the window").toContain("github"))
    stop.abort()
    await signIn
    await waitFor(() => expect(signInWindow()).toBeNull())
  })

  // #2000 20c:对话、问题入口、连接器启动发起的登录与定制中心是同一个登录窗口(样张 #hub-stage-oauth 的等待 / 失败两态):
  // 登录没成不突然消失,说出原因并给「重试」;重试成功才关,发起方拿到的是最后的结果。
  /** 用户在浏览的那台引擎上的 github 登录:每次「重试」是一次新的尝试;浏览器那边的结果由 `browser.outcome` 决定。 */
  function oauthEngine() {
    const browser = { connects: 0, outcome: { status: "pending" } as { status: string; message?: string } }
    const mounted = mountRoutes([
      ["GET", /^\/api\/integration$/, () => Response.json({ data: [{ id: "int_gh", name: "github", metadata: { source: "mcp" } }] })],
      ["GET", /^\/api\/integration\/int_gh$/, () => Response.json({ data: { methods: [{ type: "oauth", id: "oauth" }] } })],
      ["POST", /^\/api\/integration\/int_gh\/connect\/oauth$/, () => {
        browser.connects++
        return Response.json({ data: { attemptID: `att_${browser.connects}`, url: "https://auth.example/authorize", paste: false, time: { expires: Date.now() + 600_000 } } })
      }],
      ["GET", /^\/api\/integration\/int_gh\/connect\/oauth\/att_\d+$/, () => Response.json({ data: browser.outcome })],
      ["DELETE", /^\/api\/integration\/int_gh\/connect\/oauth\/att_\d+$/, () => new Response(null, { status: 204 })],
    ], true)
    return { ...mounted, browser }
  }
  const until = async (check: () => void, ms = 6_000) => {
    const end = Date.now() + ms
    for (;;) {
      try {
        return check()
      } catch (error) {
        if (Date.now() > end) throw error
        await new Promise((resolve) => setTimeout(resolve, 20))
      }
    }
  }
  const phase = () => document.querySelector("[data-stage-oauth]")?.getAttribute("data-stage-phase")
  /** 经用户在浏览的那台引擎发起一次登录;`settled()` 是发起方拿到的结果(窗口关上之前没有)。 */
  async function startSignIn(server: ReturnType<typeof mountRoutes>["server"]) {
    await until(() => expect(server.sync(server.primaryKey)).toBeDefined())
    let settled: { status: string; code?: string } | undefined
    void server.sync(server.primaryKey)!.mcp.authenticate(undefined, "github").then((status) => void (settled = status as never))
    await until(() => expect(signInWindow()?.textContent ?? "").toContain("github"))
    expect(phase()).toBe("waiting")
    return () => settled
  }

  test("a sign-in that fails stays in the one sign-in window with the reason and 重试; retrying finishes it", async () => {
    const { server, primary, browser } = oauthEngine()
    const settled = await startSignIn(server)
    // 浏览器那边过期了:窗口留着,说原因,给「重试」;发起方还没拿到结果。
    browser.outcome = { status: "expired" }
    await until(() => expect(phase(), "登录没成,窗口突然消失了").toBe("failed"))
    expect(document.querySelector("[data-stage-failure]")?.textContent).toBe("登录已过期，请重新登录")
    expect(settled()).toBeUndefined()
    browser.outcome = { status: "pending" }
    ;(document.querySelector("[data-stage-retry]") as HTMLButtonElement).click()
    await until(() => expect(browser.connects).toBe(2))
    await until(() => expect(phase()).toBe("waiting"))
    primary.state.mcp = [{ name: "github", status: { status: "connected" } }]
    browser.outcome = { status: "complete" }
    await until(() => expect(settled()?.status).toBe("connected"))
    expect(signInWindow()).toBeNull()
  }, 20_000)

  // Codex review of b96a0c3cd6 (Minor): 过期 → 重试 → 取消,发起方拿到的是「已取消」,不是上一次的「过期」(问题入口据此不把
  // 用户自己的取消标成登录失败)。Red on b96a0c3cd6: the caller got `expired`.
  test("expired, then 重试, then 取消: the caller gets cancelled, not the earlier expiry", async () => {
    const { server, browser } = oauthEngine()
    const settled = await startSignIn(server)
    browser.outcome = { status: "expired" }
    await until(() => expect(phase()).toBe("failed"))
    browser.outcome = { status: "pending" }
    ;(document.querySelector("[data-stage-retry]") as HTMLButtonElement).click()
    await until(() => expect(browser.connects).toBe(2))
    await until(() => expect(phase()).toBe("waiting"))
    ;(document.querySelector("[data-stage-cancel]") as HTMLButtonElement).click()
    await until(() => expect(settled()).toBeDefined())
    expect(settled(), "取消之后发起方拿到的仍是上一次的过期").toMatchObject({ status: "failed", code: "cancelled" })
    expect(signInWindow()).toBeNull()
  }, 20_000)

  // Codex review of b96a0c3cd6 (Major): the browser finished, but the connector still asks to sign in. That is not a success: the
  // window stays, says so and offers 重试; the caller has no result yet. Red on b96a0c3cd6: the window closed with no reason.
  test("browser sign-in finished but the connector still asks to sign in: the window stays with the reason and 重试", async () => {
    const { server, primary, browser } = oauthEngine()
    const settled = await startSignIn(server)
    primary.state.mcp = [{ name: "github", status: { status: "needs_auth" } }]
    browser.outcome = { status: "complete" }
    await until(() => expect(phase(), "登录没生效,窗口却关了").toBe("failed"), 8_000)
    expect(document.querySelector("[data-stage-failure]")?.textContent).toBe("登录没有生效，连接器仍要求登录")
    expect(document.querySelector("[data-stage-retry]")).toBeInstanceOf(HTMLButtonElement)
    expect(settled()).toBeUndefined()
  }, 20_000)
})
