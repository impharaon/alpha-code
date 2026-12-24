import { createNetworkEgressActivity } from "../../../../ext/host/main/network-egress-activity"
import { createNetworkEgressApproval } from "../../main/network-egress-approval"
// REQ-131 / #1130 —— Settings「工具」节的行为闸(真 Solid 渲染,happy-dom;vite 运行时构建模式,挂生产
// CodePuppySettingsTools —— features/settings 的「工具」节挂的就是它)。判据来自已批设计稿 docs/design/2026-08-25-req131-settings-tool-policy §3/§4:
//   · 四来源分组、服务展开到工具;一个工具一行、一个选择框(#1994 #perm-settings),触发器写生效值,
//     展开后勾在用户 override 上(没有就勾「跟随整类」),选「跟随整类」= 删掉 override;被锁住的行说原因;
//   · 收紧畅通(询问/停用一选即存,不带 digest)、放宽有闸(class/service 启用先弹确认;service/tool
//     启用写入必须携带 inventory 给出的当前 bindingDigest,class 层必须不带);
//   · 写失败回退到权威值 + 行上标红 + 重试;quarantine 整节横幅 + 全部只读 + reset;
//   · 读取失败 fail-closed 文案;没有打开项目时经默认对话目录读写全局。
import { GlobalRegistrator } from "@happy-dom/global-registrator"
import { afterAll, afterEach, beforeEach, describe, expect, mock, test } from "bun:test"
import solidPlugin from "vite-plugin-solid"
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { pathToFileURL } from "node:url"
import { build } from "vite"
import type { createComponent, createSignal } from "solid-js"
import type { render } from "solid-js/web"
import type { CodePuppySettingsTools, ToolsHeader, createToolsView } from "./settings-tools"
import type { SettingsNetworkEgress } from "./settings-network-egress"
import type { SettingsSurfaceApi } from "./settings-authority-client"
import { CODEPUPPY_SETTINGS_DEFAULTS } from "../../shared/settings-adapters"
import { TOOL_POLICY_CHANGED_EVENT } from "../../../../ext/host/shared/tool-policy-wire"
import type {
  ToolPolicyInventoryV1,
  ToolPolicyRecord,
  ToolPolicySelector,
  ToolPolicyWriteResult,
} from "../../../../ext/host/shared/tool-policy-wire"
import { dict as zh } from "../i18n/zh"
import { dict as en } from "../i18n/en"

type TestRuntime = {
  createComponent: typeof createComponent
  createSignal: typeof createSignal
  render: typeof render
  CodePuppySettingsTools: typeof CodePuppySettingsTools
  ToolsHeader: typeof ToolsHeader
  createToolsView: typeof createToolsView
  SettingsNetworkEgress: typeof SettingsNetworkEgress
}

const runtimeDirectory = mkdtempSync(join(tmpdir(), "codepuppy-settings-tools-render-"))
// The bundle entry lives outside the production renderer (ADR-057: no test runtimes there): the 「工具」 section
// exactly as features/settings mounts it, plus the network-egress card.
// Under the package's node_modules/.cache so the entry resolves solid-js like the renderer does.
const entryCache = join(import.meta.dir, "../../../node_modules/.cache")
mkdirSync(entryCache, { recursive: true })
const entryDirectory = mkdtempSync(join(entryCache, "settings-tools-entry-"))
const entry = join(entryDirectory, "runtime.ts")
writeFileSync(entry, [
  `export { createComponent, createSignal } from "solid-js"`,
  `export { render } from "solid-js/web"`,
  `export { CodePuppySettingsTools, ToolsHeader, createToolsView } from ${JSON.stringify(join(import.meta.dir, "settings-tools"))}`,
  `export { SettingsNetworkEgress } from ${JSON.stringify(join(import.meta.dir, "settings-network-egress"))}`,
].join("\n"))
await build({
  configFile: false,
  logLevel: "silent",
  plugins: [solidPlugin()],
  worker: { format: "es" },
  build: {
    emptyOutDir: true,
    outDir: runtimeDirectory,
    lib: {
      entry,
      formats: ["es"],
      fileName: () => "settings-tools-test-runtime.js",
    },
    rollupOptions: { output: { inlineDynamicImports: true } },
  },
})

const disposers: Array<() => void> = []
GlobalRegistrator.register()
const runtime = (await import(pathToFileURL(join(runtimeDirectory, "settings-tools-test-runtime.js")).href)) as TestRuntime

beforeEach(() => {
  document.body.replaceChildren()
  const root = document.createElement("div")
  root.id = "root"
  document.body.append(root)
})

afterEach(async () => {
  disposers
    .splice(0)
    .reverse()
    .forEach((dispose) => dispose())
  await flush()
})

afterAll(async () => {
  await GlobalRegistrator.unregister()
  rmSync(runtimeDirectory, { recursive: true, force: true })
  rmSync(entryDirectory, { recursive: true, force: true })
})

async function flush(times = 4) {
  for (let i = 0; i < times; i += 1) await Promise.resolve()
}

// ── 夹具:手写的 wire 形状(不从 schema 导出期望)──────────────────────────────
const DIGEST_A = `sha256:${"a".repeat(64)}`
const DIGEST_B = `sha256:${"b".repeat(64)}`
const DIRECTORY = "/Users/kai/app/kama-bot-local"

type Tool = ToolPolicyInventoryV1["services"][number]["tools"][number]
type Service = ToolPolicyInventoryV1["services"][number]

function tool(partial: Partial<Tool> & { canonical: string; name: string; source: Tool["identity"]["source"]; origin: string }): Tool {
  const { name, source, origin, ...rest } = partial
  return {
    identity: { source, origin, name },
    technicalId: name,
    authority: { kind: "not-asserted" },
    bindingDigest: DIGEST_A,
    effective: { state: "ask", action: "ask", reason: { kind: "default", class: "third-party-mcp" } },
    newlyDiscovered: false,
    ...rest,
  }
}

