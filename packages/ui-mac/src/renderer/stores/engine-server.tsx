// `#1910` 2b(ADR-056 决定 2、4 的 server 级状态):当前连着哪个引擎服务器 —— 连接清单(本机 sidecar、WSL、手加的 HTTP)、
// 活动服务器切换、健康探测,以及每个服务器一个原生客户端(services/engine-client.ts)与一份同步 store(engine-sync.tsx)。
// 取代冻结 app 的 `useServer()` / `useServerSDK()` 的连接部分;项目展开、最近关闭这类布局记忆归 2c 的 layout store。
import { createContext, createEffect, onCleanup, Show, useContext, type Accessor, type JSX } from "solid-js"
import { createStore } from "solid-js/store"
import type { ServerConnection as Conn } from "../../shared/engine-types"
import { createEngineClient, ServerConnection, type EngineClient, type EngineClientOptions } from "../services/engine-client"
import { createEngineSync, EngineSyncProvider, type EngineSync } from "./engine-sync"

/** 活动服务器的健康探测间隔(与冻结 app 同值)。 */
export const HEALTH_POLL_MS = 10_000
export const HEALTH_TIMEOUT_MS = 3_000
/** 服务端事件流的心跳周期 —— 与 packages/server/src/handlers/event.ts 的 `Stream.tick("15 seconds")` 是同一个值(一致性检查在 engine-sync.test.ts)。 */
export const SERVER_HEARTBEAT_MS = 15_000
/** 事件流多久没有任何一帧(含心跳注释帧)就判半开、重订:两次心跳加一次探活超时(DESIGN-v033-core-reliability §4.1 规则 7)。 */
export const STREAM_STALL_MS = 2 * SERVER_HEARTBEAT_MS + HEALTH_TIMEOUT_MS
/** 「两次探活之间没有任何流活动」的探活失败到几次才算连不上(容忍一次瞬时失败的最小值)。 */
const QUIET_FAILURES_LIMIT = 2

export type EngineConnectionPhase = "cold-booting" | "unreachable" | "ready" | "reconnecting"
export type EngineConnectionState = {
  phase: EngineConnectionPhase
  /** 进入当前 phase 的时刻(ms) */
  since: number
  /** 最近一次收到事件流任何一帧(含 `: heartbeat` 注释帧)的时刻;从未收到为 undefined */
  lastActivityAt?: number
  /** 「两次探活之间没有任何流活动」前提下连续失败的探活次数 */
  quietProbeFailures: number
  /** 这个服务器是否曾进入过 ready(探活成功或收到流活动都算) */
  everReady: boolean
}

/** 同一服务器换了地址或口令就是另一个连接(新客户端);名字等展示字段不算。 */
const identity = (conn: Conn.Any) => `${ServerConnection.key(conn)}\n${conn.http.url}\n${conn.http.username ?? ""}\n${conn.http.password ?? ""}`

export type EngineServer = ReturnType<typeof createEngineServer>

