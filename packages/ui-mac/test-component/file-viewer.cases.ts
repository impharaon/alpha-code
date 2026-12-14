// REQ-108(#244)—— 文件查看器组件用例(真 Solid + happy-dom 挂载,fake IO)。
// 驱动器:src/renderer/codepuppy-ui/session-rail/files/file-viewer.test.ts(子进程绿判据)。

import { transformAsync } from "@babel/core"
import presetTypescript from "@babel/preset-typescript"
import { GlobalRegistrator } from "@happy-dom/global-registrator"
import { afterAll, afterEach, describe, expect, mock, test } from "bun:test"
import presetSolid from "babel-preset-solid"

// #1227:happy-dom 把 DecompressionStream / TransformStream / AbortSignal 换成了自己的实现,
// 而 zip.js 的 inflate 走的正是这几个 —— 于是**任何**真 OOXML 容器在这个环境里都会以
// ZIP_DECOMPRESSION_FAILED 被拒(实测两种报错:`writable.getWriter is not a function`、
// `options.signal must be AbortSignal`)。那是环境坏了,不是被测代码坏了:同一份夹具字节在
// 裸 bun 下三个容器全部 detected。所以先把原生实现存下来,注册完 DOM 再放回去 —— DOM 仍是
// happy-dom 的,解压回到真实现,用例测的才是生产那条 inflate 路。
const NATIVE_STREAM_GLOBALS = [
  "DecompressionStream",
  "CompressionStream",
  "TransformStream",
  "ReadableStream",
  "WritableStream",
  "Response",
  "Blob",
  "AbortSignal",
  "AbortController",
] as const
const nativeGlobals = new Map<string, unknown>(
  NATIVE_STREAM_GLOBALS.map((key) => [key, (globalThis as Record<string, unknown>)[key]]),
)
GlobalRegistrator.register()
for (const [key, value] of nativeGlobals)
  Object.defineProperty(globalThis, key, { value, writable: true, configurable: true })
const solid = await import("solid-js/dist/solid.js")
mock.module("solid-js", () => solid)
const solidWeb = await import("solid-js/web/dist/web.js")
mock.module("solid-js/web", () => solidWeb)
const solidStore = await import("solid-js/store/dist/store.js")
mock.module("solid-js/store", () => solidStore)

