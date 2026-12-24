import { afterEach, expect, mock, test } from "bun:test"
import { transformAsync } from "@babel/core"
import presetTypescript from "@babel/preset-typescript"
import { GlobalRegistrator } from "@happy-dom/global-registrator"
import presetSolid from "babel-preset-solid"
import type { HubRequestRecord } from "../../ext/host/main/codepuppy-sidecar-messages"
import type { InstalledPackageV1 } from "../src/preload/types"

GlobalRegistrator.register()
const solid = await import("solid-js/dist/solid.js")
mock.module("solid-js", () => solid)
const web = await import("solid-js/web/dist/web.js")
mock.module("solid-js/web", () => web)
Bun.plugin({
  name: "hub-install-card-dom",
  setup(builder) {
    builder.onLoad({ filter: /packages\/ui-mac\/src\/.*\.tsx$/ }, async (args) => {
      const result = await transformAsync(await Bun.file(args.path).text(), {
        filename: args.path,
        presets: [
          [presetSolid, { generate: "dom", hydratable: false }],
          [presetTypescript, { allExtensions: true, isTSX: true, onlyRemoveTypeImports: true }],
        ],
      })
      return { contents: result?.code ?? "", loader: "js" }
    })
  },
})
const { setLocale } = await import("../src/renderer/i18n")
const { HubInstallCard } = await import("../src/renderer/codepuppy-ui/session-timeline/cards/hub-install-card")
const { TimelineIntentsContext } = await import("../src/renderer/codepuppy-ui/session-timeline/cards/timeline-intents")
const { takePackageManagementRequest, takePackageManagementTarget, setExtHubOpen, extHubOpen, hubSection, setHubSection } = await import(
  "../src/renderer/extensions/ext-hub-state"
)
setLocale("zh")
type Row = Parameters<typeof HubInstallCard>[0]["row"]
const disposers: (() => void)[] = []
afterEach(() => {
  while (disposers.length) disposers.pop()!()
  document.body.innerHTML = ""
  setExtHubOpen(false)
})
const flush = async () => {
  for (let n = 0; n < 8; n++) await new Promise((resolve) => setTimeout(resolve, 0))
}
const PACKAGE_ID = "main-context7-package"
const pack = (): InstalledPackageV1 => ({
  packageId: PACKAGE_ID,
  desiredState: "enabled",
  installedGraphDigest: "digest",
  displayName: "context7",
  rootComponentName: "host-context7",
  version: "pinned",
  origin: "local-import",
  source: {
    kind: "marketplace",
    ecosystem: "claude",
    repository: "anthropics/claude-plugins-official",
    commit: "b5b01ac4",
    path: "external_plugins/context7",
    entryName: "context7",
  },
  components: [{ componentId: `${PACKAGE_ID}/mcp:context7`, kind: "mcp", name: "context7", required: true, desiredState: "enabled" }],
  runs: "cloud",
})
const row = (over: Partial<Row["install"]> = {}): Row => ({
  kind: "hubInstall",
  key: "hubInstall:part",
  rev: "1",
  install: {
    partID: "part",
    operation: "install",
    name: "candidate-main-id",
    phase: "running",
    requestId: "request_context7",
    ...over,
  },
})
const mcp = (name: string, auth: Record<string, unknown>, connection: Record<string, unknown>) => ({ componentId: `${PACKAGE_ID}/mcp:${name}`, kind: "mcp", name, auth, connection, loaded: "loaded" })
/** #2000:main 的唯一投影(形状 = `ExtensionStatusProjectionV1`);卡上的词只从它来。 */
function status(state: string, options: { operation?: string; displayName?: string; components?: unknown[] } = {}) {
  return {
    v: 1, packageId: PACKAGE_ID, scopeKey: "", revision: 1, observedAt: 0, installed: true, enabled: state !== "disabled",
    operation: options.operation ? { kind: options.operation, operationId: "op_1", startedAt: 0 } : { kind: "idle" },
    readiness: { auth: { kind: "not_required" }, connection: { kind: "not_applicable" }, loaded: "loaded" },
    components: options.components ?? [], observation: "current", display: { state, actions: [] }, displayName: options.displayName ?? "context7",
  }
}
const connected = (tools: number) => [mcp("context7", { kind: "not_required" }, { kind: "connected", toolCount: tools })]
// 卡只读请求记录、包账本与状态投影;旧的定制中心视图与账户项读取已删,宿主里没有它们 —— 再读就会直接报错。
function harness(initial: HubRequestRecord | null, packages = [pack()]) {
  let record = initial
  let projections: unknown[] = []
  let statusError: unknown
  const listeners = new Set<() => void>()
  const reads: unknown[] = []
  const installs: unknown[] = []
  Object.assign(window, {
    api: {
      ext: {
        installFromSource: async (...args: unknown[]) => { installs.push(["source", ...args]); return { ok: false, code: "unknown-id", detail: "unexpected install" } },
        installCatalog: async (...args: unknown[]) => { installs.push(["catalog", ...args]); return { ok: false, reason: "unexpected install" } },
        hubRequest: async (id: string) => {
          reads.push(["request", id])
          return record
        },
        installedPackages: async () => {
          reads.push(["packages"])
          return { ok: true, packages }
        },
        onHubViewChanged: (listener: () => void) => {
          listeners.add(listener)
          return () => listeners.delete(listener)
        },
      },
      extensions: {
        status: async (input?: { directory?: string }) => {
          reads.push(["status", input?.directory])
          if (statusError) throw statusError
          return projections
        },
        onStatusChanged: (listener: () => void) => {
          listeners.add(listener)
          return () => listeners.delete(listener)
        },
      },
    },
  })
  return {
    reads,
    installs,
    listeners,
    packages,
    change(next: { record?: HubRequestRecord | null; projections?: unknown[]; statusError?: unknown }, notify = true) {
      if (Object.hasOwn(next, "record")) record = next.record ?? null
      if (Object.hasOwn(next, "statusError")) statusError = next.statusError
      projections = next.projections ?? projections
      if (notify) for (const listener of listeners) listener()
    },
  }
}
function mount(value: Row, intents: Record<string, unknown> = {}) {
  const host = document.createElement("div")
  document.body.append(host)
  disposers.push(
    web.render(
      () =>
        solid.createComponent(TimelineIntentsContext.Provider, {
          value: { cloudDirectory: "/requesting-directory", ...intents },
          get children() {
            return solid.createComponent(HubInstallCard, { row: value })
          },
        }),
      host,
    ),
  )
  return host
}
const committed = (): HubRequestRecord => ({
  requestId: "request_context7",
  stage: "committed",
  displayName: "context7",
  packageId: PACKAGE_ID,
})
const word = (host: HTMLElement) => host.querySelector("[data-install-word]")?.textContent
const outcomeOf = (host: HTMLElement) => host.querySelector("[data-install-outcome]")?.textContent?.replace("当次安装", "")
const buttons = (host: HTMLElement) => Array.from(host.querySelectorAll<HTMLButtonElement>("button")).map((button) => button.textContent)

