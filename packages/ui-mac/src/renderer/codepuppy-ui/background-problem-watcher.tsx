import { DOCUMENT_RUNTIME_LAUNCH_SERVER } from "../../../../util/src/codepuppy-document"
import { useConnectorLaunchSnapshots } from "../extensions/connector-launch-client"
import { connectorLaunchPresentation } from "../extensions/connector-launch-presentation"
import { runConnectorLaunchAction } from "../extensions/connector-launch-actions"
import { loadDefaultWorkspaceDir } from "./default-workspace"
import { activeSessionIdentity } from "./active-session-directory"
import { pushToast } from "./Toast"
// 工具服务(连接器)连不上 → 「未恢复问题」入口(SPEC-error-message-lifetime v2 AC-01/05/06,`#1687`;
// owner 2026-11-12 选 A:连不上的连接器**不弹提示**,只进入口,重连后自动移除)。
//
// 无界面子组件,挂在 index.tsx。时机:第一次读 `mcp.status` 放在启动静默窗口结束之后(`startupQuietEnded`),
// 启动期不多发任何请求,窗口内失败又自己连上的什么都不留;之后在引擎事件 `mcp*` / 实例释放与运行时恢复
// `ready` 时重读。事件走自己的一条全局订阅:定制中心那条订阅活在 `useExtensions` 里、直到定制中心第一次
// 打开才建立(启动性能决定,`use-extensions.ts` 的 A2 lazy),没有可共享的应用级订阅。
//
// 只用入口那一半的公开入口:失败 = `putProblem({ attention: false })`,恢复 = `resolveProblem`。
// 需要重新登录(`needs_auth`)是要用户动手的项:条目上的操作就是去授权,做了即离开入口(R2),
// 授权后若仍要登录,下一次读状态会把它放回来。
import { createEffect, createMemo, createResource, createSignal, on, onCleanup, type Accessor } from "solid-js"
// CLIENT subpath only — the v2 barrel pulls Node-only deps that break the renderer (see ADR-008).
import { type EngineClient } from "../services/engine-client"
import { authenticateMcp, createMcpControl, createMcpSignIns } from "../services/engine-mcp-signin"
import type { ServerInfo } from "../sidebar/use-projects"
import { isConnected, isDisabled, isPending, needsAuth } from "../extensions/use-extensions"
import { catalog } from "../extensions/catalog-source"
import { installedRowKey, openExtHubAt, openPackageManagement } from "../extensions/ext-hub-state"
import { extIpc, extensionsIpc } from "../extensions/ext-ipc"
import { EXTENSION_PROBLEM_COPY } from "../extensions/package-copy"
import type { ExtensionStatusProjectionV1 } from "../../shared/extension-status-projection"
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

/** #1994 §4.3.3:扩展包在入口里的那一条 —— 只读 main 的状态投影;已启用 / 正在连 / 停用都不是问题。 */
export function extensionProblemOf(item: ExtensionStatusProjectionV1): { title: string; attention: boolean; action: { label: string; kind: "authorize" | "configure" | "reconnect" | "retry" | "view" } } | undefined {
  const name = item.displayName ?? item.packageId
  switch (item.display.state) {
    case "needs_auth":
      return { title: EXTENSION_PROBLEM_COPY.needs_auth(name), attention: true, action: { label: EXTENSION_PROBLEM_COPY.authorize, kind: "authorize" } }
    case "needs_config":
      return { title: EXTENSION_PROBLEM_COPY.needs_config(name), attention: true, action: { label: EXTENSION_PROBLEM_COPY.fillKey, kind: "configure" } }
    case "authorized_disconnected":
      return { title: EXTENSION_PROBLEM_COPY.authorized_disconnected(name), attention: false, action: { label: EXTENSION_PROBLEM_COPY.reconnect, kind: "reconnect" } }
    case "startup_isolated":
      return { title: EXTENSION_PROBLEM_COPY.startup_isolated(name), attention: false, action: { label: EXTENSION_PROBLEM_COPY.retry, kind: "retry" } }
    case "error":
      return item.components.some((component) => component.auth.kind === "client_config_error")
        ? { title: EXTENSION_PROBLEM_COPY.auth_failed(name), attention: true, action: { label: EXTENSION_PROBLEM_COPY.authorize, kind: "authorize" } }
        : { title: EXTENSION_PROBLEM_COPY.failed(name), attention: false, action: { label: EXTENSION_PROBLEM_COPY.view, kind: "view" } }
    default:
      return undefined
  }
}

const packageKeyOf = (item: ExtensionStatusProjectionV1) => `package\0${item.packageId}\0${item.scopeKey}`

