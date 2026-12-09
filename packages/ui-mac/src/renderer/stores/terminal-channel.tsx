// Slice 2c(#1910,ADR-056 决定 2「terminal PTY host」):工作区级的终端会话与输出。
//
// 取代冻结包 `context/terminal.tsx` + `components/terminal.tsx`:列出/新建/关闭引擎 PTY、当前激活项、焦点请求,
// 形状满足右栏终端面板已有的 `TerminalEngineSurface` / `TerminalEngineHandle`(`terminal-engine-adapter-core.ts`)。
// 引擎侧 `pty.created/updated/exited/deleted` 经 `applyEvent` 并入(事件流归引擎同步 store,2d 接线)。
// 输出:每个 PTY 一份常驻的「仿真器视图 + 输出流」(`services/terminal-renderer`、`services/pty-client`),
// 第一次挂载时建立,页签切换或 `display: none` 隐藏只把视图元素搬走,不断流、不重放;断线由输出流按游标续读。
// PTY 已退出或已不存在 ⇒ 同标题新建一个顶替原位(每个标题只顶替一次,防循环)。PTY 移除或工作区释放时销毁视图与流。
import { createContext, createEffect, createSignal, onCleanup, onMount, useContext, type Accessor, type Component, type ParentProps } from "solid-js"
import type { CodePuppySessionIdentity } from "../codepuppy-ui/session-workspace/session-workspace-core"
import {
  mintTerminalEngineChannel,
  type TerminalEngineHandle,
  type TerminalEnginePTY,
  type TerminalEngineSurface,
  type TerminalTabLabels,
} from "../codepuppy-ui/session-rail/terminal/terminal-engine-adapter-core"
import type { CodePuppyTerminalEngineChannel } from "../codepuppy-ui/session-rail/terminal/terminal-rail-core"
import { createPtyClient, openPtyStream, PtyRequestError, type PtyEndpoint, type PtyInfo, type PtyStream } from "../services/pty-client"
import { pushToast } from "../codepuppy-ui/Toast"
import { createTerminalView, type TerminalView } from "../services/terminal-renderer"
import { matchKeybind, parseKeybind } from "./commands"

/** 终端里按下时交还外层的键位(右栏终端开关)。 */
export const TERMINAL_TOGGLE_KEYBIND = "ctrl+`"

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
  /** 该 PTY 的常驻视图(首次调用时建立视图与输出流)。 */
  view(id: string): TerminalView
  dispose(): void
}

export type TerminalSessionsOptions = { endpoint: PtyEndpoint; mac: boolean; openLink(url: string): void }

type Live = { view: TerminalView; stream: PtyStream }

/** 顶替记账用的键:编号优先,其次标题(顶替出来的新 PTY 沿用同一标题,所以同一个键)。 */
export const recoveryKey = (pty: TerminalEnginePTY) => String(pty.titleNumber || pty.title || pty.id)