export function createEngineServer(input: {
  defaultServer: Conn.Key
  servers: Accessor<readonly Conn.Any[]>
  client?: EngineClientOptions
  openLink?: (url: string) => void
  now?: () => number
  sleep?: (ms: number, signal: AbortSignal) => Promise<void>
}) {
  const now = input.now ?? Date.now
  // `primary` = 用户在浏览的服务器(左栏、⌘K「对话」、首页、新对话按它);`active` = 路由所指的服务器(DESIGN-v033-plugins-preview-office §4.9)。
  // 打开一段自动化会话只换 active;只有用户明确选服务器(choose)才改 primary。
  const [state, setState] = createStore({ active: input.defaultServer, primary: input.defaultServer, connection: {} as Record<string, EngineConnectionState> })
  const clients = new Map<string, { identity: string; client: EngineClient; sync: EngineSync }>()
  /** 每个服务器上一次探活结束的时刻(判「这次失败之前有没有流活动」)与上一次因停顿而重订的时刻。 */
  const probedAt = new Map<string, number>()
  const resubscribedAt = new Map<string, number>()

  // 运行中临时加入的连接(后台自动化引擎等);与传入清单按 key 去重,传入的优先。
  const [added, setAdded] = createStore<Conn.Http[]>([])
  const list = (): readonly Conn.Any[] => {
    const base = input.servers()
    const known = new Set(base.map((conn) => ServerConnection.key(conn)))
    return [...base, ...added.filter((conn) => !known.has(ServerConnection.key(conn)))]
  }
  const find = (key: Conn.Key) => list().find((conn) => ServerConnection.key(conn) === key)
  const current = () => find(state.active) ?? list()[0]

  /** 这个服务器的客户端与同步 store;连接身份变了就换新的,旧的停流。 */
  function entry(key: Conn.Key = state.active) {
    const conn = find(key) ?? (key === state.active ? current() : undefined)
    if (!conn) return undefined
    const resolved = ServerConnection.key(conn)
    const cached = clients.get(resolved)
    if (cached?.identity === identity(conn)) return cached
    cached?.sync.dispose()
    const client = createEngineClient(conn, input.client)
    const created = { identity: identity(conn), client, sync: createEngineSync({ client, openLink: input.openLink, onActivity: () => activity(resolved), sleep: input.sleep }) }
    clients.set(resolved, created)
    return created
  }

  const connectionOf = (key: string): EngineConnectionState => state.connection[key] ?? { phase: "cold-booting", since: now(), quietProbeFailures: 0, everReady: false }
  function update(key: string, change: Partial<EngineConnectionState>) {
    const previous = connectionOf(key)
    const next = { ...previous, ...change }
    if (next.phase !== previous.phase || !state.connection[key]) next.since = now()
    setState("connection", key, next)
  }

  /** 规则 3:收到任何一帧 ⇒ ready。 */
  function activity(key: string) {
    update(key, { lastActivityAt: now(), quietProbeFailures: 0, phase: "ready", everReady: true })
  }

  /** 规则 7:首次 ready 之后事件流停顿超过窗口 ⇒ 重订(不改 phase,HTTP 探活可能照样成功)。 */
  function checkStall(key: string) {
    const current = connectionOf(key)
    if (!current.everReady) return
    const reference = Math.max(current.lastActivityAt ?? current.since, resubscribedAt.get(key) ?? 0)
    if (now() - reference <= STREAM_STALL_MS) return
    resubscribedAt.set(key, now())
    clients.get(key)?.sync.reconnect("stream-stall")
  }

  async function checkHealth(key: Conn.Key = state.active) {
    const target = entry(key)
    if (!target) return false
    const resolved = ServerConnection.key(target.client.connection)
    const healthy = await Promise.race([
      target.client.health().then(() => true, () => false),
      new Promise<boolean>((resolve) => setTimeout(() => resolve(false), HEALTH_TIMEOUT_MS)),
    ])
    const previousProbe = probedAt.get(resolved)
    probedAt.set(resolved, now())
    const current = connectionOf(resolved)
    if (healthy) {
      update(resolved, { quietProbeFailures: 0, phase: "ready", everReady: true })
      // #1919 R1:探活刚把引擎判回 ready,事件流却还在退避里等 ⇒ 叫醒它立刻重订。
      if (current.phase !== "ready" && !target.sync.global.connected) target.sync.reconnect("probe-recovered")
    } else {
      // 规则 4:上一次探活之后有过流活动(引擎在忙着推事件)的失败不计数。
      const streamed = current.lastActivityAt !== undefined && (previousProbe === undefined || current.lastActivityAt > previousProbe)
      const failures = streamed ? 0 : current.quietProbeFailures + 1
      const quiet = failures >= QUIET_FAILURES_LIMIT
      // 规则 5 / 6:首次 ready 前不足两次仍是「正在启动」;之后两次进入重连,并重订事件流。
      const phase: EngineConnectionPhase = current.everReady ? (quiet ? "reconnecting" : current.phase) : quiet ? "unreachable" : "cold-booting"
      update(resolved, { quietProbeFailures: failures, phase })
      if (current.everReady && quiet) target.sync.reconnect("probe-failures")
    }
    checkStall(resolved)
    return healthy
  }

  return {
    get key() {
      return current() ? ServerConnection.key(current()!) : state.active
    },
    get current() {
      return current()
    },
    get list() {
      return list()
    },
    /** 用户在浏览的服务器:初值是默认服务器;只由 choose 改,自动化引擎的加入与打开不改它。 */
    get primaryKey(): Conn.Key {
      return state.primary
    },
    isLocal: () => ServerConnection.local(current()),
    /** 只给「路由所指即活动服务器」那条规则用(shell/root.tsx 的路由出口);用户选服务器走 choose。 */
    setActive(key: Conn.Key) {
      if (state.active !== key) setState("active", key)
    },
    /** 用户明确选服务器(连接门「换到 …」):同时设用户在浏览的服务器与活动服务器。 */
    choose(key: Conn.Key) {
      setState({ primary: key, active: key })
    },
    /** 加入一个 HTTP 连接(同 key 则更新)并设为活动;返回它的 key。 */
    add(conn: Conn.Http): Conn.Key {
      const key = ServerConnection.key(conn)
      const at = added.findIndex((item) => ServerConnection.key(item) === key)
      setAdded(at === -1 ? added.length : at, conn)
      setState("active", key)
      return key
    },
    /** 活动(或指定)服务器的原生客户端。 */
    client: (key?: Conn.Key) => entry(key)?.client,
    /**
     * 清单之外一个连接的一次性客户端,只做只读查询(活动胶囊「回到对话」先问后台自动化引擎有没有这段会话,
     * DESIGN-v033-plugins-preview-office §4.9):不加入清单、不改活动服务器、不开事件流。
     */
    lookup: (conn: Conn.Http): EngineClient => createEngineClient(conn, input.client),
    sync: (key?: Conn.Key) => entry(key)?.sync,
    /** 这个服务器的连接状态(探活 + 事件流活动,DESIGN-v033-core-reliability §4.1)。 */
    connection: (key: Conn.Key = state.active): EngineConnectionState => connectionOf(key),
    /** phase === "ready" 的派生。 */
    healthy: (key: Conn.Key = state.active) => connectionOf(key).phase === "ready",
    checkHealth,
    /** 定时探活动服务器;返回停止函数。 */
    pollHealth() {
      void checkHealth()
      const timer = setInterval(() => void checkHealth(), HEALTH_POLL_MS)
      return () => clearInterval(timer)
    },
    dispose() {
      for (const cached of clients.values()) cached.sync.dispose()
      clients.clear()
    },
  }
}

