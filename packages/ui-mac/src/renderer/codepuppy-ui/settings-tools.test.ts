import { createNetworkEgressActivity } from "../../main/network-egress-activity"
import { createNetworkEgressApproval } from "../../main/network-egress-approval"
// REQ-131 / #1130 —— Settings「工具」节的行为闸(真 Solid 渲染,happy-dom;vite 运行时构建模式,挂生产
// CodePuppySettingsTools —— features/settings 的「工具」节挂的就是它)。判据来自已批设计稿 docs/design/2026-08-25-req131-settings-tool-policy §3/§4:
//   · 四来源分组、服务展开到工具、每行「生效:状态 · 原因」用 9 型 reason 逐型文案;
//   · 收紧畅通(询问/停用一点即存,不带 digest)、放宽有闸(class/service 启用先弹确认;service/tool
//     启用写入必须携带 inventory 给出的当前 bindingDigest,class 层必须不带);
//   · 三态控件 = 用户 override(无记录 = 无选中),徽标 = resolver 终值,二者可不一致;
//   · 写失败回退到权威值 + role=alert + 重试;quarantine 整节横幅 + 全部只读 + reset;
//   · 读取失败 fail-closed 文案;没有项目目录时不向引擎发请求。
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
import type { CodePuppySettingsTools } from "./settings-tools"
import type { SettingsNetworkEgress } from "./settings-network-egress"
import type { SettingsSurfaceApi } from "./settings-authority-client"
import { CODEPUPPY_SETTINGS_DEFAULTS } from "../../shared/settings-adapters"
import { TOOL_POLICY_CHANGED_EVENT } from "../../shared/tool-policy-wire"
import type {
  ToolPolicyInventoryV1,
  ToolPolicyRecord,
  ToolPolicySelector,
  ToolPolicyWriteResult,
} from "../../shared/tool-policy-wire"
import { dict as zh } from "../i18n/zh"
import { dict as en } from "../i18n/en"

