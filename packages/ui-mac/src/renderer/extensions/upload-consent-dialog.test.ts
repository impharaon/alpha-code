import { GlobalRegistrator } from "@happy-dom/global-registrator"
import { afterAll, afterEach, beforeEach, describe, expect, test } from "bun:test"
import solidPlugin from "vite-plugin-solid"
import { mkdtempSync, rmSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { pathToFileURL } from "node:url"
import { build } from "vite"
import { decodeContract } from "@codepuppy/contracts-consumer"
import type { createComponent, createRoot } from "solid-js"
import type { render } from "solid-js/web"
import type { CloudJobEnvelope, CloudUploadResult, UploadPreview } from "../../preload/types"
import type { UploadConsentDialog } from "./upload-consent-dialog"
import type { CloudFormBox } from "./cloud-form-box"
import type { createInstallConfirm } from "./install-confirm"
import type { ExtensionDetail, InstalledPackageDetail } from "./extension-detail"
import type { CatalogEntry, CloudPipelineSpec } from "./catalog-types"
import { rendererCatalogFixture } from "../../../test-fixtures/catalog-v2/fixture"
const bundledCatalog = await rendererCatalogFixture()
import { dict as zh } from "../i18n/zh"
import { PROJECT_HIDDEN_DIR } from "../../../../ext/host/shared/project-hidden-dir"

type Runtime = {
  VideoUploadDialog: typeof import("./video-upload-dialog").VideoUploadDialog
  publishActiveSessionIdentity: typeof import("../codepuppy-ui/active-session-directory").publishActiveSessionIdentity
  createComponent: typeof createComponent
  createRoot: typeof createRoot
  createInstallConfirm: typeof createInstallConfirm
  InstalledPackageDetail: typeof InstalledPackageDetail
  render: typeof render
  UploadConsentDialog: typeof UploadConsentDialog
  CloudFormBox: typeof CloudFormBox
  ExtensionDetail: typeof ExtensionDetail
}

const runtimeDirectory = mkdtempSync(join(tmpdir(), "codepuppy-upload-consent-render-"))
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
    emptyOutDir: true,
    outDir: runtimeDirectory,
    lib: {
      entry: join(import.meta.dir, "upload-consent-test-runtime.ts"),
      formats: ["es"],
      fileName: () => "upload-consent-test-runtime.js",
    },
    rollupOptions: { output: { inlineDynamicImports: true } },
  },
})

const disposers: Array<() => void> = []

// alpha-code#1686:发送框以 ready=true 挂载时会订阅登录现值并取提交前预检。本文件的用例不测预检:
// 登录现值给一个已登录态,预检一律回「查不到」(不显示任何东西,预留行照旧),既有断言的语义不变。
const withPreflightStubs = <T extends { auth?: object; cloud?: object }>(api: T) => ({
  ...api,
  auth: { subscribe: () => () => {}, getState: async () => ({ status: "logged-in", mode: "platform", platformStatus: "ready" }), ...api.auth },
  cloud: { accountStatus: async () => ({ error: "network" }), ...api.cloud },
})
GlobalRegistrator.register()
const runtime = (await import(pathToFileURL(join(runtimeDirectory, "upload-consent-test-runtime.js")).href)) as Runtime

const preview: UploadPreview = {
  pipeline: "code-review",
  fileCount: 2,
  totalBytes: 1550,
  files: [
    { path: "src/contact.ts", sizeBytes: 1500, sensitive: true },
    { path: "src/clean.ts", sizeBytes: 50, sensitive: false },
  ],
  findings: [
    { kind: "contact", fileCount: 1 },
    { kind: "credential", fileCount: 1 },
  ],
  purpose: "artifact.upload",
  retentionClass: "standard",
}

beforeEach(() => document.body.replaceChildren())
afterEach(() => disposers.splice(0).reverse().forEach((dispose) => dispose()))
afterAll(async () => {
  await GlobalRegistrator.unregister()
  rmSync(runtimeDirectory, { recursive: true, force: true })
})

async function flush() {
  await Promise.resolve()
  await Promise.resolve()
  await new Promise((resolve) => setTimeout(resolve, 0))
}

function mount(options: { busy?: boolean; onCancel?: () => void; onConfirm?: () => void; preview?: UploadPreview } = {}) {
  const host = document.createElement("div")
  document.body.append(host)
  disposers.push(
    runtime.render(
      () =>
        runtime.createComponent(runtime.UploadConsentDialog, {
          state: { requestId: "request-1", preview: options.preview ?? preview },
          busy: options.busy ?? false,
          onCancel: options.onCancel ?? (() => {}),
          onConfirm: options.onConfirm ?? (() => {}),
        }),
      host,
    ),
  )
}

