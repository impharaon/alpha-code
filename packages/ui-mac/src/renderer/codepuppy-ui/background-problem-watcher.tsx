import { DOCUMENT_RUNTIME_LAUNCH_SERVER } from "../../../../util/src/codepuppy-document"
import { sameDirectory } from "../../../../util/src/path"
import { useConnectorLaunchSnapshots } from "../extensions/connector-launch-client"
import { connectorLaunchPresentation } from "../extensions/connector-launch-presentation"
import { runConnectorLaunchAction } from "../extensions/connector-launch-actions"
import { pushToast } from "./Toast"
// 工具服务(连接器)连不上 → 「未恢复问题」入口(SPEC-error-message-lifetime v2 AC-01/05/06,`#1687`;
// owner 2026-11-12 选 A:连不上的连接器**不弹提示**,只进入口,重连后自动移除)。
//
// 无界面子组件,挂在 index.tsx。读的目录只有一个:窗口正在看的目录(`directory`,#2000 K2 —— 会话 / 草稿的目录,
// 首页是首页所在的目录;窗口还没定下来时什么都不读,已列的问题原样保留)。
// 时机:第一次读 `mcp.status` 放在启动静默窗口结束之后(`startupQuietEnded`),
// 启动期不多发任何请求,窗口内失败又自己连上的什么都不留;之后在所看目录的引擎事件 `mcp*`、换目录与运行时恢复
// `ready` 时重读(实例释放不重读:读会把刚回收的目录重新起来,#2000 item 21)。事件走自己的一条全局订阅:定制中心那条订阅活在 `useExtensions` 里、直到定制中心第一次
// 打开才建立(启动性能决定,`use-extensions.ts` 的 A2 lazy),没有可共享的应用级订阅。
//
// 只用入口那一半的公开入口:失败 = `putProblem({ attention: false })`,恢复 = `resolveProblem`。
// 需要重新登录(`needs_auth`)是要用户动手的项:条目上的操作就是去授权,做了即离开入口(R2),
// 授权后若仍要登录,下一次读状态会把它放回来。
import { createEffect, createMemo, createSignal, on, onCleanup, type Accessor } from "solid-js"
// CLIENT subpath only — the v2 barrel pulls Node-only deps that break the renderer (see ADR-008).
import { type EngineClient } from "../services/engine-client"
import { authenticateMcp, createMcpControl } from "../services/engine-mcp-signin"
import type { ServerInfo } from "../sidebar/use-projects"
import { isConnected, isDisabled, isPending, needsAuth } from "../extensions/use-extensions"
import { catalog } from "../extensions/catalog-source"
import { installedRowKey, openExtHubAt } from "../extensions/ext-hub-state"
import { extensionsIpc } from "../extensions/ext-ipc"
import { runExtensionProblemAction } from "../extensions/extension-problem-action"
import { extensionStatusWord, type ExtensionProblemAction } from "../extensions/extension-status-word"
import type { ExtensionStatusProjectionV1 } from "../../../../ext/host/shared/extension-status-projection"
import { subscribeRuntimeRecovery } from "../runtime-recovery"
import { t } from "../i18n"
import { putProblem } from "./problems"
import { resolveProblem, startupQuietEnded } from "./Toast"

type Client = EngineClient

const keyOf = (name: string) => `connector\0${name}`

/** 用户认得的名字:随包目录里的显示名,找不到才用服务名。 */
function displayName(name: string): string {
  // #1760 Q1: the document runtime's preparation row has a reserved name that no catalog entry can carry.
  if (name === DOCUMENT_RUNTIME_LAUNCH_SERVER) return t("codepuppy.problems.documentRuntime")
  return catalog().entries.find((entry) => entry.type === "mcp" && entry.name === name)?.displayName ?? name
}

/** 「查看」:打开连接器页并定位到这个服务的那一行(`#1691`)。 */
function viewConnector(name: string) {
  openExtHubAt("connectors", installedRowKey("mcp", name))
}

/** #1994 §4.3.3 / #2000:扩展包在入口里的那一条 —— 与列表、左栏、详情同一张词表(`extension-status-word.ts`);
 *  已启用 / 正在连 / 已关闭 / 在这个文件夹里不适用都不是问题。 */
export function extensionProblemOf(item: ExtensionStatusProjectionV1): { title: string; attention: boolean; action: { label: string; kind: ExtensionProblemAction } } | undefined {
  const problem = extensionStatusWord(item)?.problem
  if (!problem) return undefined
  return { title: problem.title(item.displayName ?? item.packageId), attention: problem.attention, action: problem.action }
}

const packageKeyOf = (item: ExtensionStatusProjectionV1) => `package\0${item.packageId}\0${item.scopeKey}`

