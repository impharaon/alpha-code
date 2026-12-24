import { expect, spyOn, test } from "bun:test"
import { createNetworkEgressActivity } from "../../../ext/host/main/network-egress-activity"
import { createNetworkEgressApproval } from "./network-egress-approval"
import type { EgressApproval, EgressChange, NetworkActivity, NetworkOutbound, RememberedSite, SessionRef } from "../../../ext/host/shared/network-egress-wire"
import type { LaunchIdentity } from "../../../util/src/codepuppy-connector-launch"

test.each(["allow", "unsandboxed"] as const)("%s 通放只取非空完整的全自动快照，等待窗口恢复后无用户点击也能继续", async (automatic) => {
  const f = await approvalFixture()
  try {
    expect(await f.service.pass()).toBeUndefined()
    await f.setActivities([])
    const waiting = f.service.request("recover.example.com", 443)
    await f.service.api.setTier({ session: f.session(), tier: automatic })
    expect(await f.service.pass()).toBeUndefined()
    await f.setActivities(["ses_a"])
    expect(await waiting).toBe("granted")
    expect(await f.cards()).toEqual([])
    expect(f.service.authorized("recover.example.com", 443)).toBe(false)
    await f.setActivities(["ses_a", "ses_b"])
    expect(await f.service.pass()).toBeUndefined()
    for (const tier of ["ask", "readonly"] as const) {
      await f.service.api.setTier({ session: f.session("ses_b"), tier })
      expect(await f.service.pass()).toBeUndefined()
    }
    await f.service.api.setTier({ session: f.session("ses_b"), tier: automatic })
    expect((await f.service.pass())?.sessions).toHaveLength(2)
    f.activity.attach(2, () => {}, { session: async () => ({}), shell: async () => true })
    expect(await f.service.pass()).toBeUndefined()
  } finally { f.service.close() }
})

async function approvalFixture(options: { timeoutMs?: number; unreadable?: boolean; attemptLive?: (identity: LaunchIdentity) => boolean } = {}) {
  const activity = createNetworkEgressActivity()
  const messages: NetworkOutbound[] = []
  const replies = new Map<number, () => void>()
  const post = (message: NetworkOutbound) => { messages.push(message); if (message.type === "codepuppy.network.activity.reply") replies.get(message.id)?.() }
  activity.attach(1, post, { session: async () => ({}), shell: async () => true })
  let sites: RememberedSite[] = []
  let failWrite = false
  let sequence = 0
  const store = {
    read: () => options.unreadable ? { ok: false as const, reason: "bad file" } : { ok: true as const, absent: false, sites: structuredClone(sites) },
    write: (value: readonly RememberedSite[]) => { if (failWrite) throw new Error("io"); sites = structuredClone([...value]) },
  }
  const service = createNetworkEgressApproval({ available: true, activity, store, log: () => {}, timeoutMs: options.timeoutMs ?? 1000, attemptLive: options.attemptLive ?? (() => true) })
  const session = (sessionID = "ses_a"): SessionRef => ({ generation: 1, sessionID, directory: "/project" })
  const setActivities = (sessions: string[]) => new Promise<void>((resolve) => {
    const id = ++sequence
    replies.set(id, resolve)
    const activities: NetworkActivity[] = sessions.map((sessionID) => ({ kind: "tool", invocationID: sessionID, ref: { ...session(sessionID), messageID: "msg_a", callID: sessionID }, tool: "shell" }))
    activity.receive({ type: "codepuppy.network.snapshot", id, seq: id, generation: 1, activities }, post)
  })
  const cards = async (sessionID = "ses_a", tree: string[] = []): Promise<EgressApproval[]> => {
    const result = await service.api.listApprovals({ viewer: { kind: "session", session: session(sessionID), tree: [sessionID, ...tree].map((id) => session(id)) } })
    if (!result.ok) throw new Error(result.code)
    return result.value
  }
  const windowCards = async (): Promise<EgressApproval[]> => {
    const result = await service.api.listApprovals({ viewer: { kind: "window" } })
    if (!result.ok) throw new Error(result.code)
    return result.value
  }
  await setActivities(["ses_a"])
  return { activity, service, store, cards, windowCards, session, setActivities, messages, failWrite: (value: boolean) => { failWrite = value } }
}

