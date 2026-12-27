import type { VideoFrameReference } from "../../schema/src/codepuppy-video-progress"
// cloud-vision — 看不了图的模型,把图送云端识图(`#1419`,REQ-228 基线 §2-B;云端半场 alpha-platform#484 已上线)。
//
// 两条路径,最终落到**同一个**识图接口 `POST <gateway>/v1/tools/vision`(基线 §2-0:能力只在 gateway 那条路由上),
// 自 #1897(ADR-055)起两条都经主进程:ext 把 VisionRequestV1 交给 hubBridge 的 `cloud_vision`,凭据(按用途的
// `platform_access`)、目的地与 ApiErrorV1 都在 main(`ui-mac/src/main/cloud-native-tools.ts`);sidecar 不读平台地址、不读令牌。
//   · 自动转写(产品自己的动作):context 钩子里对用户贴的图、Read 读到的图直接调,不出现在模型的工具轨迹里;
//   · 模型追问:原生工具 `cloud_vision`(本模块的 VisionSession 解析 `image` 引用,见 cloud-vision-hooks.ts)。
//
// ── 「云端是否可用」────────────────────────────────────────────────────────────────
// 唯一判据是 main 推来的云能力就绪态(CloudAccessState,与平台 / 自带密钥模式无关)。未登录 / 续期中 ⇒ 不出网;
// 平台拒绝按 HTTP 状态与 ApiErrorV1 的 code 分类:401/403 ⇒ 凭据失效;402 ⇒ 无额度;5xx / 网络 ⇒ 上游故障 ——
// 每一种都给用户说得出原因的话。额度只在调用时以 402 出面(account 契约没有只读额度查询)。
//
// ── 固定 `model:"qwen"`、`fallback_on_refusal:false`(owner 2026-09-23)──────────────────
// Code Puppy 只用千问,审核拒绝不换 Gemini:qwen 拒图 ⇒ gateway 回 422 `content_refused`、不扣费,这里显示
// 「这张图片无法识别」。两个参数**每次调用都由本模块写死**,模型在 `codepuppy_vision` 里传的值也被覆盖。
//
// ── 模型追问时「读路径」的权限判定(基线 §3 最后一行)────────────────────────────────
// 插件里没有 Read 工具的 `ctx.ask`,而手写一份权限规则求值就是「替别人的文法造替身」。所以这里根本不从路径
// 读盘:`image` 只能指向**本会话里已经出现过的图片** —— 用户贴的(附件编号 / 文件名)、Read 工具读到的
// (路径 / 文件名),或本会话 `cloud_image_generate` 写下、盘上内容与它声明的 sha256 仍一致的图(钩子按生图结果读那一份,
// 不按模型给的路径读)。Read 那一步走的就是引擎自己的权限判定;其它没读过的路径在这里只会得到一句「先用 Read 读它」。
// 登记簿按会话建,内容哈希去重;进程重启后由 `experimental.chat.messages.transform` 从历史消息里重建。

import { createHash } from "node:crypto"
import path from "node:path"
import type { CloudToolFailureV1 } from "../../schema/src/codepuppy-cloud-tools"
import type { CloudCallContext } from "../host/shared/cloud-native-bridge"
import type { HubBridge } from "./hub-bridge"
import {
  contextText,
  renderTemplate,
  renderWrapper,
  type VisionFailureKind,
  visionFailureId,
  VISION_TOOL_REFUSED_ID,
  VISION_TRANSCRIPT_ID,
} from "./context-injection"
import { compressForVision, sniffImageMime, VISION_IMAGE_MAX_BYTES, type CompressedImage } from "./vision-image"

/** #1897:原生识图工具(ADR-055)。 */
export const CLOUD_VISION_TOOL = "cloud_vision"
/** 历史里识图工具的两个名字:原生 `cloud_vision` 与旧云 MCP 的 `codepuppy_vision`(回放审核拒绝时两者都认)。 */
export const VISION_TOOL_NAMES: ReadonlySet<string> = new Set([CLOUD_VISION_TOOL, "codepuppy_vision"])
/** owner 2026-09-23:Code Puppy 只用千问。封闭枚举的 key,不是上游 id。 */
export const CLOUD_VISION_MODEL = "qwen"
/** owner 2026-09-23:审核拒绝不换 Gemini(千问拒的图不经 Google 交给国内用户)。 */
export const CLOUD_VISION_FALLBACK_ON_REFUSAL = false
/** 线上实测默认档约 10 s;上游超时 gateway 自己会以 504 收场,这里只兜住连接层面的挂死。 */
export const CLOUD_VISION_TIMEOUT_MS = 90_000
/** 每会话登记的图片上限(每张最多留一份原始 base64,≤ 5 MiB);超过丢最旧的。 */
export const VISION_SESSION_MAX_IMAGES = 32

