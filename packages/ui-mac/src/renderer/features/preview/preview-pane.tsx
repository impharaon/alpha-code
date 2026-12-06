// 唯一动态预览的正文(ADR-058 决定 1～3,spec 体验约定 5～6,AC-05～AC-07)。
//
// 按来源分派,每次换来源整块重建(旧原生视图先释放认领、旧对象 URL 先 revoke):
//   · 工作区文件:文本/代码/JSON/表格/Markdown/图片/PDF/网页/Office 复用现有查看器(含隔离叠放层与结构闸);
//     音视频与 SVG 在这里补:音视频读字节进播放器(可被回答里的 [mm:ss] 跳转),SVG 净化后被动解码;
//   · 运行产物:先按三元身份全量复核再打开;只在平台的纯云产物先下载、落盘后再复核;网页/PDF/Office 走右栏原生
//     预览(main 复核为 verified 才建视图),网页另可在独立隔离窗口打开;其余走产物渲染注册表;
//   · MCP 应用:按描述符重新打开(main 重新验证连接与归属),失败如实回报原因;
//   · 富块快照:用同一个富块注册表重渲染保存下来的原文,不依赖原消息仍在;
//   · 内联图片:时间线里 `data:` 地址的图片(没有文件路径),只交给被动解码的 <img>,解不出来如实说。
import { createEffect, createMemo, createResource, createSignal, Match, onCleanup, Show, Switch } from "solid-js"
import { Dynamic } from "solid-js/web"
import {
  Badge,
  Button,
  DocumentPreviewFrame,
  EmptyState,
  IconButton,
  InlineNotice,
  MediaPlayer,
  Skeleton,
  StatusIndicator,
  type IconName,
  type PreviewHistory as FrameHistory,
} from "../../design-system"
import type { McpViewReply, McpViewState } from "../../../shared/mcp-app"
import { mcpAppRailView } from "../../../shared/mcp-extension-views"
import { t } from "../../i18n"
import { recordMcpView } from "../../codepuppy-ui/mcp/mcp-app-view"
import { createFileViewerIO, createFileViewerOverlayIO } from "../../codepuppy-ui/session-rail/files/file-viewer-io"
import { createFileViewerState } from "../../codepuppy-ui/session-rail/files/file-viewer-state"
import { FileViewerView } from "../../codepuppy-ui/session-rail/files/file-viewer-view"
import { viewerPlanFor } from "../../codepuppy-ui/session-rail/files/file-viewer-core"
import { deriveCards, formatBytes } from "../../codepuppy-ui/artifact-workbench/workbench-core"
import { routeArtifact } from "../../codepuppy-ui/artifact-workbench/renderers/registry"
import { RENDERER_COMPONENTS, type PreviewContext } from "../../codepuppy-ui/artifact-workbench/renderers/renderer-views"
import type { RailPreviewKind } from "../../../shared/file-viewer"
import type { ArtifactDescriptor } from "../../../shared/cloud-artifact-descriptor"
import { RichMarkdown } from "../timeline"
import { createArtifactDelivery, windowDeliveryApi, type DeliveryPhase } from "./artifact-delivery"
import { mediaKindOf } from "./media"
import { NativeDocument, type NativeDocumentIO } from "./native-document"
import { NativeSlot } from "./native-slot"
import { objectUrlOf, readArtifactBytes, readWorkspaceBytes, sanitizeSvg, workspaceReadApi, type BytesResult } from "./preview-io"
import { sourceKey, sourceTitle, type PreviewSource } from "./preview-history"
import type { PreviewStore } from "./preview-store"
import "./preview.css"

type Source<K extends PreviewSource["kind"]> = Extract<PreviewSource, { kind: K }>

/** 右栏原生预览的载体种类(与查看器同一张判定表)。 */
export function railKindOf(name: string): RailPreviewKind | undefined {
  const plan = viewerPlanFor(name)
  if (plan.kind === "overlay") return plan.overlay
  if (plan.kind === "office") return `office-${plan.claimedSubtype}` as RailPreviewKind
  return undefined
}

const isSvg = (name: string) => /\.svg$/i.test(name)

