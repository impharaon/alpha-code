// REQ-236 `#1553` AC4 —— 用户气泡上方的附件(纯投影,零 DOM)。
//
// 三类来源,都只读引擎持久化的消息 part(重载后照样在):
//   · 图片 / 旧 PDF:data: FilePart(缩略图直接用它的 dataUrl);
//   · 文本:`text/plain` 的 data: FilePart —— 发送那一刻已经随消息进了对话,结果恒为「已随消息发出」;
//   · PDF / Office:synthetic 文本 part 上的 `codepuppy.attachment` metadata(shared/attachment-path.ts 的冻结形状)。
//
// PDF / Office 的读取结果按事实派生,不转述模型说了什么:
//   「已读取」当且仅当同一会话里有一次该读取工具(按 identity:mcp / 第一方 Office 服务名 / 远端工具名,不按别名)的
//   **成功**调用,且它的 `input.path` 经 normalizePosixPath 后等于 attachmentAbsolutePath(会话目录, metadata.path)——
//   与 ext 写进读取指令的是同一个函数。`read_pdf` 成功但每页都是空串 ⇒「读到 0 字」。
//   `#1669`:经 Code Mode 的读取(`execute` 部件里引擎记下的内层调用,同一工具、同一路径)同样算数,见 officeCallsOf。
//   没有调用时看本机读取工具的逐服务状态(引擎 mcp.status,当下重新取):不可用 ⇒「读取失败:没有启动」;
//   回合还在跑 ⇒ 准备中「等待本机读取工具」/ 就绪「已存到本机，等助手读取」;回合结束 ⇒「这一轮助手没有读取」。
import { mediaAttachmentOf, VIDEO_MCP_NAME, type MediaAttachment } from "../../../../../ext/host/shared/media-attachment"
import type { FilePart, Part } from "../../../shared/engine-types"
import {
  ATTACHMENT_READ_TOOL,
  attachmentAbsolutePath,
  attachmentReaderServer,
  normalizePosixPath,
  stagedAttachmentOf,
  type StagedAttachmentMeta,
} from "../../../../../ext/host/shared/attachment-path"

export type TimelineAttachmentRead =
  | { kind: "sent" }
  | { kind: "saved" }
  | { kind: "waiting" }
  | { kind: "read" }
  | { kind: "failed"; reason: "not-running" | "unreadable" | "timeout" }
  | { kind: "not-read" }
  | { kind: "empty" }

export interface TimelineAttachment {
  partID: string
  name: string
  media: "image" | "file"
  label: string
  /** 图片的 dataUrl(缩略图 / 看大图)。 */
  url?: string
  size?: number
  /** PDF / Office 暂存记录(「重新读取」原样带回 composer)。 */
  staged?: StagedAttachmentMeta
  localMedia?: MediaAttachment
  /** 文件卡第二行的读取结果;图片与旧的 data: PDF 没有。 */
  read?: TimelineAttachmentRead
}

/** 会话实例目录与本机读取工具的逐服务状态(`serverSync.child(directory,{mcp:true}).mcp`;缺席 = 还不知道,不下结论)。 */
export type TimelineAttachmentContext = {
  directory?: string
  services?: Readonly<Record<string, unknown>>
}

type ReadInput = TimelineAttachmentContext & { tools: readonly Part[]; turnActive: boolean }

/** 类型角标(DOCX / PDF / PNG …);附件卡与产物页本机产物行共用。 */
export function labelOf(name: string, mime: string) {
  if (mime.startsWith("image/")) return mime.slice("image/".length).toUpperCase()
  if (mime === "application/pdf") return "PDF"
  const base = name.split("/").at(-1) ?? name
  const dot = base.lastIndexOf(".")
  if (dot <= 0) return "FILE"
  return base.slice(dot + 1).toUpperCase()
}

/** data:…;base64,xxx 解码后的字节数。 */
function dataUrlBytes(url: string): number | undefined {
  const comma = url.indexOf(",")
  if (comma < 0 || !url.slice(0, comma).includes(";base64")) return undefined
  const body = url.slice(comma + 1)
  return Math.floor((body.length * 3) / 4) - (body.endsWith("==") ? 2 : body.endsWith("=") ? 1 : 0)
}

type ToolLike = { type?: unknown; display?: { identity?: { source?: unknown; origin?: unknown; name?: unknown } }; state?: { status?: unknown; input?: { path?: unknown }; output?: unknown; error?: unknown } }

/**
 * `attachment`(DESIGN-v033 §4.11.2,`#1960`):Code Mode 内层调用的可信事实 —— 入参路径等于本会话真实暂存过的附件时,
 * ext 记下它的相对路径(`attachments/<uuid>/<名>`)。遮盖回落隐藏了入参,这个事实仍在;只有 ext 能写它。
 */
export type OfficeCallState = NonNullable<ToolLike["state"]> & { attachment?: unknown }

const isTargetPath = (path: unknown, target: string) => typeof path === "string" && normalizePosixPath(path) === target

/**
 * 这个部件里对第一方 Office 服务 `server` 的工具 `tool` 的调用(状态与入参)。附件「已读取」与产物页的本机产物共用这一份
 * (design local-session-artifacts §4.2;按路径过滤留在调用方)。`#1669`:2.x 引擎的 MCP 工具默认进 Code Mode,调用发生在
 * 保留名 `execute` 部件的程序里(packages/core/src/tool.ts:403 不许别的直接工具叫 execute);引擎把每次内层调用记成
 * `metadata.toolCalls[]` `{ tool: <Code Mode 路径>, status, input }`(packages/core/src/codemode/tool.ts progressHooks,随部件持久化),
 * ext 为本会话暂存附件另加 `attachment`(遮盖回落时只剩它与 tool / status)。
 * 路径是 `<namespace(服务名)>.<工具名>`(codemode/tool.ts qualifiedName、tool/mcp.ts namespace);第一方的服务名与工具名本来就只含
 * `[a-zA-Z0-9_-]`,规范化后不变。内层调用只有状态没有错误原文与输出。直接 MCP 调用按 identity 认(不按别名)。
 */