test("档位查询期间活动换版时重读到稳定快照；新增非 allow 仍回审批", async () => {
  const f = await approvalFixture()
  try {
    await f.service.api.setTier({ session: f.session(), tier: "allow" })
    const original = f.activity.tier.bind(f.activity)
    const tier = spyOn(f.activity, "tier")
    let waiting!: () => void
    let release!: () => void
    const entered = new Promise<void>((resolve) => { waiting = resolve })
    const blocked = new Promise<void>((resolve) => { release = resolve })
    tier.mockImplementationOnce(async (session) => { waiting(); await blocked; return original(session) })
    const pending = f.service.pass()
    await entered
    await f.setActivities(["ses_a", "ses_a"])
    release()
    expect(await pending).toMatchObject({ sessions: [{ session: f.session(), tier: "allow" }], tierRevision: f.activity.snapshot().revision })
    await f.setActivities(["ses_a", "ses_b"])
    expect(await f.service.pass()).toBeUndefined()
    tier.mockRestore()
  } finally { f.service.close() }
})

test("未完成的档位查询随既有拨号 signal 取消", async () => {
  const f = await approvalFixture()
  await f.service.api.setTier({ session: f.session(), tier: "allow" })
  let entered!: () => void
  let release!: () => void
  const waiting = new Promise<void>((resolve) => { entered = resolve })
  const blocked = new Promise<void>((resolve) => { release = resolve })
  const tier = spyOn(f.activity, "tier").mockImplementation(async () => { entered(); await blocked; return "allow" })
  const controller = new AbortController()
  const reason = Object.assign(new Error("dial deadline"), { code: "ETIMEDOUT" })
  try {
    const pending = f.service.pass(controller.signal)
    await waiting
    controller.abort(reason)
    release()
    await expect(pending).rejects.toBe(reason)
  } finally { release(); tier.mockRestore(); f.service.close() }
})

test("同地址合并、收件人取并集、相反点击只结算一次，无拒绝冷却或目的地上限", async () => {
  const f = await approvalFixture()
  try {
    const first = f.service.request("a.example.com", 443)
    const same = f.service.request("a.example.com", 443)
    await f.setActivities(["ses_b"])
    const a = (await f.cards())[0]!
    expect((await f.cards("ses_b"))[0]?.requestID).toBe(a.requestID)
    expect(a.attribution).toEqual({ kind: "unknown" })
    expect(a.recipients.map((ref) => ref.sessionID).sort()).toEqual(["ses_a", "ses_b"])
    const [allow, deny] = await Promise.all([f.service.api.decide({ requestID: a.requestID, decision: "allow_once" }), f.service.api.decide({ requestID: a.requestID, decision: "deny" })])
    expect(allow).toEqual(deny)
    expect(await Promise.all([first, same])).toEqual(["granted", "granted"])
    expect(f.service.authorized("a.example.com", 443)).toBe(true)
    expect(f.service.authorized("a.example.com", 80)).toBe(false)
    const pending = ["one.org", "two.org", "three.org", "four.org"].map((host) => f.service.request(host, 443))
    const open = (await f.cards("ses_b")).filter((card) => card.state === "pending")
    expect(open).toHaveLength(4)
    for (const card of open) await f.service.api.decide({ requestID: card.requestID, decision: "deny" })
    expect(await Promise.all(pending)).toEqual(Array(4).fill("user-denied"))
    const retry = f.service.request("one.org", 443)
    expect((await f.cards("ses_b")).filter((card) => card.state === "pending")).toHaveLength(1)
    f.service.close()
    await retry
  } finally { f.service.close() }
})