export function PreviewPane(props: { store: PreviewStore }) {
  const current = props.store.current
  const key = createMemo(() => {
    const source = current()
    return source ? sourceKey(source) : undefined
  })
  const history = (): FrameHistory => ({
    canBack: props.store.canBack(),
    canForward: props.store.canForward(),
    onBack: props.store.back,
    onForward: props.store.forward,
  })
  return (
    <div class="pv-pane" data-preview-source={current()?.kind}>
      <Show when={key()} keyed fallback={<EmptyState icon="eye" title="选择一个文件或产出来预览" />}>
        {(_key) => {
          const source = current()!
          switch (source.kind) {
            case "WorkspaceFile":
              return <WorkspaceFilePreview source={source} store={props.store} history={history()} />
            case "RunArtifact":
              return <RunArtifactPreview source={source} store={props.store} history={history()} />
            case "McpAppDescriptor":
              return <McpAppPreview source={source} history={history()} />
            case "RichBlockSnapshot":
              return <RichSnapshotPreview source={source} store={props.store} history={history()} />
            case "InlineMedia":
              return <InlineMediaPreview source={source} history={history()} />
          }
        }}
      </Show>
    </div>
  )
}

// ───────────────────────────── 工作区文件 ─────────────────────────────

function WorkspaceFilePreview(props: { source: Source<"WorkspaceFile">; store: PreviewStore; history: FrameHistory }) {
  const name = sourceTitle(props.source)
  const media = mediaKindOf(name)
  if (media || isSvg(name)) {
    const directory = props.source.workspace.directory
    const actions = {
      onSaveCopy: () => void window.api.workspaceFile.saveCopy(directory, props.source.relPath),
      onOpenExternal: () => void window.api.workspaceFile.openExternal(directory, props.source.relPath),
    }
    const load = () => readWorkspaceBytes(workspaceReadApi(), directory, props.source.relPath)
    return (
      <DocumentPreviewFrame title={name} icon={media ? (media.kind === "audio" ? "volume" : "video") : "image"} history={props.history} {...actions}>
        <BytesView load={load} name={name} store={props.store} />
      </DocumentPreviewFrame>
    )
  }
  const viewer = createFileViewerState(createFileViewerIO(props.source.workspace.directory))
  viewer.open(props.source.relPath)
  onCleanup(() => viewer.dispose())
  return (
    <div class="pv-file">
      <HistoryNav history={props.history} />
      <FileViewerView state={viewer} overlayIO={createFileViewerOverlayIO(props.source.workspace.directory)} active={() => true} onExit={() => props.store.closePreview()} />
    </div>
  )
}

function HistoryNav(props: { history: FrameHistory }) {
  return (
    <div class="pv-history" role="toolbar" aria-label="预览历史">
      <IconButton icon="chevron-left" label="上一个预览" size="sm" disabled={!props.history.canBack} onClick={() => props.history.onBack()} />
      <IconButton icon="chevron-right" label="下一个预览" size="sm" disabled={!props.history.canForward} onClick={() => props.history.onForward()} />
    </div>
  )
}

/** 音视频与 SVG:读字节 → 播放器 / 净化后的图片。对象 URL 在卸载时释放。 */
function BytesView(props: { load: () => Promise<BytesResult>; name: string; store: PreviewStore }) {
  const [tick, setTick] = createSignal(0)
  const [bytes] = createResource(tick, () => props.load())
  const media = mediaKindOf(props.name)
  const url = createMemo<string | undefined>((previous) => {
    if (previous) URL.revokeObjectURL(previous)
    const result = bytes()
    if (!result?.ok) return undefined
    if (media) return objectUrlOf(result.bytes, media.mime)
    return objectUrlOf(new TextEncoder().encode(sanitizeSvg(new TextDecoder().decode(result.bytes))), "image/svg+xml")
  })
  onCleanup(() => {
    const last = url()
    if (last) URL.revokeObjectURL(last)
  })
  return (
    <Switch>
      <Match when={bytes.loading}>
        <Skeleton lines={4} />
      </Match>
      <Match when={bytes() && !bytes()!.ok && (bytes() as { reason: string })}>
        {(failure) => (
          <InlineNotice tone="error" title="无法打开" actions={<Button size="sm" variant="secondary" onClick={() => setTick((n) => n + 1)}>重试</Button>}>
            <span>{failure().reason}</span>
          </InlineNotice>
        )}
      </Match>
      <Match when={url()}>
        {(src) =>
          media ? (
            <MediaPlayer src={src()} kind={media.kind} title={props.name} controller={(controller) => onCleanup(props.store.media.attach(controller))} />
          ) : (
            <img class="pv-image" src={src()} alt={props.name} />
          )
        }
      </Match>
    </Switch>
  )
}

