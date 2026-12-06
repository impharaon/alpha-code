// #1936 / #1964 design §4.11、§4.12 —— 原生载体(html / pdf / Office 版式)在右栏里的唯一呈现组件。
//
// 状态由 main 推送(rail-preview-status-changed),收到再读一次 status;不轮询。
// · 装载中:骨架;装载失败:说明 + 重试;装载就绪之后才认领原生视图位置(之前原生视图保持隐藏)。
// · Office 版式报「失败」⇒ 交给调用方换画布;报「画出来了但有缺项」⇒ 一条说明 + 快速查看 / 其他应用打开。
// · PPTX 渐进:原生先显示;main 计划走 PDF 时请它转换并暂存一个隐藏、已就绪的 PDF 视图,拿到后把占位换给它
//   (main 在认领那一步换下原生预览)。转换失败就留在原生,不打扰读者。
// 这个组件拥有它打开过的每个视图:卸载、重试时全部关掉;不属于当前目标的关闭事件一律不理。
// #1926(DESIGN-v033-shell-layout-a11y §4.6):就绪的视图上方是一条缩放条(会话右栏与首页右栏共用这一条)。默认适合宽度;
// 缩放属于这一次打开的视图,换了视图回到适合宽度;main 拒绝(视图已关、宿主页未就绪)就留在原值。
import { batch, createEffect, createMemo, createSignal, onCleanup, Show, untrack } from "solid-js"
import type {
  RailPreviewBounds,
  RailPreviewClosedEvent,
  RailPreviewKind,
  RailPreviewStatus,
  RailPreviewStatusChangedEvent,
  RailPreviewZoom,
  ZoomStep,
} from "../../../shared/file-viewer"
import { ZOOM_STEPS } from "../../../shared/file-viewer"
import type { HighFidelityOpenResult, PptxPreviewPlan } from "../../../shared/office-preview"
import { Button, IconButton, InlineNotice, Skeleton } from "../../design-system"
import { t } from "../../i18n"
import { boundsOf, NativeSlot, type NativeClaimer } from "./native-slot"

export type NativeDocumentOpenResult =
  | { ok: true; previewId: string }
  | { ok: false; code: string; reason?: string }

export type NativeDocumentIO = {
  open: (bounds: RailPreviewBounds) => Promise<NativeDocumentOpenResult>
  close: (previewId: string) => void
  status: (previewId: string) => Promise<RailPreviewStatus>
  onStatusChanged: (cb: (event: RailPreviewStatusChangedEvent) => void) => () => void
  onClosed: (cb: (event: RailPreviewClosedEvent) => void) => () => void
  /** #1926:缩放这个已装载的视图;{ ok:false } ⇒ 缩放条留在原值。 */
  setZoom: (previewId: string, zoom: RailPreviewZoom) => Promise<{ ok: boolean }>
  claim?: NativeClaimer
  /** 只给 PPTX:零成本计划与转换暂存(design §4.12)。 */
  highFidelity?: {
    plan: () => Promise<PptxPreviewPlan>
    open: (bounds: RailPreviewBounds) => Promise<HighFidelityOpenResult>
  }
}

type Ready = Extract<RailPreviewStatus, { ok: true }>

const FIT: RailPreviewZoom = { kind: "fit-width" }

/** 从当前值按档位走一步;适合宽度以 100% 为基准。走不动 ⇒ undefined。 */
function stepZoom(zoom: RailPreviewZoom, direction: 1 | -1): ZoomStep | undefined {
  const base = zoom.kind === "percent" ? zoom.value : 100
  const steps = direction > 0 ? ZOOM_STEPS : [...ZOOM_STEPS].reverse()
  return steps.find((step) => (direction > 0 ? step > base : step < base))
}