const spec: CloudPipelineSpec = {
  kind: "cloud",
  pipelineKind: "code-review",
  inputContract: [],
  budgetDefaults: { max_iter: 5, max_tokens: 10_000, max_wall_clock_sec: 60 },
  budgetLimits: { max_iter: 10, max_tokens: 20_000, max_wall_clock_sec: 120 },
  tier: "pipeline",
  upstreamData: [],
}

function mountDispatch(result: CloudUploadResult) {
  Object.defineProperty(window, "api", {
    configurable: true,
    value: withPreflightStubs({
      cloud: {
        upload: async () => result,
        confirmUpload: async () => result,
        cancelUpload: async () => ({ status: "cancelled" }),
        subscribe: async () => ({ ok: true }),
        unsubscribe: async () => ({ ok: true }),
        onEvent: () => () => {},
        getRunState: async (directory: string, runId: string) => ({ directory, runId, sessionID: null, job: { status: "completed" }, delivery: { status: "saved" } }),
        onRunState: () => () => {},
        trackRun: async () => ({ ok: true }),
      },
    }),
  })
  const host = document.createElement("div")
  document.body.append(host)
  disposers.push(
    runtime.render(
      () => runtime.createComponent(runtime.CloudFormBox, { spec, ready: true }),
      host,
    ),
  )
}

describe("approved explicit-upload consent dialog harness", () => {
  test("renders protected findings bounded scope purpose retention and expandable file preview", async () => {
    mount()
    await flush()

    const dialog = document.querySelector("[role=dialog]")
    expect(dialog?.textContent).toContain(zh["codepuppy.cloud.consent.title"])
    expect(dialog?.textContent).toContain("2 个文件，共 1.5 KB")
    expect(dialog?.textContent).toContain(zh["codepuppy.cloud.consent.purposeLabel"])
    expect(dialog?.textContent).toContain(zh["codepuppy.cloud.consent.retentionLabel"])
    expect(document.querySelectorAll(".codepuppy-upl-file")).toHaveLength(0)

    document.querySelector<HTMLButtonElement>(".codepuppy-upl-more")!.click()
    await flush()
    expect(document.querySelectorAll(".codepuppy-upl-file")).toHaveLength(2)
    expect(document.querySelector(".codepuppy-upl-file[data-flag]")?.textContent).toContain("src/contact.ts")
    expect(document.querySelectorAll(".codepuppy-upl-file .chip")).toHaveLength(1)
  })

  test("cancel is the safe autofocus action and Escape backdrop and button all cancel", async () => {
    let cancellations = 0
    mount({ onCancel: () => cancellations++ })
    await flush()

    const cancel = document.querySelector<HTMLButtonElement>('.a-btn[data-variant="ghost"]')!
    expect(document.activeElement).toBe(cancel)
    cancel.click()
    document.querySelector<HTMLElement>(".a-dialog-backdrop")!.click()
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }))
    expect(cancellations).toBe(3)
  })

  test("busy confirmation is loading and cannot dismiss or double-submit", async () => {
    let cancellations = 0
    let confirmations = 0
    mount({ busy: true, onCancel: () => cancellations++, onConfirm: () => confirmations++ })
    await flush()

    const primary = document.querySelector<HTMLButtonElement>('.a-btn[data-variant="primary"]')!
    expect(primary.disabled).toBe(true)
    expect(primary.getAttribute("aria-busy")).toBe("true")
    primary.click()
    document.querySelector<HTMLElement>(".a-dialog-backdrop")!.click()
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }))
    expect(confirmations).toBe(0)
    expect(cancellations).toBe(0)
  })
})

// ---- #400(REQ-109 AC4 桌面半场):取消要拿到服务端可判定结果才改显示,cancelling ≠ cancelled ----

type CancelResult =
  | { schema_version: 1; job_id: string; status: string; accepted: boolean }
  | { error: string }

function mountRunningJob(options: { cancel: () => Promise<CancelResult> }) {
  let pushEvent: ((payload: { jobId: string; event: string; data: unknown }) => void) | undefined
  const cancelCalls: string[] = []
  Object.defineProperty(window, "api", {
    configurable: true,
    value: withPreflightStubs({
      cloud: {
        upload: async () => ({
          status: "sent",
          privacy: "clear",
          directory: "/project",
          job: {
            schema_version: 1,
            job_id: "job_cancelme",
            status: "queued",
            autonomy: "pipeline",
            kind: "code-review",
            urls: { status: "/status", events: "/events", result: "/result" },
          },
        }),
        confirmUpload: async () => ({ status: "cancelled" }),
        cancelUpload: async () => ({ status: "cancelled" }),
        status: async () => ({ ...statusFixture, status: "cancelled" }),
        cancel: async (jobId: string) => {
          cancelCalls.push(jobId)
          return options.cancel()
        },
        subscribe: async () => ({ ok: true }),
        unsubscribe: async () => ({ ok: true }),
        onEvent: (handler: (payload: { jobId: string; event: string; data: unknown }) => void) => {
          pushEvent = handler
          return () => {}
        },
        getRunState: async (directory: string, runId: string) => ({ directory, runId, sessionID: null, job: { status: "completed" }, delivery: { status: "saved" } }),
        onRunState: () => () => {},
        trackRun: async () => ({ ok: true }),
      },
    }),
  })
  const host = document.createElement("div")
  document.body.append(host)
  disposers.push(
    runtime.render(() => runtime.createComponent(runtime.CloudFormBox, { spec, ready: true }), host),
  )
  return { cancelCalls, sse: (event: string) => pushEvent?.({ jobId: "job_cancelme", event, data: {} }) }
}

