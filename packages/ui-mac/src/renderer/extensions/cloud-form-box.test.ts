// REQ-235 C1 渲染半场:按 `cloud@1` 描述画表单并派发。
// 描述取自宿主发布的 decoder 语料 `cloud-v1`(就是 artifact 里那一份),只在单条用例里做最小变体。
// 钉住:字段顺序与控件种类、I4(标签/帮助只作文本,永不作标记,永不出境)、I5(fixed 不渲染、
// 从签名载荷并入)、门控、逐字信封(无 budget、键集 = fields ∪ fixed)、共用生命周期,以及
// 两个注册表漂移码与 REQ-232 资金码的人话。
import { GlobalRegistrator } from "@happy-dom/global-registrator"
import { afterAll, afterEach, describe, expect, test } from "bun:test"
import solidPlugin from "vite-plugin-solid"
import { mkdtempSync, rmSync } from "node:fs"
import { tmpdir } from "node:os"
import { join, resolve } from "node:path"
import { pathToFileURL } from "node:url"
import { build } from "vite"
import type { createComponent } from "solid-js"
import type { render } from "solid-js/web"
import type { CloudFormBox } from "./cloud-form-box"
import type { CloudJobEnvelope, CloudJobEvent } from "../../preload/types"
import type { CloudBehaviorV1 } from "@codepuppy/kernel"
import type { CloudPipelineSpec } from "./catalog-types"
import { rendererCatalogFixture } from "../../../test-fixtures/catalog-v2/fixture"
import formBehavior from "../../../test-fixtures/catalog-v2/cloud-form.json"
import { dict as zh } from "../i18n/zh"

const directory = mkdtempSync(join(tmpdir(), "codepuppy-cloud-form-render-"))
await build({
  configFile: false,
  logLevel: "silent",
  plugins: [
    {
      // alpha-code#1686:Banner 的 providers 转口整棵前端,换成只含 useContractHealth 的替身。
      name: "codepuppy-test:banner-providers-stub",
      enforce: "pre",
      resolveId: (id: string, importer?: string) =>
        id === "./providers" && importer?.endsWith("/codepuppy-ui/Banner.tsx")
          ? join(import.meta.dir, "banner-providers-test-stub.ts")
          : undefined,
    },
    solidPlugin(),
  ],
  build: {
    outDir: directory,
    lib: {
      entry: join(import.meta.dir, "upload-consent-test-runtime.ts"),
      formats: ["es"],
      fileName: () => "runtime.js",
    },
    rollupOptions: { output: { inlineDynamicImports: true } },
  },
})
GlobalRegistrator.register()
const runtime = (await import(pathToFileURL(join(directory, "runtime.js")).href)) as {
  createComponent: typeof createComponent
  render: typeof render
  CloudFormBox: typeof CloudFormBox
}
const disposers: (() => void)[] = []

// alpha-code#1686:发送框以 ready=true 挂载时会订阅登录现值并取提交前预检。本文件的用例不测预检:
// 登录现值给一个已登录态,预检一律回「查不到」(不显示任何东西,预留行照旧),既有断言的语义不变。
const withPreflightStubs = <T extends { auth?: object; cloud?: object }>(api: T) => ({
  ...api,
  auth: { subscribe: () => () => {}, getState: async () => ({ status: "logged-in", mode: "platform", platformStatus: "ready" }), ...api.auth },
  cloud: { accountStatus: async () => ({ error: "network" }), ...api.cloud },
})
afterEach(() => {
  disposers.splice(0).forEach((dispose) => dispose())
  document.body.replaceChildren()
})
afterAll(async () => {
  await GlobalRegistrator.unregister()
  rmSync(directory, { recursive: true, force: true })
})

// Actual cloud form corpus retained when the package envelope was retired; schema owner is kernel.
const described = () => structuredClone(formBehavior) as CloudBehaviorV1
const bundledCatalog = await rendererCatalogFixture()

// Server shapes come from the pinned producer corpus, not a handwritten HTTP payload.
const producer = join(import.meta.dir, "../../../../codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v1/fixtures/producer")
const accepted = (await Bun.file(join(producer, "cloud-job-accepted.json")).json()).value
const status = (await Bun.file(join(producer, "cloud-job-status.json")).json()).value