/** 缩放条:适合宽度、−、当前值、+、原始大小(= 100%)。 */
function ZoomBar(props: { zoom: RailPreviewZoom; onZoom: (zoom: RailPreviewZoom) => void }) {
  const fit = () => props.zoom.kind === "fit-width"
  const actual = () => props.zoom.kind === "percent" && props.zoom.value === 100
  const zoomIn = () => stepZoom(props.zoom, 1)
  const zoomOut = () => stepZoom(props.zoom, -1)
  return (
    <div class="pv-zoom" role="toolbar" aria-label={t("codepuppy.preview.zoom.toolbar")} data-codepuppy-preview-zoom>
      <IconButton size="sm" icon="maximize" label={t("codepuppy.preview.zoom.fitWidth")} active={fit()} onClick={() => props.onZoom(FIT)} />
      <IconButton
        size="sm"
        icon="zoom-out"
        label={t("codepuppy.preview.zoom.out")}
        disabledReason={zoomOut() === undefined ? { message: t("codepuppy.preview.zoom.atMin") } : undefined}
        onClick={() => {
          const value = zoomOut()
          if (value !== undefined) props.onZoom({ kind: "percent", value })
        }}
      />
      <span class="pv-zoom-value num" data-codepuppy-preview-zoom-value>
        {props.zoom.kind === "percent" ? `${props.zoom.value}%` : t("codepuppy.preview.zoom.fitWidth")}
      </span>
      <IconButton
        size="sm"
        icon="zoom-in"
        label={t("codepuppy.preview.zoom.in")}
        disabledReason={zoomIn() === undefined ? { message: t("codepuppy.preview.zoom.atMax") } : undefined}
        onClick={() => {
          const value = zoomIn()
          if (value !== undefined) props.onZoom({ kind: "percent", value })
        }}
      />
      <Button size="sm" variant="ghost" aria-pressed={actual() ? "true" : "false"} onClick={() => props.onZoom({ kind: "percent", value: 100 })}>
        {t("codepuppy.preview.zoom.actualSize")}
      </Button>
    </div>
  )
}

