import { afterEach, expect, mock, test } from "bun:test"
import { transformAsync } from "@babel/core"
import presetTypescript from "@babel/preset-typescript"
import presetSolid from "babel-preset-solid"
import { GlobalRegistrator } from "@happy-dom/global-registrator"
import { HOST_CODE_DISCLOSURE, type HostCodePreviewRequest, type HostCodeRuntimeView } from "../src/shared/host-code"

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
const { HostCodeConsentDialog, RuntimePluginRow, RuntimeQuarantineBanner, requestHostCodeConsent, useRuntimePlugins } =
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
  const node = mount(() => solid.createComponent(RuntimePluginRow, { item, changed() {} }))
  expect(node.textContent).toContain("运行代码 · 无沙盒")
  expect(node.textContent).toContain("正常")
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
      changed() {
        setCurrent({ ...item, state: "pending" })
      },
    }),
  )
  expect(node.textContent).toContain("已因异常停用")
  button("重新启用", node).click()
  await flush()
  expect(transport.actions).toEqual(["retry"])
  expect(transport.previews).toEqual([])
  setCurrent({ ...item, state: "quarantined", reason: "quarantined", tripReason: "load-failed" })
  await flush()
  expect(node.textContent).toContain("已因异常停用")
  expect(transport.actions).toEqual(["retry"])
  expect(button("重新启用", node)).toBeTruthy()
})

test.each([
  ["policy-denied", "管理规则不允许"],
  ["project-untrusted", "请先允许此项目使用扩展"],
  ["abi-incompatible", "不支持当前应用"],
] as const)("admission %s remains visible without claiming normal", async (reason, copy) => {
  api()
  const node = mount(() =>
    solid.createComponent(RuntimePluginRow, { item: { ...item, state: "pending", reason }, changed() {} }),
  )
  expect(node.textContent).toContain(copy)
  expect(node.querySelector(".runtime-plugin-status")?.textContent).not.toBe("正常")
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
  const management = mount(() => solid.createComponent(RuntimePluginRow, { item: row, changed() {} }))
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
