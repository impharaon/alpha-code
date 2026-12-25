// DESIGN-local-session-artifacts §4.1/§4.2 —— 「产物 → 本次对话」里的本机产物:助手在本次对话(含子代理会话)里于本机
// **成功写成**、落在会话目录内的文档。只读引擎已持久化的工具 part,不新建记录、不认模型说了什么。零 DOM、零 window.api。
//
// 三条来源:A 第一方文档工具的实际成品回执;B 引擎 `write`;
// C 引擎 `patch` 新建(`metadata.files[].type === "add"`)。B、C 只收「文档类型」(viewerPlanFor 的结论),编码对话里的源码与
// 配置在审查面板。身份 = 会话目录内的 POSIX 相对路径,同一路径只留最近一次。
import type { Message, Part, ToolPart } from "../../../../shared/engine-types"
import { normalizePosixPath } from "../../../../../../ext/host/shared/attachment-path"
import { DOCUMENT_WORK_DIR, documentArtifactFromMetadata, documentOutcomeFromMetadata, type DocumentOutcome } from "../../../../../../util/src/codepuppy-document"
import { isDocumentTool, openTargetOf, taskCardInfoOf, toolCardDispatchOf } from "../../session-timeline/cards/tool-card-model"
import { splitViewerPath, viewerPlanFor } from "../files/file-viewer-core"
import { SCOPE_ANCESTRY_MAX_DEPTH } from "../../../stores/session-tree"

/** v1 `session.messages` 的单项形状;同步 store 也按此拼。 */
export type SessionMessageWithParts = { info: Message; parts: readonly Part[] }

export interface LocalArtifact {
  /** 会话目录内的 POSIX 相对路径(无前导 /,无 . 或 .. 段)。同一对话内唯一;也是 stat 与 openFileViewer 的入参。 */
  path: string
  /** 末段文件名。 */
  name: string
  /** 最近一次写成的时刻,UTC epoch 毫秒。 */
  writtenAt: number
  /** 写成它的 part 所在会话(当前会话或其子会话)与 part id。 */
  sessionID: string
  partID: string
  /**
   * #1922(DESIGN-v033-plugins-preview-office §4.10):写成它的文档工具回执 —— 结局(旧记录缺席)与回执里这条路径的摘要。
   * 只有文档工具写成的条目带;之后同一路径被 write / patch 写过就作废(不带)。「已检查」另要当前摘要相等。
   */
  receipt?: { outcome?: DocumentOutcome; sha256: string }
}

export interface LocalArtifactScan {
  /** 本会话这批消息里认出的产物(未跨会话去重)。 */
  items: LocalArtifact[]
  /** 这批消息里子代理调用指向的子会话 id(去重,保持首见顺序)。 */
  childSessionIDs: string[]
  /** #1922:这批消息里 write / patch 写过的路径与时刻(任何类型);晚于回执的写入让回执作废。 */
  touched: Array<{ path: string; at: number }>
}

const toPosix = (value: string) => value.replaceAll("\\", "/")
const isAbsolute = (value: string) => value.startsWith("/") || /^[A-Za-z]:\//.test(value)

/** 候选路径 → 会话目录内的相对路径;目录外、解析不出 → undefined。 */
function relativeInside(directory: string, candidate: string): string | undefined {
  const root = normalizePosixPath(toPosix(directory))
  if (root.length === 0 || root === "/") return undefined
  const raw = toPosix(candidate)
  const full = normalizePosixPath(isAbsolute(raw) ? raw : `${root}/${raw}`)
  if (!full.startsWith(`${root}/`)) return undefined
  const rel = full.slice(root.length + 1)
  return rel.length > 0 ? rel : undefined
}

/** 「文档类型」(design §4.1):Office、HTML/PDF、图片、Markdown/CSV/纯文本;代码、JSON、不支持的不算。 */
function isDocument(path: string): boolean {
  const plan = viewerPlanFor(splitViewerPath(path).name)
  if (plan.kind === "office" || plan.kind === "overlay" || plan.kind === "image") return true
  return plan.kind === "text" && (plan.view === "markdown" || plan.view === "csv" || plan.view === "text")
}

type Candidate = { path: string; document: boolean; receipt?: LocalArtifact["receipt"] }

/**
 * 哪些写入算交付:文件页签「本次产出」只认写成的(新建 / 覆写);一次自动化运行的同次结果还认它修改过的已有文件
 * (完成的 `edit`、`patch` 的 `update`;删除与正文里提到的路径都不算 —— DESIGN-desktop-execution-feedback §4.2)。
 */
export type LocalWriteScope = "created" | "created-or-updated"

