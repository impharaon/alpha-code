// ADR-056 决定 2「terminal PTY host」—— 右栏终端的真实挂载取证(happy-dom 子进程)。
//
// 生产链原样执行:stores/terminal-channel 的 TerminalChannelProvider(工作区终端宿主)→ 适配器
// useCodePuppyTerminalEngineChannel(会话三元身份)→ TerminalRailPanel(页签 / 输出区 / 脚条)→
// services/pty-client(REST + WebSocket 数据通道)→ services/terminal-renderer(仿真器视图)。
// 只替换三样外部件:引擎(站在 fetch 后面的 fake-engine,PTY 路由在这里铺)、WebSocket(可控的假连接)、
// ghostty-web(WASM 仿真器;假件记录写入、尺寸、焦点与调色板)。判据都落在引擎请求、连接与仿真器上。
import { transformAsync } from "@babel/core"
import presetTypescript from "@babel/preset-typescript"
import { GlobalRegistrator } from "@happy-dom/global-registrator"
import { afterAll, afterEach, beforeEach, describe, expect, mock, test } from "bun:test"
import presetSolid from "babel-preset-solid"

GlobalRegistrator.register()
const solid = await import("solid-js/dist/solid.js")
mock.module("solid-js", () => solid)
const solidWeb = await import("solid-js/web/dist/web.js")
mock.module("solid-js/web", () => solidWeb)
const solidStore = await import("solid-js/store/dist/store.js")
mock.module("solid-js/store", () => solidStore)

// ── 假仿真器(ghostty-web 的最小同形面) ──
class FakeTerminal {
  static all: FakeTerminal[] = []
  written = ""
  focused = 0
  disposed = false
  cols = 80
  rows = 24
  textarea = { focus: () => {} }
  resize?: (size: { cols: number; rows: number }) => void
  input?: (data: string) => void
  constructor(readonly options: { theme?: Record<string, string> }) {
    FakeTerminal.all.push(this)
  }
  write(data: string, done?: () => void) {
    this.written += data
    done?.()
  }
  open(_element: HTMLElement) {}
  attachCustomKeyEventHandler() {}
  loadAddon() {}
  onResize(fn: (size: { cols: number; rows: number }) => void) {
    this.resize = fn
    return { dispose: () => {} }
  }
  onData(fn: (data: string) => void) {
    this.input = fn
    return { dispose: () => {} }
  }
  focus() {
    this.focused++
  }
  getSelection() {
    return ""
  }
  paste() {}
  dispose() {
    this.disposed = true
  }
}
class FakeFitAddon {
  proposeDimensions() {
    return { cols: 80, rows: 24 }
  }
  fit() {}
  observeResize() {}
}
mock.module("ghostty-web", () => ({ Terminal: FakeTerminal, FitAddon: FakeFitAddon, Ghostty: { load: async () => ({}) } }))

// ── 假连接(浏览器 WebSocket 的最小同形面) ──
class FakeSocket {
  static all: FakeSocket[] = []
  readyState = 0
  binaryType = "blob"
  sent: string[] = []
  closedWith?: number
  private listeners = new Map<string, Array<(event: unknown) => void>>()
  constructor(readonly url: URL) {
    FakeSocket.all.push(this)
  }
  addEventListener(type: string, fn: (event: unknown) => void) {
    this.listeners.set(type, [...(this.listeners.get(type) ?? []), fn])
  }
  removeEventListener() {}
  send(data: string) {
    this.sent.push(data)
  }
  close(code: number) {
    this.closedWith = code
    this.readyState = 3
  }
  private emit(type: string, event: unknown) {
    for (const fn of this.listeners.get(type) ?? []) fn(event)
  }
  connect() {
    this.readyState = 1
    this.emit("open", {})
  }
  output(text: string) {
    this.emit("message", { data: text })
  }
  control(cursor: number) {
    const json = new TextEncoder().encode(JSON.stringify({ cursor }))
    const frame = new Uint8Array(json.length + 1)
    frame.set(json, 1)
    this.emit("message", { data: frame.buffer })
  }
  drop(code = 1006) {
    this.readyState = 3
    this.emit("close", { code })
  }
}
;(globalThis as { WebSocket?: unknown }).WebSocket = FakeSocket