export type CloudVisionUnavailable = "not-logged-in"
/**
 * 一次识图的结果:平台回答原文,或带 HTTP 状态(平台拒绝时才有)与 ApiErrorV1 code 的失败。`failure` 是 main 交回的
 * CloudToolFailureV1 原样(桥本身失败时按 callCloud 同一形合成)—— 模型显式调 `cloud_vision` 时原样抛给它。
 */
export type VisionSendResult =
  | { readonly ok: true; readonly output: unknown }
  | { readonly ok: false; readonly status?: number; readonly code: string; readonly message: string; readonly failure: CloudToolFailureV1 }
export type VisionSend = (body: ReturnType<typeof visionRequestBody>, signal?: AbortSignal) => Promise<VisionSendResult>
export type CloudVisionAccess =
  | { readonly ok: true; readonly send: VisionSend }
  | { readonly ok: false; readonly reason: CloudVisionUnavailable }

/** main 侧识图的超时(cloud-native-tools.ts SYNC_TIMEOUT_MS)之外再给桥留出的余量。 */
const BRIDGE_MARGIN_MS = 10_000

/**
 * 云端识图此刻可不可用,以及经哪条路发。**每次调用现算**:判据是 main 推来的就绪态(`cloudAccess()`);
 * `call` 是这次识图挂在哪个会话 / 调用上(自动转写没有工具调用,由调用方给一个本次请求的标识)。
 */
export function cloudVisionAccess(bridge: Pick<HubBridge, "cloudAccess" | "cloudCall">, call: CloudCallContext, timeoutMs = CLOUD_VISION_TIMEOUT_MS): CloudVisionAccess {
  if (bridge.cloudAccess()?.state !== "ready") return { ok: false, reason: "not-logged-in" }
  return {
    ok: true,
    send: async (body, signal) => {
      const reply = await bridge.cloudCall({
        tool: "cloud_vision",
        input: body,
        call,
        timeoutMs: timeoutMs + BRIDGE_MARGIN_MS,
        signal,
        awaitReplyAfterCancel: true,
      })
      if (reply.ok) return { ok: true, output: reply.output }
      if ("failure" in reply)
        return { ok: false, ...(reply.status ? { status: reply.status } : {}), code: reply.failure.code, message: reply.failure.message, failure: reply.failure }
      const failure: CloudToolFailureV1 = {
        ok: false,
        code: reply.reason === "timeout" ? "cloud-bridge-timeout" : "cloud-bridge-unavailable",
        message: reply.detail,
        certainty: "outcome-unknown",
        next: "none",
      }
      return { ok: false, code: reply.reason === "timeout" ? "timeout" : "network", message: reply.detail, failure }
    },
  }
}

export type VisionOutcome =
  | { readonly ok: true; readonly text: string; readonly model: string; readonly fallbackUsed: boolean }
  /** `failure` = 平台(或桥)给的 CloudToolFailureV1;本机判出的失败(解不开图、发送抛错、回答没有正文)没有。 */
  | { readonly ok: false; readonly kind: VisionFailureKind; readonly detail: string; readonly failure?: CloudToolFailureV1 }

/** HTTP 状态 + 错误码 → 用户能看懂的一类(错误码表见 alpha-platform `contracts/v1/vision.ts` `VISION_ERROR_CODES`)。 */
export function classifyVisionFailure(status: number, code: string | undefined): VisionFailureKind {
  if (code === "content_refused" || code === "content_blocked") return "refused"
  if (status === 401 || status === 403) return "credential"
  if (status === 402) return "no-credit"
  if (status === 429) return "rate-limited"
  if (status === 400 || status === 413) return "image-rejected"
  return "provider"
}