const cancelButton = () => document.querySelector<HTMLButtonElement>("button[data-cancel-job]")

describe("#400 cancel semantics: server-decidable result, never optimistic", () => {
  test("accepted cancel shows CANCELLING (not cancelled) until the SSE terminal closes it", async () => {
    const harness = mountRunningJob({
      cancel: async () => ({ schema_version: 1, job_id: "job_cancelme", status: "cancelling", accepted: true }),
    })
    document.querySelector<HTMLButtonElement>('.codepuppy-ext-add[data-variant="primary"]')!.click()
    await flush()

    // running:取消入口在,任何取消 UI 未出现。
    expect(cancelButton()).not.toBeNull()
    cancelButton()!.click()
    await flush()

    // 服务端受理 → 显示「正在取消」;绝不显示已完成/已取消的终态文案,也不显示任务失败。
    expect(harness.cancelCalls).toEqual(["job_cancelme"])
    expect(document.querySelector("[data-cancelling]")?.textContent).toBe(zh["codepuppy.ext.cloudCancelling"])
    expect(cancelButton()).toBeNull()
    expect(document.body.textContent).not.toContain(zh["codepuppy.ext.cloudDone"])
    expect(document.body.textContent).not.toContain(zh["codepuppy.ext.cloudRunFailed"])

    // 终态只能由服务端事实(SSE job.cancelled)驱动。
    harness.sse("job.cancelled")
    await flush()
    expect(document.body.textContent).toContain(zh["codepuppy.ext.cloudRunFailed"])
    expect(document.querySelector("[data-cancelling]")).toBeNull()
  })

  test("a rejected cancel (already terminal) says so and does NOT pretend the job stopped", async () => {
    mountRunningJob({
      cancel: async () => ({ schema_version: 1, job_id: "job_cancelme", status: "completed", accepted: false }),
    })
    document.querySelector<HTMLButtonElement>('.codepuppy-ext-add[data-variant="primary"]')!.click()
    await flush()
    cancelButton()!.click()
    await flush()

    expect(document.body.textContent).toContain(zh["codepuppy.ext.cloudCancelRejected"])
    expect(document.querySelector("[data-cancelling]")).toBeNull()
    // 运行显示保持由服务端事实驱动 —— 没有任何本地编造的 cancelled。
    expect(document.body.textContent).toContain(zh["codepuppy.ext.cloudRunning"])
  })

  test("a transport failure keeps the cancel entry available instead of faking any cancel state", async () => {
    mountRunningJob({ cancel: async () => ({ error: "network" }) })
    document.querySelector<HTMLButtonElement>('.codepuppy-ext-add[data-variant="primary"]')!.click()
    await flush()
    cancelButton()!.click()
    await flush()

    expect(document.body.textContent).toContain(zh["codepuppy.ext.cloudErrNetwork"])
    expect(document.querySelector("[data-cancelling]")).toBeNull()
    expect(cancelButton()).not.toBeNull()
    expect(cancelButton()!.disabled).toBe(false)
  })
})