Bun.plugin({
  name: "terminal-engine-adapter-component-test",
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

const engineFixture = await import("./fake-engine.fixture")
const channelStore = await import("../src/renderer/stores/terminal-channel")
const adapter = await import("../src/renderer/codepuppy-ui/session-rail/terminal/terminal-engine-adapter")
const railPanel = await import("../src/renderer/codepuppy-ui/session-rail/terminal/terminal-rail-panel")
const workspaceCore = await import("../src/renderer/codepuppy-ui/session-workspace/session-workspace-core")
type PtyInfo = import("../src/renderer/services/pty-client").PtyInfo
type EngineCall = import("./fake-engine.fixture").EngineCall

const DIRECTORY = "/tmp/workspace"
const disposers: Array<() => void> = []

beforeEach(() => {
  FakeTerminal.all = []
  FakeSocket.all = []
})

afterEach(() => {
  disposers
    .splice(0)
    .reverse()
    .forEach((dispose) => dispose())
  document.body.replaceChildren()
})

afterAll(() => GlobalRegistrator.unregister())

const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms))
async function settle() {
  for (let round = 0; round < 5; round++) await sleep(0)
}

const ptyInfo = (id: string, title: string, extra?: Partial<PtyInfo>): PtyInfo => ({
  id,
  title,
  command: "/bin/zsh",
  args: [],
  cwd: DIRECTORY,
  status: "running",
  pid: 1,
  ...extra,
})

/** 假引擎 + PTY 路由:`ptys` 是引擎侧的 PTY 表(用例可改状态);新建的 id 按 `nextIDs` 依次给出。 */
function ptyEngine(initial: PtyInfo[], nextIDs: string[] = ["pty_new"], options: { deleteStatus?: number } = {}) {
  const ptys = new Map(initial.map((info) => [info.id, info]))
  let tickets = 0
  const engine = engineFixture.fakeEngine([
    ["GET", /^\/api\/pty$/, () => Response.json({ data: [...ptys.values()] })],
    ["POST", /^\/api\/pty$/, (call) => {
      const id = nextIDs.shift()!
      const info = ptyInfo(id, call.body.title)
      ptys.set(id, info)
      return Response.json({ data: info })
    }],
    ["POST", /^\/api\/pty\/([^/]+)\/connect-token$/, () => Response.json({ data: { ticket: `t${++tickets}` } })],
    ["GET", /^\/api\/pty\/([^/]+)$/, (_, match) => {
      const found = ptys.get(match[1]!)
      return found ? Response.json({ data: found }) : Response.json({ message: "gone" }, { status: 404 })
    }],
    ["PUT", /^\/api\/pty\/([^/]+)$/, (_, match) => Response.json({ data: ptys.get(match[1]!) })],
    ["DELETE", /^\/api\/pty\/([^/]+)$/, (_, match) => {
      if (options.deleteStatus) return Response.json({ message: "busy" }, { status: options.deleteStatus })
      ptys.delete(match[1]!)
      return new Response(null, { status: 204 })
    }],
  ])
  const calls = (method: string, path: RegExp) => engine.calls.filter((call: EngineCall) => call.method === method && path.test(call.path))
  return { engine, ptys, calls }
}

const identity = { serverKey: "sidecar", directory: DIRECTORY, sessionID: "ses_term" }

/** 生产外壳的挂法:工作区终端宿主包住会话叶,会话叶经适配器取 channel、交给右栏终端面板。 */
function mountTerminal(engine: { fetch: typeof fetch }, options: { host?: boolean; title?: () => string } = {}) {
  const host = document.createElement("div")
  document.body.append(host)
  const minted: unknown[] = []
  let handle: ReturnType<typeof channelStore.useTerminalEngineHandle> | undefined
  const leaf = () => {
    const snapshot = () => ({ identity, project: "workspace", title: options.title?.() ?? "整理架构说明", activity: "idle" as const })
    const channel = adapter.useCodePuppyTerminalEngineChannel(snapshot)
    solid.createEffect(() => minted.push(channel()))
    try {
      handle = channelStore.useTerminalEngineHandle()
    } catch {
      handle = undefined
    }
    return railPanel.TerminalRailPanel({
      get channel() {
        return channel()
      },
      accepts: (candidate) => workspaceCore.sameSessionIdentity(candidate, identity),
    })
  }
  disposers.push(
    solidWeb.render(
      () =>
        options.host === false
          ? leaf()
          : solid.createComponent(channelStore.TerminalChannelProvider, {
              endpoint: { url: engineFixture.SIDECAR.http.url, directory: DIRECTORY, fetch: engine.fetch },
              mac: true,
              openLink: () => {},
              get children() {
                return leaf()
              },
            }),
      host,
    ),
  )
  return { host, minted, handle: () => handle! }
}

