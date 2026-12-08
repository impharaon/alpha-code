/**
 * REQ-125 C3-files — test-only harness. Feeds the real state factory + view with fake typed
 * IO so the component cases (test-component/session-rail-files.cases.ts) exercise genuine
 * behavior (lazy tree loads, debounce/abort, identity binding) without app contexts.
 */

import { createSignal, Show, type JSX } from "solid-js"
import {
  sameSessionIdentity,
  type CodePuppySessionIdentity,
  type CodePuppySessionLiveSnapshot,
} from "../../session-workspace/session-workspace-core"
import { setRightPanelOpen } from "../../session-workspace/right-panel-state"
import {
  SessionWorkspaceShell,
  type CodePuppySessionLiveContext,
  type SessionRailApi,
  type SessionRailPanelRenderers,
} from "../../session-workspace/session-workspace-shell"
import { Dialog } from "../../Dialog"
import type { FileChangeKind } from "./files-core"
import { createFilesPanelState, type FilesPanelIO, type FilesPanelState } from "./files-state"
import { SessionRailFilesView } from "./files-view"
import type {
  FileViewerRefusal,
  RailPreviewBounds,
  RailPreviewClosedEvent,
  RailPreviewLoad,
  RailPreviewOfficeOutcome,
  RailPreviewOpenResult,
  RailPreviewStatusChangedEvent,
  RailPreviewZoom,
  WorkspaceFileChunkResult,
} from "../../../../shared/file-viewer"
import type { HighFidelityOpenResult, PptxPreviewPlan } from "../../../../shared/office-preview"
import { FILE_VIEWER_CHUNK_BYTES } from "../../../../shared/file-viewer"
import type { FileViewerOverlayIO } from "./file-viewer-io"
import { createFileViewerState, type FileViewerState } from "./file-viewer-state"
import { FileViewerView } from "./file-viewer-view"
import type { NativePlacement } from "../../../../shared/native-view"
import { claimNativeView } from "../../../stores/native-view"
import { createPreviewStore, type PreviewStore } from "../../../features/preview/preview-store"
import { setExtHubOpen } from "../../../extensions/ext-hub-state"

export interface FilesHarnessCalls {
  listDir: string[]
  findFiles: string[]
  jumpToReview: string[]
  open: string[]
  close: string[]
  setActive: string[]
  openViewer: string[]
}

export function createFilesHarness(options?: {
  listDir?: (path: string) => Promise<readonly unknown[]>
  findFiles?: (query: string, signal: AbortSignal) => Promise<readonly unknown[]>
  searchDebounceMs?: number
  treeDirCap?: number
  treeTotalCap?: number
}) {
  const calls: FilesHarnessCalls = {
    listDir: [],
    findFiles: [],
    jumpToReview: [],
    open: [],
    close: [],
    setActive: [],
    openViewer: [],
  }
  const [tabsAll, setTabsAll] = createSignal<string[]>([])
  const [tabActive, setTabActive] = createSignal<string | undefined>()
  const [changeKinds, setChangeKinds] = createSignal<ReadonlyMap<string, FileChangeKind>>(new Map())
  const [stillCurrent, setStillCurrent] = createSignal(true)

  const io: FilesPanelIO = {
    root: "/tmp/workspace",
    stillCurrent,
    treeDirCap: options?.treeDirCap,
    treeTotalCap: options?.treeTotalCap,
    listDir: (path) => {
      calls.listDir.push(path)
      return (options?.listDir ?? (() => Promise.resolve([])))(path)
    },
    findFiles: (query, signal) => {
      calls.findFiles.push(query)
      return (options?.findFiles ?? (() => Promise.resolve([])))(query, signal)
    },
    changeKinds,
    openedTabs: {
      all: tabsAll,
      active: tabActive,
      open: (tab) => {
        calls.open.push(tab)
        setTabsAll((all) => (all.includes(tab) ? all : [...all, tab]))
        setTabActive(tab)
      },
      close: (tab) => {
        calls.close.push(tab)
        setTabsAll((all) => all.filter((item) => item !== tab))
        setTabActive((active) => (active === tab ? undefined : active))
      },
      setActive: (tab) => {
        calls.setActive.push(tab)
        setTabActive(tab)
      },
    },
    jumpToReview: (path) => {
      calls.jumpToReview.push(path)
    },
    openViewer: (path) => {
      calls.openViewer.push(path)
    },
    searchDebounceMs: options?.searchDebounceMs ?? 0,
  }

  let state: FilesPanelState | undefined
  const View = () => {
    state = createFilesPanelState(io)
    return <SessionRailFilesView state={state} />
  }

  return { View, calls, setTabsAll, setTabActive, setChangeKinds, setStillCurrent, state: () => state! }
}