describe("four approved upload UI outcomes", () => {
  test("sensitive opens the preview dialog", async () => {
    mountDispatch({ status: "consent-required", requestId: "request-1", preview })
    document.querySelector<HTMLButtonElement>('.codepuppy-ext-add[data-variant="primary"]')!.click()
    await flush()
    expect(document.querySelector("[role=dialog]")).not.toBeNull()
  })

  test("non-sensitive is silent and shows the non-blocking transparency line", async () => {
    mountDispatch({
      status: "sent",
      privacy: "clear",
      directory: "/project",
      job: {
        schema_version: 1,
        job_id: "job_clear",
        status: "queued",
        autonomy: "pipeline",
        kind: "code-review",
        urls: { status: "/status", events: "/events", result: "/result" },
      },
    })
    document.querySelector<HTMLButtonElement>('.codepuppy-ext-add[data-variant="primary"]')!.click()
    await flush()
    expect(document.querySelector("[role=dialog]")).toBeNull()
    expect(document.body.textContent).toContain(zh["codepuppy.cloud.consent.silentPass"])
  })

  test("cancelled returns to neutral without dialog or inline error", async () => {
    mountDispatch({ status: "cancelled" })
    document.querySelector<HTMLButtonElement>('.codepuppy-ext-add[data-variant="primary"]')!.click()
    await flush()
    expect(document.querySelector("[role=dialog]")).toBeNull()
    expect(document.querySelector(".codepuppy-ext-card-err")).toBeNull()
  })

  test("failure closes the dialog surface and renders an inline error", async () => {
    mountDispatch({ status: "failed", error: "upload-consent-issuance-failed" })
    document.querySelector<HTMLButtonElement>('.codepuppy-ext-add[data-variant="primary"]')!.click()
    await flush()
    expect(document.querySelector("[role=dialog]")).toBeNull()
    expect(document.querySelector(".codepuppy-ext-card-err")?.textContent).toContain(zh["codepuppy.cloud.consent.errToken"])
  })

  // #1508: unknown platform outcomes stay distinct from local refusal (nothing sent).
  test("unknown platform send result asks the user to check task status", async () => {
    mountDispatch({ status: "failed", error: "upload_reserved_input" })
    document.querySelector<HTMLButtonElement>('.codepuppy-ext-add[data-variant="primary"]')!.click()
    await flush()
    const err = document.querySelector(".codepuppy-ext-card-err")?.textContent ?? ""
    expect(err).toBe(zh["codepuppy.ext.cloudUnknownUpload"])
    expect(err).not.toContain("upload_reserved_input")
    expect(err).not.toContain(zh["codepuppy.cloud.consent.errScope"])
  })

  test("another unknown platform result never claims nothing was sent", async () => {
    mountDispatch({ status: "failed", error: "upload_consent_replayed" })
    document.querySelector<HTMLButtonElement>('.codepuppy-ext-add[data-variant="primary"]')!.click()
    await flush()
    const err = document.querySelector(".codepuppy-ext-card-err")?.textContent ?? ""
    expect(err).toBe(zh["codepuppy.ext.cloudUnknownUpload"])
    expect(err).not.toContain("upload_consent_replayed")
    expect(err).not.toContain(zh["codepuppy.cloud.consent.errScope"])
  })

  // [#940] 反向判据:本地准入码(`upload-` 前缀 kebab)仍然给人话「范围」文案、裸码不上屏 ——
  // 一个「什么都原样透出」的恒显实现能过上面两条正向,但过不了这条。
  test("a local admission code still renders the scope message, never the raw code", async () => {
    mountDispatch({ status: "failed", error: "upload-main-gate-required" })
    document.querySelector<HTMLButtonElement>('.codepuppy-ext-add[data-variant="primary"]')!.click()
    await flush()
    const err = document.querySelector(".codepuppy-ext-card-err")?.textContent ?? ""
    expect(err).toContain(zh["codepuppy.cloud.consent.errScope"])
    expect(err).not.toContain("upload-main-gate-required")
  })
})

// Server shapes come from the pinned producer corpus, not a handwritten HTTP payload.
// Input/result contents below are synthetic; fields match gateway/src/pipelines.ts researchRun/docsRun.
const producer = join(import.meta.dir, "../../../../codepuppy-contracts-consumer/vendor/alpha-platform/contracts/v1/fixtures/producer")
const requestFixture = (await Bun.file(join(producer, "cloud-job-request.json")).json()).value
const acceptedFixture = (await Bun.file(join(producer, "cloud-job-accepted.json")).json()).value
const statusFixture = (await Bun.file(join(producer, "cloud-job-status.json")).json()).value