function inventory(overrides: Partial<ToolPolicyInventoryV1> = {}): ToolPolicyInventoryV1 {
  const services: Service[] = [
    {
      source: "builtin",
      origin: "",
      class: "builtin",
      authority: { kind: "not-asserted" },
      bindingDigest: DIGEST_A,
      tools: [
        tool({
          canonical: "builtin::read",
          name: "read",
          source: "builtin",
          origin: "",
          effective: { state: "enabled", action: "allow", reason: { kind: "default", class: "builtin" } },
        }),
        tool({
          canonical: "builtin::bash",
          name: "bash",
          source: "builtin",
          origin: "",
          effective: { state: "ask", action: "ask", reason: { kind: "user", level: "tool" } },
          record: { selector: { level: "tool", canonical: "builtin::bash" }, state: "ask" },
        }),
      ],
    },
    {
      source: "mcp",
      origin: "alpha-cloud",
      class: "codepuppy-cloud",
      authority: { kind: "codepuppy-cloud", bindingId: "cloud-1", evidenceDigest: DIGEST_A },
      bindingDigest: DIGEST_A,
      tools: [
        tool({
          canonical: "mcp:alpha-cloud:websearch",
          name: "websearch",
          source: "mcp",
          origin: "alpha-cloud",
          authority: { kind: "codepuppy-cloud", bindingId: "cloud-1", evidenceDigest: DIGEST_A },
          billing: { class: "metered", evidenceId: "ev-1" },
          effective: { state: "ask", action: "ask", reason: { kind: "default", class: "codepuppy-cloud" } },
        }),
        tool({
          canonical: "mcp:alpha-cloud:docgen",
          name: "docgen",
          source: "mcp",
          origin: "alpha-cloud",
          authority: { kind: "codepuppy-cloud", bindingId: "cloud-1", evidenceDigest: DIGEST_A },
          effective: { state: "disabled", action: "deny", reason: { kind: "cap-entitlement", verdict: "missing" } },
        }),
      ],
    },
    {
      source: "mcp",
      origin: "context7",
      class: "third-party-mcp",
      authority: { kind: "not-asserted" },
      bindingDigest: DIGEST_B,
      tools: [
        tool({
          canonical: "mcp:context7:resolve-library-id",
          name: "resolve-library-id",
          source: "mcp",
          origin: "context7",
          bindingDigest: DIGEST_B,
          newlyDiscovered: true,
        }),
        tool({
          canonical: "mcp:context7:get-library-docs",
          name: "get-library-docs",
          source: "mcp",
          origin: "context7",
          bindingDigest: DIGEST_B,
          effective: { state: "enabled", action: "allow", reason: { kind: "user", level: "tool" } },
          record: {
            selector: { level: "tool", canonical: "mcp:context7:get-library-docs" },
            state: "enabled",
            bindingDigest: DIGEST_B,
          },
        }),
      ],
    },
    {
      source: "plugin",
      origin: "team-scripts",
      class: "plugin",
      authority: { kind: "not-asserted" },
      bindingDigest: DIGEST_A,
      tools: [
        tool({
          canonical: "plugin:team-scripts:deploy",
          name: "deploy",
          source: "plugin",
          origin: "team-scripts",
          effective: { state: "disabled", action: "deny", reason: { kind: "cap-managed" } },
        }),
      ],
    },
  ]
  return {
    version: 1,
    partition: { account: "anonymous", workspace: "prj_1" },
    user: { status: "ok" },
    managed: { status: "ok" },
    classRecords: [],
    services,
    invalid: { count: 0, entries: [] },
    ...overrides,
  }
}

function api(overrides: Partial<SettingsSurfaceApi["toolPolicy"]> = {}, inv: ToolPolicyInventoryV1 = inventory()) {
  const toolPolicy = {
    inventory: overrides.inventory ?? mock(async () => ({ ok: true, inventory: structuredClone(inv), capabilities: [] }) as const),
    setRecord: overrides.setRecord ?? mock(async (): Promise<ToolPolicyWriteResult> => ({ ok: true })),
    removeRecord: overrides.removeRecord ?? mock(async (): Promise<ToolPolicyWriteResult> => ({ ok: true })),
    reset: overrides.reset ?? mock(async () => ({ ok: true, backup: "/x/policy.json.quarantined-1" }) as const),
  }
  return {
    settings: {
      read: mock(async () => ({ ok: true, value: structuredClone(CODEPUPPY_SETTINGS_DEFAULTS), revision: "s1:initial" }) as const),
      validate: mock(async () => ({ ok: true }) as const),
      write: mock(async (input: { value: typeof CODEPUPPY_SETTINGS_DEFAULTS }) => ({ ok: true, changed: true, value: input.value, revision: "s1:saved" }) as const),
    },
    extensionStorage: {
      snapshot: mock(async () => ({ state: "not-run", result: null }) as const),
      inspect: mock(async () => ({ code: "ok", blobsTotal: 0, sweepableCount: 0, sweptCount: 0, keptByGrace: 0, warningCount: 0 }) as const),
      collect: mock(async () => ({ code: "ok", blobsTotal: 0, sweepableCount: 0, sweptCount: 0, keptByGrace: 0, warningCount: 0 }) as const),
    },
    toolPolicy,
  } satisfies SettingsSurfaceApi
}

function mount(surfaceApi: SettingsSurfaceApi, directory: string | null = DIRECTORY, scoped = false) {
  const host = document.createElement("div")
  document.getElementById("root")!.append(host)
  // 设置页里(scoped)页头的范围切换与搜索由设置页画,与清单共用一个 ToolsView;这里照样一起挂。
  const view = runtime.createToolsView()
  disposers.push(
    runtime.render(
      () => [
        scoped ? runtime.createComponent(runtime.ToolsHeader, { view, directory: directory ?? undefined }) : null,
        runtime.createComponent(runtime.CodePuppySettingsTools, {
          open: true,
          active: true,
          api: surfaceApi.toolPolicy,
          directory: directory ?? undefined,
          scoped,
          view,
        }),
      ],
      host,
    ),
  )
}

async function openTools(surfaceApi: SettingsSurfaceApi, directory: string | null = DIRECTORY, scoped = false) {
  mount(surfaceApi, directory, scoped)
  await flush()
  await flush()
}

