// 交付集合(DESIGN-v033-plugins-preview-office §4.10):本机写成 ∪ 运行产物 ∪ 云清单。
//
// 「本次产出」与云作业结果读同一份;时间线的本地交付卡与这里打开同一个预览来源(本机写成 = WorkspaceFile,
// 运行产物 = RunArtifact)。「已检查」只认核实过的成功检查:文档工具回执的结局是成功,且回执里的摘要等于文件当前的摘要。
import type { ArtifactDescriptor } from "../../../shared/cloud-artifact-descriptor"
import type { WorkspaceFileDigestResult } from "../../../shared/file-viewer"
import type { CloudArtifactMeta } from "../../../preload/types"
import { deriveCards, type ArtifactCard } from "../../codepuppy-ui/artifact-workbench/workbench-core"
import type { LocalArtifact } from "../../codepuppy-ui/session-rail/artifacts/local-artifacts"
import type { PreviewSource, WorkspaceIdentity } from "./preview-history"

export type DeliveryEntry =
  | { origin: "local-write"; path: string; name: string; writtenAt: number; sessionID: string; partID: string; checked: boolean }
  | { origin: "run"; runId: string; card: ArtifactCard }
export type CloudListState = { status: "ok" } | { status: "failed"; message: string; retry: () => void }
export type TurnDeliveries = {
  local: { status: "ok"; entries: readonly DeliveryEntry[] } | { status: "failed"; message: string }
  /** `updatedAt`:这次任务最后写产物的时间(manifest;缺 ⇒ 不写时间),标题按它写。 */
  runs: ReadonlyArray<{ runId: string; updatedAt?: string | null; entries: readonly DeliveryEntry[]; localFailure?: string; cloud: CloudListState }>
}

/** 当前内容摘要的来源(生产 = main 的 `workspaceFile.digest`,路径证明与查看器同一个守卫)。 */
export type DigestReader = (relPaths: string[]) => Promise<WorkspaceFileDigestResult[]>

const reasonOf = (error: unknown) => (error instanceof Error ? error.message : String(error))

/** 回执结局为成功,且回执摘要等于当前摘要;其余一律不算(读不出摘要也不算,不报错卡)。 */
export function checkedOf(receipt: LocalArtifact["receipt"], digest: WorkspaceFileDigestResult | undefined): boolean {
  return receipt?.outcome === "rendered" && digest?.ok === true && digest.sha256 === receipt.sha256
}

/** 本次对话里本机写成的交付件:读全量(任一会话读不出 = 整份失败),摘要按条目同序一次问 main。 */
export async function readLocalDeliveries(read: () => Promise<LocalArtifact[]>, digest: DigestReader): Promise<TurnDeliveries["local"]> {
  let items: LocalArtifact[]
  try {
    items = await read()
  } catch (error) {
    return { status: "failed", message: reasonOf(error) }
  }
  // 通道当场抛错(没装上、不是 Promise)与异步失败一样:条目照列、算未检查。
  const paths = items.map((item) => item.path)
  const digests: readonly (WorkspaceFileDigestResult | undefined)[] =
    items.length === 0 ? [] : await Promise.resolve().then(() => digest(paths)).catch(() => [])
  return {
    status: "ok",
    entries: items.map(({ path, name, writtenAt, sessionID, partID, receipt }, index) => ({
      origin: "local-write",
      path,
      name,
      writtenAt,
      sessionID,
      partID,
      checked: checkedOf(receipt, digests[index]),
    })),
  }
}

/** 一个 run 的交付清单:本地清单读不到记 `failure`;平台那份读不到记 `cloudFailure`(可重试)。 */
export type RunGroup = { runId: string; cards: ArtifactCard[]; failure?: string; cloudFailure?: string; updatedAt?: string | null }

/** 一个 run 的交付清单(「本次产出」与云作业结果共用这一份读取,DESIGN-v033-plugins-preview-office §4.9)。 */
export async function loadRun(directory: string, runId: string): Promise<RunGroup> {
  const listed = await window.api.runArtifacts
    .list(directory, runId)
    .catch((error: unknown) => ({ ok: false as const, reason: reasonOf(error) }))
  // 每个 run 都问平台有哪些产物(§4.10):本机已经下好一件时,同一任务还在云端的兄弟件也要列出来;按 id 去重、本机优先(deriveCards)。
  const cloud = await window.api.cloud.artifacts(runId).catch((error: unknown) => ({ error: reasonOf(error) }))
  const cloudArtifacts: CloudArtifactMeta[] | undefined = "error" in cloud ? undefined : cloud.artifacts
  const cloudFailure = "error" in cloud ? { cloudFailure: cloud.error } : {}
  if (!listed.ok) return { runId, cards: deriveCards({ entries: [], legacyFiles: [], cloudArtifacts }), failure: listed.reason, ...cloudFailure }
  return { runId, cards: deriveCards({ entries: listed.entries, legacyFiles: listed.legacyFiles, cloudArtifacts }), ...cloudFailure }
}

/** run 读取结果 → 交付集合里的一组;云清单失败单独成态并带重试,本地清单的失败另记。 */
export function runDeliveries(group: RunGroup, retry: () => void): TurnDeliveries["runs"][number] {
  return {
    runId: group.runId,
    ...(group.updatedAt !== undefined ? { updatedAt: group.updatedAt } : {}),
    entries: group.cards.map((card) => ({ origin: "run", runId: group.runId, card })),
    ...(group.failure ? { localFailure: group.failure } : {}),
    cloud: group.cloudFailure !== undefined ? { status: "failed", message: group.cloudFailure, retry } : { status: "ok" },
  }
}

/** 空态只在本地与云都答了、都成功且都为空时成立。 */
export function deliveriesEmpty(deliveries: TurnDeliveries): boolean {
  if (deliveries.local.status !== "ok" || deliveries.local.entries.length > 0) return false
  return deliveries.runs.every((run) => run.entries.length === 0 && !run.localFailure && run.cloud.status === "ok")
}

/** 有清单身份(或平台身份)的才能按三元身份打开;盘上未登记的文件没有身份,不冒充。 */
export function openable(card: ArtifactCard) {
  return card.state !== "legacy"
}

export function artifactSource(workspace: WorkspaceIdentity, runId: string, card: ArtifactCard): PreviewSource {
  return { ...artifactTarget(runId, card), workspace }
}

/**
 * 交付卡的产物来源(还没绑定工作区):云端独有的项带平台清单条目,未落盘的项带本地清单里的描述符(`#1967`:重下不退化成只有编号);
 * 一次性预览请求与 artifactSource 共用。
 */
export function artifactTarget(runId: string, card: ArtifactCard): Omit<Extract<PreviewSource, { kind: "RunArtifact" }>, "workspace"> {
  const cloudMeta: CloudArtifactMeta | ArtifactDescriptor | undefined =
    (card.state === "cloud-only" || card.state === "missing") && card.downloadPayload ? card.downloadPayload : undefined
  return { kind: "RunArtifact", runId, artifactId: card.descriptor?.id ?? card.key, ...(cloudMeta ? { cloudMeta } : {}) }
}