// #2000(冻结稿 #hub-in-chat):安装中 → 正在生效 → 已启用;头一行「安装扩展 <名称>」+「本地 / 云端 · 来源」,下面「连接器 · N 个工具」+ 一个词 +「在定制中心查看」。
test("A4 submitted -> committed -> the projection's word, with the real source, tool count and one 在定制中心查看", async () => {
  const h = harness({ requestId: "request_context7", stage: "submitted" })
  const host = mount(row({ result: "installed; available" }))
  await flush()
  expect(word(host)).toBe("正在连接工具")
  expect(host.querySelector(".ui-tool-h .nm")?.textContent).toBe("安装扩展")
  h.change({ record: committed(), projections: [status("connecting", { operation: "activating" })] })
  await flush()
  expect(word(host)).toBe("正在生效")
  expect(host.textContent).toContain("云端 · Claude 插件市场")
  expect(buttons(host)).toEqual(["在定制中心查看"])
  h.change({ projections: [status("enabled", { components: connected(12) })] })
  await flush()
  expect(word(host)).toBe("已启用")
  expect(host.querySelector(".ui-tool-h .arg")?.textContent).toBe("context7")
  expect(host.querySelector(".a-tl-install-tx")?.textContent).toBe("context7 连接器 · 12 个工具")
  expect(h.reads).toContainEqual(["status", "/requesting-directory"])
  expect(buttons(host)).toEqual(["在定制中心查看"])
  host.querySelector<HTMLButtonElement>("[data-install-view]")!.click()
  expect(extHubOpen()).toBe(true)
  expect(takePackageManagementTarget()).toBe(PACKAGE_ID)
})

test("A4 evicted stage remount reads metadata packageId and catalog provenance without reinstall", async () => {
  const p = pack()
  p.source = { kind: "catalog" }
  p.origin = "catalog"
  p.displayName = "Playwright"
  p.runs = "local"
  const h = harness(null, [p])
  h.change({ projections: [status("enabled", { displayName: "Playwright", components: connected(3) })] })
  const host = mount(row({ phase: "completed", packageId: p.packageId, result: "submitted; result pending" }))
  await flush()
  expect(word(host)).toBe("已启用")
  expect(host.textContent).toContain("本地 · 定制中心")
  expect(host.textContent).not.toContain("Claude 插件市场")
  disposers.pop()!()
  expect(h.listeners.size).toBe(0)
  const again = mount(row({ phase: "completed", packageId: p.packageId }))
  await flush()
  expect(word(again)).toBe("已启用")
  expect(h.installs).toEqual([])
})

// 管理页停在包所在的那一页:纯技能包(生产形状 —— 包根 kind bundle 在前)是技能页,返回时落在列着它的那页。
test("A4 management of an installed pure-skill package opens on the skills page", async () => {
  const p = pack()
  p.components = [
    { componentId: p.packageId, kind: "bundle", name: `bundle--global--${p.packageId}`, required: true, desiredState: "enabled" },
    { componentId: `${p.packageId}/skill:context7`, kind: "skill", name: "context7", required: true, desiredState: "enabled" },
  ]
  const h = harness(null, [p])
  h.change({ projections: [status("enabled")] })
  setHubSection("connectors")
  const host = mount(row({ phase: "completed", packageId: p.packageId }))
  await flush()
  expect(host.querySelector(".a-tl-install-tx")?.textContent).toBe("context7 技能")
  host.querySelector<HTMLButtonElement>("[data-install-view]")!.click()
  expect(extHubOpen()).toBe(true)
  expect(hubSection()).toBe("skills")
  expect(takePackageManagementTarget()).toBe(p.packageId)
})