const q = <E extends Element = HTMLElement>(selector: string) => document.querySelector<E>(selector)
const row = (canonical: string) => q(`[data-tools-row="${canonical}"]`)!
const service = (id: string) => q(`[data-tools-service="${id}"]`)!
const classRow = (cls: string) => q(`[data-tools-class-row="${cls}"]`)!
const text = (element: Element | null | undefined) => element?.textContent ?? ""
const trigger = (scope: Element) => scope.querySelector<HTMLButtonElement>(".ui-select")!
/** 触发器上写的字 = 生效值。 */
const shown = (scope: Element) => text(trigger(scope).querySelector(".grow")).trim()
/** 打开这一行的选择框,返回它自己的那些选项(经触发器的 aria-controls 找到它的列表)。 */
async function openChoices(scope: Element) {
  const button = trigger(scope)
  button.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true, button: 0, pointerType: "mouse" }))
  await flush()
  const listbox = document.getElementById(button.getAttribute("aria-controls") ?? "")
  if (!listbox) throw new Error("选择框没有打开")
  return [...listbox.querySelectorAll<HTMLElement>("[role='option']")]
}
/** 展开后勾着的那一项 = 用户 override(没有就是「跟随…」);读完按 Esc 收起。 */
async function checked(scope: Element) {
  const options = await openChoices(scope)
  const selected = options.find((option) => option.getAttribute("aria-selected") === "true")
  document.activeElement?.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }))
  await flush()
  return text(selected).trim()
}
async function choose(scope: Element, label: string) {
  const option = (await openChoices(scope)).find((candidate) => text(candidate).trim() === label)
  if (!option) throw new Error(`没有「${label}」这一项`)
  option.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }))
  await flush(8)
}
const zhFill = (key: keyof typeof zh, params: Record<string, string | number>) =>
  Object.entries(params).reduce((value, [name, param]) => value.replaceAll(`{{${name}}}`, String(param)), zh[key])