function mountCloudEntry(id: string, kind: CloudPipelineSpec["pipelineKind"], result: unknown) {
  const entry = {
    ...bundledCatalog.entries.find((entry) => entry.id === (kind === "office-report" ? "cloud:docs" : id))!,
    id,
    displayName: id,
    // §4.6 / R9:文本字段只由 inputContract 生成 —— 每种任务带上它自己的契约。
    installSpec: { ...spec, pipelineKind: kind, inputContract: [{ field: kind === "research" ? "input.question" : kind === "docs" ? "input.code" : "input.topic", description: "", required: true }] },
  } as CatalogEntry
  const envelopes: CloudJobEnvelope[] = []
  const reads: unknown[][] = []
  const opened: string[] = []
  let event: ((payload: { jobId: string; event: string; data: unknown }) => void) | undefined
  Object.defineProperty(window, "api", {
    configurable: true,
    value: withPreflightStubs({
      openDirectoryPicker: async () => ["/results"],
      openPath: async (path: string) => { opened.push(path) },
      runArtifacts: {
        list: async () => ({
          ok: true,
          entries: (kind === "office-report" ? [`artifacts/output.${id === "cloud:word" ? "docx" : id === "cloud:excel" ? "xlsx" : "pptx"}`] : []).map((savedPath) => ({ local: { savedPath } })),
        }),
      },
      cloud: {
        dispatch: async (envelope: CloudJobEnvelope) => {
          envelopes.push(envelope)
          return { ...acceptedFixture, kind }
        },
        gitDiff: async () => ({ ok: true, diff: requestFixture.input.diff, source: "worktree" }),
        status: async () => ({ ...statusFixture, job_id: acceptedFixture.job_id, kind, result }),
        subscribe: async () => ({ ok: true }),
        unsubscribe: async () => ({ ok: true }),
        onEvent: (handler: typeof event) => { event = handler; return () => {} },
        // #1897:受理即由主进程跟踪;界面只读 tracker 的交付态,产物从本机清单读。
        getRunState: async (directory: string, runId: string) => {
          reads.push([directory, runId])
          return { directory, runId, sessionID: null, job: { status: "completed" }, delivery: { status: "saved" } }
        },
        onRunState: () => () => {},
        trackRun: async () => ({ ok: true }),
      },
    }),
  })
  const host = document.createElement("div")
  document.body.append(host)
  disposers.push(runtime.render(() => runtime.createComponent(runtime.ExtensionDetail, {
    target: { kind: "entry", entry },
    ext: { store: { mcp: {}, receipts: [] }, isInstalled: () => false } as unknown as Parameters<typeof ExtensionDetail>[0]["ext"],
    catalogVersion: bundledCatalog.version, byId: () => undefined, busy: () => null, crumb: "Cloud",
    onBack: () => {}, onInstall: () => {}, onUninstall: () => {}, onOpenEntry: () => {},
    onPackageAction: async () => undefined, cloudReady: () => true,
    curationStatus: () => ({ kind: "uncurated" }), nowIso: () => "2026-10-12T00:00:00Z",
    onToggleState: async () => {}, sessionViewFor: () => ({ on: false, textKey: "codepuppy.ext.sessionOffRow", tone: "muted" }),
    sessionAvailable: () => false, sessionBusyFor: () => false, onSessionToggle: async () => {},
  }), host))
  return {
    envelopes, reads, opened,
    sse: (name: string) => event?.({ jobId: acceptedFixture.job_id, event: name, data: {} }),
  }
}

describe("#1509 customization center cloud entries", () => {
  test.each([
    ["research", "question", { finalAnswer: "Research result\nSources: https://example.com" }],
    ["docs", "code", { docs: "# Generated README\nUsage example" }],
  ] as const)("AC1 %s detail dispatches producer-shaped input and displays/copies the final text", async (kind, field, result) => {
    const harness = mountCloudEntry(`cloud:${kind}`, kind, result)
    const input = document.querySelector<HTMLTextAreaElement>("textarea")
    expect(input).not.toBeNull()
    const button = document.querySelector<HTMLButtonElement>("[data-cloud-input]")!
    expect(button.getAttribute("aria-disabled")).toBe("true")
    input!.value = "  Input for the cloud task  "
    input!.dispatchEvent(new Event("input", { bubbles: true }))
    // 带禁用原因的按钮与不带原因的按钮外层不同(ADR-057 的原因提示包着它),填好之后重新取一次。
    document.querySelector<HTMLButtonElement>("[data-cloud-input]")!.click()
    await flush()
    expect(harness.envelopes).toHaveLength(1)
    expect(harness.envelopes[0]).toMatchObject({ autonomy: requestFixture.autonomy, kind, input: { [field]: "Input for the cloud task" } })
    expect(decodeContract("CloudJobRequestV1", { ...requestFixture, ...harness.envelopes[0] }, "cloud-http").kind).toBe(kind)
    harness.sse("workflow.step.completed")
    await flush()
    expect(document.querySelector("[data-live]")?.textContent).toContain(zh["codepuppy.ext.cloudProgress"])
    harness.sse("job.completed")
    await flush()
    const text = "finalAnswer" in result ? result.finalAnswer : result.docs
    expect(document.querySelector("[data-cloud-result]")?.textContent).toBe(text)
    document.querySelector<HTMLButtonElement>("[data-copy-cloud-result]")!.click()
    await flush()
    expect(await navigator.clipboard.readText()).toBe(text)
    expect(harness.reads[0]).toEqual(["/results", acceptedFixture.job_id])
    expect(document.body.textContent).toContain(zh["codepuppy.ext.cloudDone"])
    expect(document.body.textContent).not.toContain(zh["codepuppy.cloud.consent.legacyDiff"])
  })

  test.each([
    ["word", "docx"], ["excel", "xlsx"], ["powerpoint", "pptx"],
  ])("AC2 %s detail sends explicit %s and opens the downloaded file", async (name, format) => {
    const harness = mountCloudEntry(`cloud:${name}`, "office-report", {})
    const input = document.querySelector<HTMLTextAreaElement>("textarea")!
    expect(input).not.toBeNull()
    input.value = "Quarterly report"
    input.dispatchEvent(new Event("input", { bubbles: true }))
    document.querySelector<HTMLButtonElement>("[data-cloud-input]")!.click()
    await flush()
    expect(harness.envelopes[0]).toMatchObject({ kind: "office-report", input: { topic: "Quarterly report", format } })
    expect(decodeContract("CloudJobRequestV1", { ...requestFixture, ...harness.envelopes[0] }, "cloud-http").input).toEqual({ topic: "Quarterly report", format })
    harness.sse("job.completed")
    await flush()
    expect(harness.reads[0]).toEqual(["/results", acceptedFixture.job_id])
    const file = document.querySelector<HTMLButtonElement>("[data-cloud-file]")!
    expect(file.textContent).toBe(`artifacts/output.${format}`)
    file.click()
    await flush()
    expect(harness.opened).toEqual([`/results/.codepuppy/runs/${acceptedFixture.job_id}/artifacts/output.${format}`])
  })

  test("AC3 code-review retains its diff dispatch and completed run display", async () => {
    const harness = mountCloudEntry("cloud:code-review", "code-review", statusFixture.result)
    expect(document.querySelector("textarea")).toBeNull()
    Array.from(document.querySelectorAll<HTMLButtonElement>("button")).find((button) => button.textContent === zh["codepuppy.cloud.consent.legacyDiff"])!.click()
    await flush()
    expect(harness.envelopes[0]).toMatchObject({ kind: requestFixture.kind, input: requestFixture.input })
    harness.sse("job.completed")
    await flush()
    expect(harness.reads).toHaveLength(1)
    expect(document.body.textContent).toContain(zh["codepuppy.ext.cloudDone"])
    expect(document.querySelector("[data-cloud-result]")).toBeNull()
  })
})