Bun.plugin({
  name: "file-viewer-component-test",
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

const runtime = await import("../src/renderer/codepuppy-ui/session-rail/files/files-test-runtime")
const { FILE_VIEWER_EXCERPT_BYTES, FILE_VIEWER_TEXT_MAX_BYTES } = await import("../src/shared/file-viewer")
// happy-dom 不排版(矩形全是 0);原生视图占位量出零尺寸不认领(#1994 design §4.7),给它一个右栏大小的矩形。
const layoutRect = HTMLElement.prototype.getBoundingClientRect
HTMLElement.prototype.getBoundingClientRect = function (this: HTMLElement) {
  return this.classList.contains("pv-native-slot") ? new DOMRect(800, 80, 480, 640) : layoutRect.call(this)
}

const disposers: Array<() => void> = []

afterEach(() => {
  disposers
    .splice(0)
    .reverse()
    .forEach((dispose) => dispose())
  document.body.replaceChildren()
})

afterAll(() => GlobalRegistrator.unregister())

async function flush() {
  await Promise.resolve()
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

describe("REQ-108 file viewer real Solid mount", () => {
  test("markdown opens as preview, back button takes focus, mode switch re-renders without re-reading (AC2)", async () => {
    const harness = runtime.createViewerHarness({
      files: { "docs/arch.md": { content: "# Hello\n\nWorld paragraph." } },
    })
    const host = mount(harness.View)
    await flush()
    harness.viewer().open("docs/arch.md")
    await flushTimers()

    const rootEl = host.querySelector("[data-codepuppy-file-viewer='docs/arch.md']")
    expect(rootEl).not.toBeNull()
    expect(host.querySelector("[data-codepuppy-fv-back]")).toBe(document.activeElement)
    // 内容:净化模型渲染出真实标题,不是源码文本。
    const md = host.querySelector("[data-codepuppy-fv-markdown]")!
    expect(md.querySelector("h1")!.textContent).toBe("Hello")
    expect(host.textContent).toContain("World paragraph.")
    // 头部合同:文件名 + 上级目录暗示。
    expect(host.querySelector(".a-fv-name")!.textContent).toBe("arch.md")
    expect(host.querySelector(".a-fv-dir")!.textContent).toBe("docs/")

    const readsBefore = harness.calls.readChunk.length
    const src = [...host.querySelectorAll("[data-codepuppy-fv-modes] button")].find((b) => b.textContent === "源码")!
    ;(src as HTMLButtonElement).click()
    await flush()
    expect(host.querySelector("[data-codepuppy-fv-markdown]")).toBeNull()
    expect(host.querySelector(".ui-code.view .src")!.textContent).toContain("# Hello")
    // 交互契约:切换模式不重新读取。
    expect(harness.calls.readChunk.length).toBe(readsBefore)
    expect(harness.calls.openRead).toEqual(["docs/arch.md"])
  })

  test("loading shows byte progress with cancel; cancel stops the read, returns to tree, and late chunks never paint (AC5)", async () => {
    const harness = runtime.createViewerHarness({
      files: { "big.md": { content: "x".repeat(4096) } },
      gated: true,
    })
    const host = mount(harness.View)
    await flush()
    harness.viewer().open("big.md")
    await flushTimers()

    expect(host.querySelector("[data-codepuppy-fv-loading]")).not.toBeNull()
    expect(harness.pendingChunks()).toBe(1)

    const cancel = host.querySelector<HTMLButtonElement>("[data-codepuppy-fv-cancel]")!
    cancel.click()
    await flush()
    // 回到树(查看器卸载),读取会话归还。
    expect(host.querySelector("[data-codepuppy-file-viewer]")).toBeNull()
    expect(harness.calls.closeRead).toEqual(["read_1"])

    // 迟到的 chunk 被 epoch 闸丢弃 —— 不闪现内容、不复活查看器。
    harness.releaseChunk()
    await flushTimers()
    expect(host.querySelector("[data-codepuppy-file-viewer]")).toBeNull()
    expect(host.textContent).not.toContain("xxxx")
  })

  test("switching file mid-read closes the first session and renders only the second (AC5)", async () => {
    const harness = runtime.createViewerHarness({
      files: { "a.txt": { content: "AAAA" }, "b.txt": { content: "BBBB" } },
      gated: true,
    })
    const host = mount(harness.View)
    await flush()
    harness.viewer().open("a.txt")
    await flushTimers()
    harness.viewer().open("b.txt")
    await flushTimers()
    expect(harness.calls.closeRead).toContain("read_1")
    // 放行两个挂起 chunk(a 的迟到结果 + b 的真结果)。
    harness.releaseChunk()
    harness.releaseChunk()
    await flushTimers()
    expect(host.textContent).toContain("BBBB")
    expect(host.textContent).not.toContain("AAAA")
    expect(host.querySelector("[data-codepuppy-file-viewer='b.txt']")).not.toBeNull()
  })

  test("symlink refusal renders the unsafe state with zero actions and no kebab (AC4/AC6)", async () => {
    const harness = runtime.createViewerHarness({
      files: { "link.md": { refusal: "symlink" } },
    })
    const host = mount(harness.View)
    await flush()
    harness.viewer().open("link.md")
    await flushTimers()

    expect(host.textContent).toContain("已停止打开这个文件")
    expect(host.querySelector("[data-codepuppy-fv-kebab]")).toBeNull()
    // 除返回箭头外没有任何动作按钮 —— 可疑文件不转交任何应用。
    const buttons = [...host.querySelectorAll("[data-codepuppy-file-viewer] button")]
    expect(buttons.map((b) => b.getAttribute("data-codepuppy-fv-back") !== null)).toEqual([true])
  })

  test("read failure renders the fail state and retry recovers (AC6)", async () => {
    const files: Record<string, import("../src/renderer/codepuppy-ui/session-rail/files/files-test-runtime").ViewerFakeFile> = { "flaky.txt": { refusal: "read-failed" } }
    const harness = runtime.createViewerHarness({ files })
    const host = mount(harness.View)
    await flush()
    harness.viewer().open("flaky.txt")
    await flushTimers()
    expect(host.textContent).toContain("读取失败")

    delete files["flaky.txt"]!.refusal
    files["flaky.txt"]!.content = "recovered"
    host.querySelector<HTMLButtonElement>("[data-codepuppy-fv-retry]")!.click()
    await flushTimers()
    expect(host.textContent).toContain("recovered")
  })

  test("oversize text offers a bounded excerpt; the excerpt read never exceeds the excerpt budget (AC5/AC6)", async () => {
    const harness = runtime.createViewerHarness({
      files: {
        "data.csv": { content: "col\nrow", totalBytes: FILE_VIEWER_TEXT_MAX_BYTES + 1 },
      },
    })
    const host = mount(harness.View)
    await flush()
    harness.viewer().open("data.csv")
    await flushTimers()
    expect(host.textContent).toContain("这个文件太大")
    // 过大态本身零 chunk 读取。
    expect(harness.calls.readChunk).toHaveLength(0)

    host.querySelector<HTMLButtonElement>("[data-codepuppy-fv-excerpt]")!.click()
    await flushTimers()
    const requested = harness.calls.readChunk.reduce((sum, call) => sum + call.length, 0)
    expect(requested).toBeGreaterThan(0)
    expect(requested).toBeLessThanOrEqual(FILE_VIEWER_EXCERPT_BYTES)
    expect(host.textContent).toContain("节选")
    expect(host.textContent).toContain("row")
  })

  test("a text-claiming file whose bytes are binary is not faked as text (AC6)", async () => {
    const bytes = new Uint8Array([0x68, 0x69, 0x00, 0x01, 0x02])
    const harness = runtime.createViewerHarness({ files: { "weird.txt": { content: bytes } } })
    const host = mount(harness.View)
    await flush()
    harness.viewer().open("weird.txt")
    await flushTimers()
    expect(host.textContent).toContain("二进制")
    expect(host.querySelector(".ui-code.view")).toBeNull()
  })

  test("unsupported format renders the honest card whose actions go through the guarded channels (AC6)", async () => {
    const harness = runtime.createViewerHarness({ files: { "model.bin": { content: "IGNORED", totalBytes: 7 } } })
    const host = mount(harness.View)
    await flush()
    harness.viewer().open("model.bin")
    await flushTimers()
    expect(host.textContent).toContain("暂不支持内联预览")
    // 事实行,不读内容。
    expect(harness.calls.readChunk).toHaveLength(0)
    const actions = [...host.querySelectorAll<HTMLButtonElement>("[data-codepuppy-fv-card] .a-fv-btn")]
    expect(actions.map((b) => b.textContent)).toEqual(["在系统中打开", "打开所在目录"])
    actions[0]!.click()
    actions[1]!.click()
    expect(harness.calls.openExternal).toEqual(["model.bin"])
    expect(harness.calls.reveal).toEqual(["model.bin"])
  })

  test("pdf routes to the overlay carrier: region container, main-side open with kind=pdf, destroy on exit (AC1/AC3)", async () => {
    const harness = runtime.createViewerHarness({ files: {} })
    const host = mount(harness.View)
    await flush()
    harness.viewer().open("report.pdf")
    await flushTimers()

    // 主文档 DOM 只有容器 —— 内容画在 main 的 WebContentsView(证据形态,设计 §4)。
    expect(host.querySelector("[data-codepuppy-fv-overlay='pdf']")).not.toBeNull()
    expect(host.querySelector("[data-codepuppy-fv-overlay-region]")).not.toBeNull()
    expect(harness.calls.overlayOpen).toHaveLength(1)
    expect(harness.calls.overlayOpen[0]!.kind).toBe("pdf")

    host.querySelector<HTMLButtonElement>("[data-codepuppy-fv-back]")!.click()
    await flushTimers()
    expect(harness.calls.overlayClose).toEqual(["rp_1"])
    expect(host.querySelector("[data-codepuppy-fv-overlay-region]")).toBeNull()
  })

  test("html overlay is the document alone (no isolation strip above it) and panel deactivation destroys the view (AC3/AC5)", async () => {
    const harness = runtime.createViewerHarness({ files: {} })
    const host = mount(harness.View)
    await flush()
    harness.viewer().open("page.html")
    await flushTimers()
    expect(host.querySelector("[data-codepuppy-fv-overlay='html']")).not.toBeNull()
    // 隔离照旧在 main 执行;预览上方不再有「隔离预览 · 无网络访问」条:叠放容器里只有内容区。
    const overlay = host.querySelector("[data-codepuppy-fv-overlay='html']")!
    expect([...overlay.children].map((child) => child.hasAttribute("data-codepuppy-fv-overlay-region"))).toEqual([true])
    expect(overlay.textContent).not.toContain("隔离预览")
    expect(harness.calls.overlayOpen[0]!.kind).toBe("html")

    // 面板被切走 → 叠放销毁(destroy 不是 hide);切回 → 重新打开。
    harness.setActive(false)
    await flushTimers()
    expect(harness.calls.overlayClose).toEqual(["rp_1"])
    harness.setActive(true)
    await flushTimers()
    expect(harness.calls.overlayOpen).toHaveLength(2)
  })

  // #1173 / design §4.3 —— 遮挡合同。叠放层活在**原生**层级上:它不在主文档 DOM 里,任何 z-index/inert
  // 都管不到它,所以判据只能落在朝 main 去的那条边(native-view-place 的放置),绝不能用 DOM 存在性。
  const last = (harness: { calls: { placements: Array<Record<string, unknown>> } }) => harness.calls.placements.at(-1)

  test("a strong modal hides the overlay carrier and closing it restores the carrier (#1173)", async () => {
    const harness = runtime.createViewerHarness({ files: {} })
    mount(harness.View)
    await flush()
    harness.viewer().open("report.pdf")
    await flushTimers()
    expect(harness.calls.overlayOpen).toHaveLength(1)
    expect(harness.calls.overlayClaims).toEqual(["rp_1"])
    expect(last(harness)).toMatchObject({ mode: "chat", host: "railPreview", targetId: "rp_1", modalOccluded: false })

    // 真模态:生产的 codepuppy-ui/Dialog(= 权限审批/能力授权走的同一个组件)。
    harness.setModalOpen(true)
    await flushTimers()
    expect(document.querySelector("[role='dialog'][aria-modal='true']")).not.toBeNull()
    expect(last(harness)).toMatchObject({ host: "railPreview", targetId: "rp_1", modalOccluded: true })
    // 让位 ≠ 销毁:模态期间叠放层必须还活着,否则关掉弹窗用户得重开文件。
    expect(harness.calls.overlayClose).toEqual([])

    harness.setModalOpen(false)
    await flushTimers()
    expect(document.querySelector("[role='dialog'][aria-modal='true']")).toBeNull()
    expect(last(harness)).toMatchObject({ host: "railPreview", targetId: "rp_1", modalOccluded: false })
    expect(harness.calls.overlayOpen).toHaveLength(1)
    expect(harness.calls.overlayClose).toEqual([])
  })

  test("a modal already up when the carrier opens hides it on arrival (#1173)", async () => {
    const harness = runtime.createViewerHarness({ files: {} })
    mount(harness.View)
    await flush()
    harness.setModalOpen(true)
    await flushTimers()
    harness.viewer().open("report.pdf")
    await flushTimers()
    expect(harness.calls.overlayOpen).toHaveLength(1)
    expect(last(harness)).toMatchObject({ host: "railPreview", targetId: "rp_1", modalOccluded: true })
  })

  test("switching to the extension center takes the native preview off screen and back, without reopening (AC-03)", async () => {
    const harness = runtime.createViewerHarness({ files: {} })
    mount(harness.View)
    await flush()
    harness.viewer().open("report.pdf")
    await flushTimers()
    expect(last(harness)).toMatchObject({ mode: "chat", targetId: "rp_1" })

    harness.setHubOpen(true)
    await flushTimers()
    expect(last(harness)).toMatchObject({ mode: "extensions", host: "railPreview", targetId: "rp_1" })
    expect(harness.calls.overlayClose).toEqual([])

    harness.setHubOpen(false)
    await flushTimers()
    expect(last(harness)).toMatchObject({ mode: "chat", host: "railPreview", targetId: "rp_1", modalOccluded: false })
    expect(harness.calls.overlayOpen).toHaveLength(1)
    expect(harness.calls.overlayClose).toEqual([])
  })

  test("closing the viewer releases the native view slot (AC-03)", async () => {
    const harness = runtime.createViewerHarness({ files: {} })
    mount(harness.View)
    await flush()
    harness.viewer().open("report.pdf")
    await flushTimers()
    harness.setActive(false)
    await flushTimers()
    expect(harness.calls.overlayClose).toEqual(["rp_1"])
    expect(last(harness)).toMatchObject({ host: null, targetId: null })
  })

  test("overlay refusal from main lands in the honest oversize/fail states, never a blank region (AC6)", async () => {
    const harness = runtime.createViewerHarness({
      files: {},
      overlayOpenResult: { ok: false, code: "too-large" },
    })
    const host = mount(harness.View)
    await flush()
    harness.viewer().open("huge.pdf")
    await flushTimers()
    expect(host.textContent).toContain("这个文件太大")
    // pdf 无节选通道 —— 只给系统打开。
    expect(host.querySelector("[data-codepuppy-fv-excerpt]")).toBeNull()
  })

  test("Escape exits the viewer (drill-down contract)", async () => {
    const harness = runtime.createViewerHarness({ files: { "a.md": { content: "hi" } } })
    const host = mount(harness.View)
    await flush()
    harness.viewer().open("a.md")
    await flushTimers()
    const rootEl = host.querySelector<HTMLElement>("[data-codepuppy-file-viewer]")!
    rootEl.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }))
    await flush()
    expect(host.querySelector("[data-codepuppy-file-viewer]")).toBeNull()
    expect(harness.exits).toHaveLength(1)
  })

  test("kebab menu carries exactly the three honest actions and drives the guarded channels (AC6)", async () => {
    const harness = runtime.createViewerHarness({ files: { "a.md": { content: "hi" } } })
    const host = mount(harness.View)
    await flush()
    harness.viewer().open("a.md")
    await flushTimers()
    host.querySelector<HTMLButtonElement>("[data-codepuppy-fv-kebab]")!.click()
    await flush()
    const items = [...host.querySelectorAll<HTMLButtonElement>("[data-codepuppy-fv-menu] [role='menuitem']")]
    expect(items.map((b) => b.textContent)).toEqual(["在系统中打开", "打开所在目录", "另存副本"])
    items[2]!.click()
    expect(harness.calls.saveCopy).toEqual(["a.md"])
  })
})

