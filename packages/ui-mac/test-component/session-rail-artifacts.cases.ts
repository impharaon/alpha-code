import { transformAsync } from "@babel/core"
import presetTypescript from "@babel/preset-typescript"
import { GlobalRegistrator } from "@happy-dom/global-registrator"
import { afterAll, afterEach, describe, expect, mock, test } from "bun:test"
import presetSolid from "babel-preset-solid"
import { existsSync } from "node:fs"
import type { Part, ToolPart } from "../src/engine-adapter/contract/v1"
import type { SessionMessageWithParts } from "../src/renderer/codepuppy-ui/session-rail/artifacts/local-artifacts"

GlobalRegistrator.register()
const solid = await import("solid-js/dist/solid.js")
mock.module("solid-js", () => solid)
const solidWeb = await import("solid-js/web/dist/web.js")
mock.module("solid-js/web", () => solidWeb)
const solidStore = await import("solid-js/store/dist/store.js")
mock.module("solid-js/store", () => solidStore)

Bun.plugin({
  name: "session-rail-artifacts-component-test",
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

const runtime = await import("../src/renderer/codepuppy-ui/session-rail/artifacts/artifacts-test-runtime")
const i18n = await import("../src/renderer/i18n")
// `#970`:下面两条判据用的信封**不许手写** —— 由真的 downloadArtifactToFile 跑出来。
// 手写信封 = 锚点等于被测对象自己:main 侧把结构槽改坏了,renderer 侧照绿。
// 这两个模块都不牵 solid-js(只用 node:crypto/fs/path),放在 mock.module 之后静态引入是安全的。
const artifactDownload = await import("../src/main/codepuppy-artifact-download")
const artifactDescriptor = await import("../src/shared/cloud-artifact-descriptor")
// `#906`:联动判据用的是**生产**的两半 —— 时间线侧的产物链接解析(artifactLinksOf)与
// 绑定层的换算(bindFocusArtifact)。两个模块都是纯 TS(零 solid/DOM/preload 依赖)。
const timelineModel = await import("../src/renderer/codepuppy-ui/session-timeline/timeline-model")
const timelineIntents = await import("../src/renderer/codepuppy-ui/session-timeline/cards/timeline-intents")
const disposers: Array<() => void> = []

afterEach(() => {
  disposers
    .splice(0)
    .reverse()
    .forEach((dispose) => dispose())
  document.body.replaceChildren()
  delete (window as never as Record<string, unknown>).api
})

afterAll(() => GlobalRegistrator.unregister())

async function flush() {
  await Promise.resolve()
  await Promise.resolve()
}

async function flushTimers() {
  await new Promise((resolve) => setTimeout(resolve, 1))
  await flush()
}

function mount(component: () => unknown) {
  const host = document.createElement("div")
  document.body.append(host)
  disposers.push(solidWeb.render(component as never, host))
  return host
}

function manifestEntry(id: string, name: string) {
  return {
    descriptor: {
      id,
      name,
      size: 5,
      claimedMime: "text/markdown",
      sha256: "0".repeat(64),
      trust: "trusted",
      role: "artifact",
      provenance: { producer: "test", jobId: "job_1" },
      verification: { status: "verified" },
    },
    local: {
      savedPath: `artifacts/${name}`,
      downloadedAt: "2026-07-24T00:00:00Z",
      bytesOnDisk: 5,
      state: "verified",
      warnings: [],
    },
  }
}

const DIR = "/tmp/workspace" // the shell harness identity's directory

type FakeOptions = {
  verify?: (run: string, artifactId: string) => Promise<unknown>
  /** #660 B1: manifest updatedAt per run (missing key = null → id-order fallback). */
  updatedAtByRun?: Record<string, string | null>
  /** #660: cloud.artifacts answer; default is an honest {error} envelope (offline). */
  cloudArtifacts?: (run: string) => unknown
  /** #660: cloud.downloadArtifact answer; default fails with a network error. */
  download?: (run: string, artifact: { id?: string }) => Promise<unknown>
  /** REQ-236 #1552: recorded origin session per run (missing key = "ses_a", the harness's session). */
  sessionByRun?: Record<string, string | null>
  /** REQ-236 #1552: tracker snapshot per run (cloud.getRunState); default null. */
  runState?: (run: string) => unknown
  /** DESIGN-local-session-artifacts §4.5: workspaceFile.stat answer per path; default = present. */
  stat?: (path: string) => unknown
}

function installFakeRunArtifacts(entriesByRun: Record<string, unknown[]>, options?: FakeOptions) {
  const calls = {
    projectUsage: 0,
    list: [] as string[],
    verify: [] as string[],
    read: 0,
    cloudList: [] as string[],
    download: [] as string[],
    cancel: [] as string[],
    retry: [] as string[],
    stat: [] as string[][],
  }
  const runSavedListeners = new Set<(e: { directory: string; runId: string }) => void>()
  const progressListeners = new Set<(p: unknown) => void>()
  const runUsage = (runId: string) => ({
    runId,
    artifactCount: 1,
    recordedBytes: 5,
    diskBytes: 5,
    legacyBytes: 0,
    missingCount: 0,
    readOnly: false,
    updatedAt: options?.updatedAtByRun?.[runId] ?? null,
    sessionID: options?.sessionByRun && runId in options.sessionByRun ? options.sessionByRun[runId] : "ses_a",
  })
  const runStateListeners = new Set<(state: unknown) => void>()
  ;(window as never as Record<string, unknown>).api = {
    workspaceFile: {
      stat: async (_dir: string, paths: string[]) => {
        calls.stat.push(paths)
        return paths.map((path) => (options?.stat ? options.stat(path) : { ok: true, size: 5 }))
      },
    },
    runArtifacts: {
      projectUsage: async () => {
        calls.projectUsage += 1
        return {
          ok: true,
          usage: {
            runs: Object.keys(entriesByRun).map(runUsage),
            totalDiskBytes: 5,
            limits: { projectMaxBytes: 1024, runMaxBytes: 1024 },
          },
        }
      },
      list: async (_dir: string, run: string) => {
        calls.list.push(run)
        return { ok: true, entries: entriesByRun[run] ?? [], legacyFiles: [], warnings: [] }
      },
      verify: async (_dir: string, run: string, artifactId: string) => {
        calls.verify.push(`${run}:${artifactId}`)
        if (options?.verify) return options.verify(run, artifactId)
        // Honest default: the re-check returns the (verified) manifest entry, like main does.
        const entry = (entriesByRun[run] ?? []).find(
          (candidate) => (candidate as { descriptor?: { id?: string } }).descriptor?.id === artifactId,
        )
        return entry ? { ok: true, entry } : { ok: false, reason: "artifact not found" }
      },
      read: async () => {
        calls.read += 1
        return { ok: false, reason: "harness" }
      },
    },
    cloud: {
      artifacts: async (run: string) => {
        calls.cloudList.push(run)
        return options?.cloudArtifacts ? options.cloudArtifacts(run) : { error: "no-cloud-endpoint" }
      },
      downloadArtifact: async (_dir: string, run: string, artifact: { id?: string }) => {
        calls.download.push(`${run}:${artifact?.id}`)
        if (options?.download) return options.download(run, artifact)
        return { ok: false, error: "network" }
      },
      cancelArtifactDownload: async (artifactId: string) => {
        calls.cancel.push(artifactId)
        return { ok: true }
      },
      onArtifactProgress: (cb: (p: unknown) => void) => {
        progressListeners.add(cb)
        return () => progressListeners.delete(cb)
      },
      onRunSaved: (cb: (e: { directory: string; runId: string }) => void) => {
        runSavedListeners.add(cb)
        return () => runSavedListeners.delete(cb)
      },
      getRunState: async (_dir: string, run: string) => (options?.runState ? options.runState(run) : null),
      onRunState: (cb: (state: unknown) => void) => {
        runStateListeners.add(cb)
        return () => runStateListeners.delete(cb)
      },
      retry: async (_dir: string, run: string) => {
        calls.retry.push(run)
        return { ok: true }
      },
    },
  }
  return {
    calls,
    emitRunSaved: (e: { directory: string; runId: string }) => runSavedListeners.forEach((listener) => listener(e)),
    emitProgress: (p: unknown) => progressListeners.forEach((listener) => listener(p)),
    emitRunState: (state: unknown) => runStateListeners.forEach((listener) => listener(state)),
  }
}

function unmountAll() {
  disposers
    .splice(0)
    .reverse()
    .forEach((dispose) => dispose())
  document.body.replaceChildren()
}

async function openArtifactsTab(host: HTMLElement) {
  await flushTimers()
  host.querySelector<HTMLButtonElement>("[data-codepuppy-session-rail-tab='artifacts']")!.click()
  await flushTimers()
  await flushTimers()
}

describe("REQ-125 C4 artifacts view real Solid mount", () => {
  test("cards render the approved workbench language verbatim and selection works", async () => {
    const harness = runtime.createArtifactsViewHarness()
    harness.setCards([
      runtime.fakeCard({ key: "art-1", name: "季度经营分析.docx", bytes: 1258291 }),
      runtime.fakeCard({ key: "art-2", name: "架构说明.md", state: "unverified", bytes: 12288 }),
    ])
    harness.setSelectedKey("art-1")
    const host = mount(harness.View)
    await flush()

    expect(host.querySelector("[data-codepuppy-session-artifacts]")!.getAttribute("data-artifacts-phase")).toBe("cards")
    const cards = host.querySelectorAll(".codepuppy-wb-cardlist .codepuppy-wb-card")
    expect(cards).toHaveLength(2)
    expect(cards[0]!.hasAttribute("data-active")).toBe(true)
    // REQ-236 #1552 AC5: "verified" is a technical detail (folded) — only states to act on stay on the row.
    expect(cards[0]!.querySelector(".a-wb-chip")).toBeNull()
    expect(cards[1]!.querySelector(".a-wb-chip")!.getAttribute("data-state")).toBe("unverified")
    expect(cards[0]!.querySelector(".codepuppy-wb-card-size")!.textContent).toBe("1.2 MiB")

    host.querySelector<HTMLButtonElement>("[data-artifact-card='art-2']")!.click()
    await flush()
    expect(harness.calls.select).toEqual(["art-2"])
    expect(host.querySelector("[data-artifact-card='art-2']")!.closest(".codepuppy-wb-card")!.hasAttribute("data-active")).toBe(
      true,
    )
  })

  test("loading, error (with retry), and quiet empty phases render honestly", async () => {
    const harness = runtime.createArtifactsViewHarness()
    harness.setPhase("loading")
    const host = mount(harness.View)
    await flush()
    const phase = () => host.querySelector("[data-codepuppy-session-artifacts]")!.getAttribute("data-artifacts-phase")
    expect(phase()).toBe("loading")

    harness.setPhase("error")
    harness.setErrorReason("boom")
    await flush()
    expect(phase()).toBe("error")
    expect(host.querySelector(".a-wb-notice[data-kind='error']")!.textContent).toContain("boom")
    host.querySelector<HTMLButtonElement>(".a-rart-status .a-wb-btn")!.click()
    expect(harness.calls.retry).toBe(1)

    harness.setPhase("empty")
    await flush()
    expect(phase()).toBe("empty")
    expect(host.querySelector("[data-artifacts-empty]")).not.toBeNull()
  })

  // REQ-236 #1552 AC5 (replaces the Preview/Source/Metadata tab strip): result first — the preview sits
  // above the file list, the action row under it, and every technical fact is folded until asked for.
  test("结果优先:预览在文件列表之上,技术详情默认折叠,展开可见,换选择收起", async () => {
    const harness = runtime.createArtifactsViewHarness()
    harness.setCards([
      runtime.fakeCard({ key: "art-1", name: "a.md" }),
      runtime.fakeCard({ key: "art-2", name: "b.md" }),
    ])
    harness.setSelectedKey("art-1")
    harness.setRuns([runtime.fakeRunRow({ runId: "job_r9d2c0ffee1e77" })])
    harness.setSelectedRunId("job_r9d2c0ffee1e77")
    harness.setQuota({ usedBytes: 512, maxBytes: 1024 })
    const host = mount(harness.View)
    await flush()

    expect(host.querySelectorAll(".codepuppy-wb-tabs [role='tab']")).toHaveLength(0)
    const preview = host.querySelector("[data-artifacts-preview]")!
    const list = host.querySelector(".codepuppy-wb-cardlist")!
    expect(preview.compareDocumentPosition(list) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
    // Folded by default: no run id anywhere in the bar, no quota, no tech body.
    const fold = host.querySelector<HTMLButtonElement>("[data-artifacts-tech]")!
    expect(fold.getAttribute("aria-expanded")).toBe("false")
    expect(host.querySelector("[data-artifacts-tech-body]")).toBeNull()
    expect(host.querySelector("[data-artifacts-runbar]")!.textContent).not.toContain("job_r9d2")
    expect(host.querySelector(".a-rart-runfoot")).toBeNull()

    fold.click()
    await flush()
    const body = host.querySelector("[data-artifacts-tech-body]")!
    expect(body.textContent).toContain("job_r9d2c0ffee1e77")
    expect(body.querySelector(".a-rart-runfoot")).not.toBeNull()

    harness.setSelectedKey("art-2")
    await flush()
    expect(host.querySelector("[data-artifacts-tech-body]")).toBeNull()
  })

  test("focus mount point: focusSeq moves DOM focus to the selected card and Esc reports out", async () => {
    const harness = runtime.createArtifactsViewHarness()
    harness.setCards([runtime.fakeCard({ key: "art-1", name: "a.md" })])
    harness.setSelectedKey("art-1")
    const host = mount(harness.View)
    await flush()

    harness.setFocusSeq(1)
    await flush()
    const card = host.querySelector<HTMLButtonElement>("[data-artifact-card='art-1']")!
    expect(document.activeElement).toBe(card)

    card.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }))
    await flush()
    expect(harness.calls.escape).toBe(1)
  })
})