const EngineServerContext = createContext<EngineServer>()

/**
 * 提供活动服务器与它的同步 store;切服务器时同步 store 整份换掉。
 * 同步 store 的启停归这里:活动服务器与用户在浏览的服务器(primaryKey)的两份一直连着 —— 打开后台自动化会话只换活动服务器,
 * 左栏、⌘K、定制中心与连接器授权读的那份不停流(DESIGN-v033-plugins-preview-office §4.9);两者都不是的那份停流,卸下时全停。
 */
export function EngineServerProvider(props: { server: EngineServer; children: JSX.Element }) {
  let live: EngineSync[] = []
  createEffect(() => {
    const next = [props.server.sync(), props.server.sync(props.server.primaryKey)].filter((sync): sync is EngineSync => sync !== undefined)
    for (const sync of next) sync.start()
    for (const sync of live) if (!next.includes(sync)) sync.dispose()
    live = next
  })
  onCleanup(() => {
    for (const sync of live) sync.dispose()
    live = []
  })
  return (
    <EngineServerContext.Provider value={props.server}>
      <Show when={props.server.sync()} keyed>
        {(sync) => <EngineSyncProvider sync={sync}>{props.children}</EngineSyncProvider>}
      </Show>
    </EngineServerContext.Provider>
  )
}

export function useServer(): EngineServer {
  const value = useContext(EngineServerContext)
  if (!value) throw new Error("useServer() must be used inside <EngineServerProvider>")
  return value
}

export { ServerConnection }
