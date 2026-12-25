// `#1667`(#1662 L5,接口文档 I1、基线 §2.4 / §2.7,裁决书 R13、N1、F7):sidecar 里嵌的 OpenCode 2 引擎 —— 在测试进程里真起
// (bun 直接跑 `packages/ext/engine/engine-embed.ts` 的源码,与打包时进 `dist-engine/engine.mjs` 的是同一个入口),HOME / XDG 全在临时沙箱里。
//
//   ① 发布出去的进程内 fetch 和监听端口是**同一张应用图**:经它建一个会话,监听端口的 `/api/event` 收到 `session.created`。
//      反向臂:用 `ServerFetch.make` 另建一张图(同一个库)建会话,监听端口收不到(判法同 L1a E2:事件总线每张图各一份)。
//   ② 发布出去的 fetch 不用调用方给口令,`GET /api/info` 就是 200;反向臂:去掉包装层(裸 dispatch)⇒ 401。
//   ③ 选项对象才是配置通道:只把注入设进环境变量 `OPENCODE_CONFIG_CONTENT`(v1 / CLI 的做法),引擎看不见;放进
//      `config.content` 才看得见。这是「每个 OPENCODE_* 断言传给 start() 的选项」那组测试(engine-server-options.test.ts)的前提。
//
// 本文件由同名 `.test.ts` 宿主起一个独立的 `bun test` 子进程来跑(仓内 `*.cases.ts` 惯例):沙箱要把 HOME / XDG_* / TMPDIR
// 改指临时目录,而上游在模块装载时就按它们算全局根目录 —— 放在独立进程里,既不会被同进程里先装载的上游模块抢先,
// 也不会把改过的环境留给整包测试里排在后面的文件。
import { afterAll, beforeAll, describe, expect, test } from "bun:test"
import type { Effect as EffectModule } from "effect"
import { readFileSync } from "node:fs"
import { join } from "node:path"
import { assertEngineSandboxed, engineSandbox, engineSlot } from "../../../ext/test-fixtures/engine-sandbox"
import { buildEngineServerOptions } from "../../../ext/host/main/engine-server-options"
import { engineAuthorization, withEngineAuthorization } from "../../../ext/host/main/engine-authorization"
import { engineProjectTrust } from "../../../ext/host/main/engine-project-trust"
import { pluginsLoaded } from "../shared/engine-plugins-loaded"

const sandbox = engineSandbox()
const PASSWORD = "cp-l5-engine-host"
type Embed = typeof import("../../../ext/engine/engine-embed")
let embed: Embed
const engines: Array<{ close: () => Promise<void> }> = []

beforeAll(async () => {
  await assertEngineSandboxed(sandbox)
  embed = await import("../../../ext/engine/engine-embed")
})

afterAll(async () => {
  for (const engine of engines.reverse()) await engine.close().catch(() => undefined)
})

function options(slot: ReturnType<typeof engineSlot>, content: string) {
  return buildEngineServerOptions({
    hostname: "127.0.0.1",
    port: 0,
    password: PASSWORD,
    engineVersion: "test",
    databasePath: slot.databasePath,
    configDirectory: slot.configDirectory,
    config: { content },
    models: { fetch: false },
    filewatcher: false,
    platform: process.platform,
  })
}

async function start(name: string, content = "{}") {
  const slot = engineSlot(sandbox, name)
  let published: ((request: Request) => Response | Promise<Response>) | undefined
  const engine = await embed.startEngine(options(slot, content), {
    onDispatch: (dispatch) => {
      published = withEngineAuthorization(dispatch, PASSWORD)
    },
    packageManagerEnvironment: {},
    projectTrust: engineProjectTrust,
  })
  engines.push(engine)
  if (!published) throw new Error("onDispatch was not called synchronously inside start()")
  return { engine, published, slot }
}

/** 订阅监听端口上的事件流,收集到 `stop()` 为止。 */
function listen(url: string, directory: string) {
  const controller = new AbortController()
  const seen: string[] = []
  const done = (async () => {
    const response = await fetch(new URL("/api/event", url), {
      headers: { authorization: engineAuthorization(PASSWORD), "x-opencode-directory": encodeURIComponent(directory) },
      signal: controller.signal,
    })
    const reader = response.body!.getReader()
    const decoder = new TextDecoder()
    for (;;) {
      const { value, done } = await reader.read()
      if (done) return
      seen.push(decoder.decode(value))
    }
  })().catch(() => undefined)
  return {
    text: () => seen.join(""),
    stop: async () => {
      controller.abort()
      await done
    },
  }
}