describe("#660 retrieval and empty states (view harness)", () => {
  test("取回四态渲染诚实:下载 / 进度+取消 / 已取回(同一张卡,不可再点)/ 失败+重试", async () => {
    const harness = runtime.createArtifactsViewHarness()
    const cloudCard = runtime.fakeCard({
      key: "art-cloud",
      name: "数据附录.xlsx",
      state: "cloud-only",
      downloadable: true,
      downloadPayload: { id: "art-cloud", name: "数据附录.xlsx", size: 7 } as never,
    })
    harness.setCards([cloudCard, runtime.fakeCard({ key: "art-ok", name: "竞品扫描.docx" })])
    harness.setRuns([runtime.fakeRunRow({ runId: "job_r1", ordinal: "latest" })])
    harness.setSelectedRunId("job_r1")
    // 选中同一张云卡:详情区(尚未落盘 fallback)的下载入口也要逐态核对(审计 Major-3)。
    harness.setSelectedKey("art-cloud")
    const host = mount(harness.View)
    await flush()

    // ① 未取回:主按钮「下载」,无进度、无错误痕迹;详情区也有「下载」;已验证卡片无动作区。
    const actions = () => host.querySelector("[data-artifact-card='art-cloud']")!.closest(".codepuppy-wb-card")!
    const detailBtn = () => host.querySelector<HTMLButtonElement>(".codepuppy-wb-empty .a-wb-btn")
    expect(actions().querySelector(".codepuppy-wb-card-actions .a-wb-btn")!.textContent).toBe(i18n.t("codepuppy.wb.download"))
    expect(actions().querySelector(".codepuppy-wb-progress")).toBeNull()
    expect(detailBtn()).not.toBeNull()
    expect(host.querySelector("[data-artifact-card='art-ok']")!.closest(".codepuppy-wb-card")!.querySelector(".codepuppy-wb-card-actions")).toBeNull()

    actions().querySelector<HTMLButtonElement>(".codepuppy-wb-card-actions .a-wb-btn")!.click()
    expect(harness.calls.download).toEqual(["art-cloud"])

    // ② 取回中:百分比 + 取消,aria-live 播报,不打断;详情区下载入口消失。
    harness.setDownloadPhases({ "art-cloud": { status: "downloading", bytes: 43, total: 100, percent: 43 } })
    await flush()
    expect(actions().querySelector(".codepuppy-wb-progress")!.textContent).toBe("43%")
    const cancelBtn = actions().querySelector<HTMLButtonElement>(".codepuppy-wb-card-actions .a-wb-btn")!
    expect(cancelBtn.textContent).toBe(i18n.t("codepuppy.wb.cancel"))
    expect(host.querySelector(".codepuppy-wb-live")!.textContent).toContain("43%")
    expect(detailBtn()).toBeNull()
    cancelBtn.click()
    expect(harness.calls.cancelDownload).toEqual(["art-cloud"])

    // ③ 已取回(审计 Major-3:必须是**同一张卡**置 done,不许拿旁边的本地卡冒充):
    //    动作区只剩不可点的「已验证」chip,行上与详情区都没有任何再下载入口。
    harness.setDownloadPhases({ "art-cloud": { status: "done" } })
    await flush()
    const doneChip = actions().querySelector("[data-download-done]")
    expect(doneChip).not.toBeNull()
    expect(doneChip!.textContent).toBe(i18n.t("codepuppy.wb.state.verified"))
    expect(doneChip!.tagName).not.toBe("BUTTON")
    expect(actions().querySelector(".codepuppy-wb-card-actions .a-wb-btn")).toBeNull()
    expect(detailBtn()).toBeNull()
    const downloadsBefore = harness.calls.download.length

    // ④ 失败:行内红 chip + 「重试」+ 列表下方详情通知 —— 不弹框;详情区入口恢复。
    harness.setDownloadPhases({ "art-cloud": { status: "error", message: "network(offline)" } })
    await flush()
    expect(actions().querySelector("[data-download-error]")).not.toBeNull()
    expect(actions().querySelector(".codepuppy-wb-card-actions .a-wb-btn")!.textContent).toBe(i18n.t("codepuppy.wb.retry"))
    expect(host.querySelector("[data-download-failure]")!.textContent).toContain("network(offline)")
    expect(detailBtn()).not.toBeNull()
    expect(harness.calls.download.length).toBe(downloadsBefore) // done 期间没有任何再触发
  })

  test("取消不留错误痕迹:cancelled 回到「下载」,无错误 chip、无失败通知", async () => {
    const harness = runtime.createArtifactsViewHarness()
    harness.setCards([
      runtime.fakeCard({
        key: "art-cloud",
        name: "数据附录.xlsx",
        state: "cloud-only",
        downloadable: true,
        downloadPayload: { id: "art-cloud", name: "数据附录.xlsx", size: 7 } as never,
      }),
    ])
    harness.setDownloadPhases({ "art-cloud": { status: "cancelled" } })
    const host = mount(harness.View)
    await flush()
    expect(host.querySelector("[data-download-error]")).toBeNull()
    expect(host.querySelector("[data-download-failure]")).toBeNull()
    expect(host.querySelector(".codepuppy-wb-card-actions .a-wb-btn")!.textContent).toBe(i18n.t("codepuppy.wb.download"))
  })

  test("两种空态可分辨:零 run 不渲染云任务条;某次零产物条留着 + 专属文案;时刻缺失回落编号", async () => {
    const harness = runtime.createArtifactsViewHarness()
    harness.setPhase("empty")
    const host = mount(harness.View)
    await flush()
    expect(host.querySelector("[data-artifacts-runbar]")).toBeNull()
    expect(host.querySelector("[data-artifacts-empty]")).not.toBeNull()
    expect(host.querySelector("[data-artifacts-empty-run]")).toBeNull()

    // 这一次没有产物:条必须留着(用户得能换走),文案与项目级空态不同。
    harness.setPhase("empty-run")
    harness.setRuns([runtime.fakeRunRow({ runId: "job_r9d2c4c21e77", moment: null, readOnly: true })])
    harness.setSelectedRunId("job_r9d2c4c21e77")
    await flush()
    expect(host.querySelector("[data-artifacts-runbar]")).not.toBeNull()
    expect(host.querySelector("[data-artifacts-empty-run]")!.textContent).toContain(
      i18n.t("codepuppy.session.artifactsRunEmptyTitle"),
    )
    expect(host.querySelector("[data-artifacts-empty]")).toBeNull()
    // B1 失败关闭:时刻拿不到 → 条上渲染编号(中段截断),绝不渲染一个编出来的时间。
    expect(host.querySelector(".a-rart-runhead-tm")!.textContent).toBe("job_r9d2…1e77")
  })

  test("界面文案不含内部词:挂载后渲染文本无 manifest(en 与 zh 都扫)", async () => {
    const mountJargonSurface = async () => {
      const harness = runtime.createArtifactsViewHarness()
      harness.setPhase("cards")
      harness.setCards([runtime.fakeCard({ key: "art-1", name: "a.md" })])
      // 记录不可读的 run 行 + 展开列表,让 C 裁决的 chip 真的渲染出来。
      harness.setRuns([
        runtime.fakeRunRow({ runId: "job_good0000001", ordinal: "latest" }),
        runtime.fakeRunRow({ runId: "job_corrupt0001", moment: null, readOnly: true }),
      ])
      harness.setSelectedRunId("job_good0000001")
      harness.setQuota({ usedBytes: 5, maxBytes: 1024 })
      const host = mount(harness.View)
      await flush()
      host.querySelector<HTMLButtonElement>(".a-rart-runhead")!.click()
      await flush()
      expect(host.textContent).toContain(i18n.t("codepuppy.wb.runReadOnly")) // chip 真的在
      return host
    }

    const hostEn = await mountJargonSurface()
    expect(hostEn.textContent!.toLowerCase()).not.toContain("manifest")
    unmountAll()

    i18n.setLocale("zh")
    try {
      const hostZh = await mountJargonSurface()
      expect(hostZh.textContent!.toLowerCase()).not.toContain("manifest")
      expect(hostZh.textContent).toContain("记录不可读")
    } finally {
      i18n.setLocale("en")
      unmountAll()
    }
  })
})

