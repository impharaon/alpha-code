import { afterEach, expect, mock, test } from "bun:test"
import { transformAsync } from "@babel/core"
import presetTypescript from "@babel/preset-typescript"
import presetSolid from "babel-preset-solid"
import { GlobalRegistrator } from "@happy-dom/global-registrator"
import { HOST_CODE_DISCLOSURE, type HostCodePreviewRequest, type HostCodeRuntimeView } from "../../ext/host/shared/host-code"
import { hostCodeReadiness, projectExtensionDisplay, type ExtensionStatusProjectionV1, type PackageOperation } from "../../ext/host/shared/extension-status-projection"

GlobalRegistrator.register()
const solid = await import("solid-js/dist/solid.js")
mock.module("solid-js", () => solid)
const web = await import("solid-js/web/dist/web.js")
mock.module("solid-js/web", () => web)
Bun.plugin({
  name: "runtime-plugin-dom",
  setup(build) {
    build.onLoad({ filter: /packages\/ui-mac\/src\/.*\.tsx$/ }, async (args) => {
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
const { ExtensionProblemNotices, HostCodeConsentDialog, RuntimePluginRow, RuntimeQuarantineBanner, requestHostCodeConsent, runtimePluginState, useRuntimePlugins } =
  await import("../src/renderer/extensions/runtime-plugins")
const { extHubOpen, setExtHubOpen, hubSection } = await import("../src/renderer/extensions/ext-hub-state")
const cleanup: (() => void)[] = []
afterEach(() => {
  cleanup
    .splice(0)
    .reverse()
    .forEach((dispose) => dispose())
  document.body.innerHTML = ""
  setExtHubOpen(false)
})
const flush = async () => {
  for (let i = 0; i < 8; i++) await new Promise((resolve) => setTimeout(resolve, 0))
}
function mount(component: () => HTMLElement | ReturnType<typeof solid.createComponent>) {
  const node = document.createElement("div")
  document.body.append(node)
  cleanup.push(web.render(component, node))
  return node
}
function button(text: string, root: ParentNode = document) {
  const found = [...root.querySelectorAll<HTMLButtonElement>("button")].find((item) => item.textContent === text)
  if (!found) throw Error("missing button: " + text)
  return found
}
// Main-owned preload DTOs, using the approved runtime example's name and source; no foreign format is fabricated.
const request: HostCodePreviewRequest = {
  action: "install",
  ref: { kind: "candidate", candidateId: "superpowers" },
  scope: { kind: "global" },
}
const item: HostCodeRuntimeView = {
  packageId: "opencode:superpowers",
  scopeKey: "",
  name: "superpowers",
  sourceLabel: "https://github.com/obra/superpowers",
  revisionLabel: "recorded-commit",
  state: "normal",
}
/** main 的投影(同一份纯函数):运行视图行 ⇒ 组件就绪 ⇒ display。pending 行沿用上次稳态(调用方给 steady)。 */
function projection(
  row: HostCodeRuntimeView,
  options: { enabled?: boolean; operation?: PackageOperation; steady?: HostCodeRuntimeView["state"] } = {},
): ExtensionStatusProjectionV1 {
  const generation = row.state === "pending" && (!row.reason || row.reason === "runtime-unavailable")
  const observed = hostCodeReadiness(generation ? { state: options.steady ?? "normal" } : row, { kind: "not_required" })
  const enabled = options.enabled ?? row.state !== "disabled"
  return {
    v: 1,
    packageId: row.packageId,
    scopeKey: row.scopeKey,
    revision: 1,
    observedAt: 0,
    installed: true,
    enabled,
    operation: options.operation ?? { kind: "idle" },
    readiness: observed.readiness,
    components: [{ ...observed.readiness, componentId: `${row.packageId}#plugin`, kind: "opencode-plugin", enabled }],
    observation: "current",
    display: projectExtensionDisplay({ installed: true, enabled, readiness: observed.readiness }),
    displayName: row.name,
  }
}
function api(
  options: { consentRequired?: boolean; rows?: HostCodeRuntimeView[]; recover?: (action: string) => void } = {},
) {
  const confirmations: unknown[] = [],
    previews: unknown[] = [],
    actions: string[] = [],
    listeners: (() => void)[] = []
  Object.defineProperty(window, "api", {
    configurable: true,
    value: {
      ext: {
        hostCode: {
          preview: async (input: HostCodePreviewRequest) => {
            previews.push(input)
            return {
              ok: true,
              value: {
                previewId: crypto.randomUUID(),
                name: item.name,
                sourceLabel: item.sourceLabel,
                revisionLabel: item.revisionLabel,
                disclosure: "host-code-unsandboxed-v1",
                consentRequired: options.consentRequired ?? true,
              },
            }
          },
          confirm: async (input: unknown) => {
            confirmations.push(input)
            return { ok: true, value: { packageId: item.packageId, enabled: true } }
          },
          recover: async (input: { action: string }) => {
            actions.push(input.action)
            options.recover?.(input.action)
            return { ok: true, value: { packageId: item.packageId } }
          },
          view: async () => ({ ok: true, value: options.rows ?? [] }),
        },
        onHubViewChanged: (listener: () => void) => {
          listeners.push(listener)
          return () => {
            listeners.splice(listeners.indexOf(listener), 1)
          }
        },
      },
      extensions: {
        status: async () => (options.rows ?? []).map((row) => projection(row)),
        onStatusChanged: (listener: () => void) => {
          listeners.push(listener)
          return () => {
            listeners.splice(listeners.indexOf(listener), 1)
          }
        },
      },
    },
  })
  return { confirmations, previews, actions, changed: () => listeners.forEach((listener) => listener()) }
}

test("risk cancel preserves selection without confirming or running code", async () => {
  const transport = api()
  mount(() => solid.createComponent(HostCodeConsentDialog, {}))
  const result = requestHostCodeConsent(request)
  await flush()
  expect(document.querySelector("[role=dialog]")?.textContent).toContain(HOST_CODE_DISCLOSURE)
  expect(document.querySelector("[role=dialog]")?.textContent).toContain(item.sourceLabel)
  expect(document.querySelector("[role=dialog]")?.textContent).toContain(item.revisionLabel)
  button("取消").click()
  expect(await result).toEqual({ kind: "cancelled" })
  expect(transport.confirmations).toEqual([])
  expect(document.querySelector("[role=dialog]")).toBeNull()
})

test("risk allow sends one main preview and one UUID despite repeated clicks", async () => {
  const transport = api()
  mount(() => solid.createComponent(HostCodeConsentDialog, {}))
  const result = requestHostCodeConsent({ ...request, ref: { kind: "candidate", candidateId: "allow" } })
  await flush()
  const allow = button("允许并安装")
  allow.click()
  allow.click()
  expect(await result).toMatchObject({ kind: "confirmed", packageId: item.packageId })
  expect(transport.confirmations).toHaveLength(1)
  expect(transport.confirmations[0]).toMatchObject({
    previewId: expect.any(String),
    requestId: expect.stringMatching(/^[a-f0-9-]{36}$/),
  })
})

test("same-source authorization enables without another risk dialog", async () => {
  const transport = api({ consentRequired: false })
  mount(() => solid.createComponent(HostCodeConsentDialog, {}))
  expect(
    await requestHostCodeConsent({
      ...request,
      action: "enable",
      ref: { kind: "installed", packageId: item.packageId, scopeKey: "" },
    }),
  ).toMatchObject({ kind: "confirmed" })
  expect(document.querySelector("[role=dialog]")).toBeNull()
  expect(transport.confirmations).toHaveLength(1)
})

test("runtime management shows code badge and normal disable and uninstall actions", async () => {
  const transport = api()
  const node = mount(() => solid.createComponent(RuntimePluginRow, { item, status: projection(item), changed() {} }))
  expect(node.textContent).toContain("运行代码 · 无沙盒")
  // #2000:与定制中心其它各处同一张词表。
  expect(node.querySelector(".runtime-plugin-status")?.textContent).toBe("已启用")
  node.querySelector<HTMLButtonElement>(".runtime-plugin-more")!.click()
  button("停用", node).click()
  await flush()
  expect(transport.actions).toEqual(["disable"])
  node.querySelector<HTMLButtonElement>(".runtime-plugin-more")!.click()
  button("卸载", node).click()
  await flush()
  expect(transport.actions).toEqual(["disable", "uninstall"])
})

test("quarantine retry stays explicit and a second failure returns to recovery controls", async () => {
  const transport = api()
  const [current, setCurrent] = solid.createSignal<HostCodeRuntimeView>({
    ...item,
    state: "quarantined",
    reason: "quarantined",
    tripReason: "load-failed",
  })
  const node = mount(() =>
    solid.createComponent(RuntimePluginRow, {
      get item() {
        return current()
      },
      get status() {
        return projection(current(), { steady: "quarantined" })
      },
      changed() {
        setCurrent({ ...item, state: "pending" })
      },
    }),
  )
  expect(node.querySelector(".runtime-plugin-status")?.textContent).toBe("启动异常")
  button("重试", node).click()
  await flush()
  expect(transport.actions).toEqual(["retry"])
  expect(transport.previews).toEqual([])
  setCurrent({ ...item, state: "quarantined", reason: "quarantined", tripReason: "load-failed" })
  await flush()
  expect(node.querySelector(".runtime-plugin-status")?.textContent).toBe("启动异常")
  expect(transport.actions).toEqual(["retry"])
  expect(button("重试", node)).toBeTruthy()
})

// #1994 §2.2-E:换代 / 等待中的 pending 不是这个包的操作 —— 状态停在上次稳态,不出现「正在…」;只有本包自己的操作才说「正在生效」。
test("a pending generation without this package's own operation keeps the steady state and shows no progress", async () => {
  api()
  const pending: HostCodeRuntimeView = { ...item, state: "pending" }
  const idle = mount(() => solid.createComponent(RuntimePluginRow, { item: pending, status: projection(pending), changed() {} }))
  expect(idle.querySelector(".runtime-plugin-status")?.textContent).toBe("已启用")
  expect(idle.textContent).not.toContain("正在")
  const own = mount(() =>
    solid.createComponent(RuntimePluginRow, {
      item: pending,
      status: projection(pending, { operation: { kind: "activating", operationId: "op-1", startedAt: 1 } }),
      changed() {},
    }),
  )
  expect(own.querySelector(".runtime-plugin-status")?.textContent).toBe("正在生效")
  // 投影缺席 = 状态未知:不写「正常」,也不写「正在启用」。
  expect(runtimePluginState(undefined)).toBe("unknown")
  // #1994 R1 #3:运行视图在换代中报「runtime-unavailable」原因,行仍只听投影 —— 不因本地原因串改成「未能启用」。
  const generating: HostCodeRuntimeView = { ...item, state: "pending", reason: "runtime-unavailable" }
  const quiet = mount(() => solid.createComponent(RuntimePluginRow, { item: generating, status: projection(generating), changed() {} }))
  expect(quiet.querySelector(".runtime-plugin-status")?.textContent).toBe("已启用")
  expect(quiet.textContent).not.toContain("未能启用")
  const unknown = mount(() => solid.createComponent(RuntimePluginRow, { item: pending, changed() {} }))
  expect(unknown.querySelector(".runtime-plugin-status")).toBeNull()
})

test.each([
  ["policy-denied", "管理规则不允许"],
  ["project-untrusted", "请先允许此项目使用扩展"],
  ["abi-incompatible", "不支持当前应用"],
] as const)("admission %s remains visible without claiming normal", async (reason, copy) => {
  api()
  const blocked: HostCodeRuntimeView = { ...item, state: "pending", reason }
  const node = mount(() => solid.createComponent(RuntimePluginRow, { item: blocked, status: projection(blocked), changed() {} }))
  expect(node.querySelector(".runtime-plugin-status")?.textContent).toBe("未能启用")
  expect(node.textContent).toContain(copy)
  expect(node.querySelector(".runtime-plugin-status")?.textContent).not.toBe("已启用")
})

test("exact recovery banner names its plugin and opens focused management without replaying a prompt", async () => {
  const row: HostCodeRuntimeView = {
    ...item,
    state: "quarantined",
    tripReason: "load-failed",
    quarantinedAt: "2026-12-01T00:00:00Z",
  }
  const transport = api({ rows: [row] })
  const node = mount(() => solid.createComponent(RuntimeQuarantineBanner, {}))
  const management = mount(() => solid.createComponent(RuntimePluginRow, { item: row, status: projection(row), changed() {} }))
  await flush()
  expect(node.textContent).toContain("插件「superpowers」启动异常，已停用，你可以继续对话。")
  button("查看", node).click()
  await flush()
  expect(extHubOpen()).toBe(true)
  expect(hubSection()).toBe("connectors")
  expect(management.querySelector(".runtime-plugin-details")).not.toBeNull()
  expect(document.activeElement).toBe(management.firstElementChild)
  expect(transport.actions).toEqual([])
  expect(transport.confirmations).toEqual([])
})

test("unattributed cohort banner names suspects without assigning individual blame and can be dismissed", async () => {
  const transport = api({
    rows: [
      { ...item, state: "quarantined", tripReason: "engine-exit" },
      { ...item, packageId: "opencode:second", name: "second", state: "quarantined", tripReason: "engine-exit" },
    ],
  })
  const node = mount(() => solid.createComponent(RuntimeQuarantineBanner, {}))
  await flush()
  expect(node.textContent).toContain("启动失败后已暂时停用：superpowers、second")
  expect(node.textContent).not.toContain("启动异常")
  node.querySelector<HTMLButtonElement>('[aria-label="关闭插件恢复通知"]')!.click()
  expect(node.querySelector("[data-quarantine-banner]")).toBeNull()
  expect(transport.actions).toEqual([])
})

test("an unreadable runtime view exposes failure instead of inventing a running state", async () => {
  api()
  window.api.ext.hostCode.view = async () => {
    throw Error("transport lost")
  }
  let view!: ReturnType<typeof useRuntimePlugins>
  cleanup.push(
    solid.createRoot((dispose) => {
      view = useRuntimePlugins(() => undefined)
      return dispose
    }),
  )
  await flush()
  expect(view.error()).toBe(true)
  expect(view.rows()).toEqual([])
})

test("unavailable consent transport returns a visible domain failure without leaving a modal pending", async () => {
  api()
  window.api.ext.hostCode.preview = async () => { throw Error("main unavailable") }
  mount(() => solid.createComponent(HostCodeConsentDialog, {}))
  expect(await requestHostCodeConsent({ ...request, ref: { kind: "candidate", candidateId: "unavailable" } })).toEqual({ kind: "failed", code: "runtime-unavailable" })
  expect(document.querySelector("[role=dialog]")).toBeNull()
})

// #2000(冻结稿 #hub-stage-status 的「对话 · 问题提醒」一列):会话里每个要处理的连接器一条一句话 + 一个动作,
// 词只取那一张表;在这个文件夹里不适用的 Git、已启用的、已隔离的(由隔离横幅说)都不出现。点过的动作在跑完前一直转圈。
// owner 2026-12-09「这样改（推荐）」:需要登录的提醒不挂在每个会话顶上(定制中心与顶栏「问题」照旧;助手真用到它时那一步上有「登录」)。
// Red on 169c8671c8: the session top showed 「Supabase 需要登录 登录」.
// I-30:「登录失败」同一条规则 —— 不挂在会话顶上;「未能启用」照旧在。Red on a5e55c7785: 「Notion 登录失败登录」仍在顶上。
test("the conversation lists each connector that needs attention once, with the word table's sentence and action; sign-in reminders stay out", async () => {
  const projection = (packageId: string, displayName: string, state: string, components: unknown[], surface?: "native") => ({
    v: 1, packageId, scopeKey: "", revision: 1, observedAt: 0, installed: true, enabled: true, operation: { kind: "idle" },
    readiness: { auth: { kind: "not_required" }, connection: { kind: "not_applicable" }, loaded: "loaded" },
    components, observation: "current", display: { state, actions: [] }, displayName, ...(surface ? { surface } : {}),
  })
  const mcp = (name: string, auth: unknown, connection: unknown) => ({ componentId: `mcp:${name}`, kind: "mcp", name, auth, connection, loaded: "loaded" })
  const projections = [
    projection("package:supabase", "Supabase", "needs_auth", [mcp("supabase", { kind: "needs_auth" }, { kind: "not_applicable" })]),
    projection("mcp:files", "Files", "authorized_disconnected", [mcp("files", { kind: "not_required" }, { kind: "disconnected", canReconnect: true })], "native"),
    projection("mcp:git", "Git", "inapplicable", [mcp("git", { kind: "not_required" }, { kind: "inapplicable", reason: "not_git_repo" })], "native"),
    projection("package:github", "GitHub", "enabled", [mcp("github", { kind: "authenticated" }, { kind: "connected", toolCount: 3 })]),
    projection("package:notion", "Notion", "error", [mcp("notion", { kind: "client_config_error", code: "invalid_client", message: "client rejected" }, { kind: "not_applicable" })]),
    projection("package:linear", "Linear", "error", [mcp("linear", { kind: "not_required" }, { kind: "not_applicable" })]),
  ]
  const reconnects: unknown[] = []
  let settle!: () => void
  const pending = new Promise<void>((resolve) => (settle = resolve))
  Object.defineProperty(window, "api", {
    configurable: true,
    value: {
      ext: { onHubViewChanged: () => () => {} },
      extensions: {
        status: async () => projections,
        onStatusChanged: () => () => {},
        reconnect: async (input: unknown) => {
          reconnects.push(input)
          await pending
          return { ok: true }
        },
      },
    },
  })
  const node = mount(() => solid.createComponent(ExtensionProblemNotices, { directory: "/work/app" }))
  await flush()
  const notices = [...node.querySelectorAll("[data-extension-problem]")]
  expect(notices.map((notice) => notice.textContent), "需要登录 / 登录失败的提醒仍挂在会话顶上").toEqual(["Files 工具未连接重连", "Linear 未能启用查看"])
  expect(node.textContent).not.toContain("Git")
  expect(node.querySelector('[data-problem-action="authorize"]')).toBeNull()
  const reconnect = node.querySelector<HTMLButtonElement>('[data-problem-action="reconnect"]')!
  reconnect.click()
  await flush()
  expect(reconnects).toEqual([{ packageId: "mcp:files", scopeKey: "" }])
  expect(reconnect.getAttribute("aria-busy")).toBe("true")
  settle()
  await flush()
  expect(node.querySelector('[data-problem-action="reconnect"]')?.getAttribute("aria-busy")).toBeNull()
})
