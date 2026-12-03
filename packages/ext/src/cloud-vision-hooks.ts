import { Error, type Info as ToolInfo } from "@opencode/plugin/promise/tool"
import { VIDEO_FRAME_KEY, type VideoFrameReference } from "../../schema/src/codepuppy-video-progress"
import type { ToolEditor } from "@opencode/plugin/promise/tool"
import { outputs } from "../../ui-mac/resources/video-mcp/contracts"
// cloud-vision-hooks — 看不了图的模型:贴图与 Read 读到的图自动送云端识图,模型可按编号 / 路径追问
// (`#1419`,REQ-228 基线 §2-B;`#1447` R1 修订)。`#1665` 起接在 OpenCode 2 的两个钩子上(清点表 P2 / P4 / P7)。
//
// 2.x 的形状和 v1 不同,做法随之收成两处:
//   · `session.hook.context`(每次模型请求前,拿到这次请求的 `messages` 副本与 `model`):
//       ① 从这次请求的历史里重建本会话的图片登记簿 —— 用户消息里的图片 `media` 部件、`read` 工具结果里的图片文件项
//          (路径取同一次调用的 `input.path`);编号按出现顺序,所以每次请求重建的结果一样,重启也不漂移;
//       ② 历史里 `codepuppy_vision` 因审核被拒的结果(远端 isError ⇒ 2.x 记成 error 结果),换成一句登记过的「这张图片无法识别」;
//       ③ 模型看不了图 ⇒ 把每张图换成登记过的转写块 / 失败块(只改本次请求的副本,不动持久化的消息),并在 system 末尾追加
//          一段登记过的说明(云端可用 ⇒ 带追问工具 id 的那句,不可用 ⇒ 离线那句)。2.x 自己对不支持的部件会换成一句报错
//          (`packages/core/src/session/model-request.ts` unsupportedParts,在钩子之后跑)—— 换成转写块之后它就碰不到了。
//     v1 在 chat.message 里给用户消息追加 synthetic 部件、在 Read 结果尾部接字,是因为 v1 的转换钩子拿不到图片的字节;
//     2.x 的 context 钩子拿得到,所以转写块不再写进会话记录,只活在发给模型的那一份里。
//   · `tool.hook["execute.before"]`:模型调 `codepuppy_vision` ⇒ `input.image` 由引用换成压缩后的 base64、补 `mime`,
//     并**写死** `model:"qwen"` / `fallback_on_refusal:false`。换的是 `event.input` 整个对象(2.x 允许),
//     会话记录里留的仍是模型原来传的那个引用。
//
// 转写正文按图片哈希缓存:本进程内在登记簿里,跨重启在插件存储里(`context.storage`,键 `vision:<sha256>`)——
// 同一张图只出网一次(`#1447` R1 M1 的目的)。
//
// 「模型能不能看图」的真源是引擎目录里该模型的 `capabilities.input`(modelFacts);查不到 ⇒ 按看不了处理
// (基线 §2-B 第 6 条:代价是多一次识图,不会漏识)。

import { codepuppyBootstrap, type CodePuppyBootstrap } from "../../util/src/codepuppy-bootstrap"
import path from "node:path"
import type { CloudCallContext } from "../../ui-mac/src/shared/cloud-native-bridge"
import {
  CLOUD_VISION_FALLBACK_ON_REFUSAL,
  CLOUD_VISION_MODEL,
  CLOUD_VISION_TOOL,
  cloudVisionAccess,
  cloudVisionToolId,
  describeImage,
  VISION_TOOL_NAMES,
  dataUrlBase64,
  looksLikeBase64Image,
  transcribeEntry,
  describeEntry,
  visionCacheKey,
  visionFailureBlock,
  VisionSession,
  safeDelimiters,
  visionToolRefusedText,
  type VisionImageEntry,
} from "./cloud-vision"
import { contextText, renderTemplate, renderWrapper, TOOL_TEXT, VIDEO_OCR_ID, VIDEO_FRAME_NOTE_ID, VIDEO_FRAME_OFFLINE_ID, VISION_SYSTEM_NOTE_ID, VISION_SYSTEM_NOTE_OFFLINE_ID } from "./context-injection"
import { cloudToolError, NOT_AUTHENTICATED } from "./cloud-tools"
import type { HubBridge } from "./hub-bridge"
import { compressForVision, VISION_IMAGE_MAX_BYTES, VISION_MCP_IMAGE_MAX_BYTES } from "./vision-image"