// #1591 产物右栏的警告与出错文字:一句话说状态,按钮说动作,技术原文只进「技术详情」。
describe("#1591 产物右栏警告与出错文字(view harness)", () => {
  const registry = () => import("../src/renderer/codepuppy-ui/artifact-workbench/renderers/renderer-views")
  const textCtx = (card: ReturnType<typeof runtime.fakeCard>) =>
    ({
      directory: DIR,
      runId: "job_1",
      readRef: { id: "art-1" },
      name: "a.md",
      decision: { rendererId: "text", effectiveMime: "text/plain", source: "extension", reason: "test", warnings: [], externalOpen: "allowed" },
      card,
      officeStructure: null,
    }) as never
  const withZh = async (run: () => Promise<void>) => {
    i18n.setLocale("zh")
    try {
      await run()
    } finally {
      i18n.setLocale("en")
    }
  }

  test("AC1 六处文字与批准稿 #artifacts-copy 一致;不一致用警示色而不是错误色", async () => {
    await withZh(async () => {
      const harness = runtime.createArtifactsViewHarness()
      harness.setCloudUnavailable(true)
      harness.setCards([
        runtime.fakeCard({ key: "m", name: "m.md", state: "mismatch" }),
        runtime.fakeCard({ key: "d", name: "d.md", state: "cloud-only", downloadable: true, downloadPayload: { id: "d", name: "d.md", size: 1 } as never }),
        runtime.fakeCard({ key: "x", name: "x.md", state: "missing" }),
      ])
      harness.setSelectedKey("m")
      const host = mount(harness.View)
      await flush()
      expect(host.querySelector("[data-cloud-unavailable]")!.textContent).toBe("云端不可用 · 仅显示本机文件")
      const banner = host.querySelector(".a-wb-notice[data-kind='warn']")!
      expect(banner.textContent).toBe("文件与云端记录不一致")
      expect(host.querySelector(".a-wb-notice[data-kind='error']")).toBeNull()
      expect(host.querySelector(".codepuppy-wb-empty p")!.textContent).toBe("文件已不在本机")
      harness.setSelectedKey("d")
      await flush()
      expect(host.querySelector(".codepuppy-wb-empty p")!.textContent).toBe("尚未下载")
      expect(i18n.t("codepuppy.session.artifactsVerifyFailed")).toBe("文件校验未通过")
      expect(i18n.t("codepuppy.wb.previewCrashed")).toBe("预览失败")
      expect(i18n.t("codepuppy.wb.viewSource")).toBe("查看源文")
      expect(i18n.t("codepuppy.wb.retry")).toBe("重试")
    })
  })

  test("AC1/AC3 校验未通过:正文只有「文件校验未通过」+「重试」,原因只在技术详情", async () => {
    await withZh(async () => {
      const harness = runtime.createArtifactsViewHarness()
      harness.setCards([runtime.fakeCard({ key: "a", name: "a.md" })])
      harness.setSelectedKey("a")
      harness.setVerifyFailure("sha256 mismatch: 0f3a")
      const host = mount(harness.View)
      await flush()
      const failed = host.querySelector("[data-artifacts-verify-failed]")!
      expect(failed.textContent).toBe("文件校验未通过重试")
      expect(host.textContent).not.toContain("sha256 mismatch")
      host.querySelector<HTMLButtonElement>("[data-artifacts-tech]")!.click()
      await flush()
      expect(host.querySelector("[data-artifacts-tech-body]")!.textContent).toContain("sha256 mismatch: 0f3a")
      failed.querySelector<HTMLButtonElement>(".a-wb-btn")!.click()
      expect(harness.calls.retry).toBe(1)
    })
  })

  test("AC2/AC3 预览失败:正文只有「预览失败」+「查看源文」;点它切到同一文件的源文;报错原文只在技术详情", async () => {
    const { RENDERER_COMPONENTS } = await registry()
    const original = RENDERER_COMPONENTS.text
    RENDERER_COMPONENTS.text = () => {
      throw new Error("Cannot read properties of undefined (reading 'zz')")
    }
    installFakeRunArtifacts({}, undefined)
    ;(window as never as { api: { runArtifacts: { read: unknown } } }).api.runArtifacts.read = async () => ({
      ok: true,
      kind: "text",
      text: "SOURCE-OF-THE-SAME-FILE",
      truncated: false,
      totalBytes: 23,
      readBytes: 23,
      binary: false,
    })
    try {
      await withZh(async () => {
        const card = runtime.fakeCard({ key: "a", name: "a.md" })
        const harness = runtime.createArtifactsViewHarness()
        harness.setCards([card])
        harness.setSelectedKey("a")
        harness.setPreviewCtx(textCtx(card))
        const host = mount(harness.View)
        await flush()
        const failed = host.querySelector("[data-artifacts-preview-failed]")!
        expect(failed.textContent).toBe("预览失败")
        expect(host.querySelector("[data-artifacts-preview]")!.textContent).not.toContain("Cannot read properties")
        host.querySelector<HTMLButtonElement>("[data-artifacts-tech]")!.click()
        await flush()
        expect(host.querySelector("[data-artifacts-tech-body]")!.textContent).toContain("Cannot read properties")

        host.querySelector<HTMLButtonElement>("[data-artifacts-view-source]")!.click()
        await flushTimers()
        await flushTimers()
        expect(host.querySelector("[data-artifacts-preview-failed]")).toBeNull()
        expect(host.querySelector("[data-artifacts-preview]")!.textContent).toContain("SOURCE-OF-THE-SAME-FILE")
        // 回到预览页签:仍是失败态(预览渲染器没变好),原文仍只在技术详情。
        host.querySelector<HTMLButtonElement>("[data-artifacts-view-preview]")!.click()
        await flushTimers()
        expect(host.querySelector("[data-artifacts-preview-failed]")).not.toBeNull()
      })
    } finally {
      RENDERER_COMPONENTS.text = original
    }
  })
})