test("A4 notRunning parts are named and an engine failure reads 未能启用 with 查看, never 已启用", async () => {
  const h = harness(committed())
  h.packages[0]!.notRunning = [{ kind: "plugin", sourceName: "native-hook", reason: "native-js-plugin" }]
  h.change({ projections: [status("error", { components: [mcp("context7", { kind: "not_required" }, { kind: "failed", reason: "spawn_failed" })] })] })
  const host = mount(row())
  await flush()
  expect(word(host)).toBe("未能启用")
  expect(host.textContent).toContain("native-hook")
  expect(host.textContent).not.toContain("已启用")
  expect(buttons(host)).toEqual(["查看", "在定制中心查看"])
  host.querySelector<HTMLButtonElement>("[data-install-action]")!.click()
  await flush()
  expect(extHubOpen()).toBe(true)
  expect(takePackageManagementTarget()).toBe(PACKAGE_ID)
})

// #2000:「未能安装 该条目已不可用，请重新搜索。」换成一句原因 + 一个有用的动作。
test("A4 a failed install names the reason plainly and offers to find it again", async () => {
  harness({
    requestId: "request_context7",
    stage: "failed",
    outcome: { ok: false, code: "unknown-id", detail: "Main candidate no longer exists" },
  })
  const host = mount(row())
  await flush()
  expect(word(host)).toBe("未能安装")
  expect(host.querySelector("[data-install-line]")?.textContent).toBe("目录里已没有这一项")
  expect(host.textContent).not.toContain("请重新搜索")
  expect(host.textContent).not.toContain("Main candidate no longer exists")
  expect(host.textContent).not.toContain("未能启用")
  expect(buttons(host)).toEqual(["在定制中心查找"])
  host.querySelector<HTMLButtonElement>("[data-install-action]")!.click()
  expect(extHubOpen()).toBe(true)
  expect(hubSection()).toBe("connectors")
})

test("a failed marketplace source command shows the command and its actual error on the card", async () => {
  const detail = 'Command "xcrun agent plugin path --plugin-format claude" exited with 72: xcrun: error: unable to find utility "agent", not a developer tool or in PATH'
  harness({ requestId: "request_context7", stage: "failed", outcome: { ok: false, code: "source-unreachable", detail } })
  const host = mount(row())
  await flush()
  expect(host.textContent).toContain("未能读取插件来源，请重试。")
  expect(host.textContent).toContain(detail)
  expect(host.querySelector("button")).toBeNull()
})

test("other source failures on the card keep only the localized sentence", async () => {
  harness({ requestId: "request_context7", stage: "failed", outcome: { ok: false, code: "source-unreachable", detail: "Selected source could not be captured" } })
  const host = mount(row())
  await flush()
  expect(host.textContent).toContain("未能读取插件来源，请重试。")
  expect(host.textContent).not.toContain("Selected source could not be captured")
})

test("A4 missing both identities fails an unconfirmed result; running search reports its actual query", async () => {
  const h = harness(null)
  const host = mount(row({ requestId: undefined, phase: "completed", result: "submitted; result pending" }))
  await flush()
  // 执行反馈 AC-10:没有回执的结果是未确认,不判为失败。
  expect(outcomeOf(host)).toBe("未确认")
  expect(host.textContent).not.toContain("未能安装")
  expect(h.reads).toHaveLength(0)
  const searching = mount(row({ requestId: undefined, operation: "search", name: "playwright" }))
  await flush()
  expect(searching.textContent).toContain("正在查找 playwright")
  expect(h.reads).toHaveLength(0)
})

// #2000:要登录的远程连接器(blender-bridge)—— 写显示名,一个「待授权」,一个「去授权」打开定制中心里那一个授权对话框;
// 缺密钥同理是「待配置」+「填写密钥」。内部服务名(`blender-bridg-a91fcb0990`)从不出现。
test("#2000 a connector that needs sign-in shows its display name, 需要登录 and one 登录 that opens the one sign-in dialog", async () => {
  const p = pack()
  p.displayName = "blender-bridge"
  p.components = [{ componentId: `${PACKAGE_ID}/mcp:blender-bridg-a91fcb0990`, kind: "mcp", name: "blender-bridg-a91fcb0990", required: true, desiredState: "enabled" }]
  const h = harness(committed(), [p])
  h.change({ projections: [status("needs_auth", { displayName: "Blender Bridge", components: [mcp("blender-bridg-a91fcb0990", { kind: "needs_auth" }, { kind: "not_applicable" })] })] })
  const host = mount(row())
  await flush()
  expect(word(host)).toBe("需要登录")
  expect(host.querySelector(".ui-tool-h .arg")?.textContent).toBe("Blender Bridge")
  expect(host.textContent).not.toContain("blender-bridg-a91fcb0990")
  expect(buttons(host)).toEqual(["登录", "在定制中心查看"])
  host.querySelector<HTMLButtonElement>("[data-install-action]")!.click()
  await flush()
  expect(extHubOpen()).toBe(true)
  expect(takePackageManagementRequest()).toMatchObject({ packageId: PACKAGE_ID, stage: "prompt_oauth" })
  h.change({ projections: [status("needs_config", { displayName: "Blender Bridge", components: [mcp("blender-bridg-a91fcb0990", { kind: "needs_api_key", missingKeys: [{ id: "TOKEN", label: "Token" }] }, { kind: "not_applicable" })] })] })
  await flush()
  expect(word(host)).toBe("待配置")
  host.querySelector<HTMLButtonElement>("[data-install-action]")!.click()
  await flush()
  expect(takePackageManagementRequest()).toMatchObject({ packageId: PACKAGE_ID, stage: "prompt_api_key" })
  expect(document.querySelector('[role="dialog"]')).toBeNull()
  expect(h.installs).toEqual([])
})

