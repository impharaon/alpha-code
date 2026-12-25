import { randomUUID } from "node:crypto"
import { activitySession, sessionRefKey, networkActivityKey, networkOperationKey, type Destination, type EgressPass, type EgressApproval, type EgressChange, type EgressDecisionReceipt, type EgressNoticeDetail, type EgressViewer, type NetworkActivity, type NetworkEgressApi, type NetworkLease, type NetworkOperationRef, type RememberedSite, type SessionRef } from "../../../ext/host/shared/network-egress-wire"
import type { LaunchIdentity } from "../../../util/src/codepuppy-connector-launch"
import { isConnectorAttemptLive } from "./connector-egress-attribution"
import { admitUserEgressGrant, EGRESS_GRANT_PROMPT_TIMEOUT_MS, type EgressGrantOutcome, type EgressPassBasis } from "./network-egress-grants"
import type { createEgressPassLog } from "./network-egress-passes"
import { siteContains, siteForHost } from "./network-egress-sites"
import type { createNetworkEgressActivity } from "../../../ext/host/main/network-egress-activity"
import { canonicalEgressGrantRecord, type EgressGrantTruthRead } from "./egress-grant-truth"

type ApprovalGroup = {
  approval: EgressApproval
  generation?: number
  activities: Map<string, NetworkActivity>
  waiters: Map<string, { deadline: number; finish(outcome: EgressGrantOutcome): void }>
  receipt?: EgressDecisionReceipt
  // Whoever was showing while the request waited (window host or a conversation dock; DESIGN-v033-plugins-preview-office §4.2).
  // They see the card; notices still go to recipients only.
  viewers: Set<string>
}