describe("Alpha Settings 「工具」节", () => {
  test("T1 一个工具一行:可读名 + 一个选择框(写生效值);只有被锁住的行说原因;没有状态点、↺、组说明、页内标题与页脚", async () => {
    const surfaceApi = api()
    await openTools(surfaceApi)

    expect(surfaceApi.toolPolicy.inventory).toHaveBeenCalledWith({ directory: DIRECTORY })
    expect(q("[data-tools-state='ready']")).not.toBeNull()
    for (const cls of ["builtin", "codepuppy-cloud", "third-party-mcp", "plugin"]) {
      expect(q(`[data-tools-class='${cls}']`)).not.toBeNull()
    }
    // 本地工具:可读名;默认启用的行触发器写「启用」,展开勾在「跟随整类(当前:启用)」;用户设成询问的行勾在「询问」。
    expect(text(row("builtin::read").querySelector(".t"))).toBe("读取文件")
    expect(text(row("builtin::bash").querySelector(".t"))).toBe("运行命令")
    expect(shown(row("builtin::read"))).toBe("启用")
    expect(await checked(row("builtin::read"))).toBe("跟随整类（当前：启用）")
    expect(shown(row("builtin::bash"))).toBe("询问")
    expect(await checked(row("builtin::bash"))).toBe("询问")
    // 一行只有一个控件;没有生效小字、状态点、↺。
    expect(row("builtin::read").querySelectorAll(".ui-select")).toHaveLength(1)
    expect(text(row("builtin::read"))).not.toContain("生效")
    expect(q(".codepuppy-tools-eff")).toBeNull()
    expect(q("[data-tools-clear]")).toBeNull()
    expect(text(q("#root"))).not.toContain("↺")
    // 组说明、页内「工具」标题与副标题、页脚说明都没有了。
    expect(text(q("#root"))).not.toContain("整类开关作用于本组全部工具")
    expect(text(q("#root"))).not.toContain("决定各来源的工具能否被模型调用")
    expect(text(q("#root"))).not.toContain("不会改动这里的长期设置")
    expect(q("h2")).toBeNull()
    // 云端:已核验、按次计费;套餐不含的行锁住并说原因。
    expect(text(q("[data-tools-class='codepuppy-cloud'] .sg-title"))).toContain(zh["codepuppy.settings.toolsVerified"])
    expect(text(q("[data-tools-class='codepuppy-cloud'] [data-tools-billing]"))).toBe("按次计费")
    expect(text(row("mcp:alpha-cloud:websearch"))).toContain(zhFill("codepuppy.settings.toolsBilling", { value: "metered" }))
    expect(text(row("mcp:alpha-cloud:docgen"))).toContain(zh["codepuppy.settings.toolsReasonEntitlement"])
    expect(trigger(row("mcp:alpha-cloud:docgen")).disabled).toBe(true)
    // 第三方 MCP:服务行可展开,新发现徽标,tool 层 enabled 记录。
    expect(service("mcp:context7").querySelector("[data-tools-expand]")?.getAttribute("aria-expanded")).toBe("true")
    expect(text(row("mcp:context7:resolve-library-id"))).toContain(zh["codepuppy.settings.toolsNew"])
    expect(shown(row("mcp:context7:get-library-docs"))).toBe("启用")
    expect(await checked(row("mcp:context7:get-library-docs"))).toBe("启用")
    // 插件:管理策略锁定,说原因。
    expect(text(row("plugin:team-scripts:deploy"))).toContain(zh["codepuppy.settings.toolsReasonManaged"])
    // 精确 canonical 只在开发者详情里。
    expect(text(q("details[data-tools-dev]"))).toContain("builtin::read")
  })

  test("#1593 AC5 计费:只有真有计费数据的工具挂徽标;云端一类在组标题上标「按次计费」", async () => {
    await openTools(api())
    const billingPrefix = zh["codepuppy.settings.toolsBilling"].split("{{")[0]!
    expect(text(row("mcp:alpha-cloud:docgen"))).not.toContain(billingPrefix)
    expect(text(row("mcp:context7:resolve-library-id"))).not.toContain(billingPrefix)
    expect(text(service("mcp:context7"))).not.toContain(billingPrefix)
    expect(text(row("mcp:alpha-cloud:websearch"))).toContain(zhFill("codepuppy.settings.toolsBilling", { value: "metered" }))
    expect(q("[data-tools-class='third-party-mcp'] [data-tools-billing]")).toBeNull()
    expect(zh["codepuppy.settings.toolsEffectiveAsk"]).toBe("询问")
    expect(en["codepuppy.settings.toolsEffectiveAsk"]).toBe("Ask")
  })

  // #1578 AC3:引擎把核验成立的随包文档工具分成 class=codepuppy-bundled。设置页单列「Code Puppy 文档工具」一组,
  // 整类 / 服务 / 工具三层各写自己的 selector。删掉 CLASS_ORDER 里的这一类 ⇒ 组不存在,当场红。
  test("#1578 AC3 lists a Code Puppy document tools group settable per group, per service and per tool", async () => {
    const inv = inventory()
    inv.services.push({
      source: "mcp",
      origin: "codepuppy-word",
      class: "codepuppy-bundled",
      authority: { kind: "codepuppy-bundled", bindingId: "mcp:codepuppy-word", evidenceDigest: DIGEST_A },
      bindingDigest: DIGEST_B,
      tools: [
        tool({
          canonical: "mcp:codepuppy-word:read_docx",
          name: "read_docx",
          source: "mcp",
          origin: "codepuppy-word",
          authority: { kind: "codepuppy-bundled", bindingId: "mcp:codepuppy-word", evidenceDigest: DIGEST_A },
          bindingDigest: DIGEST_B,
          effective: { state: "ask", action: "ask", reason: { kind: "default", class: "codepuppy-bundled" } },
        }),
      ],
    })
    const surfaceApi = api({}, inv)
    await openTools(surfaceApi)

    const group = q("[data-tools-class='codepuppy-bundled']")!
    expect(text(group.querySelector("h3")).startsWith("Code Puppy 文档工具")).toBe(true)
    expect(shown(row("mcp:codepuppy-word:read_docx"))).toBe("询问")
    // 文档工具不是云端:不挂「已核验」。
    expect(text(group)).not.toContain(zh["codepuppy.settings.toolsVerified"])

    await choose(classRow("codepuppy-bundled"), "停用")
    expect(surfaceApi.toolPolicy.setRecord).toHaveBeenLastCalledWith({
      directory: DIRECTORY,
      record: { selector: { level: "class", class: "codepuppy-bundled" }, state: "disabled" },
    })
    // 每次写完重读 inventory、整组重渲染:重新取节点。
    await choose(service("mcp:codepuppy-word"), "询问")
    expect(surfaceApi.toolPolicy.setRecord).toHaveBeenLastCalledWith({
      directory: DIRECTORY,
      record: { selector: { level: "service", source: "mcp", origin: "codepuppy-word" }, state: "ask" },
    })
    await choose(row("mcp:codepuppy-word:read_docx"), "启用")
    expect(surfaceApi.toolPolicy.setRecord).toHaveBeenLastCalledWith({
      directory: DIRECTORY,
      record: { selector: { level: "tool", canonical: "mcp:codepuppy-word:read_docx" }, state: "enabled", bindingDigest: DIGEST_B },
    })
  })

  test("T2 tightening writes immediately without a digest, then re-reads the inventory", async () => {
    const calls: ToolPolicyRecord[] = []
    let current = inventory()
    const surfaceApi = api({
      inventory: mock(async () => ({ ok: true, inventory: structuredClone(current), capabilities: [] }) as const),
      setRecord: mock(async (input: { directory: string; record: ToolPolicyRecord }) => {
        calls.push(input.record)
        current = inventory()
        const read = current.services[0]!.tools[0]!
        read.effective = { state: "disabled", action: "deny", reason: { kind: "user", level: "tool" } }
        read.record = { selector: { level: "tool", canonical: "builtin::read" }, state: "disabled" }
        return { ok: true } as const
      }),
    })
    await openTools(surfaceApi)

    await choose(row("builtin::read"), "停用")

    expect(calls).toEqual([{ selector: { level: "tool", canonical: "builtin::read" }, state: "disabled" }])
    expect(surfaceApi.toolPolicy.setRecord).toHaveBeenCalledWith({
      directory: DIRECTORY,
      record: { selector: { level: "tool", canonical: "builtin::read" }, state: "disabled" },
    })
    expect(surfaceApi.toolPolicy.inventory).toHaveBeenCalledTimes(2)
    expect(shown(row("builtin::read"))).toBe("停用")
    expect(await checked(row("builtin::read"))).toBe("停用")
    expect(text(q("[data-tools-live]"))).toContain(zh["codepuppy.settings.toolsSaved"])
  })

  test("T3 broad enable is gated: service-level Enable asks first, then writes with the service's current digest", async () => {
    const surfaceApi = api()
    await openTools(surfaceApi)

    await choose(service("mcp:context7"), "启用")
    expect(surfaceApi.toolPolicy.setRecord).not.toHaveBeenCalled()
    const confirm = q("[role='alertdialog'][data-tools-confirm]")!
    expect(text(confirm)).toContain(zh["codepuppy.settings.toolsConfirmServiceTitle"])

    confirm.querySelector<HTMLButtonElement>("[data-tools-cancel]")!.click()
    await flush()
    expect(q("[data-tools-confirm]")).toBeNull()
    expect(surfaceApi.toolPolicy.setRecord).not.toHaveBeenCalled()

    await choose(service("mcp:context7"), "启用")
    q("[data-tools-confirm] [data-tools-confirm-accept]")!.click()
    await flush(8)
    expect(surfaceApi.toolPolicy.setRecord).toHaveBeenCalledWith({
      directory: DIRECTORY,
      record: { selector: { level: "service", source: "mcp", origin: "context7" }, state: "enabled", bindingDigest: DIGEST_B },
    })
  })

  test("T4 class-level Enable asks first and writes WITHOUT a digest; tool-level Enable writes at once WITH the tool's digest", async () => {
    const surfaceApi = api()
    await openTools(surfaceApi)

    expect(shown(classRow("third-party-mcp"))).toBe("询问")
    expect(await checked(classRow("third-party-mcp"))).toBe("默认（当前：询问）")
    await choose(classRow("third-party-mcp"), "启用")
    expect(text(q("[data-tools-confirm]"))).toContain(zh["codepuppy.settings.toolsConfirmClassTitle"])
    q("[data-tools-confirm] [data-tools-confirm-accept]")!.click()
    await flush(8)
    expect(surfaceApi.toolPolicy.setRecord).toHaveBeenCalledWith({
      directory: DIRECTORY,
      record: { selector: { level: "class", class: "third-party-mcp" }, state: "enabled" },
    })

    await choose(row("mcp:context7:resolve-library-id"), "启用")
    expect(q("[data-tools-confirm]")).toBeNull()
    expect(surfaceApi.toolPolicy.setRecord).toHaveBeenLastCalledWith({
      directory: DIRECTORY,
      record: {
        selector: { level: "tool", canonical: "mcp:context7:resolve-library-id" },
        state: "enabled",
        bindingDigest: DIGEST_B,
      },
    })
  })

  test("T5 a failed write keeps the authoritative value, marks the row, and retries the same record", async () => {
    const setRecord = mock()
    setRecord.mockImplementationOnce(async () => ({ ok: false, code: "write-failed" }) as const)
    setRecord.mockImplementation(async () => ({ ok: true }) as const)
    const surfaceApi = api({ setRecord: setRecord as SettingsSurfaceApi["toolPolicy"]["setRecord"] })
    await openTools(surfaceApi)

    await choose(row("builtin::read"), "询问")
    expect(setRecord).toHaveBeenCalledTimes(1)
    // 权威值:inventory 没变 ⇒ 触发器仍写「启用」,仍勾在「跟随整类」。
    expect(shown(row("builtin::read"))).toBe("启用")
    expect(row("builtin::read").querySelector(".sr-row")!.classList.contains("is-error")).toBe(true)
    expect(text(row("builtin::read"))).toContain(zh["codepuppy.settings.toolsSaveFailed"])

    const retry = [...row("builtin::read").querySelectorAll<HTMLButtonElement>("button")].find((button) => text(button).includes("重试"))!
    retry.click()
    await flush(8)
    expect(setRecord).toHaveBeenCalledTimes(2)
    expect(setRecord.mock.calls[1]![0]).toEqual(setRecord.mock.calls[0]![0])
    expect(row("builtin::read").querySelector(".sr-row.is-error")).toBeNull()
  })

  test("T6 quarantine: section alert takes focus, every control is read-only, reset backs up then re-reads", async () => {
    let current = inventory({ user: { status: "quarantined", reason: "bad json" } })
    for (const entry of current.services)
      for (const item of entry.tools)
        item.effective = { state: "disabled", action: "deny", reason: { kind: "quarantine", detail: "bad json" } }
    const surfaceApi = api({
      inventory: mock(async () => ({ ok: true, inventory: structuredClone(current), capabilities: [] }) as const),
      reset: mock(async () => {
        current = inventory()
        return { ok: true, backup: "/x/policy.json.quarantined-1" } as const
      }),
    })
    await openTools(surfaceApi)

    const banner = q("[data-tools-banner='quarantine']")!
    expect(banner.getAttribute("role")).toBe("alert")
    expect(text(banner)).toContain(zh["codepuppy.settings.toolsQuarantineTitle"])
    expect(text(banner)).toContain(zh["codepuppy.settings.toolsResetNote"])
    expect(document.activeElement).toBe(banner)
    expect(text(row("builtin::read"))).toContain(zh["codepuppy.settings.toolsReasonQuarantine"])
    const selects = [...document.querySelectorAll<HTMLButtonElement>("[data-tools-state='ready'] .ui-select")]
    expect(selects.length).toBeGreaterThan(0)
    expect(selects.every((button) => button.disabled)).toBe(true)
    // 整节只读靠 inert(整棵子树不可聚焦、不宣告),不是 aria-hidden(藏起来却仍可 Tab 到展开钮 / summary)。
    const dimmed = q(".codepuppy-tools-dim")!
    expect(dimmed.hasAttribute("inert")).toBe(true)
    expect(dimmed.getAttribute("aria-hidden")).toBeNull()
    expect(dimmed.contains(q("[data-tools-expand]"))).toBe(true)

    banner.querySelector<HTMLButtonElement>("[data-tools-reset]")!.click()
    await flush(8)
    expect(surfaceApi.toolPolicy.reset).toHaveBeenCalledWith({ directory: DIRECTORY })
    expect(surfaceApi.toolPolicy.inventory).toHaveBeenCalledTimes(2)
    expect(q("[data-tools-banner='quarantine']")).toBeNull()
    expect(trigger(row("builtin::read")).disabled).toBe(false)
  })

  test("T7 read failure is fail-closed copy with retry", async () => {
    const inventoryMock = mock()
    inventoryMock.mockImplementationOnce(async () => ({ ok: false, code: "request-failed" }) as const)
    inventoryMock.mockImplementation(async () => ({ ok: true, inventory: inventory(), capabilities: [] }) as const)
    const surfaceApi = api({ inventory: inventoryMock as SettingsSurfaceApi["toolPolicy"]["inventory"] })
    await openTools(surfaceApi)

    expect(q("[data-tools-state='failed']")).not.toBeNull()
    expect(text(q("#root"))).toContain(zh["codepuppy.settings.toolsLoadFailedDetail"])
    expect(q("[data-tools-row]")).toBeNull()
    q("[data-tools-state='failed'] [data-tools-retry]")!.click()
    await flush(8)
    expect(inventoryMock).toHaveBeenCalledTimes(2)
    expect(q("[data-tools-state='ready']")).not.toBeNull()
  })

  // UX-04:从首页(没有打开项目)进「工具与网络」以前停在「先打开一个项目」,全局也改不了、已允许的文件夹与命令也看不到。
  // 现在经默认对话目录把请求路由到引擎,读写用户全局分区。
  test("T7b 没有打开项目:照样读写全局,已允许的文件夹与命令照常列出", async () => {
    const previous = Object.getOwnPropertyDescriptor(window, "api")
    Object.defineProperty(window, "api", { configurable: true, value: { workspaceDefaultDir: async () => "/Users/kai/Code Puppy" } })
    try {
      const surfaceApi = api()
      await openTools(surfaceApi, null, true)
      await flush(8)
      expect(surfaceApi.toolPolicy.inventory).toHaveBeenCalledWith({ directory: "/Users/kai/Code Puppy", scope: { kind: "user" } })
      expect(q("[data-tools-state='ready']")).not.toBeNull()
      expect(q("[data-tools-capabilities]")).not.toBeNull()
      expect(text(q("#root"))).not.toContain("先打开一个项目")
      // 没有项目就没有「全局 | 项目」切换,只有全局一档。
      expect(q("[aria-label='" + zh["codepuppy.settings.scopeLabel"] + "']")).toBeNull()
      await choose(row("builtin::read"), "停用")
      expect(surfaceApi.toolPolicy.setRecord).toHaveBeenCalledWith({
        directory: "/Users/kai/Code Puppy",
        scope: { kind: "user" },
        record: { selector: { level: "tool", canonical: "builtin::read" }, state: "disabled" },
      })
    } finally {
      if (previous) Object.defineProperty(window, "api", previous)
      else Reflect.deleteProperty(window, "api")
    }
  })

  test("T8 binding change: the row says why, offers Enable again (CURRENT digest), and 跟随上级 removes the stale record", async () => {
    const inv = inventory()
    const docs = inv.services[2]!.tools[1]!
    docs.effective = { state: "ask", action: "ask", reason: { kind: "binding-changed", level: "tool" } }
    docs.bindingDigest = DIGEST_A
    docs.record = { selector: { level: "tool", canonical: docs.canonical }, state: "enabled", bindingDigest: DIGEST_B }
    const surfaceApi = api({}, inv)
    await openTools(surfaceApi)

    const target = row("mcp:context7:get-library-docs")
    expect(text(target)).toContain(zh["codepuppy.settings.toolsReasonBindingChanged"])
    target.querySelector<HTMLButtonElement>("[data-tools-reenable]")!.click()
    await flush(8)
    expect(surfaceApi.toolPolicy.setRecord).toHaveBeenCalledWith({
      directory: DIRECTORY,
      record: { selector: { level: "tool", canonical: "mcp:context7:get-library-docs" }, state: "enabled", bindingDigest: DIGEST_A },
    })

    // 写成功 ⇒ 重读 inventory ⇒ 行重新渲染;按权威值重新取行。工具在服务下面,「跟随」写的是那个服务。
    await choose(row("mcp:context7:get-library-docs"), "跟随 context7（当前：询问）")
    const selector: ToolPolicySelector = { level: "tool", canonical: "mcp:context7:get-library-docs" }
    expect(surfaceApi.toolPolicy.removeRecord).toHaveBeenCalledWith({ directory: DIRECTORY, selector })
  })

  // owner:「不要那个撤销的icon」。撤销 override 就是在同一个选择框里选「跟随整类」。
  test("T9 选「跟随整类」删掉这一层的设置;本来就跟随时不写;没有可核验指纹时「启用」不可选", async () => {
    const inv = inventory()
    inv.services[0]!.tools.push(
      tool({ canonical: "builtin::webfetch", name: "webfetch", source: "builtin", origin: "", bindingDigest: undefined, effective: { state: "ask", action: "ask", reason: { kind: "user", level: "class" } } }),
    )
    const surfaceApi = api({}, inv)
    await openTools(surfaceApi)

    await choose(row("builtin::bash"), "跟随整类（当前：启用）")
    expect(surfaceApi.toolPolicy.removeRecord).toHaveBeenCalledWith({ directory: DIRECTORY, selector: { level: "tool", canonical: "builtin::bash" } })

    await choose(row("builtin::read"), "跟随整类（当前：启用）")
    expect(surfaceApi.toolPolicy.removeRecord).toHaveBeenCalledTimes(1)
    expect(surfaceApi.toolPolicy.setRecord).not.toHaveBeenCalled()

    expect(text(row("builtin::webfetch").querySelector(".t"))).toBe("读取网页")
    const enable = (await openChoices(row("builtin::webfetch"))).find((option) => text(option).trim() === "启用")!
    expect(enable.getAttribute("aria-disabled")).toBe("true")
  })

  test("T10 a 409 on write re-reads the inventory so the quarantine banner and its reset button appear", async () => {
    let current = inventory()
    const setRecord = mock(async (): Promise<ToolPolicyWriteResult> => {
      // 文档在我们读完清单之后损坏:引擎拒写 409,此刻的权威 inventory 已是 quarantined。
      current = inventory({ user: { status: "quarantined", reason: "bad json" } })
      return { ok: false, code: "quarantined" }
    })
    const surfaceApi = api({
      inventory: mock(async () => ({ ok: true, inventory: structuredClone(current), capabilities: [] }) as const),
      setRecord,
    })
    await openTools(surfaceApi)
    expect(q("[data-tools-banner='quarantine']")).toBeNull()

    await choose(row("builtin::read"), "询问")
    expect(setRecord).toHaveBeenCalledTimes(1)
    expect(surfaceApi.toolPolicy.inventory).toHaveBeenCalledTimes(2)
    // 横幅与「重置」真的出现了 —— 「先在上方重置」这句提示才有落点,重试不再是 409 死胡同。
    const banner = q("[data-tools-banner='quarantine']")!
    expect(banner.querySelector("[data-tools-reset]")).not.toBeNull()
    expect(text(row("builtin::read"))).toContain(zh["codepuppy.settings.toolsSaveFailedQuarantined"])
  })
})