export type DescribeImageInput = {
  readonly send: VisionSend
  readonly image: CompressedImage
  readonly question?: string
  readonly signal?: AbortSignal
}

/** 请求体的形状(与 alpha-platform `VisionRequestV1Schema` 同形;`model` / `fallback_on_refusal` 恒由本模块写死)。 */
export function visionRequestBody(image: CompressedImage, question?: string) {
  return {
    image: image.base64,
    mime: image.mime,
    ...(question ? { question } : {}),
    model: CLOUD_VISION_MODEL,
    fallback_on_refusal: CLOUD_VISION_FALLBACK_ON_REFUSAL,
  }
}

/** 一次识图调用。绝不抛:每种结局都是一个可分类的 `VisionOutcome`。 */
export async function describeImage(input: DescribeImageInput): Promise<VisionOutcome> {
  let result: VisionSendResult
  try {
    result = await input.send(visionRequestBody(input.image, input.question), input.signal)
  } catch (error) {
    return { ok: false, kind: "network", detail: error instanceof Error ? error.message : String(error) }
  }
  if (result.ok) {
    const body = result.output as { text?: unknown; model?: unknown; fallback_used?: unknown } | undefined
    if (typeof body?.text === "string" && body.text.trim() !== "")
      return { ok: true, text: body.text, model: typeof body.model === "string" ? body.model : "", fallbackUsed: body.fallback_used === true }
    return { ok: false, kind: "provider", detail: "success body without text" }
  }
  const detail = `${result.status ?? ""}${result.status ? " " : ""}${result.code}${result.message && result.message !== result.code ? `: ${result.message}` : ""}`
  const failure = result.failure
  // 本机判出的未登录(main 没发请求)与网络层失败没有 HTTP 状态。
  if (result.status === undefined) {
    if (result.code === "not-authenticated" || result.code === "account-changed")
      return { ok: false, kind: "credential", detail, failure }
    if (result.code === "network" || result.code === "timeout") return { ok: false, kind: "network", detail, failure }
  }
  return { ok: false, kind: classifyVisionFailure(result.status ?? 0, result.code), detail, failure }
}

/**
 * I-46: 自动识图失联、结果未知、已执行丢回执或换号冻结时，同图同回合绝不再发起第二次收费请求；
 * 直接以线缆传来的 `CloudCallCertainty` 为准，仅在明确未执行（`not-run`）或宿主明确可按原 request_id
 * 只读核实（"it is looked up"）时不本地短路。
 */
export function isUncertainVisionOutcome(outcome: Extract<VisionOutcome, { ok: false }>): boolean {
  const certainty = outcome.failure?.certainty
  if (certainty === "not-run") return false
  if (certainty === "charged-unsaved" || certainty === "ran-result-lost") return true
  if (certainty === "outcome-unknown") {
    return !(outcome.failure?.code === "outcome-unknown" && outcome.failure?.message.includes("it is looked up"))
  }
  const code = outcome.failure?.code
  if (code === "outcome-unknown" && outcome.failure?.message.includes("it is looked up")) return false
  if (code === "not-received" || code === "no-cloud-endpoint") return false
  return outcome.kind === "provider" || outcome.kind === "network"
}

// ── 进模型上下文的文字(全部经 context-injection.ts 登记)────────────────────────────

/** `#1447` R1 m1:label / body 里的定界符换成形近字符,免得云端正文或文件名里的「〕」提前闭合外框。 */
export function safeDelimiters(text: string): string {
  return text.replaceAll("〔", "〘").replaceAll("〕", "〙")
}

/** `#1447` R1 m2:块里的标签 = `#<编号> <名字>`,模型据编号追问;重建后编号来自持久化的标记,不漂移。 */
export function visionLabel(entry: { readonly number: number; readonly label: string }, name?: string): string {
  return `#${entry.number} ${name ?? entry.label}`
}

/** 转写块:外框是 alpha 的字(登记为 wrapper),正文是云端认出来的内容(别人的字)。 */
export function visionTranscriptBlock(label: string, text: string): string {
  return renderWrapper(VISION_TRANSCRIPT_ID, { label: safeDelimiters(label), body: safeDelimiters(text) })
}

/** 失败块:整句都是 alpha 的字(每种原因各一条登记模板,`{name}` = 图片标签)。 */
export function visionFailureBlock(label: string, kind: VisionFailureKind): string {
  return renderTemplate(visionFailureId(kind), { name: safeDelimiters(label) })
}