// ───────────────────────────── 运行产物 ─────────────────────────────

type ArtifactInfo =
  | { where: "disk"; verification: "verified" | "unverified"; name: string; context: PreviewContext }
  /** `descriptor`:本地清单里「未落盘」的那条描述符;重下优先用它(`#1967`)。 */
  | { where: "cloud"; name: string; size?: number; descriptor?: ArtifactDescriptor }
  | { where: "failed"; reason: string; name: string }

async function resolveArtifact(source: Source<"RunArtifact">): Promise<ArtifactInfo> {
  const { directory } = source.workspace
  const fallbackName = source.cloudMeta?.name ?? source.artifactId
  const inspected = await window.api.runArtifacts.inspect(directory, source.runId, source.artifactId)
  if (!inspected.ok) {
    // 本地清单里没有:纯云产物先下载;没有云元数据就是真找不到。
    if (source.cloudMeta) return { where: "cloud", name: fallbackName, size: source.cloudMeta.size }
    return { where: "failed", reason: inspected.reason, name: fallbackName }
  }
  if (inspected.entry.local.state === "missing")
    return { where: "cloud", name: inspected.entry.descriptor.name, size: inspected.entry.descriptor.size, descriptor: inspected.entry.descriptor }
  const verified = await window.api.runArtifacts.verify(directory, source.runId, source.artifactId)
  if (!verified.ok) return { where: "failed", reason: verified.reason, name: inspected.entry.descriptor.name }
  const entry = verified.entry
  if (entry.local.state !== "verified" && entry.local.state !== "unverified")
    return { where: "failed", reason: entry.local.state === "mismatch" ? "文件内容与记录的校验值不一致" : "文件不在磁盘上", name: entry.descriptor.name }
  const card = deriveCards({ entries: [entry], legacyFiles: [] })[0]!
  const decision = routeArtifact({ name: card.name, claimedMime: card.claimedMime, detectedMime: card.detectedMime })
  return {
    where: "disk",
    verification: entry.local.state,
    name: entry.descriptor.name,
    context: { directory, runId: source.runId, readRef: { artifactId: source.artifactId }, name: card.name, decision, card, officeStructure: null },
  }
}

function RunArtifactPreview(props: { source: Source<"RunArtifact">; store: PreviewStore; history: FrameHistory }) {
  const identity = { directory: props.source.workspace.directory, runId: props.source.runId, artifactId: props.source.artifactId }
  const [tick, setTick] = createSignal(0)
  const [info] = createResource(tick, () => resolveArtifact(props.source))
  const [notice, setNotice] = createSignal<string>()
  const name = () => info()?.name ?? sourceTitle(props.source)
  const onDisk = () => info()?.where === "disk"
  const actions = () =>
    onDisk()
      ? {
          onQuickLook: () =>
            void window.api.runArtifacts.quickLook(identity).then((result) => {
              if (!result.ok) setNotice(`快速查看不可用:${result.reason}`)
            }),
          onSaveCopy: () =>
            void window.api.runArtifacts.saveCopy(identity.directory, identity.runId, identity.artifactId).then((result) => {
              if (!result.ok) setNotice(result.code === "verify-failed" ? "保存前复核未通过,没有保存" : "保存失败")
              else if (!result.canceled) setNotice(`已保存到「${result.folder}」:${result.name}`)
            }),
          onOpenExternal: () =>
            void window.api.runArtifacts.openExternal(identity.directory, identity.runId, identity.artifactId).then((result) => {
              if (!result.ok) setNotice("无法用其他应用打开")
            }),
        }
      : {}
  const status = () => {
    const current = info()
    if (current?.where === "disk")
      return current.verification === "verified" ? <StatusIndicator status="success" label="已校验" variant="pill" /> : <StatusIndicator status="warning" label="未校验" variant="pill" />
    if (current?.where === "failed") return <StatusIndicator status="error" label="校验未通过" variant="pill" />
    if (current?.where === "cloud") return <Badge tone="info">在云端</Badge>
    return undefined
  }
  return (
    <DocumentPreviewFrame title={name()} icon={iconOf(name())} history={props.history} status={status()} isolated={info()?.where === "disk" && railKindOf(name()) === "html"} {...actions()}>
      <Show when={notice()}>
        {(text) => (
          <InlineNotice tone="info" actions={<IconButton icon="x" label="关闭提示" size="xs" onClick={() => setNotice(undefined)} />}>
            <span>{text()}</span>
          </InlineNotice>
        )}
      </Show>
      <Switch>
        <Match when={info.loading}>
          <Skeleton lines={4} />
        </Match>
        <Match when={info()?.where === "failed" && (info() as Extract<ArtifactInfo, { where: "failed" }>)}>
          {(failed) => (
            <InlineNotice tone="error" title="无法打开这个产出" actions={<Button size="sm" variant="secondary" onClick={() => setTick((n) => n + 1)}>重试</Button>}>
              <span>{failed().reason}</span>
            </InlineNotice>
          )}
        </Match>
        <Match when={info()?.where === "cloud" && (info() as Extract<ArtifactInfo, { where: "cloud" }>)}>
          {(cloud) => <CloudArtifactDelivery source={props.source} size={cloud().size} descriptor={cloud().descriptor} onReady={() => setTick((n) => n + 1)} />}
        </Match>
        <Match when={info()?.where === "disk" && (info() as Extract<ArtifactInfo, { where: "disk" }>)}>
          {(disk) => <DiskArtifactBody source={props.source} info={disk()} store={props.store} />}
        </Match>
      </Switch>
    </DocumentPreviewFrame>
  )
}