export type ModelRef = { readonly providerID: string; readonly id: string }

/**
 * v1 时代转写块 part 与 Read 结果 metadata 上的持久化标记键(`#1447` R1 M1)。2.x 起转写块不再写进会话记录(见文件头),
 * 这个键只还出现在 v1 留下、经上游转换过来的旧消息里;命名迁移的持久化值清单(ui-mac naming-migration-wiring)以它为准。
 */
export const VISION_MARKER = "codepuppy_vision"

export type CloudVisionHookDeps = {
  /** 本 Location 的目录(相对路径引用按它解析;与 Read 工具同一个基准)。 */
  readonly documentPageView?: (
    sessionID: string,
    view: { path: string; sha256: string; inspected: boolean; reason?: string },
  ) => void
  readonly directory: string
  /** Existing policy authority verifies the bundled video frames producer. */
  readonly isVideoFrames: (tool: string) => Promise<boolean>
  /** 该模型能不能看图;查不到 = undefined(按看不了处理)。 */
  readonly seesImages: (model: ModelRef) => Promise<boolean | undefined>
  /** 插件存储(跨重启的转写缓存);缺席 = 只在本进程缓存。 */
  readonly storage?: { get(key: string): Promise<unknown>; set(key: string, value: string): Promise<void> }
  /** #1897:识图经主进程(就绪态 + `cloud_vision` 调用)。 */
  readonly bridge: Pick<HubBridge, "cloudAccess" | "cloudCall">
  /** 测试接缝;缺省在调用时读本进程已发布的启动文档(`#1698`)。只用于认出旧云 MCP 的 `codepuppy_vision`(单元 3 退役)。 */
  readonly bootstrap?: CodePuppyBootstrap
  readonly error?: (message: string) => void
}

type Part = { type?: unknown; [key: string]: unknown }
type MessageLike = { role?: unknown; content?: unknown; constructor: new (fields: Record<string, unknown>) => unknown }
type ContextEvent = {
  readonly sessionID: string
  readonly model: ModelRef
  system: Array<{ type: "text"; text: string }>
  messages: unknown[]
}

const REFUSAL_CODES = /content_refused|content_blocked/
const STORAGE_PREFIX = "vision:"

/** 2.x 媒体部件的字节(base64);拿不到(远端 URL / 供应商句柄)⇒ undefined。 */
function mediaBase64(part: Part): { base64: string; mime: string } | undefined {
  const media = part.media as
    | { source?: { type?: unknown; data?: unknown; url?: unknown; mediaType?: unknown } }
    | undefined
  const source = media?.source
  const mime = typeof source?.mediaType === "string" ? source.mediaType : ""
  if (!mime.startsWith("image/")) return undefined
  if (source?.type === "base64" && typeof source.data === "string") return { base64: source.data, mime }
  if (source?.type === "bytes" && source.data instanceof Uint8Array)
    return { base64: Buffer.from(source.data).toString("base64"), mime }
  if (source?.type === "url" && typeof source.url === "string") {
    const base64 = dataUrlBase64(source.url)
    return base64 ? { base64, mime } : undefined
  }
  return undefined
}

/** 工具结果里的图片文件项(`{ type: "file", uri: data:…, mime }`)。 */
const imageFileItem = (item: unknown): item is { type: "file"; uri: string; mime: string; name?: string } => {
  const i = item as { type?: unknown; uri?: unknown; mime?: unknown } | null
  return (
    !!i &&
    i.type === "file" &&
    typeof i.mime === "string" &&
    i.mime.startsWith("image/") &&
    typeof i.uri === "string" &&
    i.uri.startsWith("data:")
  )
}

const toolName = (part: Part) =>
  typeof part.namespace === "string" && part.namespace ? `${part.namespace}_${String(part.name)}` : String(part.name)

/** 按原类重建一条消息(2.x 的消息是 Schema 类的实例;不 import 上游的类,沿用实例自己的构造器)。 */
const withContent = (message: MessageLike, content: unknown[]) => new message.constructor({ ...message, content })