describe("REQ-108 files panel → viewer linkage", () => {
  test("clicking a plain file row hands the path to the viewer (the dangling-tab root cause is closed)", async () => {
    const harness = runtime.createFilesHarness({
      listDir: () => Promise.resolve([{ name: "README.md", path: "README.md", type: "file", ignored: false }]),
    })
    const host = mount(harness.View)
    await flushTimers()
    host.querySelector<HTMLButtonElement>("[data-codepuppy-srf-file='README.md']")!.click()
    await flush()
    // 打开列表仍登记(「已打开」组数据源)+ 查看器成为真实承接方。
    expect(harness.calls.open).toEqual(["file://README.md"])
    expect(harness.calls.openViewer).toEqual(["README.md"])
  })

  test("a badged row still routes to review, not the viewer (approved split: 改动优先看 diff)", async () => {
    const harness = runtime.createFilesHarness({
      listDir: () => Promise.resolve([{ name: "a.css", path: "a.css", type: "file", ignored: false }]),
    })
    harness.setChangeKinds(new Map([["a.css", "modified"]]))
    const host = mount(harness.View)
    await flushTimers()
    host.querySelector<HTMLButtonElement>("[data-codepuppy-srf-file='a.css']")!.click()
    await flush()
    expect(harness.calls.jumpToReview).toEqual(["a.css"])
    expect(harness.calls.openViewer).toEqual([])
  })

  test("selecting an opened tab re-opens the viewer for that path", async () => {
    const harness = runtime.createFilesHarness()
    harness.setTabsAll(["file://notes.md"])
    const host = mount(harness.View)
    await flushTimers()
    host.querySelector<HTMLButtonElement>("[data-codepuppy-srf-opentab='notes.md'] .a-srf-opentab-main")!.click()
    await flush()
    expect(harness.calls.openViewer).toEqual(["notes.md"])
  })
})