test("记住结算站点全部 pending 并保留租户边界，撤销立即失效且废弃晚到请求", async () => {
  const f = await approvalFixture()
  try {
    const a = f.service.request("a.example.com", 443)
    const b = f.service.request("b.example.com", 8443)
    const card = (await f.cards())[0]!
    expect(await f.service.api.decide({ requestID: card.requestID, decision: "allow_always" })).toMatchObject({ ok: true, value: { persisted: true } })
    expect(await Promise.all([a, b])).toEqual(["granted", "granted"])
    expect((await f.cards()).every((item) => item.state === "resolved")).toBe(true)
    expect(f.messages.filter((message) => message.type === "codepuppy.network.notice" && message.state === "allowed")).toHaveLength(2)
    expect(f.service.authorized("example.com", 81)).toBe(true)
    expect(f.service.authorized("otherexample.com", 443)).toBe(false)
    const restored = createNetworkEgressApproval({ available: true, activity: f.activity, store: f.store, log: () => {} })
    expect(restored.authorized("b.example.com", 1234)).toBe(true)
    restored.close()
    await f.service.api.revoke({ site: card.site })
    expect(f.service.authorized("b.example.com", 8443)).toBe(false)
    const again = f.service.request("a.example.com", 443)
    const fresh = (await f.cards()).find((item) => item.state === "pending")!
    await f.service.api.revoke({ site: card.site })
    expect(await again).toBe("approval-unavailable")
    expect(await f.service.api.decide({ requestID: fresh.requestID, decision: "allow_always" })).toEqual({ ok: false, code: "not-found" })
  } finally { f.service.close() }
})

test("连接过期保留晚到允许，但新连接使用新请求，不重用旧等待期限", async () => {
  const f = await approvalFixture({ timeoutMs: 20 })
  try {
    const first = f.service.request("a.example.com", 443)
    const expired = (await f.cards())[0]!
    expect(await first).toBe("approval-timeout")
    expect((await f.cards())[0]?.state).toBe("connection-expired")
    const retry = f.service.request("a.example.com", 443)
    const fresh = (await f.cards()).find((card) => card.state === "pending")!
    expect(fresh.requestID).not.toBe(expired.requestID)
    await f.service.api.decide({ requestID: expired.requestID, decision: "allow_once" })
    expect(await retry).toBe("granted")
  } finally { f.service.close() }
})

test("空集合在原窗口等待时拉取方成为观看者，之后加入活动，换代失效，不为私网发卡", async () => {
  const f = await approvalFixture({ timeoutMs: 20 })
  try {
    await f.setActivities([])
    const first = f.service.request("empty.example.com", 443)
    expect((await f.cards()).map((card) => [card.destination.host, card.recipients])).toEqual([["empty.example.com", []]])
    expect(await first).toBe("approval-timeout")
    const next = f.service.request("pending.example.com", 443)
    await f.setActivities(["ses_a"])
    expect((await f.cards()).some((card) => card.destination.host === "pending.example.com")).toBe(true)
    f.activity.attach(2, () => {}, { session: async () => ({}), shell: async () => true })
    expect(await next).toBe("approval-unavailable")
    expect(await f.service.request("127.0.0.1", 443)).toBe("not-asked")
  } finally { f.service.close() }
})

test("保存失败只给精确临时授权，撤销失败保持内存撤销且可重试；坏文件不被覆盖", async () => {
  const f = await approvalFixture()
  try {
    f.failWrite(true)
    const request = f.service.request("a.example.com", 443)
    const card = (await f.cards())[0]!
    expect(await f.service.api.decide({ requestID: card.requestID, decision: "allow_always" })).toMatchObject({ ok: true, value: { persisted: false, persistenceError: "io" } })
    expect(await request).toBe("granted")
    expect(f.service.authorized("b.example.com", 443)).toBe(false)
    expect(await f.service.api.revoke({ site: card.site })).toEqual({ ok: false, code: "io" })
    expect(f.service.authorized("a.example.com", 443)).toBe(false)
    f.failWrite(false)
    expect(await f.service.api.revoke({ site: card.site })).toMatchObject({ ok: true })
  } finally { f.service.close() }
  const bad = await approvalFixture({ unreadable: true })
  try {
    const request = bad.service.request("a.example.com", 443)
    await bad.service.api.decide({ requestID: (await bad.cards())[0]!.requestID, decision: "allow_always" })
    expect(await request).toBe("granted")
    expect(bad.store.read()).toEqual({ ok: false, reason: "bad file" })
  } finally { bad.service.close() }
})