describe("REQ-125 C4 artifacts container in the real shell (fake preload channel)", () => {
  test("latest run loads, first card auto-selects, verify-before-open runs, focusArtifact links in, identity switch resets (I8)", async () => {
    const { calls } = installFakeRunArtifacts({
      job_1: [manifestEntry("art-old", "旧报告.md")],
      job_2: [manifestEntry("art-1", "架构说明.md"), manifestEntry("art-2", "季度分析.md")],
    })
    const shell = runtime.createArtifactsShellHarness()
    const host = mount(shell.Shell)
    // Open the artifacts tab (review is the default panel).
    await openArtifactsTab(host)

    // No updatedAt anywhere → deterministic id-order fallback still puts job_2 first.
    expect(calls.projectUsage).toBe(1)
    expect(calls.list[0]).toBe("job_2")
    const cards = host.querySelectorAll(".codepuppy-wb-card")
    expect(cards).toHaveLength(2)
    // Auto-selected first card triggered verify-before-open (REQ-093 AC#4).
    expect(cards[0]!.hasAttribute("data-active")).toBe(true)
    expect(calls.verify).toContain("job_2:art-1")

    // Timeline linkage mount point: origin focus → focusArtifact → tab + selection + DOM focus.
    const origin = host.querySelector<HTMLButtonElement>("[data-fake-origin]")!
    origin.focus()
    shell.rail().focusArtifact("art-2")
    await flushTimers()
    expect(
      host.querySelector("[data-codepuppy-session-rail-host]")!.getAttribute("data-codepuppy-session-rail-panel"),
    ).toBe("artifacts")
    const target = host.querySelector<HTMLButtonElement>("[data-artifact-card='art-2']")!
    expect(target.closest(".codepuppy-wb-card")!.hasAttribute("data-active")).toBe(true)
    expect(document.activeElement).toBe(target)

    // Esc returns focus to the originating element (approved linkage contract).
    target.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }))
    await flush()
    expect(document.activeElement).toBe(origin)

    // I8: a session switch remounts the panel (fresh loads) and drops the stale focus target.
    shell.switchSession("ses_b")
    await flushTimers()
    expect(calls.projectUsage).toBe(2)
    expect(shell.rail().artifactTarget()).toBeUndefined()
  })

  // `#906` 退出条件:一个 run 里有 3 个产物,点时间线上第 3 行 → 面板选中的必须是第 3 个。
  // 链路两半都是生产实现:artifactLinksOf 解析产物链接行(link 即 intent 的字段全集,
  // tool-cards 原样铺进 intent),bindFocusArtifact 做时间线→面板的唯一换算。
  // 反向:把 intent 退回只传 name(artifactFocusIdOf 返回 intent.name),名字对不上任何卡,
  // 选中停在第 1 个 —— 下面的断言即刻变红。
  test("timeline artifact row N selects card N — the linkage carries descriptor identity (#906)", async () => {
    const ids = [0, 1, 2].map((index) => `art_job_7f3a_${index}_deadbeef`)
    const names = ["概要.md", "明细.csv", "季度分析.md"]
    installFakeRunArtifacts({
      job_7f3a: ids.map((id, index) => manifestEntry(id, names[index]!)),
    })
    const shell = runtime.createArtifactsShellHarness()
    const host = mount(shell.Shell)
    await openArtifactsTab(host)

    const cards = host.querySelectorAll(".codepuppy-wb-card")
    expect(cards).toHaveLength(3)
    // Positive control: without the linkage the panel sits on its default (the first card).
    expect(cards[0]!.hasAttribute("data-active")).toBe(true)
    expect(cards[2]!.hasAttribute("data-active")).toBe(false)

    // Production timeline half: the cloud facade output → artifact link rows.
    const links = timelineModel.artifactLinksOf({
      id: "prt_c1",
      sessionID: "ses_a",
      messageID: "msg_a1",
      type: "tool",
      callID: "call_prt_c1",
      tool: "cloud_artifacts",
      display: {
        identity: { source: "mcp", origin: "codepuppy", name: "artifacts" },
        technicalId: "cloud_artifacts",
        authority: { kind: "not-asserted" },
      },
      state: {
        status: "completed",
        input: {},
        output: JSON.stringify({
          schema_version: 1,
          job_id: "job_7f3a",
          status: "completed",
          artifacts: ids.map((id, index) => ({
            schemaVersion: 1,
            id,
            source: "cloud",
            name: names[index],
            trust: "sandboxed",
            role: "primary",
            contentRef: { kind: "http-stream", url: `/v1/cloud/artifacts/${id}/content`, auth: "bearer" },
            verification: { status: "verified" },
            provenance: { producer: "pipeline", jobId: "job_7f3a" },
          })),
        }),
        title: "artifacts",
        metadata: {},
        time: { start: 0, end: 1 },
      },
    } as never)
    expect(links.map((link) => link.id)).toEqual(ids)

    // Production binding half: the third row's intent → the rail → the panel.
    timelineIntents.bindFocusArtifact((artifactId) => shell.rail().focusArtifact(artifactId))(links[2]!)
    await flushTimers()

    const target = host.querySelector<HTMLButtonElement>(`[data-artifact-card='${ids[2]}']`)!
    expect(target.closest(".codepuppy-wb-card")!.hasAttribute("data-active")).toBe(true)
    expect(host.querySelectorAll(".codepuppy-wb-card")[0]!.hasAttribute("data-active")).toBe(false)
  })

  test("verify-before-open is a real barrier: no byte read until the re-check passes", async () => {
    let resolveVerify!: (value: unknown) => void
    const gate = new Promise((resolve) => (resolveVerify = resolve))
    const { calls } = installFakeRunArtifacts({ job_1: [manifestEntry("art-1", "架构说明.md")] }, { verify: () => gate })
    const shell = runtime.createArtifactsShellHarness()
    const host = mount(shell.Shell)
    await flushTimers()
    host.querySelector<HTMLButtonElement>("[data-codepuppy-session-rail-tab='artifacts']")!.click()
    await flushTimers()

    // Selection started the re-check; while it is pending nothing may read bytes and
    // no preview routing exists — only the honest checking placeholder.
    expect(calls.verify).toEqual(["job_1:art-1"])
    expect(host.querySelector("[data-artifacts-verifying]")).not.toBeNull()
    expect(calls.read).toBe(0)

    resolveVerify({ ok: true, entry: manifestEntry("art-1", "架构说明.md") })
    await flushTimers()
    await flushTimers()
    expect(host.querySelector("[data-artifacts-verifying]")).toBeNull()
    // Barrier open: the markdown renderer now reads through the bounded channel.
    expect(calls.read).toBeGreaterThan(0)
  })

  test("a failed re-check renders honestly, keeps bytes closed, and is retryable", async () => {
    let attempts = 0
    const { calls } = installFakeRunArtifacts({ job_1: [manifestEntry("art-1", "架构说明.md")] }, {
      verify: () => {
        attempts += 1
        return attempts === 1
          ? Promise.reject(new Error("digest failed: read error"))
          : Promise.resolve({ ok: true, entry: manifestEntry("art-1", "架构说明.md") })
      },
    })
    const shell = runtime.createArtifactsShellHarness()
    const host = mount(shell.Shell)
    await flushTimers()
    host.querySelector<HTMLButtonElement>("[data-codepuppy-session-rail-tab='artifacts']")!.click()
    await flushTimers()
    await flushTimers()

    // Failure is never stamped as done: honest notice, zero reads, no preview.
    const failed = host.querySelector("[data-artifacts-verify-failed]")
    expect(failed).not.toBeNull()
    // #1591 AC3: the raw reason is a technical detail — never in the body.
    expect(failed!.textContent).not.toContain("digest failed")
    host.querySelector<HTMLButtonElement>("[data-artifacts-tech]")!.click()
    await flushTimers()
    expect(host.querySelector("[data-artifacts-tech-body]")!.textContent).toContain("digest failed")
    expect(calls.read).toBe(0)

    failed!.querySelector<HTMLButtonElement>(".a-wb-btn")!.click()
    await flushTimers()
    await flushTimers()
    await flushTimers()
    expect(calls.verify.length).toBe(2)
    expect(host.querySelector("[data-artifacts-verify-failed]")).toBeNull()
    expect(calls.read).toBeGreaterThan(0)
    unmountAll()
  })

  test("a real digest mismatch (ok:true, state=mismatch) is a first-class failure: zero reads, honest notice", async () => {
    const mismatchEntry = manifestEntry("art-1", "架构说明.md")
    ;(mismatchEntry.local as { state: string }).state = "mismatch"
    const { calls } = installFakeRunArtifacts(
      { job_1: [manifestEntry("art-1", "架构说明.md")] },
      { verify: () => Promise.resolve({ ok: true, entry: mismatchEntry }) },
    )
    const shell = runtime.createArtifactsShellHarness()
    const host = mount(shell.Shell)
    await flushTimers()
    host.querySelector<HTMLButtonElement>("[data-codepuppy-session-rail-tab='artifacts']")!.click()
    await flushTimers()
    await flushTimers()

    // The re-check completed but did NOT come back "verified" — the barrier stays shut:
    // failure notice on screen, not a preview, and not a single byte read.
    const failed = host.querySelector("[data-artifacts-verify-failed]")
    expect(failed).not.toBeNull()
    expect(failed!.textContent).not.toContain("mismatch")
    host.querySelector<HTMLButtonElement>("[data-artifacts-tech]")!.click()
    await flushTimers()
    expect(host.querySelector("[data-artifacts-tech-body]")!.textContent).toContain("mismatch")
    expect(host.querySelector("[data-artifacts-verifying]")).toBeNull()
    expect(calls.read).toBe(0)
    expect(calls.verify).toEqual(["job_1:art-1"])
  })
})