describe("REQ-108 shell linkage (openFileViewer → the rail's single preview tab)", () => {
  // ADR-058 决定 1:时间线「打开文件」落到会话右栏唯一的「预览」页签(SessionRightRail),不再有独立的文件查看目标。
  test("openFileViewer opens the file in the preview tab and selects it; a second file replaces it in place", async () => {
    // 预览页签里的查看器会去读文件;这条用例只断言页签与选择,读不到即可。
    const api = ((window as unknown as { api?: Record<string, unknown> }).api ??= {})
    api.workspaceFile = {
      openRead: async () => ({ ok: false, code: "not-found" }),
      readChunk: async () => ({ ok: false, code: "not-found" }),
      closeRead: async () => {},
    }
    const shell = runtime.createShellCaseHarness()
    const host = mount(shell.Shell)
    await flush()
    const root = () => host.querySelector(".pv-rail-root")
    const tabs = () => [...host.querySelectorAll("[role='tab']")].map((tab) => tab.textContent?.trim() ?? "")
    expect(root()?.getAttribute("data-rail-tab")).toBe("review")
    expect(tabs().some((label) => label.includes("a.md"))).toBe(false)

    shell.rail()!.openFileViewer("docs/a.md")
    await flush()
    expect(root()?.getAttribute("data-rail-tab")).toBe("preview")
    expect(tabs().filter((label) => label.includes("a.md"))).toHaveLength(1)

    shell.rail()!.openFileViewer("docs/b.md")
    await flush()
    expect(root()?.getAttribute("data-rail-tab")).toBe("preview")
    expect(tabs().some((label) => label.includes("a.md"))).toBe(false)
    expect(tabs().filter((label) => label.includes("b.md"))).toHaveLength(1)
  })

  // #1933:审查卡「查看整份文件」走面板拿到的右栏对象;它必须与时间线是同一个、会开预览的外层对象,
  // 否则只切到文件页签、什么也没打开。
  test("#1933 the review panel's view-whole-file opens the file in the single preview tab", async () => {
    const api = ((window as unknown as { api?: Record<string, unknown> }).api ??= {})
    api.workspaceFile = {
      openRead: async () => ({ ok: false, code: "not-found" }),
      readChunk: async () => ({ ok: false, code: "not-found" }),
      closeRead: async () => {},
    }
    const shell = runtime.createShellCaseHarness()
    const host = mount(shell.Shell)
    await flush()
    const root = () => host.querySelector(".pv-rail-root")
    const tabs = () => [...host.querySelectorAll("[role='tab']")].map((tab) => tab.textContent?.trim() ?? "")
    expect(root()?.getAttribute("data-rail-tab")).toBe("review")

    shell.panelRail()!.openFileViewer("src/app.ts")
    await flush()
    expect(root()?.getAttribute("data-rail-tab")).toBe("preview")
    expect(tabs().filter((label) => label.includes("app.ts"))).toHaveLength(1)
    expect(host.querySelector("[data-preview-source='WorkspaceFile']")).not.toBeNull()
  })
})

// ── #1227:Office(docx/pptx/xlsx)在右栏文件面的提取呈现 ──────────────────────────
//
// 这三种格式此前一律落到「该格式暂不支持内联预览」卡 —— #1175/#1176 的提取视图只接在产物
// 面板上,xlsx 更是一处也没接。以下用例喂的是**真容器字节**(office-container.fixture:仓内
// py-docx / py-pptx / xlsxwriter 原样 part + OPC 外壳),整条路与生产同源:
// viewerPlanFor → 有界 chunk 读 → detectOoxmlContainer → officeViewerContentOf → 视图。

const officeFixtures = await import("./office-container.fixture")

async function mountOffice(path: string, bytes: Uint8Array) {
  const harness = runtime.createViewerHarness({ files: { [path]: { content: bytes } } })
  const host = mount(harness.View)
  harness.viewer().open(path)
  // 检测是异步的(zip.js 动态 import + inflate);给它多于一个微任务轮次。
  for (let i = 0; i < 6; i++) await flushTimers()
  return { harness, host }
}