function mount(options: {
  cloud?: CloudBehaviorV1
  ready?: boolean
  recovering?: boolean
  picked?: string[]
  error?: string
  /** `#1572`:main 的请求出口认出的网络层,与 `error: "network"` 一起回来。 */
  netLayer?: string
  result?: unknown
}) {
  const envelopes: CloudJobEnvelope[] = []
  const dirs: unknown[] = []
  const reads: unknown[][] = []
  const statusCalls: string[] = []
  const actions: string[] = []
  let event: ((payload: { jobId: string } & CloudJobEvent) => void) | undefined
  Object.defineProperty(window, "api", {
    configurable: true,
    value: withPreflightStubs({
      openDirectoryPicker: async () => options.picked ?? ["/synthetic/results"],
      openPath: async () => {},
      auth: { start: async () => actions.push("login") },
      runArtifacts: {
        list: async () => ({ ok: true, entries: ["artifacts/output.html", "contract.json"].map((savedPath) => ({ local: { savedPath } })) }),
      },
      cloud: {
        dispatch: async (envelope: CloudJobEnvelope, directory: unknown) => {
          envelopes.push(envelope)
          dirs.push(directory)
          if (options.error) return options.netLayer ? { error: options.error, netLayer: options.netLayer } : { error: options.error }
          return { ...accepted, kind: envelope.kind }
        },
        status: async (id: string) => {
          statusCalls.push(id)
          return { ...status, status: "completed", result: options.result ?? {} }
        },
        // #1897:受理即由主进程跟踪;界面只读 tracker 的交付态。
        getRunState: async (directory: string, runId: string) => {
          reads.push([directory, runId])
          return { directory, runId, sessionID: null, job: { status: "completed" }, delivery: { status: "saved" } }
        },
        onRunState: () => () => {},
        trackRun: async () => ({ ok: true }),
        cancel: async () => ({ schema_version: 1, job_id: accepted.job_id, status: "cancelling", accepted: true }),
        subscribe: async () => ({ ok: true }),
        unsubscribe: async () => ({ ok: true }),
        onEvent: (handler: typeof event) => {
          event = handler
          return () => {}
        },
        openBillingPage: async (page: string) => actions.push(page),
      },
    }),
  })
  const host = document.createElement("div")
  document.body.append(host)
  disposers.push(
    runtime.render(
      () =>
        runtime.createComponent(runtime.CloudFormBox, {
          cloud: options.cloud ?? described(),
          ready: options.ready ?? true,
          ...(options.recovering ? { recovering: true } : {}),
        }),
      host,
    ),
  )
  return {
    envelopes,
    dirs,
    reads,
    statusCalls,
    actions,
    send: (name: string) => event?.({ jobId: accepted.job_id, event: name, data: {}, id: "3" }),
  }
}
async function flush() {
  await new Promise((resolvePromise) => setTimeout(resolvePromise, 0))
  await new Promise((resolvePromise) => setTimeout(resolvePromise, 0))
}
const submit = () => document.querySelector<HTMLButtonElement>("[data-cloud-form-submit]")!
const control = <T extends HTMLElement>(name: string, tag: string) =>
  document.querySelector<T>(`[data-cloud-field="${name}"] ${tag}`)
const fill = (name: string, value: string) => {
  const element = document.querySelector<HTMLInputElement | HTMLTextAreaElement>(
    `[data-cloud-field="${name}"] textarea, [data-cloud-field="${name}"] input`,
  )!
  element.value = value
  element.dispatchEvent(new Event("input", { bubbles: true }))
}
const choose = (name: string, value: string) => {
  const select = control<HTMLSelectElement>(name, "select")!
  select.value = value
  select.dispatchEvent(new Event("change", { bubbles: true }))
}