function DiskArtifactBody(props: { source: Source<"RunArtifact">; info: Extract<ArtifactInfo, { where: "disk" }>; store: PreviewStore }) {
  const { directory } = props.source.workspace
  const name = props.info.name
  const rail = railKindOf(name)
  if (mediaKindOf(name) || isSvg(name))
    return <BytesView load={() => readArtifactBytes(directory, props.source.runId, props.source.artifactId)} name={name} store={props.store} />
  if (rail) return <ArtifactRailPreview source={props.source} kind={rail} />
  const View = RENDERER_COMPONENTS[props.info.context.decision.rendererId]
  return (
    <div class="pv-artifact-body">
      <Dynamic component={View} ctx={props.info.context} />
    </div>
  )
}

/** 网页 / PDF / Office:main 复核为 verified 才建原生视图;网页另可在独立隔离窗口打开。 */
function ArtifactRailPreview(props: { source: Source<"RunArtifact">; kind: RailPreviewKind }) {
  const { directory } = props.source.workspace
  const identity = { directory, runId: props.source.runId, artifactId: props.source.artifactId }
  const target = { kind: "artifact" as const, ...identity }
  const [failure, setFailure] = createSignal<string>()
  const [officeFailure, setOfficeFailure] = createSignal<string>()
  const io: NativeDocumentIO = {
    open: (bounds) => window.api.railPreview.openArtifact(directory, identity.runId, identity.artifactId, props.kind, bounds),
    close: (id) => void window.api.railPreview.close(id),
    status: (id) => window.api.railPreview.status(id),
    onStatusChanged: (cb) => window.api.railPreview.onStatusChanged(cb),
    onClosed: (cb) => window.api.railPreview.onClosed(cb),
    setZoom: (id, zoom) => window.api.railPreview.setZoom(id, zoom),
    highFidelity: {
      plan: () => window.api.railPreview.plan(target),
      open: (bounds) => window.api.railPreview.openHighFidelity(target, bounds),
    },
  }
  return (
    <div class="pv-rail">
      <Show when={failure()}>
        {(text) => (
          <InlineNotice tone="error" title="无法在预览中打开">
            <span>{text()}</span>
          </InlineNotice>
        )}
      </Show>
      <Show when={officeFailure()}>
        {(text) => (
          <InlineNotice tone="warning" title="版式渲染失败,可用快速查看或其他应用打开">
            <span>{text()}</span>
          </InlineNotice>
        )}
      </Show>
      <Show when={props.kind === "html"}>
        <div class="pv-rail-bar">
          <Button size="sm" variant="ghost" icon="external" onClick={() => void window.api.htmlPreview.open(directory, props.source.runId, props.source.artifactId)}>
            在独立窗口打开
          </Button>
        </div>
      </Show>
      <Show when={!failure()}>
        <NativeDocument
          io={io}
          kind={props.kind}
          label="文件预览"
          onRefused={(result) => setFailure(result.reason ?? `无法在预览中打开(${result.code})`)}
          onCrashed={() => setFailure("预览进程意外退出")}
          onOfficeFailed={setOfficeFailure}
          onOfficeRecovered={() => setOfficeFailure(undefined)}
          quickLook={() => void window.api.runArtifacts.quickLook(identity)}
          openWith={() => void window.api.runArtifacts.openExternal(identity.directory, identity.runId, identity.artifactId)}
        />
      </Show>
    </div>
  )
}