export function createTerminalSessions(options: TerminalSessionsOptions): TerminalSessions {
  const client = createPtyClient(options.endpoint)
  const toggle = parseKeybind(TERMINAL_TOGGLE_KEYBIND, options.mac)
  const [ptys, setPtys] = createSignal<TerminalEnginePTY[]>([])
  const [active, setActive] = createSignal<string>()
  const [ready, setReady] = createSignal(false)
  const [focusRequest, setFocusRequest] = createSignal<string>()
  const lives = new Map<string, Live>()
  const recovered = new Set<string>()

  const release = (id: string) => {
    const live = lives.get(id)
    if (!live) return
    lives.delete(id)
    live.stream.close()
    live.view.dispose()
  }

  const remove = (id: string) => {
    release(id)
    setActive(nextActive(ptys(), id, active()))
    setPtys((list) => list.filter((pty) => pty.id !== id))
  }

  /** 输出流放弃(PTY 已退出/已不存在):同标题新建一个顶替原位,每个标题只顶替一次。 */
  const recover = (id: string) => {
    const pty = ptys().find((item) => item.id === id)
    if (!pty || recovered.has(recoveryKey(pty))) return remove(id)
    recovered.add(recoveryKey(pty))
    release(id)
    void client.create({ title: pty.title }).then(
      (info) => {
        const next = toTerminalPTY(info)
        setPtys((list) => list.map((item) => (item.id === id ? next : item)))
        if (active() === id) setActive(next.id)
      },
      () => remove(id),
    )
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
      // U05:先让引擎删掉,删成(或它本来就没了)才收起页签;删不掉 ⇒ 进程还在跑,页签留着并说明没关掉。
      // 过去先收页签再删、失败吞掉:进程照跑,用户却再也看不到它。
      const failure = await client.remove(id).then(
        () => undefined,
        (error: unknown) => (error instanceof PtyRequestError && error.status === 404 ? undefined : error),
      )
      if (!failure) return remove(id)
      pushToast({ kind: "error", title: "没能关闭这个终端", detail: "它还在运行，请再试一次。" })
    },
    new(input) {
      const title = `Terminal ${nextTerminalNumber(ptys())}`
      void client.create({ title }).then((info) => {
        setPtys((list) => foldPtyEvent(list, { type: "pty.created", info }))
        setActive(info.id)
        if (input?.focus) setFocusRequest(info.id)
      })
    },
    requestFocus: (id) => setFocusRequest(id ?? active()),
    cancelFocus: () => setFocusRequest(undefined),
    applyEvent(event) {
      if (event.type === "pty.exited" || event.type === "pty.deleted") return remove(event.id)
      if (event.info.status === "exited") return remove(event.info.id)
      setPtys((list) => foldPtyEvent(list, event))
    },
    view(id) {
      const existing = lives.get(id)
      if (existing) return existing.view
      let stream: PtyStream | undefined
      const view = createTerminalView({
        onInput: (data) => stream?.send(data),
        onSize: (cols, rows) => void client.update(id, { size: { cols, rows } }).catch(() => {}),
        openLink: options.openLink,
        passthrough: (event) => matchKeybind(toggle, event),
      })
      stream = openPtyStream(options.endpoint, id, {
        onData: (data) => view.write(data),
        onConnect: () => {
          const pty = ptys().find((item) => item.id === id)
          if (pty) recovered.delete(recoveryKey(pty))
        },
        onFail: () => recover(id),
      })
      lives.set(id, { view, stream })
      return view
    },
    dispose() {
      for (const id of [...lives.keys()]) release(id)
    },
  }
}

/** 引擎输出组件:把该 PTY 的常驻视图搬进自己的容器;卸载只搬走,不销毁。 */
export function createEngineOutput(sessions: TerminalSessions): Component<{ instanceID: string }> {
  return (props) => {
    let host: HTMLDivElement | undefined
    onMount(() => {
      createEffect(() => {
        if (!host || !sessions.all().some((pty) => pty.id === props.instanceID)) return
        const view = sessions.view(props.instanceID)
        host.replaceChildren(view.element)
        view.fit()
        if (sessions.focusRequest() !== props.instanceID) return
        void view.ready.then(() => {
          view.focus()
          sessions.cancelFocus()
        })
      })
    })
    onCleanup(() => host?.replaceChildren())
    return <div ref={host} class="a-term-host" data-prevent-autofocus />
  }
}

const TerminalContext = createContext<TerminalEngineHandle>()

/** 每个工作区(服务器 + 目录)一份;切换工作区时外壳按工作区键重建,旧的随之释放。 */
export function TerminalChannelProvider(props: ParentProps<TerminalSessionsOptions>) {
  const sessions = createTerminalSessions(props)
  onCleanup(() => sessions.dispose())
  const handle: TerminalEngineHandle = { surface: sessions, EngineOutput: createEngineOutput(sessions) }
  return <TerminalContext.Provider value={handle}>{props.children}</TerminalContext.Provider>
}

/** 引擎句柄(面板消费的 surface + 输出组件)。 */
export function useTerminalEngineHandle(): TerminalEngineHandle {
  const handle = useContext(TerminalContext)
  if (!handle) throw new Error("useTerminalEngineHandle must be used within TerminalChannelProvider")
  return handle
}

/** 给某会话铸一份带三元身份的终端 channel(右栏终端面板的消费合同);身份缺席即缺席。 */
export function useTerminalEngineChannel(identity: CodePuppySessionIdentity | undefined, labels: TerminalTabLabels): CodePuppyTerminalEngineChannel | undefined {
  return mintTerminalEngineChannel({ engine: useTerminalEngineHandle(), identity, labels })
}