test("package authorization and the installed card display skills without a bundle component entry", async () => {
  const components = [
    { componentId: "bundle:package-root", kind: "bundle", name: "package-root", required: true, desiredState: "enabled" as const },
    { componentId: "skill:source-skill", kind: "skill", name: "source-skill", required: true, desiredState: "enabled" as const },
  ]
  runtime.createRoot(dispose => {
    disposers.push(dispose)
    const confirm = runtime.createInstallConfirm({ install: async () => null, projectDir: () => undefined })
    const state = { view: {}, preview: { plan: { items: components.map(component => ({ ...component, included: true, prerequisites: [] })) } }, finish: () => {} } as unknown as Parameters<typeof confirm.openPackage>[0]
    confirm.openPackage(state)
    expect(confirm.packagePlanIncluded().map(item => item.componentId)).toEqual(["skill:source-skill"])
  })
  // §4.5 / R8:已安装的能力来自包账本(`installedCapabilities`);目录里已经没有这个包(`packageDetail` 为 null)。
  Object.defineProperty(window, "api", { configurable: true, value: { ext: {
    packageAuthorization: async () => ({ ok: true, items: [] }),
    packageDetail: async () => null,
    installedCapabilities: async () => ({ packageId: "claude:package", scope: "global", presentation: { displayName: "Package", version: "1.0.0" },
      components: [{ componentId: "skill:source-skill", kind: "skill", name: "source-skill" }], cloudEntries: [], secretNeeds: [] }),
    // #2000:详情页订阅 main 推来的定制中心变化(设置与版本建议跟着刷新)。
    onHubViewChanged: () => () => {},
  } } })
  const host = document.createElement("div")
  document.body.append(host)
  // #2000:只有从目录装的包,目录里没有它时才说「目录里已没有这个包的说明」;从别处装的包说它自己的那句说明。
  disposers.push(runtime.render(() => runtime.createComponent(runtime.InstalledPackageDetail, {
    pack: { packageId: "claude:package", desiredState: "enabled", installedGraphDigest: "sha256:" + "1".repeat(64), displayName: "Package", rootComponentName: "package-root", version: "1.0.0", origin: "imported-claude", components },
    label: "Package", description: "Package 自己写的说明", ext: { store: { mcp: {}, receipts: [] } } as unknown as Parameters<typeof InstalledPackageDetail>[0]["ext"], menu: undefined, onBack: () => {},
  }), host))
  await flush()
  expect(host.querySelector("[data-package-catalog-gone]")).toBeNull()
  expect(host.textContent).toContain("Package 自己写的说明")
  host.replaceChildren()
  disposers.push(runtime.render(() => runtime.createComponent(runtime.InstalledPackageDetail, {
    pack: { packageId: "claude:package", desiredState: "enabled", installedGraphDigest: "sha256:" + "1".repeat(64), displayName: "Package", rootComponentName: "package-root", version: "1.0.0", origin: "catalog", source: { kind: "catalog" }, components },
    label: "Package", ext: { store: { mcp: {}, receipts: [] } } as unknown as Parameters<typeof InstalledPackageDetail>[0]["ext"], menu: undefined, onBack: () => {},
  }), host))
  await flush()
  // `#1724`:按类型列出名字,不再是「1 个技能」这样的计数。
  const group = host.querySelector('[data-package-component-group="skill"]')!
  expect(host.querySelector('[role="tab"][aria-selected="true"]')?.textContent).toBe("技能1")
  expect(Array.from(group.querySelectorAll("[data-package-component-name]"), node => node.textContent)).toEqual(["source-skill"])
  expect(host.textContent).not.toContain(zh["codepuppy.ext.packageComponentCount"].replace("{{count}}", "1").replace("{{kind}}", zh["codepuppy.ext.tabSkills"]))
  expect(host.querySelector("[data-package-catalog-gone]")?.textContent).toBe(zh["codepuppy.ext.packageCatalogGone"])
})

