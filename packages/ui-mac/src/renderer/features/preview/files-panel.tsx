// 文件页签(spec 体验约定 5,「文件与产物能力保留映射」,AC-05/AC-06):「全部 | 本次产出」两个视图共用一个列表位。
//
// 全部 = 工作区文件,逐层浏览;本次产出 = 运行产物,范围可在「本次对话 / 项目全部」之间切换(跨任务浏览),
// 顶部是项目级产物用量。点任一项都在唯一预览位置打开。产物的归属按记录的发起会话向上解析(不依赖已加载的会话列表),
// 平台上还没落盘的产物也列出来,点开后在预览里下载并复核。
import { createMemo, createResource, createSignal, For, onCleanup, Show, untrack } from "solid-js"
import {
  Breadcrumb,
  Button,
  DirectoryRow,
  EmptyState,
  Icon,
  InlineNotice,
  QuotaMeter,
  SegmentedControl,
  Select,
  Skeleton,
  StatusIndicator,
  Tree,
  type Crumb,
  type Status,
} from "../../design-system"
import type { FileNode } from "../../../shared/engine-types"
import { onWorkspaceFileSaved } from "../../services/session-inspector"
import { reviewPathOf } from "../../services/workspace-path"
import { formatBytes, sortRunUsages, type ArtifactCardState } from "../../codepuppy-ui/artifact-workbench/workbench-core"
import { createRunOwnership, runMomentOf } from "../../codepuppy-ui/session-rail/artifacts/artifacts-core"
import { readLocalArtifacts, type SessionMessageWithParts } from "../../codepuppy-ui/session-rail/artifacts/local-artifacts"
import type { PreviewSource, WorkspaceIdentity } from "./preview-history"
import { artifactSource, deliveriesEmpty, loadRun, openable, readLocalDeliveries, runDeliveries, type CloudListState, type RunGroup, type TurnDeliveries } from "./turn-deliveries"

export type FilesFilter = "all" | "produced"
export type ArtifactScope = "session" | "project"

/** 执行反馈 AC-08:文件页签的视图选择。由高于页签内容的右栏按会话持有,页签卸载重挂、右栏开合、切回会话都恢复。 */
export type FilesView = { filter: FilesFilter; relativeDirectory: string; artifactScope: ArtifactScope }
export type FilesViewState = { get: () => FilesView; set: (patch: Partial<FilesView>) => void }

export function createFilesViewState(initial: Partial<FilesView> = {}): FilesViewState {
  const [view, setView] = createSignal<FilesView>({ filter: "all", relativeDirectory: "", artifactScope: "session", ...initial })
  return { get: view, set: (patch) => setView((current) => ({ ...current, ...patch })) }
}

/** 按会话身份键持有的文件页签视图选择;同一个键始终拿到同一份。 */
export type FilesViewStore = { of: (key: string) => FilesViewState }

export function createFilesViewStore(): FilesViewStore {
  const views = new Map<string, FilesViewState>()
  return {
    of(key) {
      let view = views.get(key)
      if (!view) views.set(key, (view = createFilesViewState()))
      return view
    },
  }
}

/**
 * 会话页那一份,窗口唯一(ADR-056 决定 4 的会话级状态,与 sessionDraftStash 同级)。执行反馈 AC-08:会话页随路由换代 ——
 * 「新建对话」会把整棵会话页卸下,选择若放在会话页里就跟着丢;按会话身份持有在这里,高于会话 / 新建对话路由分支。
 */
export const sessionFilesViews = createFilesViewStore()