/** 历史里 `codepuppy_vision` 因审核被拒(引擎把 isError 抛成部件的 error)时,回放给模型的替换文本。 */
export function visionToolRefusedText(): string {
  return contextText(VISION_TOOL_REFUSED_ID)
}

// ── 会话级登记簿 ──────────────────────────────────────────────────────────────────

export type VisionImageEntry = {
  /** 会话内的附件编号,从 1 起;模型据此追问。 */
  readonly number: number
  /** 给人和模型看的标签:文件名,或 Read 的路径的 basename。 */
  readonly label: string
  /** 原始字节的 sha256(去重 / 计费不重复的依据)。 */
  readonly hash: string
  /** Read 工具读到时的绝对路径;用户贴的图没有。 */
  readonly path?: string
  /**
   * 压缩后的形态(懒算、按上限各缓存一份)。缺省上限 = 直打 HTTP 的 `VISION_IMAGE_MAX_BYTES`;追问走 `/mcp` 时传
   * `VISION_MCP_IMAGE_MAX_BYTES`(`#1447` R1 B1)。解不出 / 缩不进 ⇒ 抛 VisionImageDecodeError / VisionImageTooLargeError。
   */
  compressed(maxBytes?: number): Promise<CompressedImage>
}

/** `#1447` R1 M1:持久化标记里恢复登记项所需的全部字段(哈希与编号以标记为准,不对存下来的字节重算)。 */
export type RestoreImageInput = {
  readonly hash: string
  readonly number: number
  readonly label?: string
  /** 云端认出来的正文;有则恢复 transcripts(重启后同图再贴不再出网)。 */
  readonly text?: string
  /** 持久化的图片字节(可能是引擎缩过的);只用于之后的追问压缩。缺席则只恢复正文与哈希映射,不登记条目。 */
  readonly base64?: string
  readonly path?: string
  readonly partID?: string
}

export type RegisterImageInput = {
  readonly base64: string
  readonly label?: string
  readonly path?: string
  /** 引擎 part id(有则用它免去重复哈希);`#1665` 起 context 钩子按内容登记,不传。 */
  readonly partID?: string
}

const sha256 = (bytes: Uint8Array) => createHash("sha256").update(bytes).digest("hex")
export const visionCacheKey = (entry: VisionImageEntry, question?: string) => question ? sha256(Buffer.from(JSON.stringify([entry.hash, question]))) : entry.hash

export class VisionSession {
  /** hash → 云端认出来的正文(只记成功;明确未执行的失败不记,下次仍可重试)。 */
  readonly transcripts = new Map<string, string>()
  /** (scope, key) → 失联/结果未明/换号冻结的自动识图结局:同图同回合不再发起第二次收费请求。 */
  private readonly unresolved = new Map<string, Extract<VisionOutcome, { ok: false }>>()
  private readonly inflight = new Map<
    string,
    { promise: Promise<VisionOutcome>; controller: AbortController; waiters: number }
  >()
  private readonly entries: VisionImageEntry[] = []
  private readonly frames = new Map<string, { entry: VisionImageEntry; reference: VideoFrameReference }>()
  private readonly frameHashes = new Set<string>()
  private readonly hashByPart = new Map<string, string>()
  /** 因超过 VISION_SESSION_MAX_IMAGES 被挤出去的哈希:再遇到不重新编号(编号一旦漂移,模型手里的引用就全错了)。 */
  private readonly evicted = new Set<string>()
  private nextNumber = 1
  /** 本进程里是否已从会话历史恢复过(`#1447` R1 M1);钩子第一次碰到这个会话时做一次。 */
  hydrated = false

  /** 登记一张图(同内容只登记一次;再次出现只补路径别名)。已被挤出登记簿的内容返回 undefined。 */
  register(input: RegisterImageInput): VisionImageEntry | undefined {
    const known = input.partID ? this.hashByPart.get(input.partID) : undefined
    const bytes = known ? undefined : Buffer.from(input.base64, "base64")
    const hash = known ?? sha256(bytes!)
    if (input.partID) this.hashByPart.set(input.partID, hash)
    if (this.evicted.has(hash)) return undefined
    const existing = this.entries.find((e) => e.hash === hash)
    if (existing) {
      if (input.path && !existing.path) (existing as { path?: string }).path = input.path
      return existing
    }
    return this.createEntry({ number: this.nextNumber++, label: input.label, hash, path: input.path, base64: input.base64, bytes })
  }