describe("REQ-235 cloud form rendered from the catalog description", () => {
  test("fields render in order as inert text; fixed inputs never become controls (I4, I5)", () => {
    const cloud = described()
    cloud.fields[0]!.label = "<img src=x onerror=alert(1)>"
    mount({ cloud })
    expect(Array.from(document.querySelectorAll("[data-cloud-field]"), (node) => node.getAttribute("data-cloud-field"))).toEqual([
      "prompt",
      "title",
      "style",
    ])
    expect(Array.from(document.querySelectorAll("[data-cloud-field-label]"), (node) => node.textContent)).toEqual([
      "<img src=x onerror=alert(1)> *",
      "Title",
      "Style *",
    ])
    expect(document.querySelector("img")).toBeNull()
    expect(document.querySelector("[data-cloud-field-help]")?.textContent).toBe("What to generate.")
    expect(control<HTMLTextAreaElement>("prompt", "textarea")!.maxLength).toBe(4000)
    expect(control<HTMLInputElement>("title", "input")!.maxLength).toBe(120)
    const select = control<HTMLSelectElement>("style", "select")!
    expect(Array.from(select.options, (option) => option.value)).toEqual(["plain", "rich"])
    expect(select.value).toBe("plain")
    // fixed:没有对应的控件,也没有任何控件带着它的值。
    expect(document.querySelector('[data-cloud-field="format"]')).toBeNull()
    expect(Array.from(document.querySelectorAll<HTMLInputElement>("input, textarea"), (node) => node.value)).not.toContain("html")
    expect(document.querySelector("[data-cloud-upstream]")?.textContent).toBe("Sends the request, title and style you enter.")
    expect(document.querySelector("[data-cloud-hold]")?.textContent).toBe(zh["codepuppy.ext.cloudHold"].replace("{{usd}}", "1.00"))
  })

  test("gating follows required, trimmed minChars, a required select without default, and readiness", () => {
    const cloud = described()
    cloud.fields[0] = { ...cloud.fields[0]!, control: "textarea", minChars: 3, maxChars: 10 } as CloudBehaviorV1["fields"][number]
    cloud.fields[2] = { name: "style", control: "select", required: true, options: [{ value: "plain", label: "Plain" }], label: "Style" }
    mount({ cloud })
    expect(submit().disabled).toBe(true)
    // 必填 select 没有预选项:留空选项,先选上,让下面每一步只剩一个变量。
    expect(control<HTMLSelectElement>("style", "select")!.value).toBe("")
    choose("style", "plain")
    expect(submit().disabled).toBe(true)
    fill("prompt", "  ab  ")
    expect(submit().disabled).toBe(true)
    fill("prompt", " abc ")
    expect(submit().disabled).toBe(false)
    choose("style", "")
    expect(submit().disabled).toBe(true)
    choose("style", "plain")
    fill("title", "   ")
    expect(submit().disabled).toBe(false)

    document.body.replaceChildren()
    mount({ ready: false })
    fill("prompt", "Make a page")
    expect(submit().disabled).toBe(true)
    expect(document.body.textContent).toContain(zh["codepuppy.ext.cloudNeedPlatformNote"])
    document.body.replaceChildren()
    mount({ ready: false, recovering: true })
    expect(document.body.textContent).toContain(zh["codepuppy.ext.cloudRecoveringNote"])
  })

  test("dispatch sends the exact envelope: fixed merged, no budget, keys = fields ∪ fixed, no presentation text", async () => {
    const harness = mount({})
    fill("prompt", "  Make a landing page  ")
    submit().click()
    await flush()
    expect(harness.envelopes).toEqual([
      {
        autonomy: "pipeline",
        kind: "example-generate",
        input: { format: "html", prompt: "Make a landing page", style: "plain" },
        constraints: { network: "restricted" },
      },
    ])
    const wire = JSON.stringify(harness.envelopes[0])
    for (const presentation of ["Request", "What to generate.", "Title", "Plain", "Sends the request"])
      expect(wire).not.toContain(presentation)

    document.body.replaceChildren()
    const second = mount({})
    fill("prompt", "Page")
    fill("title", " Launch ")
    choose("style", "rich")
    submit().click()
    await flush()
    expect(second.envelopes[0]!.input).toEqual({ format: "html", prompt: "Page", title: "Launch", style: "rich" })
    expect(Object.keys(second.envelopes[0]!.input!).sort()).toEqual(["format", "prompt", "style", "title"])
  })

  test("a cancelled results-folder pick sends nothing and returns to idle", async () => {
    const harness = mount({ picked: [] })
    fill("prompt", "Page")
    submit().click()
    await flush()
    expect(harness.envelopes).toEqual([])
    expect(submit().disabled).toBe(false)
    expect(submit().textContent).toBe(zh["codepuppy.ext.cloudStart"])
  })

  test("the shared lifecycle dispatches with the results folder, reads the result and the tracker's delivery, lists artifacts and offers cancel", async () => {
    const harness = mount({ result: { finalAnswer: "Generated summary" } })
    fill("prompt", "Page")
    submit().click()
    await flush()
    expect(document.querySelector("[data-cancel-job]")).not.toBeNull()
    expect(document.body.textContent).toContain(zh["codepuppy.ext.cloudRunning"])
    harness.send("job.completed")
    await flush()
    expect(harness.statusCalls).toEqual([accepted.job_id])
    expect(harness.dirs).toEqual(["/synthetic/results"])
    expect(harness.reads).toEqual([["/synthetic/results", accepted.job_id]])
    expect(document.querySelector("[data-cloud-result]")?.textContent).toBe("Generated summary")
    expect(Array.from(document.querySelectorAll("[data-cloud-file]"), (node) => node.textContent)).toEqual(["artifacts/output.html"])
    expect(document.body.textContent).toContain(zh["codepuppy.ext.cloudDone"])
  })

  test.each([
    ["pipeline_input_invalid", zh["codepuppy.ext.cloudErrRequirementsChanged"], null],
    ["unknown_pipeline_kind", zh["codepuppy.ext.cloudErrRequirementsChanged"], null],
    ["account_wallet_insufficient", zh["codepuppy.ext.cloudErrWallet"], "recharge"],
    ["account_allowance_exhausted", zh["codepuppy.ext.cloudErrAllowance"], "overflow"],
  ] as const)("dispatch refusal %s reaches the user in plain words", async (code, message, action) => {
    const harness = mount({ error: code })
    fill("prompt", "Page")
    submit().click()
    await flush()
    expect(document.querySelector(".codepuppy-ext-card-err")?.textContent).toBe(message)
    expect(document.body.textContent).not.toContain(code)
    const button = document.querySelector<HTMLButtonElement>("[data-cloud-error-action]")
    if (!action) {
      expect(button).toBeNull()
      return
    }
    button!.click()
    await flush()
    expect(harness.actions).toEqual([action])
  })

  // `#1572` AC5:派发因联网失败没送出去 ⇒ 说卡在哪一层(main 直连,拿不到云服务主机名,代入「对方服务器」);
  // 认不出层的 `network` 逐字仍是原来那句。
  test("dispatch network failure with a layer says which step failed; without a layer the copy is unchanged", async () => {
    mount({ error: "network", netLayer: "tls-silent" })
    fill("prompt", "Page")
    submit().click()
    await flush()
    expect(document.querySelector(".codepuppy-ext-card-err")?.textContent).toBe(
      zh["codepuppy.net.tlsSilent"].replace("{{host}}", zh["codepuppy.net.hostFallback"]),
    )
    expect(document.body.textContent).not.toContain(zh["codepuppy.ext.cloudErrNetwork"])

    document.body.replaceChildren()
    mount({ error: "network" })
    fill("prompt", "Page")
    submit().click()
    await flush()
    expect(document.querySelector(".codepuppy-ext-card-err")?.textContent).toBe(zh["codepuppy.ext.cloudErrNetwork"])
  })
})