export function NativeDocument(props: {
  io: NativeDocumentIO
  kind: RailPreviewKind
  label: string
  /** 打开被拒(守卫拒绝、产物复核失败)。 */
  onRefused?: (result: Extract<NativeDocumentOpenResult, { ok: false }>) => void
  /** 当前视图的进程意外退出。 */
  onCrashed?: () => void
  /** Office 版式宿主页报渲染失败(PPTX 转换在途时推迟到转换失败才报)。 */
  onOfficeFailed?: (detail: string) => void
  /** PPTX 已换到转换出的 PDF:之前的版式失败提示不再相关。 */
  onOfficeRecovered?: () => void
  /** html 载体的拦截条目数(隔离条用)。 */
  onBlocked?: (count: number) => void
  quickLook?: () => void
  openWith?: () => void
}) {
  const [slot, setSlot] = createSignal<HTMLElement>()
  const [attempt, setAttempt] = createSignal(0)
  const [current, setCurrent] = createSignal<string>()
  const [status, setStatus] = createSignal<Ready>()

  createEffect(() => {
    const element = slot()
    attempt()
    if (!element) return
    let live = true
    const owned = new Set<string>()
    let officeReported = false
    // 转换在途时,原生版式的失败先记下:转换成功就换到 PDF、这条失败不再相关;转换失败才报出去。
    let converting = false
    let deferredOfficeFailure: string | undefined

    const reportOfficeFailure = (detail: string) => {
      if (officeReported) return
      officeReported = true
      props.onOfficeFailed?.(detail)
    }
    const accept = (id: string, next: RailPreviewStatus) => {
      if (!live || !next.ok) return
      batch(() => {
        setCurrent(id)
        setStatus(next)
      })
      props.onBlocked?.(next.blockedPaths.length)
      if (next.office?.status === "failed") {
        const detail = next.office.detail || next.office.code
        if (converting) deferredOfficeFailure ??= detail
        else reportOfficeFailure(detail)
      }
    }
    const refresh = (id: string) =>
      void props.io.status(id).then((next) => {
        if (id === untrack(current)) accept(id, next)
      })

    const offStatus = props.io.onStatusChanged((event) => {
      if (live && event.previewId === untrack(current)) refresh(event.previewId)
    })
    const offClosed = props.io.onClosed((event) => {
      owned.delete(event.previewId)
      if (!live || event.previewId !== untrack(current)) return
      if (event.reason === "crashed") props.onCrashed?.()
    })

    /** 请 main 转换并暂存一个已就绪的 PDF 视图,拿到就换过去;拿不到返回 false。 */
    const adoptHighFidelity = async (hf: NonNullable<NativeDocumentIO["highFidelity"]>) => {
      const result = await hf.open(boundsOf(element))
      if (!result.ok) return false
      if (!live) {
        props.io.close(result.previewId)
        return true
      }
      owned.add(result.previewId)
      const next = await props.io.status(result.previewId)
      // 暂存视图回来时已就绪:状态与目标一起换,占位不经过「没有目标」那一刻。
      if (!live || !next.ok || next.load !== "ready") return false
      accept(result.previewId, next)
      props.onOfficeRecovered?.()
      return true
    }

    const openNative = async () => {
      const result = await props.io.open(boundsOf(element))
      if (!live) {
        if (result.ok) props.io.close(result.previewId)
        return false
      }
      if (!result.ok) {
        props.onRefused?.(result)
        return false
      }
      owned.add(result.previewId)
      setCurrent(result.previewId)
      refresh(result.previewId)
      return true
    }

    const start = async () => {
      const hf = props.kind === "office-pptx" ? props.io.highFidelity : undefined
      // PPTX 先问计划(零成本):已有缓存的 PDF 直接用它,不先开一个马上要被换掉的原生视图。
      const plan = hf ? await hf.plan().catch(() => undefined) : undefined
      if (!live) return
      if (hf && plan?.engine === "pdf" && plan.cached) {
        if ((await adoptHighFidelity(hf)) || !live) return
      }
      const pdf = hf && plan?.engine === "pdf" && !plan.cached ? hf : undefined
      if (pdf) converting = true
      if (!(await openNative())) return
      if (!pdf) return
      const adopted = await adoptHighFidelity(pdf)
      converting = false
      if (!adopted && live && deferredOfficeFailure !== undefined) reportOfficeFailure(deferredOfficeFailure)
    }
    void start()

    onCleanup(() => {
      live = false
      offStatus()
      offClosed()
      for (const id of owned) props.io.close(id)
      owned.clear()
      setCurrent(undefined)
      setStatus(undefined)
    })
  })

  const loading = () => !status() || status()!.load === "loading"
  const failed = () => status()?.load === "failed"
  // 只在目标真的变了时才重新认领:同一视图的每次推送都会写一次状态。
  const target = createMemo(() => (status()?.load === "ready" ? current() : undefined))
  const missing = () => {
    const office = status()?.office
    return office?.status === "rendered" && (office.missing?.length ?? 0) > 0
  }

  const [zoom, setZoom] = createSignal<RailPreviewZoom>(FIT)
  // 缩放属于这一次打开的视图:换了视图(重试、PPTX 换到 PDF)就回到新视图自己的适合宽度。
  createEffect(() => {
    target()
    setZoom(FIT)
  })
  let request = 0
  const requestZoom = (next: RailPreviewZoom) => {
    const id = target()
    if (!id) return
    const mine = ++request
    void props.io.setZoom(id, next).then(
      (result) => {
        if (result.ok && mine === request && id === untrack(target)) setZoom(next)
      },
      () => {},
    )
  }

  return (
    <div class="pv-native-doc" data-codepuppy-native-document={props.kind}>
      <Show when={failed()}>
        <InlineNotice
          tone="error"
          title={t("codepuppy.preview.document.loadFailed")}
          actions={
            <Button size="sm" variant="ghost" onClick={() => setAttempt((value) => value + 1)}>
              {t("codepuppy.preview.document.retry")}
            </Button>
          }
        >
          <span>{status()?.loadFailure?.description}</span>
        </InlineNotice>
      </Show>
      <Show when={missing()}>
        <InlineNotice
          tone="warning"
          title={t("codepuppy.preview.document.officeMissing")}
          actions={
            <>
              <Show when={props.quickLook}>
                <Button size="sm" variant="ghost" onClick={() => props.quickLook?.()}>
                  {t("codepuppy.preview.document.quickLook")}
                </Button>
              </Show>
              <Show when={props.openWith}>
                <Button size="sm" variant="ghost" onClick={() => props.openWith?.()}>
                  {t("codepuppy.preview.document.openWith")}
                </Button>
              </Show>
            </>
          }
        >
          <span />
        </InlineNotice>
      </Show>
      <Show when={target()}>
        <ZoomBar zoom={zoom()} onZoom={requestZoom} />
      </Show>
      <div class="pv-native-doc-stage">
        <Show when={loading()}>
          <div class="pv-native-doc-loading" role="status" aria-label={t("codepuppy.preview.document.loading")} data-codepuppy-native-loading>
            <Skeleton lines={6} />
          </div>
        </Show>
        <NativeSlot host="railPreview" targetId={target} label={props.label} claim={props.io.claim} onElement={setSlot} />
      </div>
    </div>
  )
}