function CloudArtifactDelivery(props: { source: Source<"RunArtifact">; size?: number; descriptor?: ArtifactDescriptor; onReady: () => void }) {
  const meta = props.descriptor ?? props.source.cloudMeta ?? { id: props.source.artifactId }
  const delivery = createArtifactDelivery(windowDeliveryApi(), { directory: props.source.workspace.directory, runId: props.source.runId, artifact: meta })
  const [phase, setPhase] = createSignal<DeliveryPhase>(delivery.phase())
  onCleanup(delivery.subscribe(setPhase))
  onCleanup(() => delivery.dispose())
  createEffect(() => {
    if (phase().status === "ready") props.onReady()
  })
  return <DeliveryCard phase={phase()} size={props.size} onStart={() => void delivery.start()} onCancel={() => void delivery.cancel()} />
}

/** 纯云产物的下载卡:进度、取消、失败原因与重试。校验未通过不会显示成已通过。 */
export function DeliveryCard(props: { phase: DeliveryPhase; size?: number; onStart: () => void; onCancel: () => void }) {
  const size = () => (props.size !== undefined ? formatBytes(props.size) : undefined)
  return (
    <div class="pv-delivery" data-delivery={props.phase.status}>
      <Switch>
        <Match when={props.phase.status === "idle" || props.phase.status === "cancelled"}>
          <EmptyState
            icon="cloud"
            title={props.phase.status === "cancelled" ? "已取消下载" : "这个文件还在云端"}
            description={size() ? <span class="num">{size()}</span> : undefined}
            actions={
              <Button variant="primary" size="sm" icon="download" onClick={() => props.onStart()}>
                下载并打开
              </Button>
            }
          />
        </Match>
        <Match when={props.phase.status === "downloading" && (props.phase as Extract<DeliveryPhase, { status: "downloading" }>)}>
          {(downloading) => (
            <div class="pv-progress" role="status" aria-live="polite">
              <StatusIndicator status="running" label="正在下载" />
              <span class="num">
                {formatBytes(downloading().bytes)}
                {downloading().total !== undefined ? ` / ${formatBytes(downloading().total!)}` : ""}
              </span>
              {/* 进度条的 value 只收有限数:还没有百分比时不给 value,进度条是不定态(给 undefined 会抛错,下载起不来,#1969)。 */}
              <Show when={Number.isFinite(downloading().percent)} fallback={<progress class="pv-progress-bar" max={100} aria-label="下载进度" />}>
                <progress class="pv-progress-bar" max={100} value={downloading().percent!} aria-label="下载进度" />
              </Show>
              <Button variant="ghost" size="sm" onClick={() => props.onCancel()}>
                取消
              </Button>
            </div>
          )}
        </Match>
        <Match when={props.phase.status === "verifying"}>
          <div class="pv-progress" role="status">
            <StatusIndicator status="running" label="正在校验" />
          </div>
        </Match>
        <Match when={props.phase.status === "failed" && (props.phase as Extract<DeliveryPhase, { status: "failed" }>)}>
          {(failed) => (
            <InlineNotice
              tone="error"
              title={failed().stage === "verify" ? "校验未通过" : "下载失败"}
              actions={
                <Button size="sm" variant="secondary" icon="refresh" onClick={() => props.onStart()}>
                  重试
                </Button>
              }
            >
              <span>{failed().message}</span>
            </InlineNotice>
          )}
        </Match>
        <Match when={props.phase.status === "ready"}>
          <StatusIndicator status={(props.phase as { verification: string }).verification === "verified" ? "success" : "warning"} label={(props.phase as { verification: string }).verification === "verified" ? "已下载并校验" : "已下载,未校验"} />
        </Match>
      </Switch>
    </div>
  )
}

// ───────────────────────────── MCP 应用 ─────────────────────────────

const MCP_FAILURE: Record<Extract<McpViewReply, { ok: false }>["reason"], string> = {
  "invalid-resource": "这个应用的资源无效",
  "connection-closed": "连接器已断开,重新连接后再打开",
  "view-closed": "这个应用视图已关闭",
  denied: "没有权限打开这个应用",
}