test("已决结果读取一次后退休，重复点击仍取原回执，后续卡片不积累历史", async () => {
  const f = await approvalFixture()
  try {
    const first = f.service.request("a.example.com", 443)
    const card = (await f.cards())[0]!
    const receipt = await f.service.api.decide({ requestID: card.requestID, decision: "deny" })
    expect(await first).toBe("user-denied")
    expect(await f.service.api.decide({ requestID: card.requestID, decision: "allow_once" })).toEqual(receipt)
    expect((await f.cards()).map((item) => item.state)).toEqual(["resolved"])
    expect(await f.cards()).toEqual([])
    expect(await f.service.api.decide({ requestID: card.requestID, decision: "allow_once" })).toEqual({ ok: false, code: "not-found" })
    const next = f.service.request("b.example.com", 443)
    expect((await f.cards()).map((item) => item.destination.host)).toEqual(["b.example.com"])
    f.service.close()
    await next
  } finally { f.service.close() }
})

test("没有对话运行工具时投给正在拉取的会话：切到 B 是同一请求，B 决定后 A 不能再选，观看者不收说明", async () => {
  const f = await approvalFixture()
  try {
    await f.setActivities([])
    const waiting = f.service.request("connector.example.com", 443)
    const [a] = await f.cards("ses_a")
    expect(a).toMatchObject({ destination: { host: "connector.example.com", port: 443 }, state: "pending", recipients: [] })
    expect((await f.cards("ses_b")).map((card) => card.requestID)).toEqual([a!.requestID])
    expect((await f.cards("ses_a")).map((card) => card.requestID)).toEqual([a!.requestID])
    expect(await f.service.api.decide({ requestID: a!.requestID, decision: "deny" })).toMatchObject({ ok: true, value: { decision: "deny" } })
    expect(await waiting).toBe("user-denied")
    expect((await f.cards("ses_a")).filter((card) => card.state !== "resolved")).toEqual([])
    expect(await f.service.api.decide({ requestID: a!.requestID, decision: "allow_once" })).toEqual({ ok: false, code: "not-found" })
    expect(f.service.authorized("connector.example.com", 443)).toBe(false)
    expect(f.messages.filter((message) => message.type === "codepuppy.network.notice")).toEqual([])
  } finally { f.service.close() }
})

test("到期：没人看过的请求为 approval-unavailable 且不留下；看过后离开的为 approval-timeout，卡片留在原对话，晚到允许放行下一次连接", async () => {
  const f = await approvalFixture({ timeoutMs: 20 })
  try {
    await f.setActivities([])
    expect(await f.service.request("unseen.example.com", 443)).toBe("approval-unavailable")
    // Revoking a site retires every unanswered request it still holds; an expired request nobody saw is not held.
    const held: EgressChange["kind"][] = []
    const stop = f.service.api.subscribe((change) => { held.push(change.kind) })
    await f.service.api.revoke({ site: { kind: "domain", value: "example.com" } })
    stop()
    expect(held).toEqual(["settings"])
    const seen = f.service.request("seen.example.com", 443)
    const [card] = await f.cards("ses_a")
    expect(await seen).toBe("approval-timeout")
    expect(await f.cards("ses_b")).toEqual([])
    expect((await f.cards("ses_a")).map((item) => [item.requestID, item.state])).toEqual([[card!.requestID, "connection-expired"]])
    expect(await f.service.api.decide({ requestID: card!.requestID, decision: "allow_once" })).toMatchObject({ ok: true })
    expect(await f.service.request("seen.example.com", 443)).toBe("granted")
    expect(f.messages.filter((message) => message.type === "codepuppy.network.notice")).toEqual([])
  } finally { f.service.close() }
})

test("#1956 等待中的卡交给当前可见的观看者，不看收件人；收件人只是碰巧在跑的会话", async () => {
  const f = await approvalFixture()
  try {
    // 收件人是 ses_a(碰巧在跑),看着定制中心的窗口与另一段对话照样看得到这张等待中的卡。
    const running = f.service.request("running.example.com", 443)
    expect((await f.windowCards()).map((card) => card.destination.host)).toEqual(["running.example.com"])
    expect((await f.cards("ses_b")).map((card) => card.destination.host)).toEqual(["running.example.com"])
    expect((await f.cards("ses_a")).map((card) => card.recipients.map((ref) => ref.sessionID))).toEqual([["ses_a"]])
    await f.setActivities([])
    const idle = f.service.request("idle.example.com", 443)
    expect((await f.windowCards()).map((card) => card.destination.host).sort()).toEqual(["idle.example.com", "running.example.com"])
    f.service.close()
    await Promise.all([running, idle])
  } finally { f.service.close() }
})