describe("#660 cross-run browsing and the run-saved push (real shell)", () => {
  test("初始选中按时间最新(编号序矛盾 fixture),切到别的一次真的换了内容", async () => {
    // 编号最大的 job_c 时间最旧,编号最小的 job_a 时间最新 —— 字典序会先取 job_c。
    const { calls } = installFakeRunArtifacts(
      {
        job_a: [manifestEntry("art-a", "最新一次.md")],
        job_b: [manifestEntry("art-b", "中间一次.md")],
        job_c: [manifestEntry("art-c", "最旧一次.md")],
      },
      {
        updatedAtByRun: {
          job_a: "2026-07-28T15:02:00.000Z",
          job_b: "2026-07-27T09:41:00.000Z",
          job_c: "2026-07-26T11:05:00.000Z",
        },
      },
    )
    const shell = runtime.createArtifactsShellHarness()
    const host = mount(shell.Shell)
    await openArtifactsTab(host)

    expect(calls.list[0]).toBe("job_a") // time-latest, NOT the id-descending job_c
    expect(host.querySelector(".codepuppy-wb-card-name")!.textContent).toBe("最新一次.md")

    // Expand the run sheet: rows in true chronological order, then pick job_b.
    host.querySelector<HTMLButtonElement>(".a-rart-runhead")!.click()
    await flush()
    const rows = [...host.querySelectorAll<HTMLButtonElement>("[data-run-row]")].map((row) =>
      row.getAttribute("data-run-row"),
    )
    expect(rows).toEqual(["job_a", "job_b", "job_c"])
    host.querySelector<HTMLButtonElement>("[data-run-row='job_b']")!.click()
    await flushTimers()
    await flushTimers()

    expect(calls.list).toContain("job_b")
    expect(host.querySelector(".codepuppy-wb-card-name")!.textContent).toBe("中间一次.md")
    // The sheet closed after the pick; the bar now states the picked run.
    expect(host.querySelector("[data-run-row]")).toBeNull()
    expect(host.querySelector(".a-rart-runhead")!.getAttribute("aria-expanded")).toBe("false")
  })

  test("推送事件触发重读:本目录 +1,别的目录不动(A1 过滤)", async () => {
    const { calls, emitRunSaved } = installFakeRunArtifacts({ job_1: [manifestEntry("art-1", "架构说明.md")] })
    const shell = runtime.createArtifactsShellHarness()
    const host = mount(shell.Shell)
    await openArtifactsTab(host)
    const usageBefore = calls.projectUsage
    const listBefore = calls.list.length

    // 事件指向当前正看的这一次 → 静默重读(无提示条)。
    emitRunSaved({ directory: DIR, runId: "job_1" })
    await flushTimers()
    expect(calls.projectUsage).toBe(usageBefore + 1)
    expect(calls.list.length).toBe(listBefore + 1)
    expect(host.querySelector("[data-artifacts-newrun]")).toBeNull()

    // 别的目录的事件 → 完全忽略。
    emitRunSaved({ directory: "/somewhere/else", runId: "job_9" })
    await flushTimers()
    expect(calls.projectUsage).toBe(usageBefore + 1)
    expect(host.querySelector("[data-artifacts-newrun]")).toBeNull()
  })

  test("提示条只为「别的那一次」出现,不抢焦点、不自动切换;点「查看」跳过去并收起", async () => {
    const entriesByRun: Record<string, unknown[]> = { job_1: [manifestEntry("art-1", "架构说明.md")] }
    const { calls, emitRunSaved } = installFakeRunArtifacts(entriesByRun, {
      updatedAtByRun: { job_1: "2026-07-27T09:41:00.000Z", job_new: "2026-07-28T15:02:00.000Z" },
    })
    const shell = runtime.createArtifactsShellHarness()
    const host = mount(shell.Shell)
    await openArtifactsTab(host)

    // The user is reading a card.
    const card = host.querySelector<HTMLButtonElement>("[data-artifact-card='art-1']")!
    card.focus()

    // A DIFFERENT run lands (it also becomes the time-latest in the refreshed usage).
    entriesByRun["job_new"] = [manifestEntry("art-new", "新结果.md")]
    emitRunSaved({ directory: DIR, runId: "job_new" })
    await flushTimers()
    await flushTimers()

    // Prompt + dot are on screen; focus did NOT move; content did NOT switch.
    expect(host.querySelector("[data-artifacts-newrun]")).not.toBeNull()
    expect(host.querySelector(".a-rart-iconbtn[data-alert]")).not.toBeNull()
    expect(document.activeElement).toBe(card)
    expect(host.querySelector(".codepuppy-wb-card-name")!.textContent).toBe("架构说明.md")

    // 「查看」= switch to the landed run and retire the prompt.
    host.querySelector<HTMLButtonElement>(".a-rart-newrun-lk")!.click()
    await flushTimers()
    await flushTimers()
    expect(calls.list).toContain("job_new")
    expect(host.querySelector(".codepuppy-wb-card-name")!.textContent).toBe("新结果.md")
    expect(host.querySelector("[data-artifacts-newrun]")).toBeNull()
    expect(host.querySelector(".a-rart-iconbtn[data-alert]")).toBeNull()
  })

  test("云端列表取不到时降级而非隐藏本地;取得到时未下载卡片合并进来", async () => {
    // ① 取不到({error} 信封):本地卡片仍渲染 + 降级通知同时渲染。
    installFakeRunArtifacts({ job_1: [manifestEntry("art-1", "架构说明.md")] })
    let shell = runtime.createArtifactsShellHarness()
    let host = mount(shell.Shell)
    await openArtifactsTab(host)
    await flushTimers()
    expect(host.querySelector(".codepuppy-wb-card-name")!.textContent).toBe("架构说明.md")
    expect(host.querySelector("[data-cloud-unavailable]")).not.toBeNull()
    unmountAll()
    delete (window as never as Record<string, unknown>).api

    // ② 取得到:平台多出的一件 = cloud-only 卡片,行尾给「下载」。
    installFakeRunArtifacts(
      { job_1: [manifestEntry("art-1", "架构说明.md")] },
      {
        cloudArtifacts: () => ({
          schema_version: 1,
          job_id: "job_1",
          status: "completed",
          artifacts: [{ id: "art_cloud_9", name: "云端附录.pdf", size: 9 }],
          artifact_ids: ["art_cloud_9"],
          result: null,
        }),
      },
    )
    shell = runtime.createArtifactsShellHarness()
    host = mount(shell.Shell)
    await openArtifactsTab(host)
    await flushTimers()
    expect(host.querySelector("[data-cloud-unavailable]")).toBeNull()
    const cloudCard = host.querySelector("[data-artifact-card='art_cloud_9']")!.closest(".codepuppy-wb-card")!
    expect(cloudCard.getAttribute("data-state")).toBe("cloud-only")
    expect(cloudCard.querySelector(".codepuppy-wb-card-actions .a-wb-btn")!.textContent).toBe(i18n.t("codepuppy.wb.download"))
  })

  test("本地为空+云端未答:不宣称空(loading);本地为空+云端失败:只说平台不可用(Major-2)", async () => {
    // ① 云端 pending:phase 停在 loading,绝无「这次没有产生文件」。
    let resolveCloud!: (value: unknown) => void
    const pendingCloud = new Promise((resolve) => (resolveCloud = resolve))
    installFakeRunArtifacts({ job_1: [] }, { cloudArtifacts: () => pendingCloud })
    let shell = runtime.createArtifactsShellHarness()
    let host = mount(shell.Shell)
    await openArtifactsTab(host)
    await flushTimers()
    const phaseAttr = () => host.querySelector("[data-codepuppy-session-artifacts]")!.getAttribute("data-artifacts-phase")
    expect(phaseAttr()).toBe("loading")
    expect(host.querySelector("[data-artifacts-empty-run]")).toBeNull()
    // 平台答复「确实没有」之后,才允许 empty-run 的断言出现。
    resolveCloud({ schema_version: 1, job_id: "job_1", status: "completed", artifacts: [], artifact_ids: [], result: null })
    await flushTimers()
    expect(phaseAttr()).toBe("empty-run")
    expect(host.querySelector("[data-artifacts-empty-run]")).not.toBeNull()
    unmountAll()
    delete (window as never as Record<string, unknown>).api

    // ② 云端失败:只渲染「平台列表不可用」,不渲染任何空态断言;条留着可换走。
    installFakeRunArtifacts({ job_1: [] }) // 默认 cloud.artifacts = {error}
    shell = runtime.createArtifactsShellHarness()
    host = mount(shell.Shell)
    await openArtifactsTab(host)
    await flushTimers()
    expect(phaseAttr()).toBe("empty-unknown")
    expect(host.querySelector("[data-cloud-unavailable]")).not.toBeNull()
    expect(host.querySelector("[data-artifacts-empty-run]")).toBeNull()
    expect(host.querySelector("[data-artifacts-empty]")).toBeNull()
    expect(host.querySelector("[data-artifacts-runbar]")).not.toBeNull()
  })

  test("换次之后复核闸门仍在字节之前:新 run 的 verify 未过,一个字节都不读", async () => {
    let resolveB!: (value: unknown) => void
    const gateB = new Promise((resolve) => (resolveB = resolve))
    const entryB = manifestEntry("art-b", "另一次.md")
    const { calls } = installFakeRunArtifacts(
      { job_a: [manifestEntry("art-a", "这一次.md")], job_b: [entryB] },
      {
        updatedAtByRun: { job_a: "2026-07-28T15:02:00.000Z", job_b: "2026-07-27T09:41:00.000Z" },
        verify: (run, artifactId) => {
          if (run === "job_b") return gateB
          const entry = manifestEntry(artifactId, "这一次.md")
          return Promise.resolve({ ok: true, entry })
        },
      },
    )
    const shell = runtime.createArtifactsShellHarness()
    const host = mount(shell.Shell)
    await openArtifactsTab(host)
    await flushTimers()
    const readsBefore = calls.read

    host.querySelector<HTMLButtonElement>(".a-rart-runhead")!.click()
    await flush()
    host.querySelector<HTMLButtonElement>("[data-run-row='job_b']")!.click()
    await flushTimers()
    await flushTimers()

    // The new run's cards are on screen, its verify is pending — bytes stay closed.
    expect(calls.list).toContain("job_b")
    expect(calls.verify).toContain("job_b:art-b")
    expect(host.querySelector("[data-artifacts-verifying]")).not.toBeNull()
    expect(calls.read).toBe(readsBefore)

    resolveB({ ok: true, entry: entryB })
    await flushTimers()
    await flushTimers()
    expect(calls.read).toBeGreaterThan(readsBefore)
  })

  test("容器下载接线:取消寻址原始 artifact id;落盘成功后重读清单(非乐观更新)", async () => {
    let resolveDownload!: (value: unknown) => void
    const pending = new Promise((resolve) => (resolveDownload = resolve))
    const entriesByRun: Record<string, unknown[]> = { job_1: [manifestEntry("art-1", "架构说明.md")] }
    const { calls, emitProgress, emitRunSaved } = installFakeRunArtifacts(entriesByRun, {
      cloudArtifacts: () => ({
        schema_version: 1,
        job_id: "job_1",
        status: "completed",
        artifacts: [{ id: "art_cloud_9", name: "云端附录.pdf", size: 9 }],
        artifact_ids: ["art_cloud_9"],
        result: null,
      }),
      download: () => pending,
    })
    const shell = runtime.createArtifactsShellHarness()
    const host = mount(shell.Shell)
    await openArtifactsTab(host)
    await flushTimers()

    const cloudCard = () => host.querySelector("[data-artifact-card='art_cloud_9']")!.closest(".codepuppy-wb-card")!
    cloudCard().querySelector<HTMLButtonElement>(".codepuppy-wb-card-actions .a-wb-btn")!.click()
    await flush()
    expect(calls.download).toEqual(["job_1:art_cloud_9"])

    // A progress frame addressed by the ORIGINAL artifact id reaches this card's reducer.
    emitProgress({ runId: "job_1", artifactId: "art_cloud_9", bytes: 43, total: 100, percent: 43 })
    await flush()
    expect(cloudCard().querySelector(".codepuppy-wb-progress")!.textContent).toBe("43%")

    // Cancel addresses main's in-flight ledger by the original id — never card.key variants.
    cloudCard().querySelector<HTMLButtonElement>(".codepuppy-wb-card-actions .a-wb-btn:last-of-type")!.click()
    await flush()
    expect(calls.cancel).toEqual(["art_cloud_9"])

    // The download settles ok while the reread still returns the OLD list (entries unchanged):
    // Major-3 window — the SAME card holds {status:"done"}: a non-clickable 已验证 chip,
    // no 「下载」 anywhere on it, and no way to fire a second downloadArtifact.
    const listBefore = calls.list.length
    resolveDownload({ ok: true, path: "x", bytes: 9, sha256: "0".repeat(64), verification: "verified", via: "stream" })
    await flushTimers()
    await flushTimers()
    expect(calls.list.length).toBeGreaterThan(listBefore) // re-read happened (not an optimistic flip)
    expect(cloudCard().querySelector("[data-download-done]")).not.toBeNull()
    expect(cloudCard().querySelector(".codepuppy-wb-card-actions .a-wb-btn")).toBeNull()
    expect(calls.download).toEqual(["job_1:art_cloud_9"]) // exactly one download, ever

    // The manifest reread finally lands the verified local card → the cloud-only card is
    // replaced, the transient done phase is cleared with it.
    entriesByRun["job_1"] = [manifestEntry("art-1", "架构说明.md"), manifestEntry("art_cloud_9", "云端附录.pdf")]
    emitRunSaved({ directory: DIR, runId: "job_1" })
    await flushTimers()
    await flushTimers()
    const landed = host.querySelector("[data-artifact-card='art_cloud_9']")!.closest(".codepuppy-wb-card")!
    expect(landed.getAttribute("data-state")).toBe("verified")
    expect(landed.querySelector("[data-download-done]")).toBeNull()
    expect(landed.querySelector(".codepuppy-wb-card-actions")).toBeNull()
  })
})