export function createShellHarness(panels: SessionRailPanelRenderers, timeline?: (rail: SessionRailApi) => JSX.Element) {
  const identity: CodePuppySessionIdentity = { serverKey: "sidecar", directory: "/tmp/workspace", sessionID: "ses_rail" }
  const snapshot: CodePuppySessionLiveSnapshot = { identity, project: "workspace", title: "整理架构说明", activity: "idle" }
  const [current, setCurrent] = createSignal<CodePuppySessionLiveSnapshot | undefined>(snapshot)
  const live: CodePuppySessionLiveContext = {
    current,
    accepts: (candidate) => sameSessionIdentity(candidate, current()?.identity),
  }
  const Shell = () => {
    setRightPanelOpen(true) // 右栏生产默认收起;这批用例验的是展开后的页签条
    return <SessionWorkspaceShell live={live} panels={panels} timeline={timeline} />
  }
  return { Shell, setSnapshot: setCurrent, identity }
}

/** Shell + fake review panel for the rail-integration cases (JSX lives here, in transformed code).
 *  会话右栏的文件页签由 SessionRightRail 自己画(ADR-058),rail api 经时间线 renderer 拿到(与生产同一条)。 */
export function createShellCaseHarness() {
  let railApi: SessionRailApi | undefined
  // #1933:右栏面板(审查卡「查看整份文件」)拿到的右栏对象 —— 与时间线同一个外层对象才进唯一预览。
  let panelRailApi: SessionRailApi | undefined
  const harness = createShellHarness(
    {
      files: () => null,
      review: (rail) => {
        panelRailApi = rail
        return <div data-fake-review-panel>{rail.reviewTarget()?.file ?? ""}</div>
      },
    },
    (rail) => {
      railApi = rail
      return <div data-fake-timeline />
    },
  )
  return { Shell: harness.Shell, rail: () => railApi, panelRail: () => panelRailApi, setSnapshot: harness.setSnapshot, identity: harness.identity }
}


// ── REQ-108 file viewer harness ──────────────────────────────────────────────────────────

export interface ViewerFakeFile {
  content?: string | Uint8Array
  /** openRead 报告的总大小(缺省 = content 长度;override 用来演过大文件)。 */
  totalBytes?: number
  refusal?: FileViewerRefusal
}

export interface ViewerHarnessCalls {
  openRead: string[]
  readChunk: Array<{ readId: string; offset: number; length: number }>
  closeRead: string[]
  openExternal: string[]
  reveal: string[]
  saveCopy: string[]
  overlayOpen: Array<{ path: string; kind: string; bounds: RailPreviewBounds }>
  overlayClose: string[]
  overlayClaims: string[]
  /** #1964:PPTX 计划与高保真打开(按路径)。 */
  overlayPlans: string[]
  overlayHighFidelity: string[]
  /** #1926:预览缩放请求(按视图)。 */
  overlayZoom: Array<{ previewId: string; zoom: RailPreviewZoom }>
  /** 经生产放置源(stores/native-view)真正发往 main 协调器的每一份放置。 */
  placements: NativePlacement[]
}