// 对话里有当前文件夹的登录入口时,「去授权」一次点击就走那一份登录(不再另弹确认、不离开对话);在跑时原地转圈,没完成就说一句。
test("BC4 登录 on the card signs in once in place through the current directory's auth intent", async () => {
  const h = harness(committed())
  const needs = [status("needs_auth", { displayName: "Docs", components: [mcp("docs", { kind: "needs_auth" }, { kind: "not_applicable" })] })]
  h.change({ projections: needs })
  const calls: string[] = []
  let finish!: (ok: boolean) => void
  const host = mount(row(), {
    authenticateMcp: (name: string) => {
      calls.push(name)
      return new Promise((resolve) => (finish = (ok) => resolve(ok ? { ok: true } : { ok: false, reason: "auth-failed" })))
    },
  })
  await flush()
  const button = () => host.querySelector<HTMLButtonElement>("[data-install-action]")!
  expect(button().textContent).toBe("登录")
  button().click()
  button().click()
  await flush()
  expect(calls).toEqual(["docs"])
  expect(button().getAttribute("aria-busy")).toBe("true")
  expect(document.querySelector('[role="dialog"]')).toBeNull()
  finish(false)
  await flush()
  expect(host.querySelector('[role="alert"]')?.textContent).toBe("登录没有完成，请再试一次")
  expect(button().getAttribute("aria-busy")).toBeNull()
  button().click()
  await flush()
  h.change({ projections: [status("enabled", { displayName: "Docs", components: connected(4) })] }, false)
  finish(true)
  await flush()
  expect(calls).toEqual(["docs", "docs"])
  expect(word(host)).toBe("已启用")
  expect(host.querySelector('[role="alert"]')).toBeNull()
  expect(h.installs).toEqual([])
})

test("A4 a projection that is still applying is reread without a notification", async () => {
  const h = harness(committed())
  h.change({ projections: [status("connecting", { operation: "activating" })] })
  const host = mount(row())
  await flush()
  expect(word(host)).toBe("正在生效")
  h.change({ projections: [status("enabled", { components: connected(2) })] }, false)
  await new Promise((resolve) => setTimeout(resolve, 1100))
  await flush()
  expect(word(host)).toBe("已启用")
})

test("R12 B2 missing installed projection uses localized connecting or failure state and stops polling", async () => {
  for (const removed of [false, true]) {
    const h = harness(removed ? committed() : null, [])
    const host = mount(row({ phase: "completed", packageId: removed ? PACKAGE_ID : undefined, result: removed ? "Package was removed" : "not installed: source-unreachable" }))
    await flush()
    // 执行反馈 AC-10:已提交的安装不因当前包被移除改判为「未能安装」—— 当次结局与当前连接分开写。
    expect(word(host)).toBe(removed ? "已移除" : "未能安装")
    if (removed) expect(outcomeOf(host)).toBe("已提交安装")
    expect(host.textContent).not.toContain("not installed:")
    expect(host.textContent).not.toContain("正在安装")
    expect(host.textContent).not.toContain("正在生效")
    const reads = h.reads.length
    await new Promise(resolve => setTimeout(resolve, 1100))
    await flush()
    expect(h.reads).toHaveLength(reads)
    disposers.pop()!()
  }
  for (const result of ["HUB_UNAVAILABLE", "the Customization Center could not answer (offline)", "not installed"]) {
    harness(null, [])
    const host = mount(row({ phase: "completed", packageId: undefined, result }))
    await flush()
    // 没有回执的已结束调用:结局未确认,当前连接无从观测;都不写成「正在连接」。
    expect(outcomeOf(host)).toBe("未确认")
    expect(word(host)).toBe("未观测到")
    expect(host.querySelector('[data-install-state="installing"]')).toBeNull()
    expect(host.textContent).not.toContain(result)
    disposers.pop()!()
  }
})