// ── `#970`:平台伪造的 cancelled 分类码不打穿「本地取消」分流 ──────────────────────────
// 两个信封由**真的** downloadArtifactToFile 跑出来(假 fetch / 已 abort 的 AbortController),
// 再交给容器的下载通道;断言落在用户可观察的 DOM 上,不落在 reducer 的返回值上 ——
// 断言内层纯函数会让分流层的绕过照样绿。
const NEVER_WRITTEN = "/tmp/codepuppy-970-never-written.bin"

function artifact970() {
  return {
    schemaVersion: artifactDescriptor.ARTIFACT_SCHEMA_VERSION,
    id: "art_job_abcd_0_ab12cd34",
    source: "cloud",
    name: "out.bin",
    trust: "sandboxed",
    role: "primary",
    contentRef: { kind: "http-stream", url: "/v1/cloud/artifacts/art_job_abcd_0_ab12cd34/content", auth: "bearer" },
    verification: { status: "unverified" },
    provenance: { producer: "pipeline", jobId: "job_abcd" },
  }
}

async function realDownloadOutcome(opts: { fetchImpl?: typeof fetch; signal?: AbortSignal }) {
  const outcome = await artifactDownload.downloadArtifactToFile(
    { artifact: artifact970(), targetPath: NEVER_WRITTEN, signal: opts.signal },
    {
      token: "TOKEN-970",
      base: "https://cloud.test",
      fetchImpl:
        opts.fetchImpl ??
        ((async () => {
          throw new Error("this fixture must never reach the network")
        }) as unknown as typeof fetch),
      finalize: () => ({ ok: false, error: "disk", detail: "never finalizes in this fixture" }),
    },
  )
  // 两条路径都在开 .part 之前就返回;夹具零写盘(残留会让下一次跑读到别人的状态)。
  expect(existsSync(NEVER_WRITTEN)).toBe(false)
  return outcome
}