// ── #1595 定制中心详情页说人话(批准稿 docs/design/2026-10-30-req236-ux-config-pages #cloud-task / #cloud-connector)──

function mountDetail(target: Parameters<typeof ExtensionDetail>[0]["target"], options: { cloudReady?: boolean; onLogin?: () => void } = {}) {
  Object.defineProperty(window, "api", { configurable: true, value: withPreflightStubs({ openDirectoryPicker: async () => [], cloud: {} }) })
  const host = document.createElement("div")
  document.body.append(host)
  disposers.push(runtime.render(() => runtime.createComponent(runtime.ExtensionDetail, {
    target,
    ext: { store: { mcp: {}, receipts: [] }, isInstalled: () => false } as unknown as Parameters<typeof ExtensionDetail>[0]["ext"],
    catalogVersion: bundledCatalog.version, byId: () => undefined, busy: () => null, crumb: "Cloud",
    onBack: () => {}, onInstall: () => {}, onUninstall: () => {}, onOpenEntry: () => {},
    onPackageAction: async () => undefined, cloudReady: () => options.cloudReady ?? true, onLogin: options.onLogin,
    curationStatus: () => ({ kind: "uncurated" }), nowIso: () => "2026-10-30T00:00:00Z",
    onToggleState: async () => {}, sessionViewFor: () => ({ on: false, textKey: "codepuppy.ext.sessionOffRow", tone: "muted" }),
    sessionAvailable: () => false, sessionBusyFor: () => false, onSessionToggle: async () => {},
  }), host))
}

describe("#1595 AC2 云端任务详情首屏:最长运行 / 发送内容 / 结果 / 费用,技术参数进开发者详情", () => {
  const research = () => bundledCatalog.entries.find((entry) => entry.id === "cloud:research")! as unknown as CatalogEntry

  test("首屏是人话,不渲染 iter / tokens / Tier / 任务类型;这些只在「开发者详情」里", async () => {
    mountDetail({ kind: "entry", entry: research() })
    await flush()

    const facts = document.querySelector("[data-codepuppy-cloud-task-facts]")?.textContent ?? ""
    // 「做什么」取条目自身的描述;页头简介不再重复同一段。
    expect(facts).toContain(zh["codepuppy.ext.cloudWhat"])
    expect(facts).toContain(research().description)
    expect(document.querySelector(".codepuppy-ext-dabout") === null).toBe(true)
    for (const label of [zh["codepuppy.ext.cloudMaxRun"], zh["codepuppy.ext.cloudSends"], zh["codepuppy.ext.cloudResult"], zh["codepuppy.ext.cloudCost"]]) {
      expect(facts).toContain(label)
    }
    expect(facts).toContain("约 10 分钟")
    expect(facts).toContain("存到所选文件夹")
    expect(facts).toContain("按用量结算")
    expect(facts).not.toMatch(/iter|tokens|Tier|research/)

    const dev = document.querySelector<HTMLDetailsElement>("details[data-codepuppy-cloud-task-dev]")
    expect(dev !== null).toBe(true)
    expect(dev!.open).toBe(false)
    expect(dev!.querySelector("summary")?.textContent).toBe(zh["codepuppy.timeline.devDetails"])
    expect(dev!.textContent).toContain("research")
    expect(dev!.textContent).toContain("tokens")
    expect(dev!.textContent).toContain("input.question")
  })

  test("最长运行由目录里的秒数换算(1800 秒 ⇒ 约 30 分钟),不是写死的数", async () => {
    const entry = research()
    const spec = entry.installSpec as CloudPipelineSpec
    mountDetail({
      kind: "entry",
      entry: { ...entry, installSpec: { ...spec, budgetDefaults: { ...spec.budgetDefaults, max_wall_clock_sec: 1800 } } } as CatalogEntry,
    })
    await flush()
    expect(document.querySelector("[data-codepuppy-cloud-task-facts]")?.textContent).toContain("约 30 分钟")
  })
})