// ── #1897:原 CloudDispatchBox 的判据(旧式管线条目)并入 CloudFormBox ─────────────────────────────
// Shape sources: rev2 §1.2/§8, gateway routes/cloud-jobs.ts:228-232,261,288,300.
// Live and replay serialize the same event record; synthesized frames serialize a status view.
const failedStatus = { ...status, status: "failed" }
const live = (code?: string) => ({
  seq: 7,
  ts: "2026-10-14T00:00:00Z",
  type: "job.failed",
  data: { kind: "research", ...(code ? { code } : {}) },
})
const allowance =
  "会员额度已用完。默认不会自动扣钱包余额，充值也不能恢复；可以等额度窗口重置，或到网站账户页打开「额度用完后用余额付」。"
const wallet = "钱包余额不够这次任务要预留的金额。请先充值，或等在途任务结算后再试。"

async function mountEntry(error?: string, failureCode?: string, netLayer?: string) {
  const actions: string[] = []
  const statusCalls: string[] = []
  let event: ((payload: { jobId: string } & CloudJobEvent) => void) | undefined
  Object.defineProperty(window, "api", {
    configurable: true,
    value: withPreflightStubs({
      openDirectoryPicker: async () => ["/synthetic/results"],
      auth: {
        start: async () => {
          actions.push("login")
        },
      },
      cloud: {
        dispatch: async () => (error ? (netLayer ? { error, netLayer } : { error }) : accepted),
        status: async (id: string) => {
          statusCalls.push(id)
          return { ...failedStatus, result: failureCode ? { failure_code: failureCode } : {} }
        },
        getRunState: async (directory: string, runId: string) => ({ directory, runId, sessionID: null, job: { status: "completed" }, delivery: { status: "saved" } }),
        onRunState: () => () => {},
        trackRun: async () => ({ ok: true }),
        subscribe: async () => ({ ok: true }),
        unsubscribe: async () => ({ ok: true }),
        onEvent: (handler: typeof event) => {
          event = handler
          return () => {}
        },
        openBillingPage: async (page: string) => {
          actions.push(page)
        },
      },
    }),
  })
  const host = document.createElement("div")
  document.body.append(host)
  disposers.push(
    runtime.render(
      () =>
        runtime.createComponent(runtime.CloudFormBox, {
          spec: { type: "cloud-pipeline", pipelineKind: "research", inputContract: [{ field: "input.question", description: "", required: true }] },
          ready: true,
        }),
      host,
    ),
  )
  const input = document.querySelector<HTMLTextAreaElement>("textarea")!
  input.value = "Synthetic research question"
  input.dispatchEvent(new Event("input", { bubbles: true }))
  document.querySelector<HTMLButtonElement>("[data-cloud-input]")!.click()
  await flush()
  return {
    actions,
    statusCalls,
    send: (data: unknown, name = "job.failed") => event?.({ jobId: accepted.job_id, event: name, data, id: "7" }),
  }
}
const action = () => document.querySelector<HTMLButtonElement>("[data-cloud-error-action]")
const text = () => document.querySelector(".codepuppy-ext-card-err")?.textContent

// `#1572` AC5:旧式管线条目与描述表单同一分层文案 —— main 认出层就说那一层,
// 认不出的 network 逐字仍是原来那句。期望值是独立字面量(界面拿不到云服务主机名,代入「对方服务器」)。
describe("`#1572` dispatch network failure says which step failed", () => {
  test("network + netLayer:dns ⇒ 「解析不了」那一句;没有层 ⇒ 原文案逐字不变", async () => {
    await mountEntry("network", undefined, "dns")
    expect(text()).toBe("解析不了 对方服务器，检查网络或代理软件后重试")
    disposers.splice(0).forEach((dispose) => dispose())
    document.body.replaceChildren()
    await mountEntry("network")
    expect(text()).toBe("暂时连不上云端服务，稍后重试")
  })
})

describe("REQ-232 AC5 cloud refusal reasons and actions", () => {
  test.each(["live", "replay"])(
    "%s event record reads nested allowance code and opens balance payment",
    async () => {
      const harness = await mountEntry()
      harness.send(live("account_allowance_exhausted"))
      await flush()
      expect(text()).toBe(allowance)
      expect(harness.statusCalls).toEqual([])
      expect(action()?.textContent).toBe("打开余额支付")
      action()!.click()
      await flush()
      expect(harness.actions).toEqual(["overflow"])
    },
  )
  test("synthesized terminal reads result.failure_code and opens recharge", async () => {
    const harness = await mountEntry()
    harness.send({ ...failedStatus, result: { failure_code: "account_wallet_insufficient" } })
    await flush()
    expect(text()).toBe(wallet)
    expect(harness.statusCalls).toEqual([])
    expect(action()?.textContent).toBe("去充值")
    action()!.click()
    await flush()
    expect(harness.actions).toEqual(["recharge"])
  })
  test("a terminal without a code explicitly queries status for the reason", async () => {
    const harness = await mountEntry(undefined, "account_wallet_insufficient")
    harness.send(live())
    await flush()
    expect(harness.statusCalls).toEqual([accepted.job_id])
    expect(text()).toBe(wallet)
  })
  test.each([
    ["account_wallet_insufficient", wallet, "recharge"],
    ["account_allowance_exhausted", allowance, "overflow"],
    ["not-authenticated", zh["codepuppy.ext.cloudErrAuth"], "login"],
    ["unauthorized", zh["codepuppy.ext.cloudErrAuth"], "login"],
  ])("dispatch refusal %s shows its reason and working action", async (code, message, target) => {
    const harness = await mountEntry(code)
    expect(text()).toBe(message)
    expect(action()).not.toBeNull()
    action()!.click()
    await flush()
    expect(harness.actions).toEqual([target])
  })
  test("a suspended account gives contact copy without a payment action", async () => {
    await mountEntry("account_suspended")
    expect(text()).toBe("账户已被停用，请联系我们。")
    expect(action()).toBeNull()
  })
  test("unknown and absent terminal codes keep the existing failure fallback", async () => {
    const harness = await mountEntry()
    harness.send(live("provider_failed"))
    await flush()
    expect(text()).toBe(zh["codepuppy.ext.cloudRunFailed"])
    expect(action()).toBeNull()
    harness.send(live())
    await flush()
    expect(text()).toBe(zh["codepuppy.ext.cloudRunFailed"])
    expect(harness.statusCalls).toEqual([accepted.job_id])
  })
})