describe("#970 取消是本地事实:平台补一个 cancelled 分类码只改文案,不改分流(真 Solid 挂载)", () => {
  const cloudListing = () => ({
    schema_version: 1,
    job_id: "job_1",
    status: "completed",
    artifacts: [{ id: "art_cloud_9", name: "云端附录.pdf", size: 9 }],
    artifact_ids: ["art_cloud_9"],
    result: null,
  })

  async function mountAndDownload(envelope: unknown) {
    installFakeRunArtifacts(
      { job_1: [manifestEntry("art-1", "架构说明.md")] },
      { cloudArtifacts: cloudListing, download: async () => envelope },
    )
    const shell = runtime.createArtifactsShellHarness()
    const host = mount(shell.Shell)
    await openArtifactsTab(host)
    await flushTimers()
    const card = () => host.querySelector("[data-artifact-card='art_cloud_9']")!.closest(".codepuppy-wb-card")!
    card().querySelector<HTMLButtonElement>(".codepuppy-wb-card-actions .a-wb-btn")!.click()
    await flushTimers()
    await flushTimers()
    return { host, card }
  }

  test("平台在 409 上发 code:cancelled ⇒ 卡片落失败态(错误 chip + 重试 + 失败通知),不是中性「下载」", async () => {
    const envelope = await realDownloadOutcome({
      fetchImpl: (async () =>
        new Response(JSON.stringify({ error: "conflict", code: "cancelled" }), { status: 409 })) as unknown as typeof fetch,
    })
    // 前置断言:呈现槽上的碰撞**确实发生了**(夹具状态码选歪时整条用例会改前改后都绿)。
    expect(envelope).toMatchObject({ ok: false, error: "cancelled" })
    const { host, card } = await mountAndDownload(envelope)
    expect(card().querySelector("[data-download-error]")).not.toBeNull()
    expect(card().querySelector(".codepuppy-wb-card-actions .a-wb-btn")!.textContent).toBe(i18n.t("codepuppy.wb.retry"))
    expect(host.querySelector("[data-download-failure]")).not.toBeNull()
  })

  test("用户真的按了取消 ⇒ 卡片回中性「下载」态,无错误 chip、无失败通知", async () => {
    const aborted = new AbortController()
    aborted.abort()
    const envelope = await realDownloadOutcome({ signal: aborted.signal })
    expect(envelope).toMatchObject({ ok: false, error: "cancelled", cancelled: true })
    const { host, card } = await mountAndDownload(envelope)
    expect(card().querySelector("[data-download-error]")).toBeNull()
    expect(host.querySelector("[data-download-failure]")).toBeNull()
    expect(card().querySelector(".codepuppy-wb-card-actions .a-wb-btn")!.textContent).toBe(i18n.t("codepuppy.wb.download"))
  })
})

describe("REQ-236 #1552 本次对话 / 项目全部(真容器,真 shell)", () => {
  test("同项目两会话各看各的;子会话的 run 经 parentOf 归入父会话;无归属只在项目全部且标「来源未记录」", async () => {
    installFakeRunArtifacts(
      {
        job_a: [manifestEntry("art-a", "A 的报告.md")],
        job_child: [manifestEntry("art-c", "子任务.md")],
        job_b: [manifestEntry("art-b", "B 的报告.md")],
        job_none: [manifestEntry("art-n", "定时任务.md")],
      },
      {
        sessionByRun: { job_a: "ses_a", job_child: "ses_a_child", job_b: "ses_b", job_none: null },
        updatedAtByRun: {
          job_none: "2026-10-30T10:04:00Z",
          job_b: "2026-10-30T10:03:00Z",
          job_child: "2026-10-30T10:02:00Z",
          job_a: "2026-10-30T10:01:00Z",
        },
      },
    )
    const parents: Record<string, string | null> = { ses_a: null, ses_a_child: "ses_a", ses_b: null }
    const shell = runtime.createArtifactsShellHarness({ parentOf: async (id) => parents[id] ?? null })
    const host = mount(shell.Shell)
    await openArtifactsTab(host)
    await flushTimers()

    const runRows = async () => {
      const head = host.querySelector<HTMLButtonElement>(".a-rart-runhead")
      if (head?.getAttribute("aria-expanded") === "false") head.click()
      await flush()
      return [...host.querySelectorAll<HTMLElement>("[data-run-row]")].map((row) => row.getAttribute("data-run-row"))
    }
    // ses_a 的「本次对话」:自己的 + 子会话的;最新的 job_none(无归属)与 job_b(B 的)都不在。
    expect(host.querySelector("[data-artifacts-scope]")!.getAttribute("data-artifacts-scope")).toBe("session")
    expect(await runRows()).toEqual(["job_child", "job_a"])
    expect(host.querySelectorAll("[data-run-owner]")).toHaveLength(0)

    host.querySelector<HTMLButtonElement>("[data-scope='project']")!.click()
    await flushTimers()
    expect(await runRows()).toEqual(["job_none", "job_b", "job_child", "job_a"])
    expect([...host.querySelectorAll("[data-run-owner]")].map((tag) => tag.getAttribute("data-run-owner"))).toEqual([
      "none",
      "other",
      "this",
      "this",
    ])

    // ses_b:只有 B 自己的那一次;范围切换回到默认「本次对话」。
    shell.switchSession("ses_b")
    await flushTimers()
    await flushTimers()
    expect(host.querySelector("[data-artifacts-scope]")!.getAttribute("data-artifacts-scope")).toBe("session")
    expect(await runRows()).toEqual(["job_b"])
  })
})