describe("#1229 office layout rendering in the rail file viewer", () => {
  // 默认画布是隔离叠放层里的版式渲染;判据不是 DOM 里有内容(内容画在另一个进程上),
  // 而是**载体按检测出的子类型被打开了**,且工作区路径确实递了过去。
  for (const [name, file, kind] of [
    ["report.docx", "docxContainer", "office-docx"],
    ["deck.pptx", "pptxContainer", "office-pptx"],
    ["book.xlsx", "xlsxContainer", "office-xlsx"],
  ] as const) {
    test(`${name} opens the isolated layout carrier as ${kind}`, async () => {
      const { harness, host } = await mountOffice(name, officeFixtures[file]())
      expect(harness.calls.overlayOpen.map((c) => ({ path: c.path, kind: c.kind }))).toEqual([
        { path: name, kind },
      ])
      // 版式在另一个进程 —— 主文档 DOM 里只有占位容器,不该同时画一份文字提取。
      expect(host.querySelector("[data-codepuppy-fv-overlay-region]")).not.toBeNull()
      expect(host.querySelector("[data-office-content]")).toBeNull()
      expect(host.querySelector("[data-codepuppy-xlsx-sheet]")).toBeNull()
    })
  }

  test("版式画布打开时不预先计算文字提取;只有退回文字视图时才算一次", async () => {
    const harness = runtime.createViewerHarness({
      files: { "deck.pptx": { content: officeFixtures.pptxContainer() } },
    })
    mount(harness.View)
    harness.viewer().open("deck.pptx")
    for (let i = 0; i < 6; i++) await flushTimers()
    const layout = harness.viewer().filePhase()
    expect(layout?.phase === "office" ? { carrier: layout.carrier, content: layout.content } : layout).toEqual({
      carrier: "layout",
      content: undefined,
    })
    harness.viewer().demoteOfficeToText("RENDER_FAILED")
    const text = harness.viewer().filePhase()
    expect(text?.phase === "office" ? { carrier: text.carrier, status: text.content?.status } : text).toEqual({
      carrier: "text",
      status: "text",
    })
  })

  test("载体子类型由容器结构决定,不由扩展名:xlsx 字节戴 .docx 名 ⇒ 结构闸拒,零载体", async () => {
    const { harness, host } = await mountOffice("mislabelled.docx", officeFixtures.xlsxContainer())
    // 冲突由 presentOfficeStructure 裁为 type-mismatch —— 既不按扩展名渲染,也不按结构渲染。
    expect(harness.calls.overlayOpen).toEqual([])
    const card = host.querySelector("[data-codepuppy-fv-card]")
    expect(card).not.toBeNull()
    expect(card!.textContent).toContain("OOXML_CLAIM_CONFLICT")
  })

  test("没过结构闸的容器绝不进渲染库:非 zip 戴 .docx 名 ⇒ 零载体 + 诚实卡", async () => {
    const { harness, host } = await mountOffice("fake.docx", new TextEncoder().encode("this is not a zip at all"))
    expect(harness.calls.overlayOpen).toEqual([])
    expect(host.querySelector("[data-office-content]")).toBeNull()
    const card = host.querySelector("[data-codepuppy-fv-card]")
    expect(card).not.toBeNull()
    expect(card!.textContent).toContain("NOT_ZIP")
  })

  test("宿主页报渲染失败 ⇒ 换回文字提取那块画布,并说明为什么(不是空白等下去)", async () => {
    const harness = runtime.createViewerHarness({
      files: { "report.docx": { content: officeFixtures.docxContainer() } },
      overlayOfficeOutcome: { status: "failed", code: "RENDER_FAILED", detail: "boom in the renderer" },
    })
    const host = mount(harness.View)
    harness.viewer().open("report.docx")
    for (let i = 0; i < 6; i++) await flushTimers()
    // 载体先被打开过(默认走版式);#1936:不轮询 —— 打开后读的那一次 status 就把失败带回来。
    expect(harness.calls.overlayOpen.length).toBe(1)
    await flushTimers()
    const content = host.querySelector("[data-office-content]")
    expect(content).not.toBeNull()
    expect(content!.textContent!.trim().length).toBeGreaterThan(0)
    const degraded = host.querySelector("[data-codepuppy-fv-office-degraded]")
    expect(degraded).not.toBeNull()
    expect(degraded!.textContent).toContain("boom in the renderer")
    // 降级是换画布,不是重读文件:不该出现第二次 openRead。
    expect(harness.calls.openRead.filter((p) => p === "report.docx").length).toBe(1)
  })

  test("macro-enabled and template variants stay unsupported (they never reach any carrier)", async () => {
    const { harness, host } = await mountOffice("macros.docm", officeFixtures.docxContainer())
    expect(harness.calls.overlayOpen).toEqual([])
    expect(host.querySelector("[data-codepuppy-fv-office]")).toBeNull()
    expect(host.querySelector("[data-codepuppy-fv-card]")).not.toBeNull()
  })
})