  /** Video references retain each source time even when the JPEG bytes dedupe. */
  registerFrame(input: RegisterImageInput, reference: VideoFrameReference): VisionImageEntry {
    const hash = sha256(Buffer.from(input.base64, "base64"))
    this.frameHashes.add(hash)
    this.evicted.delete(hash)
    const entry = this.register(input)!
    this.frames.set(reference.frameId, { entry, reference })
    return entry
  }

  frameReference(ref: string, directory: string): VideoFrameReference | undefined {
    const exact = this.frames.get(ref.trim())
    if (exact) return exact.reference
    const entry = this.lookup(ref, directory)
    return [...this.frames.values()].find((frame) => frame.entry === entry)?.reference
  }

  /**
   * `#1447` R1 M1:从持久化标记恢复(进程重启后)。哈希与编号取**标记里的值** —— 引擎会把 >2000px 的图缩过再存
   * (`session/prompt.ts` 的 `image.normalize` 在本插件之后跑),对存下来的字节重算哈希会与当初贴图时算的对不上,
   * 同图再贴就会再计费。正文有则恢复 transcripts;字节只用于之后的追问压缩。
   */
  restore(input: RestoreImageInput): VisionImageEntry | undefined {
    if (input.partID) this.hashByPart.set(input.partID, input.hash)
    if (typeof input.text === "string" && input.text !== "" && !this.transcripts.has(input.hash)) this.transcripts.set(input.hash, input.text)
    if (this.evicted.has(input.hash)) return undefined
    const existing = this.entries.find((e) => e.hash === input.hash)
    if (existing) {
      if (input.path && !existing.path) (existing as { path?: string }).path = input.path
      return existing
    }
    if (!input.base64) return undefined
    if (input.number >= this.nextNumber) this.nextNumber = input.number + 1
    return this.createEntry({ number: input.number, label: input.label, hash: input.hash, path: input.path, base64: input.base64 })
  }

  private createEntry(input: { number: number; label?: string; hash: string; path?: string; base64: string; bytes?: Buffer }): VisionImageEntry {
    const { base64, bytes } = input
    // 直打 HTTP 与 `/mcp` 追问的上限不同(B1),各缓存一份;失败不缓存,下次重试。
    const compressedByLimit = new Map<number, Promise<CompressedImage>>()
    const entry: VisionImageEntry = {
      number: input.number,
      label: input.label ?? (input.path ? path.basename(input.path) : `image-${input.number}`),
      hash: input.hash,
      ...(input.path ? { path: input.path } : {}),
      compressed: (maxBytes: number = VISION_IMAGE_MAX_BYTES) => {
        let promise = compressedByLimit.get(maxBytes)
        if (!promise) {
          promise = compressForVision(bytes ?? Buffer.from(base64, "base64"), { maxBytes })
          compressedByLimit.set(maxBytes, promise)
          promise.catch(() => {
            compressedByLimit.delete(maxBytes)
          })
        }
        return promise
      },
    }
    this.entries.push(entry)
    if (!this.frameHashes.has(input.hash)) {
      const ordinary = this.entries.filter((image) => !this.frameHashes.has(image.hash))
      if (ordinary.length > VISION_SESSION_MAX_IMAGES) {
        const dropped = ordinary[0]!
        this.entries.splice(this.entries.indexOf(dropped), 1)
        this.evicted.add(dropped.hash)
      }
    }
    return entry
  }

  /**
   * 撤下一张图的登记(生图写下的文件之后被改过,钩子在追问时核出来):移出登记簿,其余图的编号不动;不记进 evicted ——
   * 同一内容日后经历史再出现(例如重新 Read)照常登记。
   */
  forget(hash: string): void {
    const index = this.entries.findIndex((e) => e.hash === hash)
    if (index >= 0) this.entries.splice(index, 1)
  }

  /** 本会话登记过的图(编号升序)。 */
  list(): readonly VisionImageEntry[] {
    return this.entries
  }