// I-10 / 编排器裁决:等待审批时写明要装的名称与「等你允许」;拒绝后写明「已拒绝，未安装」与名称;都不出现候选编号,也不去读 main。
test("I-10 an install awaiting approval and a declined install name the package, never the candidate id", async () => {
  const h = harness(null)
  const waiting = mount(row({ requestId: undefined, name: "GitHub", approval: "waiting" } as never))
  await flush()
  expect(waiting.textContent).toContain("等待你允许安装『GitHub』")
  expect(waiting.textContent).not.toContain("正在安装")
  const declined = mount(row({ requestId: undefined, name: "GitHub", phase: "error", approval: "declined", result: "The user declined this tool call" } as never))
  await flush()
  expect(declined.textContent).toContain("已拒绝，未安装『GitHub』")
  expect(declined.textContent).not.toContain("The user declined")
  for (const host of [waiting, declined]) expect(host.textContent).not.toContain("candidate-main-id")
  expect(h.reads).toHaveLength(0)
})

test("安装卡 #install-card:等待允许与已拒绝都写名称与真实来源;已拒绝换禁止图标,没有按钮", async () => {
  const h = harness(null)
  const waiting = mount(
    row({ requestId: undefined, name: "Supabase", approval: "waiting", source: "claude-marketplace" }),
  )
  await flush()
  expect(waiting.textContent).toContain("等待你允许安装『Supabase』")
  // Where it will run is not known before it is installed: the badge names the source and claims no place.
  expect(waiting.querySelector(".ui-prov")?.textContent).toBe("Claude 插件市场")
  expect(waiting.querySelector(".ui-prov")?.getAttribute("data-kind")).toBe("unknown")
  expect(waiting.querySelector(".a-tl-install-mark")?.textContent).toBe("S")
  expect(waiting.querySelector("[data-install-state]")?.getAttribute("data-install-state")).toBe("awaiting")
  expect(waiting.querySelector("button")).toBeNull()

  const declined = mount(
    row({ requestId: undefined, name: "Figma 读取", approval: "declined", phase: "error", source: "claude-marketplace" }),
  )
  await flush()
  expect(declined.textContent).toContain("已拒绝，未安装『Figma 读取』")
  expect(declined.querySelector(".ui-prov")?.textContent).toBe("Claude 插件市场")
  expect(declined.querySelector(".a-tl-install-mark svg")).not.toBeNull()
  expect(declined.querySelector("button")).toBeNull()
  expect(h.reads).toHaveLength(0)
})

// #2000 (owner's 0.3.5, 2026-12-09: registry connector blender-bridge, a server at mcp.blenderbridge.com, showed 「本地 · 官方 MCP」):
// the badge says where the installed package runs, from the same fact as the search result — 本地 for this Mac, 云端 for a hosted service.
test("安装卡:装好的包在哪里运行就写哪里 —— 云端服务写「云端」,本机的写「本地」", async () => {
  for (const [runs, word, kind] of [["cloud", "云端", "cloud"], ["local", "本地", "local"]] as const) {
    const p = { ...pack(), runs }
    harness(null, [p]).change({ projections: [status("needs_auth", { displayName: "context7" })] })
    const host = mount(row({ phase: "completed", packageId: p.packageId, result: "installed" }))
    await flush()
    expect(host.querySelector(".ui-prov")?.textContent).toBe(`${word} · Claude 插件市场`)
    expect(host.querySelector(".ui-prov")?.getAttribute("data-kind")).toBe(kind)
    disposers.pop()!()
  }
})

test("安装卡:来源是不认识的值时不写来源行(不把原值露给用户)", async () => {
  harness(null)
  const host = mount(row({ requestId: undefined, name: "Supabase", approval: "waiting", source: "constructor" }))
  await flush()
  expect(host.textContent).toContain("等待你允许安装『Supabase』")
  expect(host.querySelector(".ui-prov")).toBeNull()
  expect(host.textContent).not.toContain("constructor")
})

// Codex 审查 #2000-4:对话里的安装卡上点「重连」—— 投影进入「正在连接」后状态词里已没有这个动作,按钮也不能消失;
// 一直在原处转圈,落定后换成真实结果,没连上就在卡上说一句。
test("#2000 重连 on the card stays in place and busy while the tools connect, then shows the real result in place", async () => {
  const h = harness(committed())
  const disconnected = (operation?: string) => status(operation ? "connecting" : "authorized_disconnected", { operation, displayName: "Docs", components: [mcp("docs", { kind: "authenticated" }, operation ? { kind: "connecting" } : { kind: "disconnected", canReconnect: true })] })
  h.change({ projections: [disconnected()] })
  const reconnects: unknown[] = []
  let settle!: (ok: boolean) => void
  Object.assign((window as unknown as { api: { extensions: Record<string, unknown> } }).api.extensions, {
    reconnect: (input: unknown) => {
      reconnects.push(input)
      return new Promise((resolve) => (settle = (ok) => resolve(ok ? { ok: true } : { ok: false, code: "not_found" })))
    },
  })
  const host = mount(row())
  await flush()
  const button = () => host.querySelector<HTMLButtonElement>("[data-install-action]")
  expect(button()?.textContent).toBe("重连")
  button()!.click()
  await flush()
  expect(reconnects).toEqual([{ packageId: PACKAGE_ID, scopeKey: "" }])
  // main 把它投影成「正在连接」:状态词里没有动作了,被点的按钮仍在原处转圈。
  h.change({ projections: [disconnected("reconnecting")] })
  await flush()
  expect(word(host)).toBe("正在连接工具")
  expect(button()?.textContent).toBe("重连")
  expect(button()?.getAttribute("aria-busy")).toBe("true")
  // 没连上:投影回到「工具未连接」,按钮放下,卡上说一句。
  h.change({ projections: [disconnected()] }, false)
  settle(false)
  await flush()
  await flush()
  expect(word(host)).toBe("工具未连接")
  expect(button()?.getAttribute("aria-busy")).toBeNull()
  expect(host.querySelector('[role="alert"]')?.textContent).toBe("没有连上，请稍后再试")
  expect(document.querySelector("[data-top-level-page='hub']")).toBeNull()
})

