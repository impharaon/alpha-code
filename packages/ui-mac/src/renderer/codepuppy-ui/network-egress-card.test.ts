import { GlobalRegistrator } from "@happy-dom/global-registrator"
import { afterAll, afterEach, expect, spyOn, test } from "bun:test"
import solidPlugin from "vite-plugin-solid"
import { build } from "vite"
import { mkdtempSync, rmSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { pathToFileURL } from "node:url"
import { createNetworkEgressActivity } from "../../../../ext/host/main/network-egress-activity"
import { createNetworkEgressApproval } from "../../main/network-egress-approval"
import type { NetworkOutbound } from "../../../../ext/host/shared/network-egress-wire"
import { randomUUID } from "node:crypto"
import { createEgressPassLog } from "../../main/network-egress-passes"
import type { EgressPass } from "../../../../ext/host/shared/network-egress-wire"

const directory = mkdtempSync(join(tmpdir(), "codepuppy-network-render-"))
await build({ configFile: false, logLevel: "silent", plugins: [solidPlugin()], build: { outDir: directory, lib: { entry: join(import.meta.dir, "network-egress-test-runtime.tsx"), formats: ["es"], fileName: () => "runtime.js" }, rollupOptions: { output: { inlineDynamicImports: true } } } })
GlobalRegistrator.register()
const runtime = await import(pathToFileURL(join(directory, "runtime.js")).href) as typeof import("./network-egress-test-runtime")
const originalApi = Object.getOwnPropertyDescriptor(window, "api")
const disposers: Array<() => void> = []
afterEach(() => { disposers.splice(0).reverse().forEach((dispose) => dispose()); document.body.replaceChildren(); runtime.setSandboxStateForTests(undefined); if (originalApi) Object.defineProperty(window, "api", originalApi); else Reflect.deleteProperty(window, "api") })
afterAll(() => { rmSync(directory, { recursive: true, force: true }) })
const flush = async () => { for (let i = 0; i < 12; i++) await Promise.resolve() }

async function fixture(failWrite = false, running = ["ses_a", "ses_b"]) {
  const activity = createNetworkEgressActivity()
  let ready: (() => void) | undefined
  let seq = 0
  const post = (message: NetworkOutbound) => { if (message.type === "codepuppy.network.activity.reply") ready?.() }
  activity.attach(1, post, { session: async () => ({}), shell: async () => true })
  const session = (sessionID: string) => ({ generation: 1, sessionID, directory: "/project" })
  const setActivities = (sessions: string[]) => new Promise<void>((resolve) => {
    ready = resolve
    seq++
    activity.receive({ type: "codepuppy.network.snapshot", id: seq, seq, generation: 1, activities: sessions.map((sessionID) => ({ kind: "tool", invocationID: sessionID, ref: { ...session(sessionID), messageID: "msg_a", callID: sessionID }, tool: "shell" })) }, post)
  })
  await setActivities(running)
  const records: EgressPass[] = []
  const passes = createEgressPassLog({ read: () => ({ passes: records, persistence: "ok" }), append: (record) => { records.push(record) } }, () => {})
  const service = createNetworkEgressApproval({ available: true, activity, passes, store: { read: () => ({ ok: true, absent: true, sites: [] }), write: () => { if (failWrite) throw new Error("io") } }, log: () => {}, attemptLive: () => true })
  disposers.push(service.close)
  const mount = (sessionID: string) => {
    const host = document.createElement("div")
    document.body.append(host)
    disposers.push(runtime.render(() => runtime.createComponent(runtime.NetworkEgressCards, { viewer: { kind: "session", session: session(sessionID), tree: [session(sessionID)] }, api: service.api }), host))
    return host
  }
  return { activity, service, mount, session, setActivities }
}

test("通放记录展示随 main 设置通知聚合首次、最近时间与次数", async () => {
  const f = await fixture()
  const host = document.createElement("div")
  document.body.append(host)
  disposers.push(runtime.render(() => runtime.createComponent(runtime.SettingsNetworkEgress, { api: f.service.api }), host))
  await flush()
  expect(host.querySelector("[data-network-egress-pass]")).toBeNull()
  const id = randomUUID()
  for (const [index, at] of ["2026-11-26T01:00:00.000Z", "2026-11-26T02:00:00.000Z"].entries()) {
    f.service.recordPass({ event: "egress.policy-pass", id: `${id}:${index + 1}`, at, destination: { host: "example.com", port: 443 }, basis: "allow-all", attribution: { kind: "unknown" }, sessions: [{ session: f.session("ses_a"), tier: "allow" }], tierRevision: 1 })
  }
  await flush()
  const row = host.querySelector('[data-network-egress-pass="example.com:443"]')!.closest("tr")!
  expect([...row.querySelectorAll("td")].map((cell) => cell.querySelector(".num")?.textContent ?? cell.textContent)[1]).toBe("2")
  expect([...row.querySelectorAll("time")].map((time) => time.dateTime)).toEqual(["2026-11-26T01:00:00.000Z", "2026-11-26T02:00:00.000Z"])
  expect(row.querySelector("button")).toBeNull()
})

// #1994 AC-05(DESIGN §4.5.2):「允许一次」是本次运行的一条租约,在设置里与始终允许的站点同表可见、可移除;移除即失效。
test("#1994 设置 · 联网站点:始终允许的站点与本次运行的租约同表,移除后立即不再放行", async () => {
  const f = await fixture()
  const once = f.service.request("api.example.com", 443)
  const always = f.service.request("docs.other.org", 443)
  const card = f.mount("ses_a")
  await flush()
  const decide = (destination: string, decision: string) =>
    [...card.querySelectorAll<HTMLElement>("[data-network-egress-request]")].find((node) => node.textContent?.includes(destination))!.querySelector<HTMLElement>(`[data-network-egress-decision="${decision}"]`)!.click()
  decide("api.example.com", "allow_once")
  expect(await once).toBe("granted")
  await flush()
  decide("docs.other.org", "allow_always")
  expect(await always).toBe("granted")
  const host = document.createElement("div")
  document.body.append(host)
  disposers.push(runtime.render(() => runtime.createComponent(runtime.SettingsNetworkEgress, { api: f.service.api }), host))
  await flush()
  const rows = () => [...host.querySelectorAll<HTMLElement>("[data-network-egress-settings] tbody tr")].map((tr) => [...tr.querySelectorAll("td")].slice(0, 2).map((td) => td.textContent?.trim()))
  expect(rows()).toEqual(expect.arrayContaining([["other.org 含子域", "始终允许"], ["api.example.com:443", "本次运行"]]))
  expect(f.service.authorized("api.example.com", 443)).toBe(true)
  host.querySelector<HTMLElement>('[data-network-egress-lease="api.example.com:443"] button')!.click()
  await flush()
  expect(f.service.authorized("api.example.com", 443)).toBe(false)
  host.querySelector<HTMLElement>('[data-network-egress-site="other.org"] button')!.click()
  await flush()
  expect(f.service.authorized("docs.other.org", 443)).toBe(false)
  expect(rows()).toEqual([])
})

test("真实 main 批准在两个对话渲染同一未知来源卡片，拒绝同步到两个副本", async () => {
  const f = await fixture()
  const request = f.service.request("a.example.com", 443)
  const a = f.mount("ses_a")
  const b = f.mount("ses_b")
  await flush()
  for (const host of [a, b]) {
    expect(host.textContent).toContain("a.example.com:443")
    // #1994 (DESIGN §4.5.2):发起方写在标题行右侧的来源标签里,三键顺序冻结。
    expect(host.querySelector(".ui-approval-h .ui-prov")?.textContent).toBe("无法确定发起方")
    expect([...host.querySelectorAll<HTMLElement>("[data-network-egress-decision]")].map((button) => button.dataset.networkEgressDecision)).toEqual(["deny", "allow_once", "allow_always"])
    expect([...host.querySelectorAll<HTMLElement>("[data-network-egress-decision]")].map((button) => button.textContent)).toEqual(["拒绝", "允许一次", "始终允许"])
  }
  expect(a.querySelector("[data-network-egress-request]")?.getAttribute("data-network-egress-request")).toBe(b.querySelector("[data-network-egress-request]")?.getAttribute("data-network-egress-request"))
  a.querySelector<HTMLElement>('[data-network-egress-decision="deny"]')!.click()
  expect(await request).toBe("user-denied")
  await flush()
  expect(a.querySelectorAll("[data-network-egress-request]")).toHaveLength(0)
  expect(b.querySelectorAll("[data-network-egress-request]")).toHaveLength(0)
})

test("收件人出现前后是同一张卡;连接过期后的一句话按有没有对话在运行工具分开写", async () => {
  const f = await fixture(false, [])
  const card = (destination: string) => [...host.querySelectorAll<HTMLElement>("[data-network-egress-request]")].find((node) => node.textContent?.includes(destination))
  const viewedExpired = "这次连接已失败；允许后，下一次连接直接通过。"
  const first = new AbortController()
  const background = f.service.request("background.example.com", 443, first.signal)
  const host = f.mount("ses_a")
  await flush()
  const id = card("background.example.com")?.dataset.networkEgressRequest
  expect(card("background.example.com")?.querySelector(".ui-prov")?.textContent).toBe("无法确定发起方")
  await f.setActivities(["ses_b"])
  await flush()
  expect(card("background.example.com")?.dataset.networkEgressRequest).toBe(id)
  first.abort()
  expect(await background).toBe("approval-unavailable")
  await flush()
  expect(card("background.example.com")?.textContent).toContain("这次连接已失败；允许后请让助手重试。")
  expect(card("background.example.com")?.textContent).not.toContain(viewedExpired)
  await f.setActivities([])
  const second = new AbortController()
  const idle = f.service.request("idle.example.com", 443, second.signal)
  await flush()
  second.abort()
  expect(await idle).toBe("approval-unavailable")
  await flush()
  expect(card("idle.example.com")?.textContent).toContain(viewedExpired)
  expect(card("idle.example.com")?.textContent).not.toContain("允许后请让助手重试")
  expect(card("idle.example.com")?.querySelectorAll("[data-network-egress-decision]")).toHaveLength(3)
})

test("站点范围是目标旁的徽标;「始终允许」写不进站点表时只放行这次操作,并在卡片区明确说没记住", async () => {
  const f = await fixture(true)
  const request = f.service.request("a.example.com", 443)
  const host = f.mount("ses_a")
  await flush()
  expect(host.querySelector(".ui-target .ui-cmd")?.textContent).toBe("a.example.com:443")
  expect(host.querySelector(".ui-target .ui-badge")?.textContent).toBe("example.com 含子域")
  // 卡上不再写「记住范围」之类的说明小字(DESIGN §4.5.2)。
  expect(host.textContent).not.toContain("端口不限")
  host.querySelector<HTMLElement>('[data-network-egress-decision="allow_always"]')!.click()
  expect(await request).toBe("granted")
  await flush()
  expect(host.textContent).toContain("已允许，但未能记住")
  expect(f.service.authorized("b.example.com", 443)).toBe(false)
  expect(f.service.authorized("a.example.com", 443)).toBe(true)
  expect(f.service.authorized("a.example.com", 8443)).toBe(false)
})

test("#1994 连接器发起的联网:来源标签写连接器名,允许一次只给这一次连接尝试", async () => {
  const f = await fixture()
  const attempt = { directory: "/project", server: "pitchbook", attempt: "att_1" }
  const request = f.service.request("mcp.pitchbook.com", 443, undefined, attempt)
  const host = f.mount("ses_a")
  await flush()
  expect(host.querySelector(".ui-approval-h .ui-prov")?.textContent).toBe("pitchbook")
  host.querySelector<HTMLElement>('[data-network-egress-decision="allow_once"]')!.click()
  expect(await request).toBe("granted")
  expect(f.service.authorized("mcp.pitchbook.com", 443, attempt)).toBe(true)
  expect(f.service.authorized("mcp.pitchbook.com", 443, { ...attempt, attempt: "att_2" })).toBe(false)
  expect(f.service.authorized("mcp.pitchbook.com", 443)).toBe(false)
})

test("提交档位绑定真实 main，远端和没有围栏的界面不发送联网档位", async () => {
  const f = await fixture()
  Object.defineProperty(window, "api", { configurable: true, value: { awaitInitialization: async () => ({ url: "http://127.0.0.1:1234" }), networkEgress: f.service.api } })
  runtime.setSandboxStateForTests({ status: "ready", generation: 1, reason: "boot", fence: "applied" })
  await runtime.setSessionNetworkTier({ serverKey: "http://127.0.0.1:1234", directory: "/project", sessionID: "ses_a" }, "ask")
  expect(await f.activity.tier({ generation: 1, directory: "/project", sessionID: "ses_a" })).toBe("ask")
  await runtime.setSessionNetworkTier({ serverKey: "https://remote.example.com", directory: "/project", sessionID: "ses_a" }, "allow")
  expect(await f.activity.tier({ generation: 1, directory: "/project", sessionID: "ses_a" })).toBe("ask")
  runtime.setSandboxStateForTests(undefined)
  await runtime.setSessionNetworkTier({ directory: "/project", sessionID: "ses_a" }, "allow")
  expect(await f.activity.tier({ generation: 1, directory: "/project", sessionID: "ses_a" })).toBe("ask")
  const host = document.createElement("div")
  document.body.append(host)
  disposers.push(runtime.render(() => runtime.createComponent(runtime.SessionNetworkEgressCards, { identity: () => ({ serverKey: "http://127.0.0.1:1234", directory: "/project", sessionID: "ses_a" }), visible: () => true, descendants: () => [] }), host))
  await flush()
  expect(host.querySelector("[data-network-egress-cards]")).toBeNull()
})


test("档位上报失败只记录日志，提交可以继续且 main 保持 unknown", async () => {
  const f = await fixture()
  const report = spyOn(f.service.api, "setTier")
  const warning = spyOn(console, "warn").mockImplementation(() => {})
  Object.defineProperty(window, "api", { configurable: true, value: { awaitInitialization: async () => ({ url: "http://127.0.0.1:1234" }), networkEgress: f.service.api } })
  runtime.setSandboxStateForTests({ status: "ready", generation: 1, reason: "boot", fence: "applied" })
  try {
    report.mockResolvedValueOnce({ ok: false, code: "unavailable" })
    await expect(runtime.setSessionNetworkTier({ directory: "/project", sessionID: "ses_a" }, "allow")).resolves.toBeUndefined()
    report.mockRejectedValueOnce(new Error("IPC unavailable"))
    await expect(runtime.setSessionNetworkTier({ directory: "/project", sessionID: "ses_a" }, "allow")).resolves.toBeUndefined()
    expect(await f.activity.tier({ generation: 1, directory: "/project", sessionID: "ses_a" })).toBe("unknown")
    expect(warning).toHaveBeenCalledTimes(2)
  } finally { report.mockRestore(); warning.mockRestore() }
})

test("#1956 隐藏的对话停靠区不登记为观看者；窗口级宿主在 body 下的豁免层里给出卡片并能决定", async () => {
  const f = await fixture(false, ["ses_a"])
  Object.defineProperty(window, "api", { configurable: true, value: { awaitInitialization: async () => ({ url: "http://127.0.0.1:1234" }), networkEgress: f.service.api } })
  runtime.setSandboxStateForTests({ status: "ready", generation: 1, reason: "boot", fence: "applied" })
  const list = spyOn(f.service.api, "listApprovals")
  try {
    const request = f.service.request("oauth.example.com", 443)
    const dock = document.createElement("div")
    document.body.append(dock)
    const [visible, setVisible] = runtime.createSignal(false)
    disposers.push(runtime.render(() => runtime.createComponent(runtime.SessionNetworkEgressCards, { identity: () => ({ serverKey: "sidecar", directory: "/project", sessionID: "ses_a" }), visible, descendants: () => ["ses_child"] }), dock))
    await flush()
    expect(list).not.toHaveBeenCalled()
    const shell = document.createElement("div")
    document.body.append(shell)
    disposers.push(runtime.render(() => runtime.createComponent(runtime.WindowNetworkEgressHost, { api: f.service.api, active: () => true }), shell))
    await flush()
    const host = document.querySelector<HTMLElement>(`[${runtime.MODAL_EXEMPT_ATTR}]`)!
    expect(host.textContent).toContain("oauth.example.com:443")
    expect(host.parentElement?.parentElement).toBe(document.body)
    expect(list.mock.calls.map(([input]) => (input as { viewer: { kind: string } }).viewer.kind)).toContain("window")
    setVisible(true)
    await flush()
    const sessionCall = list.mock.calls.map(([input]) => (input as { viewer: { kind: string; tree?: Array<{ sessionID: string }> } }).viewer).find((viewer) => viewer.kind === "session")
    expect(sessionCall?.tree?.map((ref) => ref.sessionID)).toEqual(["ses_a", "ses_child"])
    host.querySelector<HTMLElement>('[data-network-egress-decision="deny"]')!.click()
    expect(await request).toBe("user-denied")
  } finally { list.mockRestore() }
})

// DESIGN-v033-plugins-preview-office §4.2:窗口级宿主看的是停靠区有没有真的绑上本机会话的观看者,不是「是不是在看一个会话」。
// 自动化引擎上的会话、SSH 会话、已经不在的会话都绑不上本机会话 —— 这时请求由窗口级宿主列,不能两边都没人列。
test("the window host lists while the dock has no bound local session viewer, and steps aside once one is bound", async () => {
  const f = await fixture(false, ["ses_a"])
  Object.defineProperty(window, "api", { configurable: true, value: { awaitInitialization: async () => ({ url: "http://127.0.0.1:1234" }), networkEgress: f.service.api } })
  runtime.setSandboxStateForTests({ status: "ready", generation: 1, reason: "boot", fence: "applied" })
  void f.service.request("oauth.example.com", 443)
  const [identity, setIdentity] = runtime.createSignal<{ serverKey: string; directory: string; sessionID: string } | undefined>({ serverKey: "automation", directory: "/project", sessionID: "ses_a" })
  const [visible, setVisible] = runtime.createSignal(true)
  const dock = document.createElement("div")
  document.body.append(dock)
  disposers.push(runtime.render(() => runtime.createComponent(runtime.SessionNetworkEgressCards, { identity, visible, descendants: () => [] }), dock))
  const shell = document.createElement("div")
  document.body.append(shell)
  disposers.push(runtime.render(() => runtime.createComponent(runtime.WindowNetworkEgressHost, { api: f.service.api }), shell))
  const windowHost = () => document.querySelector<HTMLElement>(".a-network-egress-host")
  await flush()
  // 自动化引擎上的会话:停靠区绑不上本机会话,窗口级宿主列出这张卡。
  expect(dock.querySelector("[data-network-egress-cards]")).toBeNull()
  expect(windowHost()?.textContent).toContain("oauth.example.com:443")
  // #1994:Portal 出了外壳,宿主自己带 `ui-root`,卡里的设计系统规则与停靠区一样生效。
  expect(windowHost()?.classList.contains("ui-root")).toBe(true)
  // 换到本机会话:停靠区绑上观看者并列出卡,窗口级宿主让开。
  setIdentity({ serverKey: "sidecar", directory: "/project", sessionID: "ses_a" })
  await flush()
  expect(dock.textContent).toContain("oauth.example.com:443")
  expect(windowHost()).toBeNull()
  // 停靠区藏起来(离开对话模式)或会话已经不在:窗口级宿主重新列。
  setVisible(false)
  await flush()
  expect(windowHost()?.textContent).toContain("oauth.example.com:443")
  setVisible(true)
  await flush()
  expect(windowHost()).toBeNull()
  setIdentity(undefined)
  await flush()
  expect(windowHost()?.textContent).toContain("oauth.example.com:443")
})
