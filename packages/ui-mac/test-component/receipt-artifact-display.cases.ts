// REQ-105(#319)—— 详情页头部真的把 receipt 上的两个事实说出口。
//
// 为什么必须在真 DOM 上判、而不是只判纯函数:本仓教训「断言内层纯函数 ⇒ 落在分流层的绕过照样
// 绿」。`receiptArtifactFacts` 全绿而 `extension-detail.tsx` 压根没渲染那一段,用户面上什么都
// 看不到 —— 那正是 AC「receipt 落盘**并显示**」里「显示」两个字的全部内容。
//
// ⚠️ 一切会牵出 solid 的模块一律**动态** import,且排在 GlobalRegistrator.register() 与
//    mock.module 之后(静态 import 会让整个文件拿到 server 构建,全文件一起挂在
//    `getNextContextId cannot be used under non-hydrating context`)。`solid-js/store` 同样要钉到
//    dom 构建 —— 少这一行不报错,而是静默失去反应性。

import { afterAll, describe, expect, mock, test } from "bun:test"
import { transformAsync } from "@babel/core"
import presetTypescript from "@babel/preset-typescript"
import { GlobalRegistrator } from "@happy-dom/global-registrator"
import presetSolid from "babel-preset-solid"

GlobalRegistrator.register()
const solid = await import("solid-js/dist/solid.js")
mock.module("solid-js", () => solid)
const solidWeb = await import("solid-js/web/dist/web.js")
mock.module("solid-js/web", () => solidWeb)
const solidStore = await import("solid-js/store/dist/store.js")
mock.module("solid-js/store", () => solidStore)
// #1686 的发送框引入 Banner;只替换它的应用健康上下文,保留真实组件与详情页断言。
const bannerProviders = await import("../src/renderer/extensions/banner-providers-test-stub")
mock.module("../src/renderer/codepuppy-ui/providers", () => bannerProviders)

Bun.plugin({
  name: "receipt-artifact-display-solid-components",
  setup(builder) {
    builder.onLoad({ filter: /packages\/ui-mac\/src\/.*\.tsx$/ }, async (args) => {
      const transformed = await transformAsync(await Bun.file(args.path).text(), {
        filename: args.path,
        presets: [
          [presetSolid, { generate: "dom", hydratable: false }],
          [presetTypescript, { allExtensions: true, isTSX: true, onlyRemoveTypeImports: true }],
        ],
        sourceMaps: "inline",
      })
      return { contents: transformed?.code ?? "", loader: "js" }
    })
  },
})

const { createComponent } = solid
const { render } = solidWeb
const { ExtensionDetail } = await import("../src/renderer/extensions/extension-detail")
const { setLocale } = await import("../src/renderer/i18n")
const { dict: en } = await import("../src/renderer/i18n/en")

setLocale("en")

const DIGEST = `sha256:${"ab12".repeat(16)}`
const SHORT = "sha256:ab12ab12ab12…"

/** 真实随包 Excel 卡片的形状(id/name/version/命令都照 `resources/catalog-v2/snapshot.json` 里那条)。 */
const excelEntry = {
  id: "mcp:codepuppy-excel",
  type: "mcp",
  name: "codepuppy-excel",
  displayName: "Excel 表格读写",
  description: "读写 .xlsx",
  source: "codepuppy",
  category: "office",
  license: "MIT",
  version: "1.0.0",
  installSpec: {
    kind: "mcp",
    mcpType: "local",
    command: ["uv", "run", "--no-project", "--with", "openpyxl==3.1.5", "{codepuppyResources}/office-mcp/server.py", "excel", "{workspace}"],
  },
} as never

/** #1564:alpha-web 签名目录里 Word 卡片的原样(`resources/catalog-v2/snapshot.json`):仍写着 uv 命令与 runtimeDep ["uv"]。 */
const wordEntry = {
  id: "mcp:codepuppy-word",
  type: "mcp",
  name: "codepuppy-word",
  displayName: "Word 文档读写",
  description: "读写 .docx",
  source: "codepuppy",
  category: "office",
  license: "MIT",
  version: "1.0.0",
  installSpec: {
    kind: "mcp",
    mcpType: "local",
    command: ["uv", "run", "--no-project", "--with", "python-docx==1.2.0", "{codepuppyResources}/office-mcp/server.py", "word", "{workspace}"],
    requiredEnvVars: [],
    runtimeDep: ["uv"],
  },
} as never

// #1564:详情页对四个第一方 Office 条目读 main 的随包运行时事实(preload `ext.officeRuntime`);本机 PATH 上没有 uv
// (`ext.checkRuntime("uv")` 为 false)。
let officeRuntimeAnswer: { ok: true } | { ok: false; reason: "office-runtime-missing" } = { ok: true }
Object.defineProperty(window, "api", {
  configurable: true,
  writable: true,
  value: { ext: { officeRuntime: async () => officeRuntimeAnswer, checkRuntime: async (tool: string) => ({ ok: tool !== "uv" }) } },
})

const disposals: Array<() => void> = []
afterAll(() => {
  for (const dispose of disposals.splice(0)) dispose()
})