// ═══ #1994(DESIGN §4.5.1,orchestrator ruling r1):设置「工具与网络」—— 全局 / 当前项目,与「已允许的文件夹与命令」 ═══
describe("#1994 工具与网络:作用域切换、搜索与已允许的文件夹与命令", () => {
  const PROJECT_SCOPE = { kind: "project", projectID: "prj_1", workspaceKey: "prj_1" } as const
  const USER_SCOPE = { kind: "user", workspaceKey: "user-global" } as const
  const scopedApi = (capabilities: unknown[], inv = inventory()) => {
    const inventoryMock = mock(async (input: { directory: string; scope?: { kind: "user" } }) =>
      ({ ok: true, inventory: { ...structuredClone(inv), partition: { account: "anonymous", workspace: input.scope?.kind === "user" ? "user-global" : "prj_1" } }, capabilities }) as const)
    return { surfaceApi: api({ inventory: inventoryMock as unknown as SettingsSurfaceApi["toolPolicy"]["inventory"] }), inventoryMock }
  }
  const capabilityRows = () =>
    [...document.querySelectorAll<HTMLElement>("[data-tools-capabilities] tbody tr")].map((tr) => [...tr.querySelectorAll("td")].slice(0, 3).map((td) => td.textContent?.trim()))
  const search = async (value: string) => {
    const input = q<HTMLInputElement>("input[type='search']")!
    input.value = value
    input.dispatchEvent(new InputEvent("input", { bubbles: true }))
    await flush()
  }

  test("git 项目里页头有「全局 / 当前项目」切换;切到全局后读写都带 scope user", async () => {
    const { surfaceApi, inventoryMock } = scopedApi([])
    await openTools(surfaceApi, DIRECTORY, true)
    const segment = q("[aria-label='" + zh["codepuppy.settings.scopeLabel"] + "']")!
    expect([...segment.querySelectorAll("button")].map((button) => button.textContent)).toEqual(["全局", "kama-bot-local"])
    expect(inventoryMock.mock.calls.map(([input]) => input.scope)).toEqual([undefined])

    ;[...segment.querySelectorAll<HTMLButtonElement>("button")].find((button) => button.textContent === "全局")!.click()
    await flush()
    await flush()
    expect(inventoryMock.mock.calls.map(([input]) => input.scope)).toEqual([undefined, { kind: "user" }])
    await choose(row("builtin::read"), "停用")
    expect((surfaceApi.toolPolicy.setRecord as ReturnType<typeof mock>).mock.calls.map(([input]) => (input as { scope?: unknown }).scope)).toEqual([{ kind: "user" }])
  })

  test("不在 git 项目里(分区就是全局):没有切换,只有一档", async () => {
    const inventoryMock = mock(async () => ({ ok: true, inventory: { ...inventory(), partition: { account: "anonymous", workspace: "user-global" } }, capabilities: [] }) as const)
    await openTools(api({ inventory: inventoryMock as unknown as SettingsSurfaceApi["toolPolicy"]["inventory"] }), DIRECTORY, true)
    expect(q("[aria-label='" + zh["codepuppy.settings.scopeLabel"] + "']")).toBeNull()
    expect(q("[data-tools-capabilities]")).not.toBeNull()
  })

  test("扩展详情里的嵌入(不带 scoped)没有切换,也没有能力规则表", async () => {
    await openTools(scopedApi([]).surfaceApi)
    expect(q("[aria-label='" + zh["codepuppy.settings.scopeLabel"] + "']")).toBeNull()
    expect(q("[data-tools-capabilities]")).toBeNull()
  })

  test("搜索:按可读名、原名与服务名筛;没有命中的组整组不显示;都没命中时说一句", async () => {
    await openTools(scopedApi([]).surfaceApi, DIRECTORY, true)
    await search("命令")
    expect([...document.querySelectorAll("[data-tools-row]")].map((element) => element.getAttribute("data-tools-row"))).toEqual(["builtin::bash"])
    expect(q("[data-tools-class='third-party-mcp']")).toBeNull()
    await search("context7")
    expect([...document.querySelectorAll("[data-tools-row]")].map((element) => element.getAttribute("data-tools-row"))).toEqual([
      "mcp:context7:resolve-library-id",
      "mcp:context7:get-library-docs",
    ])
    await search("不存在的工具")
    expect(q("[data-tools-row]")).toBeNull()
    expect(text(q("[data-tools-none]"))).toBe("没有找到「不存在的工具」相关的工具")
    await search("")
    expect(q("[data-tools-row='builtin::read']")).not.toBeNull()
  })

  // I-26(#2018 B3):引擎与 Code Puppy 自带、以前只显示内部名的工具写中文名;第三方插件与连接器里同名的工具照原名显示。
  // 反向验证:去掉 settings-tools.tsx 的 INTERNAL_TOOL_TITLES 查找 ⇒ 前四行回到 session_rename / worktree_list / execute / cloud_web_search,转红。
  test("引擎与 Code Puppy 自带工具写中文名,按中文名与原名都搜得到;第三方同名工具照原名", async () => {
    const services: Service[] = [
      {
        source: "builtin",
        origin: "",
        class: "builtin",
        authority: { kind: "not-asserted" },
        bindingDigest: DIGEST_A,
        tools: ["session_rename", "worktree_list", "execute"].map((name) =>
          tool({ canonical: `builtin::${name}`, name, source: "builtin", origin: "", effective: { state: "enabled", action: "allow", reason: { kind: "default", class: "builtin" } } }),
        ),
      },
      {
        source: "plugin",
        origin: "codepuppy-cloud",
        class: "codepuppy-cloud",
        authority: { kind: "codepuppy-cloud", bindingId: "native:codepuppy-cloud", evidenceDigest: DIGEST_A },
        bindingDigest: DIGEST_A,
        tools: [
          tool({
            canonical: "plugin:codepuppy-cloud:cloud_web_search",
            name: "cloud_web_search",
            source: "plugin",
            origin: "codepuppy-cloud",
            authority: { kind: "codepuppy-cloud", bindingId: "native:codepuppy-cloud", evidenceDigest: DIGEST_A },
          }),
        ],
      },
      {
        source: "plugin",
        origin: "team-scripts",
        class: "plugin",
        authority: { kind: "not-asserted" },
        bindingDigest: DIGEST_A,
        tools: [tool({ canonical: "plugin:team-scripts:schedule_create", name: "schedule_create", source: "plugin", origin: "team-scripts" })],
      },
      {
        source: "mcp",
        origin: "context7",
        class: "third-party-mcp",
        authority: { kind: "not-asserted" },
        bindingDigest: DIGEST_B,
        tools: [tool({ canonical: "mcp:context7:execute", name: "execute", source: "mcp", origin: "context7", bindingDigest: DIGEST_B })],
      },
    ]
    await openTools(api({}, inventory({ services })), DIRECTORY, true)
    const title = (canonical: string) => text(row(canonical).querySelector(".t")).trim()
    expect(title("builtin::session_rename")).toBe("重命名对话")
    expect(title("builtin::worktree_list")).toBe("列出工作树")
    expect(title("builtin::execute")).toBe("代码模式")
    expect(title("plugin:codepuppy-cloud:cloud_web_search")).toBe("云端搜索网页")
    expect(title("plugin:team-scripts:schedule_create")).toBe("schedule_create")
    expect(title("mcp:context7:execute")).toBe("execute")
    const rows = () => [...document.querySelectorAll("[data-tools-row]")].map((element) => element.getAttribute("data-tools-row"))
    await search("工作树")
    expect(rows()).toEqual(["builtin::worktree_list"])
    await search("session_rename")
    expect(rows()).toEqual(["builtin::session_rename"])
  })

  test("已允许的文件夹与命令:类型、内容(不露通配与原始动作名)、范围;移除写回同一作用域的同一条规则", async () => {
    const { surfaceApi } = scopedApi([
      { scope: PROJECT_SCOPE, rules: [{ action: "bash", resource: "pnpm test *", effect: "allow", at: "2026-12-05T08:00:00.000Z" }] },
      {
        scope: USER_SCOPE,
        rules: [
          { action: "external_directory", resource: "/Users/kai/Desktop/market-data/*", effect: "allow", at: "2026-12-07T10:42:00.000Z" },
          { action: "edit", resource: "*", effect: "allow", at: "2026-12-01T09:00:00.000Z" },
        ],
      },
    ])
    await openTools(surfaceApi, DIRECTORY, true)
    expect(capabilityRows()).toEqual(
      expect.arrayContaining([
        ["命令", "pnpm test", "kama-bot-local"],
        ["文件夹", "/Users/kai/Desktop/market-data", "全局"],
        ["能力", "改文件", "全局"],
      ]),
    )
    expect(text(q("[data-tools-capabilities]"))).not.toContain("*")
    expect(text(q("[data-tools-capabilities]"))).not.toContain("external_directory")

    q<HTMLButtonElement>('[data-capability-rule="/Users/kai/Desktop/market-data"]')!.click()
    await flush()
    expect((surfaceApi.toolPolicy.removeRecord as ReturnType<typeof mock>).mock.calls).toEqual([
      [{ capabilityScope: USER_SCOPE, rule: { action: "external_directory", resource: "/Users/kai/Desktop/market-data/*", effect: "allow" } }],
    ])
  })

  // 审计 #4:设置页开着时在审批卡上点「始终允许」,表马上重读;设置页自己写入也发通知(给别的设置面),但自己不重复读。
  test("审批卡保存后设置页马上重读;自己写入发出的通知不让自己再读一遍", async () => {
    const { surfaceApi, inventoryMock } = scopedApi([])
    const changed: unknown[] = []
    const listen = (event: Event) => void changed.push((event as CustomEvent).detail)
    window.addEventListener(TOOL_POLICY_CHANGED_EVENT, listen)
    try {
      await openTools(surfaceApi, DIRECTORY, true)
      expect(inventoryMock.mock.calls.length).toBe(1)
      window.dispatchEvent(new CustomEvent(TOOL_POLICY_CHANGED_EVENT, { detail: { origin: "approval" } }))
      await flush()
      expect(inventoryMock.mock.calls.length).toBe(2)
      await choose(row("builtin::read"), "停用")
      // 写入成功:自己重读一次(3),发出的通知不再触发第四次。
      expect(inventoryMock.mock.calls.length).toBe(3)
      expect(changed.filter((detail) => (detail as { origin: string }).origin !== "approval").length).toBe(1)
    } finally {
      window.removeEventListener(TOOL_POLICY_CHANGED_EVENT, listen)
    }
  })

  test("能力规则文件读不出来:表上方明说读不出来,不当成空", async () => {
    const { surfaceApi } = scopedApi([{ scope: PROJECT_SCOPE, rules: [], unreadable: true }])
    await openTools(surfaceApi, DIRECTORY, true)
    expect(text(q("[data-tools-state='capabilities-unreadable']"))).toContain(zh["codepuppy.settings.capabilitiesUnreadable"])
    expect(typeof (en as Record<string, string>)["codepuppy.settings.capabilitiesUnreadable"]).toBe("string")
  })
})