  /**
   * 模型在 `image` 里写的引用 → 登记项。认:附件编号(`1` / `#1` / `图片 1` / `image 1`)、文件名 / 路径 basename、
   * 绝对或相对 `directory` 的路径(与 Read 读到时的路径比对)、sha256 前缀(≥ 8 位)。多个命中取最近登记的。
   */
  lookup(ref: string, directory: string): VisionImageEntry | undefined {
    const trimmed = ref.trim()
    if (!trimmed) return undefined
    const frame = this.frames.get(trimmed)
    if (frame) return frame.entry
    const numbered = /^#?\s*(?:图片|附件|image|attachment)?\s*#?\s*(\d+)\s*$/i.exec(trimmed)
    if (numbered) {
      const n = Number(numbered[1])
      return this.entries.find((e) => e.number === n)
    }
    const latest = (pred: (e: VisionImageEntry) => boolean) => [...this.entries].reverse().find(pred)
    if (/^[0-9a-f]{8,64}$/i.test(trimmed)) {
      const byHash = latest((e) => e.hash.startsWith(trimmed.toLowerCase()))
      if (byHash) return byHash
    }
    const resolved = path.resolve(directory, trimmed)
    const byPath = latest((e) => e.path !== undefined && e.path === resolved)
    if (byPath) return byPath
    const base = path.basename(trimmed)
    return latest((e) => e.label === trimmed || e.label === base || (e.path !== undefined && path.basename(e.path) === base))
  }

  unresolvedOutcome(entry: VisionImageEntry, scope: string, question?: string): Extract<VisionOutcome, { ok: false }> | undefined {
    return this.unresolved.get(`${scope}\0${visionCacheKey(entry, question)}`)
  }

  /**
   * 同一张图在同一账号下在途的调用由所有询问者共享（不按回合拆分）；成功记入 transcripts；
   * 若这一笔结果未明/失联，则参与共享的每个回合记录都指向这同一笔结果，绝不二次计费（I-46）。
   * 多个回合共享同一笔识图时，仅停其中一个回合不会中止这笔共享识图，只有最后一个等待者也停止才中止。
   */
  describeOnce(
    entry: VisionImageEntry,
    run: (signal: AbortSignal) => Promise<VisionOutcome>,
    question?: string,
    scope?: string,
    accountKey = "",
    signal?: AbortSignal,
  ): Promise<VisionOutcome> {
    const key = visionCacheKey(entry, question)
    const cached = this.transcripts.get(key)
    if (cached !== undefined) return Promise.resolve({ ok: true, text: cached, model: "", fallbackUsed: false })
    const unresolvedKey = scope ? `${scope}\0${key}` : undefined
    if (unresolvedKey) {
      const prior = this.unresolved.get(unresolvedKey)
      if (prior) return Promise.resolve(prior)
    }
    const inflightKey = `${accountKey}\0${key}`
    let flight = this.inflight.get(inflightKey)
    if (flight) {
      flight.waiters += 1
    } else {
      const controller = new AbortController()
      const created = { promise: undefined as unknown as Promise<VisionOutcome>, controller, waiters: 1 }
      created.promise = run(controller.signal)
        .then((outcome) => {
          if (outcome.ok) this.transcripts.set(key, outcome.text)
          return outcome
        })
        .finally(() => {
          if (this.inflight.get(inflightKey) === created) this.inflight.delete(inflightKey)
        })
      flight = created
      this.inflight.set(inflightKey, flight)
    }
    const active = flight
    const recordOutcome = (outcome: VisionOutcome): VisionOutcome => {
      if (outcome.ok || !isUncertainVisionOutcome(outcome)) {
        if (unresolvedKey) this.unresolved.delete(unresolvedKey)
      } else if (unresolvedKey) {
        this.unresolved.set(unresolvedKey, outcome)
      }
      return outcome
    }
    if (!signal) {
      return active.promise.then((outcome) => {
        active.waiters = Math.max(0, active.waiters - 1)
        return recordOutcome(outcome)
      })
    }
    return new Promise<VisionOutcome>((resolve) => {
      let settled = false
      const onAbort = () => {
        if (settled) return
        settled = true
        active.waiters = Math.max(0, active.waiters - 1)
        if (active.waiters === 0) {
          if (this.inflight.get(inflightKey) === active) this.inflight.delete(inflightKey)
          active.controller.abort()
        }
        resolve(
          recordOutcome({
            ok: false,
            kind: "network",
            detail: "aborted",
            failure: {
              ok: false,
              code: "cancelled",
              message: "request cancelled",
              certainty: "outcome-unknown",
              next: "none",
            },
          }),
        )
      }
      if (signal.aborted) {
        onAbort()
        return
      }
      signal.addEventListener("abort", onAbort, { once: true })
      void active.promise.then((outcome) => {
        if (settled) {
          recordOutcome(outcome)
          return
        }
        settled = true
        signal.removeEventListener("abort", onAbort)
        active.waiters = Math.max(0, active.waiters - 1)
        resolve(recordOutcome(outcome))
      })
    })
  }
}