export function createCloudVisionHooks(deps: CloudVisionHookDeps) {
  const bootstrap = () => deps.bootstrap ?? codepuppyBootstrap()
  /** 自动转写不是工具调用:挂在本次请求的会话上,调用标识写明是自动识图(main 只用它记日志)。 */
  const autoCall = (sessionID: string): CloudCallContext => ({
    directory: deps.directory,
    sessionID,
    agent: "codepuppy-auto-vision",
    callID: "auto-vision",
    messageID: "auto-vision",
  })
  const sessions = new Map<string, VisionSession>()
  const documentReads = new Map<string, Map<string, string>>()
  const questions = new Map<string, { sessionID: string; entry: VisionImageEntry }>()
  const wrapped = Symbol("video-frame-vision")
  const sessionFor = (sessionID: string): VisionSession => {
    let s = sessions.get(sessionID)
    if (!s) sessions.set(sessionID, (s = new VisionSession()))
    return s
  }

  /** 跨重启的转写缓存:先看登记簿,再看插件存储。 */
  async function warmTranscript(session: VisionSession, entry: VisionImageEntry, question?: string) {
    const key = visionCacheKey(entry, question)
    if (!deps.storage || session.transcripts.has(key)) return
    try {
      const stored = await deps.storage.get(STORAGE_PREFIX + key)
      if (typeof stored === "string" && stored !== "") session.transcripts.set(key, stored)
    } catch (error) {
      deps.error?.(`[@codepuppy/ext] cloud vision: transcript cache unavailable (${error instanceof globalThis.Error ? error.message : String(error)})`)
    }
  }
  async function persistTranscript(session: VisionSession, entry: VisionImageEntry, question?: string) {
    const key = visionCacheKey(entry, question)
    const text = session.transcripts.get(key)
    if (!deps.storage || text === undefined) return
    await deps.storage.set(STORAGE_PREFIX + key, text).catch((error: unknown) => {
      deps.error?.(`[@codepuppy/ext] cloud vision: transcript not cached (${error instanceof globalThis.Error ? error.message : String(error)})`)
    })
  }

  return {
    /** P2 / P4:登记簿重建 + 拒绝结果的替换(所有模型)+ 看不了图时把图换成转写块、追加说明。绝不抛(抛出会打死这次请求)。 */
    async context(event: ContextEvent): Promise<void> {
      try {
        const session = sessionFor(event.sessionID)
        const readPaths = new Map<string, string>()
        type Slot = { message: number; part: number; item?: number; entry: VisionImageEntry; name?: string; path?: string; frame?: { reference: VideoFrameReference; text: string } }
        const slots: Slot[] = []
        const replaced = new Map<number, unknown[]>()
        const contentOf = (index: number) => replaced.get(index) ?? ((event.messages[index] as MessageLike).content as unknown[])
        const videoTools = new Set<string>()
        for (const raw of event.messages) {
          const content = (raw as MessageLike).content
          if (!Array.isArray(content)) continue
          for (const value of content) {
            const part = value as Part
            if (part.type === "tool-result" && !videoTools.has(toolName(part)) && await deps.isVideoFrames(toolName(part))) videoTools.add(toolName(part))
          }
        }
        event.messages.forEach((raw, m) => {
          const message = raw as MessageLike
          if (!Array.isArray(message.content)) return
          message.content.forEach((value, p) => {
            const part = value as Part
            if (part.type === "media" && message.role !== "system") {
              const image = mediaBase64(part)
              const filename = typeof part.filename === "string" ? part.filename : undefined
              const entry = image ? session.register({ base64: image.base64, label: filename }) : undefined
              if (entry) slots.push({ message: m, part: p, entry, name: filename })
              return
            }
            if (part.type === "tool-call" && toolName(part) === "read") {
              const target = (part.input as { path?: unknown } | null)?.path
              if (typeof target === "string" && target)
                readPaths.set(String(part.id), path.resolve(deps.directory, target))
              return
            }
            if (part.type !== "tool-result") return
            const result = part.result as { type?: unknown; value?: unknown }
            if (
              VISION_TOOL_NAMES.has(toolName(part)) &&
              result.type === "error" &&
              REFUSAL_CODES.test(JSON.stringify(result.value ?? ""))
            ) {
              const next = [...contentOf(m)]
              next[p] = { ...part, result: { type: "error", value: visionToolRefusedText() } }
              replaced.set(m, next)
              return
            }
            if (videoTools.has(toolName(part)) && result.type === "content" && Array.isArray(result.value)) {
              const items = result.value
              const text = items.find((item) => item && typeof item === "object" && item.type === "text" && typeof item.text === "string")?.text
              const json = typeof text === "string" ? (() => { try { return JSON.parse(text) } catch { return undefined } })() : undefined
              const parsed = outputs.frames.safeParse(json)
              const images = result.value.filter(imageFileItem)
              if (!parsed?.success || images.length !== parsed.data.frames.length) return
              parsed.data.frames.forEach((frame, index) => {
                const image = images[index]!
                const base64 = dataUrlBase64(image.uri)
                if (!base64 || image.mime !== frame.mime) return
                const reference = { sourceId: parsed.data.sourceId, frameId: frame.id, actualMs: frame.actualMs }
                const entry = session.registerFrame({ base64, label: frame.id, path: frame.path }, reference)
                slots.push({ message: m, part: p, item: items.indexOf(image), entry, frame: { reference, text: frame.ocr.text } })
              })
              return
            }
            if (toolName(part) !== "read" || result.type !== "content" || !Array.isArray(result.value)) return
            result.value.forEach((item: unknown, i: number) => {
              if (!imageFileItem(item)) return
              const base64 = dataUrlBase64(item.uri)
              const entry = base64 ? session.register({ base64, path: readPaths.get(String(part.id)) }) : undefined
              if (entry) slots.push({ message: m, part: p, item: i, entry, path: readPaths.get(String(part.id)) })
            })
          })
        })
        const sees = (await deps.seesImages(event.model)) === true
        if (!sees && slots.length > 0) {
          const td = { access: cloudVisionAccess(deps.bridge, autoCall(event.sessionID)), log: deps.error }
          for (const slot of slots) if (!slot.frame) await warmTranscript(session, slot.entry)
          const blocks = await Promise.all(slots.map((slot) => slot.frame
            ? renderWrapper(VIDEO_OCR_ID, { label: safeDelimiters(`${slot.frame.reference.frameId} · ${slot.frame.reference.actualMs} ms · source ${slot.frame.reference.sourceId}`), body: safeDelimiters(slot.frame.text) })
            : transcribeEntry(session, slot.entry, td, slot.name)))
          await Promise.all(slots.filter((slot) => !slot.frame).map((slot) => persistTranscript(session, slot.entry)))
          slots.forEach((slot, index) => {
            const next = [...contentOf(slot.message)]
            const text = blocks[index]!
            if (slot.item === undefined) next[slot.part] = { type: "text", text }
            else {
              const part = next[slot.part] as Part
              const result = part.result as { type: "content"; value: unknown[] }
              const value = [...result.value]
              value[slot.item] = { type: "text", text }
              next[slot.part] = { ...part, result: { ...result, value } }
            }
            replaced.set(slot.message, next)
          })
        }
        for (const [index, content] of replaced)
          event.messages[index] = withContent(event.messages[index] as MessageLike, content)
        for (const slot of slots) {
          if (!slot.path) continue
          const reads = documentReads.get(event.sessionID) ?? new Map<string, string>()
          reads.set(slot.path, slot.entry.hash)
          documentReads.set(event.sessionID, reads)
          deps.documentPageView?.(event.sessionID, {
            path: slot.path,
            sha256: slot.entry.hash,
            inspected: sees || session.transcripts.has(slot.entry.hash),
            ...(!sees && !session.transcripts.has(slot.entry.hash)
              ? { reason: "The existing cloud vision path could not inspect this image; see its reported failure." }
              : {}),
          })
        }
        if (sees) return
        const access = cloudVisionAccess(deps.bridge, autoCall(event.sessionID))
        if (slots.some((slot) => slot.frame)) event.system.push({ type: "text", text: access.ok ? renderTemplate(VIDEO_FRAME_NOTE_ID, { name: CLOUD_VISION_TOOL }) : contextText(VIDEO_FRAME_OFFLINE_ID) })
        event.system.push({
          type: "text",
          text: access.ok ? renderTemplate(VISION_SYSTEM_NOTE_ID, { name: CLOUD_VISION_TOOL }) : contextText(VISION_SYSTEM_NOTE_OFFLINE_ID),
        })
      } catch (error) {
        deps.error?.(`[@codepuppy/ext] cloud vision (context) failed: ${error instanceof globalThis.Error ? error.message : String(error)}`)
      }
    },

    /** P7:模型调 `codepuppy_vision` ⇒ 引用换成压缩后的 base64。抛出 = 模型看到的工具错误(与 web search 闸同一机制)。 */
    async toolBefore(event: { readonly tool: string; readonly sessionID: string; readonly id: string; input: unknown }): Promise<void> {
      const toolId = cloudVisionToolId(bootstrap())
      if (!toolId || event.tool !== toolId) return
      const args = event.input as Record<string, unknown> | null
      if (!args || typeof args !== "object") return
      const ref = args.image
      if (typeof ref !== "string" || ref.trim() === "")
        throw new globalThis.Error(`${toolId}: "image" is required — pass an attachment number, a file name, or a path already read with the Read tool`)
      let image: { base64: string; mime: string }
      if (looksLikeBase64Image(ref))
        image = await compressForVision(Buffer.from(ref, "base64"), { maxBytes: VISION_MCP_IMAGE_MAX_BYTES })
      else {
        const session = sessionFor(event.sessionID)
        const entry = session.lookup(ref, deps.directory)
        if (!entry) {
          const known = session
            .list()
            .map((e) => `${e.number} = ${e.label}${e.path ? ` [${e.path}]` : ""} (sha256 ${e.hash.slice(0, 12)}…)`)
            .join("; ")
          throw new globalThis.Error(
            `${toolId}: no image in this session matches "${ref}". ` +
              (known ? `Known images: ${known}. ` : "No images have been seen in this session yet. ") +
              "Pass an attachment number, a file name, or a path that was already read with the Read tool; for a file that has not been read yet, call Read on that path first — reading it registers the image here.",
          )
        }
        // 这条路走 MCP,上限是整包 262144(`#1447` R1 B1):按追问预算压。
        const frame = session.frameReference(ref, deps.directory)
        if (frame) {
          event.input = { ...args, model: CLOUD_VISION_MODEL, fallback_on_refusal: CLOUD_VISION_FALLBACK_ON_REFUSAL }
          return
        }
        image = await entry.compressed(VISION_MCP_IMAGE_MAX_BYTES)
        if (event.id) questions.set(event.id, { sessionID: event.sessionID, entry })
      }
      // owner 2026-09-23:Code Puppy 只用千问、审核拒绝不换 Gemini —— 模型传什么都覆盖。
      event.input = {
        ...args,
        image: image.base64,
        mime: image.mime,
        model: CLOUD_VISION_MODEL,
        fallback_on_refusal: CLOUD_VISION_FALLBACK_ON_REFUSAL,
      }
    },

    toolAfter(event: { readonly id: string; readonly status: string }) {
      const question = questions.get(event.id)
      questions.delete(event.id)
      if (!question) return
      for (const [path, sha256] of documentReads.get(question.sessionID) ?? [])
        if (sha256 === question.entry.hash)
          deps.documentPageView?.(question.sessionID, {
            path,
            sha256,
            inspected: event.status === "completed",
            ...(event.status !== "completed" ? { reason: "The existing vision question failed." } : {}),
          })
    },

    /** The existing vision executor still owns upload, cache, billing and errors. */
    transform(editor: ToolEditor) {
      const id = cloudVisionToolId(bootstrap())
      if (!id) return
      editor.update(id, (tool) => {
        if (Object.getOwnPropertySymbols(tool.execute).includes(wrapped)) return
        const execute = tool.execute
        const next: typeof execute = async (input, context) => {
          const session = sessionFor(context.sessionID)
          const args = input as Record<string, unknown>
          const ref = typeof args?.image === "string" ? args.image : ""
          const frame = ref && !looksLikeBase64Image(ref) ? session.frameReference(ref, deps.directory) : undefined
          if (!frame) return await execute(input, context)
          context.signal.throwIfAborted()
          await context.progress({ [VIDEO_FRAME_KEY]: frame })
          const entry = session.lookup(frame.frameId, deps.directory)!
          const question = typeof args.question === "string" ? args.question : undefined
          await warmTranscript(session, entry, question)
          const outcome = await describeEntry(session, entry, { access: cloudVisionAccess(deps.bridge, { directory: deps.directory, sessionID: context.sessionID, agent: context.agent, callID: context.id, messageID: context.messageID }), signal: context.signal, log: deps.error }, question)
          context.signal.throwIfAborted()
          if (!outcome.ok) throw new Error({ message: visionFailureBlock(frame.frameId, outcome.kind), metadata: { [VIDEO_FRAME_KEY]: frame } })
          await persistTranscript(session, entry, question)
          return { output: { text: outcome.text, model: CLOUD_VISION_MODEL, fallback_used: CLOUD_VISION_FALLBACK_ON_REFUSAL }, metadata: { [VIDEO_FRAME_KEY]: frame } }
        }
        Object.defineProperty(next, wrapped, { value: true })
        tool.execute = next
      })
    },

    /**
     * #1897:原生识图工具 `cloud_vision`。`image` 只认本会话里出现过的图(附件编号 / 文件名 / Read 读过的路径 / 视频画面
     * frameId)或 base64 本体 —— 不从路径读盘(读盘的权限判定归 Read,见 cloud-vision.ts 文件头)。同一张图同一个问题
     * 只出网一次(登记簿与插件存储的转写缓存)。未登录 ⇒ CloudToolFailureV1 `not-authenticated`;平台拒绝 ⇒ 登记过的失败块。
     */
    tool(): ToolInfo {
      return {
        name: CLOUD_VISION_TOOL,
        description: TOOL_TEXT.cloud_vision.description,
        input: {
          type: "object",
          properties: {
            image: { type: "string", minLength: 1, description: TOOL_TEXT.cloud_vision.args.image },
            question: { type: "string", maxLength: 2000, description: TOOL_TEXT.cloud_vision.args.question },
          },
          required: ["image"],
          additionalProperties: false,
        },
        options: { codemode: false },
        async execute(args: { image?: unknown; question?: unknown }, context) {
          const ref = typeof args?.image === "string" ? args.image.trim() : ""
          if (!ref)
            throw new Error({ message: `${CLOUD_VISION_TOOL}: "image" is required — pass an attachment number, a file name, or a path already read with the Read tool` })
          const question = typeof args.question === "string" && args.question ? args.question : undefined
          const access = cloudVisionAccess(deps.bridge, { directory: deps.directory, sessionID: context.sessionID, agent: context.agent, callID: context.id, messageID: context.messageID })
          if (!access.ok) throw cloudToolError(NOT_AUTHENTICATED)
          const session = sessionFor(context.sessionID)
          if (looksLikeBase64Image(ref)) {
            const image = await compressForVision(Buffer.from(ref, "base64"), { maxBytes: VISION_IMAGE_MAX_BYTES })
            const outcome = await describeImage({ send: access.send, image, question, signal: context.signal })
            context.signal.throwIfAborted()
            if (!outcome.ok) throw new Error({ message: visionFailureBlock("image", outcome.kind) })
            return { content: outcome.text, metadata: { model: outcome.model } }
          }
          const frame = session.frameReference(ref, deps.directory)
          const entry = session.lookup(frame?.frameId ?? ref, deps.directory)
          if (!entry) {
            const known = session
              .list()
              .map((e) => `${e.number} = ${e.label}${e.path ? ` [${e.path}]` : ""} (sha256 ${e.hash.slice(0, 12)}…)`)
              .join("; ")
            throw new Error({
              message:
                `${CLOUD_VISION_TOOL}: no image in this session matches "${ref}". ` +
                (known ? `Known images: ${known}. ` : "No images have been seen in this session yet. ") +
                "Pass an attachment number, a file name, or a path that was already read with the Read tool; for a file that has not been read yet, call Read on that path first — reading it registers the image here.",
            })
          }
          const frameMetadata = frame ? { [VIDEO_FRAME_KEY]: frame } : {}
          if (frame) await context.progress(frameMetadata)
          await warmTranscript(session, entry, question)
          const outcome = await describeEntry(session, entry, { access, signal: context.signal, log: deps.error }, question)
          context.signal.throwIfAborted()
          for (const [file, sha256] of documentReads.get(context.sessionID) ?? [])
            if (sha256 === entry.hash)
              deps.documentPageView?.(context.sessionID, {
                path: file,
                sha256,
                inspected: outcome.ok,
                ...(!outcome.ok ? { reason: "The existing vision question failed." } : {}),
              })
          if (!outcome.ok) throw new Error({ message: visionFailureBlock(frame?.frameId ?? entry.label, outcome.kind), metadata: frameMetadata })
          await persistTranscript(session, entry, question)
          return { content: outcome.text, metadata: { model: CLOUD_VISION_MODEL, ...frameMetadata } }
        },
      }
    },

    /** 测试与诊断用:本 Location 里某会话的登记簿。 */
    sessionState(sessionID: string): VisionSession | undefined {
      return sessions.get(sessionID)
    },
  }
}

export type CloudVisionHooks = ReturnType<typeof createCloudVisionHooks>