function createSession(fetch: (request: Request) => Response | Promise<Response>, directory: string, title: string) {
  return fetch(
    new Request("http://codepuppy-sidecar.invalid/api/session", {
      method: "POST",
      headers: { "content-type": "application/json", "x-opencode-directory": encodeURIComponent(directory) },
      body: JSON.stringify({ title }),
    }),
  )
}

const settle = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms))

describe("#1713 契约 C:项目配置闸门的信任钩子是必填的", () => {
  test("不传 projectTrust ⇒ startEngine 在起引擎之前就拒绝(sidecar 据此不报 ready);反向臂:传了就照常起来", async () => {
    const slot = engineSlot(sandbox, "no-project-trust")
    const missing = embed.startEngine(options(slot, "{}"), {} as Parameters<Embed["startEngine"]>[1])
    await expect(missing).rejects.toThrow("hooks.projectTrust is required")
    const { engine } = await start("with-project-trust")
    expect(engine.url).toStartWith("http://127.0.0.1:")
  })
})

describe("I1 进程内 fetch 的交接(start() + Transform)", () => {
  test("发布的 fetch 和监听端口是同一张应用图:进程内建的会话,监听端口的 /api/event 收得到", async () => {
    const { engine, published, slot } = await start("same-graph")
    const stream = listen(engine.url, slot.projectDirectory)
    await settle(300)
    const created = await createSession(published, slot.projectDirectory, "cp-l5-same-graph")
    expect(created.status).toBe(200)
    const session = ((await created.json()) as { data: { id: string } }).data
    await settle(300)
    await stream.stop()
    expect(stream.text()).toContain("session.created")
    expect(stream.text()).toContain(session.id)
  }, 120_000)

  test("反向臂:另建一张图(ServerFetch.make,同一个库)建的会话,监听端口收不到", async () => {
    const { engine, slot } = await start("second-graph")
    const { ServerFetch } = await import("@opencode/server/fetch")
    const { NodeServices } = await import("@effect/platform-node")
    const { LayerNode } = await import("@opencode/util/effect/layer-node")
    const { Global } = await import("@opencode/util/global")
    const { AppProcess } = await import("@opencode/util/process")
    const { Effect, Exit, Scope } = await import("effect")
    const scope = Scope.makeUnsafe()
    const separate = await Effect.runPromise(
      ServerFetch.make(options(slot, "{}") as Parameters<typeof ServerFetch.make>[0]).pipe(
        Effect.provide(LayerNode.compile(LayerNode.group([Global.node, AppProcess.node]))),
        Effect.provide(NodeServices.layer),
        Scope.provide(scope),
      ) as EffectModule.Effect<(request: Request) => Promise<Response>>,
    )
    engines.push({ close: () => Effect.runPromise(Scope.close(scope, Exit.void)) })
    const stream = listen(engine.url, slot.projectDirectory)
    await settle(300)
    const created = await createSession(withEngineAuthorization(separate, PASSWORD), slot.projectDirectory, "cp-l5-second-graph")
    expect(created.status).toBe(200)
    const session = ((await created.json()) as { data: { id: string } }).data
    await settle(300)
    await stream.stop()
    expect(stream.text()).not.toContain(session.id)
  }, 120_000)

  test("发布的 fetch 不用调用方给口令:GET /api/info 是 200;反向臂:裸 dispatch(不包这一层)是 401", async () => {
    const { engine, published } = await start("auth")
    const info = await published(new Request("http://codepuppy-sidecar.invalid/api/info"))
    expect(info.status).toBe(200)
    const raw = await engine.dispatch(new Request("http://codepuppy-sidecar.invalid/api/info"))
    expect(raw.status).toBe(401)
  }, 120_000)

  test("上游新带来、我们不用的推送与共享值接口不开放:监听端口与进程内 fetch 都是 404,换写法也一样;别的接口照常", async () => {
    const { engine, published } = await start("closed-routes")
    const { UPSTREAM_ROUTES } = await import("../../../ext/host/shared/upstream-routes")
    const closed = UPSTREAM_ROUTES.filter((group) => group.state === "closed").flatMap((group) => group.routes)
    expect(closed.length).toBeGreaterThan(0)
    const ask = async (method: string, path: string) => {
      const init = { method, headers: { "content-type": "application/json" }, ...(method === "GET" || method === "DELETE" ? {} : { body: "{}" }) }
      const outside = await fetch(engine.url + path, { ...init, headers: { ...init.headers, authorization: engineAuthorization(PASSWORD) } })
      return [outside.status, (await published(new Request("http://codepuppy-sidecar.invalid" + path, init))).status]
    }
    for (const route of closed) {
      const [method, path] = route.split(" ") as [string, string]
      expect({ route, status: await ask(method, path.replace(/:\w+/g, "x")) }).toEqual({ route, status: [404, 404] })
    }
    for (const path of ["/API/Experimental/Push", "/api//experimental/push/", "/api/experimental/%70ush?x=1"])
      expect({ path, status: await ask("GET", path) }).toEqual({ path, status: [404, 404] })
    expect(await ask("GET", "/api/experimental/flag")).toEqual([200, 200])
  }, 120_000)

  test("配置只经选项对象进引擎:只设进环境变量 OPENCODE_CONFIG_CONTENT 的 agent 引擎看不见,放进 config.content 的看得见", async () => {
    const agent = (name: string) => JSON.stringify({ agents: { [name]: { description: name, mode: "primary" } } })
    process.env.OPENCODE_CONFIG_CONTENT = agent("cp-l5-env-only")
    try {
      const { published, slot } = await start("config-channel", agent("cp-l5-options"))
      const read = (path: string) =>
        published(
          new Request(`http://codepuppy-sidecar.invalid${path}`, {
            headers: { "x-opencode-directory": encodeURIComponent(slot.projectDirectory) },
          }),
        )
      // 2.6.7 起刚起来的引擎先答空清单,插件装完才有 agent;生产读一次的地方也先问这一句。
      await pluginsLoaded(async () => (await read("/api/plugin")).json())
      const response = await read("/api/agent")
      expect(response.status).toBe(200)
      const body = JSON.stringify(await response.json())
      expect(body).toContain("cp-l5-options")
      expect(body).not.toContain("cp-l5-env-only")
    } finally {
      delete process.env.OPENCODE_CONFIG_CONTENT
    }
  }, 120_000)

  test("会话库就是 database.path 给的那个文件(不是引擎自己按渠道推的 opencode.db)", async () => {
    const { published, slot } = await start("database-path")
    const created = await createSession(published, slot.projectDirectory, "cp-l5-db-path")
    expect(created.status).toBe(200)
    expect(readFileSync(slot.databasePath).subarray(0, 15).toString()).toBe("SQLite format 3")
  }, 120_000)

  test("停止 = 关掉 start() 的作用域(sidecar-stop.ts 的 stopSidecarEngine 调的就是它):关完监听端口不再应答", async () => {
    const { engine } = await start("close")
    const before = await fetch(new URL("/api/info", engine.url), { headers: { authorization: engineAuthorization(PASSWORD) } })
    expect(before.status).toBe(200)
    await engine.close()
    await expect(fetch(new URL("/api/info", engine.url), { headers: { authorization: engineAuthorization(PASSWORD) } })).rejects.toThrow()
  }, 120_000)

  // `#1698`(DESIGN-upgrade-bootstrap-config §4.2 第 4 步):引擎入口用**它自己编进去的**解析器读 sidecar 发布的启动文档;sidecar 的
  // 关口(sidecar-bootstrap-gate.ts)要求有这个导出并让它通过,否则不起这台引擎。
  test("#1698 引擎入口导出 assertCodePuppyBootstrap:未发布 / 形状不符 ⇒ 抛,合格文档 ⇒ 通过;sidecar 关口照此放行或拒绝", async () => {
    const { __resetCodePuppyBootstrapForTests } = await import("@opencode/util/codepuppy-bootstrap")
    const { assertEngineReadsBootstrap } = await import("../../../ext/host/main/sidecar-bootstrap-gate")
    const { publishTestBootstrap } = await import("../../test-component/codepuppy-bootstrap-fixture")
    __resetCodePuppyBootstrapForTests()
    try {
      expect(() => embed.assertCodePuppyBootstrap()).toThrow(expect.objectContaining({ reason: "unpublished" }))
      ;(globalThis as Record<symbol, unknown>)[Symbol.for("codepuppy.bootstrap")] = Object.freeze({ v: 3, paths: {} })
      expect(() => assertEngineReadsBootstrap(embed)).toThrow(expect.objectContaining({ reason: "invalid" }))
      publishTestBootstrap({ globalRoot: join(sandbox.root, "bootstrap-root") })
      expect(() => assertEngineReadsBootstrap(embed)).not.toThrow()
    } finally {
      __resetCodePuppyBootstrapForTests()
    }
  })

})