export function BackgroundProblemWatcher(props: { server: Accessor<ServerInfo | undefined> }) {
  /** 连接器状态表与读出它的目录(登录要在同一个目录里做:只在项目里配置的连接器,别的目录没有它)。 */
  const [status, setStatus] = createSignal<{ data: Record<string, unknown>; directory?: string }>({ data: {} })
  /** 上一次「登录」没有完成的连接器:它的条目原地带上失败说明,直到下一次点登录。 */
  const [signInFailed, setSignInFailed] = createSignal<ReadonlySet<string>>(new Set())
  const [watching, setWatching] = createSignal(false)
  const [defaultDirectory] = createResource(watching, loadDefaultWorkspaceDir)
  const launch = useConnectorLaunchSnapshots(() => watching() ? activeSessionIdentity()?.directory ?? defaultDirectory() : undefined, props.server)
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
  const watchedDirectory = () => activeSessionIdentity()?.directory ?? defaultDirectory()

  async function readPackages() {
    const api = extensionsIpc()
    const gen = generation
    if (!api) return
    const directory = watchedDirectory()
    try {
      const items = await api.status(directory ? { directory } : undefined)
      if (disposed || gen !== generation || directory !== watchedDirectory()) return
      setProjections(Array.isArray(items) ? items : [])
    } catch {
      /* transient — keep the previous projection */
    }
  }

  function runPackageAction(item: ExtensionStatusProjectionV1, kind: "authorize" | "configure" | "reconnect" | "retry" | "view") {
    const key = { packageId: item.packageId, scopeKey: item.scopeKey }
    // 原生单条连接器没有包管理页:授权走窗口的同一份登录登记,其余定位到连接器页的那一行。
    const connector = item.surface === "native" ? item.components.find((component) => component.kind === "mcp" && component.name)?.name : undefined
    if (connector && kind === "authorize" && client) {
      const c = client
      return void authenticate(c, connector, watchedDirectory()).catch(() => undefined).then(() => Promise.all([readStatus(), readPackages()]))
    }
    if (connector && (kind === "authorize" || kind === "configure" || kind === "view")) return viewConnector(connector)
    if (item.surface === "native" && kind === "view") return openExtHubAt("connectors")
    if (kind === "authorize") return openPackageManagement(item.packageId, "connectors", undefined, "prompt_oauth")
    if (kind === "configure") return openPackageManagement(item.packageId, "connectors", undefined, "prompt_api_key")
    if (kind === "view") return openPackageManagement(item.packageId)
    const recover =
      kind === "retry" && item.components.some((component) => component.loaded === "tripped")
        ? extIpc.hostCode.recover({ ...key, action: "retry" }).then((result) => result.ok)
        : (extensionsIpc()?.reconnect(key).then((result) => result.ok) ?? Promise.resolve(false))
    // 要重新授权 / 允许时(重试被拒),带到管理页由用户确认,不在后台替他放行。
    void recover
      .catch(() => false)
      .then((ok) => {
        if (ok) return
        if (connector) viewConnector(connector)
        else if (item.surface === "native") openExtHubAt("connectors")
        else openPackageManagement(item.packageId)
      })
      .then(() => readPackages())
  }

  async function readStatus() {
    const c = client
    const gen = generation
    // #2000 F1:按用户正在看的那个目录读;不带目录的读会让引擎为它的临时目录另起一个实例(连同全部连接器)。
    const directory = watchedDirectory()
    if (!c || !directory) return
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
      : authenticateMcp(c.api, { name, directory, openLink: (url) => window.api.openLink(url), track: createMcpSignIns().track })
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
      // 已装包里的连接器:它的状态由下面的包投影说,这里不再按 `mcp.list` 推导第二遍。
      if (managedNames().has(name)) continue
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
    const onEvent = (_directory: string, event: { type: string }) => {
      if (gen !== generation) return
      if (event.type.startsWith("mcp") || event.type === "server.instance.disposed") {
        void readStatus()
        // 连接器状态变了,投影也跟着变:同一个事件重读一次包状态(R1 #8)。
        void readPackages()
      }
    }
    const shared = props.server()?.events
    if (!shared) return
    const stop = shared(onEvent)
    signal.addEventListener("abort", stop, { once: true })
  }

  onCleanup(
    subscribeRuntimeRecovery((state) => {
      if (state.status === "ready") {
        void readStatus()
        void readPackages()
      }
    }),
  )
  // 换了当前会话的工作目录:按新目录重读包状态(项目作用域的包随之出现 / 消失)与连接器状态。
  createEffect(
    on(watchedDirectory, () => {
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
