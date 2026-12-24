// 右栏唯一预览的真浏览器版式场景(#1994 design §4.7,冻结稿 #shell-scroll-and-clean-preview,AC-07)。
// 挂的是生产右栏 WorkspaceRightPanel(aside + 左缘拖拽热区 + SessionRightRail + PreviewPane + FileViewerView +
// NativeDocument + NativeSlot)与它们自己导入的 CSS;只桩 IPC。原生视图(网页 / PDF / Office)画在 main 的
// WebContentsView 上,所以它占的位置只看朝 main 去的那条边:每次 nativeView.place 的放置都记在 window.__placements。
// 文件字节来自仓库里的真实样本(Office 结构闸要读真 OOXML)。
import { createSignal } from "solid-js"
import { render } from "solid-js/web"
import "../src/renderer/codepuppy-ui/session-workspace/session-workspace.css"
import { createPreviewStore, SessionRightRail } from "../src/renderer/features/preview"
import { Button, StartupScreen } from "../src/renderer/design-system"
import { setRightPanelOpen } from "../src/renderer/codepuppy-ui/session-workspace/right-panel-state"
import { WorkspaceRightPanel } from "../src/renderer/codepuppy-ui/session-workspace/session-workspace-shell"
import type { NativePlacement } from "../src/shared/native-view"
import docx from "../../ext/test-fixtures/document-assets/templates/chinese-report.docx?url"
import pptx from "../../ext/test-fixtures/document-assets/templates/chinese-presentation.pptx?url"
import xlsx from "../../ext/test-fixtures/document-assets/templates/chinese-analysis.xlsx?url"
import png from "../src/renderer/brand/brand-mark.png?url"
import { createEngineOutput, type TerminalSessions } from "../src/renderer/stores/terminal-channel"
import { createTerminalView, type TerminalView } from "../src/renderer/services/terminal-renderer"
import type { CodePuppyTerminalEngineChannel } from "../src/renderer/codepuppy-ui/session-rail/terminal/terminal-rail-core"
// 与生产入口同序:功能模块的样式(preview.css 等)先进,设计系统 components.css 后进(shell/app-shell.tsx)。
// 同特异性的覆写在这里与真实应用同输同赢,不会在场景里假绿。
import "../src/renderer/design-system/components.css"

const SAMPLES: Record<string, string> = { "report.docx": docx, "deck.pptx": pptx, "sheet.xlsx": xlsx, "chart.png": png, "docs/assets/price-bands.png": png }
// 0.3.7 #file-preview-code / #file-preview-md:代码(含一行超宽)、6000 行的大文件与一份带表格、提示块、相对图片、远程图、代码块、链接的 Markdown。
const WIDE = `export const ENTITLEMENT_MATRIX = { free: ["chat"], pro: ["chat", "cloud", "image"], team: ["chat", "cloud", "image", "admin", "audit", "export", "sso", "scim"] } as const // ${"x".repeat(160)}`
const TEXT: Record<string, string> = {
  "src/entitlement.ts": [
    `import { plans } from "./plans"`,
    ``,
    `/** 判断账户能不能用某项云能力。 */`,
    `export function canUse(plan: string, feature: string): boolean {`,
    `  const allowed = plans[plan] ?? []`,
    `  return allowed.includes(feature) && feature !== "admin"`,
    `}`,
    WIDE,
    ...Array.from({ length: 44 }, (_, i) => `export const limit${i} = ${i * 10} // 第 ${i} 档`),
  ].join("\n"),
  // 0.3.9 实机复验打开的那份:对话里生成的 sample.md。
  "sample.md": "# Sample\n\n正文。",
  "src/big.ts": Array.from({ length: 6000 }, (_, i) => `export const value${i + 1} = ${i + 1} // line ${i + 1}`).join("\n"),
  // 名字很长的 Markdown:窄右栏里页签标题省略,不压到「预览 | 源码」与「⋯」上。
  "docs/2026 年第三季度各渠道价格带复盘与下季度门店扩张计划.md": "# 长标题\n\n正文。",
  "docs/季度复盘.md": [
    "# 季度复盘：价格带与渠道",
    "",
    "300–500 元价格带贡献了本季度 **41%** 的销量,详见 [数据看板](https://example.com/board)。",
    "",
    "> [!NOTE]",
    "> 西南门店数据截至 9 月 28 日,最后两天按日均补齐。",
    "",
    "## 各价格带销量",
    "",
    "| 价格带 | 销量（万件） | 占比 |",
    "| --- | ---: | ---: |",
    "| 200 元以下 | 22.3 | 9% |",
    "| 300–500 元 | 101.4 | 41% |",
    "",
    "![价格带分布](./assets/price-bands.png)",
    "",
    "![追踪像素](https://tracker.example/pixel.png)",
    "",
    "## 怎么复现",
    "",
    "```sql",
    "select price_band, sum(units) as units",
    "from store_sales",
    "group by price_band;",
    "```",
    "",
    "- 在西南追加 40 家门店",
    "- 1 月中旬前完成两场品牌直播专场",
  ].join("\n"),
}
const directory = "/Users/me/orbit-web"
const identity = { serverKey: "sidecar", directory, sessionID: "ses_1" }

