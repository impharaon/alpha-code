// 文件页签(spec 体验约定 5,「文件与产物能力保留映射」,AC-05/AC-06):「全部 | 本次产出」两个视图共用一个列表位。
//
// 全部 = 工作区文件,逐层浏览;本次产出 = 运行产物,范围可在「本次对话 / 项目全部」之间切换(跨任务浏览),
// 顶部是项目级产物用量。点任一项都在唯一预览位置打开。产物的归属按记录的发起会话向上解析(不依赖已加载的会话列表),
// 平台上还没落盘的产物也列出来,点开后在预览里下载并复核。
import { createMemo, createResource, createSignal, For, Show } from "solid-js"
import {
  Breadcrumb,
  DirectoryRow,
  EmptyState,
  Icon,
  InlineNotice,
  QuotaMeter,
  SegmentedControl,
  Select,
  Skeleton,
  StatusIndicator,
  type Crumb,
  type Status,
} from "../../design-system"
import type { CloudArtifactMeta } from "../../../preload/types"
import type { FileNode } from "../../../shared/engine-types"
import { deriveCards, formatBytes, sortRunUsages, type ArtifactCard, type ArtifactCardState } from "../../codepuppy-ui/artifact-workbench/workbench-core"
import { createRunOwnership } from "../../codepuppy-ui/session-rail/artifacts/artifacts-core"
import type { PreviewSource, WorkspaceIdentity } from "./preview-history"

export type FilesFilter = "all" | "produced"
export type ArtifactScope = "session" | "project"

export type FilesPanelProps = {
  workspace: WorkspaceIdentity
  sessionID: string
  /** 列出工作区里某个子目录(相对路径,"" = 根)。生产 = 引擎客户端 `file.list`。 */
  listDir: (sub: string) => Promise<FileNode[]>
  /** 会话的父会话(产物归属向上解析);缺席 = 只认本会话自己发起的。 */
  parentOf?: (sessionID: string) => Promise<string | null | undefined>
  onOpen: (source: PreviewSource) => void
  initialFilter?: FilesFilter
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
  const [filter, setFilter] = createSignal<FilesFilter>(props.initialFilter ?? "all")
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
      <Show when={filter() === "all"} fallback={<ProducedFiles {...props} />}>
        <WorkspaceFiles {...props} />
      </Show>
    </div>
  )
}