export function BackgroundProblemWatcher(props: { server: Accessor<ServerInfo | undefined>; directory: Accessor<string | undefined> }) {
  /** 连接器状态表与读出它的目录(登录要在同一个目录里做:只在项目里配置的连接器,别的目录没有它)。 */
  const [status, setStatus] = createSignal<{ data: Record<string, unknown>; directory?: string }>({ data: {} })
  /** 上一次「登录」没有完成的连接器:它的条目原地带上失败说明,直到下一次点登录。 */
  const [signInFailed, setSignInFailed] = createSignal<ReadonlySet<string>>(new Set())
  const [watching, setWatching] = createSignal(false)
  const watchedDirectory = () => props.directory()
  /** #2000 item 21:正在看的目录的实例被释放了、之后它还没再发过任何事件。这段时间谁都不读它(两个读取都会取得或新建实例,
   *  main 的包状态投影也读引擎):main 的扩展状态通知是全局的,不说明这个目录活着。它自己再发事件(实例又起来了)、
   *  或窗口换了目录才放开。 */
  let released: string | undefined
  const readable = (directory: string | undefined): directory is string => !!directory && !(released !== undefined && sameDirectory(released, directory))
  const launch = useConnectorLaunchSnapshots(() => (watching() ? watchedDirectory() : undefined), props.server)
  let disposed = false
  let generation = 0
  let client: Client | undefined
  /** 上一次读到时在入口里的服务名(下一次读不到或已恢复的,从入口移除)。 */
  let listed = new Set<string>()
  // #1994 §4.3.3:扩展包的问题只读 main 的状态投影;投影里归某个已装包(含原生单条连接器)的连接器,
  // 不再按 `mcp.list` 另推一遍 —— 归属也只读投影,不读另一份已装列表。
  const [projections, setProjections] = createSignal<readonly ExtensionStatusProjectionV1[]>([])
  const managedNames = createMemo(
    () => new Set(projections().flatMap((item) => item.components.flatMap((component) => (component.kind === "mcp" && component.name ? [component.name] : [])))),
  )

  async function readPackages() {
    const api = extensionsIpc()
    const gen = generation
    if (!api) return
    const directory = watchedDirectory()
    // 窗口还没定下目录:不读(不带目录的读由 main 落到默认目录,会把它起来),保留上一次的投影;被释放的目录同样不读。
    if (!readable(directory)) return
    try {
      const items = await api.status({ directory })
      if (disposed || gen !== generation || directory !== watchedDirectory()) return
      setProjections(Array.isArray(items) ? items : [])
    } catch {
      /* transient — keep the previous projection */
    }
  }

  function runPackageAction(item: ExtensionStatusProjectionV1, kind: ExtensionProblemAction) {
    const c = client
    void runExtensionProblemAction(item, kind, c ? { authenticate: (connector) => authenticate(c, connector, watchedDirectory()) } : {}).then(() =>
      Promise.all([readStatus(), readPackages()]),
    )
  }

  async function readStatus() {
    const c = client
    const gen = generation
    // #2000 F1:按用户正在看的那个目录读;不带目录的读会让引擎为它的临时目录另起一个实例(连同全部连接器)。
    const directory = watchedDirectory()
    if (!c || !readable(directory)) return
    let data: Record<string, unknown> | undefined
    try {
      data = await createMcpControl(c.api).list(directory)
    } catch {
      return
    }
    if (disposed || gen !== generation || directory !== watchedDirectory()) return
    setStatus({ data, directory })
  }

  /** 授权走窗口的同一份登录登记(壳层给了就用它,登录对话框据此显示)。 */
  const authenticate = (c: Client, name: string, directory?: string) => {
    const shared = props.server()?.auth
    return shared
      ? shared.mcp.authenticate(directory, name)
      : authenticateMcp(c.api, { name, directory, openLink: (url) => window.api.openLink(url), track: () => () => {} })
  }

  /** 条目上的「登录」:在读出状态的那个目录里登录;没完成(用户自己取消除外)就让条目带着失败说明回到原处。 */
  function signIn(c: Client, name: string, directory: string | undefined) {
    const mark = (failed: boolean) =>
      setSignInFailed((names) => {
        const next = new Set(names)
        if (failed) next.add(name)
        else next.delete(name)
        return next
      })
    mark(false)
    void authenticate(c, name, directory)
      .then(
        (result) => result.status === "connected" || result.status === "disabled" || result.code === "cancelled",
        () => false,
      )
      .then((done) => {
        if (!done) mark(true)
        return readStatus()
      })
  }

  createEffect(() => {
    const current = status()
    const c = client
    if (!watching() || !c || disposed) return
    const next = new Set<string>()
    const snapshots = launch()
    const names = new Set([...Object.keys(current.data), ...snapshots.map((snapshot) => snapshot.identity.server)])
    for (const name of names) {
      const info = current.data[name]
      // 已装包里的连接器(含原生单条连接器):它的状态只由下面的包投影说 —— 启动快照与 `mcp.list` 都不再另推一遍(#2000)。
      if (managedNames().has(name)) continue
      const snapshot = snapshots.find((value) => value.identity.server === name)
      if (snapshot) {
        const presentation = connectorLaunchPresentation(snapshot.state)
        if (!presentation.problem) continue
        const key = `connector\0${JSON.stringify([snapshot.identity.directory, snapshot.identity.server, snapshot.sidecarGeneration, snapshot.identity.attempt])}`
        next.add(key)
        putProblem({ key, title: `${displayName(name)} · ${presentation.reason}`, detail: presentation.detail, attention: false,
          ...(presentation.action ? { action: { label: presentation.action.label, run: () => { void runConnectorLaunchAction(snapshot, presentation.action!.kind, (server) => authenticate(c, server, snapshot.identity.directory)).catch((error) => pushToast({ kind: "error", title: error instanceof Error ? error.message : String(error) })) } } } : {}),
        })
        continue
      }
      if (isConnected(info) || isDisabled(info) || isPending(info)) continue
      next.add(keyOf(name))
      const title = displayName(name)
      if (needsAuth(info)) {
        putProblem({
          key: keyOf(name),
          title: t("codepuppy.problems.connectorNeedsAuth", { name: title }),
          ...(signInFailed().has(name) ? { detail: t("codepuppy.ext.mcpAuthFailed") } : {}),
          action: { label: t("codepuppy.ext.mcpAuthorize"), run: () => signIn(c, name, current.directory) },
          attention: true,
        })
        continue
      }
      putProblem({
        key: keyOf(name),
        title: t("codepuppy.problems.connectorFailed", { name: title }),
        action: { label: t("codepuppy.problems.view"), run: () => viewConnector(name) },
        attention: false,
      })
    }
    for (const item of projections()) {
      const problem = extensionProblemOf(item)
      if (!problem) continue
      const key = packageKeyOf(item)
      next.add(key)
      putProblem({ key, title: problem.title, attention: problem.attention, action: { label: problem.action.label, run: () => runPackageAction(item, problem.action.kind) } })
    }
    for (const name of listed) if (!next.has(name)) resolveProblem(name)
    listed = next
  })

  /** 只经服务器的共享事件流订阅(DESIGN-v033-core-reliability §4.3);没给就没有事件。 */
  function follow(signal: AbortSignal, gen: number) {
    const onEvent = (directory: string, event: { type: string }) => {
      if (gen !== generation) return
      // #2000 item 21:只听正在看的那个目录。它自己的事件说明它的实例活着,读它不会新建什么;它被释放(空闲回收、重载)
      // 不是重读的理由 —— 两个读取都会取得或新建实例,刚回收的目录连同远端连接器就又起来了。释放后保留最后读到的状态,
      // 目录回来(重新引导它的是看着它的那一方,engine-sync 的 view)它发出的第一个事件就重读一次(包里没有连接器时
      // 不会有 MCP 事件,重载后插件没加载上这类问题也要读到);之后照旧只在 MCP 事件上重读;换了目录照旧重读。
      const watched = watchedDirectory()
      if (!watched || !sameDirectory(directory, watched)) return
      if (event.type === "server.instance.disposed") {
        released = watched
        return
      }
      const cameBack = released !== undefined
      released = undefined
      if (!cameBack && !event.type.startsWith("mcp")) return
      void readStatus()
      // 连接器状态变了,投影也跟着变:同一个事件重读一次包状态(R1 #8)。
      void readPackages()
    }
    const shared = props.server()?.events
    if (!shared) return
    const stop = shared(onEvent)
    signal.addEventListener("abort", stop, { once: true })
  }

  onCleanup(
    subscribeRuntimeRecovery((state) => {
      if (state.status === "ready") {
        // 新的引擎:上一台释放过什么不再算数。
        released = undefined
        void readStatus()
        void readPackages()
      }
    }),
  )
  // 换了当前会话的工作目录:按新目录重读包状态(项目作用域的包随之出现 / 消失)与连接器状态。
  createEffect(
    on(watchedDirectory, () => {
      // 窗口换了目录:读它就是看它(看着的目录由窗口重新引导),上一个目录的释放不再相关。
      released = undefined
      if (!watching()) return
      void readStatus()
      void readPackages()
    }, { defer: true }),
  )
  onCleanup(() => {
    disposed = true
    generation++
  })

  createEffect(() => {
    const info = props.server()
    if (!info) return
    const gen = ++generation
    const abort = new AbortController()
    onCleanup(() => {
      abort.abort()
      if (gen === generation) {
        client = undefined
        setWatching(false)
        setStatus({ data: {}, skipCloud: false })
        setProjections([])
        for (const key of listed) resolveProblem(key)
        listed = new Set()
      }
    })
    void startupQuietEnded().then(() => {
      if (disposed || gen !== generation) return
      client = info.client
      setWatching(true)
      void readStatus()
      void readPackages()
      const stopStatus = extensionsIpc()?.onStatusChanged(() => {
        if (gen === generation) void readPackages()
      })
      if (stopStatus) abort.signal.addEventListener("abort", stopStatus, { once: true })
      follow(abort.signal, gen)
    })
  })

  return null
}