// REQ-235 AC2(基线 §2.4 / §7 R1-7):legacy 四个 kind 分支的**行为冻结**。
// 写在把任务生命周期提到 cloud-job-lifecycle.ts **之前**,提取后必须原样通过 —— 兼容性证明
// 不靠「文件零 diff」,靠这些断言:逐字信封、按钮门控、落盘调用、结果/产物呈现。
// Spec 取自随包目录(真实条目),office-report 无随包条目 → 照 #1509 用例同法以 docs 条目改 kind。
const legacySpecOf = (id: string) => {
  const entry = bundledCatalog.entries.find((candidate) => candidate.id === id)!
  return entry.installSpec as CloudPipelineSpec
}
const legacyDiff = (await Bun.file(join(producer, "cloud-job-request.json")).json()).value.input.diff as string

function mountLegacy(options: {
  spec: CloudPipelineSpec
  entryId?: string
  ready?: boolean
  recovering?: boolean
  picked?: string[]
  result?: unknown
  savedFiles?: string[]
  saveFailures?: unknown[]
  gitDiff?: { ok: true; diff: string; source: "worktree" | "last-commit" } | { ok: false; reason: string }
  upload?: unknown
  confirm?: unknown
}) {
  const envelopes: CloudJobEnvelope[] = []
  const dirs: unknown[] = []
  const reads: unknown[][] = []
  const statusCalls: string[] = []
  const pickerCalls: unknown[] = []
  const uploads: unknown[] = []
  let event: ((payload: { jobId: string } & CloudJobEvent) => void) | undefined
  Object.defineProperty(window, "api", {
    configurable: true,
    value: withPreflightStubs({
      openDirectoryPicker: async (input: unknown) => {
        pickerCalls.push(input)
        return options.picked ?? ["/synthetic/results"]
      },
      openPath: async () => {},
      auth: { start: async () => {} },
      runArtifacts: {
        list: async () => ({ ok: true, entries: (options.savedFiles ?? []).map((savedPath) => ({ local: { savedPath } })) }),
      },
      cloud: {
        dispatch: async (envelope: CloudJobEnvelope, directory: unknown) => {
          envelopes.push(envelope)
          dirs.push(directory)
          return accepted
        },
        gitDiff: async () => options.gitDiff ?? { ok: true, diff: legacyDiff, source: "worktree" },
        upload: async (input: unknown) => {
          uploads.push(input)
          return options.upload
        },
        confirmUpload: async () => options.confirm,
        cancelUpload: async () => ({ status: "cancelled" }),
        status: async (id: string) => {
          statusCalls.push(id)
          return { ...failedStatus, status: "completed", result: options.result ?? {} }
        },
        // #1897:落盘归主进程 tracker;界面只读交付态。saveFailures 非空 ⇒ tracker 判「没能存到本机」。
        getRunState: async (directory: string, runId: string) => {
          reads.push([directory, runId])
          const failure = (options.saveFailures ?? [])[0]
          return { directory, runId, sessionID: null, job: { status: "completed" }, delivery: failure ? { status: "failed", failure } : { status: "saved" } }
        },
        onRunState: () => () => {},
        trackRun: async () => ({ ok: true }),
        subscribe: async () => ({ ok: true }),
        unsubscribe: async () => ({ ok: true }),
        onEvent: (handler: typeof event) => {
          event = handler
          return () => {}
        },
        openBillingPage: async () => {},
      },
    }),
  })
  const host = document.createElement("div")
  document.body.append(host)
  disposers.push(
    runtime.render(
      () =>
        runtime.createComponent(runtime.CloudFormBox, {
          ...(options.entryId ? { entryId: options.entryId } : {}),
          spec: options.spec,
          ready: options.ready ?? true,
          ...(options.recovering ? { recovering: true } : {}),
        }),
      host,
    ),
  )
  return {
    envelopes,
    dirs,
    reads,
    statusCalls,
    pickerCalls,
    uploads,
    send: (name: string, jobId = accepted.job_id) => event?.({ jobId, event: name, data: {}, id: "9" }),
  }
}
const inputButton = () => document.querySelector<HTMLButtonElement>("[data-cloud-input]")
/** ADR-057:带原因的禁用不用原生 disabled(读不到原因),而是 aria-disabled;两种都算「点不了」。 */
const off = (button: HTMLButtonElement) => button.disabled || button.getAttribute("aria-disabled") === "true"
/** office-report 无随包条目:以 docs 条目为底、换成它自己的契约(正文 + 由目录身份决定的格式)。 */
const officeSpec = () => ({
  ...legacySpecOf("cloud:docs"),
  pipelineKind: "office-report",
  inputContract: [
    { field: "input.topic", description: "文件要写什么、给谁看。", required: true },
    { field: "input.format", description: "docx、xlsx 或 pptx。", required: true },
  ],
}) as CloudPipelineSpec
const typeInto = (value: string) => {
  const input = document.querySelector<HTMLTextAreaElement>("textarea")!
  input.value = value
  input.dispatchEvent(new Event("input", { bubbles: true }))
}
const buttonByText = (label: string) =>
  Array.from(document.querySelectorAll<HTMLButtonElement>("button")).find((button) => button.textContent === label)