test("#1954 会话观看者另外看得到收件人落在自己子树里的卡；窗口观看者不做会话核对", async () => {
  const f = await approvalFixture({ timeoutMs: 20 })
  try {
    // 子助手 ses_child 在跑时发起、没人看着就到期:卡不再等待,只按收件人投递给子树包含它的会话。
    await f.setActivities(["ses_child"])
    expect(await f.service.request("child.example.com", 443)).toBe("approval-timeout")
    expect((await f.cards("ses_parent", ["ses_child"])).map((card) => card.destination.host)).toEqual(["child.example.com"])
    expect(await f.cards("ses_other")).toEqual([])
    // 窗口观看者没有会话:引擎认不认得哪个会话都不影响它列出。
    const unknown = await approvalFixture()
    try {
      unknown.activity.attach(1, () => {}, { session: async () => undefined, shell: async () => true })
      expect(await unknown.service.api.listApprovals({ viewer: { kind: "session", session: unknown.session("ses_a"), tree: [unknown.session("ses_a")] } })).toEqual({ ok: false, code: "unavailable" })
      expect(await unknown.service.api.listApprovals({ viewer: { kind: "window" } })).toEqual({ ok: true, value: [] })
    } finally { unknown.service.close() }
  } finally { f.service.close() }
})

test("#1757 拒绝的通知带原因：用户拒绝是 user-denied，通行证因非公网撤回是 non-public", async () => {
  const f = await approvalFixture()
  try {
    const request = f.service.request("deny.example.com", 443)
    const [card] = await f.cards()
    await f.service.api.decide({ requestID: card!.requestID, decision: "deny" })
    expect(await request).toBe("user-denied")
    const notices = () => f.messages.filter((message) => message.type === "codepuppy.network.notice")
    expect(notices().filter((notice) => notice.state === "denied").map((notice) => notice.detail)).toEqual(["user-denied"])
    expect(notices().filter((notice) => notice.state === "waiting").every((notice) => notice.detail === undefined)).toBe(true)
    f.service.denyPass("pass_1", { host: "10.0.0.1", port: 443 }, { sessions: [{ session: f.session(), tier: "allow" }], tierRevision: 1 })
    expect(notices().at(-1)).toMatchObject({ requestID: "pass_1", state: "denied", detail: "non-public" })
  } finally { f.service.close() }
})

test("准入失败的回环与私网只保留原拒绝通路，不向活动会话发等待说明", async () => {
  const f = await approvalFixture()
  try {
    for (const host of ["127.0.0.1", "10.0.0.1"]) expect(await f.service.request(host, 443)).toBe("not-asked")
    expect(await f.cards()).toEqual([])
    expect(f.messages.filter((message) => message.type === "codepuppy.network.notice")).toEqual([])
  } finally { f.service.close() }
})

// #1994 (design §4.5.2): "allow once" is a lease on one operation, never a site; "allow always" persists the site.
const ATTEMPT_A: LaunchIdentity = { directory: "/project", server: "github", attempt: "att_a" }
const ATTEMPT_B: LaunchIdentity = { directory: "/project", server: "github", attempt: "att_b" }