/** 一条工具 part 写成的候选路径(未判目录、未判类型之外的准入都在这里)。 */
function candidatesOf(part: ToolPart, writes: LocalWriteScope = "created"): Candidate[] {
  if (part.state.status !== "completed") return []
  if (isDocumentTool(part)) {
    const artifact = documentArtifactFromMetadata(part.state.metadata)
    if (!artifact) return []
    const outcome = documentOutcomeFromMetadata(part.state.metadata)
    const receipt = (sha256: string) => ({ ...(outcome ? { outcome } : {}), sha256 })
    // 同一路径(PPTX 等)的回执以成品摘要为准;源与成品不同时各自核对自己的那一份。
    if (artifact.sourcePath === artifact.artifactPath) return [{ path: artifact.artifactPath, document: true, receipt: receipt(artifact.artifactSha256) }]
    return [
      { path: artifact.sourcePath, document: true, receipt: receipt(artifact.sourceSha256) },
      { path: artifact.artifactPath, document: true, receipt: receipt(artifact.artifactSha256) },
    ]
  }
  const dispatch = toolCardDispatchOf(part)
  if (dispatch.metadataOnly) return []
  if (dispatch.kind === "write") {
    const input = part.state.input as { path?: unknown; filePath?: unknown }
    const path = typeof input.path === "string" ? input.path : typeof input.filePath === "string" ? input.filePath : undefined
    return path ? [{ path, document: false }] : []
  }
  if (dispatch.kind === "edit" && writes === "created-or-updated") {
    const path = openTargetOf(part)
    return path ? [{ path, document: false }] : []
  }
  if (dispatch.kind === "apply_patch") {
    const files = (part.state.metadata as { files?: unknown } | undefined)?.files
    if (!Array.isArray(files)) return []
    const counted = (type: unknown) => type === "add" || (writes === "created-or-updated" && type === "update")
    return files.flatMap((file: { type?: unknown; relativePath?: unknown } | null) =>
      counted(file?.type) && typeof file?.relativePath === "string" ? [{ path: file.relativePath, document: false }] : [],
    )
  }
  return []
}

/** 候选 → 会话目录内的相对路径;目录外、工作目录 `.document-output` 下、或不是文档类型的 → undefined。 */
function admittedPath(directory: string, candidate: Candidate): string | undefined {
  const path = relativeInside(directory, candidate.path)
  if (!path || path.split("/").includes(DOCUMENT_WORK_DIR) || (!candidate.document && !isDocument(path))) return undefined
  return path
}

/** write / patch 这一条 part 写过的全部路径(不论类型、不论新建还是修改);回执作废只看它。 */
function touchedBy(part: ToolPart): string[] {
  if (part.state.status !== "completed" || isDocumentTool(part)) return []
  const dispatch = toolCardDispatchOf(part)
  if (dispatch.metadataOnly) return []
  if (dispatch.kind === "write") return candidatesOf(part).map((candidate) => candidate.path)
  if (dispatch.kind !== "apply_patch") return []
  const files = (part.state.metadata as { files?: unknown } | undefined)?.files
  if (!Array.isArray(files)) return []
  return files.flatMap((file: { relativePath?: unknown } | null) => (typeof file?.relativePath === "string" ? [file.relativePath] : []))
}

/** 不抛:形状不对的 part 一律跳过(健壮性,不是限制)。 */
export function scanLocalArtifacts(
  directory: string,
  sessionID: string,
  messages: readonly SessionMessageWithParts[],
  writes: LocalWriteScope = "created",
): LocalArtifactScan {
  const items: LocalArtifact[] = []
  const children: string[] = []
  const touched: LocalArtifactScan["touched"] = []
  for (const message of messages) {
    for (const part of message?.parts ?? []) {
      if (part?.type !== "tool") continue
      try {
        const child = taskCardInfoOf(part).childSessionID
        if (child && !children.includes(child)) children.push(child)
        const end = (part.state as { time?: { end?: unknown } }).time?.end
        if (typeof end !== "number" || !Number.isFinite(end)) continue
        for (const candidate of candidatesOf(part, writes)) {
          const path = admittedPath(directory, candidate)
          if (!path) continue
          items.push({ path, name: splitViewerPath(path).name, writtenAt: end, sessionID, partID: part.id, ...(candidate.receipt ? { receipt: candidate.receipt } : {}) })
        }
        for (const raw of touchedBy(part)) {
          const path = relativeInside(directory, raw)
          if (path) touched.push({ path, at: end })
        }
      } catch {
        // 形状异常的 part:跳过
      }
    }
  }
  return { items, childSessionIDs: children, touched }
}