// AC-10:重连途中 main 一时读不到引擎,只给得出冷读的投影(observation=unavailable,display 写正在连接)—— 那不是一次观测:
// 请求落定(没连上)后按钮放下,卡上照常说没连上,不一直转圈、不压住这次的结果。
test("AC-10 a clicked 重连 is released when main can only give an unavailable projection, and the failure still shows", async () => {
  const h = harness(committed())
  const disconnected = () => status("authorized_disconnected", { displayName: "Docs", components: [mcp("docs", { kind: "authenticated" }, { kind: "disconnected", canReconnect: true })] })
  const cold = () => ({ ...status("connecting", { displayName: "Docs", components: [{ ...mcp("docs", { kind: "not_required" }, { kind: "connecting" }), loaded: "unknown" }] }), readiness: { auth: { kind: "not_required" }, connection: { kind: "connecting" }, loaded: "unknown" }, observation: "unavailable" })
  h.change({ projections: [disconnected()] })
  let settle!: (ok: boolean) => void
  Object.assign((window as unknown as { api: { extensions: Record<string, unknown> } }).api.extensions, {
    reconnect: () => new Promise((resolve) => (settle = (ok) => resolve(ok ? { ok: true } : { ok: false, code: "not_found" }))),
  })
  const host = mount(row())
  await flush()
  const button = () => host.querySelector<HTMLButtonElement>("[data-install-action]")
  button()!.click()
  await flush()
  expect(button()?.getAttribute("aria-busy")).toBe("true")
  h.change({ projections: [cold()] }, false)
  settle(false)
  await flush()
  await flush()
  expect(button()).toBeNull()
  expect(host.querySelector('[role="alert"]')?.textContent).toBe("没有连上，请稍后再试")
})

// AC-12:同一个包装在所有项目与本项目两份时,本项目那张卡的「在定制中心查看」与「填写密钥」打开的是本项目那一份。
test("AC-12 a project-scoped card opens the project copy, not the all-projects copy, from 在定制中心查看 and 填写密钥", async () => {
  const PROJECT_HASH = "hash-of-requesting-directory"
  const projectCopy: InstalledPackageV1 = { ...pack(), effect: { kind: "project", projectPath: "/requesting-directory", projectPathHash: PROJECT_HASH } }
  const needsKey = (scopeKey: string) => ({ ...status("needs_config", { components: [mcp("context7", { kind: "needs_api_key", missingKeys: [{ id: "TOKEN", label: "Token" }] }, { kind: "not_applicable" })] }), scopeKey })
  const h = harness(null, [pack(), projectCopy])
  h.change({ projections: [status("enabled", { components: connected(4) }), needsKey(PROJECT_HASH)] })
  const host = mount(row({ phase: "completed", packageId: PACKAGE_ID, stage: "committed", result: "installed; available", scope: "this-project" }))
  await flush()
  expect(word(host)).toBe("待配置")
  const byText = (label: string) => Array.from(host.querySelectorAll<HTMLButtonElement>("button")).find((button) => button.textContent === label)!
  byText("填写密钥").click()
  await flush()
  expect(takePackageManagementRequest()).toEqual({ packageId: PACKAGE_ID, scope: { kind: "project", projectPath: "/requesting-directory" }, stage: "prompt_api_key" })
  byText("在定制中心查看").click()
  await flush()
  expect(takePackageManagementRequest()).toMatchObject({ packageId: PACKAGE_ID, scope: { kind: "project", projectPath: "/requesting-directory" } })
})

test("failed and connecting installs without request metadata never show raw diagnostics or idle rings", async () => {
  harness(null, [])
  for (const unverified of [undefined, true] as const) {
    const failed = mount(row({ unverified, requestId: undefined, phase: "error", result: "not installed: invalid-connector; loopbackPorts must list ports" }))
    await flush()
    expect(failed.querySelector("[data-install-state]")?.getAttribute("data-install-state")).toBe("failed")
    expect(word(failed)).toBe("未能安装")
    expect(failed.querySelector(".ui-tool-h [data-status]")?.getAttribute("data-status")).toBe("error")
    expect(failed.textContent).toContain("工具配置不完整")
    expect(failed.textContent).not.toContain("not installed:")
    expect(failed.textContent).not.toContain("loopbackPorts")
    // 执行反馈 AC-10(B4):已结束的调用只有「正在连接」的历史输出时不再永远转圈,结局按未确认处理。
    const connecting = mount(row({ unverified, requestId: undefined, phase: "completed", result: "installed; connecting (next: details)" }))
    await flush()
    expect(connecting.textContent).not.toContain("正在连接工具")
    expect(connecting.querySelector(".ui-tool-h [data-status]")?.getAttribute("data-status")).toBe("idle")
    expect(connecting.querySelector("[data-install-state]")?.getAttribute("data-install-state")).not.toBe("installing")
    expect(connecting.textContent).not.toContain("installed;")
  }
})