export function createNetworkEgressApproval(deps: {
  available: boolean
  activity: ReturnType<typeof createNetworkEgressActivity>
  store: { read(): EgressGrantTruthRead; write(sites: readonly RememberedSite[]): void }
  log(line: string): void
  passes?: ReturnType<typeof createEgressPassLog>
  now?: () => number
  timeoutMs?: number
  /** Whether a connector attempt still runs; its lease ends with it (default: the attribution registry). */
  attemptLive?: (identity: LaunchIdentity) => boolean
}) {
  const now = deps.now ?? Date.now
  const loaded = deps.available ? deps.store.read() : { ok: true as const, absent: true, sites: [] }
  let sites = loaded.ok ? loaded.sites : []
  let persistence: "ok" | "unreadable" | "write-failed" = loaded.ok ? "ok" : "unreadable"
  const attemptLive = deps.attemptLive ?? isConnectorAttemptLive
  // #1994 (design §4.5.2): "allow once" is a lease on one operation — a connector attempt, or this generation's exact destination.
  const leases = new Map<string, NetworkLease>()
  const leaseListeners = new Set<(leaseId: string) => void>()
  const cards = new Map<string, ApprovalGroup>()
  const pending = new Map<string, ApprovalGroup>()
  const listeners = new Set<(event: EgressChange) => void>()
  let revision = 0
  let serial = Promise.resolve()
  const groupKey = (operation: NetworkOperationRef, destination: Destination) => JSON.stringify([networkOperationKey(operation), destination.host, destination.port])
  const changed = (kind: EgressChange["kind"]) => { revision++; listeners.forEach((listener) => listener({ revision, kind })) }
  const generation = () => deps.activity.snapshot().generation ?? 0
  const operationFor = (target: Destination, attempt?: LaunchIdentity): NetworkOperationRef =>
    attempt
      ? { kind: "connector", generation: generation(), directory: attempt.directory, server: attempt.server, attemptOrInstance: attempt.attempt }
      : { kind: "unattributed-destination", generation: generation(), host: target.host, port: target.port }
  const attemptOf = (operation: NetworkOperationRef): LaunchIdentity | undefined =>
    operation.kind === "connector" ? { directory: operation.directory, server: operation.server, attempt: operation.attemptOrInstance } : undefined
  /** A lease that is still in force: this generation, and for a connector, an attempt that still runs. */
  const current = (lease: NetworkLease) => {
    if (lease.operation.generation !== generation()) return false
    const attempt = attemptOf(lease.operation)
    return !attempt || attemptLive(attempt)
  }
  const leaseMatching = (target: Destination, attempt?: LaunchIdentity) => {
    for (const lease of leases.values()) {
      if (!current(lease) || lease.destination.host !== target.host || lease.destination.port !== target.port) continue
      // A destination lease admits this generation's traffic to it, attributed or not; a connector lease admits only its own attempt.
      if (lease.operation.kind === "unattributed-destination") return lease
      if (attempt && networkOperationKey(lease.operation) === networkOperationKey(operationFor(target, attempt))) return lease
    }
    return undefined
  }
  const authorized = (host: string, port: number, attempt?: LaunchIdentity) => {
    const target = admitUserEgressGrant(host, port)
    return !!target && (sites.some((entry) => siteContains(entry.site, target.host)) || !!leaseMatching(target, attempt))
  }
  const dropLease = (leaseId: string) => {
    if (!leases.delete(leaseId)) return false
    leaseListeners.forEach((listener) => listener(leaseId))
    return true
  }
  const notice = (group: ApprovalGroup, state: "waiting" | "denied" | "timed-out" | "unavailable" | "allowed", detail?: EgressNoticeDetail) => {
    if (!group.approval.recipients.length) return
    deps.activity.publish({ type: "codepuppy.network.notice", requestID: group.approval.requestID, destination: group.approval.destination, state,
      sessions: group.approval.recipients, activities: [...group.activities.values()], attribution: "unknown", ...(detail ? { detail } : {}) })
  }
  const viewerKey = (viewer: EgressViewer) => (viewer.kind === "window" ? "window" : sessionRefKey(viewer.session))
  const collect = (group: ApprovalGroup) => {
    const activities = deps.activity.snapshot().activities
    const recipients = new Map(group.approval.recipients.map((session) => [sessionRefKey(session), session]))
    const before = recipients.size
    const previousActivities = group.activities.size
    activities.forEach((activity) => {
      const session = activitySession(activity)
      recipients.set(sessionRefKey(session), session)
      group.activities.set(networkActivityKey(activity), activity)
    })
    group.approval.recipients = [...recipients.values()]
    if (recipients.size !== before || group.activities.size !== previousActivities) { changed("approvals"); notice(group, "waiting") }
  }
  const settle = (group: ApprovalGroup, receipt: EgressDecisionReceipt) => {
    group.receipt = receipt
    group.approval.state = "resolved"
    group.approval.decision = receipt.decision
    if (receipt.decision === "deny") notice(group, "denied", "user-denied")
    else notice(group, "allowed")
    for (const waiter of [...group.waiters.values()]) waiter.finish(receipt.decision === "deny" ? "user-denied" : "granted")
    changed("approvals")
  }
  const invalidate = (group: ApprovalGroup) => {
    notice(group, "unavailable")
    for (const waiter of [...group.waiters.values()]) waiter.finish("approval-unavailable")
    cards.delete(group.approval.requestID)
    const pendingKey = groupKey(group.approval.operation, group.approval.destination)
    if (pending.get(pendingKey) === group) pending.delete(pendingKey)
    changed("approvals")
  }
  const unsubscribe = deps.activity.subscribe(() => {
    const snapshot = deps.activity.snapshot()
    let expired = false
    for (const lease of [...leases.values()]) if (lease.operation.generation !== snapshot.generation) expired = dropLease(lease.leaseId) || expired
    if (expired) changed("settings")
    for (const group of [...cards.values()]) {
      if (group.generation !== undefined && group.generation !== snapshot.generation) { invalidate(group); continue }
      if (!group.waiters.size || group.receipt) continue
      group.generation ??= snapshot.generation
      collect(group)
    }
    void pass().then((basis) => {
      if (!basis || deps.activity.snapshot().revision !== basis.tierRevision) return
      for (const group of [...cards.values()]) {
        if (!group.waiters.size || group.receipt) continue
        notice(group, "allowed")
        for (const waiter of [...group.waiters.values()]) waiter.finish("granted")
        cards.delete(group.approval.requestID)
        changed("approvals")
      }
    })
  })
  async function pass(signal?: AbortSignal): Promise<EgressPassBasis | undefined> {
    if (!deps.available) return
    for (;;) {
      signal?.throwIfAborted()
      const snapshot = deps.activity.snapshot()
      if (!snapshot.complete || !snapshot.activities.length) return
      const sessions = [...new Map(snapshot.activities.map((activity) => { const session = activitySession(activity); return [sessionRefKey(session), session] })).values()]
      const tiers = await new Promise<Awaited<ReturnType<typeof deps.activity.tier>>[]>((resolve, reject) => {
        const abort = () => reject(signal?.reason)
        signal?.addEventListener("abort", abort, { once: true })
        Promise.all(sessions.map((session) => deps.activity.tier(session))).then(resolve, reject).finally(() => signal?.removeEventListener("abort", abort))
      })
      signal?.throwIfAborted()
      if (deps.activity.snapshot().revision !== snapshot.revision) continue
      if (tiers.some((tier) => tier !== "allow" && tier !== "unsandboxed")) return
      return { sessions: sessions.map((session, index) => ({ session, tier: tiers[index] as "allow" | "unsandboxed" })), tierRevision: snapshot.revision }
    }
  }
  function linearize<T>(operation: () => T): Promise<T> {
    const next = serial.then(operation)
    serial = next.then(() => undefined, () => undefined)
    return next
  }
  const api: NetworkEgressApi = {
    async setTier(input) {
      if (!deps.available) return { ok: false, code: "unavailable" }
      if (await deps.activity.setTier(input.session, input.tier) === undefined) return { ok: false, code: "unavailable" }
      changed("approvals")
      return { ok: true, value: { revision } }
    },
    async listApprovals(input) {
      const { viewer } = input
      // The window host has no conversation, so only a conversation viewer is checked against the engine.
      if (!deps.available || (viewer.kind === "session" && !await deps.activity.contains(viewer.session))) return { ok: false, code: "unavailable" }
      return linearize(() => {
        const key = viewerKey(viewer)
        const tree = new Set(viewer.kind === "session" ? [viewer.session, ...viewer.tree].map(sessionRefKey) : [])
        // Attribution is always unknown and recipients are only the sessions that happened to run tools while it
        // waited, so a waiting request goes to whoever is visibly showing now (window host or the routed dock).
        cards.forEach((group) => { if (!group.receipt && group.waiters.size) group.viewers.add(key) })
        // A conversation also sees requests its own tree (itself and its sub-agents) received.
        const visible = [...cards.values()].filter((group) => group.viewers.has(key) || group.approval.recipients.some((session) => tree.has(sessionRefKey(session))))
        const value = visible.map((group) => structuredClone(group.approval))
        // A settled result is delivered once, then its request identity and receipt can retire.
        visible.forEach((group) => { if (group.receipt) cards.delete(group.approval.requestID) })
        return { ok: true as const, value }
      })
    },
    decide(input) {
      return linearize(() => {
        if (!deps.available) return { ok: false as const, code: "unavailable" as const }
        const group = cards.get(input.requestID)
        if (!group) return { ok: false as const, code: "not-found" as const }
        if (group.receipt) return { ok: true as const, value: group.receipt }
        const receipt: EgressDecisionReceipt = { requestID: input.requestID, decision: input.decision, persisted: false }
        if (input.decision !== "deny") {
          if (input.decision === "allow_always") {
            const next = [...sites.filter((entry) => JSON.stringify(entry.site) !== JSON.stringify(group.approval.site)), { site: group.approval.site, at: new Date(now()).toISOString() }]
            try {
              if (!loaded.ok) throw new Error("egress sites are unreadable")
              deps.store.write(next)
              sites = next
              persistence = "ok"
              receipt.persisted = true
              changed("settings")
            } catch {
              persistence = "write-failed"
              receipt.persistenceError = "io"
              deps.log("egress sites: failed to remember site; only this operation is allowed")
              changed("settings")
            }
          }
          if (!receipt.persisted) {
            const lease: NetworkLease = { leaseId: randomUUID(), operation: structuredClone(group.approval.operation), destination: { ...group.approval.destination }, grantedAt: now() }
            leases.set(lease.leaseId, lease)
            changed("settings")
          }
        }
        settle(group, receipt)
        if (input.decision !== "deny") {
          for (const other of cards.values()) {
            if (other.receipt || !authorized(other.approval.destination.host, other.approval.destination.port, attemptOf(other.approval.operation))) continue
            settle(other, { requestID: other.approval.requestID, decision: input.decision, persisted: receipt.persisted })
          }
        }
        return { ok: true as const, value: receipt }
      })
    },
    async settings() {
      const recorded = deps.passes?.snapshot()
      return { ok: true, value: deps.available ? { available: true, revision, sites: sites.map(canonicalEgressGrantRecord), leases: [...leases.values()].filter(current).map((lease) => structuredClone(lease)), passes: recorded?.passes ?? [], persistence: persistence !== "ok" ? persistence : recorded?.persistence ?? "ok" } : { available: false } }
    },
    revoke(input) {
      return linearize(() => {
        if (!deps.available) return { ok: false as const, code: "unavailable" as const }
        if ("leaseId" in input) {
          // Grant first, then the live tunnels it holds (the proxy listens), so the next connection is asked again.
          if (!dropLease(input.leaseId)) return { ok: false as const, code: "not-found" as const }
          changed("settings")
          return { ok: true as const, value: { revision } }
        }
        sites = sites.filter((entry) => JSON.stringify(entry.site) !== JSON.stringify(input.site))
        for (const lease of [...leases.values()]) if (siteContains(input.site, lease.destination.host)) dropLease(lease.leaseId)
        for (const group of [...cards.values()]) if (!group.receipt && siteContains(input.site, group.approval.destination.host)) invalidate(group)
        try {
          if (!loaded.ok) throw new Error("egress sites are unreadable")
          deps.store.write(sites)
          persistence = "ok"
          changed("settings")
          return { ok: true as const, value: { revision } }
        } catch {
          persistence = "write-failed"
          deps.log("egress sites: revoked in memory but writing failed; retry before restarting")
          changed("settings")
          return { ok: false as const, code: "io" as const }
        }
      })
    },
    subscribe(listener) { listeners.add(listener); return () => { listeners.delete(listener) } },
  }
  return {
    api,
    authorized,
    pass,
    recordPass(record: EgressPass) { deps.passes?.record(record); changed("settings") },
    denyPass(id: string, destination: Destination, basis: EgressPassBasis) {
      deps.activity.publish({ type: "codepuppy.network.notice", requestID: id, destination, state: "denied", sessions: basis.sessions.map((entry) => entry.session), activities: deps.activity.snapshot().activities, attribution: "unknown", detail: "non-public" })
    },
    /** The lease (if any) that admits this destination for this attempt; the proxy files the tunnel under it. */
    leaseFor(host: string, port: number, attempt?: LaunchIdentity): string | undefined {
      const target = admitUserEgressGrant(host, port)
      return target ? leaseMatching(target, attempt)?.leaseId : undefined
    },
    onLeaseRevoked(listener: (leaseId: string) => void) { leaseListeners.add(listener); return () => { leaseListeners.delete(listener) } },
    request(host: string, port: number, signal?: AbortSignal, attempt?: LaunchIdentity): Promise<EgressGrantOutcome> {
      if (!deps.available || signal?.aborted) return Promise.resolve("approval-unavailable")
      const target = admitUserEgressGrant(host, port)
      if (!target) return Promise.resolve("not-asked")
      if (authorized(target.host, port, attempt)) return Promise.resolve("granted")
      const operation = operationFor(target, attempt)
      const destinationKey = groupKey(operation, target)
      const deadline = now() + (deps.timeoutMs ?? EGRESS_GRANT_PROMPT_TIMEOUT_MS)
      const group: ApprovalGroup = pending.get(destinationKey) ?? {
        approval: { requestID: randomUUID(), destination: target, site: siteForHost(target.host), attribution: { kind: "unknown" }, operation, recipients: [], createdAt: new Date(now()).toISOString(), connectionDeadlineAt: new Date(deadline).toISOString(), state: "pending" },
        generation: deps.activity.snapshot().generation, activities: new Map(), waiters: new Map(), viewers: new Set(),
      }
      pending.set(destinationKey, group)
      cards.set(group.approval.requestID, group)
      return new Promise((resolve) => {
        const id = randomUUID()
        const finish = (outcome: EgressGrantOutcome) => {
          if (!group.waiters.delete(id)) return
          clearTimeout(timer)
          signal?.removeEventListener("abort", abort)
          if (!group.waiters.size) {
            if (pending.get(destinationKey) === group) pending.delete(destinationKey)
            if (!group.receipt) {
              group.approval.state = "connection-expired"
              // Nobody ever saw it, and no later conversation can receive it (design §4.9).
              if (!group.approval.recipients.length && !group.viewers.size) cards.delete(group.approval.requestID)
              changed("approvals")
            }
          } else group.approval.connectionDeadlineAt = new Date([...group.waiters.values()].reduce((latest, waiter) => Math.max(latest, waiter.deadline), 0)).toISOString()
          resolve(outcome)
        }
        const abort = () => { notice(group, group.waiters.size > 1 ? "waiting" : "unavailable"); finish("approval-unavailable") }
        const timer = setTimeout(() => {
          const outcome = group.approval.recipients.length || group.viewers.size ? "approval-timeout" : "approval-unavailable"
          notice(group, group.waiters.size > 1 ? "waiting" : outcome === "approval-timeout" ? "timed-out" : "unavailable")
          finish(outcome)
        }, deps.timeoutMs ?? EGRESS_GRANT_PROMPT_TIMEOUT_MS)
        group.waiters.set(id, { deadline, finish })
        signal?.addEventListener("abort", abort, { once: true })
        group.approval.connectionDeadlineAt = new Date([...group.waiters.values()].reduce((latest, waiter) => Math.max(latest, waiter.deadline), 0)).toISOString()
        collect(group)
        changed("approvals")
      })
    },
    close() { unsubscribe(); [...cards.values()].forEach(invalidate); [...leases.keys()].forEach(dropLease); listeners.clear(); leaseListeners.clear() },
  }
}

export type NetworkEgressApprovalService = ReturnType<typeof createNetworkEgressApproval>