export type FilesPanelProps = {
  workspace: WorkspaceIdentity
  sessionID: string
  /** 列出工作区里某个子目录(相对路径,"" = 根)。生产 = 引擎客户端 `file.list`。 */
  listDir: (sub: string) => Promise<FileNode[]>
  /** 会话的父会话(产物归属向上解析);缺席 = 只认本会话自己发起的。 */
  parentOf?: (sessionID: string) => Promise<string | null | undefined>
  onOpen: (source: PreviewSource) => void
  initialFilter?: FilesFilter
  /** 视图选择的持有者;缺席 = 本页签自己持有(卸载即回到默认)。 */
  view?: FilesViewState
  /** 「本次对话」里本机写成的交付件(§4.10);缺席 = 只列运行产物。 */
  local?: LocalWritesSource
  /**
   * 工作区文件变动(引擎给的原样路径,绝对或相对;返回退订)。生产 = 同步通道的 `file.watcher.updated`(`#1938`);
   * 缺席 = 只随会话导出回执刷新。
   */
  changes?: (listener: (path: string) => void) => () => void
}

/** 本机写成的读取来源:整条会话从引擎读(全量);同步 store 的写成修订串只做重读触发,不当数据源。 */
export type LocalWritesSource = {
  messagesOf: (sessionID: string) => Promise<readonly SessionMessageWithParts[]>
  revision: () => string
}

/** 交付卡状态 → 显示状态(「本次产出」与云作业结果同一张表)。 */
export const CARD_STATUS: Record<ArtifactCardState, { status: Status; label: string }> = {
  verified: { status: "success", label: "已校验" },
  unverified: { status: "warning", label: "未校验" },
  mismatch: { status: "error", label: "校验未通过" },
  missing: { status: "warning", label: "未落盘" },
  legacy: { status: "idle", label: "未登记" },
  "cloud-only": { status: "pending", label: "在云端" },
}

export function FilesPanel(props: FilesPanelProps) {
  const view = props.view ?? createFilesViewState({ filter: props.initialFilter ?? "all" })
  const filter = () => view.get().filter
  const setFilter = (next: FilesFilter) => view.set({ filter: next })
  return (
    <div class="pv-files" data-files-filter={filter()}>
      <div class="pv-files-head">
        <SegmentedControl
          label="显示哪些文件"
          size="sm"
          value={filter()}
          onChange={setFilter}
          items={[
            { value: "all", label: "全部" },
            { value: "produced", label: "本次产出" },
          ]}
        />
      </div>
      <Show when={filter() === "all"} fallback={<ProducedFiles {...props} view={view} />}>
        <WorkspaceFiles {...props} view={view} />
      </Show>
    </div>
  )
}

