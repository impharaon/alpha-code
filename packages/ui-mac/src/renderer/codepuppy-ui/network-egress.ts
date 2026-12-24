import { createStore, reconcile } from "solid-js/store"
import type { EgressApproval, EgressViewer, NetworkEgressApi, RuntimeTier, SessionRef } from "../../../../ext/host/shared/network-egress-wire"
import { sandboxApplied, sandboxGeneration } from "./sandbox-state"

/** The built-in sidecar, or the server whose key is the canonical local engine URL. */
const isLocalServer = (key: string, canonicalLocal?: string) => key === "sidecar" || key === canonicalLocal

export async function networkSessionRef(identity: { serverKey?: string; directory: string; sessionID: string }): Promise<SessionRef | undefined> {
  const generation = sandboxGeneration()
  if (!sandboxApplied() || generation === undefined || typeof window === "undefined") return
  if (identity.serverKey) {
    if (!isLocalServer(identity.serverKey)) {
      const local = await window.api.awaitInitialization()
      if (!isLocalServer(identity.serverKey, local.url)) return
    }
  }
  if (generation !== sandboxGeneration()) throw new Error("network egress: engine generation changed")
  return { generation, directory: identity.directory, sessionID: identity.sessionID }
}

export async function setSessionNetworkTier(identity: { serverKey?: string; directory: string; sessionID: string }, tier: RuntimeTier): Promise<void> {
  try {
    const session = await networkSessionRef(identity)
    if (!session) return
    const result = await window.api.networkEgress.setTier({ session, tier })
    if (!result.ok) console.warn(`network egress: tier report unavailable (${result.code}); continuing with approval cards`)
  } catch {
    console.warn("network egress: tier report failed; continuing with approval cards")
  }
}

/** 一位观看者(窗口级宿主或路由会话的停靠区,DESIGN-v033-plugins-preview-office §4.2)看到的批准卡。 */
export function createNetworkEgressFeed(api: NetworkEgressApi, viewer: EgressViewer) {
  const [state, setState] = createStore<{ cards: EgressApproval[]; ready: boolean; failed: boolean }>({ cards: [], ready: false, failed: false })
  let disposed = false
  let requested = 0
  let completed = 0
  let loading = false
  let revision = -1
  const load = async () => {
    requested++
    setState({ ready: false, failed: false })
    if (loading) return
    loading = true
    try {
      while (!disposed && completed < requested) {
        const current = requested
        const result = await api.listApprovals({ viewer })
        if (disposed) return
        if (current !== requested) continue
        completed = current
        // 列不出来(例如引擎还不认得这段会话):这一处什么也不画,等下一次变化通知再列。
        if (!result.ok) { setState({ cards: [], ready: false, failed: false }); return }
        setState("cards", reconcile(result.value, { key: "requestID" }))
        setState({ ready: true, failed: false })
      }
    } catch {
      if (!disposed) setState({ ready: false, failed: true })
    } finally { loading = false }
  }
  // Subscribe before taking the snapshot. An invalidation during the read forces another read.
  const unsubscribe = api.subscribe((event) => {
    if (event.kind !== "approvals" || event.revision <= revision) return
    revision = event.revision
    void load()
  })
  void load()
  return { state, load, dispose() { disposed = true; unsubscribe() } }
}