// #1936 / #1964 design §4.11、§4.12 —— 原生载体由 NativeDocument 呈现:状态靠 main 推送(不轮询),
// 装载就绪才认领位置;装载失败给重试;Office 缺项给说明;PPTX 按计划渐进换到暂存的 PDF 视图。
describe("native document: pushed load state, retry, missing content, PPTX swap", () => {
  const claimed = (harness: { calls: { placements: Array<Record<string, unknown>> } }) =>
    harness.calls.placements.filter((placement) => placement.targetId !== null).map((placement) => placement.targetId)

  test("装载中:骨架、不认领位置;main 推送就绪后才认领", async () => {
    const harness = runtime.createViewerHarness({ files: {}, overlayLoad: "loading" })
    const host = mount(harness.View)
    await flush()
    harness.viewer().open("report.pdf")
    await flushTimers()
    expect(harness.calls.overlayOpen).toHaveLength(1)
    expect(host.querySelector("[data-codepuppy-native-loading]")).not.toBeNull()
    expect(harness.calls.overlayClaims).toEqual([])
    expect(harness.statusListeners()).toBe(1)

    harness.setOverlayLoad("rp_1", "ready")
    harness.pushStatus("rp_1")
    await flushTimers()
    expect(harness.calls.overlayClaims).toEqual(["rp_1"])
    expect(host.querySelector("[data-codepuppy-native-loading]")).toBeNull()

    host.querySelector<HTMLButtonElement>("[data-codepuppy-fv-back]")!.click()
    await flushTimers()
    expect(harness.statusListeners()).toBe(0)
  })

  test("不属于当前视图的推送不触发重读,不认领", async () => {
    const harness = runtime.createViewerHarness({ files: {}, overlayLoad: "loading" })
    mount(harness.View)
    await flush()
    harness.viewer().open("report.pdf")
    await flushTimers()
    harness.setOverlayLoad("rp_9", "ready")
    harness.pushStatus("rp_9")
    await flushTimers()
    expect(harness.calls.overlayClaims).toEqual([])
  })

  test("装载失败:说明与重试;重试关掉旧视图、重新打开", async () => {
    const harness = runtime.createViewerHarness({ files: {}, overlayLoad: "failed" })
    const host = mount(harness.View)
    await flush()
    harness.viewer().open("report.pdf")
    await flushTimers()
    const notice = host.querySelector("[data-codepuppy-native-document] .ui-notice")
    expect(notice?.textContent).toContain("预览没有加载出来")
    expect(notice?.textContent).toContain("name not resolved")
    expect(harness.calls.overlayClaims).toEqual([])

    harness.setOverlayLoad("rp_2", "ready")
    const retry = [...notice!.querySelectorAll<HTMLButtonElement>("button")].find((button) => button.textContent === "重试")!
    retry.click()
    await flushTimers()
    expect(harness.calls.overlayClose).toEqual(["rp_1"])
    expect(harness.calls.overlayOpen).toHaveLength(2)
    expect(harness.calls.overlayClaims).toEqual(["rp_2"])
    expect(host.querySelector("[data-codepuppy-native-document] .ui-notice")).toBeNull()
  })

  test("Office 画出来但有缺项:说明 + 用其他应用打开", async () => {
    const harness = runtime.createViewerHarness({
      files: { "deck.pptx": { content: officeFixtures.pptxContainer() } },
      overlayOfficeOutcome: { status: "rendered", detail: "3 slide(s)", missing: ["pptx-charts"] },
    })
    const host = mount(harness.View)
    harness.viewer().open("deck.pptx")
    for (let i = 0; i < 6; i++) await flushTimers()
    const notice = host.querySelector("[data-codepuppy-native-document] .ui-notice")
    expect(notice?.textContent).toContain("这份演示的部分内容无法在预览中显示")
    const open = [...notice!.querySelectorAll<HTMLButtonElement>("button")].find((button) => button.textContent === "用其他应用打开")!
    open.click()
    expect(harness.calls.openExternal).toEqual(["deck.pptx"])
    // 画出来了就是画出来了:仍然认领位置,不降级成文字。
    expect(harness.calls.overlayClaims).toEqual(["rp_1"])
    expect(host.querySelector("[data-office-content]")).toBeNull()
  })

  test("PPTX:计划走 PDF ⇒ 原生先显示,暂存视图就绪后换过去;卸载关掉两者", async () => {
    const harness = runtime.createViewerHarness({
      files: { "deck.pptx": { content: officeFixtures.pptxContainer() } },
      pptxPlan: { engine: "pdf", cached: false, slides: 3 },
      highFidelityResult: { ok: true, previewId: "rp_pdf" },
    })
    const host = mount(harness.View)
    harness.viewer().open("deck.pptx")
    for (let i = 0; i < 6; i++) await flushTimers()
    expect(harness.calls.overlayOpen.map((call) => call.kind)).toEqual(["office-pptx"])
    expect(harness.calls.overlayPlans).toEqual(["deck.pptx"])
    expect(harness.calls.overlayHighFidelity).toEqual(["deck.pptx"])
    expect(harness.calls.overlayClaims).toEqual(["rp_1", "rp_pdf"])
    expect(claimed(harness).at(-1)).toBe("rp_pdf")

    // main 在认领那一步换下原生预览(reason=replaced);那不是当前视图的事件,不报错。
    harness.emitOverlayClosed({ previewId: "rp_1", reason: "replaced" })
    await flushTimers()
    expect(host.querySelector("[data-codepuppy-fv-card]")).toBeNull()

    host.querySelector<HTMLButtonElement>("[data-codepuppy-fv-back]")!.click()
    await flushTimers()
    expect(harness.calls.overlayClose).toEqual(["rp_pdf"])
  })

  test("PPTX:计划走原生(运行时未就绪 / 超大)⇒ 不请求转换", async () => {
    const harness = runtime.createViewerHarness({
      files: { "deck.pptx": { content: officeFixtures.pptxContainer() } },
      pptxPlan: { engine: "native", reason: "huge-deck" },
    })
    mount(harness.View)
    harness.viewer().open("deck.pptx")
    for (let i = 0; i < 6; i++) await flushTimers()
    expect(harness.calls.overlayPlans).toEqual(["deck.pptx"])
    expect(harness.calls.overlayHighFidelity).toEqual([])
    expect(harness.calls.overlayClaims).toEqual(["rp_1"])
  })

  test("PPTX:转换失败 ⇒ 留在原生,不打扰读者", async () => {
    const harness = runtime.createViewerHarness({
      files: { "deck.pptx": { content: officeFixtures.pptxContainer() } },
      pptxPlan: { engine: "pdf", cached: false, slides: 3 },
      highFidelityResult: { ok: false, code: "conversion-failed", detail: "soffice crashed" },
    })
    const host = mount(harness.View)
    harness.viewer().open("deck.pptx")
    for (let i = 0; i < 6; i++) await flushTimers()
    expect(harness.calls.overlayHighFidelity).toEqual(["deck.pptx"])
    expect(harness.calls.overlayClaims).toEqual(["rp_1"])
    expect(host.querySelector("[data-codepuppy-native-document] .ui-notice")).toBeNull()
  })

  test("PPTX 已有缓存的 PDF:先问计划,直接请求高保真视图,根本不开原生", async () => {
    const harness = runtime.createViewerHarness({
      files: { "deck.pptx": { content: officeFixtures.pptxContainer() } },
      pptxPlan: { engine: "pdf", cached: true, slides: 3 },
      highFidelityResult: { ok: true, previewId: "rp_pdf" },
    })
    mount(harness.View)
    harness.viewer().open("deck.pptx")
    for (let i = 0; i < 6; i++) await flushTimers()
    expect(harness.calls.overlayPlans).toEqual(["deck.pptx"])
    expect(harness.calls.overlayOpen).toEqual([])
    expect(harness.calls.overlayHighFidelity).toEqual(["deck.pptx"])
    expect(harness.calls.overlayClaims).toEqual(["rp_pdf"])
  })

  test("PPTX 已有缓存但高保真打开失败 ⇒ 退回原生", async () => {
    const harness = runtime.createViewerHarness({
      files: { "deck.pptx": { content: officeFixtures.pptxContainer() } },
      pptxPlan: { engine: "pdf", cached: true, slides: 3 },
      highFidelityResult: { ok: false, code: "conversion-failed", detail: "cached PDF could not be opened" },
    })
    mount(harness.View)
    harness.viewer().open("deck.pptx")
    for (let i = 0; i < 6; i++) await flushTimers()
    expect(harness.calls.overlayHighFidelity).toEqual(["deck.pptx"])
    expect(harness.calls.overlayOpen.map((call) => call.kind)).toEqual(["office-pptx"])
    expect(harness.calls.overlayClaims).toEqual(["rp_1"])
  })

  test("原生版式报失败而转换仍在途:不降级、不卸载;转换成功后换到 PDF,始终不降级", async () => {
    const harness = runtime.createViewerHarness({
      files: { "deck.pptx": { content: officeFixtures.pptxContainer() } },
      overlayOfficeOutcome: { status: "failed", code: "RENDER_FAILED", detail: "boom in the renderer" },
      pptxPlan: { engine: "pdf", cached: false, slides: 3 },
      highFidelityResult: { ok: true, previewId: "rp_pdf" },
      gateHighFidelity: true,
    })
    const host = mount(harness.View)
    harness.viewer().open("deck.pptx")
    for (let i = 0; i < 6; i++) await flushTimers()
    expect(harness.calls.overlayOpen.map((call) => call.kind)).toEqual(["office-pptx"])
    expect(harness.calls.overlayHighFidelity).toEqual(["deck.pptx"])
    const during = harness.viewer().filePhase()
    expect(during?.phase === "office" ? during.carrier : during).toBe("layout")
    expect(host.querySelector("[data-codepuppy-fv-office-degraded]")).toBeNull()
    expect(harness.calls.overlayClose).toEqual([])

    harness.releaseHighFidelity()
    for (let i = 0; i < 6; i++) await flushTimers()
    expect(harness.calls.overlayClaims.at(-1)).toBe("rp_pdf")
    expect(host.querySelector("[data-codepuppy-fv-office-degraded]")).toBeNull()
    const after = harness.viewer().filePhase()
    expect(after?.phase === "office" ? after.carrier : after).toBe("layout")
  })

  test("原生版式报失败、转换随后也失败 ⇒ 这时才降级成文字并说明原因", async () => {
    const harness = runtime.createViewerHarness({
      files: { "deck.pptx": { content: officeFixtures.pptxContainer() } },
      overlayOfficeOutcome: { status: "failed", code: "RENDER_FAILED", detail: "boom in the renderer" },
      pptxPlan: { engine: "pdf", cached: false, slides: 3 },
      highFidelityResult: { ok: false, code: "conversion-failed", detail: "soffice crashed" },
      gateHighFidelity: true,
    })
    const host = mount(harness.View)
    harness.viewer().open("deck.pptx")
    for (let i = 0; i < 6; i++) await flushTimers()
    expect(host.querySelector("[data-codepuppy-fv-office-degraded]")).toBeNull()
    harness.releaseHighFidelity()
    for (let i = 0; i < 6; i++) await flushTimers()
    const degraded = host.querySelector("[data-codepuppy-fv-office-degraded]")
    expect(degraded?.textContent).toContain("boom in the renderer")
  })

  test("docx / xlsx / pdf 不请求计划(高保真只给 PPTX)", async () => {
    const harness = runtime.createViewerHarness({
      files: { "report.docx": { content: officeFixtures.docxContainer() } },
      pptxPlan: { engine: "pdf", cached: true, slides: 1 },
    })
    mount(harness.View)
    harness.viewer().open("report.docx")
    for (let i = 0; i < 6; i++) await flushTimers()
    expect(harness.calls.overlayPlans).toEqual([])
  })
})