describe("#1595 AC4 发送框、结果、生效状态与云端错误的文字按批准稿对照表", () => {
  test("zh 文案逐条对照,且不写 .codepuppy/runs 一类目录名", () => {
    const expected: Partial<Record<keyof typeof zh, string>> = {
      "codepuppy.ext.hubStatePending": "待生效",
      "codepuppy.ext.hubReasonWaiting": "对话空闲后自动生效",
      "codepuppy.ext.hubReasonFailed": "上次未能生效",
      "codepuppy.ext.hubReloadNow": "立即生效",
      "codepuppy.ext.hubReloadNowHint": "会打断正在输出的回答",
      "codepuppy.ext.hubReloadNowRefused": "未能生效，请重启应用",
      "codepuppy.cloud.runSaved": "结果已存到本机",
      "codepuppy.ext.cloudInputHint": "离开本页后不再自动保存",
      "codepuppy.ext.cloudDiffSource": "审查范围",
      "codepuppy.ext.cloudDiffWorktree": "未提交的改动",
      "codepuppy.ext.cloudDiffLastCommit": "最近一次提交",
      "codepuppy.ext.cloudDone": "已完成",
      "codepuppy.ext.cloudSaved": "已保存",
      "codepuppy.ext.cloudErrConsentDeclined": "未同意上传，未发送",
      "codepuppy.ext.cloudErrNetwork": "暂时连不上云端服务，稍后重试",
    }
    for (const [key, value] of Object.entries(expected)) expect(zh[key as keyof typeof zh], key).toBe(value)
    for (const key of ["codepuppy.cloud.runSaved", "codepuppy.ext.cloudSub", "codepuppy.ext.cloudInputHint"] as const) {
      expect(zh[key]).not.toContain(PROJECT_HIDDEN_DIR)
    }
  })
})


test("video privacy reuses the original card with its actual purpose and inherited source scope", async () => {
  mount({
    preview: {
      ...preview,
      pipeline: "video-understanding",
      files: [{ path: "project/.ssh/speech.mp4", sizeBytes: 1550, sensitive: true }],
      fileCount: 1,
    },
  })
  const host = document.body
  await flush()
  expect(host.textContent).toContain("视频理解")
  expect(host.textContent).not.toContain("代码审查")
  const expand = host.querySelector(".codepuppy-upl-more") as HTMLButtonElement
  expand.click()
  await flush()
  expect(host.textContent).toContain(".ssh/speech.mp4")
})

test("video upload host reads the active session and uses existing confirm and cancel IPC", async () => {
  const identity = { sessionID: "ses_video", directory: "/project" }
  runtime.publishActiveSessionIdentity(identity)
  const values = [{ requestId: "video-consent", preview: { ...preview, pipeline: "video-understanding" as const } }]
  const uploadRoutes: unknown[] = [],
    confirmed: string[] = [],
    cancelled: string[] = []
  Object.defineProperty(window, "api", {
    configurable: true,
    value: {
      cloud: {
        videoUploads: async (route: unknown) => {
          uploadRoutes.push(route)
          return [...values]
        },
        confirmUpload: async (id: string) => {
          confirmed.push(id)
          values.length = 0
        },
        cancelUpload: async (id: string) => {
          cancelled.push(id)
          values.length = 0
        },
      },
    },
  })
  const host = document.createElement("div")
  document.body.append(host)
  disposers.push(runtime.render(() => runtime.createComponent(runtime.VideoUploadDialog, {}), host))
  await flush()
  expect(uploadRoutes[0]).toEqual(identity)
  expect(document.body.textContent).toContain("视频理解")
  document.body.querySelector<HTMLButtonElement>('.a-btn[data-variant="primary"]')!.click()
  await flush()
  expect(confirmed).toEqual(["video-consent"])
  expect(document.body.querySelector("[role=dialog]")).toBeNull()
  disposers.pop()!()
  values.push({ requestId: "video-cancel", preview: { ...preview, pipeline: "video-understanding" } })
  disposers.push(runtime.render(() => runtime.createComponent(runtime.VideoUploadDialog, {}), host))
  await flush()
  document.body.querySelector<HTMLButtonElement>('.a-btn[data-variant="ghost"]')!.click()
  await flush()
  expect(cancelled).toEqual(["video-cancel"])
  expect(document.body.querySelector("[role=dialog]")).toBeNull()
  runtime.publishActiveSessionIdentity(undefined)
})
