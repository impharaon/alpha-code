// 右栏唯一预览的真浏览器版式场景(#1994 design §4.7,冻结稿 #shell-scroll-and-clean-preview,AC-07)。
// 挂的是生产右栏 WorkspaceRightPanel(aside + 左缘拖拽热区 + SessionRightRail + PreviewPane + FileViewerView +
// NativeDocument + NativeSlot)与它们自己导入的 CSS;只桩 IPC。原生视图(网页 / PDF / Office)画在 main 的
// WebContentsView 上,所以它占的位置只看朝 main 去的那条边:每次 nativeView.place 的放置都记在 window.__placements。
// 文件字节来自仓库里的真实样本(Office 结构闸要读真 OOXML)。
import { render } from "solid-js/web"
import "../src/renderer/design-system/components.css"
import "../src/renderer/codepuppy-ui/session-workspace/session-workspace.css"
import { createPreviewStore } from "../src/renderer/features/preview"
import { Button, StartupScreen } from "../src/renderer/design-system"
import { setRightPanelOpen } from "../src/renderer/codepuppy-ui/session-workspace/right-panel-state"
import { WorkspaceRightPanel } from "../src/renderer/codepuppy-ui/session-workspace/session-workspace-shell"
import type { NativePlacement } from "../src/shared/native-view"
import docx from "../src/main/fixtures/document-assets/templates/chinese-report.docx?url"
import pptx from "../src/main/fixtures/document-assets/templates/chinese-presentation.pptx?url"
import xlsx from "../src/main/fixtures/document-assets/templates/chinese-analysis.xlsx?url"
import png from "../src/renderer/brand/brand-mark.png?url"
import { createEngineOutput, type TerminalSessions } from "../src/renderer/stores/terminal-channel"
import { createTerminalView, type TerminalView } from "../src/renderer/services/terminal-renderer"
import type { CodePuppyTerminalEngineChannel } from "../src/renderer/codepuppy-ui/session-rail/terminal/terminal-rail-core"

const SAMPLES: Record<string, string> = { "report.docx": docx, "deck.pptx": pptx, "sheet.xlsx": xlsx, "chart.png": png }
const directory = "/Users/me/orbit-web"
const identity = { serverKey: "sidecar", directory, sessionID: "ses_1" }

type Harness = { __placements: NativePlacement[]; __openPreview: (relPath: string) => void; __openInlinePreview: (url: `data:${string}`) => void; __harnessReady: boolean }
const harness = window as unknown as Harness
harness.__placements = []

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
        if (!url) return { ok: false, code: "not-found" }
        const bytes = new Uint8Array(await (await fetch(url)).arrayBuffer())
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
  },
})

// `?scene=terminal`:终端页签挂一个真终端视图(生产 createEngineOutput + createTerminalView,Ghostty WASM 真画布),
// 写一行提示符;没有 PTY,输入不去任何地方。脚条与 owner 0.3.5 截图同:运行中 · zsh · 沙箱开启。
const terminalScene = new URLSearchParams(location.search).get("scene") === "terminal"
const views = new Map<string, TerminalView>()
const terminalSessions = {
  all: () => [{ id: "pty_1", title: "Terminal 1", titleNumber: 1 }],
  focusRequest: () => undefined,
  cancelFocus: () => {},
  view(id: string) {
    let view = views.get(id)
    if (!view) {
      view = createTerminalView({ onInput: () => {}, onSize: () => {}, openLink: () => {}, passthrough: () => false })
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
  requestFocus: () => {},
  cancelFocus: () => {},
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
        <WorkspaceRightPanel
          live={{ current: () => ({ identity, project: "orbit-web", title: "", activity: "idle" }), accepts: () => true }}
          panels={{ files: () => null }}
          terminalChannel={terminalScene ? () => terminalChannel : undefined}
          sandbox={terminalScene ? () => true : undefined}
          preview={preview}
          files={{ listDir: async () => [] }}
        />
      </div>
    </div>
  ),
  document.getElementById("root")!,
)
harness.__harnessReady = true