function McpAppPreview(props: { source: Source<"McpAppDescriptor">; history: FrameHistory }) {
  const [reply] = createResource(() =>
    window.api.mcpView.act({ action: "open", owner: props.source.owner, resourceUri: props.source.resourceUri, tool: props.source.tool }),
  )
  const viewId = () => {
    const current = reply()
    return current?.ok ? current.viewId : undefined
  }
  // 卡片后续的工具数据(运行中打开、随后完成)按调用 id 送到这个视图。
  createEffect(() => recordMcpView(props.source.owner.toolCallID, viewId()))
  // 视图拦下了外链或请求:在预览框里告知(不回显被拦的地址),可「知道了」或关闭视图。
  const [state, setState] = createSignal<McpViewState>()
  onCleanup(window.api.mcpView.subscribe((next) => next.viewId === viewId() && setState(next)))
  const notice = () => {
    const current = state() ?? (reply()?.ok ? (reply() as Extract<McpViewReply, { ok: true }>).view : undefined)
    return current ? mcpAppRailView(current, t).notice : undefined
  }
  onCleanup(() => {
    const id = viewId()
    if (!id) return
    recordMcpView(props.source.owner.toolCallID, undefined)
    void window.api.mcpView.act({ action: "close", viewId: id })
  })
  return (
    <DocumentPreviewFrame title={reply()?.ok ? (reply() as Extract<McpViewReply, { ok: true }>).view.title : sourceTitle(props.source)} icon="plug" history={props.history} isolated>
      <Switch>
        <Match when={reply.loading}>
          <Skeleton lines={4} />
        </Match>
        <Match when={reply() && !reply()!.ok && (reply() as Extract<McpViewReply, { ok: false }>)}>
          {(failed) => (
            <InlineNotice tone="error" title="无法打开应用">
              <span>{MCP_FAILURE[failed().reason]}</span>
            </InlineNotice>
          )}
        </Match>
        <Match when={viewId()}>
          <Show when={notice()}>
            {(current) => (
              <InlineNotice
                tone="warning"
                actions={current().actions.map((item) => (
                  <Button size="xs" variant="secondary" onClick={() => void window.api.mcpView.act({ action: item.action, viewId: viewId()! })}>
                    {item.label}
                  </Button>
                ))}
              >
                <span>{current().text}</span>
              </InlineNotice>
            )}
          </Show>
          <NativeSlot host="mcpView" targetId={viewId} label="连接器应用" />
        </Match>
      </Switch>
    </DocumentPreviewFrame>
  )
}

// ───────────────────────────── 富块快照 ─────────────────────────────

function RichSnapshotPreview(props: { source: Source<"RichBlockSnapshot">; store: PreviewStore; history: FrameHistory }) {
  return (
    <DocumentPreviewFrame title={sourceTitle(props.source)} icon="chart" history={props.history}>
      <div class="pv-rich">
        <RichMarkdown
          text={props.source.markdown}
          links={{ directory: props.source.workspace.directory, onOpenWorkspaceFile: (relPath) => props.store.open({ kind: "WorkspaceFile", workspace: props.source.workspace, relPath }) }}
        />
      </div>
    </DocumentPreviewFrame>
  )
}

// ───────────────────────────── 内联图片 ─────────────────────────────

function InlineMediaPreview(props: { source: Source<"InlineMedia">; history: FrameHistory }) {
  const [broken, setBroken] = createSignal(false)
  const image = props.source.mime.startsWith("image/") && props.source.url.startsWith("data:image/")
  return (
    <DocumentPreviewFrame title={sourceTitle(props.source)} icon="image" history={props.history}>
      <Show
        when={image && !broken()}
        fallback={
          <InlineNotice tone="error" title="无法显示这张图片">
            <span>{props.source.mime}</span>
          </InlineNotice>
        }
      >
        <img class="pv-image" src={props.source.url} alt={sourceTitle(props.source)} data-preview-inline={props.source.partID} onError={() => setBroken(true)} />
      </Show>
    </DocumentPreviewFrame>
  )
}

function iconOf(name: string): IconName {
  const media = mediaKindOf(name)
  if (media) return media.kind === "audio" ? "volume" : "video"
  if (/\.(png|jpe?g|gif|webp|svg)$/i.test(name)) return "image"
  if (/\.(pdf|docx?)$/i.test(name)) return "file-text"
  if (/\.xlsx?$/i.test(name)) return "file-sheet"
  if (/\.pptx?$/i.test(name)) return "presentation"
  if (/\.(csv|tsv|json)$/i.test(name)) return "table"
  if (/\.(md|txt)$/i.test(name)) return "file-text"
  return "file-code"
}