// #1926(DESIGN-v033-shell-layout-a11y §4.6)/ #1994 design §4.7:原生载体的缩放不再是正文上方的一条,
// 而是登记给右栏页签栏「⋯」的四项(适合宽度 / 原始大小 / 缩小 / 放大)。默认适合宽度;缩小 / 放大按档位走(从适合宽度
// 出发以 100% 为基准);原始大小 = 100%;main 拒绝时留在原值。正文里没有缩放条、没有文件名头。
describe("#1926 #1994 native document zoom through the preview menu", () => {
  const preview = () => import("../src/renderer/features/preview/session-right-rail")
  const menu = async (harness: { previewStore: () => unknown }) => {
    const { previewMenuEntries } = await preview()
    return previewMenuEntries(harness.previewStore() as never) as Array<{ kind?: string; label?: string; disabledReason?: { message: string }; onSelect?: () => void }>
  }
  const choose = async (harness: { previewStore: () => unknown }, label: string) => {
    const item = (await menu(harness)).find((entry) => entry.label === label)
    expect(item, `菜单里没有「${label}」`).toBeDefined()
    item!.onSelect!()
    await flushTimers()
  }
  const current = (harness: { previewStore: () => unknown }) =>
    (harness.previewStore() as { viewerActions: () => { zoom?: { current: () => unknown } } }).viewerActions().zoom?.current()

  test("就绪后才有缩放项;默认适合宽度;放大 / 缩小按档位走并交给 main;原始大小 = 100%;适合宽度切回;正文没有缩放条与文件名头", async () => {
    const harness = runtime.createViewerHarness({ files: {}, overlayLoad: "loading", previewActions: true })
    const host = mount(harness.View)
    await flush()
    harness.viewer().open("report.pdf")
    await flushTimers()
    expect((await menu(harness)).some((entry) => entry.label === "放大")).toBe(false)
    harness.setOverlayLoad("rp_1", "ready")
    harness.pushStatus("rp_1")
    await flushTimers()

    expect(host.querySelector("[data-codepuppy-preview-zoom]")).toBeNull()
    expect(host.querySelector(".a-fv-head")).toBeNull()
    expect((await menu(harness)).filter((entry) => entry.label).map((entry) => entry.label)).toEqual([
      "上一个文件",
      "下一个文件",
      "适合宽度",
      "原始大小",
      "缩小",
      "放大",
      "保存到…",
      expect.any(String),
      "用默认应用打开",
    ])
    expect(current(harness)).toEqual({ kind: "fit-width" })

    await choose(harness, "放大")
    await choose(harness, "放大")
    await choose(harness, "缩小")
    expect(current(harness)).toEqual({ kind: "percent", value: 110 })
    await choose(harness, "原始大小")
    expect(current(harness)).toEqual({ kind: "percent", value: 100 })
    await choose(harness, "适合宽度")
    expect(current(harness)).toEqual({ kind: "fit-width" })
    expect(harness.calls.overlayZoom).toEqual([
      { previewId: "rp_1", zoom: { kind: "percent", value: 110 } },
      { previewId: "rp_1", zoom: { kind: "percent", value: 125 } },
      { previewId: "rp_1", zoom: { kind: "percent", value: 110 } },
      { previewId: "rp_1", zoom: { kind: "percent", value: 100 } },
      { previewId: "rp_1", zoom: { kind: "fit-width" } },
    ])
  })

  test("走到最大(300%)/ 最小(50%)那一项置灰并说明,不再请求", async () => {
    const harness = runtime.createViewerHarness({ files: {}, previewActions: true })
    mount(harness.View)
    await flush()
    harness.viewer().open("report.pdf")
    await flushTimers()
    for (let i = 0; i < 7; i++) await choose(harness, "放大")
    expect(current(harness)).toEqual({ kind: "percent", value: 300 })
    expect((await menu(harness)).find((entry) => entry.label === "放大")?.disabledReason?.message).toBe("已经是最大")
    expect(harness.calls.overlayZoom.map((call) => (call.zoom.kind === "percent" ? call.zoom.value : 0))).toEqual([110, 125, 150, 175, 200, 250, 300])
    await choose(harness, "原始大小")
    for (let i = 0; i < 4; i++) await choose(harness, "缩小")
    expect(current(harness)).toEqual({ kind: "percent", value: 50 })
    expect((await menu(harness)).find((entry) => entry.label === "缩小")?.disabledReason?.message).toBe("已经是最小")
    expect(harness.calls.overlayZoom.slice(8).map((call) => (call.zoom.kind === "percent" ? call.zoom.value : 0))).toEqual([90, 75, 67, 50])
  })

  test("main 拒绝(视图已关、宿主页还在渲染、取不到阅读位置)⇒ 缩放留在原值", async () => {
    const harness = runtime.createViewerHarness({ files: {}, zoomResult: { ok: false }, previewActions: true })
    mount(harness.View)
    await flush()
    harness.viewer().open("report.pdf")
    await flushTimers()
    await choose(harness, "放大")
    expect(harness.calls.overlayZoom).toEqual([{ previewId: "rp_1", zoom: { kind: "percent", value: 110 } }])
    expect(current(harness)).toEqual({ kind: "fit-width" })
  })

  // 0.3.7 #file-preview-md:「预览 | 源码」是页签栏的分段控件,读的是查看器登记的 markdownMode;「⋯」里不再重复这一项。
  test("Markdown:源码 / 预览经登记的 markdownMode 切换,不重新读取;文件动作走查看器自己的通道", async () => {
    const harness = runtime.createViewerHarness({ files: { "docs/arch.md": { content: "# Hello\n\nWorld." } }, previewActions: true })
    const host = mount(harness.View)
    await flush()
    harness.viewer().open("docs/arch.md")
    await flushTimers()
    expect(host.querySelector("[data-codepuppy-fv-markdown] .ui-prose h1")!.textContent).toBe("Hello")
    const reads = harness.calls.openRead.length
    type Mode = { current: () => string; set: (mode: "preview" | "source") => void }
    const mode = () => (harness.previewStore() as { viewerActions: () => { markdownMode?: Mode } }).viewerActions().markdownMode!
    expect((await menu(harness)).some((entry) => entry.label === "显示源码" || entry.label === "显示预览")).toBe(false)
    mode().set("source")
    await flush()
    expect(mode().current()).toBe("source")
    expect(host.querySelector("[data-codepuppy-fv-markdown]")).toBeNull()
    expect(host.querySelector(".ui-code.view .src")!.textContent).toContain("# Hello")
    mode().set("preview")
    await flush()
    expect(host.querySelector("[data-codepuppy-fv-markdown]")).not.toBeNull()
    expect(harness.calls.openRead.length).toBe(reads)
    await choose(harness, "保存到…")
    await choose(harness, "用默认应用打开")
    expect(harness.calls.saveCopy).toEqual(["docs/arch.md"])
    // #2000「打开文件用」:Markdown 是文本,交给设置里的编辑器(main 侧按设置决定,没设就是系统默认)。
    expect(harness.calls.openExternal).toEqual(["docs/arch.md [text]"])
  })

  // 0.3.7 #file-preview-md(C3a r1):相对图片一张一张读;切到源码 / 换文件 / 卸载就取消 ——
  // 正在读的那张在分块之间停下并关掉句柄(main 侧同时打开的读取最多 4 个),还没轮到的不再打开,也不建对象 URL。
  test("Markdown 图片:切到源码时取消读取 —— 在读的那张停在分块之间并关句柄,排队的不再打开", async () => {
    const big = new Uint8Array(300 * 1024)
    big.set([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a])
    const harness = runtime.createViewerHarness({
      files: {
        "docs/a.md": { content: "# 图\n\n![一](one.png)\n\n![二](two.png)\n" },
        "docs/one.png": { content: big },
        "docs/two.png": { content: big },
      },
      gated: true,
      previewActions: true,
    })
    const created: string[] = []
    const createObjectURL = URL.createObjectURL
    URL.createObjectURL = (blob: Blob) => {
      created.push(blob.type)
      return "blob:test"
    }
    try {
      const host = mount(harness.View)
      await flush()
      harness.viewer().open("docs/a.md")
      await flushTimers()
      harness.releaseChunk()
      await flushTimers()
      await flushTimers()
      expect(host.querySelector("[data-codepuppy-fv-markdown] h1")!.textContent).toBe("图")
      expect(harness.calls.openRead).toEqual(["docs/a.md", "docs/one.png"])
      const image = harness.calls.readChunk.find((call) => call.readId !== harness.calls.readChunk[0]!.readId)!.readId
      type Mode = { set: (mode: "preview" | "source") => void }
      ;(harness.previewStore() as { viewerActions: () => { markdownMode?: Mode } }).viewerActions().markdownMode!.set("source")
      await flush()
      harness.releaseChunk()
      await flushTimers()
      await flushTimers()
      expect(harness.calls.readChunk.filter((call) => call.readId === image), "第一块之后不再读").toHaveLength(1)
      expect(harness.calls.closeRead, "句柄已关").toContain(image)
      expect(harness.calls.openRead, "排队的第二张不再打开").not.toContain("docs/two.png")
      expect(created, "卸载后不建对象 URL").toEqual([])
    } finally {
      URL.createObjectURL = createObjectURL
    }
  })

  test("Markdown 链接:javascript: 地址不成为可点的链接,http(s) 交给系统打开", async () => {
    const harness = runtime.createViewerHarness({
      files: { "docs/links.md": { content: "[坏](javascript:alert(1)) 与 [好](https://example.com/a)\n" } },
    })
    const opened: string[] = []
    const api = (window as unknown as { api: Record<string, unknown> }).api
    const openLink = api.openLink
    api.openLink = (href: string) => void opened.push(href)
    try {
      const host = mount(harness.View)
      await flush()
      harness.viewer().open("docs/links.md")
      await flushTimers()
      const prose = host.querySelector("[data-codepuppy-fv-markdown] .ui-prose")!
      expect(prose.textContent).toContain("坏")
      const anchors = [...prose.querySelectorAll("a")]
      expect(anchors.map((a) => a.getAttribute("href"))).toEqual(["https://example.com/a"])
      expect(prose.innerHTML).not.toContain("javascript:")
      anchors[0]!.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }))
      expect(opened).toEqual(["https://example.com/a"])
    } finally {
      api.openLink = openLink
    }
  })
})