export function officeCallsOf(part: Part, server: string, tool: string): OfficeCallState[] {
  const p = part as ToolLike & { tool?: unknown }
  if (p.type !== "tool") return []
  if (p.tool === "execute") {
    const calls = (p.state as { metadata?: { toolCalls?: unknown } } | undefined)?.metadata?.toolCalls
    if (!Array.isArray(calls)) return []
    return calls.flatMap((call: { tool?: unknown; status?: unknown; input?: { path?: unknown }; attachment?: unknown } | null) =>
      call?.tool === `${server}.${tool}` ? [{ status: call.status, input: call.input, ...(call.attachment === undefined ? {} : { attachment: call.attachment }) }] : [],
    )
  }
  const identity = p.display?.identity
  if (identity?.source !== "mcp" || identity.origin !== server || identity.name !== tool) return []
  return p.state ? [p.state] : []
}

/** `read_pdf` 的结果 `{ path, pages: string[] }`(server.py):每页都是空串 = 文本层为空(多半是扫描件)。 */
function pdfTextEmpty(output: unknown): boolean {
  try {
    const pages = (JSON.parse(String(output)) as { pages?: unknown }).pages
    return Array.isArray(pages) && pages.every((page) => typeof page === "string" && page.trim() === "")
  } catch {
    return false
  }
}

export function attachmentReadOf(meta: StagedAttachmentMeta, input: ReadInput): TimelineAttachmentRead {
  const server = attachmentReaderServer(meta.reader)
  const tool = ATTACHMENT_READ_TOOL[meta.reader]
  const target = input.directory ? attachmentAbsolutePath(input.directory, meta.path) : undefined
  const calls = target
    ? input.tools.flatMap((part) => officeCallsOf(part, server, tool).filter((call) => call.attachment === meta.path || isTargetPath(call.input?.path, target)))
    : []
  const done = calls.find((state) => state.status === "completed")
  if (done) return meta.reader === "pdf" && pdfTextEmpty(done.output) ? { kind: "empty" } : { kind: "read" }
  const failed = calls.findLast((state) => state.status === "error")
  if (failed) {
    const error = String(failed.error ?? "")
    // 引擎 mcp/index.ts:调用时服务不在 ⇒ `MCP server "<名>" is not available: …` —— 读取工具没起来,不是文件打不开。
    if (/is not available/.test(error)) return { kind: "failed", reason: "not-running" }
    return { kind: "failed", reason: /timed?[ _-]?out/i.test(error) ? "timeout" : "unreadable" }
  }
  if (calls.length > 0) return { kind: "saved" }
  const entry = input.services?.[server] as { status?: unknown; error?: unknown } | undefined
  const service = input.services ? (entry?.status ?? "absent") : undefined
  if ((service !== undefined && service !== "connected" && service !== "pending") || (service === "pending" && entry?.error !== undefined))
    return { kind: "failed", reason: "not-running" }
  if (!input.turnActive) return { kind: "not-read" }
  return service === "pending" ? { kind: "waiting" } : { kind: "saved" }
}

function fileAttachmentOf(part: FilePart): TimelineAttachment | undefined {
  if (!part.url.startsWith("data:")) return undefined
  const name = part.filename?.trim() || part.mime
  const image = part.mime.startsWith("image/")
  return {
    partID: part.id,
    name,
    media: image ? "image" : "file",
    label: labelOf(name, part.mime),
    ...(image ? { url: part.url } : {}),
    size: dataUrlBytes(part.url),
    ...(part.mime === "text/plain" ? { read: { kind: "sent" } as const } : {}),
  }
}

/** 一条用户消息的附件;读取结果的输入只在真有暂存附件时才取(会话工具列表按需算)。 */
export function timelineAttachmentsOf(parts: readonly Part[], context: () => ReadInput): TimelineAttachment[] {
  return parts.flatMap((part): TimelineAttachment[] => {
    if (part.type === "file") {
      const attachment = fileAttachmentOf(part)
      return attachment ? [attachment] : []
    }
    if (part.type !== "text" || !part.synthetic) return []
    const media = mediaAttachmentOf(part.metadata)
    if (media) {
      const calls = context().tools.flatMap((tool) => officeCallsOf(tool, VIDEO_MCP_NAME, "transcript"))
      const read = calls.some((call) => {
        const source = (call.input as { source?: { kind?: unknown; path?: unknown } } | undefined)?.source
        return call.status === "completed" && source?.kind === "path" && source.path === media.path
      })
      return [{ partID: part.id, name: media.name, media: "file", label: labelOf(media.name, ""), size: media.bytes, localMedia: media,
        ...(read ? { read: { kind: "read" } as const } : {}) }]
    }
    const staged = stagedAttachmentOf(part.metadata)
    if (!staged) return []
    return [
      {
        partID: part.id,
        name: staged.name,
        media: "file",
        label: labelOf(staged.name, staged.mime),
        size: staged.size,
        staged,
        read: attachmentReadOf(staged, context()),
      },
    ]
  })
}

/** 行复用的 rev 片段:读取结果变了行必须重建。 */
export function attachmentRev(attachment: TimelineAttachment): string {
  const read = attachment.read
  return `${attachment.partID}:${read?.kind ?? ""}:${read?.kind === "failed" ? read.reason : ""}`
}