// 执行反馈 AC-10(样张 #conversation「历史安装卡」):重开一条已提交安装的历史(请求的内存记录已不在),
// 当次结局按当次回执;当前连接按包账本与投影的实际观测:可用 / 已移除 / 读取中 / 读取失败 / 未知。
test("执行反馈 AC-10 历史已提交安装:当次结局不随当前状态改变,当前连接五态各按实际观测;只有安装进度的历史是未确认", async () => {
  const history = () => row({ phase: "completed", packageId: PACKAGE_ID, stage: "committed", result: "installed; available" })
  const live = (host: HTMLElement) => host.querySelector("[data-install-live]")?.getAttribute("data-install-live")

  const available = harness(null)
  available.change({ projections: [status("enabled", { components: connected(4) })] })
  let host = mount(history())
  await flush()
  expect(outcomeOf(host)).toBe("已提交安装")
  expect(word(host)).toBe("已启用")
  expect(live(host)).toBe("enabled")
  disposers.pop()!()

  const removed = harness(null, [])
  host = mount(history())
  await flush()
  expect(outcomeOf(host)).toBe("已提交安装")
  expect(word(host)).toBe("已移除")
  expect(host.textContent).not.toContain("未能安装")
  expect(host.textContent).not.toContain("正在连接工具")
  const reads = removed.reads.length
  await new Promise((resolve) => setTimeout(resolve, 1100))
  await flush()
  expect(removed.reads).toHaveLength(reads)
  disposers.pop()!()

  harness(null)
  ;(window as unknown as { api: { ext: { installedPackages: () => Promise<unknown> } } }).api.ext.installedPackages = () => new Promise(() => {})
  host = mount(history())
  await flush()
  expect(outcomeOf(host)).toBe("已提交安装")
  expect(word(host)).toBe("读取中")
  disposers.pop()!()

  harness(null)
  ;(window as unknown as { api: { ext: { installedPackages: () => Promise<unknown> } } }).api.ext.installedPackages = async () => ({ ok: false, reason: "ledger unreadable" })
  host = mount(history())
  await flush()
  expect(outcomeOf(host)).toBe("已提交安装")
  expect(word(host)).toBe("读取失败")
  expect(host.textContent).not.toContain("ledger unreadable")
  disposers.pop()!()

  harness(null)
  host = mount(history())
  await flush()
  expect(outcomeOf(host)).toBe("已提交安装")
  expect(word(host)).toBe("未观测到")
  disposers.pop()!()

  // 只有安装进度(submitted)而没有终态的历史:结局未确认,不写「正在连接」;当前连接仍按观测。
  harness(null)
  host = mount(row({ phase: "completed", packageId: PACKAGE_ID, stage: "submitted", result: "submitted; result pending" }))
  await flush()
  expect(outcomeOf(host)).toBe("未确认")
  expect(host.querySelector("[data-install-state]")?.getAttribute("data-install-state")).not.toBe("installing")
  expect(host.textContent).not.toContain("正在连接工具")
})

// 执行反馈 AC-10(R1 审计 #1):连接状态读不到不是「没有投影」—— 查询失败写「读取失败」,main 一时连不上引擎给的投影
// (observation=unavailable;冷启动时写正在连接、热缓存时沿用上一次的观测)写「未观测到」,都不拿上一次的词与动作当现在的。
test("执行反馈 AC-10 连接状态查询失败写读取失败;unavailable 的投影(冷读 / 热缓存)写未观测到,不沿用上一次的已启用", async () => {
  const history = () => row({ phase: "completed", packageId: PACKAGE_ID, stage: "committed", result: "installed; available" })
  const live = (host: HTMLElement) => host.querySelector("[data-install-live]")?.getAttribute("data-install-live")
  const unavailable = (projection: ReturnType<typeof status>) => ({ ...projection, observation: "unavailable" })

  // 连接查询被拒:读取失败,原始错误不上卡,没有凭旧观测给出的动作。
  const rejected = harness(null)
  rejected.change({ statusError: new Error("engine socket /Users/me/secret closed") })
  let host = mount(history())
  await flush()
  expect(outcomeOf(host)).toBe("已提交安装")
  expect(word(host)).toBe("读取失败")
  expect(live(host)).toBe("error")
  expect(host.textContent).not.toContain("engine socket")
  expect(buttons(host)).toEqual(["在定制中心查看"])
  disposers.pop()!()

  // 冷读:main 还没观测过,投影写正在连接且 observation=unavailable —— 这不是当前连接的状态。
  const cold = harness(null)
  cold.change({ projections: [unavailable(status("connecting"))] })
  host = mount(history())
  await flush()
  expect(outcomeOf(host)).toBe("已提交安装")
  expect(word(host)).toBe("未观测到")
  expect(live(host)).toBe("unavailable")
  expect(host.textContent).not.toContain("正在连接")
  disposers.pop()!()

  // 热缓存:先真观测到已启用;引擎断开后 main 沿用上一次的观测(unavailable)→ 未观测到;查询再失败 → 读取失败;恢复后照实写。
  const warm = harness(null)
  warm.change({ projections: [status("enabled", { components: connected(4) })] })
  host = mount(history())
  await flush()
  expect(word(host)).toBe("已启用")
  expect(host.textContent).toContain("4 个工具")
  warm.change({ projections: [unavailable(status("enabled", { components: connected(4) }))] })
  await flush()
  expect(word(host)).toBe("未观测到")
  expect(live(host)).toBe("unavailable")
  expect(host.textContent).not.toContain("已启用")
  expect(host.textContent).not.toContain("4 个工具")
  warm.change({ statusError: new Error("ipc down") })
  await flush()
  expect(word(host)).toBe("读取失败")
  expect(host.textContent).not.toContain("已启用")
  warm.change({ statusError: undefined, projections: [status("enabled", { components: connected(4) })] })
  await flush()
  expect(word(host)).toBe("已启用")
  expect(outcomeOf(host)).toBe("已提交安装")
})