describe("REQ-235 AC2 legacy pipeline entries keep their behaviour inside CloudFormBox", () => {
  test.each([
    ["research", "cloud:research", "research", { question: "Synthetic input" }, { finalAnswer: "Research answer" }, "Research answer"],
    ["docs", "cloud:docs", "docs", { code: "Synthetic input" }, { docs: "# Docs answer" }, "# Docs answer"],
    ["word", "cloud:word", "office-report", { topic: "Synthetic input", format: "docx" }, {}, ""],
    ["excel", "cloud:excel", "office-report", { topic: "Synthetic input", format: "xlsx" }, {}, ""],
    ["powerpoint", "cloud:powerpoint", "office-report", { topic: "Synthetic input", format: "pptx" }, {}, ""],
  ] as const)("%s: exact envelope, input gating, dispatched with the results folder, result and artifacts", async (_name, entryId, kind, input, result, text) => {
    const spec = kind === "office-report" ? officeSpec() : legacySpecOf(entryId)
    const harness = mountLegacy({ spec, entryId, result, savedFiles: ["artifacts/output.bin", "contract.json"] })
    expect(off(inputButton()!)).toBe(true)
    typeInto("   ")
    expect(off(inputButton()!)).toBe(true)
    typeInto("  Synthetic input  ")
    expect(off(inputButton()!)).toBe(false)
    inputButton()!.click()
    await flush()
    await flush()
    expect(harness.pickerCalls).toEqual([{ title: zh["codepuppy.ext.cloudPickResults"] }])
    expect(harness.envelopes).toEqual([
      { autonomy: "pipeline", kind, input, budget: spec.budgetDefaults, constraints: { network: "restricted" } },
    ])
    expect(off(inputButton()!)).toBe(true)
    harness.send("job.completed")
    await flush()
    await flush()
    expect(harness.statusCalls).toEqual([accepted.job_id])
    expect(harness.dirs).toEqual(["/synthetic/results"])
    expect(harness.reads).toEqual([["/synthetic/results", accepted.job_id]])
    expect(document.querySelector("[data-cloud-result]")?.textContent ?? "").toBe(text)
    expect(Array.from(document.querySelectorAll("[data-cloud-file]")).map((node) => node.textContent)).toEqual(["artifacts/output.bin"])
    expect(document.body.textContent).toContain(zh["codepuppy.ext.cloudDone"])
  })

  test("office-report without one of the three Office identities stays disabled", async () => {
    const harness = mountLegacy({ spec: officeSpec(), entryId: "cloud:office-unknown" })
    typeInto("Quarterly report")
    expect(off(inputButton()!)).toBe(true)
    inputButton()!.click()
    await flush()
    expect(harness.envelopes).toEqual([])
  })

  test("a cancelled results-folder pick sends nothing and returns to idle", async () => {
    const harness = mountLegacy({ spec: legacySpecOf("cloud:research"), entryId: "cloud:research", picked: [] })
    typeInto("Synthetic input")
    inputButton()!.click()
    await flush()
    expect(harness.envelopes).toEqual([])
    expect(off(inputButton()!)).toBe(false)
    expect(inputButton()!.textContent).toBe(zh["codepuppy.ext.cloudStart"])
  })

  // #1897:失败终态不再由界面落盘(主进程 tracker 照常处理);界面只说原因,不等交付态。
  test("a failed terminal says why and does not wait for a delivery", async () => {
    const harness = mountLegacy({ spec: legacySpecOf("cloud:research"), entryId: "cloud:research" })
    typeInto("Synthetic input")
    inputButton()!.click()
    await flush()
    await flush()
    harness.send("job.failed")
    await flush()
    await flush()
    expect(harness.dirs).toEqual(["/synthetic/results"])
    expect(harness.reads).toEqual([])
    expect(document.body.textContent).not.toContain(zh["codepuppy.ext.cloudDone"])
    expect(document.querySelector(".codepuppy-ext-card-err")?.textContent).toBe(zh["codepuppy.ext.cloudRunFailed"])
  })

  // REQ-236 #1551 AC2:定制中心表单读主进程 tracker 的交付态(#1897 起不再经 cloud-save-run)—— 产物没齐不报「完成」。
  test("#1551 a completed job whose artifacts did not all land is not reported as done", async () => {
    const harness = mountLegacy({
      spec: legacySpecOf("cloud:research"),
      entryId: "cloud:research",
      savedFiles: [],
      saveFailures: [{ scope: "download", artifactId: "art_1", code: "network" }],
    })
    typeInto("Synthetic input")
    inputButton()!.click()
    await flush()
    await flush()
    harness.send("job.completed")
    await flush()
    await flush()
    expect(harness.reads).toHaveLength(1)
    expect(document.body.textContent).not.toContain(zh["codepuppy.ext.cloudDone"])
    expect(document.querySelector(".codepuppy-ext-card-err")?.textContent).toBe(zh["codepuppy.ext.cloudSaveFailed"])
  })

  test("events for another job id are ignored", async () => {
    const harness = mountLegacy({ spec: legacySpecOf("cloud:research"), entryId: "cloud:research" })
    typeInto("Synthetic input")
    inputButton()!.click()
    await flush()
    await flush()
    harness.send("job.completed", "job_someone_else")
    await flush()
    expect(harness.reads).toEqual([])
    expect(document.body.textContent).toContain(zh["codepuppy.ext.cloudRunning"])
  })

  test("code-review legacy diff: exact envelope, no result read, no artifact list", async () => {
    const spec = legacySpecOf("cloud:code-review")
    const harness = mountLegacy({ spec, entryId: "cloud:code-review", savedFiles: ["artifacts/review.md"] })
    expect(document.querySelector("textarea")).toBeNull()
    buttonByText(zh["codepuppy.cloud.consent.legacyDiff"])!.click()
    await flush()
    await flush()
    expect(harness.envelopes).toEqual([
      {
        autonomy: "pipeline",
        kind: "code-review",
        input: { diff: legacyDiff },
        budget: spec.budgetDefaults,
        constraints: { network: "restricted" },
      },
    ])
    expect(document.body.textContent).toContain(zh["codepuppy.ext.cloudDiffWorktree"])
    harness.send("job.completed")
    await flush()
    await flush()
    expect(harness.statusCalls).toEqual([])
    expect(harness.dirs).toEqual(["/synthetic/results"])
    expect(harness.reads).toEqual([["/synthetic/results", accepted.job_id]])
    expect(document.querySelectorAll("[data-cloud-file]").length).toBe(0)
    expect(document.querySelector("[data-cloud-result]")).toBeNull()
    expect(document.body.textContent).toContain(zh["codepuppy.ext.cloudDone"])
  })

  test("code-review legacy diff with no changes sends nothing", async () => {
    const harness = mountLegacy({
      spec: legacySpecOf("cloud:code-review"),
      entryId: "cloud:code-review",
      gitDiff: { ok: false, reason: "no-diff" },
    })
    buttonByText(zh["codepuppy.cloud.consent.legacyDiff"])!.click()
    await flush()
    await flush()
    expect(harness.envelopes).toEqual([])
    expect(document.querySelector(".codepuppy-ext-card-err")?.textContent).toBe(zh["codepuppy.ext.cloudNoDiff"])
  })

  // #1897:上传受理后由主进程跟踪(cloud-upload-confirm 回 sent 那一刻);界面只读交付态。
  test("code-review upload: confirmed send closes the dialog and reads the delivery of main's tracked run", async () => {
    const harness = mountLegacy({
      spec: legacySpecOf("cloud:code-review"),
      entryId: "cloud:code-review",
      upload: {
        status: "consent-required",
        requestId: "request-legacy",
        preview: {
          pipeline: "code-review",
          fileCount: 1,
          totalBytes: 10,
          files: [{ path: "src/a.ts", sizeBytes: 10, sensitive: true }],
          findings: [{ kind: "contact", fileCount: 1 }],
          purpose: "artifact.upload",
          retentionClass: "standard",
        },
      },
      confirm: { status: "sent", privacy: "sensitive", directory: "/project", job: accepted },
    })
    buttonByText(zh["codepuppy.cloud.consent.uploadPick"])!.click()
    await flush()
    expect(harness.uploads).toEqual([{ kind: "code-review" }])
    expect(document.querySelector("[role=dialog]")).not.toBeNull()
    const confirm = Array.from(document.querySelectorAll<HTMLButtonElement>("[role=dialog] button")).at(-1)!
    confirm.click()
    await flush()
    await flush()
    expect(document.querySelector("[role=dialog]")).toBeNull()
    expect(document.body.textContent).toContain(zh["codepuppy.ext.cloudRunning"])
    expect(document.body.textContent).not.toContain(zh["codepuppy.cloud.consent.silentPass"])
    harness.send("job.completed")
    await flush()
    await flush()
    expect(harness.reads).toEqual([["/project", accepted.job_id]])
    expect(harness.envelopes).toEqual([])
  })

  test.each([
    [false, "codepuppy.ext.cloudNeedPlatformNote"],
    [true, "codepuppy.ext.cloudRecoveringNote"],
  ] as const)("not ready (recovering=%s) disables every dispatch control and says why", (recovering, note) => {
    mountLegacy({ spec: legacySpecOf("cloud:code-review"), entryId: "cloud:code-review", ready: false, recovering })
    expect(buttonByText(zh["codepuppy.cloud.consent.uploadPick"])!.disabled).toBe(true)
    expect(buttonByText(zh["codepuppy.cloud.consent.legacyDiff"])!.disabled).toBe(true)
    expect(document.body.textContent).toContain(zh[note])
    document.body.replaceChildren()
    mountLegacy({ spec: legacySpecOf("cloud:research"), entryId: "cloud:research", ready: false, recovering })
    typeInto("Synthetic input")
    expect(off(inputButton()!)).toBe(true)
  })
})