test("撤销站点后下一条连接重新询问，当前 main 无需重启；不可用能力隐藏清单", async () => {
  const activity = createNetworkEgressActivity()
  activity.attach(1, () => {}, { session: async () => ({}), shell: async () => true })
  const service = createNetworkEgressApproval({ available: true, activity,
    store: { read: () => ({ ok: true, absent: false, sites: [{ site: { kind: "domain", value: "example.com" }, at: "2026-11-26T00:00:00.000Z" }] }), write: () => {} }, log: () => {},
  })
  const previous = Object.getOwnPropertyDescriptor(window, "api")
  Object.defineProperty(window, "api", { configurable: true, value: { networkEgress: service.api } })
  try {
    const host = document.createElement("div")
    document.getElementById("root")!.append(host)
    disposers.push(runtime.render(() => runtime.createComponent(runtime.SettingsNetworkEgress, { api: window.api.networkEgress }), host))
    await flush(12)
    expect(service.authorized("a.example.com", 443)).toBe(true)
    const row = document.querySelector<HTMLElement>('[data-network-egress-site="example.com"]')!
    expect(row.closest("tr")!.textContent).toContain("含子域")
    row.querySelector<HTMLButtonElement>("button")!.click()
    await flush(16)
    expect(service.authorized("a.example.com", 443)).toBe(false)
    expect(document.querySelector('[data-network-egress-site="example.com"]')).toBeNull()
    const controller = new AbortController()
    const waiting = service.request("a.example.com", 443, controller.signal)
    controller.abort()
    expect(await waiting).toBe("approval-unavailable")
    host.remove()
    const hidden = document.createElement("div")
    document.getElementById("root")!.append(hidden)
    disposers.push(runtime.render(() => runtime.createComponent(runtime.SettingsNetworkEgress, { api: { ...service.api, settings: async () => ({ ok: true, value: { available: false } }) } }), hidden))
    await flush(12)
    expect(document.querySelector("[data-network-egress-settings]")).toBeNull()
  } finally {
    service.close()
    if (previous) Object.defineProperty(window, "api", previous)
    else Reflect.deleteProperty(window, "api")
  }
})