function WorkspaceFiles(props: FilesPanelProps & { view: FilesViewState }) {
  const path = () => props.view.get().relativeDirectory
  const setPath = (relativeDirectory: string) => props.view.set({ relativeDirectory })
  // 同一路径、同一名字与类型的条目沿用上一次的对象:刷新后已有的行不重建(焦点与选中跟着行走)。
  let known = new Map<string, FileNode>()
  const [nodes, { refetch }] = createResource(
    path,
    async (sub) => {
      try {
        const next = new Map<string, FileNode>()
        const listed = sortNodes(await props.listDir(sub)).map((node) => {
          const key = `${node.type}\u0000${relativeOf(props.workspace.directory, node)}\u0000${node.name}`
          const kept = known.get(key) ?? node
          next.set(key, kept)
          return kept
        })
        known = next
        return { path: sub, ok: true as const, nodes: listed }
      } catch (error) {
        // 原始异常只进日志;用户看到的是一句话 + 「重试」(U10)。
        console.warn("[files] list directory failed", sub, error)
        return { path: sub, ok: false as const }
      }
    },
  )
  // `#1938` 刷新:文件变动或导出回执落在当前目录之下时,只重读当前目录;同一帧里的多次合成一次。
  // 已经列出过当前目录(结果里记着列的是哪一层)就在重读期间原样留着,不出骨架;首次列与换目录才出骨架。
  const showsCurrent = () => !nodes.loading || nodes.latest?.path === path()
  const refresh = perFrame(() => void refetch())
  const touch = (changed: string | undefined) => {
    if (changed === undefined) return
    const current = untrack(path)
    if (current && changed !== current && !changed.startsWith(`${current}/`)) return
    refresh()
  }
  if (props.changes) onCleanup(props.changes((raw) => touch(reviewPathOf(raw, props.workspace.directory))))
  onCleanup(onWorkspaceFileSaved((saved) => saved.directory === props.workspace.directory && touch(saved.relPath)))
  const crumbs = createMemo((): Crumb[] => {
    const parts = path() ? path().split("/") : []
    const root: Crumb = { label: props.workspace.directory.split("/").pop() || props.workspace.directory, onSelect: parts.length ? () => setPath("") : undefined }
    return [root, ...parts.map((part, index) => ({ label: part, onSelect: index < parts.length - 1 ? () => setPath(parts.slice(0, index + 1).join("/")) : undefined }))]
  })
  return (
    <>
      <Breadcrumb items={crumbs()} />
      <Show when={showsCurrent()} fallback={<Skeleton lines={5} />}>
        <Show
          when={nodes.latest?.ok && (nodes.latest as { ok: true; nodes: FileNode[] })}
          fallback={
            <InlineNotice
              tone="error"
              actions={
                <Button size="sm" loading={nodes.loading} onClick={() => void refetch()}>
                  重试
                </Button>
              }
            >
              <span>没能读取这个目录。</span>
            </InlineNotice>
          }
        >
          {(listed) => (
            <Show when={listed().nodes.length > 0} fallback={<EmptyState icon="folder" title="这个目录是空的" />}>
              {/* #1994 design §4.7:当前目录平铺成 32px 树行,↑ / ↓ 在行间移动焦点;目录点进去,文件在预览位置打开。
                  引擎的目录列表不带字节数(FileSystemEntry 只有路径与类型),所以没有字节列 —— 不伪造。 */}
              <Tree
                class="ui-filelist"
                label="工作区文件"
                nodes={listed().nodes.map((node) => ({ id: relativeOf(props.workspace.directory, node), label: node.name, icon: node.type === "directory" ? "folder" : "file" }))}
                onSelect={(relPath) => {
                  const node = listed().nodes.find((entry) => relativeOf(props.workspace.directory, entry) === relPath)
                  if (!node) return
                  if (node.type === "directory") setPath(relPath)
                  else props.onOpen({ kind: "WorkspaceFile", workspace: props.workspace, relPath })
                }}
              />
            </Show>
          )}
        </Show>
      </Show>
    </>
  )
}

/** 一次任务的标题:按它最后写产物的时间(「今天 15:02 的任务」);时间缺失 ⇒「一次任务」,不显示内部编号。 */
export function runTitle(updatedAt: string | null | undefined, now = new Date()): string {
  const moment = runMomentOf(updatedAt, now)
  if (!moment) return "一次任务"
  const day =
    moment.kind === "today"
      ? "今天"
      : moment.kind === "yesterday"
        ? "昨天"
        : moment.kind === "date"
          ? `${moment.month} 月 ${moment.day} 日`
          : `${moment.year} 年 ${moment.month} 月 ${moment.day} 日`
  return `${day} ${moment.time} 的任务`
}

/** 同一帧里的多次请求合成一次(随组件释放取消)。 */
function perFrame(run: () => void) {
  let frame: number | undefined
  onCleanup(() => frame !== undefined && cancelAnimationFrame(frame))
  return () => {
    if (frame !== undefined) return
    frame = requestAnimationFrame(() => {
      frame = undefined
      run()
    })
  }
}

/** 目录在前、各自按名字排序;忽略的条目(引擎标记的 ignored)不列。 */
export function sortNodes(nodes: readonly FileNode[]): FileNode[] {
  return nodes
    .filter((node) => !node.ignored)
    .slice()
    .sort((a, b) => (a.type === b.type ? a.name.localeCompare(b.name) : a.type === "directory" ? -1 : 1))
}

/** 引擎给的 path 可能是绝对的、也可能相对项目;一律换成项目内相对路径。 */
export function relativeOf(directory: string, node: FileNode): string {
  const base = directory.endsWith("/") ? directory : `${directory}/`
  const candidate = node.absolute || node.path
  return candidate.startsWith(base) ? candidate.slice(base.length) : node.path.replace(/^\/+/, "")
}

