// `#1910` 2b(ADR-056 决定 2、4 的 server 级状态):当前连着哪个引擎服务器 —— 连接清单(本机 sidecar、WSL、手加的 HTTP)、
// 活动服务器切换、健康探测,以及每个服务器一个原生客户端(services/engine-client.ts)与一份同步 store(engine-sync.tsx)。
// 取代冻结 app 的 `useServer()` / `useServerSDK()` 的连接部分;项目展开、最近关闭这类布局记忆归 2c 的 layout store。
import { createContext, Show, useContext, type Accessor, type JSX } from "solid-js"
import { createStore } from "solid-js/store"
import type { ServerConnection as Conn } from "../../shared/engine-types"
import { createEngineClient, ServerConnection, type EngineClient, type EngineClientOptions } from "../services/engine-client"
import { createEngineSync, EngineSyncProvider, type EngineSync } from "./engine-sync"

/** 活动服务器的健康探测间隔(与冻结 app 同值)。 */
export const HEALTH_POLL_MS = 10_000
const HEALTH_TIMEOUT_MS = 3_000

/** 同一服务器换了地址或口令就是另一个连接(新客户端);名字等展示字段不算。 */
const identity = (conn: Conn.Any) => `${ServerConnection.key(conn)}\n${conn.http.url}\n${conn.http.username ?? ""}\n${conn.http.password ?? ""}`

export type EngineServer = ReturnType<typeof createEngineServer>

export function createEngineServer(input: {
  defaultServer: Conn.Key
  servers: Accessor<readonly Conn.Any[]>
  client?: EngineClientOptions
  openLink?: (url: string) => void
}) {
  const [state, setState] = createStore({ active: input.defaultServer, health: {} as Record<string, boolean | undefined> })
  const clients = new Map<string, { identity: string; client: EngineClient; sync: EngineSync }>()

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
    const created = { identity: identity(conn), client, sync: createEngineSync({ client, openLink: input.openLink }) }
    clients.set(resolved, created)
    return created
  }

  async function checkHealth(key: Conn.Key = state.active) {
    const target = entry(key)
    if (!target) return false
    const healthy = await Promise.race([
      target.client.health().then(() => true, () => false),
      new Promise<boolean>((resolve) => setTimeout(() => resolve(false), HEALTH_TIMEOUT_MS)),
    ])
    setState("health", ServerConnection.key(target.client.connection), healthy)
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
    isLocal: () => ServerConnection.local(current()),
    setActive(key: Conn.Key) {
      if (state.active !== key) setState("active", key)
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
    sync: (key?: Conn.Key) => entry(key)?.sync,
    /** undefined = 还没探过。 */
    healthy: (key: Conn.Key = state.active) => state.health[key],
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

/** 提供活动服务器与它的同步 store;切服务器时同步 store 整份换掉。 */
export function EngineServerProvider(props: { server: EngineServer; children: JSX.Element }) {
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