export type TranscribeDeps = {
  readonly signal?: AbortSignal
  readonly access: CloudVisionAccess
  readonly log?: (message: string) => void
  readonly accountKey?: string
}

/**
 * 一张已登记的图 → 进模型上下文的一段字(转写块或失败块)。绝不抛。
 * 云端不可用 ⇒ 不压缩、不出网,直接给原因;同一内容只出网一次(会话内哈希去重)。
 * `name` 是这一次出现时的名字(同一张图换名再贴,块里写的是这次的名字),缺省用登记时的;块里的标签恒为 `#<编号> <名字>`。
 */
/** Same cached compression/HTTP authority for automatic pictures and requested video frames. */
export async function describeEntry(
  session: VisionSession,
  entry: VisionImageEntry,
  deps: TranscribeDeps,
  question?: string,
  scope?: string,
): Promise<VisionOutcome> {
  const key = visionCacheKey(entry, question)
  const cached = session.transcripts.get(key)
  if (cached !== undefined) return { ok: true, text: cached, model: CLOUD_VISION_MODEL, fallbackUsed: false }
  const frozen = scope ? session.unresolvedOutcome(entry, scope, question) : undefined
  if (frozen) return frozen
  if (!deps.access.ok) return { ok: false, kind: "not-logged-in", detail: deps.access.reason }
  if (deps.signal?.aborted) return { ok: false, kind: "network", detail: "aborted" }
  let image: CompressedImage
  try { image = await entry.compressed() }
  catch (error) {
    deps.log?.(`[@codepuppy/ext] cloud vision: compressor unavailable for ${entry.label} — ${error instanceof Error ? error.message : String(error)}`)
    return { ok: false, kind: "unsupported-format", detail: "Local image compression failed" }
  }
  if (deps.signal?.aborted) return { ok: false, kind: "network", detail: "aborted" }
  const send = deps.access.send
  const outcome = await session.describeOnce(
    entry,
    (sharedSignal) => describeImage({ send, image, question, signal: sharedSignal }),
    question,
    scope,
    deps.accountKey,
    deps.signal,
  )
  if (!outcome.ok) deps.log?.(`[@codepuppy/ext] cloud vision: ${entry.label} failed (${outcome.kind}): ${outcome.detail}`)
  return outcome
}

export async function transcribeEntry(
  session: VisionSession,
  entry: VisionImageEntry,
  deps: TranscribeDeps,
  name?: string,
  scope?: string,
): Promise<string> {
  const label = visionLabel(entry, name)
  const outcome = await describeEntry(session, entry, deps, undefined, scope)
  return outcome.ok ? visionTranscriptBlock(label, outcome.text) : visionFailureBlock(label, outcome.kind)
}

// ── 图片数据的形状判定 ─────────────────────────────────────────────────────────────

/** `data:<mime>;base64,<payload>` → payload;不是 base64 data URL 就 undefined。 */
export function dataUrlBase64(url: string): string | undefined {
  const marker = ";base64,"
  const at = url.indexOf(marker)
  return url.startsWith("data:") && at > 0 ? url.slice(at + marker.length) : undefined
}

/** 模型把 base64 本体直接塞进 `image`(而不是引用)时也接得住:长度够、字符集对、解出来是四种图之一。 */
export function looksLikeBase64Image(value: string): boolean {
  if (value.length < 256 || !/^[A-Za-z0-9+/]+={0,2}$/.test(value)) return false
  return sniffImageMime(Buffer.from(value.slice(0, 64), "base64")) !== undefined
}
