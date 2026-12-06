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

function mountRoutes() {
  const engine = engineFixture.fakeEngine()
  const server = createEngineServer({ defaultServer: "sidecar" as never, servers: () => [engineFixture.SIDECAR], client: { fetch: engine.fetch } })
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
          return ShellRoutes({ router: RestoredMemoryRouter as never, render: (route) => Probe({ route }) as never })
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
  return { server, seen, where }
}

describe("#1951 打开自动化运行会话到得了那段会话", () => {
  test("面板点「打开会话」⇒ 路由落在后台自动化引擎的那段会话;活动服务器换过去,用户在浏览的服务器不变;对话模式", async () => {
    const { server, where } = mountRoutes()
    await waitFor(() => expect(where()).toEqual({ kind: "home", serverKey: undefined, id: undefined }))
    setShellMode("automations")
    const open = automationRunOpener()
    expect(open, "路由出口应登记打开方式").toBeDefined()
    open!({ serverKey: AUTOMATION_URL, url: AUTOMATION_URL }, "ses_run")
    await waitFor(() => expect(where()).toEqual({ kind: "session", serverKey: AUTOMATION_URL, id: "ses_run" }))
    expect(server.key).toBe(AUTOMATION_URL as never)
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