/**
 * 跨会话合并:按 path 去重留最近一次;最近写成在前,同刻按 path 升序。
 * 回执之后同一路径又被 write / patch 写过(`touched`,含修改已有文件)的,回执作废。
 */
export function mergeLocalArtifacts(scans: readonly (readonly LocalArtifact[])[], touched: LocalArtifactScan["touched"] = []): LocalArtifact[] {
  const latest = new Map<string, LocalArtifact>()
  for (const items of scans)
    for (const item of items) {
      const seen = latest.get(item.path)
      if (!seen || item.writtenAt > seen.writtenAt) latest.set(item.path, item)
    }
  const lastTouch = new Map<string, number>()
  for (const touch of touched) lastTouch.set(touch.path, Math.max(lastTouch.get(touch.path) ?? -Infinity, touch.at))
  return [...latest.values()]
    .map((item) => {
      if (!item.receipt || (lastTouch.get(item.path) ?? -Infinity) <= item.writtenAt) return item
      const { receipt: _void, ...rest } = item
      return rest
    })
    .sort((a, b) => b.writtenAt - a.writtenAt || (a.path < b.path ? -1 : a.path > b.path ? 1 : 0))
}

type Window = { start: number; end: number }
const timeOf = (part: ToolPart) => (part.state as { time?: { start?: unknown; end?: unknown } }).time
const finite = (value: unknown): value is number => typeof value === "number" && Number.isFinite(value)

/**
 * 一段消息里子代理调用确实把活交给子会话的时段(开始、结束都有的那几次调用)。子会话可能被后来的人工追问续用,
 * 单次运行只认这些时段里子会话完成的写入;没有完整时段的调用证明不了归属,它的子会话不读。
 */
function submissionsOf(messages: readonly SessionMessageWithParts[]): Map<string, Window[]> {
  const found = new Map<string, Window[]>()
  for (const message of messages)
    for (const part of message?.parts ?? []) {
      if (part?.type !== "tool") continue
      try {
        const child = taskCardInfoOf(part).childSessionID
        const time = timeOf(part)
        if (!child || !finite(time?.start) || !finite(time?.end)) continue
        found.set(child, [...(found.get(child) ?? []), { start: time.start, end: time.end }])
      } catch {
        // 形状异常的 part:跳过
      }
    }
  return found
}

/**
 * 人工输入:用户消息里有一段不是引擎合成的文字(合成的回流 / 继续标 `synthetic`)。会话里跑的 shell 命令投影成
 * 「用户消息 + 紧随的 `${id}:assistant` bash 回执」(services/engine-shapes.ts):它不接管在册运行,也不切原回合,
 * 与 main 读结局(engine-session-turn.ts)同一条规则。子代理调用交给子会话的提示同样是一条人工输入。
 */
export function humanInput(message: SessionMessageWithParts, index: number, messages: readonly SessionMessageWithParts[]): boolean {
  if (message.info.role !== "user") return false
  if (messages[index + 1]?.info.id === `${message.info.id}:assistant`) return false
  return message.parts.some((part) => part.type === "text" && !(part as { synthetic?: boolean }).synthetic)
}

/**
 * 只留这些时段里子会话完成的工具调用(扫描只看工具调用)。一个时段从调用开始,到子会话里这次提示之后的下一条人工输入为止
 * (以消息先后为准):后台子代理在调用返回之后仍在原回合里写,照样归这次;后来续用这个子会话的那一轮不归它。
 * 这次提示 = 调用开始之后子会话里的第一条人工输入;下一条 = 其后、且晚于调用结束才出现的那条。
 */
function withinWindows(messages: readonly SessionMessageWithParts[], windows: readonly Window[]): SessionMessageWithParts[] {
  const prompts = messages.flatMap((message, index) => {
    const created = (message?.info as { time?: { created?: unknown } } | undefined)?.time?.created
    return humanInput(message, index, messages) && finite(created) ? [{ index, created }] : []
  })
  const bounds = windows.map((window) => {
    const own = prompts.findIndex((prompt) => prompt.created >= window.start)
    const next = prompts.find((prompt, i) => i > own && prompt.created > window.end)
    return { ...window, before: next?.index ?? Infinity }
  })
  return messages.map((message, index) => ({
    ...message,
    parts: (message?.parts ?? []).filter((part) => {
      if (part?.type !== "tool") return false
      const end = timeOf(part)?.end
      return finite(end) && bounds.some((bound) => end >= bound.start && (end <= bound.end || index < bound.before))
    }),
  }))
}