const socketsFor = (id: string) => FakeSocket.all.filter((socket) => socket.url.pathname === `/api/pty/${id}/connect`)

describe("ADR-056 terminal channel: PTY connect, resume, resize, replacement, keep-alive", () => {
  test("connect: the listed PTY opens a ticketed socket at cursor 0; output reaches the emulator and keystrokes reach the socket", async () => {
    const { engine, calls } = ptyEngine([ptyInfo("pty_1", "Terminal 1")])
    const { host } = mountTerminal(engine)
    await settle()

    expect(host.querySelector("[data-codepuppy-terminal-tab='pty_1']")).not.toBeNull()
    const [socket] = socketsFor("pty_1")
    expect(socket).toBeDefined()
    expect(socket!.url.protocol).toBe("ws:")
    expect(socket!.url.searchParams.get("cursor")).toBe("0")
    expect(socket!.url.searchParams.get("ticket")).toBe("t1")
    expect(socket!.url.searchParams.get("location[directory]")).toBe(DIRECTORY)
    expect(calls("POST", /connect-token$/)[0]!.headers.get("x-opencode-ticket")).toBe("1")

    socket!.connect()
    socket!.output("hello\r\n")
    await settle()
    const [terminal] = FakeTerminal.all
    expect(terminal!.written).toBe("hello\r\n")
    terminal!.input!("ls\r")
    expect(socket!.sent).toEqual(["ls\r"])
  })

  test("resume: a dropped connection reconnects from the last cursor and nothing already shown is replayed", async () => {
    const { engine } = ptyEngine([ptyInfo("pty_1", "Terminal 1")])
    mountTerminal(engine)
    await settle()
    const [first] = socketsFor("pty_1")
    first!.connect()
    first!.control(40)
    first!.output("abc")
    await settle()

    first!.drop(1006)
    await sleep(300)
    await settle()
    const sockets = socketsFor("pty_1")
    expect(sockets).toHaveLength(2)
    // 服务端缓冲游标 40 + 已收到的 3 个字符;票据是新取的一张。
    expect(sockets[1]!.url.searchParams.get("cursor")).toBe("43")
    expect(sockets[1]!.url.searchParams.get("ticket")).toBe("t2")
    sockets[1]!.connect()
    sockets[1]!.output("def")
    await settle()
    expect(FakeTerminal.all).toHaveLength(1)
    expect(FakeTerminal.all[0]!.written).toBe("abcdef")
  })

  test("resize: the first size reaches the engine at once, a burst of later sizes coalesces into the last one", async () => {
    const { engine, calls } = ptyEngine([ptyInfo("pty_1", "Terminal 1")])
    mountTerminal(engine)
    await settle()
    const sizes = () => calls("PUT", /^\/api\/pty\/pty_1$/).map((call) => call.body.size)
    expect(sizes()).toEqual([{ cols: 80, rows: 24 }])

    const [terminal] = FakeTerminal.all
    terminal!.resize!({ cols: 100, rows: 30 })
    terminal!.resize!({ cols: 120, rows: 40 })
    await settle()
    expect(sizes()).toHaveLength(1)
    await sleep(130)
    await settle()
    expect(sizes()).toEqual([{ cols: 80, rows: 24 }, { cols: 120, rows: 40 }])
  })

  test("replacement: an exited PTY is replaced once under the same title; a replacement that also exits is removed", async () => {
    const { engine, ptys, calls } = ptyEngine([ptyInfo("pty_1", "Terminal 1")], ["pty_2"])
    const { host } = mountTerminal(engine)
    await settle()

    ptys.set("pty_1", { ...ptys.get("pty_1")!, status: "exited" })
    socketsFor("pty_1")[0]!.drop(1006)
    await sleep(300)
    await settle()
    expect(calls("POST", /^\/api\/pty$/).map((call) => call.body)).toEqual([{ title: "Terminal 1" }])
    expect(host.querySelector("[data-codepuppy-terminal-tab='pty_1']")).toBeNull()
    const replaced = host.querySelector("[data-codepuppy-terminal-tab='pty_2']")
    expect(replaced).not.toBeNull()
    expect(replaced!.querySelector("[aria-selected='true']")).not.toBeNull()
    expect(FakeTerminal.all[0]!.disposed).toBe(true)
    const [replacement] = socketsFor("pty_2")
    expect(replacement).toBeDefined()

    // 顶替出来的也没连上就退出了:同一标题不再顶替,面板回到空态。
    ptys.set("pty_2", { ...ptys.get("pty_2")!, status: "exited" })
    replacement!.drop(1006)
    await sleep(300)
    await settle()
    expect(calls("POST", /^\/api\/pty$/)).toHaveLength(1)
    expect(host.querySelector("[data-codepuppy-terminal-empty]")).not.toBeNull()
  })

  test("keep-alive: switching tabs moves the emulator out without closing its stream; coming back shows output that arrived meanwhile, unreplayed", async () => {
    const { engine } = ptyEngine([ptyInfo("pty_1", "Terminal 1"), ptyInfo("pty_2", "Terminal 2")])
    const { host } = mountTerminal(engine)
    await settle()
    const [first] = socketsFor("pty_1")
    first!.connect()
    const firstTerminal = FakeTerminal.all[0]!
    const firstElement = host.querySelector("[data-codepuppy-terminal-output] [data-component='terminal']")

    host.querySelector<HTMLButtonElement>("[data-codepuppy-terminal-tab='pty_2'] [role='tab']")!.click()
    await settle()
    expect(socketsFor("pty_2")).toHaveLength(1)
    expect(first!.closedWith).toBeUndefined()
    expect(firstTerminal.disposed).toBe(false)
    first!.output("while hidden")
    await settle()

    host.querySelector<HTMLButtonElement>("[data-codepuppy-terminal-tab='pty_1'] [role='tab']")!.click()
    await settle()
    expect(socketsFor("pty_1")).toHaveLength(1)
    expect(FakeTerminal.all).toHaveLength(2)
    expect(host.querySelector("[data-codepuppy-terminal-output] [data-component='terminal']")).toBe(firstElement)
    expect(firstTerminal.written).toBe("while hidden")
  })

  test("new terminal: the panel's + takes the next free number, activates it and focuses its emulator once ready", async () => {
    const { engine, calls } = ptyEngine([ptyInfo("pty_1", "Terminal 1")], ["pty_new"])
    const { host } = mountTerminal(engine)
    await settle()

    host.querySelector<HTMLButtonElement>(".a-term-add")!.click()
    await settle()
    expect(calls("POST", /^\/api\/pty$/).map((call) => call.body)).toEqual([{ title: "Terminal 2" }])
    expect(host.querySelector("[data-codepuppy-terminal-tab='pty_new'] [aria-selected='true']")).not.toBeNull()
    const created = FakeTerminal.all.at(-1)!
    expect(created.focused).toBe(1)
    // 焦点请求一次即消费:再切回来不会再抢焦点。
    host.querySelector<HTMLButtonElement>("[data-codepuppy-terminal-tab='pty_1'] [role='tab']")!.click()
    await settle()
    host.querySelector<HTMLButtonElement>("[data-codepuppy-terminal-tab='pty_new'] [role='tab']")!.click()
    await settle()
    expect(created.focused).toBe(2) // 点页签本身就是一次聚焦请求(上游页签语义),不是残留请求
  })

  test("close: the tab's × closes the stream, disposes the emulator and deletes the PTY", async () => {
    const { engine, calls } = ptyEngine([ptyInfo("pty_1", "Terminal 1")])
    const { host } = mountTerminal(engine)
    await settle()
    const [socket] = socketsFor("pty_1")
    socket!.connect()

    host.querySelector<HTMLButtonElement>("[data-codepuppy-terminal-close='pty_1']")!.click()
    await settle()
    expect(socket!.closedWith).toBe(1000)
    expect(FakeTerminal.all[0]!.disposed).toBe(true)
    expect(calls("DELETE", /^\/api\/pty\/pty_1$/)).toHaveLength(1)
    expect(host.querySelector("[data-codepuppy-terminal-empty]")).not.toBeNull()
  })

  // U05:过去先收页签再删、删除失败被吞 ⇒ 进程还在跑,页签却没了,用户再也找不到它。
  test("close failure: when the engine can't delete the PTY the tab, stream and emulator stay, and the user is told it didn't close", async () => {
    const toast = await import("../src/renderer/codepuppy-ui/Toast")
    const toasts = document.createElement("div")
    document.body.append(toasts)
    disposers.push(solidWeb.render(() => toast.ToastViewport(), toasts))
    const { engine, calls } = ptyEngine([ptyInfo("pty_1", "Terminal 1")], ["pty_new"], { deleteStatus: 500 })
    const { host } = mountTerminal(engine)
    await settle()
    const [socket] = socketsFor("pty_1")
    socket!.connect()

    host.querySelector<HTMLButtonElement>("[data-codepuppy-terminal-close='pty_1']")!.click()
    await settle()
    await sleep(50)
    expect(calls("DELETE", /^\/api\/pty\/pty_1$/)).toHaveLength(1)
    expect(host.querySelector("[data-codepuppy-terminal-tab='pty_1']")).not.toBeNull()
    expect(socket!.closedWith).toBeUndefined()
    expect(FakeTerminal.all[0]!.disposed).toBe(false)
    expect(document.body.textContent).toContain("没能关闭这个终端")
  })

  test("foot and stage: the environment segment is the engine command's shell name; the emulator uses the always-dark stage palette (REQ-125 #576/#579)", async () => {
    const { engine } = ptyEngine([ptyInfo("pty_1", "Terminal 1")])
    const { host, handle } = mountTerminal(engine)
    await settle()

    const foot = host.querySelector<HTMLElement>("[data-codepuppy-terminal-foot]")!
    // 期望值锚回已批稿 docs/design/current/session-workspace/design.html 的 `<span>zsh</span>`。
    expect(foot.querySelector("[data-codepuppy-terminal-foot-env]")!.textContent).toBe("zsh")
    expect(foot.querySelector("[data-codepuppy-terminal-foot-state]")!.getAttribute("data-codepuppy-terminal-foot-state")).toBe("running")
    expect(FakeTerminal.all[0]!.options.theme).toMatchObject({ background: "#0a0b0d", foreground: "#d4d4d8" })

    // 引擎不给 command → 环境段消失,状态段仍在(缺数据不伪造)。
    const surface = handle().surface as ReturnType<typeof channelStore.createTerminalSessions>
    surface.applyEvent({ type: "pty.updated", info: ptyInfo("pty_1", "Terminal 1", { command: "" }) })
    await settle()
    expect(host.querySelector("[data-codepuppy-terminal-foot-env]")).toBeNull()
    expect(host.querySelector("[data-codepuppy-terminal-foot-state]")).not.toBeNull()
  })

  test("identity: snapshot changes that keep the session identity never re-mint the channel; without the workspace host the panel falls closed", async () => {
    const { engine } = ptyEngine([ptyInfo("pty_1", "Terminal 1")])
    const [title, setTitle] = solid.createSignal("整理架构说明")
    const { minted } = mountTerminal(engine, { title })
    await settle()
    setTitle("改了标题")
    await settle()
    expect(minted.filter(Boolean)).toHaveLength(1)
    expect(socketsFor("pty_1")).toHaveLength(1)

    const { host: bare, minted: none } = mountTerminal(engine, { host: false })
    await settle()
    expect(none).toEqual([undefined])
    expect(bare.querySelector("[data-codepuppy-terminal-empty]")).not.toBeNull()
  })
})