function ProducedFiles(props: FilesPanelProps & { view: FilesViewState }) {
  const scope = () => props.view.get().artifactScope
  const setScope = (artifactScope: ArtifactScope) => props.view.set({ artifactScope })
  const ownerOf = createRunOwnership(props.sessionID, props.parentOf ?? (async () => null))
  // 读不到产出记录时,原因只进日志;用户看到的是一句话 + 「重试」(同文件页签读不出目录)。
  const [usage, { refetch: refetchUsage }] = createResource(async () => {
    try {
      const result = await window.api.runArtifacts.projectUsage(props.workspace.directory)
      if (result.ok) return { ok: true as const, usage: result.usage }
      console.warn("[files] project artifact usage failed", result.reason)
    } catch (error) {
      console.warn("[files] project artifact usage failed", error)
    }
    return { ok: false as const }
  })
  const projectUsage = createMemo(() => {
    const current = usage()
    return current?.ok ? current.usage : undefined
  })
  const [groups, { mutate }] = createResource(
    () => {
      const current = usage()
      return current?.ok ? ([current.usage, scope()] as const) : undefined
    },
    async ([projectUsage, currentScope]): Promise<RunGroup[]> => {
      const runs = sortRunUsages(projectUsage.runs)
      const owned = await Promise.all(runs.map(async (run) => (currentScope === "project" || (await ownerOf(run.sessionID ?? null)) === "this" ? run : undefined)))
      return Promise.all(
        owned.filter((run) => run !== undefined).map(async (run) => ({ ...(await loadRun(props.workspace.directory, run.runId)), updatedAt: run.updatedAt })),
      )
    },
  )
  // 本次对话里本机写成的交付件(§4.10):只在「本次对话」范围读;同步 store 的写成修订串变了才重读全量 ——
  // 键是按值比较的字符串,store 的其他抖动不重读、不闪。「项目全部」不扫会话(成本不可控),只列运行产物。
  const sessionScope = () => scope() === "session"
  const localKey = createMemo(() => (props.local && props.sessionID && sessionScope() ? props.local.revision() : undefined))
  const [local, { refetch: recheckLocal }] = createResource(localKey, () => {
    const source = untrack(() => props.local)!
    return readLocalDeliveries(
      () => readLocalArtifacts(props.workspace.directory, props.sessionID, source.messagesOf),
      // async:通道没装上时当场抛的错也落进摘要读不出那一支(条目照列、算未检查)。
      async (paths) => window.api.workspaceFile.digest(props.workspace.directory, paths),
    )
  })
  // 列着的文件在外面被改了、删了:同一帧合成一次重新核对,「已检查」随之作废。
  const recheck = perFrame(() => void recheckLocal())
  const listedLocal = () => {
    const current = local.latest
    return current?.status === "ok" ? current.entries.flatMap((entry) => (entry.origin === "local-write" ? [entry.path] : [])) : []
  }
  if (props.changes)
    onCleanup(
      props.changes((raw) => {
        const changed = reviewPathOf(raw, props.workspace.directory)
        if (changed !== undefined && untrack(sessionScope) && untrack(listedLocal).includes(changed)) recheck()
      }),
    )
  // 云清单取不到时的重试:只重读这一个任务,其余组不动。
  const retryRun = (runId: string) =>
    void loadRun(props.workspace.directory, runId).then((next) =>
      mutate((previous) => previous?.map((group) => (group.runId === runId ? { ...next, updatedAt: group.updatedAt } : group))),
    )
  // 「项目全部」不带本次对话的本机写成(不读换范围之前留下的那一份);重读期间沿用上一份,清单不闪。
  const deliveries = createMemo((): TurnDeliveries | undefined => {
    const session = sessionScope()
    if (!usage()?.ok || groups.loading || (session && local.loading && local.latest === undefined)) return undefined
    return {
      local: (session ? local.latest : undefined) ?? { status: "ok", entries: [] },
      runs: (groups() ?? []).map((group) => runDeliveries(group, () => retryRun(group.runId))),
    }
  })
  const localEntries = () => {
    const current = deliveries()?.local
    return current?.status === "ok" ? current.entries.filter((entry) => entry.origin === "local-write") : []
  }
  return (
    <>
      <div class="pv-files-head">
        <Select
          label="产出范围"
          value={scope()}
          onChange={(value) => setScope(value)}
          options={[
            { value: "session", label: "本次对话" },
            { value: "project", label: "项目全部" },
          ]}
        />
      </div>
      <Show when={projectUsage()}>
        {(ok) => (
          <div class="pv-usage">
            <QuotaMeter label="项目产物用量" used={ok().totalDiskBytes} total={ok().limits.projectMaxBytes} footStart={formatBytes(ok().totalDiskBytes)} footEnd={`${ok().totalArtifacts} 个文件`} />
          </div>
        )}
      </Show>
      <Show when={usage() && !usage()!.ok}>
        <InlineNotice
          tone="error"
          actions={
            <Button size="sm" loading={usage.loading} onClick={() => void refetchUsage()}>
              重试
            </Button>
          }
        >
          <span>没能读取这个项目的产出记录。</span>
        </InlineNotice>
      </Show>
      <Show when={usage()?.ok === false || deliveries()} fallback={<Skeleton lines={4} />}>
        <Show
          when={!deliveries() || !deliveriesEmpty(deliveries()!)}
          fallback={<EmptyState icon="package" title={scope() === "session" ? "这次对话还没有产出文件" : "这个项目还没有产出文件"} />}
        >
          <Show when={deliveries()?.local.status === "failed"}>
            <InlineNotice tone="warning">
              <span>读不到本次对话写成的文件</span>
            </InlineNotice>
          </Show>
          <Show when={localEntries().length > 0}>
            <div class="pv-run-h">本机写成</div>
            <div role="list" aria-label="本机写成的文件">
              <For each={localEntries()}>
                {(entry) => (
                  <DirectoryRow
                    name={entry.name}
                    description={entry.path !== entry.name ? entry.path : undefined}
                    lead={<Icon name="file" size={16} />}
                    badge={<StatusIndicator status={entry.checked ? "success" : "idle"} label={entry.checked ? "已检查" : "未经结构检查"} variant="pill" />}
                    onOpen={() => props.onOpen({ kind: "WorkspaceFile", workspace: props.workspace, relPath: entry.path })}
                  />
                )}
              </For>
            </div>
          </Show>
          <For each={deliveries()?.runs ?? []}>
            {(run) => (
              <Show when={run.entries.length > 0 || run.localFailure || run.cloud.status === "failed"}>
                <div class="pv-run-h num">{runTitle(run.updatedAt)}</div>
                <Show when={run.localFailure}>
                  <InlineNotice tone="warning">
                    <span>读不到这次任务在本机的产出记录</span>
                  </InlineNotice>
                </Show>
                <Show when={run.cloud.status === "failed" && (run.cloud as Extract<CloudListState, { status: "failed" }>)}>
                  {(cloud) => (
                    <InlineNotice
                      tone="warning"
                      actions={
                        <Button size="sm" variant="secondary" icon="refresh" onClick={() => cloud().retry()}>
                          重试
                        </Button>
                      }
                    >
                      <span>云端产出暂时取不到</span>
                    </InlineNotice>
                  )}
                </Show>
                <div role="list" aria-label={`${runTitle(run.updatedAt)}的产出`}>
                  <For each={run.entries.flatMap((entry) => (entry.origin === "run" ? [entry.card] : []))}>
                    {(card) => (
                      <DirectoryRow
                        name={card.name}
                        description={card.bytes !== null ? formatBytes(card.bytes) : undefined}
                        lead={<Icon name="file" size={16} />}
                        badge={<StatusIndicator status={CARD_STATUS[card.state].status} label={CARD_STATUS[card.state].label} variant="pill" />}
                        onOpen={openable(card) ? () => props.onOpen(artifactSource(props.workspace, run.runId, card)) : undefined}
                      />
                    )}
                  </For>
                </div>
              </Show>
            )}
          </For>
        </Show>
      </Show>
    </>
  )
}