/**
 * 本次对话的全量本机产物:读当前会话 → 扫描 → 按子代理调用逐层读子会话(深度上限 SCOPE_ANCESTRY_MAX_DEPTH,已访问集合防环)→ 合并。
 * 任一会话读失败 ⇒ reject(调用方显示失败,不出半份清单)。
 * `options.root`:只扫根会话里这一段(一次自动化运行的原回合);这时子会话只读这一段里子代理调用的时段(见 {@link submissionsOf}),
 * 且给了 `options.onUnreadChild` 时,子会话读失败只报告、不拖累根会话与别的子会话。`options.writes` 见 {@link LocalWriteScope}。
 */
export async function readLocalArtifacts(
  directory: string,
  sessionID: string,
  messagesOf: (sessionID: string) => Promise<readonly SessionMessageWithParts[]>,
  options: {
    writes?: LocalWriteScope
    root?: (messages: readonly SessionMessageWithParts[]) => readonly SessionMessageWithParts[]
    onUnreadChild?: (sessionID: string) => void
  } = {},
): Promise<LocalArtifact[]> {
  const bounded = options.root !== undefined
  const visited = new Set([sessionID])
  const windows = new Map<string, Window[]>()
  const scans: LocalArtifact[][] = []
  const touched: LocalArtifactScan["touched"] = []
  let level = [sessionID]
  const read = async (id: string) => {
    const messages = await messagesOf(id)
    if (id === sessionID) return options.root ? options.root(messages) : messages
    return bounded ? withinWindows(messages, windows.get(id) ?? []) : messages
  }
  for (let depth = 0; level.length > 0 && depth <= SCOPE_ANCESTRY_MAX_DEPTH; depth += 1) {
    const results = await Promise.all(
      level.map(async (id) => {
        try {
          const messages = await read(id)
          return { messages, scan: scanLocalArtifacts(directory, id, messages, options.writes) }
        } catch (error) {
          if (id === sessionID || !bounded || !options.onUnreadChild) throw error
          options.onUnreadChild(id)
          return undefined
        }
      }),
    )
    level = []
    for (const result of results) {
      if (!result) continue
      scans.push(result.scan.items)
      touched.push(...result.scan.touched)
      const proven = bounded ? submissionsOf(result.messages) : undefined
      for (const child of proven ? proven.keys() : result.scan.childSessionIDs) {
        if (proven) windows.set(child, [...(windows.get(child) ?? []), ...proven.get(child)!])
        if (!visited.has(child)) {
          visited.add(child)
          level.push(child)
        }
      }
    }
  }
  return mergeLocalArtifacts(scans, touched)
}

/**
 * 时间线回合尾部的本地交付卡(§4.10):这一条 part 在会话目录内写成的文档(与「本次产出」同一套准入与排除)。
 * 证明不了在会话目录内的不出。
 */
export function localWritesOf(directory: string, part: ToolPart): Array<{ path: string; name: string }> {
  try {
    return candidatesOf(part).flatMap((candidate) => {
      const path = admittedPath(directory, candidate)
      return path ? [{ path, name: splitViewerPath(path).name }] : []
    })
  } catch {
    return []
  }
}

/**
 * 同步 store 里已有的写成事实串(`path@writtenAt`,带回执的再加 `#结局:摘要`);变了面板就重读全量。子代理在子会话里写成的也算
 * (store 里已有的子会话消息),回合进行中写出的文档因此即时出现。之后被 write / patch 改过的文件回执作废,串也随之变
 * (与 readLocalArtifacts 同一份合并)。store 只做触发,不当数据源(它只有分页窗口)。
 */
export function localArtifactsRevision(
  directory: string,
  sessionID: string,
  messagesOf: (sessionID: string) => readonly SessionMessageWithParts[],
): string {
  const visited = new Set([sessionID])
  const scans: LocalArtifact[][] = []
  const touched: LocalArtifactScan["touched"] = []
  let level = [sessionID]
  for (let depth = 0; level.length > 0 && depth <= SCOPE_ANCESTRY_MAX_DEPTH; depth += 1) {
    const next: string[] = []
    for (const id of level) {
      const scan = scanLocalArtifacts(directory, id, messagesOf(id))
      scans.push(scan.items)
      touched.push(...scan.touched)
      for (const child of scan.childSessionIDs)
        if (!visited.has(child)) {
          visited.add(child)
          next.push(child)
        }
    }
    level = next
  }
  return mergeLocalArtifacts(scans, touched)
    .map((item) => `${item.path}@${item.writtenAt}${item.receipt ? `#${item.receipt.outcome ?? "-"}:${item.receipt.sha256}` : ""}`)
    .join("\n")
}