// ── DESIGN-local-session-artifacts:本机产物(真容器、真 shell;消息页形状取自真引擎经生产适配器读回的那一页)──────────────
const LOCAL_DIR = DIR
const builtinDisplay = (name: string) => ({ identity: { source: "builtin", origin: "", name }, technicalId: name, authority: { kind: "not-asserted" }, location: { kind: "local" } }) as const
let localSeq = 0
function writePart(path: string, end: number): ToolPart {
  return { id: `prt_l${++localSeq}`, sessionID: "ses_a", messageID: "msg_l", type: "tool", tool: "write", callID: `c${localSeq}`, display: builtinDisplay("write"), state: { status: "completed", input: { path, filePath: path, content: "x" }, output: "", title: "", metadata: {}, time: { start: end - 1, end } } }
}
function officePart(path: string, end: number): ToolPart {
  const id = ++localSeq
  // Application-owned persisted metadata contract, matching the production document tool receipt.
  return { id: `prt_l${id}`, sessionID: "ses_a", messageID: "msg_l", type: "tool", tool: "codepuppy_document", callID: `c${id}`, display: { identity: { source: "plugin", origin: "app", name: "codepuppy_document" }, technicalId: "codepuppy_document", readable: "codepuppy:document", authority: { kind: "codepuppy-bundled", bindingId: "app", evidenceDigest: "b".repeat(64) }, location: { kind: "local" } }, state: { status: "completed", input: {}, output: "", title: "", metadata: { codepuppyDocument: { schemaVersion: 1, artifact: { checkId: `check-${id}`, kind: "xlsx", sourcePath: path, artifactPath: path, sourceSha256: "a".repeat(64), artifactSha256: "a".repeat(64) } } }, time: { start: end - 1, end } } }
}

// Only the assistant message identity matters to the local scan (as local-artifacts.test.ts builds its page).
const localPage = (...parts: Part[]): SessionMessageWithParts[] => [{ info: { id: "msg_l", sessionID: "ses_a", role: "assistant" } as never, parts: parts as never }]
const at = (hour: number, minute: number) => new Date(2026, 10, 19, hour, minute).getTime()

describe("DESIGN-local-session-artifacts 产物页的本机产物(真容器,真 shell)", () => {
  test("没有云端 run:「在本机生成」按最近在前列出;文件缺失的行标「文件缺失」不可点;点在的那行进文件面板查看器", async () => {
    const fake = installFakeRunArtifacts({}, { stat: (path) => (path === "out/q3.xlsx" ? { ok: false, code: "not-found" } : { ok: true, size: 5 }) })
    const shell = runtime.createArtifactsShellHarness({
      messagesOf: async () => localPage(officePart(`${LOCAL_DIR}/out/q3.xlsx`, at(9, 5)), writePart("report.md", at(10, 30)), writePart("src/app.ts", at(11, 0))),
    })
    const host = mount(shell.Shell)
    await openArtifactsTab(host)
    await flushTimers()

    expect(host.querySelector("[data-codepuppy-session-artifacts]")!.getAttribute("data-artifacts-phase")).toBe("local-only")
    const section = host.querySelector("[data-artifacts-local]")!
    expect(section.querySelector(".a-rart-label")!.textContent).toBe(i18n.t("codepuppy.session.artifactsLocalTitle"))
    const rows = [...section.querySelectorAll<HTMLButtonElement>("[data-local-artifact]")]
    expect(rows.map((row) => row.getAttribute("data-local-artifact"))).toEqual(["report.md", "out/q3.xlsx"])
    expect(fake.calls.stat).toEqual([["report.md", "out/q3.xlsx"]])
    const missing = rows[1]!
    expect(missing.getAttribute("data-local-file")).toBe("missing")
    expect(missing.disabled).toBe(true)
    expect(missing.querySelector(".a-wb-chip[data-state='missing']")!.textContent).toBe(i18n.t("codepuppy.wb.state.missing"))
    expect(missing.textContent).toContain("out/")
    expect(rows[0]!.getAttribute("data-local-file")).toBe("present")
    expect(rows[0]!.querySelector(".a-wb-chip[data-state='missing']")).toBeNull()

    missing.click()
    await flush()
    expect(shell.rail().fileViewerTarget()).toBeUndefined()
    rows[0]!.click()
    await flushTimers()
    expect(shell.rail().fileViewerTarget()?.file).toBe("report.md")
  })

  test("和云端 run 并列:本机区在 run 条之上;「项目全部」下标「本次对话」;没有本机产物也没有 run 时空态文案不变", async () => {
    installFakeRunArtifacts({ job_a: [manifestEntry("art-a", "云端报告.md")] }, { updatedAtByRun: { job_a: "2026-11-19T01:00:00Z" } })
    const shell = runtime.createArtifactsShellHarness({ messagesOf: async () => localPage(writePart("page.html", at(9, 0))) })
    const host = mount(shell.Shell)
    await openArtifactsTab(host)
    await flushTimers()

    const local = host.querySelector("[data-artifacts-local]")!
    const runbar = host.querySelector("[data-artifacts-runbar]")!
    expect(local.compareDocumentPosition(runbar) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
    expect(host.querySelector("[data-codepuppy-session-artifacts]")!.getAttribute("data-artifacts-phase")).toBe("cards")
    expect(local.querySelector("[data-run-owner]")).toBeNull()
    host.querySelector<HTMLButtonElement>("[data-scope='project']")!.click()
    await flushTimers()
    expect(host.querySelector("[data-artifacts-local] [data-run-owner='this']")!.textContent).toBe(i18n.t("codepuppy.session.artifactsOwnerThis"))
    unmountAll()

    installFakeRunArtifacts({})
    const empty = runtime.createArtifactsShellHarness({ messagesOf: async () => localPage(writePart("src/app.ts", at(9, 0))) })
    const emptyHost = mount(empty.Shell)
    await openArtifactsTab(emptyHost)
    await flushTimers()
    expect(emptyHost.querySelector("[data-codepuppy-session-artifacts]")!.getAttribute("data-artifacts-phase")).toBe("empty")
    expect(emptyHost.querySelector("[data-artifacts-empty] p")!.textContent).toBe(i18n.t("codepuppy.session.artifactsEmptyDetail"))
    expect(emptyHost.querySelector("[data-artifacts-local]")).toBeNull()
  })

  test("同步 store 出现新的写成事实 ⇒ 重读全量,新文档出现;读失败:有 run 时只在本机区说读不到 + 重试,没有 run 时是 error", async () => {
    installFakeRunArtifacts({})
    let parts: Part[] = [writePart("a.md", at(9, 0))]
    let reads = 0
    const [revision, setRevision] = solid.createSignal("a")
    const shell = runtime.createArtifactsShellHarness({
      messagesOf: async () => {
        reads += 1
        return localPage(...parts)
      },
      localRevision: revision,
    })
    const host = mount(shell.Shell)
    await openArtifactsTab(host)
    await flushTimers()
    const paths = () => [...host.querySelectorAll("[data-local-artifact]")].map((row) => row.getAttribute("data-local-artifact"))
    expect(paths()).toEqual(["a.md"])
    const before = reads
    parts = [...parts, writePart("b.md", at(9, 30))]
    setRevision("b")
    await flushTimers()
    await flushTimers()
    expect(reads).toBe(before + 1)
    expect(paths()).toEqual(["b.md", "a.md"])
    unmountAll()

    installFakeRunArtifacts({ job_a: [manifestEntry("art-a", "云端报告.md")] })
    const failing = runtime.createArtifactsShellHarness({ messagesOf: async () => Promise.reject(new Error("offline")) })
    const failingHost = mount(failing.Shell)
    await openArtifactsTab(failingHost)
    await flushTimers()
    expect(failingHost.querySelector("[data-codepuppy-session-artifacts]")!.getAttribute("data-artifacts-phase")).toBe("cards")
    expect(failingHost.querySelector("[data-artifacts-local-failed]")!.textContent).toContain(i18n.t("codepuppy.wb.listFailed"))
    unmountAll()

    installFakeRunArtifacts({})
    const failingEmpty = runtime.createArtifactsShellHarness({ messagesOf: async () => Promise.reject(new Error("offline")) })
    const failingEmptyHost = mount(failingEmpty.Shell)
    await openArtifactsTab(failingEmptyHost)
    await flushTimers()
    expect(failingEmptyHost.querySelector("[data-codepuppy-session-artifacts]")!.getAttribute("data-artifacts-phase")).toBe("error")
    expect(failingEmptyHost.querySelector("[data-artifacts-local-failed]")).toBeNull()
  })
})
