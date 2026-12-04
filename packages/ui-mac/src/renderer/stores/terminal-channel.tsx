// Slice 2c(#1910,ADR-056 决定 2「terminal PTY host」):工作区级的终端会话状态。
//
// 取代冻结包 `context/terminal.tsx` 的 PTY 页签状态:列出/新建/关闭引擎 PTY、当前激活项、焦点请求;
// 形状满足右栏终端面板已有的 `TerminalEngineSurface`(`terminal-engine-adapter-core.ts`),面板不用改。
// 引擎侧的 `pty.created/updated/exited/deleted` 事件经 `foldPtyEvent` 并入(事件流归引擎同步 store,2b/2d 接线)。
// 输出通道:`connect(id)` 开一条 `services/pty-client` 的流(断线按游标续读);重新挂载时从游标 0 重连,
// 由引擎保留的缓冲重放,不在窗口里另存一份输出。
// 未含终端仿真器(把字节画成字符格的那一层,`EngineOutput`):仿真器选型待定,见 #1910 2c 回执。
import { createContext, createSignal, useContext, type Accessor, type ParentProps } from "solid-js"
import type { TerminalEnginePTY, TerminalEngineSurface } from "../codepuppy-ui/session-rail/terminal/terminal-engine-adapter-core"
import { createPtyClient, openPtyStream, type PtyEndpoint, type PtyInfo, type PtyStream, type PtyStreamOptions } from "../services/pty-client"

const TITLE_TEMPLATES = ["Terminal {{number}}", "محطة طرفية {{number}}", "Терминал {{number}}", "ターミナル {{number}}", "터미널 {{number}}", "เทอร์มินัล {{number}}", "终端 {{number}}", "終端機 {{number}}"]

/** 默认标题里的编号(引擎各语种的「终端 N」);不是默认标题返回 undefined。 */
export function terminalTitleNumber(title: string): number | undefined {
  for (const template of TITLE_TEMPLATES) {
    const [head, tail] = template.split("{{number}}") as [string, string]
    if (!title.startsWith(head) || !title.endsWith(tail)) continue
    const digits = title.slice(head.length, title.length - tail.length)
    if (/^[1-9]\d*$/.test(digits)) return Number(digits)
  }
  return undefined
}

/** 新终端取最小的未占用编号。 */
export function nextTerminalNumber(ptys: readonly TerminalEnginePTY[]) {
  const used = new Set(ptys.map((pty) => pty.titleNumber).filter((number) => number > 0))
  let number = 1
  while (used.has(number)) number++
  return number
}

export function toTerminalPTY(info: PtyInfo): TerminalEnginePTY {
  return { id: info.id, title: info.title, titleNumber: terminalTitleNumber(info.title) ?? 0, command: info.command }
}

export type PtyEvent =
  | { type: "pty.created" | "pty.updated"; info: PtyInfo }
  | { type: "pty.exited"; id: string }
  | { type: "pty.deleted"; id: string }

/** 引擎事件并入列表:新建追加、更新原位替换、退出或删除即移除(在列 = 存活)。 */
export function foldPtyEvent(ptys: readonly TerminalEnginePTY[], event: PtyEvent): TerminalEnginePTY[] {
  if (event.type === "pty.exited" || event.type === "pty.deleted") return ptys.filter((pty) => pty.id !== event.id)
  const next = toTerminalPTY(event.info)
  if (event.info.status === "exited") return ptys.filter((pty) => pty.id !== next.id)
  return ptys.some((pty) => pty.id === next.id) ? ptys.map((pty) => (pty.id === next.id ? next : pty)) : [...ptys, next]
}

/** 移除后谁接任激活:被移除的是当前项时取它后面一项,没有则前面一项。 */
export function nextActive(ptys: readonly TerminalEnginePTY[], removed: string, active: string | undefined) {
  if (active !== removed) return active
  const index = ptys.findIndex((pty) => pty.id === removed)
  return ptys[index + 1]?.id ?? ptys[index - 1]?.id
}

export type TerminalSessions = TerminalEngineSurface & {
  all: Accessor<TerminalEnginePTY[]>
  focusRequest: Accessor<string | undefined>
  applyEvent(event: PtyEvent): void
  connect(id: string, options: Omit<PtyStreamOptions, "cursor">): PtyStream
  resize(id: string, cols: number, rows: number): Promise<void>
}

export function createTerminalSessions(endpoint: PtyEndpoint): TerminalSessions {
  const client = createPtyClient(endpoint)
  const [ptys, setPtys] = createSignal<TerminalEnginePTY[]>([])
  const [active, setActive] = createSignal<string>()
  const [ready, setReady] = createSignal(false)
  const [focusRequest, setFocusRequest] = createSignal<string>()

  const remove = (id: string) => {
    setActive(nextActive(ptys(), id, active()))
    setPtys((list) => list.filter((pty) => pty.id !== id))
  }

  void client.list().then(
    (list) => {
      setPtys(list.filter((info) => info.status === "running").map(toTerminalPTY))
      setActive((current) => current ?? ptys()[0]?.id)
      setReady(true)
    },
    () => setReady(true),
  )

  return {
    ready,
    all: ptys,
    active,
    focusRequest,
    open: (id) => setActive(id),
    async close(id) {
      remove(id)
      await client.remove(id).catch(() => {})
    },
    new(options) {
      const title = `Terminal ${nextTerminalNumber(ptys())}`
      void client.create({ title }).then((info) => {
        setPtys((list) => foldPtyEvent(list, { type: "pty.created", info }))
        setActive(info.id)
        if (options?.focus) setFocusRequest(info.id)
      })
    },
    requestFocus: (id) => setFocusRequest(id ?? active()),
    cancelFocus: () => setFocusRequest(undefined),
    applyEvent(event) {
      if (event.type === "pty.exited" || event.type === "pty.deleted") return remove(event.id)
      setPtys((list) => foldPtyEvent(list, event))
    },
    connect: (id, options) => openPtyStream(endpoint, id, { ...options, cursor: 0 }),
    resize: async (id, cols, rows) => {
      await client.update(id, { size: { cols, rows } })
    },
  }
}

const TerminalContext = createContext<TerminalSessions>()

/** 每个工作区(服务器 + 目录)一份;切换工作区时外壳按工作区键重建。 */
export function TerminalChannelProvider(props: ParentProps<{ endpoint: PtyEndpoint }>) {
  return <TerminalContext.Provider value={createTerminalSessions(props.endpoint)}>{props.children}</TerminalContext.Provider>
}

export function useTerminalSessions(): TerminalSessions {
  const sessions = useContext(TerminalContext)
  if (!sessions) throw new Error("useTerminalSessions must be used within TerminalChannelProvider")
  return sessions
}