type TestRuntime = {
  createComponent: typeof createComponent
  createSignal: typeof createSignal
  render: typeof render
  CodePuppySettingsTools: typeof CodePuppySettingsTools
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
  `export { CodePuppySettingsTools } from ${JSON.stringify(join(import.meta.dir, "settings-tools"))}`,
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
  disposers.push(
    runtime.render(
      () =>
        runtime.createComponent(runtime.CodePuppySettingsTools, {
          open: true,
          active: true,
          api: surfaceApi.toolPolicy,
          directory: directory ?? undefined,
          scoped,
        }),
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
const radio = (scope: Element, state: "enabled" | "ask" | "disabled") =>
  scope.querySelector<HTMLButtonElement>(`[data-tools-radio="${state}"]`)!
const text = (element: Element | null | undefined) => element?.textContent ?? ""
const zhFill = (key: keyof typeof zh, params: Record<string, string | number>) =>
  Object.entries(params).reduce((value, [name, param]) => value.replaceAll(`{{${name}}}`, String(param)), zh[key])

describe("Alpha Settings 「工具」节", () => {
  test("T1 lists four source groups from the live inventory with effective state and reason copy per row", async () => {
    const surfaceApi = api()
    await openTools(surfaceApi)

    expect(surfaceApi.toolPolicy.inventory).toHaveBeenCalledWith({ directory: DIRECTORY })
    expect(q("[data-tools-state='ready']")).not.toBeNull()
    for (const cls of ["builtin", "codepuppy-cloud", "third-party-mcp", "plugin"]) {
      expect(q(`[data-tools-class='${cls}']`)).not.toBeNull()
    }
    // 本地工具:默认 enabled 的原因文案;用户 tool 层 ask 的行 radiogroup 选中「询问」+ ↺。
    expect(text(row("builtin::read"))).toContain(
      zhFill("codepuppy.settings.toolsEffective", {
        state: zh["codepuppy.settings.toolsEffectiveEnabled"],
        reason: zh["codepuppy.settings.toolsReasonDefaultBuiltin"],
      }),
    )
    expect(radio(row("builtin::read"), "enabled").getAttribute("aria-checked")).toBe("false")
    expect(radio(row("builtin::bash"), "ask").getAttribute("aria-checked")).toBe("true")
    expect(row("builtin::bash").querySelector("[data-tools-clear]")).not.toBeNull()
    expect(row("builtin::read").querySelector("[data-tools-clear]")).toBeNull()
    // Alpha Cloud:已核验徽标、计费徽标、套餐锁定行不可点。
    expect(text(q("[data-tools-class='codepuppy-cloud']"))).toContain(zh["codepuppy.settings.toolsVerified"])
    expect(text(row("mcp:alpha-cloud:websearch"))).toContain(zhFill("codepuppy.settings.toolsBilling", { value: "metered" }))
    expect(text(row("mcp:alpha-cloud:docgen"))).toContain(zh["codepuppy.settings.toolsReasonEntitlement"])
    expect(radio(row("mcp:alpha-cloud:docgen"), "disabled").disabled).toBe(true)
    expect(row("mcp:alpha-cloud:docgen").querySelector("[role='radiogroup']")?.getAttribute("aria-disabled")).toBe("true")
    // 第三方 MCP:服务行可展开,新发现徽标,tool 层 enabled 记录选中「启用」。
    const service = q("[data-tools-service='mcp:context7']")!
    expect(service.querySelector("[data-tools-expand]")?.getAttribute("aria-expanded")).toBe("true")
    expect(text(row("mcp:context7:resolve-library-id"))).toContain(zh["codepuppy.settings.toolsNew"])
    expect(radio(row("mcp:context7:get-library-docs"), "enabled").getAttribute("aria-checked")).toBe("true")
    // 插件:管理策略锁定。
    expect(text(row("plugin:team-scripts:deploy"))).toContain(zh["codepuppy.settings.toolsReasonManaged"])
    // 精确 canonical 只在开发者详情里。
    expect(q("details[data-tools-dev]")).not.toBeNull()
    expect(text(q("details[data-tools-dev]"))).toContain("builtin::read")
  })

  test("#1638 AC4 / #1593 AC5 默认工具说明按档位执行,云端保留计费说明;无计费数据不挂徽标", async () => {
    await openTools(api())

    // docgen(alpha-cloud)与 context7 的工具都没有 billing:行上与服务摘要里都不出现「计费:」。
    const billingPrefix = zh["codepuppy.settings.toolsBilling"].split("{{")[0]!
    expect(text(row("mcp:alpha-cloud:docgen"))).not.toContain(billingPrefix)
    expect(text(row("mcp:context7:resolve-library-id"))).not.toContain(billingPrefix)
    expect(text(q("[data-tools-service='mcp:context7']"))).not.toContain(billingPrefix)
    // 对照:websearch 带真实计费数据,徽标还在(证明上面不是整个徽标被删掉)。
    expect(text(row("mcp:alpha-cloud:websearch"))).toContain(zhFill("codepuppy.settings.toolsBilling", { value: "metered" }))
    expect(text(q("[data-tools-class='third-party-mcp']"))).toContain("全部批准下直接执行，其它档询问 · 是否收费由服务方决定")
    expect(text(q("[data-tools-class='codepuppy-cloud']"))).toContain("全部批准下直接执行，其它档询问 · 云端调用可能计费；不能越过套餐限制")
    expect(text(q("[data-tools-class='plugin']"))).toContain("全部批准下直接执行，其它档询问")
    expect(text(row("mcp:context7:resolve-library-id"))).toContain("默认，全部批准下直接执行，其它档询问")
    expect(text(q("[data-tools-service='mcp:context7']"))).toContain("继承：默认，全部批准下直接执行，其它档询问")
    expect(zh["codepuppy.settings.toolsEffectiveAsk"]).toBe("询问")
    expect(en["codepuppy.settings.toolsEffectiveAsk"]).toBe("Ask")
    for (const key of ["toolsCapBundled", "toolsCapCloud", "toolsCapMcp", "toolsCapPlugin", "toolsReasonDefault", "toolsInheritedDefaultAsk"] as const)
      expect(en[`codepuppy.settings.${key}`].toLowerCase()).toContain("runs directly in approve all; asks in other modes")
    expect(en["codepuppy.settings.toolsCapCloud"]).toContain("cloud calls may be billed")
  })

  // #1578 AC3:引擎把核验成立的随包文档工具分成 class=codepuppy-bundled(引擎侧判据在 codepuppy-tool-policy.test.ts / codepuppy-tool-identity.test.ts)。
  // 设置页单列「Code Puppy 文档工具」一组,组 / 服务 / 工具三层各写自己的 selector。删掉 CLASS_ORDER 里的这一类 ⇒ 组不存在、
  // 这些工具从设置页消失,当场红。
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
    expect(group).not.toBeNull()
    expect(text(group.querySelector("h3"))).toBe("Code Puppy 文档工具")
    expect(text(group)).toContain("全部批准下直接执行，其它档询问")
    expect(text(row("mcp:codepuppy-word:read_docx"))).toContain(
      zhFill("codepuppy.settings.toolsEffective", {
        state: zh["codepuppy.settings.toolsEffectiveAsk"],
        reason: zh["codepuppy.settings.toolsReasonDefault"],
      }),
    )
    // 文档工具不是云端:不挂「已核验」云徽标。
    expect(text(group)).not.toContain(zh["codepuppy.settings.toolsVerified"])

    group.querySelector<HTMLButtonElement>("[data-tools-class-radio='disabled']")!.click()
    await flush(8)
    expect(surfaceApi.toolPolicy.setRecord).toHaveBeenLastCalledWith({
      directory: DIRECTORY,
      record: { selector: { level: "class", class: "codepuppy-bundled" }, state: "disabled" },
    })
    // 每次写完重读 inventory、整组重渲染:重新取节点。
    radio(q("[data-tools-class='codepuppy-bundled'] [data-tools-service='mcp:codepuppy-word']")!, "ask").click()
    await flush(8)
    expect(surfaceApi.toolPolicy.setRecord).toHaveBeenLastCalledWith({
      directory: DIRECTORY,
      record: { selector: { level: "service", source: "mcp", origin: "codepuppy-word" }, state: "ask" },
    })
    radio(row("mcp:codepuppy-word:read_docx"), "enabled").click()
    await flush(8)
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

    radio(row("builtin::read"), "disabled").click()
    await flush(8)

    expect(calls).toEqual([{ selector: { level: "tool", canonical: "builtin::read" }, state: "disabled" }])
    expect(surfaceApi.toolPolicy.setRecord).toHaveBeenCalledWith({
      directory: DIRECTORY,
      record: { selector: { level: "tool", canonical: "builtin::read" }, state: "disabled" },
    })
    expect(surfaceApi.toolPolicy.inventory).toHaveBeenCalledTimes(2)
    expect(radio(row("builtin::read"), "disabled").getAttribute("aria-checked")).toBe("true")
    expect(text(row("builtin::read"))).toContain(zh["codepuppy.settings.toolsEffectiveDisabled"])
    expect(text(q("[data-tools-live]"))).toContain(zh["codepuppy.settings.toolsSaved"])
  })

  test("T3 broad enable is gated: service-level Enable asks first, then writes with the service's current digest", async () => {
    const surfaceApi = api()
    await openTools(surfaceApi)

    const service = q("[data-tools-service='mcp:context7']")!
    radio(service, "enabled").click()
    await flush()
    expect(surfaceApi.toolPolicy.setRecord).not.toHaveBeenCalled()
    const confirm = q("[role='alertdialog'][data-tools-confirm]")!
    expect(text(confirm)).toContain(zh["codepuppy.settings.toolsConfirmServiceTitle"])

    confirm.querySelector<HTMLButtonElement>("[data-tools-cancel]")!.click()
    await flush()
    expect(q("[data-tools-confirm]")).toBeNull()
    expect(surfaceApi.toolPolicy.setRecord).not.toHaveBeenCalled()

    radio(service, "enabled").click()
    await flush()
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

    const group = q("[data-tools-class='third-party-mcp']")!
    group.querySelector<HTMLButtonElement>("[data-tools-class-radio='enabled']")!.click()
    await flush()
    expect(text(q("[data-tools-confirm]"))).toContain(zh["codepuppy.settings.toolsConfirmClassTitle"])
    q("[data-tools-confirm] [data-tools-confirm-accept]")!.click()
    await flush(8)
    expect(surfaceApi.toolPolicy.setRecord).toHaveBeenCalledWith({
      directory: DIRECTORY,
      record: { selector: { level: "class", class: "third-party-mcp" }, state: "enabled" },
    })

    radio(row("mcp:context7:resolve-library-id"), "enabled").click()
    await flush(8)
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

  test("T5 a failed write keeps the authoritative control, raises a row alert, and retries the same record", async () => {
    const setRecord = mock()
    setRecord.mockImplementationOnce(async () => ({ ok: false, code: "write-failed" }) as const)
    setRecord.mockImplementation(async () => ({ ok: true }) as const)
    const surfaceApi = api({ setRecord: setRecord as SettingsSurfaceApi["toolPolicy"]["setRecord"] })
    await openTools(surfaceApi)

    radio(row("builtin::read"), "ask").click()
    await flush(8)
    expect(setRecord).toHaveBeenCalledTimes(1)
    // 权威值:inventory 没变 ⇒ 控件仍无选中,徽标仍是启用。
    expect(radio(row("builtin::read"), "ask").getAttribute("aria-checked")).toBe("false")
    const alert = row("builtin::read").parentElement!.querySelector("[role='alert'][data-tools-row-alert]")!
    expect(text(alert)).toContain(zh["codepuppy.settings.toolsSaveFailed"])
    expect(document.activeElement).toBe(alert)

    alert.querySelector<HTMLButtonElement>("[data-tools-retry]")!.click()
    await flush(8)
    expect(setRecord).toHaveBeenCalledTimes(2)
    expect(setRecord.mock.calls[1]![0]).toEqual(setRecord.mock.calls[0]![0])
    expect(q("[data-tools-row-alert]")).toBeNull()
  })

  test("T6 quarantine: section alert takes focus, every control is read-only, reset backs up then re-reads", async () => {
    let current = inventory({ user: { status: "quarantined", reason: "bad json" } })
    for (const service of current.services)
      for (const item of service.tools)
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
    const radios = Array.from(document.querySelectorAll<HTMLButtonElement>("[data-tools-radio], [data-tools-class-radio]"))
    expect(radios.length).toBeGreaterThan(0)
    expect(radios.every((button) => button.disabled)).toBe(true)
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
    expect(radio(row("builtin::read"), "ask").disabled).toBe(false)
  })

  test("T7 read failure is fail-closed copy with retry; no project directory never calls the engine", async () => {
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

    document.body.replaceChildren()
    const root = document.createElement("div")
    root.id = "root"
    document.body.append(root)
    const noProject = api()
    await openTools(noProject, null)
    expect(noProject.toolPolicy.inventory).not.toHaveBeenCalled()
    expect(q("[data-tools-state='no-project']")).not.toBeNull()
    expect(text(q("#root"))).toContain(zh["codepuppy.settings.toolsNoProject"])
  })

  test("T8 binding change: the row offers Enable again (rewrites enabled with the CURRENT digest) and Restore inherited", async () => {
    const inv = inventory()
    const docs = inv.services[2]!.tools[1]!
    docs.effective = { state: "ask", action: "ask", reason: { kind: "binding-changed", level: "tool" } }
    docs.bindingDigest = DIGEST_A
    docs.record = { selector: { level: "tool", canonical: docs.canonical }, state: "enabled", bindingDigest: DIGEST_B }
    const surfaceApi = api({}, inv)
    await openTools(surfaceApi)

    const target = row("mcp:context7:get-library-docs")
    expect(text(target)).toContain(zh["codepuppy.settings.toolsReasonBindingChanged"])
    expect(target.querySelector("[role='radiogroup']")).toBeNull()
    target.querySelector<HTMLButtonElement>("[data-tools-reenable]")!.click()
    await flush(8)
    expect(surfaceApi.toolPolicy.setRecord).toHaveBeenCalledWith({
      directory: DIRECTORY,
      record: { selector: { level: "tool", canonical: "mcp:context7:get-library-docs" }, state: "enabled", bindingDigest: DIGEST_A },
    })

    // 写成功 ⇒ 重读 inventory ⇒ 行重新渲染,旧节点已脱离文档;按权威值重新取行。
    row("mcp:context7:get-library-docs").querySelector<HTMLButtonElement>("[data-tools-clear]")!.click()
    await flush(8)
    const selector: ToolPolicySelector = { level: "tool", canonical: "mcp:context7:get-library-docs" }
    expect(surfaceApi.toolPolicy.removeRecord).toHaveBeenCalledWith({ directory: DIRECTORY, selector })
  })

  test("T9 keyboard (approved frame): Tab lands once; arrows only move focus and never write; Space/Enter commits", async () => {
    const surfaceApi = api()
    await openTools(surfaceApi)
    const target = row("builtin::read")
    // 无记录 ⇒ 组内 Tab 落点是第一个可选项,且整组只有一个落点。
    expect(Array.from(target.querySelectorAll("[data-tools-radio][tabindex='0']")).length).toBe(1)
    expect(radio(target, "enabled").tabIndex).toBe(0)
    // 有记录 ⇒ 落点在选中项。
    expect(radio(row("builtin::bash"), "ask").tabIndex).toBe(0)
    expect(radio(row("builtin::bash"), "enabled").tabIndex).toBe(-1)

    const first = radio(target, "enabled")
    first.focus()
    // 带修饰键的方向键归系统 / 读屏(VoiceOver 光标),组不吞。
    first.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", metaKey: true, bubbles: true, cancelable: true }))
    expect(document.activeElement).toBe(first)
    // → 只移动焦点:到「询问」,再 → 到「停用」(相对此刻聚焦项移动,不是相对记录值);全程零写入。
    first.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true, cancelable: true }))
    expect(document.activeElement).toBe(radio(target, "ask"))
    radio(target, "ask").dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true, cancelable: true }))
    expect(document.activeElement).toBe(radio(target, "disabled"))
    // ← 回到「询问」。
    radio(target, "disabled").dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowLeft", bubbles: true, cancelable: true }))
    expect(document.activeElement).toBe(radio(target, "ask"))
    await flush(8)
    expect(surfaceApi.toolPolicy.setRecord).not.toHaveBeenCalled()
    expect(radio(target, "ask").getAttribute("aria-checked")).toBe("false")
    // 空格 / 回车落在原生 <button> 上 = click ⇒ 才提交(收紧即存)。
    radio(target, "ask").click()
    await flush(8)
    expect(surfaceApi.toolPolicy.setRecord).toHaveBeenCalledTimes(1)
    expect(surfaceApi.toolPolicy.setRecord).toHaveBeenCalledWith({
      directory: DIRECTORY,
      record: { selector: { level: "tool", canonical: "builtin::read" }, state: "ask" },
    })
    expect(text(q(".codepuppy-settings-section-head h2"))).toContain(zh["codepuppy.settings.tools"])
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

    radio(row("builtin::read"), "ask").click()
    await flush(8)
    expect(setRecord).toHaveBeenCalledTimes(1)
    expect(surfaceApi.toolPolicy.inventory).toHaveBeenCalledTimes(2)
    // 横幅与「重置」真的出现了 —— 「先在上方重置」这句提示才有落点,重试不再是 409 死胡同。
    const banner = q("[data-tools-banner='quarantine']")!
    expect(banner.querySelector("[data-tools-reset]")).not.toBeNull()
    expect(text(q("[data-tools-row-alert]"))).toContain(zh["codepuppy.settings.toolsSaveFailedQuarantined"])
  })
})