// DESIGN-v033-plugins-preview-office §4.6 / R9(`#1945`):旧式管线条目的文本字段只由 inputContract 生成。
describe("#1945 legacy pipeline text fields follow the input contract", () => {
  const fieldKeys = () => Array.from(document.querySelectorAll("[data-cloud-text-field]"), (node) => node.getAttribute("data-cloud-text-field"))
  const fieldText = (key: string, selector: string) => document.querySelector(`[data-cloud-text-field="${key}"] ${selector}`)?.textContent?.replace("*", "").trim()
  const typeIn = (key: string, value: string) => {
    const element = document.querySelector<HTMLTextAreaElement>(`[data-cloud-text-field="${key}"] textarea`)!
    element.value = value
    element.dispatchEvent(new Event("input", { bubbles: true }))
  }
  const reason = () => {
    const id = inputButton()!.getAttribute("aria-describedby")
    return id ? document.getElementById(id)?.textContent : undefined
  }

  test("docs: one field per contract entry with a natural label and its description; keys drop input.; an empty optional field is left out", async () => {
    const spec = legacySpecOf("cloud:docs")
    expect(spec.inputContract.map((item) => item.field)).toEqual(["input.code", "input.type"])
    const harness = mountLegacy({ spec, entryId: "cloud:docs" })
    expect(fieldKeys()).toEqual(["code", "type"])
    expect(fieldText("code", ".ui-label")).toBe(zh["codepuppy.ext.cloudCode"])
    expect(fieldText("type", ".ui-label")).toBe(zh["codepuppy.ext.cloudDocType"])
    expect(fieldText("code", ".ui-hint")).toBe(spec.inputContract[0]!.description)
    expect(fieldText("type", ".ui-hint")).toBe(spec.inputContract[1]!.description)
    // 必填为空:按钮禁用并给出 ADR-057 的禁用原因(键盘与指针都读得到)。
    expect(off(inputButton()!)).toBe(true)
    expect(reason()).toBe(zh["codepuppy.ext.cloudFieldRequired"].replace("{{name}}", zh["codepuppy.ext.cloudCode"]))
    typeIn("code", "  const answer = 42  ")
    expect(off(inputButton()!)).toBe(false)
    inputButton()!.click()
    await flush()
    await flush()
    expect(harness.envelopes.map((envelope) => envelope.input)).toEqual([{ code: "const answer = 42" }])
  })

  test("docs: a filled optional field is sent under its own key", async () => {
    const harness = mountLegacy({ spec: legacySpecOf("cloud:docs"), entryId: "cloud:docs" })
    typeIn("code", "const answer = 42")
    typeIn("type", " api ")
    inputButton()!.click()
    await flush()
    await flush()
    expect(harness.envelopes.map((envelope) => envelope.input)).toEqual([{ code: "const answer = 42", type: "api" }])
  })

  test("a field without the input. prefix keeps its key; a key with no label in the dictionary shows the key itself", async () => {
    const spec = {
      ...legacySpecOf("cloud:research"),
      inputContract: [
        { field: "question", description: "要调研什么。", required: true },
        { field: "input.audience", description: "写给谁看。" },
      ],
    } as CloudPipelineSpec
    const harness = mountLegacy({ spec, entryId: "cloud:research" })
    expect(fieldKeys()).toEqual(["question", "audience"])
    expect(fieldText("question", ".ui-label")).toBe(zh["codepuppy.ext.cloudQuestion"])
    expect(fieldText("audience", ".ui-label")).toBe("audience")
    typeIn("question", "Which runtime?")
    typeIn("audience", "maintainers")
    inputButton()!.click()
    await flush()
    await flush()
    expect(harness.envelopes.map((envelope) => envelope.input)).toEqual([{ question: "Which runtime?", audience: "maintainers" }])
  })

  test("office-report renders the contract's text fields but no format box; the format comes from the catalog identity", async () => {
    const harness = mountLegacy({ spec: officeSpec(), entryId: "cloud:excel" })
    expect(fieldKeys()).toEqual(["topic"])
    expect(fieldText("topic", ".ui-label")).toBe(zh["codepuppy.ext.cloudTopic"])
    typeIn("topic", "Quarterly numbers")
    inputButton()!.click()
    await flush()
    await flush()
    expect(harness.envelopes.map((envelope) => envelope.input)).toEqual([{ topic: "Quarterly numbers", format: "xlsx" }])
  })

  test("code-review keeps its change / file pickers and renders no text field for input.diff", () => {
    const spec = legacySpecOf("cloud:code-review")
    expect(spec.inputContract.map((item) => item.field)).toContain("input.diff")
    mountLegacy({ spec, entryId: "cloud:code-review" })
    expect(fieldKeys()).toEqual([])
    expect(buttonByText(zh["codepuppy.cloud.consent.uploadPick"])).toBeInstanceOf(HTMLButtonElement)
    expect(buttonByText(zh["codepuppy.cloud.consent.legacyDiff"])).toBeInstanceOf(HTMLButtonElement)
  })
})