// 执行反馈 AC-10(R1 审计 #2):用户在 main 受理之后停下生成 —— 工具调用记成出错,安装照样提交。
// 同一请求在 main 那里的终态压过调用自己的结局;没有这份回执时才按调用的出错写「未能安装」。
test("执行反馈 AC-10 停下生成后同一请求晚到的提交:先写正在安装,提交后写已提交安装;没有回执才写未能安装", async () => {
  const stopped = () => row({ phase: "error", stage: "submitted", result: "Tool execution aborted" })
  const late = harness({ requestId: "request_context7", stage: "submitted" })
  let host = mount(stopped())
  await flush()
  expect(host.textContent).not.toContain("未能安装")
  expect(host.querySelector("[data-install-state]")?.getAttribute("data-install-state")).toBe("installing")
  late.change({ record: committed(), projections: [status("enabled", { components: connected(3) })] })
  await flush()
  expect(outcomeOf(host)).toBe("已提交安装")
  expect(word(host)).toBe("已启用")
  expect(host.textContent).not.toContain("未能安装")
  disposers.pop()!()

  // 已经提交过的请求(停下生成时 main 已写完):直接按提交写。
  harness(committed())
  host = mount(stopped())
  await flush()
  expect(outcomeOf(host)).toBe("已提交安装")
  expect(host.textContent).not.toContain("未能安装")
  disposers.pop()!()

  // 没有任何回执(请求记录已过期):只能按调用自己的结局写。
  harness(null)
  host = mount(stopped())
  await flush()
  expect(host.querySelector("[data-install-state]")?.getAttribute("data-install-state")).toBe("failed")
  expect(host.textContent).toContain("未能安装")
})

// 执行反馈 AC-10(R1 审计 #3):同一个包同时装在所有项目与本项目时,卡读它这次装到的那一份;卸掉那一份写「已移除」,
// 不拿另一个范围的副本顶替。
test("执行反馈 AC-10 同一个包装在两个范围:卡按这次的安装范围读那一份,卸掉那一份写已移除", async () => {
  const PROJECT_HASH = "hash-of-requesting-directory"
  const globalCopy = pack()
  const projectCopy: InstalledPackageV1 = { ...pack(), effect: { kind: "project", projectPath: "/requesting-directory", projectPathHash: PROJECT_HASH } }
  const inProject = (projection: ReturnType<typeof status>) => ({ ...projection, scopeKey: PROJECT_HASH })
  const both = () => [status("enabled", { components: connected(4) }), inProject(status("enabled", { components: connected(2) }))]
  const history = (scope?: "this-project") => row({ phase: "completed", packageId: PACKAGE_ID, stage: "committed", result: "installed; available", ...(scope ? { scope } : {}) })

  // 装到本项目的那张卡:卸掉本项目那一份(所有项目那一份还在)→ 已移除。
  const packages = [globalCopy, projectCopy]
  const project = harness(null, packages)
  project.change({ projections: both() })
  let host = mount(history("this-project"))
  await flush()
  expect(word(host)).toBe("已启用")
  expect(host.textContent).toContain("2 个工具")
  packages.splice(1, 1)
  project.change({ projections: [status("enabled", { components: connected(4) })] })
  await flush()
  expect(outcomeOf(host)).toBe("已提交安装")
  expect(word(host)).toBe("已移除")
  expect(host.textContent).not.toContain("4 个工具")
  disposers.pop()!()

  // 装到所有项目的那张卡:卸掉所有项目那一份(本项目那一份还在)→ 已移除。
  const remaining = [globalCopy, projectCopy]
  const everywhere = harness(null, remaining)
  everywhere.change({ projections: both() })
  host = mount(history())
  await flush()
  expect(word(host)).toBe("已启用")
  expect(host.textContent).toContain("4 个工具")
  remaining.splice(0, 1)
  everywhere.change({ projections: [inProject(status("enabled", { components: connected(2) }))] })
  await flush()
  expect(word(host)).toBe("已移除")
  expect(host.textContent).not.toContain("2 个工具")
})