// ═══ #1994(DESIGN §4.5.1,orchestrator ruling r1):设置「工具与网络」—— 全局 / 当前项目,与「已允许的文件夹与命令」 ═══
describe("#1994 工具与网络:作用域切换与已允许的文件夹与命令", () => {
  const PROJECT_SCOPE = { kind: "project", projectID: "prj_1", workspaceKey: "prj_1" } as const
  const USER_SCOPE = { kind: "user", workspaceKey: "user-global" } as const
  const scopedApi = (capabilities: unknown[], inv = inventory()) => {
    const inventoryMock = mock(async (input: { directory: string; scope?: { kind: "user" } }) =>
      ({ ok: true, inventory: { ...structuredClone(inv), partition: { account: "anonymous", workspace: input.scope?.kind === "user" ? "user-global" : "prj_1" } }, capabilities }) as const)
    return { surfaceApi: api({ inventory: inventoryMock as unknown as SettingsSurfaceApi["toolPolicy"]["inventory"] }), inventoryMock }
  }
  const capabilityRows = () =>
    [...document.querySelectorAll<HTMLElement>("[data-tools-capabilities] tbody tr")].map((tr) => [...tr.querySelectorAll("td")].slice(0, 3).map((td) => td.textContent?.trim()))

  test("git 项目里有「全局 / 当前项目」切换;切到全局后读写都带 scope user", async () => {
    const { surfaceApi, inventoryMock } = scopedApi([])
    await openTools(surfaceApi, DIRECTORY, true)
    const segment = q("[aria-label='" + zh["codepuppy.settings.scopeLabel"] + "']")!
    expect([...segment.querySelectorAll("button")].map((button) => button.textContent)).toEqual(["全局", "kama-bot-local"])
    expect(inventoryMock.mock.calls.map(([input]) => input.scope)).toEqual([undefined])

    ;[...segment.querySelectorAll<HTMLButtonElement>("button")].find((button) => button.textContent === "全局")!.click()
    await flush()
    await flush()
    expect(inventoryMock.mock.calls.map(([input]) => input.scope)).toEqual([undefined, { kind: "user" }])
    radio(row("builtin::read"), "disabled").click()
    await flush()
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
      radio(row("builtin::read"), "disabled").click()
      await flush()
      await flush()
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