type Harness = {
  __placements: NativePlacement[]
  __links: string[]
  /** `?scene=terminal`:终端交给 PTY 的尺寸与键入(生产视图的 onSize / onInput)。 */
  __ptySizes: Array<{ cols: number; rows: number }>
  __ptyInput: string[]
  __openPreview: (relPath: string) => void
  __openInlinePreview: (url: `data:${string}`) => void
  __harnessReady: boolean
}
const harness = window as unknown as Harness
harness.__placements = []
harness.__links = []
harness.__ptySizes = []
harness.__ptyInput = []

const reads = new Map<string, Uint8Array>()
let nextRead = 0
let nextPreview = 0
const ok = <T,>(value: T) => Promise.resolve(value)
Object.defineProperty(window, "api", {
  configurable: true,
  value: {
    nativeView: {
      place: (placement: NativePlacement) => {
        harness.__placements.push(structuredClone(placement))
        return ok({ ok: true })
      },
    },
    workspaceFile: {
      openRead: async (_directory: string, relPath: string) => {
        const url = SAMPLES[relPath]
        const text = TEXT[relPath]
        if (!url && text === undefined) return { ok: false, code: "not-found" }
        const bytes = text !== undefined ? new TextEncoder().encode(text) : new Uint8Array(await (await fetch(url!)).arrayBuffer())
        const readId = `read_${++nextRead}`
        reads.set(readId, bytes)
        return { ok: true, readId, totalBytes: bytes.length }
      },
      readChunk: async (readId: string, offset: number, length: number) => {
        const bytes = reads.get(readId)!
        const chunk = bytes.slice(offset, offset + length)
        return { ok: true, bytes: chunk, eof: offset + chunk.length >= bytes.length }
      },
      closeRead: (readId: string) => void reads.delete(readId),
      openExternal: () => ok({ ok: true }),
      reveal: () => ok({ ok: true }),
      saveCopy: () => ok({ ok: true }),
      digest: () => ok({ ok: true, digests: {} }),
    },
    railPreview: {
      open: () => ok({ ok: true, previewId: `rp_${++nextPreview}` }),
      close: () => ok({ ok: true }),
      status: (previewId: string) => ok({ ok: true, previewId, open: true, blockedPaths: [], load: "ready" }),
      onClosed: () => () => {},
      onStatusChanged: () => () => {},
      plan: () => ok({ engine: "native", reason: "runtime-not-ready" }),
      openHighFidelity: () => ok({ ok: false, code: "runtime-not-ready" }),
      setZoom: () => ok({ ok: true }),
    },
    runArtifacts: { projectUsage: () => ok({ ok: false, reason: "harness" }) },
    openLink: (href: string) => void harness.__links.push(href),
  },
})