test("#1994 允许一次 = 当前连接器尝试的租约：只放行这一个尝试，不写站点；撤销租约立即失效并通知", async () => {
  const f = await approvalFixture()
  try {
    const waiting = f.service.request("api.github.com", 443, undefined, ATTEMPT_A)
    const [card] = await f.cards()
    expect(card?.operation).toEqual({ kind: "connector", generation: 1, directory: "/project", server: "github", attemptOrInstance: "att_a" })
    expect(await f.service.api.decide({ requestID: card!.requestID, decision: "allow_once" })).toMatchObject({ ok: true, value: { decision: "allow_once", persisted: false } })
    expect(await waiting).toBe("granted")
    expect(f.store.read()).toEqual({ ok: true, absent: false, sites: [] })
    expect(f.service.authorized("api.github.com", 443, ATTEMPT_A)).toBe(true)
    // Another attempt of the same connector, or unattributed traffic to the same host, is asked again.
    expect(f.service.authorized("api.github.com", 443, ATTEMPT_B)).toBe(false)
    expect(f.service.authorized("api.github.com", 443)).toBe(false)
    const settings = await f.service.api.settings()
    if (!settings.ok || !settings.value.available) throw new Error("unavailable")
    expect(settings.value.leases).toHaveLength(1)
    const leaseId = settings.value.leases[0]!.leaseId
    expect(f.service.leaseFor("api.github.com", 443, ATTEMPT_A)).toBe(leaseId)
    const revoked: string[] = []
    const stop = f.service.onLeaseRevoked((id) => revoked.push(id))
    expect(await f.service.api.revoke({ leaseId })).toMatchObject({ ok: true })
    stop()
    expect(revoked).toEqual([leaseId])
    expect(f.service.authorized("api.github.com", 443, ATTEMPT_A)).toBe(false)
    expect(await f.service.api.revoke({ leaseId })).toEqual({ ok: false, code: "not-found" })
  } finally { f.service.close() }
})

test("#1994 未归因的允许一次只放行本代次的确切目标；换代即销毁租约", async () => {
  const f = await approvalFixture()
  try {
    const waiting = f.service.request("files.example.com", 443)
    const [card] = await f.cards()
    expect(card?.operation).toEqual({ kind: "unattributed-destination", generation: 1, host: "files.example.com", port: 443 })
    await f.service.api.decide({ requestID: card!.requestID, decision: "allow_once" })
    expect(await waiting).toBe("granted")
    expect(f.service.authorized("files.example.com", 443)).toBe(true)
    expect(f.service.authorized("files.example.com", 8443)).toBe(false)
    expect(f.service.authorized("other.example.com", 443)).toBe(false)
    const revoked: string[] = []
    const stop = f.service.onLeaseRevoked((id) => revoked.push(id))
    f.activity.attach(2, () => {}, { session: async () => ({}), shell: async () => true })
    stop()
    expect(revoked).toHaveLength(1)
    expect(f.service.authorized("files.example.com", 443)).toBe(false)
  } finally { f.service.close() }
})

test("#1994 连接器尝试结束后它的租约不再生效，也不出现在设置里", async () => {
  let live = true
  const f = await approvalFixture({ attemptLive: () => live })
  try {
    const waiting = f.service.request("api.github.com", 443, undefined, ATTEMPT_A)
    await f.service.api.decide({ requestID: (await f.cards())[0]!.requestID, decision: "allow_once" })
    expect(await waiting).toBe("granted")
    live = false
    expect(f.service.authorized("api.github.com", 443, ATTEMPT_A)).toBe(false)
    const settings = await f.service.api.settings()
    if (!settings.ok || !settings.value.available) throw new Error("unavailable")
    expect(settings.value.leases).toEqual([])
  } finally { f.service.close() }
})

test("#1994 始终允许写站点；写失败时退为本次操作的租约并报告 io", async () => {
  const f = await approvalFixture()
  try {
    f.failWrite(true)
    const waiting = f.service.request("api.github.com", 443, undefined, ATTEMPT_A)
    expect(await f.service.api.decide({ requestID: (await f.cards())[0]!.requestID, decision: "allow_always" })).toMatchObject({ ok: true, value: { persisted: false, persistenceError: "io" } })
    expect(await waiting).toBe("granted")
    expect(f.service.authorized("api.github.com", 443, ATTEMPT_A)).toBe(true)
    expect(f.service.authorized("api.github.com", 443, ATTEMPT_B)).toBe(false)
    f.failWrite(false)
    const next = f.service.request("api.github.com", 443, undefined, ATTEMPT_B)
    expect(await f.service.api.decide({ requestID: (await f.cards()).find((card) => card.state === "pending")!.requestID, decision: "allow_always" })).toMatchObject({ ok: true, value: { persisted: true } })
    expect(await next).toBe("granted")
    expect(f.service.authorized("other.github.com", 443)).toBe(true)
  } finally { f.service.close() }
})