function WorkspaceFiles(props: FilesPanelProps) {
  const [path, setPath] = createSignal("")
  const [nodes] = createResource(
    path,
    async (sub) => {
      try {
        return { ok: true as const, nodes: sortNodes(await props.listDir(sub)) }
      } catch (error) {
        return { ok: false as const, reason: error instanceof Error ? error.message : String(error) }
      }
    },
  )
  const crumbs = createMemo((): Crumb[] => {
    const parts = path() ? path().split("/") : []
    const root: Crumb = { label: props.workspace.directory.split("/").pop() || props.workspace.directory, onSelect: parts.length ? () => setPath("") : undefined }
    return [root, ...parts.map((part, index) => ({ label: part, onSelect: index < parts.length - 1 ? () => setPath(parts.slice(0, index + 1).join("/")) : undefined }))]
  })
  return (
    <>
      <Breadcrumb items={crumbs()} />
      <Show when={!nodes.loading} fallback={<Skeleton lines={5} />}>
        <Show
          when={nodes()?.ok && (nodes() as { ok: true; nodes: FileNode[] })}
          fallback={
            <InlineNotice tone="error" title="列不出这个目录">
              <span>{(nodes() as { reason?: string } | undefined)?.reason}</span>
            </InlineNotice>
          }
        >
          {(listed) => (
            <Show when={listed().nodes.length > 0} fallback={<EmptyState icon="folder" title="这个目录是空的" />}>
              <div role="list" aria-label="工作区文件">
                <For each={listed().nodes}>
                  {(node) => (
                    <DirectoryRow
                      name={node.name}
                      lead={<Icon name={node.type === "directory" ? "folder" : "file"} size={16} />}
                      onOpen={() =>
                        node.type === "directory"
                          ? setPath(relativeOf(props.workspace.directory, node))
                          : props.onOpen({ kind: "WorkspaceFile", workspace: props.workspace, relPath: relativeOf(props.workspace.directory, node) })
                      }
                    />
                  )}
                </For>
              </div>
            </Show>
          )}
        </Show>
      </Show>
    </>
  )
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

/** 一个 run 的交付清单:本地清单读不到记 `failure`;问了平台、平台那份读不到记 `cloudFailure`(可重试)。 */
export type RunGroup = { runId: string; cards: ArtifactCard[]; failure?: string; cloudFailure?: string }

function ProducedFiles(props: FilesPanelProps) {
  const [scope, setScope] = createSignal<ArtifactScope>("session")
  const ownerOf = createRunOwnership(props.sessionID, props.parentOf ?? (async () => null))
  const [usage] = createResource(async () => {
    try {
      const result = await window.api.runArtifacts.projectUsage(props.workspace.directory)
      return result.ok ? { ok: true as const, usage: result.usage } : { ok: false as const, reason: result.reason }
    } catch (error) {
      return { ok: false as const, reason: error instanceof Error ? error.message : String(error) }
    }
  })
  const projectUsage = createMemo(() => {
    const current = usage()
    return current?.ok ? current.usage : undefined
  })
  const [groups] = createResource(
    () => {
      const current = usage()
      return current?.ok ? ([current.usage, scope()] as const) : undefined
    },
    async ([projectUsage, currentScope]): Promise<RunGroup[]> => {
      const runs = sortRunUsages(projectUsage.runs)
      const owned = await Promise.all(runs.map(async (run) => (currentScope === "project" || (await ownerOf(run.sessionID ?? null)) === "this" ? run : undefined)))
      return Promise.all(owned.filter((run) => run !== undefined).map((run) => loadRun(props.workspace.directory, run.runId)))
    },
  )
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
        <InlineNotice tone="error" title="读不到项目的产出记录">
          <span>{(usage() as { reason?: string }).reason}</span>
        </InlineNotice>
      </Show>
      <Show when={!groups.loading} fallback={<Skeleton lines={4} />}>
        <Show
          when={(groups() ?? []).some((group) => group.cards.length > 0 || group.failure)}
          fallback={<EmptyState icon="package" title={scope() === "session" ? "这次对话还没有产出文件" : "这个项目还没有产出文件"} />}
        >
          <For each={groups() ?? []}>
            {(group) => (
              <Show when={group.cards.length > 0 || group.failure}>
                <div class="pv-run-h num">{group.runId}</div>
                <Show when={group.failure}>
                  {(reason) => (
                    <InlineNotice tone="warning">
                      <span>{reason()}</span>
                    </InlineNotice>
                  )}
                </Show>
                <div role="list" aria-label={`产出 ${group.runId}`}>
                  <For each={group.cards}>
                    {(card) => (
                      <DirectoryRow
                        name={card.name}
                        description={card.bytes !== null ? formatBytes(card.bytes) : undefined}
                        lead={<Icon name="file" size={16} />}
                        badge={<StatusIndicator status={CARD_STATUS[card.state].status} label={CARD_STATUS[card.state].label} variant="pill" />}
                        onOpen={openable(card) ? () => props.onOpen(artifactSource(props.workspace, group.runId, card)) : undefined}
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

/** 一个 run 的交付清单(「本次产出」与云作业结果共用这一份读取,DESIGN-v033-plugins-preview-office §4.9)。 */
export async function loadRun(directory: string, runId: string): Promise<RunGroup> {
  const listed = await window.api.runArtifacts
    .list(directory, runId)
    .catch((error: unknown) => ({ ok: false as const, reason: error instanceof Error ? error.message : String(error) }))
  // 本地清单读不到或还是空的,才去问平台有哪些产物(避免每次列表都对每个任务发一次网络请求)。
  const asked = !listed.ok || listed.entries.length === 0
  const cloud = asked
    ? await window.api.cloud.artifacts(runId).catch((error: unknown) => ({ error: error instanceof Error ? error.message : String(error) }))
    : undefined
  const cloudArtifacts: CloudArtifactMeta[] | undefined = cloud && !("error" in cloud) ? cloud.artifacts : undefined
  const cloudFailure = cloud && "error" in cloud ? { cloudFailure: cloud.error } : {}
  if (!listed.ok) return { runId, cards: deriveCards({ entries: [], legacyFiles: [], cloudArtifacts }), failure: listed.reason, ...cloudFailure }
  return { runId, cards: deriveCards({ entries: listed.entries, legacyFiles: listed.legacyFiles, cloudArtifacts }), ...cloudFailure }
}

/** 有清单身份(或平台身份)的才能按三元身份打开;盘上未登记的文件没有身份,不冒充。 */
export function openable(card: ArtifactCard) {
  return card.state !== "legacy"
}

export function artifactSource(workspace: WorkspaceIdentity, runId: string, card: ArtifactCard): PreviewSource {
  return { ...artifactTarget(runId, card), workspace }
}

/** 交付卡的产物来源(还没绑定工作区):云端独有的项带清单描述;一次性预览请求与 artifactSource 共用。 */
export function artifactTarget(runId: string, card: ArtifactCard): Omit<Extract<PreviewSource, { kind: "RunArtifact" }>, "workspace"> {
  const cloudMeta = card.state === "cloud-only" && card.downloadPayload ? (card.downloadPayload as CloudArtifactMeta) : undefined
  return { kind: "RunArtifact", runId, artifactId: card.descriptor?.id ?? card.key, ...(cloudMeta ? { cloudMeta } : {}) }
}