/** 挂真 `ExtensionDetail`(生产组件,零替身),receipts 用给定的那一份。 */
function mountDetail(receipts: Array<Record<string, unknown>>, installed: boolean, entry = excelEntry): HTMLElement {
  const host = document.createElement("div")
  document.body.append(host)
  const ext = {
    store: { mcp: {}, receipts, projectReceipts: [], agents: [], sessionGrants: [], sessionLink: {}, hubRows: [], hubWarnings: [], ready: true, error: false },
    factorySkills: () => [],
    isInstalled: () => installed,
    refresh: async () => {},
  } as never
  const dispose = render(
    () =>
      createComponent(ExtensionDetail, {
        target: { kind: "entry", entry },
        ext,
        catalogVersion: "2026-08-17.3",
        byId: () => undefined,
        busy: () => null,
        crumb: "Office",
        onBack: () => {},
        onInstall: () => {},
        onPackageAction: async () => undefined,
        onUninstall: () => {},
        onOpenEntry: () => {},
        curationStatus: () => ({ status: "uncurated" }) as never,
        nowIso: () => "2026-08-25T00:00:00Z",
        onToggleState: async () => {},
        sessionViewFor: () => ({ on: false, available: false }) as never,
        sessionAvailable: () => false,
        sessionBusyFor: () => false,
        onSessionToggle: async () => {},
      } as never),
    host,
  )
  disposals.push(dispose)
  disposals.push(() => host.remove())
  return host
}

const digestNode = (host: HTMLElement): HTMLElement | null => host.querySelector("[data-artifact-digest]")

describe("REQ-105 #319 — the detail header states what the install actually executes", () => {
  test("an installed Excel receipt shows its recorded version and artifact digest", () => {
    const host = mountDetail(
      [{ id: "mcp:codepuppy-excel", name: "codepuppy-excel", type: "mcp", scope: "global", version: "1.0.0", installedAt: "2026-08-25T00:00:00Z", origin: "catalog", payloadDigest: DIGEST }],
      true,
    )
    const text = host.textContent ?? ""
    // 版本仍然在(审计原文里的 1.0.0)……
    expect(text).toContain(`${en["codepuppy.ext.detailVersion"]} 1.0.0`)
    // ……但现在它旁边有一个能指认执行物的东西,而且是用户**看得到**的文本,不只是一个属性。
    expect(text).toContain(en["codepuppy.ext.detailArtifactDigest"])
    expect(text).toContain(SHORT)
    expect(text).not.toContain(en["codepuppy.ext.detailArtifactDigestUnrecorded"])
    // 完整值可复制/核对(title + data 属性),短形态只是显示。
    const node = digestNode(host)
    expect(node?.getAttribute("data-artifact-digest")).toBe(DIGEST)
    expect(node?.querySelector("code")?.getAttribute("title")).toBe(DIGEST)
  })

  test("an installed receipt without a recorded digest says 'not recorded' — never blank, never the card version", () => {
    const host = mountDetail(
      [{ id: "mcp:codepuppy-excel", name: "codepuppy-excel", type: "mcp", scope: "global", version: "1.0.0", installedAt: "2026-08-25T00:00:00Z", origin: "catalog" }],
      true,
    )
    const text = host.textContent ?? ""
    expect(text).toContain(en["codepuppy.ext.detailArtifactDigest"])
    expect(text).toContain(en["codepuppy.ext.detailArtifactDigestUnrecorded"])
    expect(text).not.toContain("sha256:")
    expect(digestNode(host)?.getAttribute("data-artifact-digest")).toBe("")
  })

  test("a malformed recorded digest is not presented as an identity", () => {
    const host = mountDetail(
      [{ id: "mcp:codepuppy-excel", name: "codepuppy-excel", type: "mcp", scope: "global", version: "1.0.0", installedAt: "2026-08-25T00:00:00Z", origin: "catalog", payloadDigest: "sha256:deadbeef" }],
      true,
    )
    const text = host.textContent ?? ""
    expect(text).toContain(en["codepuppy.ext.detailArtifactDigestUnrecorded"])
    expect(text).not.toContain("deadbeef")
  })

  test("a not-installed entry shows no artifact-digest row at all", () => {
    const host = mountDetail([], false)
    expect(digestNode(host)).toBeNull()
    expect(host.textContent ?? "").not.toContain(en["codepuppy.ext.detailArtifactDigest"])
  })
})

// ── #1564 AC3:详情页的运行环境一节,对 Office 条目读随包运行时事实,不读卡片的 runtimeDep(uv)──────────────
async function settle() {
  for (let i = 0; i < 6; i++) await new Promise((resolve) => setTimeout(resolve, 0))
}
const runtimePills = (host: HTMLElement) => [...host.querySelectorAll("[data-dep]")].map((node) => [node.getAttribute("data-dep"), node.textContent ?? ""])

describe("#1564 AC3 — the detail page's runtime section for a document tool", () => {
  test("no uv on PATH, bundled runtime present ⇒ the bundled runtime is ✓ and uv is never listed", async () => {
    officeRuntimeAnswer = { ok: true }
    const host = mountDetail([], false, wordEntry)
    await settle()
    expect(runtimePills(host)).toEqual([["ok", `${en["codepuppy.ext.officeRuntime"]} ✓`]])
    expect(host.textContent ?? "").not.toContain(en["codepuppy.ext.depMissingTitle"])
    expect([...host.querySelectorAll("code")].map((node) => node.textContent)).not.toContain("brew install uv")
    expect(host.textContent ?? "").not.toContain(en["codepuppy.ext.officeRuntimeMissing"])
  })

  test("bundled runtime missing ⇒ the named reason that says to reinstall Code Puppy", async () => {
    officeRuntimeAnswer = { ok: false, reason: "office-runtime-missing" }
    const host = mountDetail([], false, wordEntry)
    await settle()
    expect(runtimePills(host)).toEqual([["missing", `${en["codepuppy.ext.officeRuntime"]} ✗ ${en["codepuppy.ext.depMissing"]}`]])
    expect(host.textContent ?? "").toContain(en["codepuppy.ext.officeRuntimeMissing"])
    officeRuntimeAnswer = { ok: true }
  })
})