export function createViewerHarness(options: {
  files: Record<string, ViewerFakeFile>
  /** true = readChunk 挂起,由 releaseChunk() 手动放行(测取消/迟到内容)。 */
  gated?: boolean
  overlayOpenResult?: RailPreviewOpenResult
  /** #1229:让用例驱动「版式宿主页报了什么」——降级路只能从这里进。 */
  overlayOfficeOutcome?: RailPreviewOfficeOutcome
  /** #1936:原生视图的初始装载态(缺省 ready);setOverlayLoad + pushStatus 驱动推送。 */
  overlayLoad?: RailPreviewLoad
  /** #1964:PPTX 计划与高保真结果(缺省原生、不转换)。 */
  pptxPlan?: PptxPreviewPlan
  highFidelityResult?: HighFidelityOpenResult
  /** true = 高保真打开挂起,由 releaseHighFidelity() 放行(测转换在途时的版式失败)。 */
  gateHighFidelity?: boolean
  /** #1926:main 对缩放请求的回答(缺省 ok)。 */
  zoomResult?: { ok: boolean }
  /** #1994:像右栏唯一预览那样把查看器动作登记进一个预览 store(无头部,缩放等走页签栏「⋯」)。 */
  previewActions?: boolean
}) {
  const calls: ViewerHarnessCalls = {
    openRead: [],
    readChunk: [],
    closeRead: [],
    openExternal: [],
    reveal: [],
    saveCopy: [],
    overlayOpen: [],
    overlayClose: [],
    overlayClaims: [],
    overlayPlans: [],
    overlayHighFidelity: [],
    overlayZoom: [],
    placements: [],
  }
  // 放置源走生产 store → services → window.api.nativeView.place;这里只截住朝 main 去的那条边。
  const api = ((window as unknown as { api?: Record<string, unknown> }).api ??= {})
  api.nativeView = {
    place: (placement: NativePlacement) => {
      calls.placements.push(placement)
      return Promise.resolve({ ok: true })
    },
  }
  let nextRead = 0
  const contents = new Map<string, Uint8Array>()
  const totals = new Map<string, number>()
  const pending: Array<() => void> = []
  const overlayClosedCbs = new Set<(e: RailPreviewClosedEvent) => void>()
  const overlayStatusCbs = new Set<(e: RailPreviewStatusChangedEvent) => void>()
  const loads = new Map<string, RailPreviewLoad>()
  const staged = new Set<string>()
  const highFidelityGate: Array<() => void> = []

  const bytesOf = (file: ViewerFakeFile): Uint8Array => {
    if (file.content === undefined) return new Uint8Array(0)
    return typeof file.content === "string" ? new TextEncoder().encode(file.content) : file.content
  }

  const io = {
    openRead: (path: string) => {
      calls.openRead.push(path)
      const file = options.files[path]
      if (!file) return Promise.resolve({ ok: false as const, code: "not-found" as const })
      if (file.refusal) return Promise.resolve({ ok: false as const, code: file.refusal })
      const readId = `read_${++nextRead}`
      const bytes = bytesOf(file)
      contents.set(readId, bytes)
      totals.set(readId, file.totalBytes ?? bytes.length)
      return Promise.resolve({ ok: true as const, readId, totalBytes: file.totalBytes ?? bytes.length })
    },
    readChunk: (readId: string, offset: number, length: number) => {
      calls.readChunk.push({ readId, offset, length })
      const compute = (): WorkspaceFileChunkResult => {
        const bytes = contents.get(readId)
        if (!bytes) return { ok: false, code: "read-failed" }
        const want = Math.min(length, FILE_VIEWER_CHUNK_BYTES)
        const slice = bytes.subarray(offset, Math.min(offset + want, bytes.length))
        return { ok: true, bytes: slice, eof: offset + slice.length >= bytes.length }
      }
      if (!options.gated) return Promise.resolve(compute())
      return new Promise<WorkspaceFileChunkResult>((resolve) => {
        pending.push(() => resolve(compute()))
      })
    },
    closeRead: (readId: string) => {
      calls.closeRead.push(readId)
      contents.delete(readId)
    },
    // 代码 / 文本文件带 `[text]`(main 按「打开文件用」交给编辑器),其余是系统默认程序。
    openExternal: (path: string, kind?: "text") => calls.openExternal.push(kind ? `${path} [${kind}]` : path),
    reveal: (path: string) => calls.reveal.push(path),
    saveCopy: (path: string) => calls.saveCopy.push(path),
  }

  const overlayIO: FileViewerOverlayIO = {
    open: (path, kind, bounds) => {
      calls.overlayOpen.push({ path, kind, bounds })
      return Promise.resolve(options.overlayOpenResult ?? { ok: true, previewId: `rp_${calls.overlayOpen.length}` })
    },
    claim: (previewId, bounds) => {
      calls.overlayClaims.push(previewId)
      return claimNativeView("railPreview", previewId, bounds)
    },
    close: (previewId) => void calls.overlayClose.push(previewId),
    status: (previewId) => {
      const load = loads.get(previewId) ?? (staged.has(previewId) ? "ready" : (options.overlayLoad ?? "ready"))
      return Promise.resolve({
        ok: true,
        previewId,
        open: true,
        blockedPaths: [],
        load,
        ...(load === "failed" ? { loadFailure: { code: -105, description: "name not resolved" } } : {}),
        ...(options.overlayOfficeOutcome && !staged.has(previewId) ? { office: options.overlayOfficeOutcome } : {}),
      })
    },
    onClosed: (cb) => {
      overlayClosedCbs.add(cb)
      return () => overlayClosedCbs.delete(cb)
    },
    onStatusChanged: (cb) => {
      overlayStatusCbs.add(cb)
      return () => overlayStatusCbs.delete(cb)
    },
    plan: (path) => {
      calls.overlayPlans.push(path)
      return Promise.resolve(options.pptxPlan ?? { engine: "native", reason: "runtime-not-ready" })
    },
    setZoom: (previewId, zoom) => {
      calls.overlayZoom.push({ previewId, zoom })
      return Promise.resolve(options.zoomResult ?? { ok: true })
    },
    openHighFidelity: (path) => {
      calls.overlayHighFidelity.push(path)
      const result = options.highFidelityResult ?? { ok: false, code: "runtime-not-ready" }
      if (result.ok) staged.add(result.previewId)
      if (!options.gateHighFidelity) return Promise.resolve(result)
      return new Promise<HighFidelityOpenResult>((resolve) => highFidelityGate.push(() => resolve(result)))
    },
  }

  const [active, setActive] = createSignal(true)
  // #1173:强模态驱动 —— 挂的是**生产的** codepuppy-ui/Dialog(权限审批/能力授权同一个组件),
  // 所以用例驱动的是真实模态源(Dialog → dialog-core.registerDialog → modal-presence),
  // 不是一个替身信号。
  const [modalOpen, setModalOpen] = createSignal(false)
  let viewer: FileViewerState | undefined
  let store: PreviewStore | undefined
  const exits: number[] = []

  // 组合形态与生产 wiring 同构:树层常驻 + 查看器覆盖层(inert 效果由 wiring 持有,这里不复制)。
  const View = () => {
    viewer = createFileViewerState(io)
    if (options.previewActions) store = createPreviewStore()
    return (
      <div data-viewer-harness>
        <button type="button" data-fake-tree-row>
          tree
        </button>
        <Show when={viewer!.current()}>
          <FileViewerView
            state={viewer!}
            overlayIO={overlayIO}
            active={active}
            onExit={() => {
              exits.push(Date.now())
              viewer!.close()
            }}
            registerActions={store?.registerViewerActions}
          />
        </Show>
        <Dialog open={modalOpen()} onClose={() => setModalOpen(false)} title="Approve tool run">
          <button type="button" data-fake-modal-approve>
            approve
          </button>
        </Dialog>
      </div>
    )
  }

  return {
    View,
    /** previewActions 时:登记了查看器动作的预览 store(页签栏「⋯」读它)。 */
    previewStore: () => store,
    calls,
    viewer: () => viewer!,
    setActive,
    setModalOpen,
    /** AC-03:切到扩展中心(生产的模式信号),原生视图必须让位。 */
    setHubOpen: setExtHubOpen,
    releaseChunk: () => pending.shift()?.(),
    pendingChunks: () => pending.length,
    emitOverlayClosed: (e: RailPreviewClosedEvent) => overlayClosedCbs.forEach((cb) => cb(e)),
    /** #1936:改某个视图的装载态,再像 main 那样推一次。 */
    setOverlayLoad: (previewId: string, load: RailPreviewLoad) => loads.set(previewId, load),
    pushStatus: (previewId: string) => overlayStatusCbs.forEach((cb) => cb({ previewId })),
    statusListeners: () => overlayStatusCbs.size,
    releaseHighFidelity: () => highFidelityGate.shift()?.(),
    exits,
  }
}