// `?scene=terminal`:终端页签挂一个真终端视图(生产 createEngineOutput + createTerminalView,Ghostty WASM 真画布),
// 写一行提示符;没有 PTY,交给它的尺寸与键入记在 window.__ptySizes / __ptyInput。聚焦请求与生产同形(打开终端页签时请求、
// 视图就绪后交焦点并撤销)。脚条与 owner 0.3.5 截图同:运行中 · zsh · 沙箱开启。
const terminalScene = new URLSearchParams(location.search).get("scene") === "terminal"
// `?review=1`:会话右栏(生产 SessionRightRail)多一个「审查」页签,四个页签同排在默认 400px 宽里,量窄栏的页签栏。
const reviewTab = new URLSearchParams(location.search).has("review")
// `&count=N` / `&running=1`:审查页签的改动数角标与终端页签的运行点(SessionRightRail 自己的 reviewCount / terminalActive)。
const reviewCount = Number(new URLSearchParams(location.search).get("count")) || undefined
const terminalRunning = new URLSearchParams(location.search).has("running")
const views = new Map<string, TerminalView>()
const [focusRequest, setFocusRequest] = createSignal<string>()
const terminalSessions = {
  all: () => [{ id: "pty_1", title: "Terminal 1", titleNumber: 1 }],
  focusRequest,
  cancelFocus: () => setFocusRequest(undefined),
  view(id: string) {
    let view = views.get(id)
    if (!view) {
      view = createTerminalView({
        onInput: (data) => void harness.__ptyInput.push(data),
        onSize: (cols, rows) => void harness.__ptySizes.push({ cols, rows }),
        openLink: () => {},
        passthrough: () => false,
      })
      view.write("Last login: Tue Dec  8 21:36:02 on ttys001\r\nuser@mac project % ")
      views.set(id, view)
    }
    return view
  },
} as unknown as TerminalSessions
const terminalChannel: CodePuppyTerminalEngineChannel = {
  identity,
  ready: () => true,
  instances: () => [{ id: "pty_1", title: "Terminal 1", running: true }],
  activeID: () => "pty_1",
  open: () => {},
  close: () => {},
  create: () => {},
  requestFocus: (id) => setFocusRequest(id),
  cancelFocus: () => setFocusRequest(undefined),
  footStatus: () => ({ running: true, shell: "zsh" }),
  EngineOutput: createEngineOutput(terminalSessions),
}

const preview = createPreviewStore()
harness.__openPreview = (relPath) => preview.open({ kind: "WorkspaceFile", workspace: { serverKey: identity.serverKey, directory }, relPath })
harness.__openInlinePreview = url => preview.open({ kind: "InlineMedia", workspace: { serverKey: identity.serverKey, directory }, sessionID: identity.sessionID, partID: "inline-image", name: "内联图片", mime: "image/png", url })
setRightPanelOpen(true)

// `?scene=startup` / `?scene=startup-failed`:启动这一屏(0.3.7 #startup-screen / #startup-failed)—— 生产 StartupScreen 与它的样式,
// 品牌图是仓库里那张真 PNG。
const startupScene = new URLSearchParams(location.search).get("scene")
const startup =
  startupScene === "startup" || startupScene === "startup-failed"
    ? () => (
        <div class="ui-root">
          <StartupScreen
            mark={png}
            label="正在启动工作台…"
            failed={startupScene === "startup-failed"}
            title="本地引擎未能启动"
            actions={
              <>
                <Button variant="ghost">换到 Ubuntu（WSL）</Button>
                <Button variant="primary" icon="refresh">
                  重新启动
                </Button>
              </>
            }
          />
        </div>
      )
    : undefined

render(
  () => startup?.() ?? (
    <div class="ui-root a-ui" style={{ position: "fixed", inset: "0", display: "flex" }}>
      <div style={{ flex: "1" }} />
      <div class="a-swk-root" style={{ display: "flex", width: "900px" }}>
        <main style={{ flex: "1" }} />
        {reviewTab ? (
          <aside class="a-swk-rail-host" style={{ width: "400px" }}>
            <SessionRightRail
              store={preview}
              reviewCount={reviewCount ? () => reviewCount : undefined}
              terminalActive={terminalRunning ? () => true : undefined}
              review={() => null}
              terminal={() => null}
              files={{ workspace: { serverKey: identity.serverKey, directory }, sessionID: identity.sessionID, listDir: async () => [] }}
            />
          </aside>
        ) : (
          <WorkspaceRightPanel
            live={{ current: () => ({ identity, project: "orbit-web", title: "", activity: "idle" }), accepts: () => true }}
            panels={{ files: () => null }}
            terminalChannel={terminalScene ? () => terminalChannel : undefined}
            sandbox={terminalScene ? () => true : undefined}
            preview={preview}
            files={{ listDir: async () => [] }}
          />
        )}
      </div>
    </div>
  ),
  document.getElementById("root")!,
)
harness.__harnessReady = true
